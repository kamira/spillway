//! T12 L2(GUI 測試第 2 層):以 Slint 測試後端無頭建立主視窗,依無障礙名稱操作;背景閘道的狀態經通道送到 GUI 後狀態列更新。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use i_slint_backend_testing::ElementHandle;
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, LogicalSize, Model};
use spillway_desktop::gateway::{Gateway, GatewayConfig};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::view::GatewayStatus;
use spillway_desktop::{MainWindow, apply_status, wire};

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-desktop-gui-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn setup(tag: &str) -> (MainWindow, Rc<RefCell<SettingsFile>>, PathBuf) {
    i_slint_backend_testing::init_no_event_loop();
    let d = home(tag);
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1040.0, 680.0));
    let prefs = Rc::new(RefCell::new(SettingsFile::load(&d)));
    wire(&ui, &d, prefs.clone());
    ui.show().unwrap();
    (ui, prefs, d)
}

fn find(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label).next().unwrap_or_else(|| panic!("找不到無障礙名稱「{label}」"))
}

#[test]
fn every_nav_item_selects_its_page_and_persists() {
    let (ui, prefs, d) = setup("nav");
    assert_eq!(ui.get_page(), 0, "缺 desktop.json:預設總覽");
    for (i, title) in ["總覽", "成員", "Route 與群組", "MCP 設定", "帳本", "日誌", "設定"].iter().enumerate() {
        find(&ui, title).mock_single_click(PointerEventButton::Left);
        assert_eq!(ui.get_page(), i as i32, "{title}");
        // 頁面標題(內容區的大標)與所選導覽項一致;佔位說明帶該頁的畫面代號
        let entry = ui.get_pages().row_data(i).unwrap();
        assert_eq!(entry.title.as_str(), *title);
        assert!(entry.note.contains("GUI CHG"));
        let titles = ElementHandle::find_by_accessible_label(&ui, title).count();
        assert!(titles >= 2, "「{title}」應同時是導覽項與頁面標題(找到 {titles} 個)");
    }
    assert_eq!(prefs.borrow().values.last_page, "settings");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("desktop.json")).unwrap()).unwrap();
    assert_eq!(saved["last_page"], "settings");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn page_and_sidebar_restored_from_desktop_json() {
    let d = home("restore");
    std::fs::write(d.join("desktop.json"), r#"{"last_page": "ledger", "sidebar_collapsed": false}"#).unwrap();
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    wire(&ui, &d, Rc::new(RefCell::new(SettingsFile::load(&d))));
    assert_eq!(ui.get_page(), 4);
    assert!(!ui.get_collapsed());
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn sidebar_toggle_persists() {
    let (ui, prefs, d) = setup("toggle");
    assert!(ui.get_collapsed());
    find(&ui, "展開側欄").mock_single_click(PointerEventButton::Left);
    assert!(!ui.get_collapsed());
    assert!(!prefs.borrow().values.sidebar_collapsed);
    find(&ui, "摺疊側欄").mock_single_click(PointerEventButton::Left);
    assert!(ui.get_collapsed() && prefs.borrow().values.sidebar_collapsed);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn gateway_status_reaches_status_bar_through_channel() {
    let (ui, _prefs, d) = setup("status");
    assert_eq!(ui.get_status_text(), "閘道啟動中");
    let db_path = d.join(spillway_core::db::DB_FILENAME);
    drop(spillway_core::db::open(&db_path).unwrap());
    let (tx, rx) = mpsc::channel();
    let gw = Gateway::start(
        GatewayConfig { db_path, data_dir: d.clone(), port: 0, grace: Duration::from_secs(30) },
        Arc::new(move |s| {
            let _ = tx.send(s);
        }),
    );
    // 主執行緒逐一取出狀態寫到 GUI(正式程式經 invoke_from_event_loop 做同一件事)
    loop {
        let s = rx.recv_timeout(Duration::from_secs(10)).expect("沒有收到閘道狀態");
        apply_status(&ui, &s);
        if matches!(s, GatewayStatus::Running { .. }) {
            break;
        }
    }
    assert!(ui.get_status_text().starts_with("閘道執行中 127.0.0.1:"), "{}", ui.get_status_text());
    assert_eq!(ui.get_status_dot(), 0);
    gw.shutdown();
    for s in rx.try_iter() {
        apply_status(&ui, &s);
    }
    assert_eq!((ui.get_status_text().as_str(), ui.get_status_dot()), ("閘道已停止", 3));
    assert!(ui.get_data_dir_text().starts_with("資料目錄 "));
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn about_dialog_closes() {
    let (ui, _prefs, d) = setup("about");
    ui.set_about_open(true);
    ElementHandle::find_by_accessible_label(&ui, "確定").next().expect("關於對話框的確定鈕").invoke_accessible_default_action();
    assert!(!ui.get_about_open());
    std::fs::remove_dir_all(&d).ok();
}
