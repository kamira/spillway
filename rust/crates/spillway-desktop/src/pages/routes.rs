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

use serde_json::Value;
use slint::{ComponentHandle, DataTransfer, Model, ModelRc, SharedString, VecModel};
use spillway_core::quota::MemberQuota;
use spillway_core::rusqlite::Connection;
use spillway_core::store::routes::{
    self as store, Effort, Group, MemberStatus, Mode, OrderEntry, PlannedSlot, Route, RouteSettings, RoutesError, RoutesResult,
    Selector, Target, Weight,
};
use spillway_core::time::OffsetDateTime;

use super::{PageContext, PageController, PageId};
use crate::data::{DataError, DataResult, DataService, Domain};
use crate::view::Page;
use crate::{MainWindow, RoutesApi, RoutesCard, RoutesDialogKind, RoutesSlot, RoutesView, ViewState};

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
                format!("{id} 的權重已改為 {}。", weight.as_str())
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
    /// 外殼被擋下的切頁或結束。
    Resume(Rc<dyn Fn()>),
}

enum Confirm {
    Restore,
    DeleteRoute,
}

#[derive(Default)]
enum View {
    #[default]
    None,
    Route(Box<RouteDraft>),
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
    /// 下一次載入的結果要取代右側內容(換 route、儲存後、重新載入)。
    replace: bool,
    /// 只採用最後一次查詢的結果。
    seq: u64,
    writing: bool,
    /// 等使用者回答,或等寫入完成後要做的事。
    pending: Option<Action>,
    confirm: Option<Confirm>,
    /// 跨頁導覽要開啟的 route,等清單讀到後處理。
    want: Option<String>,
    /// 目前畫面上的 slot;只更新有變的列,避免捲動與焦點跳動。
    shown: Vec<SlotRow>,
    slots: Rc<VecModel<RoutesSlot>>,
}

struct Inner {
    ui: slint::Weak<MainWindow>,
    data: Option<DataService>,
    st: RefCell<State>,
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
        let me = Rc::new(Inner { ui: ui.as_weak(), data: ctx.data.clone(), st: RefCell::default() });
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
        let want = serde_json::from_str::<Value>(filter).ok().and_then(|v| v.get("route")?.as_str().map(str::to_owned));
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
        macro_rules! on {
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
        on!(on_restore_default, |me| me.ask(
            Confirm::Restore,
            "還原預設順序",
            "會清除手動順序與各成員的 effort、權重;未儲存的變更也會捨棄。",
            "還原"
        ));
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
        on!(on_remove_tag, |me, i| me.edit_settings(|s| drop(s.tags.remove(i as usize))));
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
        on!(on_dialog_confirmed, |me| me.dialog_confirmed());
        on!(on_dialog_discarded, |me| me.dialog_discarded());
        on!(on_dialog_canceled, |me| me.dialog_canceled());
    }

    /// 在 GUI 執行緒讀寫畫面狀態;視窗已關閉時不執行。
    fn api<R>(&self, f: impl FnOnce(RoutesApi<'_>) -> R) -> Option<R> {
        self.ui.upgrade().map(|ui| f(ui.global::<RoutesApi>()))
    }

    // ------------------------------------------------------------ 載入

    fn load(&self) {
        let Some(data) = &self.data else {
            self.api(|a| {
                a.set_list_state(ViewState::Empty);
                a.set_list_message("無法讀取 route:資料服務未啟動".into());
            });
            return;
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
                drop(st);
                self.render();
                self.api(|a| {
                    a.set_list_state(ViewState::Error);
                    a.set_list_message(format!("讀取失敗:{e}").into());
                });
                return;
            }
        };
        let replaced = {
            let mut st = self.st.borrow_mut();
            let replace = std::mem::take(&mut st.replace);
            st.groups = loaded.groups;
            st.routes = loaded.routes;
            st.status = loaded.status;
            if !st.filter.as_ref().is_none_or(|f| st.groups.iter().any(|g| g.name == *f)) {
                st.filter = None;
            }
            if dirty {
                false
            } else {
                let next = loaded.current.map(|(route, plan)| RouteDraft::new(route, &plan));
                st.selected = next.as_ref().map(|d| d.base().name.clone());
                match (&st.view, next) {
                    // 內容沒變就保留草稿(與復原紀錄)
                    (View::Route(old), Some(new)) if !replace && old.same_source(&new) => {}
                    (_, Some(new)) => st.view = View::Route(Box::new(new)),
                    (_, None) => st.view = View::None,
                }
                replace
            }
        };
        if replaced {
            self.api(|a| a.set_typed_tags(SharedString::default()));
        }
        self.render();
        let want = self.st.borrow_mut().want.take();
        if let Some(name) = want {
            if self.st.borrow().routes.iter().any(|r| r.name == name) {
                self.select(name);
            } else {
                self.say(&format!("找不到 route {name}"), true, false);
            }
        }
    }

    /// 放棄草稿,改用資料庫的內容。
    fn reload(&self) {
        self.st.borrow_mut().replace = true;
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
        let name = self.st.borrow().selected.clone().unwrap_or_default();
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
                self.st.borrow_mut().selected = Some(name);
                self.reload();
            }
            // 同步執行本控制器的 can_leave 與目標頁的 on_shown,這裡不能持有借用
            Action::Resume(resume) => resume(),
        }
    }

    fn can_leave(self: &Rc<Self>, resume: Rc<dyn Fn()>) -> bool {
        if self.dirty() || self.st.borrow().writing {
            self.request(Action::Resume(resume));
            return false;
        }
        self.close_dialog();
        self.say("", false, false);
        true
    }

    fn select(self: &Rc<Self>, name: String) {
        if self.st.borrow().selected.as_ref() != Some(&name) {
            self.request(Action::Select(name));
        }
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

    fn ask_delete_route(&self) {
        let name = self.st.borrow().selected.clone().unwrap_or_default();
        self.ask(Confirm::DeleteRoute, "刪除 route", &format!("要刪除 route {name} 嗎?"), "刪除");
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
        let Some(confirm) = confirm else { return self.save() };
        let base = match &self.st.borrow().view {
            View::Route(d) => d.base().clone(),
            View::None => return,
        };
        match confirm {
            Confirm::Restore => self.write(
                [Domain::Routes],
                "已還原預設順序。",
                move |c| store::save_route(c, &base, &base.settings, Some(&[])),
                |_| {},
            ),
            Confirm::DeleteRoute => {
                let done = format!("已刪除 route {}。", base.name);
                self.write([Domain::Routes], &done, move |c| store::delete_route(c, &base.name), |st| st.selected = None)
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
        self.api(|a| a.set_typed_tags(SharedString::default()));
        self.render();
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
        if self.st.borrow().writing || self.api(|a| a.get_dialog()) != Some(RoutesDialogKind::None) {
            return;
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
            View::None => return,
        };
        self.write([Domain::Routes], "已儲存。", move |c| store::save_route(c, &base, &settings, order.as_deref()), |_| {});
    }

    fn write<const N: usize>(
        self: &Rc<Self>,
        domains: [Domain; N],
        message: &str,
        f: impl FnOnce(&Connection) -> RoutesResult<()> + Send + 'static,
        after: impl FnOnce(&mut State) + Send + 'static,
    ) {
        let Some(data) = &self.data else { return };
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
            View::None => return,
        };
        f(&mut s);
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
        self.edit_settings(|s| {
            if !tag.is_empty() && !s.tags.contains(&tag) {
                s.tags.push(tag);
            }
        });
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
            View::None => None,
        };
        if let Some(from) = from {
            self.edit(Edit::Slot { from, to });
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
        a.set_list_state(if names.is_empty() { ViewState::Empty } else { ViewState::Ready });
        a.set_list_message(if st.routes.is_empty() { "還沒有 route" } else { "這個群組沒有 route" }.into());
        set_strings(a.get_routes(), &names, |m| a.set_routes(m));
        a.set_selected(st.selected.as_deref().unwrap_or_default().into());
        a.set_busy(st.writing);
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
                let (r, s) = (d.base(), d.settings());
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
                a.set_mode(index_of(Mode::ALL, s.mode));
                a.set_record(match s.record_context {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                });
                a.set_precheck(s.budget_precheck);
                set_strings(a.get_tags(), &s.tags, |m| a.set_tags(m));
                slot_rows(d, &st.status)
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
