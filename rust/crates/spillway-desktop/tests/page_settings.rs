//! CHG-20261207-05 T5、T6 L2:設定頁。Slint 測試後端無頭執行,真實的資料服務與閘道,暫存資料目錄。
//! 登入啟動只用 `MemoryAutostart` 或 `HKCU\Software\spillway-test\<隨機>`,不碰真實的 Run 機碼。

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalSize, Model};
use spillway_core::db;
use spillway_core::rusqlite::Connection;
use spillway_core::store::settings::{self, ContextSettings};
use spillway_core::token;
use spillway_desktop::data::DataService;
use spillway_desktop::dialogs::{DialogError, DialogResult};
use spillway_desktop::gateway::{GatewayConfig, GatewayHost};
use spillway_desktop::pages::settings::{Deps, SettingsController};
use spillway_desktop::pages::{PageContext, PageController, Pages};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::view::GatewayStatus;
use spillway_desktop::{MainWindow, SettingsApi, SettingsForm, SettingsTokenDialog, wire, wire_full};
use spillway_platform::Secret;
use spillway_platform::autostart::{Autostart, AutostartError, MemoryAutostart, run_command};

type Job = Box<dyn FnOnce() + Send>;

const WAIT: Duration = Duration::from_secs(20);
const EXE: &str = r"C:\Program Files\Spillway\spillway-desktop.exe";

struct Page {
    ui: MainWindow,
    pages: Rc<Pages>,
    prefs: Rc<RefCell<SettingsFile>>,
    data: Option<DataService>,
    gateway: Option<GatewayHost>,
    status: Receiver<GatewayStatus>,
    jobs: Receiver<Job>,
    opened: Rc<RefCell<Vec<PathBuf>>>,
    /// 「另存新檔」替身:下一次要回的結果,以及收到的預設檔名。
    save_as: Rc<RefCell<DialogResult>>,
    save_names: Rc<RefCell<Vec<String>>>,
    /// 「開啟舊檔」替身:下一次要回的結果。
    open_as: Rc<RefCell<DialogResult>>,
    dir: PathBuf,
}

struct Setup {
    dir: PathBuf,
    data: bool,
    gateway_port: Option<u16>,
    autostart: Arc<dyn Autostart>,
}

fn setup(tag: &str) -> Setup {
    let dir = std::env::temp_dir().join(format!("spillway-desktop-settings-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Setup { dir, data: true, gateway_port: None, autostart: Arc::new(MemoryAutostart::default()) }
}

impl Setup {
    fn desktop_json(self, text: &str) -> Setup {
        std::fs::write(self.dir.join("desktop.json"), text).unwrap();
        self
    }

    /// 建立主視窗並停在設定頁,等到資料載入完成。
    fn open(self) -> Page {
        i_slint_backend_testing::init_no_event_loop();
        let (tx, jobs) = mpsc::channel::<Job>();
        let tx = Mutex::new(tx);
        let db_path = self.dir.join(db::DB_FILENAME);
        let data = self.data.then(|| {
            DataService::start(
                &db_path,
                Arc::new(move |job| {
                    let _ = tx.lock().unwrap().send(job);
                }),
            )
            .unwrap()
        });
        let (st, status) = mpsc::channel();
        let gateway = self.gateway_port.map(|port| {
            drop(db::open(&db_path).unwrap());
            GatewayHost::start(
                GatewayConfig { db_path: db_path.clone(), data_dir: self.dir.clone(), port, grace: Duration::from_secs(2) },
                Arc::new(move |s| {
                    let _ = st.send(s);
                }),
            )
        });
        let prefs = Rc::new(RefCell::new(SettingsFile::load(&self.dir)));
        let opened = Rc::new(RefCell::new(Vec::new()));
        let log = opened.clone();
        let save_as = Rc::new(RefCell::new(Ok(None)));
        let save_names = Rc::new(RefCell::new(Vec::new()));
        let (answer, names) = (save_as.clone(), save_names.clone());
        let open_as = Rc::new(RefCell::new(Ok(None)));
        let open_answer = open_as.clone();
        let controller = SettingsController::new(Deps {
            open_file: Some(Box::new(move |done| {
                let r = open_answer.borrow().clone();
                done(r);
            })),
            save_file: Some(Box::new(move |name: &str, done| {
                names.borrow_mut().push(name.to_owned());
                let r = answer.borrow().clone();
                done(r);
            })),
            autostart: Some(self.autostart),
            exe: Some(EXE.into()),
            open_dir: Some(Box::new(move |p: &Path| {
                log.borrow_mut().push(p.to_path_buf());
                Ok(())
            })),
        });
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1040.0, 900.0));
        let ctx = PageContext {
            data: data.clone(),
            data_dir: self.dir.clone(),
            prefs: prefs.clone(),
            gateway: gateway.clone(),
            tray: None,
        };
        let pages = wire_full(&ui, ctx, vec![Rc::new(controller) as Rc<dyn PageController>]);
        ui.invoke_navigate(6, "".into());
        ui.show().unwrap();
        let page = Page { ui, pages, prefs, data, gateway, status, jobs, opened, save_as, save_names, open_as, dir: self.dir };
        if page.gateway.is_some() {
            page.wait_running();
        }
        if page.data.is_some() {
            page.pump_until("載入", |p| p.api().get_context_ok());
        }
        page
    }
}

impl Page {
    fn api(&self) -> SettingsApi<'_> {
        self.ui.global::<SettingsApi>()
    }

    fn pump_until(&self, what: &str, done: impl Fn(&Page) -> bool) {
        let end = Instant::now() + WAIT;
        while !done(self) {
            assert!(Instant::now() < end, "逾時:{what};訊息「{}」", self.api().get_message());
            if let Ok(job) = self.jobs.recv_timeout(Duration::from_millis(50)) {
                job();
            }
        }
    }

    fn wait_running(&self) -> u16 {
        let end = Instant::now() + WAIT;
        loop {
            let s = self.status.recv_timeout(end.saturating_duration_since(Instant::now())).expect("閘道沒有回到執行中");
            self.pages.gateway_status(&self.ui, &s);
            if let GatewayStatus::Running { addr } = s {
                return addr.port();
            }
        }
    }

    /// 等閘道送出符合條件的狀態(途中的狀態也轉給控制器)。
    fn wait_status(&self, want: impl Fn(&GatewayStatus) -> bool) -> GatewayStatus {
        let end = Instant::now() + WAIT;
        loop {
            let s = self.status.recv_timeout(end.saturating_duration_since(Instant::now())).expect("閘道狀態逾時");
            self.pages.gateway_status(&self.ui, &s);
            if want(&s) {
                return s;
            }
        }
    }

    fn edit(&self, f: impl FnOnce(&mut SettingsForm)) {
        let mut form = self.api().get_form();
        f(&mut form);
        self.api().set_form(form);
    }

    fn apply(&self) {
        self.click("套用");
        self.pump_until("套用", |p| !p.api().get_busy());
    }

    fn click(&self, label: &str) {
        self.find(label).mock_single_click(PointerEventButton::Left);
    }

    fn find(&self, label: &str) -> ElementHandle {
        // `FormRow` 與標籤文字的無障礙名稱和控制項相同,要的是控制項
        ElementHandle::find_by_accessible_label(&self.ui, label)
            .find(|e| !matches!(e.accessible_role(), None | Some(AccessibleRole::Groupbox | AccessibleRole::Text)))
            .unwrap_or_else(|| panic!("找不到「{label}」"))
    }

    fn conn(&self) -> Connection {
        db::open(&self.dir.join(db::DB_FILENAME)).unwrap()
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(self.dir.join("desktop.json")).unwrap()).unwrap()
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        if let Some(g) = &self.gateway {
            g.shutdown();
        }
        if let Some(d) = &self.data {
            d.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn http_ok(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else { return false };
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(s, "GET /api/settings/context HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").unwrap();
    let mut text = String::new();
    s.read_to_string(&mut text).is_ok() && text.starts_with("HTTP/1.1 200")
}

// ---------------------------------------------------------------- 表單

#[test]
fn the_form_shows_the_stored_values() {
    let s = setup("show").desktop_json(r#"{"port": 9100, "close_to_tray": false, "log_retention_days": 30, "log_max_file_mb": 25}"#);
    let conn = db::open(&s.dir.join(db::DB_FILENAME)).unwrap();
    settings::save_context(&conn, &ContextSettings { record_default: false, retention_days: 3, max_bytes: 5000 }).unwrap();
    drop(conn);
    let p = s.open();
    let f = p.api().get_form();
    assert_eq!((f.port.as_str(), f.close_to_tray, f.autostart), ("9100", false, false));
    assert_eq!((f.log_days.as_str(), f.log_mb.as_str()), ("30", "25"));
    assert_eq!((f.record_context, f.retention_days.as_str()), (false, "3"));
    let options: Vec<String> = p.api().get_max_bytes_options().iter().map(Into::into).collect();
    assert_eq!(options, ["64 KB", "256 KB", "5000 位元組"], "選單外的目前值另列,不可默默改掉");
    assert_eq!(f.max_bytes, 2);
    assert!(!p.api().get_dirty());
    assert_eq!(p.api().get_token_text(), "尚未產生");
    assert_eq!(p.api().get_data_dir(), p.dir.display().to_string());
    assert!(!p.find("套用").accessible_enabled().unwrap_or(true), "沒有變更時不能套用");
}

#[test]
fn apply_writes_both_stores_and_the_shell_does_not_overwrite_them() {
    let p = setup("apply").desktop_json(r#"{"future_key": [1]}"#).open();
    p.edit(|f| {
        f.close_to_tray = false;
        f.log_days = "90".into();
        f.log_mb = "50".into();
        f.record_context = false;
        f.retention_days = "0".into();
        f.max_bytes = 0;
    });
    assert!(p.api().get_dirty());
    p.apply();
    assert_eq!(p.api().get_message(), "已套用。");
    assert!(!p.api().get_dirty());
    let want = ContextSettings { record_default: false, retention_days: 0, max_bytes: 65_536 };
    assert_eq!(settings::context(&p.conn()).unwrap(), want);
    // 外殼之後存檔(切頁)用的是同一份記憶體副本
    p.ui.invoke_navigate(0, "".into());
    let v = p.json();
    assert_eq!(v["close_to_tray"], false);
    assert_eq!((v["log_retention_days"].as_u64(), v["log_max_file_mb"].as_u64()), (Some(90), Some(50)));
    assert_eq!(v["future_key"], serde_json::json!([1]));
    assert_eq!(v["last_page"], "overview");
}

#[test]
fn cancel_restores_the_stored_values() {
    let p = setup("cancel").open();
    let before = p.api().get_form();
    p.edit(|f| {
        f.port = "1".into();
        f.record_context = false;
    });
    p.click("取消");
    assert_eq!(p.api().get_form(), before);
    assert!(!p.api().get_dirty());
}

#[test]
fn typing_in_the_widgets_changes_the_form() {
    let p = setup("typing").open();
    p.find("埠號").set_accessible_value("9001");
    p.find("記錄請求與回應(預設)").invoke_accessible_default_action();
    let f = p.api().get_form();
    assert_eq!((f.port.as_str(), f.record_context), ("9001", false));
    assert!(p.api().get_dirty());
    assert!(p.api().get_port_changed(), "改埠號時要提示閘道會重新啟動");
}

#[test]
fn invalid_fields_are_listed_and_nothing_is_saved() {
    let p = setup("invalid").open();
    p.edit(|f| {
        f.port = "70000".into();
        f.retention_days = "36501".into();
        f.log_days = "0".into();
        f.log_mb = "x".into();
        f.close_to_tray = false;
    });
    p.apply();
    let m = p.api().get_message();
    for part in ["埠號", "1–65535", "保存天數", "0–36500", "日誌保存天數", "1–365", "日誌單檔大小", "1–100"] {
        assert!(m.contains(part), "{part}:{m}");
    }
    assert!(p.prefs.borrow().values.close_to_tray);
    assert_eq!(settings::context(&p.conn()).unwrap(), ContextSettings::default());
}

#[test]
fn external_changes_update_only_untouched_fields() {
    let p = setup("external").open();
    p.edit(|f| f.record_context = false);
    let other = ContextSettings { record_default: true, retention_days: 99, max_bytes: 65_536 };
    settings::save_context(&p.conn(), &other).unwrap();
    p.pump_until("外部寫入", |p| p.api().get_form().retention_days == "99");
    let f = p.api().get_form();
    assert_eq!((f.record_context, f.max_bytes), (false, 0), "使用者改過的欄位保留");
    p.apply();
    assert_eq!(settings::context(&p.conn()).unwrap(), ContextSettings { record_default: false, ..other });
}

// ---------------------------------------------------------------- 埠號

#[test]
fn an_occupied_port_blocks_the_whole_apply() {
    let port = free_port();
    let mut s = setup("busy-port").desktop_json(&format!(r#"{{"port": {port}}}"#));
    s.gateway_port = Some(port);
    let p = s.open();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    p.edit(|f| {
        f.port = taken_port.to_string().into();
        f.record_context = false;
    });
    p.apply();
    let m = p.api().get_message();
    assert!(m.contains(&taken_port.to_string()) && m.contains("占用"), "{m}");
    assert_eq!(p.prefs.borrow().values.port, port);
    assert!(settings::context(&p.conn()).unwrap().record_default);
    assert!(p.status.recv_timeout(Duration::from_millis(500)).is_err(), "閘道不應重啟");
    assert!(http_ok(port));
}

#[test]
fn changing_the_port_restarts_the_gateway_there() {
    let (old, new) = (free_port(), free_port());
    let mut s = setup("new-port").desktop_json(&format!(r#"{{"port": {old}}}"#));
    s.gateway_port = Some(old);
    let p = s.open();
    assert!(http_ok(old));
    p.edit(|f| f.port = new.to_string().into());
    p.apply();
    assert_eq!(p.wait_running(), new);
    assert!(http_ok(new) && TcpStream::connect(("127.0.0.1", old)).is_err());
    assert_eq!(p.json()["port"], new);
    assert_eq!(p.api().get_gateway_text(), format!("執行中 127.0.0.1:{new}"));
}

#[test]
fn saving_the_port_already_in_use_by_this_gateway_does_not_restart() {
    // `--port` 覆寫:閘道實際在 running,desktop.json 是另一個值;把它改成 running 不必重啟
    let running = free_port();
    let mut s = setup("override").desktop_json(r#"{"port": 8787}"#);
    s.gateway_port = Some(running);
    let p = s.open();
    assert_eq!(p.api().get_form().port, "8787");
    p.edit(|f| f.port = running.to_string().into());
    p.apply();
    assert_eq!(p.api().get_message(), "已套用。");
    assert_eq!(p.json()["port"], running);
    assert!(p.status.recv_timeout(Duration::from_millis(500)).is_err());
}

// ---------------------------------------------------------------- 登入啟動

fn autostart_round_trip(tag: &str, auto: Arc<dyn Autostart>) {
    let mut s = setup(tag);
    s.autostart = auto.clone();
    let p = s.open();
    assert!(p.api().get_autostart_ok() && !p.api().get_form().autostart);
    p.edit(|f| f.autostart = true);
    assert_eq!(auto.command().unwrap(), None, "套用前不寫入");
    p.apply();
    assert_eq!(auto.command().unwrap(), Some(run_command(Path::new(EXE))));
    p.edit(|f| f.autostart = false);
    p.apply();
    assert_eq!(auto.command().unwrap(), None);

    // 執行檔搬移過:提示,套用開啟時改寫成目前路徑
    auto.enable(Path::new(r"D:\old\spillway-desktop.exe")).unwrap();
    p.ui.invoke_navigate(6, "".into());
    assert!(!p.api().get_form().autostart);
    assert!(p.api().get_autostart_note().contains("另一個位置"), "{}", p.api().get_autostart_note());
    p.edit(|f| f.autostart = true);
    p.apply();
    assert_eq!(auto.command().unwrap(), Some(run_command(Path::new(EXE))));
    assert_eq!(p.api().get_autostart_note(), "");
    auto.disable().unwrap();
}

#[test]
fn autostart_follows_the_system_state() {
    autostart_round_trip("autostart", Arc::new(MemoryAutostart::default()));
}

#[cfg(windows)]
#[test]
fn autostart_works_with_a_test_registry_key() {
    use spillway_platform::autostart::{RUN_VALUE, RegistryAutostart, delete_test_tree};
    struct Clean(String);
    impl Drop for Clean {
        fn drop(&mut self) {
            let _ = delete_test_tree(&self.0);
        }
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = Clean(format!(r"Software\spillway-test\page-settings-{}-{nanos}", std::process::id()));
    autostart_round_trip("autostart-reg", Arc::new(RegistryAutostart::at(&format!(r"{}\Run", root.0), RUN_VALUE)));
}

struct BrokenAutostart;

impl Autostart for BrokenAutostart {
    fn command(&self) -> Result<Option<String>, AutostartError> {
        Ok(None)
    }
    fn enable(&self, _exe: &Path) -> Result<(), AutostartError> {
        Err(AutostartError(5))
    }
    fn disable(&self) -> Result<(), AutostartError> {
        Err(AutostartError(5))
    }
}

#[test]
fn a_partial_failure_lists_what_took_effect_and_what_did_not() {
    let port = free_port();
    let mut s = setup("partial").desktop_json(&format!(r#"{{"port": {port}}}"#));
    s.gateway_port = Some(port);
    s.autostart = Arc::new(BrokenAutostart);
    let p = s.open();
    let new = free_port();
    p.edit(|f| {
        f.retention_days = "5".into();
        f.port = new.to_string().into();
        f.autostart = true;
    });
    p.apply();
    let m = p.api().get_message().to_string();
    let (done, rest) = m.split_once("未生效").unwrap_or_else(|| panic!("{m}"));
    assert!(done.contains("系統錯誤碼 5") && done.contains("Context 記錄"), "{m}");
    assert!(rest.contains("登入啟動") && rest.contains("閘道重新啟動"), "{m}");
    assert_eq!(settings::context(&p.conn()).unwrap().retention_days, 5);
    assert!(p.api().get_dirty(), "未生效的項目仍可再套用");
    assert!(http_ok(port), "停在失敗的步驟,閘道不重啟");

    // 放棄登入啟動再套用:埠號已存檔但閘道還在舊埠,仍要完成重新啟動
    p.edit(|f| f.autostart = false);
    p.apply();
    assert_eq!(p.wait_running(), new);
    assert!(!p.api().get_dirty());
}

// ---------------------------------------------------------------- 缺少資源

#[test]
fn a_corrupt_desktop_json_is_never_overwritten() {
    let p = setup("corrupt").desktop_json("{broken").open();
    assert!(!p.api().get_prefs_ok());
    assert!(!p.find("埠號").accessible_enabled().unwrap_or(true));
    p.edit(|f| f.retention_days = "8".into());
    p.apply();
    assert_eq!(p.api().get_message(), "已套用。");
    assert_eq!(settings::context(&p.conn()).unwrap().retention_days, 8);
    p.edit(|f| f.port = "9999".into());
    p.apply();
    assert!(p.api().get_message().contains("未生效"), "{}", p.api().get_message());
    assert_eq!(std::fs::read(p.dir.join("desktop.json")).unwrap(), b"{broken");
}

#[test]
fn without_a_data_service_the_page_still_works() {
    let mut s = setup("no-data");
    s.data = false;
    let p = s.open();
    assert!(!p.api().get_context_ok());
    p.edit(|f| f.log_days = "20".into());
    p.apply();
    assert_eq!(p.api().get_message(), "已套用。");
    assert_eq!(p.json()["log_retention_days"], 20);
}

/// 既有測試以 `registry()` 建立全部控制器;沒有注入也沒有閘道時不得碰真實的登錄。
#[test]
fn the_default_controller_leaves_the_real_registry_alone() {
    i_slint_backend_testing::init_no_event_loop();
    let s = setup("default");
    let ui = MainWindow::new().unwrap();
    wire(&ui, &s.dir, Rc::new(RefCell::new(SettingsFile::load(&s.dir))));
    ui.invoke_navigate(6, "".into());
    assert!(!ui.global::<SettingsApi>().get_autostart_ok());
    std::fs::remove_dir_all(&s.dir).ok();
}

#[test]
fn the_data_directory_button_opens_exactly_that_path() {
    let p = setup("open dir & x").open();
    p.click("開啟資料目錄");
    assert_eq!(*p.opened.borrow(), std::slice::from_ref(&p.dir));
}

// ---------------------------------------------------------------- 存取 token(T6)
// 明文不得出現在測試輸出:比對一律用 `assert!(布林)`,訊息不含值。

impl Page {
    fn stored_hash(&self) -> Option<String> {
        token::get_access_token_hash(&self.conn()).unwrap()
    }

    /// 產生第一個 token(不必確認),停在顯示明文的對話框。
    fn issue(&self) -> Secret {
        self.click("產生…");
        self.shown_token()
    }

    fn shown_token(&self) -> Secret {
        self.pump_until("顯示 token", |p| !p.api().get_token_value().is_empty());
        Secret::new(self.find("新的存取 token").accessible_value().unwrap().into())
    }

    fn token_cleared(&self) -> bool {
        self.api().get_token_value().is_empty() && self.api().get_token_dialog() == SettingsTokenDialog::None
    }
}

#[test]
fn the_first_token_is_issued_without_confirmation() {
    let p = setup("token-first").open();
    let t = p.issue();
    assert!(p.stored_hash() == Some(token::hash_access_token(t.expose())), "顯示的 token 與資料庫的雜湊不符");
    p.click("關閉");
    assert!(p.token_cleared());
    p.pump_until("狀態", |p| p.api().get_token_text().starts_with("已設定"));
    p.find("重新產生…");
}

#[test]
fn rotating_asks_first_and_cancel_changes_nothing() {
    let p = setup("token-rotate").open();
    let first = p.issue();
    p.click("關閉");
    p.pump_until("狀態", |p| p.api().get_token_text().starts_with("已設定"));
    let before = p.stored_hash();

    p.click("重新產生…");
    assert_eq!(p.api().get_token_dialog(), SettingsTokenDialog::Confirm);
    p.click("取消重新產生");
    assert!(p.token_cleared() && p.stored_hash() == before);

    p.click("重新產生…");
    p.click("確定重新產生");
    let second = p.shown_token();
    assert!(second.expose() != first.expose(), "新 token 與舊的相同");
    assert!(p.stored_hash() == Some(token::hash_access_token(second.expose())));
}

/// 畫面還顯示「尚未產生」時,別處(例如 `spillway-rs`)已經產生:不可略過確認而使它失效。
#[test]
fn a_token_issued_elsewhere_is_not_replaced_without_confirmation() {
    let p = setup("token-race").open();
    let other = token::rotate_access_token(&p.conn()).unwrap();
    p.click("產生…");
    p.pump_until("確認", |p| p.api().get_token_dialog() == SettingsTokenDialog::Confirm);
    assert!(p.stored_hash() == Some(token::hash_access_token(other.expose())));
}

#[test]
fn copy_puts_the_token_on_the_clipboard() {
    let p = setup("token-copy").open();
    let t = p.issue();
    p.click("複製");
    p.click("關閉");
    // 貼到埠號欄讀回測試後端的剪貼簿
    p.edit(|f| f.port = "".into());
    p.click("埠號");
    for e in [WindowEvent::KeyPressed { text: Key::Control.into() }, WindowEvent::KeyPressed { text: "v".into() }] {
        p.ui.window().dispatch_event(e);
    }
    assert!(p.api().get_form().port == t.expose(), "剪貼簿內容與 token 不符");
}

#[test]
fn leaving_the_page_or_hiding_the_window_clears_the_token() {
    let tick = || i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(1));
    let p = setup("token-leave").open();
    drop(p.issue());
    tick();
    assert!(!p.token_cleared(), "停在本頁時不應清除");
    p.ui.invoke_navigate(0, "".into());
    tick();
    assert!(p.token_cleared());

    p.ui.invoke_navigate(6, "".into());
    p.pump_until("狀態", |p| p.api().get_token_text().starts_with("已設定"));
    p.click("重新產生…");
    p.click("確定重新產生");
    drop(p.shown_token());
    p.ui.hide().unwrap();
    tick();
    assert!(p.token_cleared());
}

#[test]
fn the_token_is_never_written_to_the_data_directory() {
    let p = setup("token-files").open();
    let t = p.issue();
    p.edit(|f| f.log_days = "5".into());
    p.click("關閉");
    p.apply();
    p.data.as_ref().unwrap().shutdown();
    let mut files = 0;
    for e in std::fs::read_dir(&p.dir).unwrap() {
        let path = e.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(t.expose().len()).any(|w| w == t.expose().as_bytes()), "{} 含有 token", path.display());
        files += 1;
    }
    assert!(files >= 2);
    assert!(!p.api().get_message().contains(t.expose()));
}

// ---------------------------------------------------------------- 匯出(T7)

impl Page {
    fn export_to(&self, answer: DialogResult) -> String {
        *self.save_as.borrow_mut() = answer;
        self.click("匯出設定…");
        self.pump_until("匯出", |p| !p.api().get_export_busy());
        self.api().get_message().into()
    }

    fn add_member(&self, id: &str, params: &str) {
        let sql = "INSERT INTO deployments (id, model_name, kind, provider, model, params) VALUES (?1, 'm', 'api', 'openai', 'x', ?2)";
        self.conn().execute(sql, [id, params]).unwrap();
    }

    /// 匯出目錄(資料目錄之外)與其中的檔名。
    fn out_dir(&self) -> PathBuf {
        let d = self.dir.join("out");
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

#[test]
fn export_writes_the_current_configuration_and_replaces_the_chosen_file() {
    let p = setup("export").open();
    p.add_member("a", "{}");
    let out = p.out_dir();
    let file = out.join("設定 1.yaml");
    std::fs::write(&file, "舊內容".repeat(1000)).unwrap();
    let m = p.export_to(Ok(Some(file.clone())));
    assert!(m.contains(file.to_str().unwrap()) && !p.api().get_message_error(), "{m}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), settings::export(&p.conn()).unwrap());
    assert_eq!(names(&out), ["設定 1.yaml"], "不留暫存檔");
    let name = p.save_names.borrow()[0].clone();
    assert!(name.starts_with("spillway-config-") && name.ends_with("Z.yaml"), "{name}");
}

#[test]
fn cancelling_the_export_changes_nothing() {
    let p = setup("export-cancel").open();
    assert_eq!(p.export_to(Ok(None)), "");
    assert!(p.export_to(Err(DialogError::Busy)).contains("已有對話框開啟"));
}

#[test]
fn a_refused_or_failed_export_keeps_the_existing_file() {
    let p = setup("export-refused").open();
    let out = p.out_dir();
    let missing = out.join("no-such-dir").join("a.yaml");
    let m = p.export_to(Ok(Some(missing)));
    assert!(m.contains("沒有匯出") && p.api().get_message_error(), "{m}");

    // 舊列直接寫入資料庫:管理 API 會擋下這種值
    p.add_member("bad", r#"{"h": "Bearer zzz-value"}"#);
    let file = out.join("keep.yaml");
    std::fs::write(&file, "原檔").unwrap();
    let m = p.export_to(Ok(Some(file.clone())));
    assert!(m.contains("bad") && !m.contains("zzz-value"), "{m}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "原檔");
    assert_eq!(names(&out), ["keep.yaml"]);
}

// ---------------------------------------------------------------- 匯入(T7)

const IMPORT_FILE: &str = "version: 1\ndeployments:\n  - {id: a, model_name: m, kind: api, provider: openai, model: x, credential_ref: 'env:A_KEY'}\n  - {id: b, model_name: m, kind: api, provider: openai, model: x}\ngroups:\n  g: {all: [t]}\n";

impl Page {
    fn choose(&self, file: &Path) {
        *self.open_as.borrow_mut() = Ok(Some(file.to_path_buf()));
        self.click("瀏覽…");
        self.pump_until("選檔", |p| !p.api().get_import_busy());
    }

    fn preview(&self) {
        self.click("預覽匯入");
        self.pump_until("預覽", |p| !p.api().get_import_busy());
    }

    fn import_file(&self, text: &str) -> PathBuf {
        let f = self.out_dir().join("in.yaml");
        std::fs::write(&f, text).unwrap();
        f
    }

    fn row(&self, i: usize) -> (i32, i32, i32) {
        let r = self.api().get_import_rows().row_data(i).unwrap();
        (r.created, r.updated, r.deleted)
    }

    fn member_ids(&self) -> Vec<String> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT id FROM deployments ORDER BY id").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }
}

#[test]
fn import_texts_follow_the_mockup() {
    use spillway_core::store::settings::{Counts, ImportMode, ImportSummary};
    use spillway_desktop::pages::settings::{import_message, import_rows, privileged_text};
    let s = ImportSummary {
        mode: ImportMode::Replace,
        dry_run: false,
        created: Counts { members: 2, groups: 0, routes: 1 },
        updated: Counts { members: 3, groups: 1, routes: 0 },
        deleted: Counts { members: 0, groups: 0, routes: 4 },
        backup: Some("config-20261211T010203Z.yaml".into()),
        privileged: vec!["anthropic-api".into(), "x".into()],
        affected_ids: Default::default(),
    };
    let rows: Vec<(String, i32, i32, i32)> = import_rows(&s).into_iter().map(|r| (r.name.to_string(), r.created, r.updated, r.deleted)).collect();
    assert_eq!(rows, [("成員".into(), 2, 3, 0), ("群組".into(), 0, 1, 0), ("Route".into(), 1, 0, 4)]);
    assert_eq!(privileged_text(&s.privileged), "憑證參照、上游位址或 CLI 參數有變更:anthropic-api、x");
    assert_eq!(privileged_text(&[]), "");
    assert_eq!(import_message(&s), "已匯入:新增 3、更新 4、刪除 4 項。匯入前的設定已備份為資料目錄的 backups/config-20261211T010203Z.yaml。");
    assert_eq!(import_message(&ImportSummary { backup: None, ..s }), "已匯入:新增 3、更新 4、刪除 4 項。");
}

#[test]
fn import_needs_a_fresh_preview_and_writes_what_was_previewed() {
    let p = setup("import").open();
    p.click("匯入設定…");
    assert!(p.api().get_import_open());
    let file = p.import_file(IMPORT_FILE);
    p.click("確定匯入");
    assert!(!p.api().get_import_ready() && p.member_ids().is_empty(), "未預覽時不能匯入");

    p.choose(&file);
    p.preview();
    assert!(p.api().get_import_ready(), "{}", p.api().get_import_note());
    assert_eq!((p.row(0), p.row(1), p.row(2)), ((2, 0, 0), (1, 0, 0), (0, 0, 0)));
    assert_eq!(p.api().get_import_privileged(), "憑證參照、上游位址或 CLI 參數有變更:a");
    assert!(p.member_ids().is_empty(), "預覽不寫入");

    // 改模式:預覽作廢
    p.api().set_import_mode(1);
    p.api().invoke_import_mode_changed();
    assert!(!p.api().get_import_ready());
    p.api().set_import_mode(0);
    p.api().invoke_import_mode_changed();
    // 改檔案:預覽作廢
    p.preview();
    p.choose(&file);
    assert!(!p.api().get_import_ready());

    // 預覽後檔案被改寫:仍匯入預覽時讀入的內容
    p.preview();
    std::fs::write(&file, "version: 1\ndeployments:\n  - {id: other, model_name: m, kind: api, provider: openai, model: x}\n").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    p.data.as_ref().unwrap().subscribe(move |d| log.lock().unwrap().push(format!("{d:?}")));
    p.click("確定匯入");
    p.pump_until("匯入", |p| !p.api().get_import_open());
    assert_eq!(p.member_ids(), ["a", "b"]);
    assert!(p.api().get_message().starts_with("已匯入:新增 3、更新 0、刪除 0 項。") && !p.api().get_message_error(), "{}", p.api().get_message());
    p.pump_until("事件", |_| seen.lock().unwrap().len() >= 4);
    let mut got = seen.lock().unwrap().clone();
    got.sort();
    assert_eq!(got, ["Mcp", "Members", "Routes", "Settings"]);
}

#[test]
fn replace_reports_the_backup_and_errors_leave_the_data_alone() {
    let p = setup("import-replace").open();
    p.add_member("old", "{}");
    p.click("匯入設定…");
    let file = p.import_file("version: 1\nroutes:\n  r: {target: {group: missing}}\n");
    p.choose(&file);
    p.preview();
    let note = p.api().get_import_note().to_string();
    assert!(!p.api().get_import_ready() && p.api().get_import_note_error() && note.contains("routes.r.target.group"), "{note}");

    std::fs::write(&file, "version: 1\ngroups:\n  g: {all: ['a:b']}\n  bad: {other: []}\n").unwrap();
    p.preview();
    let note = p.api().get_import_note().to_string();
    assert!(note.contains("groups.bad.other") && !note.contains("a:b"), "錯誤只列位置:{note}");

    std::fs::write(&file, IMPORT_FILE).unwrap();
    p.api().set_import_mode(1);
    p.api().invoke_import_mode_changed();
    p.preview();
    assert_eq!(p.row(0), (2, 0, 1), "取代會刪除檔案外的成員");
    p.click("確定匯入");
    p.pump_until("匯入", |p| !p.api().get_import_open());
    assert_eq!(p.member_ids(), ["a", "b"]);
    let backups = names(&p.dir.join("backups"));
    assert_eq!(backups.len(), 1);
    assert!(p.api().get_message().contains(&backups[0]), "{}", p.api().get_message());
}

#[test]
fn cancelling_the_file_choice_or_the_dialog_changes_nothing() {
    let p = setup("import-cancel").open();
    p.click("匯入設定…");
    let file = p.import_file(IMPORT_FILE);
    p.choose(&file);
    p.preview();
    *p.open_as.borrow_mut() = Ok(None);
    p.click("瀏覽…");
    p.pump_until("選檔", |p| !p.api().get_import_busy());
    assert!(p.api().get_import_ready(), "取消選檔不影響預覽");
    assert_eq!(p.api().get_import_file(), file.display().to_string().as_str());
    *p.open_as.borrow_mut() = Err(DialogError::Busy);
    p.click("瀏覽…");
    p.pump_until("選檔", |p| !p.api().get_import_busy());
    assert!(p.api().get_import_note_error());
    p.click("取消匯入");
    assert!(!p.api().get_import_open());
    assert!(p.member_ids().is_empty());
    // 重新開啟時是空白狀態
    p.click("匯入設定…");
    assert!(p.api().get_import_file().is_empty() && !p.api().get_import_ready());
}

#[test]
fn import_errors_after_a_good_preview_keep_the_dialog_and_the_data() {
    let p = setup("import-late-error").open();
    p.conn().execute("INSERT INTO groups (name, selector) VALUES ('g', '{\"all\": [\"t\"]}')", []).unwrap();
    p.click("匯入設定…");
    let file = p.import_file("version: 1\nroutes:\n  r: {target: {group: g}}\n");
    p.choose(&file);
    p.preview();
    assert!(p.api().get_import_ready(), "{}", p.api().get_import_note());
    // 預覽之後群組被別處刪除:匯入在最後檢查失敗並回滾
    p.conn().execute("DELETE FROM groups WHERE name = 'g'", []).unwrap();
    p.click("確定匯入");
    p.pump_until("匯入", |p| !p.api().get_import_busy());
    let note = p.api().get_import_note().to_string();
    assert!(p.api().get_import_open(), "失敗時對話框保持開啟");
    assert!(note.starts_with("沒有匯入") && note.contains("routes.r.target.group") && p.api().get_import_note_error(), "{note}");
    assert!(!p.api().get_import_ready(), "要重新預覽才能再匯入");
    let routes: i64 = p.conn().query_row("SELECT COUNT(*) FROM routes", [], |r| r.get(0)).unwrap();
    assert_eq!(routes, 0);
    assert!(!p.dir.join("backups").exists(), "合併不寫備份");
}

// ---------------------------------------------------------------- 暫停與低額度通知(T10)

#[test]
fn pausing_keeps_the_port_in_use_so_other_changes_do_not_restart() {
    let port = free_port();
    let mut s = setup("pause").desktop_json(&format!(r#"{{"port": {port}}}"#));
    s.gateway_port = Some(port);
    let p = s.open();
    assert!(p.api().get_has_gateway() && p.api().get_pause_enabled() && !p.api().get_gateway_paused());
    p.click("暫停閘道");
    p.wait_status(|s| matches!(s, GatewayStatus::Paused { .. }));
    assert!(p.api().get_gateway_paused() && p.api().get_pause_enabled());
    assert!(p.api().get_gateway_text().starts_with("已暫停"), "{}", p.api().get_gateway_text());

    p.edit(|f| f.log_days = "5".into());
    p.apply();
    assert_eq!(p.api().get_message(), "已套用。");
    assert!(p.status.recv_timeout(Duration::from_millis(500)).is_err(), "閘道不應試綁或重啟");
    assert!(p.gateway.as_ref().unwrap().is_paused());

    // 改埠號:重新啟動後仍暫停
    let new = free_port();
    p.edit(|f| f.port = new.to_string().into());
    p.apply();
    let s = p.wait_status(|s| matches!(s, GatewayStatus::Paused { addr } if addr.port() == new));
    assert!(matches!(s, GatewayStatus::Paused { .. }));
    p.click("恢復閘道");
    p.wait_status(|s| matches!(s, GatewayStatus::Running { addr } if addr.port() == new));
    assert!(!p.api().get_gateway_paused());
}

/// `--port` 覆寫:`desktop.json` 記的是別的埠。暫停中把埠號改成實際執行的埠,不應試綁(會被自己占用)也不重新啟動。
#[test]
fn while_paused_the_running_port_still_counts_as_in_use() {
    let (port, other) = (free_port(), free_port());
    let mut s = setup("pause-override").desktop_json(&format!(r#"{{"port": {other}}}"#));
    s.gateway_port = Some(port);
    let p = s.open();
    p.click("暫停閘道");
    p.wait_status(|s| matches!(s, GatewayStatus::Paused { .. }));
    p.edit(|f| f.port = port.to_string().into());
    p.apply();
    assert_eq!(p.api().get_message(), "已套用。");
    assert_eq!(p.prefs.borrow().values.port, port);
    assert!(p.status.recv_timeout(Duration::from_millis(500)).is_err(), "不應重新啟動");
    assert!(p.gateway.as_ref().unwrap().is_paused());
}

#[test]
fn the_low_quota_switch_is_saved_to_desktop_json() {
    let p = setup("low-quota").open();
    assert!(!p.api().get_has_gateway(), "沒有閘道時不顯示暫停");
    assert!(p.api().get_form().low_quota, "預設開啟");
    p.edit(|f| f.low_quota = false);
    p.apply();
    assert_eq!(p.api().get_message(), "已套用。");
    assert_eq!(p.json()["low_quota_notify"], false);
    assert!(!p.prefs.borrow().values.low_quota_notify);
    assert!(!p.api().get_dirty());
}

// ---------------------------------------------------------------- L4:真實執行檔(T5–T7、T10)

/// 真實的 `spillway-desktop.exe`、暫存資料目錄。產物在 `artifacts/chg-20261207-05/`。
/// 執行時會在桌面開啟視窗、檔案對話框並截圖,執行前先確認畫面空閒。登入啟動只讀不寫;token 只截確認對話框(按取消),
/// 不產生也不顯示明文。
#[cfg(windows)]
mod real_exe {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    use serde_json::Value;

    const TITLE: &str = "Spillway 溢流閘";
    /// 走訪與截圖沿用 spillway-desktop-e2e 的腳本(唯讀引用)。
    const UIA: &str = include_str!("../../spillway-desktop-e2e/src/uia.ps1");
    /// 只用 UIA 的 pattern,不移動滑鼠、不送按鍵。`dialog`:在標題為 `$Name` 的檔案對話框,把 stdin 填進
    /// AutomationId 為 `$Id` 的檔名欄(另存 1001、開啟 1148),再按 AutomationId 為 1 的按鈕。
    const ACT: &str = r##"param([string]$Action, [string]$Title, [string]$Name, [string]$Id)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$AE = [System.Windows.Automation.AutomationElement]
$S = [System.Windows.Automation.TreeScope]
function Named($n) { New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $n) }
function ById($n) { New-Object System.Windows.Automation.PropertyCondition($AE::AutomationIdProperty, $n) }
$win = $AE::RootElement.FindFirst($S::Children, (Named $Title))
if (-not $win) { throw "window not found" }
if ($Action -eq "maximize") {
  $win.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState("Maximized")
  exit 0
}
if ($Action -eq "dialog") {
  # UIA 的 ValuePattern.SetValue 對檔案對話框的檔名欄會逾時(2026-12-14 L4),改用 Win32 訊息:
  # 以控制項 id 找檔名欄(ComboBox 時用其中的 Edit),WM_SETTEXT 填入,再對對話框 PostMessage WM_COMMAND IDOK。
  Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices; using System.Text; using System.Collections.Generic;
public static class W {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr p, EnumProc f, IntPtr l);
  [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, string l);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static string Cls(IntPtr h) { var sb = new StringBuilder(128); GetClassName(h, sb, 128); return sb.ToString(); }
  public static List<IntPtr> Kids(IntPtr p) { var all = new List<IntPtr>(); EnumChildWindows(p, (h, l) => { all.Add(h); return true; }, IntPtr.Zero); return all; }
  public static IntPtr Field(IntPtr dlg, int id) {
    foreach (var h in Kids(dlg)) {
      if (GetDlgCtrlID(h) != id) continue;
      var c = Cls(h);
      if (c == "Edit") return h;
      if (c.StartsWith("ComboBox")) foreach (var k in Kids(h)) if (Cls(k) == "Edit") return k;
    }
    return IntPtr.Zero;
  }
  public static string Dump(IntPtr dlg) { var sb = new StringBuilder(); foreach (var h in Kids(dlg)) sb.Append(GetDlgCtrlID(h)).Append(':').Append(Cls(h)).Append(' '); return sb.ToString(); }
}
"@
  $value = [Console]::In.ReadToEnd()
  for ($i = 0; $i -lt 80; $i++) {
    $dlg = $AE::RootElement.FindFirst($S::Children, (Named $Name))
    if (-not $dlg) { $dlg = $win.FindFirst($S::Children, (Named $Name)) }
    if ($dlg) {
      $h = [IntPtr]$dlg.Current.NativeWindowHandle
      $edit = [W]::Field($h, [int]$Id)
      if ($edit -eq [IntPtr]::Zero) { $edit = [W]::Field($h, 1152) }
      if ($edit -ne [IntPtr]::Zero) {
        [void][W]::SendMessage($edit, 0x000C, [IntPtr]::Zero, $value)
        [void][W]::PostMessage($h, 0x0111, [IntPtr]1, [IntPtr]::Zero)
        exit 0
      }
      if ($i -eq 79) { [Console]::Error.WriteLine("controls: " + [W]::Dump($h)) }
    }
    Start-Sleep -Milliseconds 250
  }
  throw "file dialog not ready"
}
$cond = Named $Name
for ($i = 0; $i -lt 40; $i++) {
  foreach ($el in $win.FindAll($S::Descendants, $cond)) {
    $p = $null
    if ($el.Current.IsEnabled -and $el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) {
      $p.Invoke()
      exit 0
    }
  }
  Start-Sleep -Milliseconds 250
}
throw "no enabled element: $Name"
"##;

    struct Proc(Child);
    impl Drop for Proc {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn script(dir: &Path, name: &str, text: &str) -> PathBuf {
        let p = dir.join(name);
        // PowerShell 5.1 以系統字碼頁讀取沒有 BOM 的檔案
        std::fs::write(&p, format!("\u{feff}{text}")).unwrap();
        p
    }

    #[track_caller]
    fn powershell(script: &Path, args: &[&str], stdin: &str) -> String {
        let mut c = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script)
            .args(args)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = c.wait_with_output().unwrap();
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
            // PowerShell 把單一元素的陣列展開成物件
            c @ Value::Object(_) => walk_text(c, depth + 1, out),
            _ => {}
        }
    }

    /// `/v1` 的 HTTP 狀態碼(暫停時為 503)。
    fn v1_status(port: u16) -> u16 {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(s, "GET /v1/models HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").unwrap();
        let mut head = [0u8; 12];
        s.read_exact(&mut head).unwrap();
        std::str::from_utf8(&head[9..12]).unwrap().parse().unwrap()
    }

    #[test]
    #[ignore = "會在桌面開啟視窗與檔案對話框並截圖;以 --ignored 執行"]
    fn real_exe_settings_token_export_import_and_pause() {
        let scratch = Scratch(std::env::temp_dir().join(format!("spillway-settings-exe-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&scratch.0);
        let (data, out) = (scratch.0.join("data"), scratch.0.join("out"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let (uia, act) = (script(&scratch.0, "uia.ps1", UIA), script(&scratch.0, "act.ps1", ACT));
        let art = Path::new("../../../artifacts/chg-20261207-05");
        std::fs::create_dir_all(art).unwrap();
        // .NET Framework 的 Image.Save 不接受 `\\?\` 前綴
        let art = PathBuf::from(std::fs::canonicalize(art).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_owned());

        // 已產生 token,按鈕才是「重新產生…」;明文立即丟棄
        let conn = db::open(&data.join(db::DB_FILENAME)).unwrap();
        drop(token::ensure_access_token(&conn).unwrap());
        conn.execute("INSERT INTO deployments (id, model_name, kind, provider, model) VALUES ('a', 'm', 'api', 'openai', 'x')", []).unwrap();
        let hash = token::get_access_token_hash(&conn).unwrap();

        let exe = std::env::current_exe().unwrap();
        let exe = exe.ancestors().skip(1).map(|d| d.join("spillway-desktop.exe")).find(|p| p.is_file()).expect("找不到 spillway-desktop.exe");
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut app = Proc(
            Command::new(exe)
                .args(["--port", &port.to_string(), "--test-exit-on-stdin-eof"])
                .env("SPILLWAY_HOME", &data)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        wait("閘道就緒", || TcpStream::connect(("127.0.0.1", port)).is_ok());

        let mut log = String::new();
        let mut walk = |step: &str| {
            let tree: Value = serde_json::from_str(&powershell(&uia, &["walk", TITLE], "")).unwrap();
            let mut text = String::new();
            walk_text(&tree, 0, &mut text);
            log.push_str(&format!("== {step}\n{text}"));
            // 每一步都寫出:中途失敗時仍有紀錄可查
            std::fs::write(art.join("uia-walk.txt"), &log).unwrap();
            text
        };
        let shot = |name: &str| {
            let p = art.join(name);
            powershell(&uia, &["shot", TITLE, p.to_str().unwrap()], "");
            assert!(std::fs::metadata(&p).unwrap().len() > 1000, "{name} 太小");
        };
        let press = |name: &str| drop(powershell(&act, &["press", TITLE, name], ""));
        let dialog = |title: &str, id: &str, file: &Path| drop(powershell(&act, &["dialog", TITLE, title, id], file.to_str().unwrap()));

        // T5:設定頁(只檢視,不套用登入啟動)
        powershell(&act, &["maximize", TITLE, ""], "");
        press("設定");
        wait("設定頁", || {
            let t = walk("設定頁");
            t.contains("\"成員額度偏低時通知\"") && t.contains("\"暫停閘道\"")
        });
        shot("settings.png");

        // T6:只截確認對話框,按取消;token 不變
        press("重新產生…");
        wait("確認對話框", || walk("確認重新產生").contains("\"確定重新產生\""));
        shot("token-confirm.png");
        press("取消重新產生");
        wait("關閉對話框", || !walk("取消後").contains("\"確定重新產生\""));
        assert_eq!(token::get_access_token_hash(&conn).unwrap(), hash, "取消不應改變 token");

        // T10:暫停與恢復各一次
        assert_ne!(v1_status(port), 503);
        press("暫停閘道");
        wait("暫停生效", || v1_status(port) == 503);
        wait("狀態顯示暫停", || walk("暫停").contains("\"恢復閘道\""));
        shot("paused.png");
        press("恢復閘道");
        wait("恢復", || v1_status(port) != 503);
        walk("恢復");

        // T7 匯出:經真實的另存新檔對話框
        let exported = out.join("l4-export.yaml");
        press("匯出設定…");
        dialog("匯出設定", "1001", &exported);
        wait("匯出檔", || exported.is_file());
        wait("匯出完成", || walk("匯出後").contains("已匯出到"));
        assert_eq!(std::fs::read_to_string(&exported).unwrap(), settings::export(&conn).unwrap());

        // T7 匯入:預覽並截圖,取消後資料不變
        let incoming = out.join("l4-import.yaml");
        std::fs::write(&incoming, "version: 1\ndeployments:\n  - {id: l4-new, model_name: m, kind: api, provider: openai, model: x}\n").unwrap();
        press("匯入設定…");
        press("瀏覽…");
        dialog("匯入設定", "1148", &incoming);
        wait("選好檔案", || walk("選檔後").contains("l4-import.yaml"));
        press("預覽匯入");
        wait("預覽", || walk("預覽").contains("\"新增\""));
        shot("import-preview.png");
        press("取消匯入");
        let ids: i64 = conn.query_row("SELECT COUNT(*) FROM deployments", [], |r| r.get(0)).unwrap();
        assert_eq!(ids, 1, "預覽與取消不寫入");

        drop(app.0.stdin.take());
        let mut code = None;
        wait("程式結束", || {
            code = app.0.try_wait().unwrap();
            code.is_some()
        });
        assert_eq!(code.unwrap().code(), Some(0));
    }
}
