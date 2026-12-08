//! CHG-20261207-02 T5、T6:Route 與群組頁。
//! L1:`RouteDraft` 與顯示文字(純邏輯);L2:Slint 測試後端搭配暫存資料庫,依無障礙名稱與指標事件操作。

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize, Model, SharedString};
use spillway_core::db;
use spillway_core::rusqlite::Connection;
use spillway_core::store::catalog::MemberEntry;
use spillway_core::store::routes::{
    self as store, Effort, Group, Mode, OrderEntry, PlannedEntry, PlannedSlot, Route, RouteSettings, Selector, Target, Weight,
};
use spillway_desktop::data::{DataService, Domain};
use spillway_desktop::pages::routes::{Edit, RouteDraft};
use spillway_desktop::pages::{self, PageContext, registry};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::{MainWindow, Quit, RoutesApi, RoutesDialogKind, RoutesView, ViewState, wire_full};

fn plan(slots: &[(i64, &[&str])]) -> Vec<PlannedSlot> {
    let entry = |id: &&str| PlannedEntry {
        member: MemberEntry { id: id.to_string(), model_name: "m".into(), kind: "api".into(), enabled: true },
        effort: None,
        weight: Weight::Medium,
        unsorted: id.starts_with('u'),
    };
    slots.iter().map(|(n, ids)| PlannedSlot { number: *n, entries: ids.iter().map(entry).collect() }).collect()
}

fn settings() -> RouteSettings {
    RouteSettings { mode: Mode::Task, tags: vec![], record_context: None, budget_precheck: false }
}

fn draft(slots: &[(i64, &[&str])]) -> RouteDraft {
    let r = Route { name: "r".into(), target: Target::Tags(Selector::default()), settings: settings(), targets: vec![] };
    RouteDraft::new(r, &plan(slots))
}

fn shape(d: &RouteDraft) -> String {
    d.slots().iter().map(|s| s.iter().map(|c| c.id.as_str()).collect::<Vec<_>>().join(",")).collect::<Vec<_>>().join("|")
}

fn card(id: &str, slot: usize, before: Option<usize>) -> Edit {
    Edit::Card { id: id.into(), slot, before }
}

#[test]
fn draft_moves_cards_and_slots() {
    let start: &[(i64, &[&str])] = &[(1, &["a", "b", "c"]), (2, &["d"]), (3, &["e"])];
    let cases: &[(Edit, &str)] = &[
        (card("a", 1, None), "b,c|d,a|e"),
        (card("a", 1, Some(0)), "b,c|a,d|e"),
        (card("a", 0, None), "b,c,a|d|e"),
        (card("a", 0, Some(2)), "b,a,c|d|e"),
        (card("c", 0, Some(0)), "c,a,b|d|e"),
        (card("d", 0, None), "a,b,c,d|e"),
        (card("d", 2, None), "a,b,c|e,d"),
        (Edit::NewSlot { id: "b".into() }, "b|a,c|d|e"),
        (Edit::NewSlot { id: "e".into() }, "e|a,b,c|d"),
        (Edit::Slot { from: 0, to: 3 }, "d|e|a,b,c"),
        (Edit::Slot { from: 2, to: 0 }, "e|a,b,c|d"),
        (Edit::Slot { from: 0, to: 2 }, "d|a,b,c|e"),
    ];
    for (edit, want) in cases {
        let mut d = draft(start);
        assert!(d.apply(edit.clone()), "{edit:?}");
        assert_eq!(shape(&d), *want, "{edit:?}");
        assert!(d.dirty() && d.order().is_some() && d.can_undo());
        assert!(d.undo());
        assert_eq!((shape(&d).as_str(), d.dirty(), d.can_undo()), ("a,b,c|d|e", false, false));
        assert!(!d.undo());
    }
}

#[test]
fn moves_without_effect_change_nothing() {
    let mut d = draft(&[(1, &["a", "b"]), (2, &["c"])]);
    for edit in [
        card("a", 0, Some(0)),
        card("a", 0, Some(1)),
        card("b", 0, None),
        card("c", 1, None),
        card("zz", 0, None),
        card("a", 9, None),
        Edit::Slot { from: 0, to: 0 },
        Edit::Slot { from: 0, to: 1 },
        Edit::Slot { from: 5, to: 0 },
        Edit::Slot { from: 0, to: 3 },
        Edit::Weight { id: "a".into(), weight: Weight::Medium },
        Edit::Effort { id: "zz".into(), effort: Some(Effort::Low) },
        Edit::Settings(settings()),
    ] {
        assert!(!d.apply(edit.clone()), "{edit:?}");
        assert!(!d.dirty() && !d.can_undo(), "{edit:?}");
    }
    let mut one = draft(&[(1, &["a"]), (2, &["b"])]);
    assert!(!one.apply(Edit::NewSlot { id: "a".into() }), "已經單獨在第一個 slot");
}

#[test]
fn draft_keeps_every_card_once_and_no_empty_slot() {
    let ids: BTreeSet<&str> = ["a", "b", "c", "d"].into();
    let shapes: &[&[(i64, &[&str])]] = &[
        &[(1, &["a", "b", "c", "d"])],
        &[(1, &["a", "b"]), (2, &["c", "d"])],
        &[(1, &["a"]), (2, &["b", "c"]), (3, &["d"])],
        &[(1, &["a"]), (2, &["b"]), (3, &["c"]), (4, &["d"])],
    ];
    for s in shapes {
        let mut edits = vec![];
        for id in &ids {
            edits.push(Edit::NewSlot { id: id.to_string() });
            for slot in 0..6 {
                edits.push(card(id, slot, None));
                edits.extend((0..6).map(|b| card(id, slot, Some(b))));
            }
        }
        edits.extend((0..6).flat_map(|from| (0..6).map(move |to| Edit::Slot { from, to })));
        for first in &edits {
            for second in &edits {
                let mut d = draft(s);
                d.apply(first.clone());
                d.apply(second.clone());
                let all: Vec<&str> = d.slots().iter().flatten().map(|c| c.id.as_str()).collect();
                assert_eq!(all.len(), 4, "{first:?} {second:?}");
                assert_eq!(all.into_iter().collect::<BTreeSet<_>>(), ids);
                assert!(d.slots().iter().all(|x| !x.is_empty()), "{first:?} {second:?}");
            }
        }
    }
}

#[test]
fn draft_tracks_notes_unsorted_and_saved_order() {
    let mut d = draft(&[(1, &["a"]), (4, &["u1", "u2"])]);
    assert_eq!((d.order(), d.ledger_number(1), d.shown_number(4), d.shown_number(9)), (None, Some(4), 2, 9));
    assert!(d.apply(card("u1", 0, None)));
    assert_eq!(d.note(), "u1 已移到 slot 1。");
    assert_eq!(d.ledger_number(1), None, "順序變更後帳本編號未知");
    let unsorted: Vec<bool> = d.slots().iter().flatten().map(|c| c.unsorted).collect();
    assert_eq!(unsorted, [false, false, true]);
    assert!(d.apply(Edit::Effort { id: "a".into(), effort: Some(Effort::Max) }));
    assert!(d.apply(Edit::Weight { id: "a".into(), weight: Weight::High }));
    let order = d.order().unwrap();
    assert_eq!(order.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
    assert_eq!((order[0][0].effort, order[0][0].weight), (Some(Effort::Max), Weight::High));
    assert!(d.undo() && d.undo() && d.undo());
    assert!(!d.dirty() && d.note().is_empty());
}

#[test]
fn settings_only_changes_leave_the_order_alone() {
    let mut d = draft(&[(1, &["a"])]);
    assert!(d.apply(Edit::Settings(RouteSettings { mode: Mode::Chat, ..settings() })));
    assert!(d.dirty());
    assert_eq!(d.order(), None);
    assert!(d.apply(Edit::Settings(settings())));
    assert!(!d.dirty(), "改回原值就沒有未儲存的變更");
    assert!(d.can_undo());
}

// ================================================================ L2:畫面

type Jobs = Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>;

struct App {
    ui: MainWindow,
    data: Option<DataService>,
    jobs: Jobs,
    dir: PathBuf,
    /// 「別處」的連線(閘道或 Python 版)。
    db: Connection,
    quit: Rc<Quit>,
    quits: Rc<Cell<u32>>,
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(d) = &self.data {
            d.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const ROUTES: i32 = 2;

fn start_with(tag: &str, with_data: bool, seed: impl FnOnce(&Connection)) -> App {
    i_slint_backend_testing::init_no_event_loop();
    let dir = std::env::temp_dir().join(format!("spillway-desktop-routes-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(db::DB_FILENAME);
    let conn = db::open(&file).unwrap();
    seed(&conn);
    let jobs: Jobs = Arc::default();
    let q = jobs.clone();
    // 外部寫入的偵測間隔拉長:測試自己決定何時發事件
    let data = with_data.then(|| {
        DataService::start_with_interval(&file, Arc::new(move |job| q.lock().unwrap().push(job)), Duration::from_secs(3600)).unwrap()
    });
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1200.0, 1500.0));
    let prefs = Rc::new(RefCell::new(SettingsFile::load(&dir)));
    let ctx = PageContext { data: data.clone(), data_dir: dir.clone(), prefs, gateway: None, tray: None };
    let pages = wire_full(&ui, ctx, registry());
    let quits = Rc::new(Cell::new(0));
    let n = quits.clone();
    let quit = Quit::new(&ui, pages, move || n.set(n.get() + 1), || {});
    ui.show().unwrap();
    let app = App { ui, data, jobs, dir, db: conn, quit, quits };
    app.go(ROUTES, "");
    app
}

fn start(tag: &str) -> App {
    start_with(tag, true, seed)
}

/// mockup 的成員:review 是 task route,預設順序為 cli、api、local 三個 slot;quick 是 chat route。
fn seed(c: &Connection) {
    c.execute_batch(
        r#"INSERT INTO deployments (id, model_name, kind, provider, model, capabilities) VALUES
             ('claude-cli', 'm', 'cli', 'claude-cli', 'x', '{"efforts": ["low", "high"]}'),
             ('codex-cli', 'm', 'cli', 'codex-cli', 'x', '{}'),
             ('anthropic-api', 'm', 'api', 'anthropic', 'x', '{"efforts": ["low", "medium"]}'),
             ('openai-api', 'm', 'api', 'openai', 'x', '{}'),
             ('qwen', 'm', 'local', 'hosted_vllm', 'x', '{}');
           INSERT INTO deployment_tags (deployment_id, tag) SELECT id, 'code' FROM deployments;
           INSERT INTO budgets (deployment_id, type, limit_amount) VALUES ('anthropic-api', 'usd', 50), ('claude-cli', 'credit_pool', 100);
           INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES
             (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), 'anthropic-api', 'ok', 13.9),
             (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), 'claude-cli', 'ok', 100);"#,
    )
    .unwrap();
    let all = Selector { all: vec!["code".into()], ..Default::default() };
    store::create_group(c, &Group { name: "coding".into(), selector: all }).unwrap();
    store::create_route(c, "review", &Target::Group("coding".into()), &settings()).unwrap();
    store::create_route(c, "quick", &Target::Tags(Selector::default()), &RouteSettings { mode: Mode::Chat, ..settings() }).unwrap();
}

impl App {
    /// 執行到資料執行緒與 GUI 佇列都沒有工作(回呼可能再送出查詢,所以多走幾輪)。
    fn settle(&self) {
        for _ in 0..5 {
            if let Some(data) = &self.data {
                let done = Arc::new(AtomicBool::new(false));
                let d = done.clone();
                data.query(|_| Ok(()), move |_| d.store(true, Ordering::SeqCst));
                let deadline = Instant::now() + Duration::from_secs(20);
                while !done.load(Ordering::SeqCst) {
                    assert!(Instant::now() < deadline, "資料執行緒沒有回應");
                    let jobs: Vec<_> = self.jobs.lock().unwrap().drain(..).collect();
                    jobs.into_iter().for_each(|j| j());
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            slint::platform::update_timers_and_animations();
        }
    }
    fn go(&self, page: i32, filter: &str) {
        self.ui.invoke_navigate(page, filter.into());
        self.settle();
    }
    fn api(&self) -> RoutesApi<'_> {
        self.ui.global::<RoutesApi>()
    }
    fn find(&self, role: AccessibleRole, label: &str) -> Option<ElementHandle> {
        ElementHandle::find_by_accessible_label(&self.ui, label).find(|e| e.accessible_role() == Some(role))
    }
    #[track_caller]
    fn get(&self, role: AccessibleRole, label: &str) -> ElementHandle {
        self.find(role, label).unwrap_or_else(|| panic!("找不到 {role:?}「{label}」"))
    }
    fn sees(&self, text: &str) -> bool {
        self.find(AccessibleRole::Text, text).is_some()
    }
    fn enabled(&self, label: &str) -> bool {
        self.get(AccessibleRole::Button, label).accessible_enabled() != Some(false)
    }
    #[track_caller]
    fn press(&self, label: &str) {
        assert!(self.enabled(label), "「{label}」停用中");
        self.get(AccessibleRole::Button, label).invoke_accessible_default_action();
        self.settle();
    }
    #[track_caller]
    fn type_in(&self, label: &str, text: &str) {
        self.get(AccessibleRole::TextInput, label).set_accessible_value(text);
        self.settle();
    }
    #[track_caller]
    fn select(&self, route: &str) {
        self.get(AccessibleRole::ListItem, route).invoke_accessible_default_action();
        self.settle();
    }
    #[track_caller]
    fn pick(&self, menu: &str, text: &str) {
        let m = self.get(AccessibleRole::Combobox, menu);
        m.invoke_accessible_expand_action();
        m.query_descendants()
            .match_accessible_role(AccessibleRole::ListItem)
            .find_all()
            .into_iter()
            .find(|e| e.accessible_label().as_deref() == Some(text))
            .unwrap_or_else(|| panic!("「{menu}」沒有「{text}」"))
            .invoke_accessible_default_action();
        self.settle();
    }
    #[track_caller]
    fn value(&self, menu: &str) -> String {
        self.get(AccessibleRole::Combobox, menu).accessible_value().unwrap_or_default().to_string()
    }
    /// 以滑鼠從元件左上角內側(把手)拖到目標元件的相對高度。
    #[track_caller]
    fn drag(&self, from: &str, to: &str, at: f32) {
        let (a, b) = (self.get(AccessibleRole::Groupbox, from), self.get(AccessibleRole::Groupbox, to));
        let (p, q, s) = (a.absolute_position(), b.absolute_position(), b.size());
        let start = LogicalPosition::new(p.x + 15.0, p.y + 18.0);
        let end = LogicalPosition::new(q.x + s.width - 30.0, q.y + s.height * at);
        let w = self.ui.window();
        w.dispatch_event(WindowEvent::PointerMoved { position: start });
        w.dispatch_event(WindowEvent::PointerPressed { position: start, button: PointerEventButton::Left });
        // 每步約 10 px:一步就跳出卡片時,拖曳不會開始
        let steps = ((end.x - start.x).hypot(end.y - start.y) / 10.0).ceil().max(2.0) as i32;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
            let position = LogicalPosition::new(start.x + (end.x - start.x) * t, start.y + (end.y - start.y) * t);
            w.dispatch_event(WindowEvent::PointerMoved { position });
        }
        w.dispatch_event(WindowEvent::PointerReleased { position: end, button: PointerEventButton::Left });
        self.settle();
    }
    fn ctrl(&self, key: &str) {
        let w = self.ui.window();
        let control: SharedString = Key::Control.into();
        w.dispatch_event(WindowEvent::KeyPressed { text: control.clone() });
        w.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        w.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        w.dispatch_event(WindowEvent::KeyReleased { text: control });
        self.settle();
    }
    fn event(&self, d: Domain) {
        pages::Pages::current().unwrap().data_changed(&self.ui, d);
        self.settle();
    }
    /// 畫面上的順序,例如 `a,b|c`。
    fn shape(&self) -> String {
        let slots: Vec<String> = self
            .api()
            .get_slots()
            .iter()
            .map(|s| s.cards.iter().map(|c| c.id.to_string()).collect::<Vec<_>>().join(","))
            .collect();
        slots.join("|")
    }
    fn titles(&self) -> Vec<String> {
        self.api().get_slots().iter().map(|s| s.title.to_string()).collect()
    }
    fn remaining(&self, id: &str) -> String {
        self.api().get_slots().iter().flat_map(|s| s.cards.iter().collect::<Vec<_>>()).find(|c| c.id == id).unwrap().remaining.into()
    }
    fn stored(&self, route: &str) -> Route {
        store::load_route(&self.db, route).unwrap()
    }
    /// 資料庫裡的手動順序。
    fn saved(&self, route: &str) -> String {
        let mut out = String::new();
        let mut last = None;
        for t in self.stored(route).targets {
            if let Some(slot) = last {
                out.push(if slot == t.slot { ',' } else { '|' });
            }
            last = Some(t.slot);
            out.push_str(&t.deployment);
        }
        out
    }
}

const DEFAULT: &str = "claude-cli,codex-cli|anthropic-api,openai-api|qwen";

#[test]
fn shows_the_selected_route_with_quota() {
    let app = start("show");
    app.db
        .execute_batch("INSERT INTO cooldowns (deployment_id, exhausted_until, reason) VALUES ('openai-api', '2999-01-01T12:34:00Z', 'rate_limited');")
        .unwrap();
    app.db.execute("UPDATE deployments SET enabled = 0 WHERE id = 'qwen'", []).unwrap();
    app.select("review");
    assert_eq!(app.shape(), DEFAULT);
    assert_eq!(app.titles(), ["Slot 1 · 訂閱", "Slot 2 · API", "Slot 3 · local"]);
    assert_eq!(app.remaining("anthropic-api"), "$36.10");
    assert_eq!(app.remaining("claude-cli"), "0%");
    assert_eq!(app.remaining("codex-cli"), "不回報");
    assert_eq!(app.remaining("qwen"), "無限制");
    assert!(app.remaining("openai-api").starts_with("冷卻至 01-0"), "{}", app.remaining("openai-api"));
    assert!(app.sees("停用") && app.sees("群組 coding") && app.sees("順序來源:預設"));
    assert!(!app.api().get_dirty() && !app.enabled("儲存") && !app.enabled("還原預設順序"));
    app.select("quick");
    assert_eq!(app.shape(), "anthropic-api,openai-api|qwen", "chat route 不含 CLI");
    assert_eq!(app.titles(), ["Slot 1 · API(帳本編號 2)", "Slot 2 · local(帳本編號 3)"]);
    assert!(app.sees("tag 條件:不限"));
}

#[test]
fn dragging_moves_cards_and_slots() {
    let app = start("drag");
    app.select("review");
    app.drag("claude-cli", "anthropic-api", 0.9);
    assert_eq!(app.shape(), "codex-cli|anthropic-api,claude-cli,openai-api|qwen");
    assert!(app.sees("有未儲存的變更") && app.sees("claude-cli 已移到 slot 2。離開此頁前會提示。"));
    app.drag("qwen", "anthropic-api", 0.1);
    assert_eq!(app.shape(), "codex-cli|qwen,anthropic-api,claude-cli,openai-api");
    app.drag("openai-api", "新 slot", 0.5);
    assert_eq!(app.shape(), "openai-api|codex-cli|qwen,anthropic-api,claude-cli");
    // slot 標題列(拖曳把手)上放開卡片:加到該 slot 最後
    app.drag("qwen", "Slot 1 · API", 0.1);
    assert_eq!(app.shape(), "openai-api,qwen|codex-cli|anthropic-api,claude-cli");
    app.drag("Slot 1 · API、local", "Slot 3 · 訂閱、API", 0.9);
    assert_eq!(app.shape(), "codex-cli|anthropic-api,claude-cli|openai-api,qwen");
    // slot 不能放進「新 slot」
    app.drag("Slot 1 · 訂閱", "新 slot", 0.5);
    assert_eq!(app.shape(), "codex-cli|anthropic-api,claude-cli|openai-api,qwen");
    for _ in 0..5 {
        app.press("復原");
    }
    assert_eq!(app.shape(), DEFAULT);
    assert!(!app.api().get_dirty() && !app.enabled("復原"));
}

#[test]
fn menus_and_buttons_do_the_same_and_save_writes_the_order() {
    let app = start("menu");
    app.select("review");
    app.pick("claude-cli 移到", "Slot 2");
    app.pick("qwen 移到", "新 slot");
    assert_eq!(app.shape(), "qwen|codex-cli|anthropic-api,openai-api,claude-cli");
    app.press("Slot 3 上移");
    app.press("Slot 1 下移");
    assert_eq!(app.shape(), "anthropic-api,openai-api,claude-cli|qwen|codex-cli");
    app.pick("claude-cli effort", "high");
    app.pick("claude-cli 權重", "高");
    app.pick("記錄 context", "不記錄");
    app.get(AccessibleRole::Checkbox, "預估額度檢查").invoke_accessible_default_action();
    app.type_in("Route tag", " a,b ");
    assert_eq!(app.saved("review"), "", "還沒儲存");
    app.press("儲存");
    assert_eq!(app.saved("review"), "anthropic-api,openai-api,claude-cli|qwen|codex-cli");
    let r = app.stored("review");
    assert_eq!((r.targets[2].effort, r.targets[2].weight), (Some(Effort::High), Weight::High));
    assert_eq!((r.settings.record_context, r.settings.budget_precheck), (Some(false), true));
    assert_eq!(r.settings.tags, ["a,b"], "輸入中的 tag 一併儲存,逗號不拆開");
    assert!(!app.api().get_dirty() && app.sees("順序來源:手動") && app.sees("已儲存。"));
    assert_eq!((app.value("claude-cli effort"), app.value("claude-cli 權重")), ("high".into(), "高".into()));
    assert_eq!(app.api().get_typed_tags(), "");
}

#[test]
fn a_conflict_writes_nothing_and_offers_reload() {
    let app = start("conflict");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    let base = app.stored("review");
    store::save_route(&app.db, &base, &RouteSettings { mode: Mode::Chat, ..settings() }, None).unwrap();
    app.press("儲存");
    assert_eq!(app.saved("review"), "");
    assert!(app.sees("內容已在別處變更,沒有儲存"));
    assert!(app.shape().starts_with("qwen|"), "草稿保留");
    app.press("捨棄變更並重新載入");
    assert_eq!((app.shape().as_str(), app.value("模式").as_str()), ("anthropic-api,openai-api|qwen", "chat"));
    assert!(!app.api().get_dirty() && app.api().get_notice().is_empty());
}

#[test]
fn switching_routes_asks_about_unsaved_changes() {
    let app = start("switch");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    app.select("quick");
    assert_eq!(app.api().get_selected(), "review");
    app.press("取消");
    assert!(app.shape().starts_with("qwen|") && app.api().get_dialog() == RoutesDialogKind::None);
    app.select("quick");
    app.press("捨棄");
    assert_eq!((app.api().get_selected().as_str(), app.saved("review").as_str()), ("quick", ""));
    app.select("review");
    assert_eq!(app.shape(), DEFAULT);
    app.pick("qwen 移到", "新 slot");
    app.select("quick");
    app.press("確認儲存");
    assert_eq!(app.api().get_selected(), "quick");
    assert!(app.saved("review").starts_with("qwen|"));
    // 只有輸入中的 tag 也算未儲存
    app.type_in("Route tag", "x");
    app.select("review");
    assert_eq!(app.api().get_dialog(), RoutesDialogKind::Unsaved);
}

#[test]
fn leaving_the_page_or_quitting_waits_for_the_answer() {
    let app = start("leave");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    app.go(0, "");
    assert_eq!(app.ui.get_page(), ROUTES);
    app.press("取消");
    assert!(!app.quit.request());
    app.settle();
    assert_eq!((app.quits.get(), app.ui.get_page()), (0, ROUTES));
    // 又要求切頁:以最後一次為準
    app.go(0, "");
    app.press("確認儲存");
    assert_eq!((app.ui.get_page(), app.quits.get()), (0, 0));
    assert!(app.saved("review").starts_with("qwen|"));
    app.go(ROUTES, "");
    app.pick("qwen 權重", "低");
    assert!(!app.quit.request());
    app.press("捨棄");
    assert_eq!(app.quits.get(), 1);
    assert_eq!(app.stored("review").targets[0].weight, Weight::Medium);
}

#[test]
fn a_failed_save_keeps_the_draft_and_stays() {
    let app = start("leave-fail");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    store::delete_route(&app.db, "review").unwrap();
    app.go(0, "");
    app.press("確認儲存");
    assert_eq!(app.ui.get_page(), ROUTES);
    assert!(app.shape().starts_with("qwen|") && app.api().get_dirty() && app.api().get_notice_error());
    app.press("捨棄變更並重新載入");
    assert_eq!((app.api().get_selected().as_str(), app.api().get_dirty()), ("quick", false));
}

#[test]
fn data_events_update_quota_but_not_the_draft() {
    let app = start("events");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    app.db
        .execute_batch(
            "INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), 'anthropic-api', 'ok', 6.1);
             UPDATE deployments SET enabled = 0 WHERE id = 'codex-cli';",
        )
        .unwrap();
    app.event(Domain::Ledger);
    assert_eq!(app.remaining("anthropic-api"), "$30.00");
    assert!(app.shape().starts_with("qwen|") && app.enabled("復原") && app.sees("停用"));
    // 沒有未儲存的變更時,復原紀錄也不因帳本事件消失;內容變了才重新載入
    app.press("復原");
    app.pick("模式", "chat");
    app.pick("模式", "task");
    app.event(Domain::Ledger);
    assert!(!app.api().get_dirty() && app.enabled("復原"));
    app.db.execute("DELETE FROM deployment_tags WHERE deployment_id = 'qwen'", []).unwrap();
    app.event(Domain::Members);
    assert_eq!(app.shape(), "claude-cli,codex-cli|anthropic-api,openai-api");
}

#[test]
fn restore_default_and_delete_ask_first() {
    let app = start("delete");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    app.press("儲存");
    app.press("還原預設順序");
    app.press("取消");
    assert!(app.saved("review").starts_with("qwen|"));
    app.press("還原預設順序");
    app.press("確認還原");
    assert_eq!((app.saved("review").as_str(), app.shape().as_str()), ("", DEFAULT));
    app.press("刪除 route");
    assert!(app.sees("要刪除 route review 嗎?"));
    app.press("確認刪除");
    assert!(store::load_route(&app.db, "review").is_err());
    assert_eq!(app.api().get_selected(), "quick", "改選清單中的其他 route");
}

#[test]
fn shortcuts_save_and_undo_but_not_behind_a_dialog() {
    let app = start("keys");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    app.pick("qwen 移到", "Slot 2");
    app.ctrl("z");
    assert!(app.shape().starts_with("qwen|"), "{}", app.shape());
    app.select("quick");
    app.ctrl("s");
    assert_eq!(app.saved("review"), "", "對話框開啟時快捷鍵無效");
    app.ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
    app.settle();
    assert_eq!(app.api().get_dialog(), RoutesDialogKind::None);
    app.ctrl("s");
    assert!(app.saved("review").starts_with("qwen|"));
}

#[test]
fn marks_unsorted_unused_and_unsupported_values() {
    let app = start("marks");
    let order = [vec![OrderEntry { deployment: "claude-cli".into(), effort: Some(Effort::Max), weight: Weight::Low }]];
    store::save_route(&app.db, &app.stored("review"), &settings(), Some(&order)).unwrap();
    app.select("review");
    assert_eq!(app.value("claude-cli effort"), "max(不在能力清單)");
    assert!(app.sees("未排序") && app.sees("順序來源:手動"));
    app.pick("claude-cli effort", "不指定");
    assert_eq!(app.value("claude-cli effort"), "不指定");
    app.ctrl("z");
    assert_eq!(app.value("claude-cli effort"), "max(不在能力清單)");
    app.pick("模式", "chat");
    assert!(app.sees("chat 不使用"));
}

#[test]
fn filters_by_group_and_opens_members() {
    let app = start("filter");
    let names = |a: &App| a.api().get_routes().iter().map(|r| r.to_string()).collect::<Vec<_>>();
    assert_eq!(names(&app), ["quick", "review"]);
    app.pick("群組", "coding");
    assert_eq!(names(&app), ["review"]);
    app.pick("群組", "全部");
    app.select("review");
    app.press("開啟成員 qwen");
    assert_eq!(app.ui.get_page(), 1);
}

#[test]
fn without_the_data_service_the_page_says_so() {
    let app = start_with("nodata", false, |_| {});
    assert_eq!(app.api().get_list_state(), ViewState::Empty);
    assert!(app.sees("無法讀取 route:資料服務未啟動"));
    assert!(app.quit.request());
}

#[test]
fn without_routes_the_page_says_so() {
    let app = start_with("noroutes", true, |_| {});
    assert!(app.sees("還沒有 route") && app.api().get_view() == RoutesView::None);
}

#[test]
fn an_external_drop_is_ignored() {
    let app = start("external");
    app.select("review");
    app.api().invoke_drop_new(slint::DataTransfer::from(SharedString::from("card:qwen")));
    assert!(!app.api().invoke_is_card(slint::DataTransfer::from(SharedString::from("qwen"))));
    assert_eq!(app.shape(), DEFAULT);
}
