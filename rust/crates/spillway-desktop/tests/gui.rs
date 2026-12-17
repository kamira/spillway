//! T12 L2(GUI 測試第 2 層):以 Slint 測試後端無頭建立主視窗,依無障礙名稱操作;背景閘道的狀態經通道送到 GUI 後狀態列更新。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use i_slint_backend_testing::ElementHandle;
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, LogicalSize, Model};
use spillway_desktop::gateway::{Gateway, GatewayConfig, GatewayHost};
use spillway_desktop::pages::PageContext;
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::view::GatewayStatus;
use spillway_desktop::{MAIN_WINDOW_TITLE, MainWindow, apply_status, bring_to_front, wire, wire_full};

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

/// 外殼元件(`NavItem`、`ToolButton`)依型別加名稱找:頁面內容可以有同名元件(例如表頭「成員」),而且在元件樹中排在側欄之前。
fn shell(ui: &MainWindow, ty: &str, label: &str) -> ElementHandle {
    ElementHandle::find_by_element_type_name(ui, ty)
        .find(|e| e.accessible_label().as_deref() == Some(label))
        .unwrap_or_else(|| panic!("找不到 {ty}「{label}」"))
}

#[test]
fn every_nav_item_selects_its_page_and_persists() {
    let (ui, prefs, d) = setup("nav");
    assert_eq!(ui.get_page(), 0, "缺 desktop.json:預設總覽");
    for (i, title) in ["總覽", "成員", "Route 與群組", "MCP 設定", "帳本", "日誌", "設定"].iter().enumerate() {
        shell(&ui, "NavItem", title).mock_single_click(PointerEventButton::Left);
        assert_eq!(ui.get_page(), i as i32, "{title}");
        // 只驗外殼給的標題;頁面內容屬於各分頁 CHG,不在這裡驗(哪一頁被掛上見 pages_contract.rs)
        assert_eq!(ui.get_pages().row_data(i).unwrap().title.as_str(), *title);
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
    shell(&ui, "ToolButton", "展開側欄").mock_single_click(PointerEventButton::Left);
    assert!(!ui.get_collapsed());
    assert!(!prefs.borrow().values.sidebar_collapsed);
    shell(&ui, "ToolButton", "摺疊側欄").mock_single_click(PointerEventButton::Left);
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
        GatewayConfig { db_path, data_dir: d.clone(), port: 0, grace: Duration::from_secs(30) , log: spillway_core::store::log_sink::LogSink::disabled() },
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

/// CHG-20261208-02 T1:功能表「閘道」的兩個項目經 `wire_full` 接到 `GatewayHost`,狀態列與項目文字跟著改變。
#[test]
fn gateway_menu_pauses_resumes_and_restarts() {
    i_slint_backend_testing::init_no_event_loop();
    let d = home("menu");
    let db_path = d.join(spillway_core::db::DB_FILENAME);
    drop(spillway_core::db::open(&db_path).unwrap());
    let ui = MainWindow::new().unwrap();
    let (tx, rx) = mpsc::channel();
    let gw = GatewayHost::start(
        GatewayConfig { db_path, data_dir: d.clone(), port: 0, grace: Duration::from_secs(30) , log: spillway_core::store::log_sink::LogSink::disabled() },
        Arc::new(move |s| {
            let _ = tx.send(s);
        }),
    );
    let ctx = PageContext {
        data: None,
        data_dir: d.clone(),
        prefs: Rc::new(RefCell::new(SettingsFile::load(&d))),
        gateway: Some(gw.clone()),
        tray: None,
    };
    wire_full(&ui, ctx, Vec::new());
    assert!(!ui.get_gateway_pause_enabled() && !ui.get_gateway_restart_enabled(), "啟動中不能按");
    let until = |want: &str| loop {
        apply_status(&ui, &rx.recv_timeout(Duration::from_secs(10)).expect("沒有收到閘道狀態"));
        if ui.get_status_text().starts_with(want) {
            break;
        }
    };
    until("閘道執行中");
    assert!(ui.get_gateway_pause_enabled() && ui.get_gateway_restart_enabled() && !ui.get_gateway_paused());
    ui.invoke_gateway_pause_toggled();
    until("閘道已暫停");
    assert!(ui.get_gateway_paused() && ui.get_status_dot() == 1);
    ui.invoke_gateway_restart();
    until("閘道關閉中");
    assert!(!ui.get_gateway_pause_enabled());
    until("閘道已暫停");
    ui.invoke_gateway_pause_toggled();
    until("閘道執行中");
    assert!(!ui.get_gateway_paused());
    gw.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

/// CHG-20261208-03 T2 L2:隱藏時顯示;最小化時還原;最大化狀態保留;已在前面時不改狀態。
#[test]
fn bring_to_front_shows_restores_and_keeps_maximized() {
    let (ui, _prefs, d) = setup("front");
    let w = ui.window();

    ui.hide().unwrap();
    assert!(!w.is_visible());
    bring_to_front(&ui);
    assert!(w.is_visible() && !w.is_minimized(), "隱藏時要顯示");

    w.set_minimized(true);
    assert!(w.is_minimized());
    bring_to_front(&ui);
    assert!(w.is_visible() && !w.is_minimized(), "最小化時要還原");

    w.set_maximized(true);
    w.set_minimized(true);
    bring_to_front(&ui);
    assert!(!w.is_minimized() && w.is_maximized(), "最大化狀態要保留");

    bring_to_front(&ui);
    assert!(w.is_visible() && !w.is_minimized() && w.is_maximized(), "已在前面時不改狀態");
    std::fs::remove_dir_all(&d).ok();
}

/// 找自己的視窗靠標題:常數要和 `ui/main.slint` 一致。
#[test]
fn main_window_title_constant_matches_slint() {
    let slint = include_str!("../ui/main.slint");
    assert!(slint.contains(&format!("title: \"{MAIN_WINDOW_TITLE}\";")), "MAIN_WINDOW_TITLE 與 main.slint 不一致");
}
