//! CHG-20261204-01 T1 L2、T2 L1/L2:分頁模組化的契約。
//! 註冊表九項且順序同 `PageId::ALL`;點導覽項只顯示該頁的內容(佔位說明);目標控制器收到 `on_shown`;
//! 外殼的 `navigate(page, filter)` 把 filter 交給目標控制器;資料變更事件廣播給全部九個控制器。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use i_slint_backend_testing::ElementHandle;
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, LogicalSize};
use spillway_desktop::data::Domain;
use spillway_desktop::pages::{self, PageContext, PageController, PageId};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::view::GatewayStatus;
use spillway_desktop::{MainWindow, wire, wire_full};

const NAV: [&str; 7] = ["總覽", "成員", "Route 與群組", "MCP 設定", "帳本", "日誌", "設定"];

/// 各掛點的元件型別名(`ui/main.slint`)。契約測試只認元件型別,不看頁面內容:分頁 CHG 換掉佔位內容不影響本檔。
const PAGE_TYPES: [&str; 7] = ["OverviewPage", "MembersPage", "RoutesPage", "McpPage", "LedgerPage", "LogsPage", "SettingsPage"];

fn ctx(d: &std::path::Path) -> PageContext {
    let prefs = Rc::new(RefCell::new(SettingsFile::load(d)));
    PageContext { data: None, data_dir: d.to_path_buf(), prefs, gateway: None, tray: None }
}

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-desktop-pages-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 記錄收到哪些呼叫的控制器。
struct Recorder {
    id: PageId,
    log: Rc<RefCell<Vec<String>>>,
}

impl PageController for Recorder {
    fn id(&self) -> PageId {
        self.id
    }
    fn attach(&self, _ui: &MainWindow, _ctx: &PageContext) {
        self.log.borrow_mut().push(format!("attach {:?}", self.id));
    }
    fn on_shown(&self, _ui: &MainWindow) {
        self.log.borrow_mut().push(format!("shown {:?}", self.id));
    }
    fn on_navigate(&self, _ui: &MainWindow, filter: &str) {
        self.log.borrow_mut().push(format!("navigate {:?} {filter}", self.id));
    }
    fn on_data_changed(&self, _ui: &MainWindow, domain: Domain) {
        self.log.borrow_mut().push(format!("data {:?} {domain:?}", self.id));
    }
    fn on_gateway_status(&self, _ui: &MainWindow, status: &GatewayStatus) {
        self.log.borrow_mut().push(format!("gateway {:?} {status:?}", self.id));
    }
}

fn recorders(log: &Rc<RefCell<Vec<String>>>) -> Vec<Rc<dyn PageController>> {
    PageId::ALL.iter().map(|&id| Rc::new(Recorder { id, log: log.clone() }) as Rc<dyn PageController>).collect()
}

fn find(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label).next().unwrap_or_else(|| panic!("找不到無障礙名稱「{label}」"))
}

#[test]
fn registry_has_nine_controllers_in_page_order() {
    let ids: Vec<PageId> = pages::registry().iter().map(|c| c.id()).collect();
    assert_eq!(ids, PageId::ALL.to_vec());
    let codes: Vec<&str> = PageId::ALL.iter().map(|p| p.code()).collect();
    assert_eq!(codes, ["D-1", "D-2", "D-3", "D-4", "D-5", "D-8", "D-6", "D-7", "D-9"]);
    assert!(PageId::Tray.nav().is_none() && PageId::ContextWindow.nav().is_none());
}

#[test]
fn each_nav_item_shows_only_its_own_page() {
    i_slint_backend_testing::init_no_event_loop();
    let d = home("only");
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1040.0, 680.0));
    wire(&ui, &d, Rc::new(RefCell::new(SettingsFile::load(&d))));
    ui.show().unwrap();
    for (i, title) in NAV.iter().enumerate() {
        find(&ui, title).mock_single_click(PointerEventButton::Left);
        assert_eq!(ui.get_page(), i as i32);
        for (j, ty) in PAGE_TYPES.iter().enumerate() {
            let n = ElementHandle::find_by_element_type_name(&ui, ty).count();
            assert_eq!(n, usize::from(i == j), "選「{title}」時 {ty} 出現 {n} 次");
        }
    }
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn shown_navigate_and_data_changed_reach_the_right_controllers() {
    i_slint_backend_testing::init_no_event_loop();
    let d = home("dispatch");
    let ui = MainWindow::new().unwrap();
    let log = Rc::new(RefCell::new(Vec::new()));
    let pages = wire_full(&ui, ctx(&d), recorders(&log));

    // 啟動:九個都 attach,還原的那頁(預設總覽)on_shown
    let start: Vec<String> = log.borrow_mut().drain(..).collect();
    let attached = start.iter().filter(|l| l.starts_with("attach ")).count();
    assert_eq!(attached, 9, "{start:?}");
    assert_eq!(start.iter().filter(|l| l.starts_with("shown ")).collect::<Vec<_>>(), ["shown Overview"]);

    // 點導覽項:只有目標頁 on_shown
    ui.show().unwrap();
    find(&ui, "帳本").mock_single_click(PointerEventButton::Left);
    assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), ["shown Ledger"]);

    // navigate(page, filter):目標頁先收到 filter,再 on_shown;目前頁跟著切換並寫回 desktop.json
    ui.invoke_navigate(1, r#"{"member":"alpha"}"#.into());
    assert_eq!(ui.get_page(), 1);
    assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), [r#"navigate Members {"member":"alpha"}"#, "shown Members"]);
    assert_eq!(SettingsFile::load(&d).values.last_page, "members");

    // 資料變更:廣播給全部九個(含系統匣與 context window)
    pages.data_changed(&ui, Domain::Ledger);
    let got: Vec<String> = log.borrow_mut().drain(..).collect();
    let want: Vec<String> = PageId::ALL.iter().map(|p| format!("data {p:?} Ledger")).collect();
    assert_eq!(got, want);

    // 閘道狀態:廣播給全部九個
    pages.gateway_status(&ui, &GatewayStatus::Stopped);
    let got: Vec<String> = log.borrow_mut().drain(..).collect();
    let want: Vec<String> = PageId::ALL.iter().map(|p| format!("gateway {p:?} Stopped")).collect();
    assert_eq!(got, want);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn data_service_events_are_dispatched_to_controllers() {
    use spillway_desktop::data::DataService;
    use std::sync::{Arc, Mutex};

    i_slint_backend_testing::init_no_event_loop();
    let d = home("events");
    // 測試用 Dispatch:工作送進佇列,由本(GUI)執行緒取出執行,模擬 invoke_from_event_loop
    type Jobs = Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>;
    let queue: Jobs = Arc::default();
    let q = queue.clone();
    let data = DataService::start(&d.join("spillway.db"), Arc::new(move |job| q.lock().unwrap().push(job))).unwrap();
    let ui = MainWindow::new().unwrap();
    let log = Rc::new(RefCell::new(Vec::new()));
    wire_full(&ui, PageContext { data: Some(data.clone()), ..ctx(&d) }, recorders(&log));
    log.borrow_mut().clear();

    let (tx, rx) = std::sync::mpsc::channel();
    data.write(Domain::Routes, |t| Ok(t.execute("INSERT INTO groups (name, selector) VALUES ('g', '{}')", [])?), move |r| {
        tx.send(r.is_ok()).unwrap();
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut done = None;
    while std::time::Instant::now() < deadline && (done.is_none() || log.borrow().len() < 9) {
        let jobs: Vec<_> = queue.lock().unwrap().drain(..).collect();
        for j in jobs {
            j();
        }
        if let Ok(ok) = rx.try_recv() {
            done = Some(ok);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(done, Some(true));
    let want: Vec<String> = PageId::ALL.iter().map(|p| format!("data {p:?} Routes")).collect();
    assert_eq!(*log.borrow(), want);
    data.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

/// 設定頁的替身:保存 `attach` 拿到的 context。
struct Holder(Rc<RefCell<Option<PageContext>>>);

impl PageController for Holder {
    fn id(&self) -> PageId {
        PageId::Settings
    }
    fn attach(&self, _ui: &MainWindow, ctx: &PageContext) {
        *self.0.borrow_mut() = Some(ctx.clone());
    }
}

/// 驗收 F3:設定頁經 `PageContext::prefs` 存的值,外殼之後存檔(切頁、摺疊側欄)不得蓋掉。
#[test]
fn settings_saved_through_context_survive_shell_saves() {
    i_slint_backend_testing::init_no_event_loop();
    let d = home("prefs");
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1040.0, 680.0));
    let held = Rc::new(RefCell::new(None));
    wire_full(&ui, ctx(&d), vec![Rc::new(Holder(held.clone()))]);
    ui.show().unwrap();
    let c: PageContext = held.borrow_mut().take().unwrap();
    {
        let mut p = c.prefs.borrow_mut();
        p.values.close_to_tray = false;
        p.values.port = 9999;
        p.save().unwrap();
    }
    find(&ui, "帳本").mock_single_click(PointerEventButton::Left);
    find(&ui, "展開側欄").mock_single_click(PointerEventButton::Left);
    let v = SettingsFile::load(&d).values;
    assert_eq!((v.close_to_tray, v.port, v.last_page.as_str(), v.sidebar_collapsed), (false, 9999, "ledger", false));
    std::fs::remove_dir_all(&d).ok();
}
