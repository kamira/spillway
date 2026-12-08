//! D-3 Route 與群組的控制器(CHG-20261207-02 T5、T6)。歸屬:D-3 Route 與群組 的分頁 CHG——只有該 CHG 修改本檔。
//!
//! - [`RouteDraft`]:編輯中的 route(純邏輯,不碰畫面與資料庫);拖曳、選單與按鈕共用同一組 [`Edit`]。
//! - `Inner`:畫面狀態與流程。會離開目前內容的動作一律經 `request`,有未儲存的變更時先詢問。
//! - 資料庫只在資料執行緒存取;`RoutesError` 的訊息含使用者取的名稱,只顯示在畫面,不寫日誌。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use slint::{ComponentHandle, DataTransfer, Model, ModelRc, SharedString, VecModel};
use spillway_core::quota::MemberQuota;
use spillway_core::rusqlite::Connection;
use spillway_core::store::catalog::MemberEntry;
use spillway_core::store::routes::{
    self as store, DryRun, Effort, ExcludeReason, Group, MemberStatus, Mode, OrderEntry, PlannedSlot, Route, RouteSettings, RoutesError, RoutesResult,
    Selector, Target, Weight,
};
use spillway_core::time::OffsetDateTime;

use super::{PageContext, PageController, PageId};
use crate::data::{DataError, DataResult, DataService, Domain};
use crate::view::Page;
use crate::{
    MainWindow, RoutesApi, RoutesCard, RoutesDialogKind, RoutesDryLine, RoutesPreview, RoutesSlot, RoutesView, ViewState,
};

/// 群組也是 MCP 頁的資料。
const GROUP_DOMAINS: [Domain; 2] = [Domain::Routes, Domain::Mcp];

/// 停止輸入多久後才查詢符合的成員。
const PREVIEW_DELAY: Duration = Duration::from_millis(300);

// ================================================================ 草稿

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub id: String,
    pub effort: Option<Effort>,
    pub weight: Weight,
    /// 有手動順序但不在其中(4.3.3);移動過就取消。
    pub unsorted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// 卡片移到 slot `slot`,放在原第 `before` 張之前(`None` = 最後)。
    Card { id: String, slot: usize, before: Option<usize> },
    /// 卡片移到最上方的新 slot(決策 6)。
    NewSlot { id: String },
    /// 整個 slot 移到原第 `to` 個之前(`to` = slot 數表示最後)。
    Slot { from: usize, to: usize },
    Effort { id: String, effort: Option<Effort> },
    Weight { id: String, weight: Weight },
    Settings(RouteSettings),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Content {
    slots: Vec<Vec<Card>>,
    settings: RouteSettings,
    /// 最近一次變更的說明。
    note: String,
}

impl Content {
    fn order(&self) -> Vec<Vec<OrderEntry>> {
        let entry = |c: &Card| OrderEntry { deployment: c.id.clone(), effort: c.effort, weight: c.weight };
        self.slots.iter().map(|s| s.iter().map(entry).collect()).collect()
    }

    fn find(&self, id: &str) -> Option<(usize, usize)> {
        self.slots.iter().enumerate().find_map(|(s, cards)| Some((s, cards.iter().position(|c| c.id == id)?)))
    }

    /// 套用後的內容;動作無效或位置不變時為 `None`。
    fn after(&self, edit: Edit) -> Option<Content> {
        let mut next = self.clone();
        next.note = match edit {
            Edit::Card { id, slot, before } => {
                let (from, at) = self.find(&id)?;
                let mut to = before.unwrap_or(self.slots.get(slot)?.len()).min(self.slots[slot].len());
                if from == slot && (to == at || to == at + 1) {
                    return None;
                }
                if from == slot && to > at {
                    to -= 1;
                }
                let mut card = next.slots[from].remove(at);
                card.unsorted = false;
                next.slots[slot].insert(to, card);
                next.slots.retain(|s| !s.is_empty());
                let shown = next.find(&id)?.0 + 1;
                format!("{id} 已移到 slot {shown}。")
            }
            Edit::NewSlot { id } => {
                let (from, at) = self.find(&id)?;
                if from == 0 && self.slots[0].len() == 1 {
                    return None;
                }
                let mut card = next.slots[from].remove(at);
                card.unsorted = false;
                next.slots.insert(0, vec![card]);
                next.slots.retain(|s| !s.is_empty());
                format!("{id} 已移到新的 slot 1。")
            }
            Edit::Slot { from, to } => {
                if from >= self.slots.len() || to > self.slots.len() || to == from || to == from + 1 {
                    return None;
                }
                let moved = next.slots.remove(from);
                let to = if to > from { to - 1 } else { to };
                next.slots.insert(to, moved);
                format!("Slot {} 已移到第 {} 個。", from + 1, to + 1)
            }
            Edit::Effort { id, effort } => {
                let (s, i) = self.find(&id)?;
                next.slots[s][i].effort = effort;
                format!("{id} 的 effort 已改為{}。", effort.map_or("不指定".into(), |e| format!(" {}", e.as_str())))
            }
            Edit::Weight { id, weight } => {
                let (s, i) = self.find(&id)?;
                next.slots[s][i].weight = weight;
                format!("{id} 的權重已改為{}。", ["高", "中", "低"][index_of(Weight::ALL, weight) as usize])
            }
            Edit::Settings(settings) => {
                next.settings = settings;
                "路由設定已變更。".into()
            }
        };
        Some(next)
    }
}

/// 一條 route 的編輯草稿。
#[derive(Debug, Clone)]
pub struct RouteDraft {
    base: Route,
    /// 載入時各 slot 在路由中的編號(可能不連號);畫面一律從 1 連號。
    numbers: Vec<i64>,
    original: Content,
    now: Content,
    undo: Vec<Content>,
}

impl RouteDraft {
    pub fn new(base: Route, plan: &[PlannedSlot]) -> RouteDraft {
        let card = |e: &spillway_core::store::routes::PlannedEntry| Card {
            id: e.member.id.clone(),
            effort: e.effort,
            weight: e.weight,
            unsorted: e.unsorted,
        };
        let original = Content {
            slots: plan.iter().map(|s| s.entries.iter().map(card).collect()).collect(),
            settings: base.settings.clone(),
            note: String::new(),
        };
        RouteDraft { numbers: plan.iter().map(|s| s.number).collect(), now: original.clone(), original, base, undo: vec![] }
    }

    pub fn base(&self) -> &Route {
        &self.base
    }
    pub fn slots(&self) -> &[Vec<Card>] {
        &self.now.slots
    }
    pub fn settings(&self) -> &RouteSettings {
        &self.now.settings
    }
    pub fn note(&self) -> &str {
        &self.now.note
    }
    /// 套用一個動作;沒有造成變更(含無效的動作)時回 `false`,也不留復原點。
    pub fn apply(&mut self, edit: Edit) -> bool {
        let Some(next) = self.now.after(edit) else { return false };
        if next.slots == self.now.slots && next.settings == self.now.settings {
            return false;
        }
        self.undo.push(std::mem::replace(&mut self.now, next));
        true
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn undo(&mut self) -> bool {
        self.undo.pop().map(|c| self.now = c).is_some()
    }
    /// 回到載入時的內容,不留復原點。
    fn discard(&mut self) {
        self.now = self.original.clone();
        self.undo.clear();
    }
    /// 兩份草稿載入自相同的內容。
    fn same_source(&self, other: &RouteDraft) -> bool {
        (&self.base, &self.numbers, &self.original) == (&other.base, &other.numbers, &other.original)
    }
    pub fn dirty(&self) -> bool {
        self.now.settings != self.original.settings || self.order().is_some()
    }
    /// 要寫入的順序;順序沒有變更時為 `None`(只存設定)。
    pub fn order(&self) -> Option<Vec<Vec<OrderEntry>>> {
        let now = self.now.order();
        (now != self.original.order()).then_some(now)
    }
    /// 路由的 slot 編號對應的畫面編號(1 起)。
    pub fn shown_number(&self, number: i64) -> i64 {
        self.numbers.iter().position(|n| *n == number).map_or(number, |i| i as i64 + 1)
    }
    /// 第 `index` 個 slot 在帳本中的編號;順序已變更時未知。
    pub fn ledger_number(&self, index: usize) -> Option<i64> {
        if self.order().is_some() {
            return None;
        }
        self.numbers.get(index).copied()
    }
}

// ================================================================ 顯示文字

fn kind_text(kind: &str) -> &'static str {
    match kind {
        "cli" => "訂閱 CLI",
        "api" => "API",
        "local" => "local",
        _ => "未知",
    }
}

/// 卡片上的剩餘額度(決策 9);`cooling` 是冷卻期限的本地時間。
pub fn remaining_text(q: &MemberQuota, cooling: Option<&str>) -> String {
    if let Some(until) = cooling {
        return format!("冷卻至 {until}");
    }
    match (q.kind.as_str(), q.remaining) {
        ("local", _) => "無限制".into(),
        ("cli", None) => "不回報".into(),
        (_, None) => "不限".into(),
        (_, Some(_)) if q.budget_type.as_deref() == Some("credit_pool") => format!("{:.0}%", q.ratio * 100.0),
        (_, Some(left)) => format!("${:.2}", left.max(0.0)),
    }
}

/// 試算結果的文字列:(標題, 內容)。slot 編號換成畫面上的連號。
pub fn dry_run_lines(run: &DryRun, draft: &RouteDraft) -> Vec<(String, String)> {
    let mut out = vec![("第一順位".to_owned(), run.first().unwrap_or("沒有可用的成員").to_owned())];
    for slot in &run.slots {
        let entry = |e: &store::DryRunEntry| {
            let unsorted = if e.unsorted { "未排序," } else { "" };
            format!("{}({unsorted}輸出 P50 {} / P90 {})", e.deployment, e.out_p50, e.out_p90)
        };
        let text: Vec<String> = slot.entries.iter().map(entry).collect();
        out.push((format!("Slot {}", draft.shown_number(slot.number)), text.join("、")));
    }
    if !run.excluded.is_empty() {
        let why = |r: ExcludeReason| match r {
            ExcludeReason::Disabled => "已停用",
            ExcludeReason::ChatExcludesCli => "chat 模式不使用 CLI",
            ExcludeReason::CtxExceeded => "超過 context 上限",
            ExcludeReason::Cooling => "冷卻中",
            ExcludeReason::QuotaExhausted => "額度用完",
        };
        let text: Vec<String> = run.excluded.iter().map(|(id, r)| format!("{id}:{}", why(*r))).collect();
        out.push(("排除".into(), text.join(";")));
    }
    let skipped = if run.precheck_skipped { "(此 route 勾選了預估額度檢查,本次沒有套用)" } else { "" };
    out.push(("未檢查".into(), format!("模組是否可用、CLI 同時執行數、local 健康、預估花費{skipped}")));
    if draft.dirty() {
        out.push(("注意".into(), "有未儲存的變更,沒有列入試算".into()));
    }
    out
}

fn selector_text(s: &Selector) -> String {
    let part = |name: &str, tags: &[String]| (!tags.is_empty()).then(|| format!("{name} {}", tags.join("、")));
    let parts: Vec<String> =
        [part("全部包含", &s.all), part("任一包含", &s.any), part("排除", &s.none)].into_iter().flatten().collect();
    if parts.is_empty() { "不限".into() } else { parts.join(";") }
}

// ================================================================ 控制器

/// 成員狀態與冷卻期限的本地時間。
type Status = BTreeMap<String, (MemberStatus, Option<String>)>;

struct Loaded {
    groups: Vec<Group>,
    routes: Vec<Route>,
    status: Status,
    current: Option<(Route, Vec<PlannedSlot>)>,
}

/// 可能要先處理未儲存變更的動作。
enum Action {
    Select(String),
    Group(String),
    NewGroup,
    NewRoute,
    /// 外殼被擋下的切頁或結束。
    Resume(Rc<dyn Fn()>),
}

/// 等待確認的動作與它的對象;確認時只對這個對象執行。
enum Confirm {
    Restore(Box<Route>),
    DeleteRoute(String),
    DeleteGroup(String),
}

/// 重新載入後右側要顯示的內容。
#[derive(Default, PartialEq)]
enum Show {
    /// `selected` 的 route。
    #[default]
    Route,
    Group(String),
}

enum FormKind {
    NewGroup,
    EditGroup(Group),
    NewRoute,
}

#[derive(Clone, PartialEq)]
struct FormInput {
    name: String,
    /// route 的目標:tag 條件或 `group`。
    by_tags: bool,
    group: Option<String>,
    selector: Selector,
    settings: RouteSettings,
}

/// 群組編輯與新增 route。名稱與輸入中的 tag 在 `RoutesApi`,由 [`Inner::input`] 合併。
struct Form {
    kind: FormKind,
    initial: FormInput,
    now: FormInput,
}

impl Form {
    fn conditions_shown(&self) -> bool {
        self.now.by_tags || !matches!(self.kind, FormKind::NewRoute)
    }
}

/// 畫面還沒更新時可能帶著過期的索引。
fn remove_tag(tags: &mut Vec<String>, i: i32) {
    if let Some(i) = usize::try_from(i).ok().filter(|i| *i < tags.len()) {
        tags.remove(i);
    }
}

fn add_tag(tags: &mut Vec<String>, typed: &str) {
    let tag = typed.trim();
    if !tag.is_empty() && !tags.iter().any(|t| t == tag) {
        tags.push(tag.to_owned());
    }
}

#[derive(Default)]
enum View {
    #[default]
    None,
    Route(Box<RouteDraft>),
    Form(Box<Form>),
}

#[derive(Clone, PartialEq)]
struct CardRow {
    id: String,
    kind: &'static str,
    remaining: String,
    cooling: bool,
    disabled: bool,
    unsorted: bool,
    unused: bool,
    efforts: Vec<String>,
    effort: i32,
    weight: i32,
}

impl From<&CardRow> for RoutesCard {
    fn from(c: &CardRow) -> Self {
        RoutesCard {
            id: c.id.as_str().into(),
            kind: c.kind.into(),
            remaining: c.remaining.as_str().into(),
            cooling: c.cooling,
            disabled: c.disabled,
            unsorted: c.unsorted,
            unused: c.unused,
            efforts: strings(&c.efforts),
            effort: c.effort,
            weight: c.weight,
        }
    }
}

struct SlotRow {
    title: String,
    cards: Vec<CardRow>,
    model: Rc<VecModel<RoutesCard>>,
}

#[derive(Default)]
struct State {
    groups: Vec<Group>,
    routes: Vec<Route>,
    status: Status,
    filter: Option<String>,
    selected: Option<String>,
    view: View,
    show: Show,
    /// 下一次載入的結果要取代右側內容(換 route、儲存後、重新載入)。
    replace: bool,
    /// 只採用最後一次查詢的結果。
    seq: u64,
    preview_seq: u64,
    dry_seq: u64,
    writing: bool,
    /// 等使用者回答,或等寫入完成後要做的事。
    pending: Option<Action>,
    confirm: Option<Confirm>,
    /// 跨頁導覽要開啟的內容,等清單讀到後處理。
    want: Option<Action>,
    /// 目前畫面上的 slot;只更新有變的列,避免捲動與焦點跳動。
    shown: Vec<SlotRow>,
    slots: Rc<VecModel<RoutesSlot>>,
    /// 讀取失敗的說明;讀取成功才清除。
    problem: Option<(ViewState, String)>,
    /// 下次載入後,所選 route 不在篩選內就改為「全部」。
    reveal: bool,
}

impl State {
    /// 沒有未儲存的變更時,以資料庫的內容更新右側。回傳(內容是否換過, 要開啟的群組)。
    fn show(&mut self, current: Option<(Route, Vec<PlannedSlot>)>, replace: bool) -> (bool, Option<Group>) {
        let next = current.map(|(route, plan)| RouteDraft::new(route, &plan));
        self.selected = next.as_ref().map(|d| d.base().name.clone());
        if let Show::Group(name) = &self.show {
            if let Some(g) = self.groups.iter().find(|g| g.name == *name) {
                let same = matches!(&self.view, View::Form(f) if matches!(&f.kind, FormKind::EditGroup(b) if b == g));
                return if same && !replace { (false, None) } else { (true, Some(g.clone())) };
            }
            self.show = Show::Route;
        } else if !replace && matches!(self.view, View::Form(_)) {
            return (false, None); // 新增中的空白表單
        }
        match (&self.view, next) {
            // 內容沒變就保留草稿(與復原紀錄)
            (View::Route(old), Some(new)) if !replace && old.same_source(&new) => return (false, None),
            (_, Some(new)) => self.view = View::Route(Box::new(new)),
            (_, None) => self.view = View::None,
        }
        (true, None)
    }

    /// 顯示中的 route 不在篩選內時,清單改為「全部」。
    fn reveal_route(&mut self) {
        if let View::Route(d) = &self.view
            && !in_group(d.base(), self.filter.as_deref())
        {
            self.filter = None;
        }
    }

    /// 右側仍是確認對話框所指的對象。
    fn confirm_stands(&self) -> bool {
        match (&self.confirm, &self.view) {
            (None, _) => true,
            (Some(Confirm::Restore(r)), View::Route(d)) => d.base().name == r.name,
            (Some(Confirm::DeleteRoute(n)), View::Route(d)) => d.base().name == *n,
            (Some(Confirm::DeleteGroup(n)), View::Form(f)) => matches!(&f.kind, FormKind::EditGroup(g) if g.name == *n),
            _ => false,
        }
    }

    fn label(&self) -> String {
        match &self.view {
            View::Form(f) => match &f.kind {
                FormKind::NewGroup => "新群組".into(),
                FormKind::EditGroup(g) => format!("群組 {}", g.name),
                FormKind::NewRoute => "新 route".into(),
            },
            _ => format!("route {}", self.selected.as_deref().unwrap_or_default()),
        }
    }
}

struct Inner {
    ui: slint::Weak<MainWindow>,
    data: Option<DataService>,
    st: RefCell<State>,
    preview_timer: slint::Timer,
}

thread_local! {
    /// 資料服務的回呼必須是 `Send`,不能帶著 `Rc`;回到 GUI 執行緒後由此找到控制器。
    static PAGE: RefCell<Option<Rc<Inner>>> = const { RefCell::new(None) };
}

fn page() -> Option<Rc<Inner>> {
    PAGE.with(|p| p.borrow().clone())
}

#[derive(Default)]
pub struct RoutesController {}

impl PageController for RoutesController {
    fn id(&self) -> PageId {
        PageId::Routes
    }

    fn attach(&self, ui: &MainWindow, ctx: &PageContext) {
        let me = Rc::new(Inner { ui: ui.as_weak(), data: ctx.data.clone(), st: RefCell::default(), preview_timer: slint::Timer::default() });
        me.wire(ui);
        PAGE.with(|p| *p.borrow_mut() = Some(me));
    }

    fn on_shown(&self, _ui: &MainWindow) {
        if let Some(me) = page() {
            me.load();
        }
    }

    fn on_navigate(&self, _ui: &MainWindow, filter: &str) {
        // 外殼接著呼叫 on_shown → load,讀到最新清單後才選取
        let v: Value = serde_json::from_str(filter).unwrap_or_default();
        let name = |key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
        let want = name("route").map(Action::Select).or_else(|| name("group").map(Action::Group));
        if let Some(me) = page() {
            me.st.borrow_mut().want = want;
        }
    }

    fn can_leave(&self, _ui: &MainWindow, resume: Rc<dyn Fn()>) -> bool {
        page().is_none_or(|me| me.can_leave(resume))
    }

    fn on_data_changed(&self, ui: &MainWindow, domain: Domain) {
        let ours = matches!(domain, Domain::Routes | Domain::Members | Domain::Ledger);
        if ours && ui.get_page() == Page::Routes.index() as i32 && let Some(me) = page() {
            me.load();
        }
    }
}

/// 拖曳的內容;只放在程式內的 user data,其他程式拖進來的資料不會被接受。
enum Payload {
    Card(String),
    /// 以 slot 的第一張卡片辨識。
    Slot(String),
}

fn transfer(p: Payload) -> DataTransfer {
    let mut d = DataTransfer::default();
    d.set_user_data(Rc::new(p));
    d
}

fn payload(d: &DataTransfer) -> Option<Rc<Payload>> {
    d.user_data()?.downcast().ok()
}

impl Inner {
    fn wire(self: &Rc<Self>, ui: &MainWindow) {
        let api = ui.global::<RoutesApi>();
        // 頁面的操作:對話框開啟時忽略(焦點可以用 Tab 移到對話框之外)
        macro_rules! on {
            ($on:ident, |$me:ident $(, $a:ident)*| $body:expr) => {
                on_dialog!($on, |$me $(, $a)*| if $me.dialog_open() {
                    $me.render() // 核取方塊等已自行改變的元件恢復原狀
                } else {
                    $body;
                })
            };
        }
        macro_rules! on_dialog {
            ($on:ident, |$me:ident $(, $a:ident)*| $body:expr) => {{
                // 弱參照:元件持有 callback,callback 不再持有元件的控制器
                let weak = Rc::downgrade(self);
                api.$on(move |$($a),*| {
                    if let Some($me) = weak.upgrade() {
                        $body;
                    }
                });
            }};
        }
        on!(on_retry, |me| me.load());
        on!(on_pick_filter, |me, i| me.pick_filter(i));
        on!(on_select, |me, name| me.select(name.into()));
        on!(on_move_selection, |me, step| me.move_selection(step));
        on!(on_reload, |me| me.reload());
        on!(on_save, |me| me.save());
        on!(on_undo, |me| me.undo());
        on!(on_restore_default, |me| me.ask_restore());
        on!(on_delete_route, |me| me.ask_delete_route());
        on!(on_open_member, |me, id| me.open_member(&id));
        on!(on_pick_mode, |me, i| me.edit_settings(|s| s.mode = Mode::ALL[i as usize]));
        on!(on_pick_record, |me, i| me.edit_settings(|s| s.record_context = [None, Some(true), Some(false)][i as usize]));
        on!(on_settings_edited, |me| {
            let on = me.ui.upgrade().is_some_and(|ui| ui.global::<RoutesApi>().get_precheck());
            me.edit_settings(|s| s.budget_precheck = on)
        });
        on!(on_typed, |me| me.render());
        on!(on_add_tag, |me| me.flush_typed());
        on!(on_remove_tag, |me, i| me.edit_settings(|s| remove_tag(&mut s.tags, i)));
        on!(on_pick_effort, |me, id, i| me.pick_effort(&id, i));
        on!(on_pick_weight, |me, id, i| me.edit(Edit::Weight { id: id.into(), weight: Weight::ALL[i as usize] }));
        on!(on_pick_move, |me, id, i| me.edit(match i {
            0 => Edit::NewSlot { id: id.into() },
            n => Edit::Card { id: id.into(), slot: n as usize - 1, before: None },
        }));
        on!(on_move_slot, |me, from, to| me.edit(Edit::Slot { from: from as usize, to: to as usize }));
        api.on_card_data(|id| transfer(Payload::Card(id.into())));
        api.on_slot_data(|id| transfer(Payload::Slot(id.into())));
        api.on_is_card(|d| payload(&d).is_some_and(|p| matches!(*p, Payload::Card(_))));
        api.on_is_slot(|d| payload(&d).is_some_and(|p| matches!(*p, Payload::Slot(_))));
        on!(on_drop_card, |me, d, slot, before| if let Some(Payload::Card(id)) = payload(&d).as_deref() {
            me.edit(Edit::Card { id: id.clone(), slot: slot as usize, before: usize::try_from(before).ok() })
        });
        on!(on_drop_new, |me, d| if let Some(Payload::Card(id)) = payload(&d).as_deref() {
            me.edit(Edit::NewSlot { id: id.clone() })
        });
        on!(on_drop_slot, |me, d, to| if let Some(Payload::Slot(first)) = payload(&d).as_deref() {
            me.drop_slot(first, to as usize)
        });
        on!(on_dry_run, |me| me.dry_run());
        on!(on_close_dry_run, |me| me.clear_dry_run());
        on!(on_new_route, |me| me.request(Action::NewRoute));
        on!(on_new_group, |me| me.request(Action::NewGroup));
        on!(on_edit_group, |me| {
            let name = me.st.borrow().filter.clone();
            if let Some(n) = name {
                me.request(Action::Group(n))
            }
        });
        on!(on_delete_group, |me| me.ask_delete_group());
        on!(on_cancel_form, |me| me.close_form());
        on!(on_form_typed, |me| {
            me.render();
            me.preview_later()
        });
        on!(on_form_add_tags, |me| me.edit_form(|_| {}));
        on!(on_form_remove_tag, |me, list, i| me.edit_form(|f| {
            let tags = match list {
                0 => &mut f.selector.all,
                1 => &mut f.selector.any,
                _ => &mut f.selector.none,
            };
            remove_tag(tags, i);
        }));
        on!(on_pick_target, |me, by_tags| me.edit_form(|f| f.by_tags = by_tags));
        on!(on_pick_form_group, |me, i| {
            let name = me.st.borrow().groups.get(i as usize).map(|g| g.name.clone());
            me.edit_form(|f| f.group = name)
        });
        on_dialog!(on_dialog_confirmed, |me| me.dialog_confirmed());
        on_dialog!(on_dialog_discarded, |me| me.dialog_discarded());
        on_dialog!(on_dialog_canceled, |me| me.dialog_canceled());
    }

    /// 在 GUI 執行緒讀寫畫面狀態;視窗已關閉時不執行。
    fn api<R>(&self, f: impl FnOnce(RoutesApi<'_>) -> R) -> Option<R> {
        self.ui.upgrade().map(|ui| f(ui.global::<RoutesApi>()))
    }

    // ------------------------------------------------------------ 載入

    fn load(&self) {
        let Some(data) = &self.data else {
            {
                let mut st = self.st.borrow_mut();
                st.problem = Some((ViewState::Empty, "無法讀取 route:資料服務未啟動".into()));
                if std::mem::take(&mut st.replace) {
                    st.view = View::None;
                }
            }
            return self.render();
        };
        let (seq, selected, filter) = {
            let mut st = self.st.borrow_mut();
            st.seq += 1;
            (st.seq, st.selected.clone(), st.filter.clone())
        };
        data.query(
            move |c| load(c, selected.as_deref(), filter.as_deref()).map_err(data_error),
            move |r| {
                if let Some(me) = page() {
                    me.loaded(seq, r);
                }
            },
        );
    }

    fn loaded(self: &Rc<Self>, seq: u64, r: DataResult<Loaded>) {
        if self.st.borrow().seq != seq {
            return;
        }
        let dirty = self.dirty();
        let loaded = match r {
            Ok(l) => l,
            Err(e) => {
                let mut st = self.st.borrow_mut();
                st.replace = false;
                if !dirty {
                    st.view = View::None;
                }
                st.routes.clear();
                st.problem = Some((ViewState::Error, format!("讀取失敗:{e}")));
                drop(st);
                self.drop_stale_confirm();
                return self.render();
            }
        };
        let (replaced, group) = {
            let mut st = self.st.borrow_mut();
            let replace = std::mem::take(&mut st.replace);
            st.problem = None;
            st.groups = loaded.groups;
            st.routes = loaded.routes;
            st.status = loaded.status;
            if !st.filter.as_ref().is_none_or(|f| st.groups.iter().any(|g| g.name == *f)) {
                st.filter = None;
            }
            let shown = if dirty { (false, None) } else { st.show(loaded.current, replace) };
            if std::mem::take(&mut st.reveal) {
                st.reveal_route();
            }
            shown
        };
        if replaced {
            self.clear_typed();
            self.clear_dry_run();
        }
        if let Some(g) = group {
            self.open_form(FormKind::EditGroup(g));
        } else {
            self.render();
            self.preview_now();
        }
        self.drop_stale_confirm();
        let want = self.st.borrow_mut().want.take();
        let missing = match &want {
            Some(Action::Select(n)) if !self.st.borrow().routes.iter().any(|r| r.name == *n) => Some(format!("找不到 route {n}")),
            Some(Action::Group(n)) if !self.st.borrow().groups.iter().any(|g| g.name == *n) => Some(format!("找不到群組 {n}")),
            _ => None,
        };
        match (want, missing) {
            (_, Some(text)) => self.say(&text, true, false),
            (Some(Action::Select(n)), _) => self.select(n),
            (Some(a), _) => self.request(a),
            (None, _) => {}
        }
    }

    /// 放棄草稿,改用資料庫的內容。
    fn reload(&self) {
        self.st.borrow_mut().replace = true;
        self.stop_preview();
        self.say("", false, false);
        self.load();
    }

    // ------------------------------------------------------------ 切換與離開

    fn typed(&self) -> String {
        self.api(|a| a.get_typed_tags().trim().to_owned()).unwrap_or_default()
    }

    /// 有未儲存的變更(含輸入中的 tag)。即將被取代的內容不算。
    fn dirty(&self) -> bool {
        let st = self.st.borrow();
        match &st.view {
            _ if st.replace => false,
            View::None => false,
            View::Route(d) => d.dirty() || !self.typed().is_empty(),
            View::Form(f) => self.input(f) != f.initial,
        }
    }

    fn request(self: &Rc<Self>, action: Action) {
        if self.st.borrow().writing {
            self.st.borrow_mut().pending = Some(action); // 寫入成功後接著做
            return;
        }
        if !self.dirty() {
            return self.run(action);
        }
        let name = self.st.borrow().label();
        {
            let mut st = self.st.borrow_mut();
            st.pending = Some(action);
            st.confirm = None;
        }
        self.api(|a| {
            a.set_dialog_title("有未儲存的變更".into());
            a.set_dialog_text(format!("要先儲存 {name} 的變更嗎?").into());
            a.set_dialog_confirm("儲存".into());
            a.set_dialog(RoutesDialogKind::Unsaved);
        });
    }

    fn run(self: &Rc<Self>, action: Action) {
        match action {
            Action::Select(name) => {
                {
                    let mut st = self.st.borrow_mut();
                    st.selected = Some(name);
                    st.show = Show::Route;
                    st.reveal = true;
                }
                self.reload();
            }
            Action::Group(name) => {
                {
                    let mut st = self.st.borrow_mut();
                    st.filter = Some(name.clone());
                    st.show = Show::Group(name);
                }
                self.reload();
            }
            Action::NewGroup => self.open_form(FormKind::NewGroup),
            Action::NewRoute => self.open_form(FormKind::NewRoute),
            // 同步執行本控制器的 can_leave 與目標頁的 on_shown,這裡不能持有借用
            Action::Resume(resume) => resume(),
        }
    }

    fn can_leave(self: &Rc<Self>, resume: Rc<dyn Fn()>) -> bool {
        if self.dirty() || self.st.borrow().writing {
            self.request(Action::Resume(resume));
            return false;
        }
        self.st.borrow_mut().confirm = None;
        self.close_dialog();
        self.stop_preview();
        self.say("", false, false);
        true
    }

    fn select(self: &Rc<Self>, name: String) {
        let here = {
            let st = self.st.borrow();
            st.show == Show::Route && !matches!(st.view, View::Form(_)) && st.selected.as_ref() == Some(&name)
        };
        if here {
            self.st.borrow_mut().reveal_route();
            return self.render();
        }
        self.request(Action::Select(name));
    }

    fn visible(&self) -> Vec<String> {
        let st = self.st.borrow();
        st.routes.iter().filter(|r| in_group(r, st.filter.as_deref())).map(|r| r.name.clone()).collect()
    }

    fn move_selection(self: &Rc<Self>, step: i32) {
        let names = self.visible();
        let at = self.st.borrow().selected.as_ref().and_then(|s| names.iter().position(|n| n == s));
        let next = at.map_or(Some(0), |i| i.checked_add_signed(step as isize));
        if let Some(name) = next.and_then(|i| names.get(i)) {
            self.select(name.clone());
        }
    }

    fn pick_filter(&self, i: i32) {
        {
            let mut st = self.st.borrow_mut();
            st.filter = usize::try_from(i - 1).ok().and_then(|i| st.groups.get(i)).map(|g| g.name.clone());
        }
        self.render();
    }

    fn open_member(&self, id: &str) {
        if let Some(ui) = self.ui.upgrade() {
            ui.invoke_navigate(Page::Members.index() as i32, serde_json::json!({ "member": id }).to_string().into());
        }
    }

    // ------------------------------------------------------------ 對話框

    fn ask(&self, what: Confirm, title: &str, text: &str, confirm: &str) {
        if self.st.borrow().writing {
            return;
        }
        self.st.borrow_mut().confirm = Some(what);
        self.api(|a| {
            a.set_dialog_title(title.into());
            a.set_dialog_text(text.into());
            a.set_dialog_confirm(confirm.into());
            a.set_dialog(RoutesDialogKind::Confirm);
        });
    }

    /// 目前顯示的 route;即將換成別的內容時沒有。
    fn shown_route(&self) -> Option<Route> {
        let st = self.st.borrow();
        match &st.view {
            View::Route(d) if !st.replace => Some(d.base().clone()),
            _ => None,
        }
    }

    fn ask_restore(&self) {
        let Some(r) = self.shown_route() else { return };
        let text = "會清除手動順序與各成員的 effort、權重;未儲存的變更也會捨棄。";
        self.ask(Confirm::Restore(Box::new(r)), "還原預設順序", text, "還原");
    }

    fn ask_delete_route(&self) {
        let Some(r) = self.shown_route() else { return };
        let text = format!("要刪除 route {} 嗎?", r.name);
        self.ask(Confirm::DeleteRoute(r.name), "刪除 route", &text, "刪除");
    }

    fn ask_delete_group(&self) {
        let name = match &self.st.borrow().view {
            View::Form(f) => match &f.kind {
                FormKind::EditGroup(g) => g.name.clone(),
                _ => return,
            },
            _ => return,
        };
        let text = format!("要刪除群組 {name} 嗎?");
        self.ask(Confirm::DeleteGroup(name), "刪除群組", &text, "刪除");
    }

    fn dialog_open(&self) -> bool {
        self.api(|a| a.get_dialog() != RoutesDialogKind::None).unwrap_or_default()
    }

    /// 右側已換成別的內容:關閉針對舊內容的確認對話框。
    fn drop_stale_confirm(&self) {
        if self.st.borrow().confirm_stands() {
            return;
        }
        self.st.borrow_mut().confirm = None;
        self.close_dialog();
        self.say("內容已變更,剛才的確認已取消", true, false);
    }

    fn close_dialog(&self) {
        self.api(|a| {
            if a.get_dialog() != RoutesDialogKind::None {
                a.set_dialog(RoutesDialogKind::None);
                a.set_focus_token(a.get_focus_token() + 1);
            }
        });
    }

    fn dialog_confirmed(self: &Rc<Self>) {
        self.close_dialog();
        let confirm = self.st.borrow_mut().confirm.take();
        match confirm {
            None => self.save(),
            Some(Confirm::Restore(base)) => self.write(
                [Domain::Routes],
                "已還原預設順序。",
                move |c| store::save_route(c, &base, &base.settings, Some(&[])),
                |_| {},
            ),
            Some(Confirm::DeleteRoute(name)) => {
                let done = format!("已刪除 route {name}。");
                self.write([Domain::Routes], &done, move |c| store::delete_route(c, &name), |st| st.selected = None)
            }
            Some(Confirm::DeleteGroup(name)) => {
                let done = format!("已刪除群組 {name}。");
                self.write(GROUP_DOMAINS, &done, move |c| store::delete_group(c, &name), |st| {
                    st.show = Show::Route;
                    st.filter = None;
                })
            }
        }
    }

    fn dialog_discarded(self: &Rc<Self>) {
        self.close_dialog();
        let action = {
            let mut st = self.st.borrow_mut();
            if let View::Route(d) = &mut st.view {
                d.discard();
            }
            st.pending.take()
        };
        self.clear_typed();
        self.render();
        self.close_form();
        if let Some(a) = action {
            self.run(a);
        }
    }

    fn dialog_canceled(&self) {
        {
            let mut st = self.st.borrow_mut();
            st.pending = None;
            st.confirm = None;
        }
        self.close_dialog();
    }

    // ------------------------------------------------------------ 寫入

    /// 儲存目前的變更;`pending` 有動作時,成功後接著做。
    fn save(self: &Rc<Self>) {
        {
            let st = self.st.borrow();
            if st.writing || st.replace {
                return;
            }
        }
        if matches!(self.st.borrow().view, View::Form(_)) {
            return self.save_form();
        }
        self.flush_typed();
        if !self.dirty() {
            let action = self.st.borrow_mut().pending.take();
            if let Some(a) = action {
                self.run(a);
            }
            return;
        }
        let (base, settings, order) = match &self.st.borrow().view {
            View::Route(d) => (d.base().clone(), d.settings().clone(), d.order()),
            _ => return,
        };
        self.write([Domain::Routes], "已儲存。", move |c| store::save_route(c, &base, &settings, order.as_deref()), |_| {});
    }

    fn save_form(self: &Rc<Self>) {
        let (input, base) = match &self.st.borrow().view {
            View::Form(f) => (
                self.input(f),
                match &f.kind {
                    FormKind::NewRoute => None,
                    FormKind::NewGroup => Some(None),
                    FormKind::EditGroup(g) => Some(Some(g.clone())),
                },
            ),
            _ => return,
        };
        let FormInput { name, by_tags, group, selector, settings } = input;
        let saved = name.clone();
        let show_group = move |st: &mut State| {
            st.filter = Some(saved.clone());
            st.show = Show::Group(saved);
        };
        match base {
            Some(Some(base)) => {
                self.write(GROUP_DOMAINS, "已儲存。", move |c| store::update_group(c, &base, &selector), show_group)
            }
            Some(None) => {
                let done = format!("已新增群組 {name}。");
                self.write(GROUP_DOMAINS, &done, move |c| store::create_group(c, &Group { name, selector }), show_group)
            }
            None => {
                let target = match (by_tags, group) {
                    (true, _) => Target::Tags(selector),
                    (false, Some(g)) => Target::Group(g),
                    (false, None) => {
                        self.st.borrow_mut().pending = None;
                        return self.say("請選擇目標群組,或改用 tag 條件", true, false);
                    }
                };
                let (done, picked) = (format!("已新增 route {name}。"), name.clone());
                self.write([Domain::Routes], &done, move |c| store::create_route(c, &name, &target, &settings), move |st| {
                    st.selected = Some(picked);
                    st.show = Show::Route;
                    st.reveal = true;
                })
            }
        }
    }

    fn write<const N: usize>(
        self: &Rc<Self>,
        domains: [Domain; N],
        message: &str,
        f: impl FnOnce(&Connection) -> RoutesResult<()> + Send + 'static,
        after: impl FnOnce(&mut State) + Send + 'static,
    ) {
        let Some(data) = &self.data else {
            self.st.borrow_mut().pending = None;
            return self.say("無法儲存:資料服務未啟動", true, false);
        };
        self.st.borrow_mut().writing = true;
        self.render();
        let message = message.to_owned();
        // 資料庫內容與載入時不同:重新載入才能繼續
        let stale = Arc::new(AtomicBool::new(false));
        let mark = stale.clone();
        data.write(
            domains,
            move |tx| {
                f(tx).map_err(|e| {
                    let changed = matches!(e, RoutesError::Changed | RoutesError::NotFound(_) | RoutesError::NotInTarget(_));
                    mark.store(changed, Ordering::SeqCst);
                    data_error(e)
                })
            },
            move |r| {
                if let Some(me) = page() {
                    me.written(r, &message, stale.load(Ordering::SeqCst), after);
                }
            },
        );
    }

    fn written(self: &Rc<Self>, r: DataResult<()>, message: &str, stale: bool, after: impl FnOnce(&mut State)) {
        let action = {
            let mut st = self.st.borrow_mut();
            st.writing = false;
            let action = st.pending.take();
            if r.is_ok() {
                st.replace = true;
                after(&mut st);
            }
            action
        };
        if let Err(e) = r {
            self.render();
            return self.say(&e.to_string(), true, stale);
        }
        self.say(message, false, false);
        self.render();
        self.load();
        if let Some(a) = action {
            self.run(a);
        }
    }

    // ------------------------------------------------------------ 編輯

    /// 寫入中或即將換成別的內容時不改草稿。
    fn change(&self, f: impl FnOnce(&mut RouteDraft) -> bool) -> bool {
        let mut st = self.st.borrow_mut();
        let open = !st.writing && !st.replace;
        match &mut st.view {
            View::Route(d) if open => f(d),
            _ => false,
        }
    }

    fn edit(&self, e: Edit) {
        let moved = matches!(e, Edit::Card { .. } | Edit::NewSlot { .. } | Edit::Slot { .. });
        let changed = self.change(|d| d.apply(e));
        self.after_edit(changed, changed && moved);
    }

    fn after_edit(&self, changed: bool, moved: bool) {
        if changed {
            self.say("", false, false);
        }
        self.render();
        if moved {
            self.api(|a| a.set_focus_token(a.get_focus_token() + 1));
        }
    }

    fn edit_settings(&self, f: impl FnOnce(&mut RouteSettings)) {
        let mut s = match &self.st.borrow().view {
            View::Route(d) => d.settings().clone(),
            View::Form(f) => f.now.settings.clone(),
            View::None => return,
        };
        f(&mut s);
        {
            let mut st = self.st.borrow_mut();
            let open = !st.writing && !st.replace;
            if let View::Form(form) = &mut st.view
                && open
            {
                form.now.settings = s.clone();
            }
        }
        self.edit(Edit::Settings(s));
    }

    fn undo(&self) {
        let changed = self.change(RouteDraft::undo);
        self.after_edit(changed, changed);
    }

    /// 輸入中的 tag 加入清單;重複的不加。
    fn flush_typed(&self) {
        let tag = self.typed();
        self.api(|a| a.set_typed_tags(SharedString::default()));
        self.edit_settings(|s| add_tag(&mut s.tags, &tag));
    }

    fn pick_effort(&self, id: &str, i: i32) {
        let effort = match i {
            0 => None,
            _ => match self.st.borrow().status.get(id).and_then(|(m, _)| m.efforts.get(i as usize - 1).copied()) {
                Some(e) => Some(e),
                None => return, // 「不在能力清單」的項目就是目前的值
            },
        };
        self.edit(Edit::Effort { id: id.into(), effort });
    }

    fn drop_slot(&self, first: &str, to: usize) {
        let from = match &self.st.borrow().view {
            View::Route(d) => d.slots().iter().position(|s| s.first().is_some_and(|c| c.id == first)),
            _ => None,
        };
        if let Some(from) = from {
            self.edit(Edit::Slot { from, to });
        }
    }

    // ------------------------------------------------------------ 群組與新增 route 的表單

    /// 表單目前的內容,含輸入中的名稱與 tag。
    fn input(&self, f: &Form) -> FormInput {
        let mut i = f.now.clone();
        self.api(|a| {
            i.name = a.get_form_name().into();
            add_tag(&mut i.selector.all, &a.get_typed_all());
            add_tag(&mut i.selector.any, &a.get_typed_any());
            add_tag(&mut i.selector.none, &a.get_typed_none());
            add_tag(&mut i.settings.tags, &a.get_typed_tags());
        });
        i
    }

    fn clear_typed(&self) {
        self.api(|a| {
            a.set_typed_tags(SharedString::default());
            a.set_typed_all(SharedString::default());
            a.set_typed_any(SharedString::default());
            a.set_typed_none(SharedString::default());
        });
    }

    fn open_form(&self, kind: FormKind) {
        self.clear_typed();
        self.clear_dry_run();
        let name = {
            let mut st = self.st.borrow_mut();
            let group = st.filter.clone().or_else(|| st.groups.first().map(|g| g.name.clone()));
            let (name, selector) = match &kind {
                FormKind::EditGroup(g) => (g.name.clone(), g.selector.clone()),
                _ => Default::default(),
            };
            let settings = RouteSettings { mode: Mode::Chat, tags: vec![], record_context: None, budget_precheck: false };
            let input = FormInput { name: name.clone(), by_tags: group.is_none(), group, selector, settings };
            if !matches!(kind, FormKind::EditGroup(_)) {
                st.show = Show::Route; // 取消時回到 route
                self.say("", false, false);
            }
            st.replace = false;
            st.reveal = false;
            st.view = View::Form(Box::new(Form { kind, initial: input.clone(), now: input }));
            name
        };
        self.api(|a| {
            a.set_form_name(name.into());
            a.set_preview_title(SharedString::default());
            a.set_preview(ModelRc::default());
        });
        self.render();
        self.preview_now();
    }

    /// 放棄表單,回到 route;不是表單時什麼都不做。
    fn close_form(&self) {
        {
            let mut st = self.st.borrow_mut();
            if !matches!(st.view, View::Form(_)) || st.writing {
                return;
            }
            st.show = Show::Route;
        }
        self.reload();
    }

    /// 輸入中的 tag 一併加入清單,再套用 `f`。
    fn edit_form(&self, f: impl FnOnce(&mut FormInput)) {
        {
            let mut st = self.st.borrow_mut();
            let open = !st.writing && !st.replace;
            let View::Form(form) = &mut st.view else { return };
            if !open {
                return;
            }
            // 新 tag 接在後面,`f` 用的索引仍與畫面上的清單相符
            form.now.selector = self.input(form).selector;
            f(&mut form.now);
        }
        self.api(|a| {
            a.set_typed_all(SharedString::default());
            a.set_typed_any(SharedString::default());
            a.set_typed_none(SharedString::default());
        });
        self.render();
        self.preview_later();
    }

    fn stop_preview(&self) {
        self.preview_timer.stop();
        self.st.borrow_mut().preview_seq += 1; // 已送出的查詢結果不再採用
    }

    fn preview_later(&self) {
        self.stop_preview();
        self.preview_timer.start(slint::TimerMode::SingleShot, PREVIEW_DELAY, || {
            if let Some(me) = page() {
                me.preview_now();
            }
        });
    }

    fn preview_now(&self) {
        let (selector, seq) = {
            let mut st = self.st.borrow_mut();
            let View::Form(f) = &st.view else { return };
            if !f.conditions_shown() {
                return;
            }
            let selector = self.input(f).selector;
            st.preview_seq += 1;
            (selector, st.preview_seq)
        };
        self.preview_timer.stop();
        let Some(data) = &self.data else { return };
        data.query(
            move |c| store::preview_members(c, &selector).map_err(data_error),
            move |r| {
                if let Some(me) = page()
                    && me.st.borrow().preview_seq == seq
                {
                    me.show_preview(r);
                }
            },
        );
    }

    fn show_preview(&self, r: DataResult<Vec<MemberEntry>>) {
        let (title, members) = match r {
            Ok(m) => (format!("符合的成員({})", m.len()), m),
            Err(e) => (format!("無法預覽符合的成員:{e}"), vec![]),
        };
        let row = |m: &MemberEntry| RoutesPreview { id: m.id.as_str().into(), kind: kind_text(&m.kind).into(), disabled: !m.enabled };
        self.api(|a| {
            a.set_preview_title(title.into());
            a.set_preview(ModelRc::new(VecModel::from_iter(members.iter().map(row))));
        });
    }

    // ------------------------------------------------------------ 試算

    fn clear_dry_run(&self) {
        self.st.borrow_mut().dry_seq += 1;
        self.api(|a| a.set_dry_lines(ModelRc::default()));
    }

    fn dry_run(&self) {
        let Some(data) = &self.data else { return };
        let (name, seq) = {
            let mut st = self.st.borrow_mut();
            let View::Route(d) = &st.view else { return };
            let name = d.base().name.clone();
            st.dry_seq += 1;
            (name, st.dry_seq)
        };
        data.query(
            move |c| {
                let mut rng = store::random_unit;
                store::dry_run(c, &name, OffsetDateTime::now_utc(), &mut rng).map_err(data_error)
            },
            move |r| {
                if let Some(me) = page()
                    && me.st.borrow().dry_seq == seq
                {
                    me.show_dry_run(r);
                }
            },
        );
    }

    fn show_dry_run(&self, r: DataResult<DryRun>) {
        let lines = match (r, &self.st.borrow().view) {
            (Ok(run), View::Route(d)) => Ok(dry_run_lines(&run, d)),
            (Ok(_), _) => return,
            (Err(e), _) => Err(e),
        };
        match lines {
            Ok(l) => {
                let rows = l.iter().map(|(label, text)| RoutesDryLine { label: label.into(), text: text.into() });
                let model = ModelRc::new(VecModel::from_iter(rows));
                self.api(|a| {
                    a.set_dry_lines(model);
                    a.set_dry_token(a.get_dry_token() + 1);
                });
            }
            Err(e) => self.say(&format!("無法試算:{e}"), true, false),
        }
    }

    // ------------------------------------------------------------ 畫面

    fn say(&self, text: &str, error: bool, reload: bool) {
        self.api(|a| {
            a.set_notice(text.into());
            a.set_notice_error(error);
            a.set_notice_reload(reload);
        });
    }

    fn render(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let a = ui.global::<RoutesApi>();
        let (dirty, names) = (self.dirty(), self.visible());
        let mut st = self.st.borrow_mut();
        let filters: Vec<String> = std::iter::once("全部".to_owned()).chain(st.groups.iter().map(|g| g.name.clone())).collect();
        a.set_filter(st.filter.as_ref().and_then(|f| st.groups.iter().position(|g| g.name == *f)).map_or(0, |i| i as i32 + 1));
        set_strings(a.get_filters(), &filters, |m| a.set_filters(m));
        let (state, message) = match &st.problem {
            Some((state, text)) => (*state, text.as_str()),
            None if names.is_empty() => (ViewState::Empty, if st.routes.is_empty() { "還沒有 route" } else { "這個群組沒有 route" }),
            None => (ViewState::Ready, ""),
        };
        a.set_list_state(state);
        a.set_list_message(message.into());
        set_strings(a.get_routes(), &names, |m| a.set_routes(m));
        let on_route = matches!(st.view, View::Route(_));
        a.set_selected(st.selected.as_deref().filter(|_| on_route).unwrap_or_default().into());
        a.set_busy(st.writing || st.replace);
        a.set_dirty(dirty);
        let st = &mut *st;
        let rows = match &st.view {
            View::None => {
                a.set_view(RoutesView::None);
                a.set_title(SharedString::default());
                a.set_can_undo(false);
                a.set_can_restore(false);
                vec![]
            }
            View::Route(d) => {
                let r = d.base();
                a.set_view(RoutesView::Route);
                a.set_title(r.name.as_str().into());
                a.set_note(d.note().into());
                a.set_can_undo(d.can_undo());
                a.set_can_restore(!r.targets.is_empty());
                a.set_target(
                    match &r.target {
                        Target::Group(g) => format!("群組 {g}"),
                        Target::Tags(s) => format!("tag 條件:{}", selector_text(s)),
                    }
                    .into(),
                );
                let manual = d.order().is_some() || !r.targets.is_empty();
                a.set_order_source(if manual { "順序來源:手動" } else { "順序來源:預設" }.into());
                render_settings(&a, d.settings());
                slot_rows(d, &st.status)
            }
            View::Form(f) => {
                let (view, title, locked) = match &f.kind {
                    FormKind::NewGroup => (RoutesView::Group, "新增群組".into(), false),
                    FormKind::EditGroup(g) => (RoutesView::Group, format!("群組 {}", g.name), true),
                    FormKind::NewRoute => (RoutesView::Create, "新增 route".into(), false),
                };
                a.set_view(view);
                a.set_title(title.into());
                a.set_can_undo(false);
                a.set_can_restore(false);
                a.set_form_locked(locked);
                a.set_form_by_tags(f.now.by_tags);
                set_strings(a.get_form_all(), &f.now.selector.all, |m| a.set_form_all(m));
                set_strings(a.get_form_any(), &f.now.selector.any, |m| a.set_form_any(m));
                set_strings(a.get_form_none(), &f.now.selector.none, |m| a.set_form_none(m));
                set_strings(a.get_form_groups(), &filters[1..], |m| a.set_form_groups(m));
                a.set_form_group(f.now.group.as_ref().and_then(|n| st.groups.iter().position(|g| g.name == *n)).map_or(-1, |i| i as i32));
                if let FormKind::EditGroup(g) = &f.kind {
                    let used: Vec<&str> =
                        st.routes.iter().filter(|r| in_group(r, Some(&g.name))).map(|r| r.name.as_str()).collect();
                    let text = if used.is_empty() { "沒有 route 使用此群組".into() } else { format!("使用此群組的 route:{}", used.join("、")) };
                    a.set_used_by(text.into());
                }
                render_settings(&a, &f.now.settings);
                vec![]
            }
        };
        let targets: Vec<String> = std::iter::once("新 slot".to_owned()).chain((1..=rows.len()).map(|n| format!("Slot {n}"))).collect();
        set_strings(a.get_move_targets(), &targets, |m| a.set_move_targets(m));
        sync_slots(&st.slots, &mut st.shown, rows);
        let model = ModelRc::from(st.slots.clone());
        if a.get_slots() != model {
            a.set_slots(model);
        }
    }
}

fn render_settings(a: &RoutesApi<'_>, s: &RouteSettings) {
    a.set_mode(index_of(Mode::ALL, s.mode));
    a.set_record(match s.record_context {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    });
    a.set_precheck(s.budget_precheck);
    set_strings(a.get_tags(), &s.tags, |m| a.set_tags(m));
}

fn index_of<T: PartialEq>(all: &[T], v: T) -> i32 {
    all.iter().position(|x| *x == v).map_or(-1, |i| i as i32)
}

fn slot_rows(d: &RouteDraft, status: &Status) -> Vec<(String, Vec<CardRow>)> {
    let chat = d.settings().mode == Mode::Chat;
    let card = |c: &Card| {
        let found = status.get(&c.id);
        let kind = found.map_or("", |(m, _)| m.quota.kind.as_str());
        let known = found.map_or(&[][..], |(m, _)| &m.efforts);
        let mut efforts: Vec<String> = std::iter::once("不指定").chain(known.iter().map(|e| e.as_str())).map(str::to_owned).collect();
        let effort = match c.effort {
            None => 0,
            Some(e) => known.iter().position(|k| *k == e).map_or_else(
                || {
                    efforts.push(format!("{}(不在能力清單)", e.as_str()));
                    efforts.len() as i32 - 1
                },
                |i| i as i32 + 1,
            ),
        };
        CardRow {
            id: c.id.clone(),
            kind: kind_text(kind),
            remaining: found.map_or_else(|| "成員已刪除".into(), |(m, until)| remaining_text(&m.quota, until.as_deref())),
            cooling: found.is_some_and(|(_, until)| until.is_some()),
            disabled: found.is_some_and(|(m, _)| !m.quota.enabled),
            unsorted: c.unsorted,
            unused: chat && kind == "cli",
            efforts,
            effort,
            weight: index_of(Weight::ALL, c.weight),
        }
    };
    d.slots()
        .iter()
        .enumerate()
        .map(|(i, slot)| {
            let cards: Vec<CardRow> = slot.iter().map(card).collect();
            let kinds: Vec<&str> =
                [("訂閱 CLI", "訂閱"), ("API", "API"), ("local", "local")].iter().filter(|(k, _)| cards.iter().any(|c| c.kind == *k)).map(|(_, t)| *t).collect();
            let shown = i as i64 + 1;
            let ledger = d.ledger_number(i).filter(|n| *n != shown).map_or(String::new(), |n| format!("(帳本編號 {n})"));
            (format!("Slot {shown} · {}{ledger}", kinds.join("、")), cards)
        })
        .collect()
}

fn sync_slots(model: &VecModel<RoutesSlot>, shown: &mut Vec<SlotRow>, rows: Vec<(String, Vec<CardRow>)>) {
    while shown.len() > rows.len() {
        shown.pop();
        model.remove(shown.len());
    }
    for (i, (title, cards)) in rows.into_iter().enumerate() {
        let Some(old) = shown.get_mut(i) else {
            let own = Rc::new(VecModel::from_iter(cards.iter().map(RoutesCard::from)));
            model.push(RoutesSlot { title: title.as_str().into(), cards: own.clone().into() });
            shown.push(SlotRow { title, cards, model: own });
            continue;
        };
        while old.cards.len() > cards.len() {
            old.cards.pop();
            old.model.remove(old.cards.len());
        }
        for (j, c) in cards.iter().enumerate() {
            match old.cards.get(j) {
                Some(o) if o == c => {}
                Some(_) => old.model.set_row_data(j, c.into()),
                None => old.model.push(c.into()),
            }
        }
        old.cards = cards;
        if old.title != title {
            model.set_row_data(i, RoutesSlot { title: title.as_str().into(), cards: old.model.clone().into() });
            old.title = title;
        }
    }
}

fn strings(v: &[String]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from_iter(v.iter().map(SharedString::from)))
}

/// 內容相同就不換模型。
fn set_strings(old: ModelRc<SharedString>, new: &[String], set: impl FnOnce(ModelRc<SharedString>)) {
    if !old.iter().map(String::from).eq(new.iter().cloned()) {
        set(strings(new));
    }
}

// ================================================================ 資料執行緒

fn data_error(e: RoutesError) -> DataError {
    match e {
        RoutesError::Sql(e) => e.into(),
        e => DataError::Invalid(e.to_string()),
    }
}

fn in_group(r: &Route, group: Option<&str>) -> bool {
    group.is_none_or(|g| matches!(&r.target, Target::Group(t) if t == g))
}

/// 讀出整頁的資料;`selected` 不存在時改選(篩選後的)第一條 route。
fn load(c: &Connection, selected: Option<&str>, filter: Option<&str>) -> RoutesResult<Loaded> {
    let tx = c.unchecked_transaction()?; // 全部查詢看到同一個版本
    let routes = store::list_routes(&tx)?;
    let pick = routes
        .iter()
        .find(|r| Some(r.name.as_str()) == selected)
        .or_else(|| routes.iter().find(|r| in_group(r, filter)))
        .or(routes.first());
    let current = match pick {
        Some(r) => Some((r.clone(), store::effective_order(&tx, r)?)),
        None => None,
    };
    let mut status = Status::new();
    for m in store::member_status(&tx, OffsetDateTime::now_utc())? {
        // 本地時間由 SQLite 換算:`time` 沒有啟用讀取本機時區的功能
        let until = match m.quota.cooling_until {
            Some(t) => tx.query_row("SELECT strftime('%m-%d %H:%M', ?1, 'unixepoch', 'localtime')", [t.unix_timestamp()], |r| r.get(0))?,
            None => None,
        };
        status.insert(m.quota.id.clone(), (m, until));
    }
    Ok(Loaded { groups: store::list_groups(&tx)?, routes, status, current })
}
