//! 帳本分頁與 Context 視窗測試共用的測試環境(CHG-20261207-04):主視窗、真實 `DataService`、暫存資料庫、固定的現在時間。
#![allow(dead_code)] // 兩個測試執行檔各用一部分

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalSize};
use spillway_core::db;
use spillway_core::rusqlite::Connection;
use spillway_desktop::data::DataService;
use spillway_desktop::pages::context_window::ContextWindowController;
use spillway_desktop::pages::ledger::{LedgerController, SaveDialog};
use spillway_desktop::pages::{PageContext, PageController, PageId};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::{LedgerApi, MainWindow, wire_full};

/// 2026-12-07T12:00:00Z
pub const NOW: i64 = 1_796_644_800;
pub const HOUR: i64 = 3600;
pub const LEDGER: i32 = 4;

pub fn utc(t: i64) -> String {
    spillway_core::store::ledger::utc(t)
}

slint::slint! {
    #[edition = "1.19"]
    import { TextEdit } from "std-widgets.slint";
    export component PasteTarget inherits Window {
        in-out property <string> text <=> t.text;
        public function paste() { t.paste(); }
        t := TextEdit { }
    }
}

thread_local! {
    /// 測試開始後經過的秒數(時鐘只在 GUI 執行緒讀取)。
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

pub type Jobs = Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>;

/// 記錄外殼送給日誌頁的 navigate。
pub struct LogsRecorder(pub Rc<RefCell<Vec<String>>>);

impl PageController for LogsRecorder {
    fn id(&self) -> PageId {
        PageId::Logs
    }
    fn on_navigate(&self, _ui: &MainWindow, filter: &str) {
        self.0.borrow_mut().push(filter.to_owned());
    }
}

/// 主視窗 + 真實 `DataService` + 暫存資料庫;回呼進佇列,由測試執行緒取出執行(模擬事件迴圈)。
pub struct App {
    pub ui: MainWindow,
    pub conn: Connection,
    pub data: DataService,
    pub jobs: Jobs,
    pub logs: Rc<RefCell<Vec<String>>>,
    pub dir: PathBuf,
}

impl Drop for App {
    fn drop(&mut self) {
        self.data.shutdown();
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

impl App {
    /// `seed` 在畫面啟動前寫入資料;啟動後切到帳本頁並等第一次載入。
    pub fn start(tag: &str, seed: impl FnOnce(&Connection)) -> App {
        Self::start_with(tag, Rc::new(|_, _| panic!("本測試不開存檔對話框")), seed)
    }

    pub fn start_with(tag: &str, save: SaveDialog, seed: impl FnOnce(&Connection)) -> App {
        i_slint_backend_testing::init_no_event_loop();
        let dir = std::env::temp_dir().join(format!("spillway-page-ledger-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(db::DB_FILENAME);
        let conn = db::open(&path).unwrap();
        seed(&conn);
        let jobs: Jobs = Arc::default();
        let q = jobs.clone();
        let data =
            DataService::start_with_interval(&path, Arc::new(move |j| q.lock().unwrap().push(j)), Duration::from_millis(20)).unwrap();
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1040.0, 680.0));
        let logs = Rc::new(RefCell::new(Vec::new()));
        let prefs = Rc::new(RefCell::new(SettingsFile::load(&dir)));
        let ctx = PageContext { data: Some(data.clone()), data_dir: dir.clone(), prefs, gateway: None, tray: None };
        wire_full(
            &ui,
            ctx,
            vec![
                Rc::new(LedgerController::with(|| NOW + PASSED.get(), save)),
                Rc::new(ContextWindowController::default()),
                Rc::new(LogsRecorder(logs.clone())),
            ],
        );
        ui.show().unwrap();
        let app = App { ui, conn, data, jobs, logs, dir };
        app.navigate("");
        app
    }

    pub fn navigate(&self, filter: &str) {
        self.ui.invoke_navigate(LEDGER, filter.into());
        self.settle();
    }

    /// 執行佇列中的回呼,直到連續兩輪資料執行緒都沒有新結果。
    pub fn settle(&self) {
        let mut quiet = 0;
        while quiet < 2 {
            let (tx, rx) = std::sync::mpsc::channel();
            self.data.query(move |_| Ok(tx.send(()).is_ok()), |_| {});
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            std::thread::sleep(Duration::from_millis(2));
            let jobs: Vec<_> = self.jobs.lock().unwrap().drain(..).collect();
            // 每輪至少有一個:上面那次查詢自己的回呼
            quiet = if jobs.len() <= 1 { quiet + 1 } else { 0 };
            for j in jobs {
                j();
            }
        }
        slint::platform::update_timers_and_animations();
    }

    /// 時鐘往後 `seconds` 秒;不觸發計時器。
    pub fn pass(&self, seconds: i64) {
        PASSED.set(PASSED.get() + seconds);
    }

    /// 等資料執行緒做完目前的查詢,取出還沒執行的回呼(由測試決定執行順序)。
    pub fn hold(&self) -> Vec<Box<dyn FnOnce() + Send>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.data.query(move |_| Ok(tx.send(()).is_ok()), |_| {});
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        std::mem::take(&mut *self.jobs.lock().unwrap())
    }

    /// 等到條件成立(外部寫入的偵測有間隔)。
    pub fn until(&self, what: &str, f: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !f(self) {
            assert!(Instant::now() < end, "逾時:{what};列 {:?}", self.rows());
            std::thread::sleep(Duration::from_millis(10));
            self.settle();
        }
    }

    pub fn api(&self) -> LedgerApi<'_> {
        self.ui.global::<LedgerApi>()
    }

    pub fn has(&self, label: &str) -> bool {
        ElementHandle::find_by_accessible_label(&self.ui, label).next().is_some()
    }

    pub fn by(&self, role: AccessibleRole, label: &str) -> ElementHandle {
        ElementHandle::find_by_accessible_label(&self.ui, label)
            .find(|e| e.accessible_role() == Some(role))
            .unwrap_or_else(|| panic!("找不到 {role:?}「{label}」"))
    }

    pub fn click(&self, label: &str) {
        self.by(AccessibleRole::Button, label).mock_single_click(PointerEventButton::Left);
        self.settle();
    }

    /// 表格中看得到的列(捲動範圍外的列不在元件樹的查詢結果內)。
    pub fn items(&self) -> Vec<ElementHandle> {
        let mut v: Vec<_> = ElementHandle::find_by_element_type_name(&self.ui, "Rectangle")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
            .collect();
        v.sort_by_key(|e| e.accessible_item_index());
        v
    }

    /// 看得到的各列的無障礙名稱:`時間 Route 成員 結果`。
    pub fn rows(&self) -> Vec<String> {
        self.items().iter().map(|e| e.accessible_label().unwrap().to_string()).collect()
    }

    /// 各列的 Route(測試把它當成列的名字)。
    pub fn names(&self) -> Vec<String> {
        use slint::Model;
        self.api().get_rows().iter().map(|r| r.route.to_string()).collect()
    }

    pub fn row(&self, route: &str) -> ElementHandle {
        let at = self.names().iter().position(|n| n == route).unwrap_or_else(|| panic!("沒有列 {route}"));
        self.items().into_iter().find(|e| e.accessible_item_index() == Some(at)).unwrap_or_else(|| panic!("列 {route} 不在可視範圍"))
    }

    pub fn select(&self, route: &str) {
        self.row(route).mock_single_click(PointerEventButton::Left);
        self.settle();
    }

    pub fn selected(&self) -> Option<String> {
        let v: Vec<_> = self.items().into_iter().filter(|e| e.accessible_item_selected() == Some(true)).collect();
        assert!(v.len() <= 1, "只能選一列");
        v.first().map(|e| self.names()[e.accessible_item_index().unwrap()].clone())
    }

    pub fn key(&self, k: Key) {
        self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: k.into() });
        self.ui.window().dispatch_event(WindowEvent::KeyReleased { text: k.into() });
        self.settle();
    }

    /// 以滑鼠打開下拉選單、以方向鍵選到 `value`。
    pub fn pick(&self, label: &str, value: &str) {
        let combo = || self.by(AccessibleRole::Combobox, label);
        combo().mock_single_click(PointerEventButton::Left);
        for _ in 0..6 {
            self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::UpArrow.into() });
            slint::platform::update_timers_and_animations();
        }
        self.settle();
        for _ in 0..12 {
            if combo().accessible_value().as_deref() == Some(value) {
                self.key(Key::Escape);
                return;
            }
            self.key(Key::DownArrow);
        }
        panic!("「{label}」沒有「{value}」");
    }

    pub fn picked(&self) -> [String; 4] {
        ["成員", "Route", "結果", "期間"].map(|l| self.by(AccessibleRole::Combobox, l).accessible_value().unwrap().to_string())
    }

    pub fn text(&self, label: &str) -> String {
        self.by(AccessibleRole::TextInput, label).accessible_value().unwrap().to_string()
    }
}

pub fn member(c: &Connection, id: &str) {
    c.execute(
        "INSERT INTO deployments (id, model_name, kind, provider, model, enabled) VALUES (?1, ?1, 'local', 'p', 'm', 1)",
        [id],
    )
    .unwrap();
}

/// 一列帳本;Route 當作列的名字。
pub fn add(c: &Connection, id: i64, ts: i64, route: &str, dep: Option<&str>, status: &str) {
    c.execute(
        "INSERT INTO usage_ledger (id, ts, route_name, deployment_id, status, fallback_depth) VALUES (?1, ?2, ?3, ?4, ?5, 0)",
        (id, utc(ts), route, dep, status),
    )
    .unwrap();
}

pub fn payload(c: &Connection, id: i64, request: &str, response: Option<&str>) {
    c.execute(
        "INSERT INTO usage_payloads (ledger_id, ts, request_json, response_text, bytes, truncated, redacted)
         SELECT id, ts, ?2, ?3, 1, 1, 1 FROM usage_ledger WHERE id = ?1",
        (id, request, response),
    )
    .unwrap();
}

/// `n` 列,名字 r1(最舊)到 rn(最新),每列差一秒,最新的在 NOW 前一分鐘。
pub fn many(c: &Connection, n: i64) {
    for i in 1..=n {
        add(c, i, NOW - 60 - (n - i), &format!("r{i}"), None, "ok");
    }
}

/// 在資料目錄寫入帳本列 `ids` 的日誌事件(一個 id 一筆;相關日誌筆數用)。
pub fn logs_for(dir: &std::path::Path, ids: &[i64]) {
    use spillway_core::store::logs::{LogEvent, LogPolicy, LogWriter};
    let w = LogWriter::open(dir, LogPolicy::default()).unwrap();
    for &id in ids {
        let e = LogEvent::CliExited { member: "m".into(), exit_code: Some(0), duration_ms: 1, timed_out: false, ledger_id: Some(id) };
        w.write(&e, &[]).unwrap();
    }
}

impl App {
    /// 收集 `ms` 毫秒內陸續回來、還沒執行的回呼(相關日誌筆數由另一條執行緒送回,時間不定)。
    pub fn gather(&self, ms: u64) -> Vec<Box<dyn FnOnce() + Send>> {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut all = Vec::new();
        while Instant::now() < end {
            all.extend(self.hold());
            std::thread::sleep(Duration::from_millis(10));
        }
        all
    }

    /// 執行目前排隊的回呼一次,不等後續。
    pub fn run_queued(&self) {
        for job in self.hold() {
            job();
        }
    }
}
