//! D-2 成員分頁的控制器(CHG-20261207-01 T5、T6)。歸屬:D-2 成員的分頁 CHG——只有該 CHG 修改本檔。
//!
//! - 畫面狀態在 `MembersApi`;本檔的 [`State`] 只記資料庫讀出的成員、表單的載入值與待決的切換。
//! - SQLite 與認證管理員只在資料執行緒存取;結果回到 GUI 執行緒才改畫面。
//! - 金鑰只以 `apply` 的參數進來,立即轉成 [`Secret`],不存進 [`State`]、`MembersApi`、錯誤訊息或資料庫(資料庫只存參照)。
//! - 表單規則以 Python 版 `member-form.js` 為準;差異見 CHG 決策 3、7、11、13、15。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Map, Number, Value};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use spillway_core::quota::{self, MemberQuota};
use spillway_core::store::members::{self, Budget, Cardinality, KINDS, Member, MemberError, Model, Module, Stored};
use spillway_core::time::OffsetDateTime;
use spillway_platform::Secret;
use spillway_platform::credentials::{CredError, CredentialStore, KeyringRef, KeyringStore, RawCredentials};

use super::{PageContext, PageController, PageId};
use crate::data::{DataError, DataResult, DataService, Domain};
use crate::view::Page;
use crate::{
    BadgeKind, MainWindow, MembersApi, MembersDialogKind, MembersForm, MembersGroup, MembersItem, MembersOption, ViewState,
};

/// 模型選單末項「其他(手動輸入)」的值;`form.slint` 以同一字串判斷是否顯示手動輸入欄。
const OTHER: &str = "__other__";
const KIND_TITLES: [&str; 3] = ["訂閱 CLI", "API", "local"];
/// 表單選單的順序(`form.slint` 的 options)。
const BUDGETS: [&str; 3] = ["none", "usd", "credit_pool"];
const WINDOWS: [&str; 4] = ["monthly", "weekly", "daily", "none"];
const CLI: i32 = 0;
const LOCAL: i32 = 2;
const TAG_SEPARATORS: [char; 2] = [',', '\u{ff0c}'];
const CRED_KEYRING: i32 = 0;
const CRED_ENV: i32 = 1;
const CRED_NONE: i32 = 2;
const CRED_BROKEN: i32 = -1;

// ================================================================ 認證管理員

/// 本頁需要的認證管理員操作。全部只在資料執行緒呼叫。
pub trait KeyVault: Send + Sync {
    /// 有沒有可用的值(空白視為沒有,同 Python `credentials.resolve`)。
    fn has(&self, r: &KeyringRef) -> Result<bool, CredError>;
    /// 寫入新值,再清掉同一帳號的舊副本(決策 11);回傳舊副本是否已清乾淨。
    fn replace(&self, r: &KeyringRef, value: &Secret) -> Result<bool, CredError>;
    fn remove(&self, r: &KeyringRef) -> Result<(), CredError>;
    /// 這個參照會讀到的項目若屬於只差大小寫的另一個帳號,回該帳號(例如已刪除的成員留下的金鑰)。
    fn twin(&self, r: &KeyringRef) -> Result<Option<String>, CredError>;
}

impl<R: RawCredentials> KeyVault for KeyringStore<R> {
    fn has(&self, r: &KeyringRef) -> Result<bool, CredError> {
        Ok(self.get(r)?.is_some_and(|s| !s.expose().trim().is_empty()))
    }

    fn replace(&self, r: &KeyringRef, value: &Secret) -> Result<bool, CredError> {
        self.set(r, value)?;
        // `set` 把 `<服務>` 原有的項目搬到 `<原帳號>@<服務>`;原帳號就是這個帳號時,那裡是被換掉的舊值
        let old = r.compound_target();
        let cleaned = match self.0.read(&old) {
            Ok(Some((user, mut blob))) => {
                blob.fill(0);
                user != r.account || self.0.remove(&old).is_ok()
            }
            Ok(None) => true,
            Err(_) => false,
        };
        Ok(cleaned)
    }

    fn remove(&self, r: &KeyringRef) -> Result<(), CredError> {
        self.delete(r).map(|_| ())
    }

    fn twin(&self, r: &KeyringRef) -> Result<Option<String>, CredError> {
        for target in [r.primary_target(), &r.compound_target()] {
            if let Some((user, mut blob)) = self.0.read(target)? {
                blob.fill(0);
                if user != r.account && user.to_lowercase() == r.account.to_lowercase() {
                    return Ok(Some(user));
                }
            }
        }
        Ok(None)
    }
}

fn system_vault() -> Option<Arc<dyn KeyVault>> {
    #[cfg(windows)]
    return spillway_platform::credentials::system_store().map(|s| Arc::new(s) as Arc<dyn KeyVault>);
    #[cfg(not(windows))]
    None
}

// ================================================================ 控制器

pub struct MembersController {
    inner: Arc<Inner>,
}

impl Default for MembersController {
    fn default() -> Self {
        Self::with(system_vault(), members::modules().to_vec())
    }
}

impl MembersController {
    /// 指定認證管理員與模組清單(測試注入用)。
    pub fn with(vault: Option<Arc<dyn KeyVault>>, modules: Vec<Module>) -> Self {
        Self { inner: Arc::new(Inner { vault, modules: Arc::new(modules), st: Mutex::default() }) }
    }
}

impl PageController for MembersController {
    fn id(&self) -> PageId {
        PageId::Members
    }

    fn attach(&self, ui: &MainWindow, ctx: &PageContext) {
        self.inner.st().data = ctx.data.clone();
        self.inner.wire(ui);
    }

    fn on_shown(&self, ui: &MainWindow) {
        self.inner.refresh(ui);
    }

    fn on_navigate(&self, _ui: &MainWindow, filter: &str) {
        // 外殼接著呼叫 on_shown → refresh,讀到最新清單後才選取
        let id = serde_json::from_str::<Value>(filter).ok().and_then(|v| v.get("member")?.as_str().map(str::to_owned));
        self.inner.st().want = id;
    }

    fn on_data_changed(&self, ui: &MainWindow, domain: Domain) {
        if domain == Domain::Members && ui.get_page() == Page::Members.index() as i32 {
            self.inner.refresh(ui);
        }
    }
}

struct Row {
    stored: Stored,
    quota: MemberQuota,
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Select(String),
    New,
}

#[derive(Default, PartialEq)]
enum Mode {
    #[default]
    Closed,
    New,
    Edit,
}

#[derive(Default)]
struct State {
    data: Option<DataService>,
    rows: Vec<Row>,
    /// 目前畫面上的分組;相同就不重設模型,避免捲動位置跳動。
    shown: Vec<(&'static str, Vec<MembersItem>)>,
    mode: Mode,
    /// `Edit` 時載入的成員;套用時用來偵測別處的修改。
    original: Option<Stored>,
    /// 載入表單時的內容;與目前表單不同即有未套用的變更。
    baseline: MembersForm,
    /// 對外模型名跟著模型走(使用者自己填過就不跟)。
    auto_name: bool,
    /// 使用者選過憑證存放方式(新增時換類型不再改預設)。
    cred_touched: bool,
    key_entered: bool,
    /// 上次套用失敗:保留表單與錯誤訊息,重新整理時不以新內容蓋掉。
    failed: bool,
    busy: bool,
    /// 「捨棄變更」確認後要做的事。
    pending: Option<Target>,
    /// 跨頁導覽要選取的成員,等清單讀到後處理。
    want: Option<String>,
    /// 金鑰狀態查詢的序號:只採用最後一次的結果。
    status_seq: u64,
}

struct Inner {
    vault: Option<Arc<dyn KeyVault>>,
    modules: Arc<Vec<Module>>,
    st: Mutex<State>,
}

impl Inner {
    fn st(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wire(self: &Arc<Self>, ui: &MainWindow) {
        let api = ui.global::<MembersApi>();
        macro_rules! on {
            ($on:ident, |$me:ident, $ui:ident $(, $a:ident)*| $body:expr) => {{
                let (me, w) = (self.clone(), ui.as_weak());
                api.$on(move |$($a),*| {
                    if let Some($ui) = w.upgrade() {
                        let $me = &me;
                        let $ui = &$ui;
                        $body;
                    }
                });
            }};
        }
        on!(on_search_edited, |me, ui| me.render_list(ui));
        on!(on_select, |me, ui, id| me.request(ui, Target::Select(id.to_string())));
        on!(on_move_selection, |me, ui, d| me.move_selection(ui, d));
        on!(on_add, |me, ui| me.request(ui, Target::New));
        on!(on_refresh, |me, ui| me.refresh(ui));
        on!(on_toggle_enabled, |me, ui| me.toggle_enabled(ui));
        on!(on_delete, |me, ui| me.ask_delete(ui));
        on!(on_pick_kind, |me, ui, i| me.pick_kind(ui, i));
        on!(on_pick_provider, |me, ui, i| me.pick_provider(ui, i));
        on!(on_pick_model, |me, ui, i| me.pick_model(ui, i));
        on!(on_model_text_edited, |me, ui| me.edit(ui, |me, f| me.fill_name(f)));
        on!(on_model_name_edited, |me, ui| me.st().auto_name = form(ui).model_name.is_empty());
        on!(on_id_edited, |me, ui| me.render_credential(ui));
        on!(on_pick_cred, |me, ui, i| me.pick_cred(ui, i));
        on!(on_env_edited, |me, ui| me.render_credential(ui));
        on!(on_cancel, |me, ui| me.cancel(ui));
        on!(on_dialog_confirm, |me, ui| me.dialog_confirm(ui));
        on!(on_dialog_cancel, |me, ui| me.close_dialog(ui));
        let me = self.clone();
        api.on_key_edited(move |has| me.st().key_entered = has);
        let (me, w) = (self.clone(), ui.as_weak());
        api.on_apply(move |key| w.upgrade().is_some_and(|ui| me.apply(&ui, &key)));
    }

    // ------------------------------------------------------------ 清單

    fn refresh(self: &Arc<Self>, ui: &MainWindow) {
        let Some(data) = self.st().data.clone() else {
            let api = ui.global::<MembersApi>();
            api.set_list_state(ViewState::Empty);
            api.set_list_message("無法讀取成員:資料服務未啟動".into());
            return;
        };
        let (me, w) = (self.clone(), ui.as_weak());
        data.query(
            |c| {
                let tx = c.unchecked_transaction()?; // 兩個查詢看到同一個版本
                let list = members::list(&tx)?;
                let mut quota: BTreeMap<String, MemberQuota> =
                    quota::member_quota_rows(&tx, OffsetDateTime::now_utc())?.into_iter().map(|q| (q.id.clone(), q)).collect();
                Ok(list
                    .into_iter()
                    .filter_map(|stored| quota.remove(&stored.member.id).map(|quota| Row { stored, quota }))
                    .collect::<Vec<_>>())
            },
            move |r| {
                if let Some(ui) = w.upgrade() {
                    me.loaded(&ui, r);
                }
            },
        );
    }

    fn loaded(self: &Arc<Self>, ui: &MainWindow, r: DataResult<Vec<Row>>) {
        let rows = match r {
            Ok(rows) => rows,
            Err(e) => {
                let api = ui.global::<MembersApi>();
                api.set_groups(ModelRc::default());
                self.st().shown.clear();
                api.set_list_state(ViewState::Error);
                api.set_list_message(format!("讀取失敗:{e}").into());
                return;
            }
        };
        let dirty = self.dirty(ui) || self.st().failed;
        enum Next {
            Keep,
            Reopen(Box<Stored>),
            Gone(String),
        }
        let next = {
            let mut st = self.st();
            st.rows = rows;
            match &st.original {
                // 寫入進行中:由寫入的回呼更新表單
                Some(o) if !st.busy => match st.rows.iter().find(|r| r.stored.member.id == o.member.id) {
                    Some(r) if r.stored != *o && !dirty => Next::Reopen(Box::new(r.stored.clone())),
                    None => Next::Gone(o.member.id.clone()),
                    _ => Next::Keep,
                },
                _ => Next::Keep,
            }
        };
        self.render_list(ui);
        match next {
            Next::Reopen(s) => self.open(ui, *s),
            Next::Gone(id) if !dirty => {
                self.close_dialog(ui);
                self.close(ui);
                say(ui, &format!("成員 {id} 已被刪除"), true);
            }
            Next::Gone(_) => say(ui, "此成員已被別處刪除;未套用的變更無法儲存", true),
            Next::Keep => {
                self.render_header(ui);
                self.render_menus(ui);
            }
        }
        let want = self.st().want.take();
        if let Some(id) = want {
            if self.st().rows.iter().any(|r| r.stored.member.id == id) {
                if !self.visible_ids().contains(&id) {
                    ui.global::<MembersApi>().set_search(SharedString::default());
                    self.render_list(ui);
                }
                self.request(ui, Target::Select(id));
            } else {
                say(ui, &format!("找不到成員 {id}"), true);
            }
        }
    }

    fn render_list(&self, ui: &MainWindow) {
        let api = ui.global::<MembersApi>();
        let needle = api.get_search().trim().to_lowercase();
        let mut st = self.st();
        let hit = |r: &&Row| {
            let m = &r.stored.member;
            needle.is_empty()
                || m.id.to_lowercase().contains(&needle)
                || m.tags.iter().any(|t| t.to_lowercase().contains(&needle))
        };
        let groups: Vec<(&'static str, Vec<MembersItem>)> = KINDS
            .iter()
            .zip(KIND_TITLES)
            .map(|(kind, title)| {
                (title, st.rows.iter().filter(|r| r.stored.member.kind == *kind).filter(hit).map(item).collect::<Vec<_>>())
            })
            .filter(|(_, items)| !items.is_empty())
            .collect();
        let enabled = st.rows.iter().filter(|r| r.stored.member.enabled).count();
        api.set_summary(format!("成員 {} 個(啟用 {enabled})", st.rows.len()).into());
        api.set_list_state(if groups.is_empty() { ViewState::Empty } else { ViewState::Ready });
        api.set_list_message(if st.rows.is_empty() { "還沒有成員" } else { "沒有符合的成員" }.into());
        if groups != st.shown {
            let model: Vec<MembersGroup> = groups
                .iter()
                .map(|(title, items)| MembersGroup { title: (*title).into(), items: ModelRc::new(VecModel::from(items.clone())) })
                .collect();
            api.set_groups(ModelRc::new(VecModel::from(model)));
            st.shown = groups;
        }
    }

    fn visible_ids(&self) -> Vec<String> {
        self.st().shown.iter().flat_map(|(_, items)| items.iter().map(|i| i.id.to_string())).collect()
    }

    fn move_selection(self: &Arc<Self>, ui: &MainWindow, step: i32) {
        let ids = self.visible_ids();
        let selected = ui.global::<MembersApi>().get_selected();
        let next = match ids.iter().position(|i| *i == *selected) {
            Some(p) => p.checked_add_signed(step as isize),
            None => Some(0),
        };
        if let Some(id) = next.and_then(|n| ids.get(n)) {
            self.request(ui, Target::Select(id.clone()));
        }
    }

    // ------------------------------------------------------------ 開啟、關閉、切換

    /// 表單有未套用的變更(含已輸入的金鑰)。
    fn dirty(&self, ui: &MainWindow) -> bool {
        let f = form(ui);
        let st = self.st();
        st.mode != Mode::Closed && (st.key_entered || f != st.baseline)
    }

    fn request(self: &Arc<Self>, ui: &MainWindow, t: Target) {
        let api = ui.global::<MembersApi>();
        {
            let st = self.st();
            let same = matches!((&t, &st.original), (Target::Select(id), Some(o)) if *id == o.member.id);
            if st.busy || same || api.get_dialog() != MembersDialogKind::None {
                return;
            }
        }
        if !self.dirty(ui) {
            return self.go(ui, t);
        }
        let name = match &self.st().original {
            Some(o) => o.member.id.clone(),
            None => "新成員".into(),
        };
        self.st().pending = Some(t);
        api.set_dialog_title("有未套用的變更".into());
        api.set_dialog_text(format!("要捨棄對 {name} 的變更嗎?").into());
        api.set_dialog(MembersDialogKind::Discard);
    }

    fn go(self: &Arc<Self>, ui: &MainWindow, t: Target) {
        match t {
            Target::New => self.open_new(ui),
            Target::Select(id) => {
                let found = self.st().rows.iter().find(|r| r.stored.member.id == id).map(|r| r.stored.clone());
                if let Some(s) = found {
                    self.open(ui, s);
                }
            }
        }
    }

    fn open(self: &Arc<Self>, ui: &MainWindow, s: Stored) {
        let f = form_of(&s.member, &self.modules);
        self.show_form(ui, Mode::Edit, Some(s), f, false);
    }

    fn open_new(self: &Arc<Self>, ui: &MainWindow) {
        {
            let mut st = self.st();
            (st.auto_name, st.cred_touched) = (true, false);
            st.original = None;
        }
        let mut f = MembersForm { kind: 1, cred_mode: CRED_KEYRING, ..Default::default() };
        self.default_source(&mut f);
        self.show_form(ui, Mode::New, None, f, true);
    }

    fn show_form(self: &Arc<Self>, ui: &MainWindow, mode: Mode, original: Option<Stored>, f: MembersForm, key_open: bool) {
        let api = ui.global::<MembersApi>();
        api.set_is_new(mode == Mode::New);
        api.set_editable(original.as_ref().is_none_or(|o| o.problem.is_none()));
        api.set_selected(original.as_ref().map(|o| o.member.id.as_str()).unwrap_or_default().into());
        let broken = original.as_ref().and_then(|o| o.problem);
        let comma = original.as_ref().is_some_and(|o| o.member.tags.iter().any(|t| t.contains(TAG_SEPARATORS)));
        api.set_tag_note(if comma { "有 tag 本身含逗號:不改此欄會原樣保留,修改後會被拆開" } else { "" }.into());
        {
            let mut st = self.st();
            if mode == Mode::Edit {
                (st.auto_name, st.cred_touched) = (false, true);
            }
            (st.mode, st.original, st.baseline, st.key_entered, st.failed) = (mode, original, f.clone(), false, false);
        }
        api.set_form(f);
        api.set_key_open(key_open);
        drop_typed_key(ui);
        api.set_form_open(true);
        match broken {
            Some(field) => say(ui, &format!("資料庫中的 {field} 不是 JSON 物件:只能檢視、停用或刪除"), true),
            None => say(ui, "", false),
        }
        self.render_header(ui);
        self.render_menus(ui);
        self.render_credential(ui);
    }

    fn close(&self, ui: &MainWindow) {
        let api = ui.global::<MembersApi>();
        {
            let mut st = self.st();
            (st.mode, st.original, st.baseline, st.key_entered, st.failed) = (Mode::Closed, None, MembersForm::default(), false, false);
        }
        api.set_form(MembersForm::default());
        api.set_form_open(false);
        api.set_is_new(false);
        api.set_key_open(false);
        drop_typed_key(ui);
        api.set_selected(SharedString::default());
        api.set_member_enabled(true);
        say(ui, "", false);
    }

    /// 「取消」:放棄變更,載入清單中最新的內容;新增時關閉表單。
    fn cancel(self: &Arc<Self>, ui: &MainWindow) {
        let id = self.st().original.as_ref().map(|o| o.member.id.clone());
        let latest = id.and_then(|id| self.st().rows.iter().find(|r| r.stored.member.id == id).map(|r| r.stored.clone()));
        match latest {
            Some(s) => self.open(ui, s),
            None => self.close(ui),
        }
    }

    fn close_dialog(&self, ui: &MainWindow) {
        self.st().pending = None;
        ui.global::<MembersApi>().set_dialog(MembersDialogKind::None);
    }

    fn dialog_confirm(self: &Arc<Self>, ui: &MainWindow) {
        match ui.global::<MembersApi>().get_dialog() {
            MembersDialogKind::None => {}
            MembersDialogKind::Discard => {
                let t = self.st().pending.take();
                self.close_dialog(ui);
                if let Some(t) = t {
                    self.go(ui, t);
                }
            }
            MembersDialogKind::Delete => self.delete(ui),
        }
    }

    // ------------------------------------------------------------ 畫面的衍生內容

    fn render_header(&self, ui: &MainWindow) {
        let api = ui.global::<MembersApi>();
        let st = self.st();
        let Some(m) = st.original.as_ref().map(|o| &o.member) else {
            api.set_title(if st.mode == Mode::New { "新增成員" } else { "" }.into());
            api.set_badge(SharedString::default());
            api.set_detail(SharedString::default());
            api.set_member_enabled(true);
            return;
        };
        let quota = st.rows.iter().find(|r| r.stored.member.id == m.id).map(|r| &r.quota);
        let cooling = quota.is_some_and(|q| q.cooling_until.is_some());
        let (badge, kind) = match (m.enabled, cooling) {
            (false, _) => ("已停用", BadgeKind::Neutral),
            (true, true) => ("冷卻中", BadgeKind::Warning),
            (true, false) => ("已啟用", BadgeKind::Success),
        };
        api.set_title(m.id.as_str().into());
        api.set_badge(badge.into());
        api.set_badge_kind(kind);
        api.set_detail(quota.map(detail).unwrap_or_default().into());
        api.set_member_enabled(m.enabled);
    }

    fn render_menus(&self, ui: &MainWindow) {
        let api = ui.global::<MembersApi>();
        let f = api.get_form();
        let providers = self.provider_options(&f);
        let models = model_options(&self.modules, &f);
        let at = |v: &[(String, MembersOption)], value: &str| v.iter().position(|(x, _)| x == value).map_or(-1, |i| i as i32);
        api.set_provider_index(at(&providers, &f.provider));
        api.set_model_index(at(&models, &f.model));
        api.set_lite_visible(declared(&self.modules, &f.provider).is_some_and(is_fallback));
        set_options(&providers, api.get_provider_options(), |m| api.set_provider_options(m));
        set_options(&models, api.get_model_options(), |m| api.set_model_options(m));
    }

    fn provider_options(&self, f: &MembersForm) -> Vec<(String, MembersOption)> {
        let st = self.st();
        let own = st.original.as_ref().map(|o| o.member.provider.as_str());
        let used: BTreeSet<&str> = st.rows.iter().map(|r| r.stored.member.provider.as_str()).collect();
        provider_options(&self.modules, f.kind, &f.provider, own, &used)
    }

    /// 參照、金鑰狀態與提醒;認證管理員的狀態在資料執行緒查詢。
    fn render_credential(self: &Arc<Self>, ui: &MainWindow) {
        let api = ui.global::<MembersApi>();
        let f = api.get_form();
        let (reference, mut note, clash, is_new, data, seq) = {
            let mut st = self.st();
            st.status_seq += 1;
            let original = st.original.as_ref().and_then(|o| o.member.credential_ref.as_deref());
            let reference = reference_of(&f, original);
            let me = st.original.as_ref().map(|o| o.member.id.as_str());
            let shared = st
                .rows
                .iter()
                .map(|r| &r.stored.member)
                .filter(|m| Some(m.id.as_str()) != me && reference.is_some() && m.credential_ref == reference)
                .count();
            let twin = reference.as_deref().and_then(|r| case_twin(st.rows.iter().map(|r| &r.stored.member), me.unwrap_or_default(), r));
            let clash = twin.is_some();
            let note = if let Some(other) = twin {
                format!("{}。", twin_text(other))
            } else if f.cred_mode == CRED_BROKEN {
                "資料庫中的參照格式無效,請重新選擇存放方式。".to_owned()
            } else if f.cred_mode == CRED_KEYRING && shared > 0 {
                format!("另有 {shared} 個成員使用同一個參照,更換金鑰會一併影響。")
            } else if original.is_some_and(|o| o.starts_with("keyring:") && reference.as_deref() != Some(o)) {
                "原本的金鑰會留在認證管理員,不會自動刪除。".to_owned()
            } else {
                String::new()
            };
            (reference, note, clash, st.mode == Mode::New, st.data.clone(), st.status_seq)
        };
        let keyring = reference.as_deref().and_then(|r| KeyringRef::parse(r).ok());
        api.set_cred_ref(match (&keyring, f.cred_mode) {
            (Some(_), CRED_KEYRING) => reference.as_deref().unwrap_or_default().into(),
            _ => "keyring:spillway:<名稱>".into(),
        });
        let status = match f.cred_mode {
            CRED_ENV => {
                let name = f.env_name.trim();
                let set = members::valid_env_name(name)
                    && std::env::var_os(name).is_some_and(|v| !v.to_string_lossy().trim().is_empty());
                if set { "此程式讀得到這個變數" } else { "此程式讀不到這個變數" }
            }
            CRED_KEYRING => match (keyring, &self.vault, data) {
                (None, ..) => "尚未儲存",
                (_, None, _) => "此系統沒有認證管理員",
                (_, _, None) => "讀取失敗",
                // 讀到的可能是另一個成員的金鑰
                _ if clash => "無法確認",
                (Some(r), Some(vault), Some(data)) => {
                    let (vault, me, w) = (vault.clone(), self.clone(), ui.as_weak());
                    data.query(
                        move |_| Ok(vault.twin(&r).and_then(|t| Ok((vault.has(&r)?, t)))),
                        move |got| {
                            let Some(ui) = w.upgrade() else { return };
                            if me.st().status_seq != seq {
                                return;
                            }
                            let api = ui.global::<MembersApi>();
                            api.set_key_status(match &got {
                                Ok(Ok((_, Some(_)))) => "無法確認".into(),
                                Ok(Ok((true, None))) => "已儲存".into(),
                                Ok(Ok((false, None))) => "尚未儲存".into(),
                                Ok(Err(e)) => format!("讀取失敗:{e}").into(),
                                Err(e) => format!("讀取失敗:{e}").into(),
                            });
                            if let Ok(Ok((_, Some(other)))) = &got {
                                api.set_cred_note(format!("{}。", leftover_text(other)).into());
                            } else if is_new && matches!(got, Ok(Ok((true, None)))) && api.get_cred_note().is_empty() {
                                api.set_cred_note("認證管理員已有這個參照的金鑰;不輸入新金鑰就會沿用。".into());
                            }
                        },
                    );
                    "讀取中…"
                }
            },
            _ => "",
        };
        if self.vault.is_none() && f.cred_mode == CRED_KEYRING {
            note = "此系統沒有認證管理員,請改用環境變數。".into();
        }
        api.set_key_status(status.into());
        api.set_cred_note(note.into());
    }

    // ------------------------------------------------------------ 表單連動

    /// 以函式改表單,再更新選單。
    fn edit(&self, ui: &MainWindow, f: impl FnOnce(&Self, &mut MembersForm)) {
        let api = ui.global::<MembersApi>();
        let mut form = api.get_form();
        f(self, &mut form);
        api.set_form(form);
        self.render_menus(ui);
    }

    fn fill_name(&self, f: &mut MembersForm) {
        if self.st().auto_name {
            f.model_name = model_id(&self.modules, f).into();
        }
    }

    /// 類型決定後:選第一個可用的供應商與它的第一個模型。
    fn default_source(&self, f: &mut MembersForm) {
        f.provider = SharedString::default();
        let options = self.provider_options(f);
        f.provider = options.iter().find(|(_, o)| !o.disabled).map(|(v, _)| v.as_str()).unwrap_or_default().into();
        self.default_model(f);
    }

    fn default_model(&self, f: &mut MembersForm) {
        f.lite_provider = SharedString::default();
        f.model_text = SharedString::default();
        f.model = model_options(&self.modules, f)[0].0.as_str().into();
        self.model_chosen(f);
    }

    /// 選定模型:能力帶入;「其他」時清空讓使用者填(spec 10.2)。
    fn model_chosen(&self, f: &mut MembersForm) {
        let chosen = current_model(&self.modules, f);
        set_caps(f, chosen.map(|m| &m.capabilities).unwrap_or(&Map::new()));
        if let Some(m) = chosen.filter(|_| declared(&self.modules, &f.provider).is_some_and(is_fallback)) {
            f.lite_provider = m.provider.as_deref().unwrap_or(f.provider.as_str()).into();
        }
        self.fill_name(f);
    }

    fn pick_kind(self: &Arc<Self>, ui: &MainWindow, kind: i32) {
        let mut f = form(ui);
        // 各類型的專屬欄位不同:先合回 params 再依新類型拆開,不丟設定
        let params = match compose_params(&f) {
            Ok(p) => p,
            Err(e) => return say(ui, &e, true),
        };
        f.kind = kind;
        split_params(&mut f, params);
        self.default_source(&mut f);
        let before = f.cred_mode;
        if !self.st().cred_touched {
            f.cred_mode = if kind == 1 { CRED_KEYRING } else { CRED_NONE };
        }
        let mode = f.cred_mode;
        ui.global::<MembersApi>().set_form(f);
        if mode != before {
            self.reset_key_input(ui, mode);
        }
        self.render_menus(ui);
        self.render_credential(ui);
    }

    fn pick_provider(&self, ui: &MainWindow, i: i32) {
        let options = self.provider_options(&form(ui));
        if let Some((value, _)) = usize::try_from(i).ok().and_then(|i| options.get(i)).filter(|(_, o)| !o.disabled) {
            self.edit(ui, |me, f| {
                f.provider = value.as_str().into();
                me.default_model(f);
            });
        }
    }

    fn pick_model(&self, ui: &MainWindow, i: i32) {
        let options = model_options(&self.modules, &form(ui));
        if let Some((value, _)) = usize::try_from(i).ok().and_then(|i| options.get(i)) {
            self.edit(ui, |me, f| {
                f.model = value.as_str().into();
                me.model_chosen(f);
            });
        }
    }

    fn pick_cred(self: &Arc<Self>, ui: &MainWindow, mode: i32) {
        self.st().cred_touched = true;
        self.edit(ui, |_, f| f.cred_mode = mode);
        self.reset_key_input(ui, mode);
        self.render_credential(ui);
    }

    /// 憑證方式改變:之前輸入的金鑰不保留;新增時直接打開輸入框。
    fn reset_key_input(&self, ui: &MainWindow, mode: i32) {
        let is_new = {
            let mut st = self.st();
            st.key_entered = false;
            st.mode == Mode::New
        };
        drop_typed_key(ui);
        ui.global::<MembersApi>().set_key_open(is_new && mode == CRED_KEYRING);
    }

    // ------------------------------------------------------------ 寫入

    fn set_busy(&self, ui: &MainWindow, busy: bool) {
        self.st().busy = busy;
        ui.global::<MembersApi>().set_busy(busy);
    }

    /// 套用。回傳 true 表示已送出(畫面清空金鑰輸入框);表單錯誤時回 false,輸入保留。
    fn apply(self: &Arc<Self>, ui: &MainWindow, typed: &str) -> bool {
        let api = ui.global::<MembersApi>();
        let f = api.get_form();
        // 畫面的清空是延後執行的;key_entered 同步歸零,擋下不屬於這張表單的金鑰
        let entered = self.st().key_entered;
        let typed = if entered && api.get_key_open() && f.cred_mode == CRED_KEYRING { typed } else { "" };
        if !typed.is_empty() && typed.trim().is_empty() {
            say(ui, "金鑰不可只有空白", true);
            return false;
        }
        let key = (!typed.is_empty()).then(|| Secret::new(typed.trim().to_owned()));
        let (member, original, data, unchanged) = {
            let st = self.st();
            if st.busy || st.mode == Mode::Closed {
                return false;
            }
            let unchanged = st.mode == Mode::Edit && f == st.baseline;
            if unchanged && key.is_none() {
                drop(st);
                say(ui, "沒有變更", false);
                return false;
            }
            let Some(data) = st.data.clone() else {
                drop(st);
                say(ui, "資料服務未啟動,無法套用", true);
                return false;
            };
            match build(&f, &st.baseline, st.original.as_ref(), &self.modules) {
                Ok(m) => (m, st.original.clone(), data, unchanged),
                Err(e) => {
                    drop(st);
                    say(ui, &e, true);
                    return false;
                }
            }
        };
        // 選單上停用的供應商(已有 1 個的 single 模組、不可用的模組)不能送出;既有成員的原值除外
        let disabled = self.provider_options(&f).into_iter().find(|(v, o)| *v == *f.provider && o.disabled);
        if let Some((_, o)) = disabled {
            say(ui, &format!("供應商不可用:{}", o.note), true);
            return false;
        }
        if key.is_some() && self.vault.is_none() {
            say(ui, "此系統沒有認證管理員,請改用環境變數", true);
            return false;
        }
        self.set_busy(ui, true);
        self.st().key_entered = false;
        say(ui, "套用中…", false);
        let had_key = key.is_some();
        let key_written = Arc::new(AtomicBool::new(false));
        let (vault, modules, flag) = (self.vault.clone(), self.modules.clone(), key_written.clone());
        let (me, w) = (self.clone(), ui.as_weak());
        data.write(
            Domain::Members,
            move |tx| {
                match &original {
                    None => members::insert(tx, &member, &modules),
                    Some(o) => members::update(tx, o, &member, &modules),
                }
                .map_err(data_error)?;
                let saved = members::load(tx, &member.id)?.ok_or_else(|| data_error(MemberError::NotFound))?;
                // 新的參照與更換金鑰才擋;既有成員的其他欄位照常可改
                let before = original.as_ref().and_then(|o| o.member.credential_ref.as_ref());
                if let Some(r) = saved.member.credential_ref.as_ref().filter(|r| key.is_some() || before != Some(*r)) {
                    let all = members::list(tx)?;
                    if let Some(other) = case_twin(all.iter().map(|s| &s.member), &member.id, r) {
                        return Err(DataError::Invalid(format!("未套用:{}", twin_text(other))));
                    }
                    // 讀不到時不擋:有輸入金鑰的話,寫入時會回報同樣的錯誤
                    let left = KeyringRef::parse(r).ok().zip(vault.as_ref()).and_then(|(r, v)| v.twin(&r).ok().flatten());
                    if let Some(other) = left {
                        return Err(DataError::Invalid(format!("未套用:{}", leftover_text(&other))));
                    }
                }
                // 金鑰最後寫:失敗時資料庫回滾,不會留下指向不存在金鑰的參照(決策 8)
                let mut clean = true;
                if let Some(key) = &key {
                    let r = member.credential_ref.as_deref().and_then(|r| KeyringRef::parse(r).ok());
                    let (Some(r), Some(vault)) = (r, &vault) else {
                        return Err(DataError::Invalid("沒有可寫入的認證管理員參照".into()));
                    };
                    clean = vault
                        .replace(&r, key)
                        .map_err(|e| DataError::Invalid(format!("金鑰未儲存,成員設定也未變更:{e}")))?;
                    flag.store(true, Ordering::SeqCst);
                }
                Ok((saved, clean))
            },
            move |r| {
                let Some(ui) = w.upgrade() else { return };
                me.set_busy(&ui, false);
                match r {
                    Ok((saved, clean)) => {
                        me.open(&ui, saved);
                        say(&ui, if clean { "已套用" } else { "已套用;舊金鑰的副本未能從認證管理員清除" }, !clean);
                    }
                    Err(e) => {
                        let mut text = e.to_string();
                        if key_written.load(Ordering::SeqCst) && unchanged {
                            // 沒有別的設定要存,再按「套用」也不會做任何事
                            text = format!("金鑰已更新;成員設定沒有變更(資料庫回報:{text})");
                        } else if key_written.load(Ordering::SeqCst) {
                            text = format!("金鑰已更新,但成員設定未儲存,請再按一次「套用」({text})");
                        } else if had_key {
                            text.push_str(";金鑰請重新輸入");
                        }
                        me.st().failed = true;
                        me.render_credential(&ui);
                        say(&ui, &text, true);
                        me.refresh(&ui);
                    }
                }
            },
        );
        true
    }

    fn toggle_enabled(self: &Arc<Self>, ui: &MainWindow) {
        let (id, enable, data) = {
            let st = self.st();
            match (&st.original, &st.data) {
                (Some(o), Some(d)) if !st.busy => (o.member.id.clone(), !o.member.enabled, d.clone()),
                _ => return,
            }
        };
        self.set_busy(ui, true);
        let (me, w) = (self.clone(), ui.as_weak());
        data.write(
            Domain::Members,
            move |tx| {
                members::set_enabled(tx, &id, enable)?;
                members::load(tx, &id)?.ok_or_else(|| data_error(MemberError::NotFound))
            },
            move |r| {
                let Some(ui) = w.upgrade() else { return };
                me.set_busy(&ui, false);
                match r {
                    Ok(saved) => {
                        // 只有 enabled 不同:更新比對基準,編輯中的內容照舊可以套用。其他欄位也不同就保留舊基準,套用時會擋下
                        let mut st = me.st();
                        if let Some(o) = &mut st.original {
                            let mut expected = o.clone();
                            expected.member.enabled = saved.member.enabled;
                            if expected == saved {
                                *o = saved;
                            }
                        }
                        drop(st);
                        me.render_header(&ui);
                        say(&ui, if enable { "已啟用" } else { "已停用" }, false);
                    }
                    Err(e) => {
                        say(&ui, &e.to_string(), true);
                        me.refresh(&ui);
                    }
                }
            },
        );
    }

    fn ask_delete(self: &Arc<Self>, ui: &MainWindow) {
        let (id, data) = {
            let st = self.st();
            match (&st.original, &st.data) {
                (Some(o), Some(d)) if !st.busy => (o.member.id.clone(), d.clone()),
                _ => return,
            }
        };
        if ui.global::<MembersApi>().get_dialog() != MembersDialogKind::None {
            return;
        }
        self.set_busy(ui, true);
        let vault = self.vault.clone();
        let (me, w, key) = (self.clone(), ui.as_weak(), id.clone());
        data.query(
            move |c| {
                let routes = members::route_usage(c, &key)?;
                let only = own_keyring_ref(c, &key)?;
                let offered = matches!((only, &vault), (Some(r), Some(v)) if v.has(&r) == Ok(true) && v.twin(&r) == Ok(None));
                Ok((routes, offered))
            },
            move |r| {
                let Some(ui) = w.upgrade() else { return };
                me.set_busy(&ui, false);
                let api = ui.global::<MembersApi>();
                match r {
                    Ok((routes, offered)) => {
                        api.set_dialog_title(format!("刪除成員 {id}").into());
                        api.set_dialog_text(
                            format!("會一併刪除:tag、額度、冷卻,以及 {routes} 個 route 中的排序。帳本紀錄保留。").into(),
                        );
                        api.set_delete_key_offered(offered);
                        api.set_delete_key(false);
                        api.set_dialog(MembersDialogKind::Delete);
                    }
                    Err(e) => say(&ui, &e.to_string(), true),
                }
            },
        );
    }

    fn delete(self: &Arc<Self>, ui: &MainWindow) {
        let api = ui.global::<MembersApi>();
        let drop_key = api.get_delete_key_offered() && api.get_delete_key();
        let (id, data) = {
            let st = self.st();
            match (&st.original, &st.data) {
                (Some(o), Some(d)) if !st.busy => (o.member.id.clone(), d.clone()),
                _ => return,
            }
        };
        self.set_busy(ui, true);
        let key_gone = Arc::new(AtomicBool::new(false));
        let (vault, flag, target) = (self.vault.clone(), key_gone.clone(), id.clone());
        let (me, w) = (self.clone(), ui.as_weak());
        data.write(
            [Domain::Members, Domain::Routes],
            move |tx| {
                // 交易內重查:確認視窗開著的期間,別的成員可能開始使用同一個參照
                let only = if drop_key { own_keyring_ref(tx, &target)? } else { None };
                if !members::delete(tx, &target)? {
                    return Err(data_error(MemberError::NotFound));
                }
                if let (Some(r), Some(vault)) = (&only, &vault) {
                    vault.remove(r).map_err(|e| DataError::Invalid(format!("金鑰刪除失敗,成員未刪除:{e}")))?;
                    flag.store(true, Ordering::SeqCst);
                }
                Ok(only.is_some())
            },
            move |r| {
                let Some(ui) = w.upgrade() else { return };
                me.set_busy(&ui, false);
                me.close_dialog(&ui);
                match r {
                    Ok(key_removed) => {
                        me.close(&ui);
                        let tail = match (drop_key, key_removed) {
                            (true, true) => ",金鑰也已刪除",
                            (true, false) => ";金鑰仍被其他成員使用,未刪除",
                            _ => "",
                        };
                        say(&ui, &format!("已刪除成員 {id}{tail}"), false);
                    }
                    Err(e) => {
                        let head = if key_gone.load(Ordering::SeqCst) { "金鑰已刪除,但成員未刪除:" } else { "" };
                        say(&ui, &format!("{head}{e}"), true);
                        me.refresh(&ui);
                    }
                }
            },
        );
    }
}

fn leftover_text(other: &str) -> String {
    format!("認證管理員還有帳號 {other} 的金鑰,只差大小寫,Windows 會把它當成這個成員的;請先在 Windows 認證管理員刪除,或改用其他名稱、環境變數")
}

/// 成員的認證管理員參照;不是 `keyring:`、還有其他成員使用或只差大小寫時回 `None`。
fn own_keyring_ref(c: &spillway_core::rusqlite::Connection, id: &str) -> DataResult<Option<KeyringRef>> {
    let Some(r) = members::load(c, id)?.and_then(|s| s.member.credential_ref) else { return Ok(None) };
    let all = members::list(c)?;
    if members::ref_users(c, &r, id)? > 0 || case_twin(all.iter().map(|s| &s.member), id, &r).is_some() {
        return Ok(None);
    }
    Ok(KeyringRef::parse(&r).ok())
}

/// 認證管理員參照與 `r` 只差大小寫的其他成員。Windows 讀取認證項目時不分大小寫,兩者會讀到彼此的金鑰。
fn case_twin<'a>(mut all: impl Iterator<Item = &'a Member>, id: &str, r: &str) -> Option<&'a str> {
    if !r.starts_with("keyring:") {
        return None;
    }
    let folded = r.to_lowercase();
    all.find(|m| m.id != id && m.credential_ref.as_deref().is_some_and(|x| x != r && x.to_lowercase() == folded))
        .map(|m| m.id.as_str())
}

fn twin_text(other: &str) -> String {
    format!("認證管理員的帳號與成員 {other} 只差大小寫,Windows 會讀到彼此的金鑰;請改用其他名稱或環境變數")
}

// ================================================================ 純函式:檢視模型

fn form(ui: &MainWindow) -> MembersForm {
    ui.global::<MembersApi>().get_form()
}

/// 通知畫面清空金鑰輸入框(內容只在畫面元件中,這裡拿不到也不需要拿)。
fn drop_typed_key(ui: &MainWindow) {
    let api = ui.global::<MembersApi>();
    api.set_key_round(api.get_key_round().wrapping_add(1));
}

fn say(ui: &MainWindow, text: &str, error: bool) {
    let api = ui.global::<MembersApi>();
    api.set_message(text.into());
    api.set_message_error(error);
}

fn data_error(e: MemberError) -> DataError {
    match e {
        MemberError::Sql(e) => e.into(),
        e => DataError::Invalid(error_text(&e)),
    }
}

/// 使用者看的錯誤文字:欄位路徑換成畫面上的名稱。
fn error_text(e: &MemberError) -> String {
    let MemberError::Invalid { field, message } = e else {
        return match e {
            MemberError::Conflict => "此成員已被別處修改,未套用。按「取消」載入最新內容後再編輯".into(),
            e => e.to_string(),
        };
    };
    let label = match field.as_str() {
        "id" => "名稱",
        "model_name" => "對外模型名",
        "kind" => "類型",
        "provider" => "供應商",
        "model" => "模型",
        "tags" => "Tag",
        "credential_ref" => "憑證",
        "budget.limit_amount" => "上限",
        "budget.reset_anchor" => "重置日",
        "capabilities.ctx" => "Context 長度",
        other => other,
    };
    format!("{label}:{message}")
}

fn usd(x: f64) -> String {
    format!("{}${:.2}", if x < 0.0 { "-" } else { "" }, x.abs())
}

fn item(r: &Row) -> MembersItem {
    let (state, note) = if !r.stored.member.enabled {
        (2, "停用".to_owned())
    } else if r.quota.cooling_until.is_some() {
        (1, "冷卻".to_owned())
    } else {
        (0, r.quota.remaining.map(usd).unwrap_or_default())
    };
    MembersItem { id: r.stored.member.id.as_str().into(), note: note.into(), state }
}

/// `2026-12-07 10:00 UTC`(額度模組的時間一律為 UTC)。
fn utc(t: OffsetDateTime) -> String {
    format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", t.year(), u8::from(t.month()), t.day(), t.hour(), t.minute())
}

fn detail(q: &MemberQuota) -> String {
    let mut parts = Vec::new();
    if let Some(until) = q.cooling_until {
        let why = match q.cooling_reason.as_deref() {
            Some("quota_exhausted") => "額度用完",
            Some("rate_limited") => "限流",
            _ => "未知原因",
        };
        parts.push(format!("冷卻至 {}({why})", utc(until)));
    }
    let span = if q.period_start.is_some() { "本期" } else { "累計" };
    parts.push(format!("{span}已用 {}", usd(q.period_spend)));
    if let Some(r) = q.remaining {
        parts.push(format!("剩餘 {}", usd(r)));
        if let Some(next) = q.next_reset {
            parts.push(format!("{} 重置", utc(next)));
        }
    }
    parts.join(" · ")
}

fn set_options(new: &[(String, MembersOption)], old: ModelRc<MembersOption>, set: impl FnOnce(ModelRc<MembersOption>)) {
    use slint::Model;
    // 內容相同就不換模型:開著的選單不會被清單更新打斷
    if !old.iter().eq(new.iter().map(|(_, o)| o.clone())) {
        set(ModelRc::new(VecModel::from(new.iter().map(|(_, o)| o.clone()).collect::<Vec<_>>())));
    }
}

// ================================================================ 純函式:選單

fn kind_name(kind: i32) -> &'static str {
    usize::try_from(kind).ok().and_then(|i| KINDS.get(i)).copied().unwrap_or("api")
}

fn declared<'a>(modules: &'a [Module], provider: &str) -> Option<&'a Module> {
    modules.iter().find(|m| m.providers.iter().any(|p| p == provider))
}

fn is_fallback(m: &Module) -> bool {
    !m.fallback_for_kinds.is_empty()
}

/// 供應商選單:支援所選類型的可用模組,加上全部不可用的模組(停用並顯示原因)。
/// `own` 是編輯中成員原本的供應商(不停用);`used` 是現有成員的供應商。
fn provider_options(
    modules: &[Module],
    kind: i32,
    current: &str,
    own: Option<&str>,
    used: &BTreeSet<&str>,
) -> Vec<(String, MembersOption)> {
    let kind = kind_name(kind);
    let mut out = Vec::new();
    for m in modules.iter().filter(|m| m.unavailable.is_some() || m.kinds.iter().any(|k| k == kind)) {
        for p in &m.providers {
            let is_own = own == Some(p);
            let (note, disabled) = match &m.unavailable {
                Some(why) => (format!("模組不可用:{why}"), !is_own),
                None if m.cardinality == Cardinality::Single && used.contains(p.as_str()) && !is_own => {
                    ("已有 1 個,僅限 1 個".into(), true)
                }
                None => (String::new(), false),
            };
            out.push((p.clone(), MembersOption { text: p.as_str().into(), note: note.into(), disabled }));
        }
    }
    if !current.is_empty() && !out.iter().any(|(p, _)| p == current) {
        let note = match members::module_for(modules, kind, current) {
            Ok(_) => String::new(),
            Err(why) => why,
        };
        let disabled = own != Some(current);
        out.push((current.to_owned(), MembersOption { text: current.into(), note: note.into(), disabled }));
    }
    out
}

/// 模型的選單值:後備模組的同名模型可屬於不同 provider,所以連 provider 一起當鍵。
fn model_key(m: &Model) -> String {
    format!("{}|{}", m.provider.as_deref().unwrap_or_default(), m.id)
}

/// 目前供應商可選的模型。local 沒有靜態清單(決策 3:執行期查詢等 adapter 移植),只能手動輸入。
fn models<'a>(modules: &'a [Module], f: &MembersForm) -> &'a [Model] {
    match declared(modules, &f.provider) {
        Some(m) if m.unavailable.is_none() && f.kind != LOCAL => &m.models,
        _ => &[],
    }
}

fn model_options(modules: &[Module], f: &MembersForm) -> Vec<(String, MembersOption)> {
    let option = |text: String| MembersOption { text: text.into(), ..Default::default() };
    let mut out: Vec<_> =
        models(modules, f).iter().map(|m| (model_key(m), option(format!("{}({})", m.label, m.id)))).collect();
    out.push((OTHER.to_owned(), option("其他(手動輸入)".into())));
    out
}

fn current_model<'a>(modules: &'a [Module], f: &MembersForm) -> Option<&'a Model> {
    models(modules, f).iter().find(|m| model_key(m) == *f.model)
}

fn model_id(modules: &[Module], f: &MembersForm) -> String {
    match current_model(modules, f) {
        Some(m) => m.id.clone(),
        None => f.model_text.trim().to_owned(),
    }
}

// ================================================================ 純函式:表單與成員互轉

/// `1000000` → `1,000,000`。
fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// 去掉千分位逗號。逗號不在千分位(例如把 `1,5` 當成 1.5)時回 `None`,不猜使用者的意思。
fn ungrouped(text: &str) -> Option<String> {
    let whole = text.split_once('.').map_or(text, |(w, _)| w);
    let mut groups = whole.split(',');
    let first = groups.next().unwrap_or_default();
    let digits = |g: &str| g.bytes().all(|b| b.is_ascii_digit());
    let placed = (1..=3).contains(&first.len()) && !first.starts_with('0') && digits(first) && groups.all(|g| g.len() == 3 && digits(g));
    (!text.contains(',') || (placed && !text[whole.len()..].contains(','))).then(|| text.replace(',', ""))
}

fn set_caps(f: &mut MembersForm, caps: &Map<String, Value>) {
    let flag = |k: &str| caps.get(k) == Some(&Value::Bool(true));
    let effort = |e: &str| caps.get("efforts").and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x == e));
    f.ctx = caps.get("ctx").and_then(Value::as_u64).map(grouped).unwrap_or_default().into();
    (f.tools, f.vision) = (flag("tools"), flag("vision"));
    (f.effort_none, f.effort_low, f.effort_medium) = (effort("none"), effort("low"), effort("medium"));
    (f.effort_high, f.effort_max) = (effort("high"), effort("max"));
}

fn efforts(f: &MembersForm) -> [bool; 5] {
    [f.effort_none, f.effort_low, f.effort_medium, f.effort_high, f.effort_max]
}

/// 上限的顯示:兩位小數能精確表示時用兩位,否則原樣,避免顯示後存回不同的值。
fn amount(x: f64) -> String {
    let short = format!("{x:.2}");
    if short.parse() == Ok(x) { short } else { x.to_string() }
}

/// 每行一個的參數清單;空清單、含空白行或換行的項目無法用多行文字表示,回 `None`(留在進階 params)。
fn lines_of(v: &Value) -> Option<String> {
    let items: Vec<&str> = v.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
    let plain = |s: &&str| !s.trim().is_empty() && !s.contains(['\n', '\r']);
    (!items.is_empty() && items.iter().all(plain)).then(|| items.join("\n"))
}

fn to_lines(text: &str) -> Option<Value> {
    let items: Vec<Value> = text.lines().filter(|l| !l.trim().is_empty()).map(Value::from).collect();
    (!items.is_empty()).then_some(Value::Array(items))
}

/// 把 params 分到專屬欄位與「進階 params」。值的形狀不符專屬欄位時(例如 `timeout: null`)留在進階。
fn split_params(f: &mut MembersForm, mut params: Map<String, Value>) {
    let mut take = |key: &str, show: fn(&Value) -> Option<String>| -> SharedString {
        let text = params.get(key).and_then(show);
        if text.is_some() {
            params.remove(key);
        }
        text.unwrap_or_default().into()
    };
    let cli = f.kind == CLI;
    (f.upstream, f.extra_args, f.effort_args, f.timeout, f.concurrency) = Default::default();
    if cli {
        f.extra_args = take("extra_args", lines_of);
        f.effort_args = take("effort_args", lines_of);
        f.timeout = take("timeout", |v| v.as_f64().filter(|x| *x > 0.0).map(|_| v.to_string()));
        f.concurrency = take("max_concurrency", |v| v.as_u64().filter(|n| *n >= 1).map(|n| n.to_string()));
    } else {
        f.upstream = take("api_base", |v| v.as_str().filter(|s| !s.is_empty() && s.trim() == *s).map(str::to_owned));
    }
    f.advanced = match params.is_empty() {
        true => SharedString::default(),
        false => serde_json::to_string_pretty(&params).unwrap_or_default().into(),
    };
}

/// `split_params` 的反向。錯誤訊息不含輸入內容。
fn compose_params(f: &MembersForm) -> Result<Map<String, Value>, String> {
    let text = f.advanced.trim();
    let mut map = match text {
        "" => Map::new(),
        _ => match serde_json::from_str(text) {
            Ok(Value::Object(m)) => m,
            Ok(_) => return Err("進階 params 必須是 JSON 物件".into()),
            Err(e) => return Err(format!("進階 params 不是合法的 JSON(第 {} 行)", e.line())),
        },
    };
    let mut put = |key: &str, label: &str, v: Option<Value>| match v {
        None => Ok(()),
        Some(_) if map.contains_key(key) => Err(format!("「{label}」與進階 params 的 {key} 重複,請只留一處")),
        Some(v) => {
            map.insert(key.to_owned(), v);
            Ok(())
        }
    };
    if f.kind == CLI {
        put("extra_args", "附加參數", to_lines(&f.extra_args))?;
        put("effort_args", "Effort 參數", to_lines(&f.effort_args))?;
        let timeout = f.timeout.trim();
        if !timeout.is_empty() {
            let n = serde_json::from_str::<Number>(timeout).ok().filter(|n| n.as_f64().is_some_and(|x| x > 0.0));
            put("timeout", "逾時", Some(n.ok_or("逾時必須是大於 0 的數字(秒)")?.into()))?;
        }
        let limit = f.concurrency.trim();
        if !limit.is_empty() {
            let n = limit.parse::<u64>().ok().filter(|n| *n >= 1);
            put("max_concurrency", "同時執行上限", Some(n.ok_or("同時執行上限必須是正整數")?.into()))?;
        }
    } else {
        let url = f.upstream.trim();
        put("api_base", "上游網址", (!url.is_empty()).then(|| url.into()))?;
    }
    Ok(map)
}

fn param_fields(f: &MembersForm) -> (i32, [&str; 6]) {
    (f.kind, [&f.upstream, &f.extra_args, &f.effort_args, &f.timeout, &f.concurrency, &f.advanced])
}

fn form_of(m: &Member, modules: &[Module]) -> MembersForm {
    let mut f = MembersForm {
        kind: KINDS.iter().position(|k| *k == m.kind).unwrap_or(1) as i32,
        id: m.id.as_str().into(),
        model_name: m.model_name.as_str().into(),
        tags: m.tags.join(", ").into(),
        ..Default::default()
    };
    // 沒有模組宣告的供應商由後備模組處理:選單顯示後備模組,原值放在「LiteLLM provider」
    match (declared(modules, &m.provider), members::module_for(modules, &m.kind, &m.provider)) {
        (None, Ok(fallback)) => {
            f.provider = fallback.providers.first().map(String::as_str).unwrap_or_default().into();
            f.lite_provider = m.provider.as_str().into();
        }
        (found, _) => {
            f.provider = m.provider.as_str().into();
            if found.is_some_and(is_fallback) {
                f.lite_provider = m.provider.as_str().into();
            }
        }
    }
    let known = models(modules, &f).iter().find(|x| x.id == m.model && x.provider.as_ref().is_none_or(|p| *p == m.provider));
    match known {
        Some(x) => f.model = model_key(x).into(),
        None => (f.model, f.model_text) = (OTHER.into(), m.model.as_str().into()),
    }
    set_caps(&mut f, &m.capabilities);
    if let Some(b) = &m.budget {
        f.budget_type = BUDGETS.iter().position(|x| *x == b.kind).unwrap_or(0) as i32;
        f.window = WINDOWS.iter().position(|x| *x == b.window).unwrap_or(0) as i32;
        f.limit = b.limit_amount.map(amount).unwrap_or_default().into();
        f.anchor = b.reset_anchor.map(|a| a.to_string()).unwrap_or_default().into();
    }
    match m.credential_ref.as_deref() {
        None => f.cred_mode = CRED_NONE,
        Some(r) if !members::valid_ref(r) => f.cred_mode = CRED_BROKEN,
        Some(r) => match r.strip_prefix("env:") {
            Some(name) => (f.cred_mode, f.env_name) = (CRED_ENV, name.into()),
            None => f.cred_mode = CRED_KEYRING,
        },
    }
    split_params(&mut f, m.params.clone());
    f
}

/// 表單目前代表的參照。既有的 `keyring:` 參照沿用,否則為 `keyring:spillway:<名稱>`(決策 9)。
fn reference_of(f: &MembersForm, original: Option<&str>) -> Option<String> {
    match f.cred_mode {
        CRED_KEYRING => match original.filter(|r| KeyringRef::parse(r).is_ok()) {
            Some(r) => Some(r.to_owned()),
            None => Some(f.id.trim()).filter(|id| !id.is_empty()).map(|id| format!("keyring:spillway:{id}")),
        },
        CRED_ENV => Some(format!("env:{}", f.env_name.trim())),
        _ => None,
    }
}

/// 表單 → 成員。沒改過的部分沿用原值(含表單沒有欄位的鍵);錯誤訊息不含可能是金鑰的輸入。
fn build(f: &MembersForm, base: &MembersForm, original: Option<&Stored>, modules: &[Module]) -> Result<Member, String> {
    let old = original.map(|o| &o.member);
    let id = old.map_or_else(|| f.id.trim().to_owned(), |m| m.id.clone());
    if id.is_empty() {
        return Err("請填寫名稱".into());
    }
    if f.provider.is_empty() {
        return Err("請選擇可用的供應商".into());
    }
    let lite = f.lite_provider.trim();
    let provider = match declared(modules, &f.provider) {
        Some(m) if is_fallback(m) && !lite.is_empty() => lite,
        _ => f.provider.as_str(),
    };
    let model = model_id(modules, f);
    if model.is_empty() {
        return Err("請選擇或輸入模型".into());
    }
    let model_name = f.model_name.trim();
    if model_name.is_empty() {
        return Err("請填寫對外模型名".into());
    }
    if f.kind == LOCAL && f.upstream.trim().is_empty() {
        return Err("local 成員必須填寫上游網址".into());
    }
    // 沒改過就沿用原值:再解析一次可能改變浮點數的最後一位,原文會被重寫
    let params = match old {
        Some(m) if param_fields(f) == param_fields(base) => m.params.clone(),
        _ => compose_params(f)?,
    };

    let mut capabilities = old.map(|m| m.capabilities.clone()).unwrap_or_default();
    let changed = |same: bool| old.is_none() || !same;
    if changed(f.ctx == base.ctx) {
        match f.ctx.trim() {
            "" => {
                capabilities.remove("ctx");
            }
            t => {
                let n = ungrouped(t).and_then(|t| t.parse::<u64>().ok()).filter(|n| *n >= 1).ok_or("Context 長度必須是正整數")?;
                capabilities.insert("ctx".into(), n.into());
            }
        }
    }
    if changed(f.tools == base.tools) {
        capabilities.insert("tools".into(), f.tools.into());
    }
    if changed(f.vision == base.vision) {
        capabilities.insert("vision".into(), f.vision.into());
    }
    if changed(efforts(f) == efforts(base)) {
        let on: Vec<&str> = members::EFFORTS.iter().zip(efforts(f)).filter(|(_, on)| *on).map(|(e, _)| *e).collect();
        capabilities.insert("efforts".into(), on.into());
    }

    let same_budget = (f.budget_type, f.window, &f.limit, &f.anchor) == (base.budget_type, base.window, &base.limit, &base.anchor);
    let budget = match old {
        Some(m) if same_budget => m.budget.clone(),
        _ => build_budget(f)?,
    };
    let tags = match old {
        Some(m) if f.tags == base.tags => m.tags.clone(), // 含逗號的 tag 未改時保留
        _ => {
            let set: BTreeSet<&str> = f.tags.split(TAG_SEPARATORS).map(str::trim).filter(|t| !t.is_empty()).collect();
            set.into_iter().map(str::to_owned).collect()
        }
    };
    let credential_ref = match old {
        Some(m) if f.cred_mode == base.cred_mode && f.env_name == base.env_name => m.credential_ref.clone(),
        _ => {
            if f.cred_mode == CRED_ENV && !members::valid_env_name(f.env_name.trim()) {
                return Err("環境變數名稱只可含英文字母、數字與底線,且不可以數字開頭".into());
            }
            reference_of(&MembersForm { id: id.as_str().into(), ..f.clone() }, old.and_then(|m| m.credential_ref.as_deref()))
        }
    };
    let m = Member {
        id,
        model_name: model_name.to_owned(),
        kind: kind_name(f.kind).to_owned(),
        provider: provider.to_owned(),
        model,
        params,
        credential_ref,
        capabilities,
        enabled: old.is_none_or(|m| m.enabled),
        tags,
        budget,
    };
    reject_pasted_key(&m, old)?;
    members::validate(&m).map_err(|e| error_text(&e))?;
    Ok(m)
}

/// 金鑰誤貼到一般欄位會以明文存入,所以擋下(比 Python 版嚴格)。只看新增或改過的值;訊息不含輸入內容。
fn reject_pasted_key(m: &Member, old: Option<&Member>) -> Result<(), String> {
    let fields = [
        ("名稱", &m.id, old.map(|o| &o.id)),
        ("對外模型名", &m.model_name, old.map(|o| &o.model_name)),
        ("供應商", &m.provider, old.map(|o| &o.provider)),
        ("模型", &m.model, old.map(|o| &o.model)),
    ];
    let field = fields.iter().find(|(_, new, before)| *before != Some(*new) && members::looks_secret(new)).map(|f| f.0);
    let tag = || m.tags.iter().any(|t| !old.is_some_and(|o| o.tags.contains(t)) && members::looks_secret(t)).then_some("Tag");
    match field.or_else(tag) {
        Some(label) => Err(format!("{label}:疑似金鑰,請改填在憑證欄位")),
        None => Ok(()),
    }
}

fn build_budget(f: &MembersForm) -> Result<Option<Budget>, String> {
    let pick = |list: &[&str], i: i32| usize::try_from(i).ok().and_then(|i| list.get(i)).map(|s| (*s).to_owned());
    let kind = pick(&BUDGETS, f.budget_type).unwrap_or_default();
    if f.budget_type == 0 {
        return Ok(None);
    }
    let window = pick(&WINDOWS, f.window).unwrap_or_default();
    let limit_amount = match f.limit.trim() {
        "" => None,
        // + 0.0:把 -0 正規化成 0
        t => Some(ungrouped(t).and_then(|t| t.parse::<f64>().ok()).filter(|x| x.is_finite() && *x >= 0.0).ok_or("上限必須是 0 以上的數字")? + 0.0),
    };
    let reset_anchor = match f.anchor.trim() {
        t if f.window == 0 && !t.is_empty() => {
            Some(t.parse::<i64>().ok().filter(|a| (1..=28).contains(a)).ok_or("重置日必須是 1–28 的整數")?)
        }
        _ => None,
    };
    Ok(Some(Budget { kind, limit_amount, window, reset_anchor }))
}
