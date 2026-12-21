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
    self as store, DryRun, DryRunEntry, DryRunSlot, Effort, ExcludeReason, Group, Mode, OrderEntry, PlannedEntry, PlannedSlot, Route, RouteSettings, Selector, Target, Weight,
};
use spillway_desktop::data::{DataService, Domain};
use spillway_desktop::pages::routes::{Edit, RouteDraft, dry_run_lines};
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
    assert!(app.sees("claude-cli 的權重已改為高。離開此頁前會提示。"));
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

// ================================================================ T6:群組、新增 route、試算、跨頁導覽

impl App {
    /// 讓延遲 300 ms 的預覽執行。
    fn wait_preview(&self) {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(350));
        self.settle();
    }
    fn preview(&self) -> Vec<String> {
        self.api().get_preview().iter().map(|p| p.id.to_string()).collect()
    }
    fn lines(&self) -> Vec<(String, String)> {
        self.api().get_dry_lines().iter().map(|l| (l.label.to_string(), l.text.to_string())).collect()
    }
    #[track_caller]
    fn radio(&self, label: &str) {
        self.get(AccessibleRole::RadioButton, label).invoke_accessible_default_action();
        self.settle();
    }
    fn group(&self, name: &str) -> Option<Selector> {
        store::list_groups(&self.db).unwrap().into_iter().find(|g| g.name == name).map(|g| g.selector)
    }
}

#[test]
fn remaining_text_covers_every_kind() {
    let app = start("remaining");
    app.db.execute("UPDATE budgets SET limit_amount = 10 WHERE deployment_id = 'anthropic-api'", []).unwrap();
    app.select("review");
    assert_eq!(app.remaining("openai-api"), "不限");
    assert_eq!(app.remaining("anthropic-api"), "$0.00", "超支不顯示負數");
}

#[test]
fn dry_run_text_names_every_reason_and_unchecked_item() {
    let entry = |id: &str| DryRunEntry { deployment: id.into(), unsorted: id == "b", out_p50: 500, out_p90: 2000 };
    let run = DryRun {
        slots: vec![DryRunSlot { number: 4, entries: vec![entry("a"), entry("b")] }],
        excluded: [
            ExcludeReason::Disabled,
            ExcludeReason::ChatExcludesCli,
            ExcludeReason::CtxExceeded,
            ExcludeReason::Cooling,
            ExcludeReason::QuotaExhausted,
        ]
        .map(|r| ("x".to_string(), r))
        .to_vec(),
        precheck_skipped: true,
    };
    let d = draft(&[(1, &["z"]), (4, &["a", "b"])]);
    let lines = dry_run_lines(&run, &d);
    assert_eq!(lines[0], ("第一順位".into(), "a".into()));
    assert_eq!(lines[1], ("Slot 2".into(), "a(輸出 P50 500 / P90 2000)、b(未排序,輸出 P50 500 / P90 2000)".into()));
    assert_eq!(lines[2], ("排除".into(), "x:已停用;x:chat 模式不使用 CLI;x:超過 context 上限;x:冷卻中;x:額度用完".into()));
    assert_eq!(
        lines[3],
        ("未檢查".into(), "模組是否可用、CLI 同時執行數、local 健康、預估花費(此 route 勾選了預估額度檢查,本次沒有套用)".into())
    );
    assert_eq!(lines.len(), 4);
    let mut dirty = draft(&[(1, &["z"]), (4, &["a", "b"])]);
    dirty.apply(Edit::NewSlot { id: "b".into() });
    let none = DryRun { slots: vec![], excluded: vec![], precheck_skipped: false };
    let lines = dry_run_lines(&none, &dirty);
    assert_eq!(lines[0], ("第一順位".into(), "沒有可用的成員".into()));
    assert_eq!(lines.last().unwrap(), &("注意".into(), "有未儲存的變更,沒有列入試算".into()));
}

#[test]
fn dry_run_shows_the_saved_route_and_writes_nothing() {
    let app = start("dry");
    app.select("review");
    let rows = |a: &App| a.db.query_row("SELECT count(*) FROM usage_ledger", [], |r| r.get::<_, i64>(0)).unwrap();
    let before = rows(&app);
    app.press("試算(dry-run)");
    let lines = app.lines();
    assert_eq!(lines[0], ("第一順位".into(), "codex-cli".into()), "claude-cli 的額度用完");
    assert!(lines.contains(&("排除".into(), "claude-cli:額度用完".into())), "{lines:?}");
    assert!(app.sees("codex-cli") && rows(&app) == before && app.saved("review").is_empty());
    app.press("關閉試算結果");
    assert!(app.lines().is_empty());
    app.pick("qwen 移到", "新 slot");
    app.press("試算(dry-run)");
    assert_eq!(app.lines()[0].1, "codex-cli", "草稿不列入");
    assert!(app.lines().iter().any(|l| l.0 == "注意"));
    app.press("儲存");
    assert!(app.lines().is_empty(), "儲存後舊結果不再適用");
}

#[test]
fn a_group_is_created_previewed_edited_and_deleted() {
    let app = start("group");
    assert!(!app.enabled("編輯群組"));
    app.press("新增群組");
    assert_eq!(app.preview().len(), 5, "空條件符合全部成員");
    app.type_in("名稱", "fast one");
    app.db.execute("INSERT INTO deployment_tags VALUES ('qwen', 'slow'), ('codex-cli', 'slow,old')", []).unwrap();
    app.type_in("排除", "slow");
    assert_eq!(app.preview().len(), 5, "延遲中");
    app.wait_preview();
    assert_eq!(app.preview(), ["anthropic-api", "claude-cli", "codex-cli", "openai-api"]);
    assert!(app.sees("符合的成員(4)"));
    app.press("新增");
    assert!(app.sees("群組名稱不可含空白或不可見字元") && app.group("fast one").is_none());
    assert_eq!(app.api().get_form_name(), "fast one", "表單保留");
    app.type_in("名稱", "fast");
    app.press("新增");
    assert_eq!(app.group("fast").unwrap().none, ["slow"]);
    assert_eq!((app.value("群組").as_str(), app.api().get_form_locked()), ("fast", true));

    // 編輯:加入 tag、移除 tag
    app.get(AccessibleRole::TextInput, "全部包含").set_accessible_value("code");
    app.api().invoke_form_add_tags();
    app.press("移除 排除 slow");
    app.wait_preview();
    assert_eq!(app.preview().len(), 5);
    app.press("儲存群組");
    assert_eq!(app.group("fast").unwrap(), Selector { all: vec!["code".into()], ..Default::default() });

    app.press("刪除群組");
    app.press("確認刪除");
    assert!(app.group("fast").is_none());
    assert_eq!((app.value("群組").as_str(), app.api().get_view()), ("全部", RoutesView::Route));
}

#[test]
fn a_group_in_use_cannot_be_deleted_and_conflicts_are_reported() {
    let app = start("inuse");
    app.pick("群組", "coding");
    app.press("編輯群組");
    assert!(app.sees("使用此群組的 route:review"));
    app.press("刪除群組");
    app.press("確認刪除");
    assert!(app.sees("群組 coding 仍被 route 使用,不能刪除:review") && app.group("coding").is_some());
    app.type_in("排除", "x");
    let now = Group { name: "coding".into(), selector: app.group("coding").unwrap() };
    store::update_group(&app.db, &now, &Selector { any: vec!["other".into()], ..Default::default() }).unwrap();
    app.press("儲存群組");
    assert!(app.sees("內容已在別處變更,沒有儲存"));
    app.press("捨棄變更並重新載入");
    assert_eq!(app.api().get_form_any().iter().collect::<Vec<_>>(), ["other"]);
    assert!(!app.api().get_dirty() && app.api().get_typed_none().is_empty());
    app.press("取消編輯");
    assert_eq!((app.api().get_view(), app.api().get_selected().as_str()), (RoutesView::Route, "quick"));
}

#[test]
fn an_older_preview_never_replaces_a_newer_one() {
    let app = start("preview");
    app.db.execute("INSERT INTO deployment_tags VALUES ('qwen', 'one')", []).unwrap();
    app.press("新增群組");
    app.type_in("全部包含", "none-match");
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(350));
    slint::platform::update_timers_and_animations(); // 第一個查詢已送出,結果還沒處理
    app.get(AccessibleRole::TextInput, "全部包含").set_accessible_value("one");
    app.settle();
    assert_eq!(app.preview().len(), 5, "舊條件的結果不顯示");
    app.wait_preview();
    assert_eq!(app.preview(), ["qwen"]);
    // 離開表單後,計時中的預覽不再查詢
    app.type_in("全部包含", "x");
    app.press("取消編輯");
    app.wait_preview();
    assert_eq!(app.preview(), ["qwen"]);
}

#[test]
fn a_new_route_is_created_and_selected() {
    let app = start("create");
    app.ctrl("n");
    assert_eq!(app.api().get_view(), RoutesView::Create);
    assert_eq!(app.value("目標群組"), "coding");
    app.type_in("名稱", "review");
    app.press("新增");
    assert!(app.api().get_notice().contains("review") && app.api().get_notice_error());
    app.type_in("名稱", "nightly");
    app.pick("模式", "task");
    app.type_in("Route tag", "n1");
    app.press("新增");
    assert_eq!(app.api().get_selected(), "nightly");
    assert_eq!((app.shape().as_str(), app.api().get_view()), (DEFAULT, RoutesView::Route));
    let r = app.stored("nightly");
    assert_eq!((r.target, r.settings.mode, r.settings.tags), (Target::Group("coding".into()), Mode::Task, vec!["n1".to_string()]));

    app.press("新增 route");
    assert_eq!((app.value("模式").as_str(), app.api().get_form_name().as_str()), ("chat", ""), "表單從預設值開始");
    app.type_in("名稱", "by-tags");
    app.radio("tag 條件");
    app.type_in("任一包含", "code");
    app.wait_preview();
    assert_eq!(app.preview().len(), 5);
    app.press("新增");
    assert_eq!(app.stored("by-tags").target, Target::Tags(Selector { any: vec!["code".into()], ..Default::default() }));
}

#[test]
fn forms_ask_before_unsaved_input_is_lost() {
    let app = start("formdirty");
    app.press("新增 route");
    app.select("review");
    assert_eq!(app.api().get_view(), RoutesView::Route, "沒有輸入就不詢問");
    app.press("新增 route");
    app.type_in("名稱", "n");
    app.go(0, "");
    assert_eq!(app.ui.get_page(), ROUTES);
    app.press("確認儲存");
    assert_eq!(app.ui.get_page(), 0);
    assert!(store::load_route(&app.db, "n").is_ok());
    app.go(ROUTES, "");
    app.press("新增群組");
    app.type_in("全部包含", "x");
    assert!(!app.quit.request());
    app.press("捨棄");
    assert_eq!((app.quits.get(), app.api().get_view(), app.api().get_typed_all().as_str()), (1, RoutesView::Route, ""));
    // 目標群組改了也算
    app.press("新增 route");
    app.radio("tag 條件");
    app.select("review");
    assert_eq!(app.api().get_dialog(), RoutesDialogKind::Unsaved);
}

#[test]
fn other_pages_can_open_a_route_or_a_group() {
    let app = start("nav");
    app.go(0, "");
    app.go(ROUTES, r#"{"route": "review"}"#);
    assert_eq!(app.api().get_selected(), "review");
    app.go(ROUTES, r#"{"group": "coding"}"#);
    assert_eq!((app.api().get_view(), app.value("群組").as_str()), (RoutesView::Group, "coding"));
    for bad in ["", "{", "[]", "null", r#"{"route": 1}"#, r#"{"x": "y"}"#] {
        app.go(ROUTES, bad);
        assert_eq!(app.api().get_view(), RoutesView::Group, "{bad}");
        assert!(app.api().get_notice().is_empty(), "{bad}");
    }
    app.go(ROUTES, r#"{"route": "gone"}"#);
    assert!(app.sees("找不到 route gone"));
    app.go(ROUTES, r#"{"group": "gone"}"#);
    assert!(app.sees("找不到群組 gone"));
    // 有草稿時仍先詢問
    app.go(ROUTES, r#"{"route": "review"}"#);
    app.pick("qwen 移到", "新 slot");
    app.go(ROUTES, r#"{"route": "quick"}"#);
    assert_eq!((app.api().get_dialog(), app.api().get_selected().as_str()), (RoutesDialogKind::Unsaved, "review"));
}

// ================================================================ 審查後補的測試

impl App {
    fn key(&self, text: impl Into<SharedString>) {
        let text = text.into();
        self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.ui.window().dispatch_event(WindowEvent::KeyReleased { text });
    }
    /// 把資料執行緒卡住,直到回傳的值被丟棄;期間送出的寫入與查詢都還沒完成。
    fn hold(&self) -> std::sync::mpsc::Sender<()> {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        self.data.as_ref().unwrap().query(
            move |_| {
                let _ = rx.recv();
                Ok(())
            },
            |_| {},
        );
        tx
    }
}

#[test]
fn a_confirmation_only_acts_on_what_it_named() {
    let app = start("confirm-target");
    // 對話框開啟時,底下的清單與工具列無效
    app.select("review");
    app.press("刪除 route");
    app.select("quick");
    app.api().invoke_move_selection(-1);
    app.settle();
    assert_eq!(app.api().get_selected(), "review");
    app.press("取消");
    // 對象在別處被刪除:對話框關閉,不改刪別的 route
    app.press("刪除 route");
    store::delete_route(&app.db, "review").unwrap();
    app.event(Domain::Routes);
    assert_eq!((app.api().get_selected().as_str(), app.api().get_dialog()), ("quick", RoutesDialogKind::None));
    assert!(app.api().get_notice_error(), "說明對話框為何關閉");
    app.api().invoke_dialog_confirmed();
    app.settle();
    assert!(store::load_route(&app.db, "quick").is_ok());
    // 其他頁帶著 route 切過來也一樣
    store::create_route(&app.db, "third", &Target::Group("coding".into()), &settings()).unwrap();
    app.press("刪除 route");
    app.go(ROUTES, r#"{"route": "third"}"#);
    assert_eq!((app.api().get_selected().as_str(), app.api().get_dialog()), ("third", RoutesDialogKind::None));
    // 還原預設:對話框開啟後內容在別處變更,不覆蓋
    app.pick("qwen 移到", "新 slot");
    app.press("儲存");
    app.press("還原預設順序");
    store::save_route(&app.db, &app.stored("third"), &RouteSettings { mode: Mode::Chat, ..settings() }, None).unwrap();
    app.press("確認還原");
    assert!(app.saved("third").starts_with("qwen|") && app.sees("內容已在別處變更,沒有儲存"));
}

#[test]
fn tabbing_out_of_a_dialog_does_not_reach_the_page() {
    let app = start("dialog-tab");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    app.select("quick");
    for _ in 0..12 {
        app.key(Key::Tab);
        app.ctrl("z");
        app.ctrl("n");
    }
    assert!(app.shape().starts_with("qwen|") && app.api().get_view() == RoutesView::Route);
    assert_eq!(app.api().get_dialog(), RoutesDialogKind::Unsaved);
}

#[test]
fn shortcuts_work_with_caps_lock() {
    let app = start("caps");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    app.ctrl("Z");
    assert_eq!(app.shape(), DEFAULT);
    app.pick("qwen 移到", "新 slot");
    app.ctrl("S");
    assert!(app.saved("review").starts_with("qwen|"));
    app.ctrl("N");
    assert_eq!(app.api().get_view(), RoutesView::Create);
}

#[test]
fn a_new_or_opened_route_is_always_in_the_list() {
    let app = start("reveal");
    let listed = |a: &App, n: &str| a.api().get_routes().iter().any(|r| r == n);
    app.pick("群組", "coding");
    app.go(ROUTES, r#"{"route": "quick"}"#);
    assert!(listed(&app, "quick") && app.value("群組") == "全部");
    app.pick("群組", "coding");
    app.press("新增 route");
    app.type_in("名稱", "same");
    app.press("新增");
    assert_eq!(app.value("群組"), "coding", "在篩選內就保留篩選");
    app.press("新增 route");
    app.type_in("名稱", "by-tags");
    app.radio("tag 條件");
    app.press("新增");
    assert!(listed(&app, "by-tags") && app.api().get_selected() == "by-tags");
    // 自己選的篩選不因儲存而改變
    app.pick("群組", "coding");
    app.pick("模式", "task");
    app.press("儲存");
    assert_eq!(app.value("群組"), "coding");
}

#[test]
fn while_saving_nothing_can_be_typed_or_submitted_again() {
    let app = start("saving");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    let field = app.get(AccessibleRole::TextInput, "Route tag");
    let (p, s) = (field.absolute_position(), field.size());
    let position = LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
    app.ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    app.ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    app.key("a");
    assert_eq!(app.api().get_typed_tags(), "a", "欄位有焦點");
    let hold = app.hold();
    app.api().invoke_save();
    app.key("b");
    assert_eq!(app.api().get_typed_tags(), "");
    // 寫入中要求切頁:等寫入成功才離開
    app.ui.invoke_navigate(0, "".into());
    assert_eq!(app.ui.get_page(), ROUTES);
    drop(hold);
    app.settle();
    assert_eq!((app.ui.get_page(), app.stored("review").settings.tags), (0, vec!["a".to_string()]));
    // 取消後、重新載入完成前,舊表單不再送出
    app.go(ROUTES, "");
    app.press("新增 route");
    app.type_in("名稱", "ghost");
    let hold = app.hold();
    app.api().invoke_cancel_form();
    app.api().invoke_save();
    drop(hold);
    app.settle();
    assert!(store::load_route(&app.db, "ghost").is_err());
}

#[test]
fn a_failed_load_stays_visible_until_it_is_retried() {
    let app = start("loadfail");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    app.db.execute("UPDATE routes SET tags = '{' WHERE name = 'quick'", []).unwrap();
    app.event(Domain::Routes);
    assert_eq!(app.api().get_list_state(), ViewState::Error);
    app.pick("qwen 權重", "低");
    assert_eq!(app.api().get_list_state(), ViewState::Error);
    assert!(app.api().get_list_message().starts_with("讀取失敗") && app.shape().starts_with("qwen|"));
    app.db.execute("UPDATE routes SET tags = '[]' WHERE name = 'quick'", []).unwrap();
    app.api().invoke_retry();
    app.settle();
    assert_eq!((app.api().get_list_state(), app.api().get_routes().row_count()), (ViewState::Ready, 2));
    assert!(app.shape().starts_with("qwen|"));
}

#[test]
fn without_the_data_service_forms_explain_and_close() {
    let app = start_with("nodata-form", false, |_| {});
    app.press("新增群組");
    assert!(app.sees("無法讀取 route:資料服務未啟動"));
    app.type_in("名稱", "x");
    app.press("新增");
    assert!(app.sees("無法儲存:資料服務未啟動"));
    app.press("取消編輯");
    assert_eq!(app.api().get_view(), RoutesView::None);
}

#[test]
fn removing_a_tag_twice_is_harmless() {
    let app = start("tag-twice");
    app.select("review");
    app.type_in("Route tag", "a");
    app.api().invoke_add_tag();
    app.api().invoke_remove_tag(0);
    app.api().invoke_remove_tag(0);
    assert_eq!(app.api().get_tags().row_count(), 0);
    app.press("復原");
    app.press("復原");
    app.press("新增群組");
    app.api().invoke_form_remove_tag(0, 0);
    assert_eq!(app.api().get_view(), RoutesView::Group);
}

#[test]
fn an_older_dry_run_is_not_shown_for_another_route() {
    let app = start("dry-stale");
    app.select("review");
    let hold = app.hold();
    app.api().invoke_dry_run();
    app.api().invoke_select("quick".into());
    drop(hold);
    app.settle();
    assert_eq!((app.api().get_selected().as_str(), app.lines().len()), ("quick", 0));
    // 結果還沒回來就關閉:晚到的結果不再顯示
    let hold = app.hold();
    app.api().invoke_dry_run();
    app.api().invoke_close_dry_run();
    drop(hold);
    app.settle();
    assert_eq!(app.lines().len(), 0);
}

#[test]
fn opening_a_member_names_it_and_group_writes_also_notify_mcp() {
    let app = start("contract");
    let seen: Arc<Mutex<Vec<Domain>>> = Arc::default();
    let s = seen.clone();
    app.data.as_ref().unwrap().subscribe(move |d| s.lock().unwrap().push(d));
    app.press("新增群組");
    app.type_in("名稱", "g2");
    app.press("新增");
    let domains = std::mem::take(&mut *seen.lock().unwrap());
    assert!(domains.contains(&Domain::Routes) && domains.contains(&Domain::Mcp), "{domains:?}");
    app.pick("群組", "全部");
    app.select("review");
    let sent: Rc<RefCell<Vec<(i32, String)>>> = Rc::default();
    let s = sent.clone();
    app.ui.on_navigate(move |page, filter| s.borrow_mut().push((page, filter.into())));
    app.press("開啟成員 qwen");
    assert_eq!(*sent.borrow(), [(1, r#"{"member":"qwen"}"#.to_string())]);
}

#[test]
fn leaving_the_page_drops_an_unanswered_confirmation() {
    let app = start("confirm-leave");
    app.select("review");
    app.press("刪除 route");
    app.go(0, "");
    assert_eq!(app.ui.get_page(), 0);
    app.go(ROUTES, "");
    app.select("quick");
    assert_eq!((app.api().get_selected().as_str(), app.api().get_notice().as_str()), ("quick", ""));
}

#[test]
fn a_draft_survives_a_member_leaving_the_target() {
    let app = start("draft-target");
    app.select("review");
    app.pick("qwen 移到", "新 slot");
    let before = app.shape();
    app.db.execute("DELETE FROM deployment_tags WHERE deployment_id = 'codex-cli'", []).unwrap();
    app.event(Domain::Members);
    assert_eq!(app.shape(), before);
    assert!(app.api().get_dirty() && app.enabled("復原"));
}

#[test]
fn results_and_messages_are_visible_in_a_small_window() {
    let app = start("small");
    app.ui.window().set_size(LogicalSize::new(1180.0, 700.0));
    app.select("review");
    let top = |e: &ElementHandle| e.absolute_position().y;
    let bottom = |e: &ElementHandle| e.absolute_position().y + e.size().height;
    let inside = |e: &ElementHandle| top(e) >= 0.0 && bottom(e) <= 674.0; // 下面是狀態列
    // 捲出畫面的元件不在元件樹內
    let shown = |a: &App, t: &str| a.find(AccessibleRole::Text, t).is_some_and(|e| inside(&e));
    let try_run = |a: &App| {
        a.press("試算(dry-run)");
        a.find(AccessibleRole::Text, "第一順位"); // 真實視窗會先繪製;測試後端要走訪才建立新的列
        a.wait_preview();
    };
    for _ in 0..2 {
        try_run(&app);
        assert!(shown(&app, "第一順位") && shown(&app, "未檢查"), "結果捲到畫面內");
        // 捲回頂端後再按一次,一樣捲到結果
        let position = LogicalPosition::new(700.0, 400.0);
        app.ui.window().dispatch_event(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: 5000.0 });
        app.settle();
        assert!(!shown(&app, "第一順位"), "已捲回頂端");
    }
    try_run(&app);
    app.pick("qwen 權重", "低");
    app.settle();
    assert!(shown(&app, "有未儲存的變更"), "spec 10.1.3:標示在畫面頂端,不隨內容捲動");
    app.press("儲存");
    assert!(shown(&app, "已儲存。"), "往下捲時訊息仍看得到");
}

/// T6 L4:真實的 `spillway-desktop.exe` 與暫存資料目錄。產物在 `artifacts/chg-20261207-02/`。
/// 執行時會開啟視窗、移動滑鼠並截圖,執行前先確認畫面空閒。
///
/// 「結束」以測試專用的結束通道(關閉 stdin)觸發,與系統匣「結束」呼叫同一個 `Quit::request`;系統匣選單本身沒有點。
#[cfg(windows)]
mod real_exe {
    use super::*;
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    use serde_json::Value;

    const TITLE: &str = "Spillway 分洪道";
    /// 走訪與截圖沿用 spillway-desktop-e2e 的腳本(唯讀引用)。
    const UIA: &str = include_str!("../../spillway-desktop-e2e/src/uia.ps1");
    /// 該腳本沒有的動作:選取、填值、展開選單、視窗狀態與滑鼠拖曳。
    const ACT: &str = r#"param([string]$Action, [string]$Title, [string]$Name, [string]$To, [double]$At)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class M {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int t, bool r);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [StructLayout(LayoutKind.Sequential)] struct PT { public int X; public int Y; }
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(PT p);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint f);
  // 目標視窗在最前面、且該點的最上層視窗就是目標視窗(CHG-20261218-02:滑鼠不能落在別的程式)
  public static bool Mine(IntPtr h, int x, int y) {
    if (GetForegroundWindow() != h) return false;
    PT p; p.X = x; p.Y = y;
    return GetAncestor(WindowFromPoint(p), 2) == h;
  }
}
"@
[M]::SetProcessDPIAware() | Out-Null
$AE = [System.Windows.Automation.AutomationElement]
$S = [System.Windows.Automation.TreeScope]
$P = "System.Windows.Automation"
$win = $AE::RootElement.FindFirst($S::Children, (New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $Title)))
if (-not $win) { throw "window not found" }
$h = [IntPtr]$win.Current.NativeWindowHandle
function Find([string]$n, $type) {
  $cond = New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $n)
  for ($i = 0; $i -lt 40; $i++) {
    foreach ($el in $win.FindAll($S::Descendants, $cond)) {
      if ($type -is [System.Windows.Automation.ControlType]) { if ($el.Current.ControlType -eq $type) { return $el } }
      else { $p = $null; if ($el.Current.IsEnabled -and $el.TryGetCurrentPattern($type, [ref]$p)) { return $p } }
    }
    Start-Sleep -Milliseconds 250
  }
  throw "not found: $Action $n"
}
function Pick([string]$n) {
  $p = $null
  foreach ($t in [System.Windows.Automation.SelectionItemPattern]::Pattern, [System.Windows.Automation.InvokePattern]::Pattern) {
    try { $p = Find $n $t } catch { continue }
    if ($p -is [System.Windows.Automation.SelectionItemPattern]) { $p.Select() } else { $p.Invoke() }
    return
  }
  throw "cannot pick: $n"
}
$state = { param($v) $win.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState($v) }
switch ($Action) {
  "press" { (Find $Name ([System.Windows.Automation.InvokePattern]::Pattern)).Invoke() }
  "select" { Pick $Name }
  "menu" { (Find $Name ([System.Windows.Automation.ExpandCollapsePattern]::Pattern)).Expand(); Start-Sleep -Milliseconds 300; Pick $To }
  "set" { (Find $Name ([System.Windows.Automation.ValuePattern]::Pattern)).SetValue($To) }
  "close" { $win.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Close() }
  "minimize" { & $state ([System.Windows.Automation.WindowVisualState]::Minimized) }
  "state" { [Console]::Out.Write($win.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Current.WindowVisualState) }
  "size" {
    $k = [M]::GetDpiForWindow($h) / 96
    [M]::MoveWindow($h, 20, 10, [int](1180 * $k), [int](980 * $k), $true) | Out-Null
  }
  "drag" {
    $k = [M]::GetDpiForWindow($h) / 96
    [M]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Milliseconds 300
    $g = [System.Windows.Automation.ControlType]::Group
    $a = (Find $Name $g).Current.BoundingRectangle; $b = (Find $To $g).Current.BoundingRectangle
    $x0 = $a.X + 15 * $k; $y0 = $a.Y + 18 * $k
    $x1 = $b.X + $b.Width - 30 * $k; $y1 = $b.Y + $b.Height * $At
    # 起點與終點都要落在目標視窗上,否則不按下滑鼠(CHG-20261218-02)
    if (-not [M]::Mine($h, [int]$x0, [int]$y0) -or -not [M]::Mine($h, [int]$x1, [int]$y1)) { throw "not dragged: target window is not in front or is covered" }
    [M]::SetCursorPos([int]$x0, [int]$y0) | Out-Null; Start-Sleep -Milliseconds 100
    [M]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 100
    $n = [int]([Math]::Max(10, [Math]::Sqrt(($x1 - $x0) * ($x1 - $x0) + ($y1 - $y0) * ($y1 - $y0)) / 8))
    for ($i = 1; $i -le $n; $i++) {
      [M]::SetCursorPos([int]($x0 + ($x1 - $x0) * $i / $n), [int]($y0 + ($y1 - $y0) * $i / $n)) | Out-Null
      Start-Sleep -Milliseconds 8
    }
    Start-Sleep -Milliseconds 200
    # 拖曳途中前景被換走:仍要放開按鍵(不能讓按鍵卡住),但讓測試失敗
    $ok = [M]::Mine($h, [int]$x1, [int]$y1)
    [M]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 400
    if (-not $ok) { throw "drag interrupted: target window lost the foreground" }
  }
  default { throw "unknown action: $Action" }
}
"#;

    struct Exe {
        child: Child,
        uia: PathBuf,
        act: PathBuf,
        log: String,
    }

    impl Drop for Exe {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[track_caller]
    fn powershell(script: &Path, args: &[&str]) -> String {
        let out = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script)
            .args(args)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?} 失敗:{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[track_caller]
    fn wait(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !f() {
            assert!(Instant::now() < deadline, "等待逾時:{what}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn walk_text(n: &Value, depth: usize, out: &mut String) {
        let s = |k: &str| n[k].as_str().unwrap_or_default();
        out.push_str(&format!("{}{} \"{}\"\n", "  ".repeat(depth), s("role"), s("name")));
        match &n["children"] {
            Value::Array(a) => a.iter().for_each(|c| walk_text(c, depth + 1, out)),
            c @ Value::Object(_) => walk_text(c, depth + 1, out), // PowerShell 把單一元素的陣列展開成物件
            _ => {}
        }
    }

    impl Exe {
        fn start(dir: &Path, data: &Path) -> Exe {
            let script = |name: &str, text: &str| {
                let p = dir.join(name);
                // PowerShell 5.1 以系統字碼頁讀取沒有 BOM 的檔案
                std::fs::write(&p, format!("\u{feff}{text}")).unwrap();
                p
            };
            let (uia, act) = (script("uia.ps1", UIA), script("act.ps1", ACT));
            let me = std::env::current_exe().unwrap();
            let exe = me.ancestors().skip(1).map(|d| d.join("spillway-desktop.exe")).find(|p| p.is_file()).expect("找不到 spillway-desktop.exe");
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let child = Command::new(exe)
                .args(["--port", &port.to_string(), "--test-exit-on-stdin-eof"])
                .env("SPILLWAY_HOME", data)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let mut app = Exe { child, uia, act, log: String::new() };
            wait("閘道就緒", || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
            app.act(&["size", TITLE]);
            app.act(&["press", TITLE, "Route 與群組"]);
            app.see("ListItem \"review\"");
            app.act(&["select", TITLE, "review"]);
            app.see("Group \"qwen\"");
            app
        }
        #[track_caller]
        fn act(&self, args: &[&str]) -> String {
            powershell(&self.act, args)
        }
        #[track_caller]
        fn press(&self, name: &str) {
            self.act(&["press", TITLE, name]);
        }
        fn walk(&mut self, step: &str) -> String {
            let tree: Value = serde_json::from_str(&powershell(&self.uia, &["walk", TITLE])).unwrap();
            let mut text = String::new();
            walk_text(&tree, 0, &mut text);
            self.log.push_str(&format!("== {step}\n{text}"));
            text
        }
        /// 等到元件樹出現 `text`。
        #[track_caller]
        fn see(&mut self, text: &str) -> String {
            let mut tree = String::new();
            wait(text, || {
                tree = self.walk(text);
                tree.contains(text)
            });
            tree
        }
        /// 元件樹中成員卡片的順序。
        fn cards(&mut self) -> Vec<String> {
            let tree = self.walk("卡片順序");
            let groups = tree.lines().filter_map(|l| l.trim().strip_prefix("Group \"")?.strip_suffix('"'));
            groups.filter(|n| ["codex-cli", "claude-cli", "openai-api", "qwen"].contains(n)).map(str::to_owned).collect()
        }
        fn shot(&self, art: &Path, name: &str) {
            let p = art.join(name);
            powershell(&self.uia, &["shot", TITLE, p.to_str().unwrap()]);
            assert!(std::fs::metadata(&p).unwrap().len() > 1000, "{name} 太小");
        }
        /// 與系統匣「結束」相同的要求。
        fn quit(&mut self) {
            drop(self.child.stdin.take());
        }
        fn exited(&mut self) {
            let mut code = None;
            wait("程式結束", || {
                code = self.child.try_wait().unwrap();
                code.is_some()
            });
            assert_eq!(code.unwrap().code(), Some(0));
        }
    }

    fn saved(db: &Connection, route: &str) -> Vec<(i64, String)> {
        store::load_route(db, route).unwrap().targets.into_iter().map(|t| (t.slot, t.deployment)).collect()
    }

    fn order(v: &[(i64, &str)]) -> Vec<(i64, String)> {
        v.iter().map(|(n, s)| (*n, s.to_string())).collect()
    }

    #[test]
    #[ignore = "會在桌面開啟視窗並移動滑鼠;以 --ignored 執行"]
    fn real_exe_edit_drag_save_dry_run_and_leave() {
        let dir = std::env::temp_dir().join(format!("spillway-desktop-routes-exe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let scratch = Scratch(dir);
        let data = scratch.0.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let art = Path::new("../../../artifacts/chg-20261207-02");
        std::fs::create_dir_all(art).unwrap();
        // .NET Framework 的 Image.Save 不接受 `\\?\` 前綴
        let art = PathBuf::from(std::fs::canonicalize(art).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_owned());
        let db = db::open(&data.join(db::DB_FILENAME)).unwrap();
        seed(&db);
        db.execute("DELETE FROM deployments WHERE id = 'anthropic-api'", []).unwrap();

        // ---- 第一次啟動:滑鼠拖曳、復原、儲存、試算、群組、新增與刪除;最小化時結束
        let mut app = Exe::start(&scratch.0, &data);
        assert_eq!(app.cards(), ["claude-cli", "codex-cli", "openai-api", "qwen"]);
        app.act(&["drag", TITLE, "claude-cli", "openai-api", "0.9"]);
        app.see("claude-cli 已移到 slot 2。");
        app.act(&["drag", TITLE, "qwen", "新 slot", "0.5"]);
        app.see("qwen 已移到新的 slot 1。");
        assert_eq!(app.cards(), ["qwen", "codex-cli", "openai-api", "claude-cli"]);
        app.act(&["drag", TITLE, "Slot 1 · local", "Slot 2 · 訂閱", "0.9"]);
        app.see("Slot 1 已移到第 2 個。");
        assert_eq!(app.cards(), ["codex-cli", "qwen", "openai-api", "claude-cli"]);
        app.press("復原");
        app.see("qwen 已移到新的 slot 1。");
        app.act(&["menu", TITLE, "codex-cli 權重", "高"]);
        app.shot(&art, "routes-editor.png");

        // 切頁被擋下,取消後留在本頁
        app.press("總覽");
        app.see("要先儲存 route review 的變更嗎?");
        app.shot(&art, "routes-unsaved.png");
        app.press("取消");
        app.see("Group \"qwen\"");
        app.press("儲存");
        app.see("已儲存。");
        let first = order(&[(1, "qwen"), (2, "codex-cli"), (3, "openai-api"), (3, "claude-cli")]);
        assert_eq!(saved(&db, "review"), first);
        app.press("試算(dry-run)");
        app.see("claude-cli:額度用完");
        app.shot(&art, "routes-dry-run.png");
        app.press("關閉試算結果");
        app.press("還原預設順序");
        app.press("確認還原");
        app.see("已還原預設順序。");
        assert!(saved(&db, "review").is_empty());

        app.press("新增群組");
        app.act(&["set", TITLE, "名稱", "fast"]);
        app.act(&["set", TITLE, "全部包含", "code"]);
        app.see("符合的成員(4)");
        app.shot(&art, "routes-group.png");
        app.press("新增");
        app.see("已新增群組 fast。");
        app.press("新增 route");
        app.act(&["set", TITLE, "名稱", "nightly"]);
        app.shot(&art, "routes-create.png");
        app.press("新增");
        app.see("已新增 route nightly。");
        assert_eq!(store::load_route(&db, "nightly").unwrap().target, Target::Group("fast".into()));
        app.press("刪除 route");
        app.press("確認刪除");
        app.see("已刪除 route nightly。");
        assert!(store::load_route(&db, "nightly").is_err());
        app.press("編輯群組");
        app.see("沒有 route 使用此群組");
        app.press("刪除群組");
        app.press("確認刪除");
        app.see("已刪除群組 fast。");
        assert!(store::list_groups(&db).unwrap().iter().all(|g| g.name != "fast"));

        app.act(&["menu", TITLE, "群組", "全部"]);
        app.act(&["select", TITLE, "review"]);
        app.see("順序來源:預設");
        app.see("Group \"claude-cli\"");
        app.act(&["menu", TITLE, "qwen 移到", "新 slot"]);
        app.see("qwen 已移到新的 slot 1。");
        app.act(&["minimize", TITLE]);
        wait("最小化", || app.act(&["state", TITLE]) == "Minimized");
        app.quit();
        app.see("要先儲存 route review 的變更嗎?");
        assert_eq!(app.act(&["state", TITLE]), "Normal", "結束被擋下時要還原視窗");
        app.press("確認儲存");
        app.exited();
        let after = saved(&db, "review");
        assert_eq!(after[0], (1, "qwen".to_owned()));
        let mut log = std::mem::take(&mut app.log);

        // ---- 第二次啟動:順序不變;縮到系統匣後結束,視窗會重新顯示並詢問
        let mut app = Exe::start(&scratch.0, &data);
        assert_eq!(app.cards()[0], "qwen");
        app.act(&["menu", TITLE, "codex-cli 權重", "低"]);
        app.see("codex-cli 的權重已改為低。");
        app.act(&["close", TITLE]);
        std::thread::sleep(Duration::from_secs(1));
        assert!(app.child.try_wait().unwrap().is_none(), "關閉視窗只縮到系統匣");
        app.quit();
        app.see("要先儲存 route review 的變更嗎?");
        app.press("捨棄");
        app.exited();
        assert_eq!(saved(&db, "review"), after);
        log.push_str(&app.log);

        // ---- 第三次啟動:關閉視窗等於結束
        let prefs = data.join("desktop.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&prefs).unwrap()).unwrap();
        v["close_to_tray"] = false.into();
        std::fs::write(&prefs, v.to_string()).unwrap();
        let mut app = Exe::start(&scratch.0, &data);
        app.act(&["menu", TITLE, "codex-cli 權重", "低"]);
        app.see("codex-cli 的權重已改為低。");
        app.act(&["close", TITLE]);
        app.see("要先儲存 route review 的變更嗎?");
        assert!(app.child.try_wait().unwrap().is_none());
        app.press("確認儲存");
        app.exited();
        assert!(store::load_route(&db, "review").unwrap().targets.iter().any(|t| t.deployment == "codex-cli" && t.weight == Weight::Low));
        log.push_str(&app.log);
        std::fs::write(art.join("uia-walk.txt"), log).unwrap();
        let mut out = std::io::stdout();
        writeln!(out, "截圖與走訪紀錄:{}", art.display()).unwrap();
    }
}
