//! CHG-20261207-03 T5 L1/L2:D-4 MCP 設定分頁(Slint 測試後端,依無障礙名稱操作)。
//! 系統對話框以假物件代替;資料庫與專案資料夾都是暫存的,不碰真實的專案或用戶端設定檔。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, LogicalSize, Model};
use spillway_core::db;
use spillway_core::store::mcp::{StdioCommand, catalog};
use spillway_desktop::data::{DataService, Domain};
use spillway_desktop::dialogs::{DialogError, DialogResult};
use spillway_desktop::pages::mcp::{Job, McpController, McpDialogs, Picked, RefCategory, reference};
use spillway_desktop::pages::{PageContext, PageController};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::view::GatewayStatus;
use spillway_desktop::{MainWindow, McpApi, McpReferenceApi, McpReferenceWindow, ViewState, wire_full};

slint::slint! {
    #[edition = "1.19"]
    // 讀剪貼簿用:測試後端沒有直接讀取的介面,貼到輸入框再讀
    export component PasteBin inherits Window {
        out property <string> text <=> ti.text;
        public function paste() { ti.paste(); }
        ti := TextInput { single-line: false; }
    }
}

type Jobs = Rc<RefCell<VecDeque<Job>>>;

/// 依序回覆的假對話框。和正式的一樣不在呼叫當下同步回覆:結果排進背景工作。
#[derive(Default)]
struct FakeDialogs {
    folders: RefCell<VecDeque<DialogResult>>,
    saves: RefCell<VecDeque<DialogResult>>,
    asked: RefCell<Vec<String>>,
    jobs: Jobs,
}

impl FakeDialogs {
    fn reply(&self, r: Option<DialogResult>, done: Picked) {
        let r = r.unwrap_or(Ok(None));
        self.jobs.borrow_mut().push_back(Box::new(move || Box::new(move || done(r))));
    }
}

impl McpDialogs for FakeDialogs {
    fn pick_folder(&self, initial: Option<&Path>, done: Picked) {
        self.asked.borrow_mut().push(format!("folder {}", initial.is_some()));
        self.reply(self.folders.borrow_mut().pop_front(), done);
    }
    fn save_file(&self, default_name: &str, done: Picked) {
        self.asked.borrow_mut().push(format!("save {default_name}"));
        self.reply(self.saves.borrow_mut().pop_front(), done);
    }
}

struct Fx {
    ui: MainWindow,
    dir: PathBuf,
    dialogs: Rc<FakeDialogs>,
    data: DataService,
    ctl: Rc<McpController>,
    /// 資料服務要送回 GUI 執行緒的工作。
    inbox: Receiver<Box<dyn FnOnce() + Send>>,
    /// 尚未執行的背景工作;`settle` 才會執行。
    jobs: Jobs,
}

impl Fx {
    fn new(tag: &str, seed: &str) -> Fx {
        i_slint_backend_testing::init_no_event_loop();
        let dir = std::env::temp_dir().join(format!("spillway-desktop-mcp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("project")).unwrap();
        db::open(&dir.join(db::DB_FILENAME)).unwrap().execute_batch(seed).unwrap();
        let (tx, inbox) = mpsc::channel();
        let tx = Mutex::new(tx);
        let data = DataService::start(
            &dir.join(db::DB_FILENAME),
            Arc::new(move |job| {
                let _ = tx.lock().unwrap().send(job);
            }),
        )
        .unwrap();
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1040.0, 900.0));
        let dialogs = Rc::new(FakeDialogs::default());
        let jobs = dialogs.jobs.clone();
        let q = jobs.clone();
        let stdio = StdioCommand { command: r"C:\Spillway\spillway-rs.exe".into(), args_prefix: vec![] };
        let ctl = Rc::new(McpController::with_parts(dialogs.clone(), Rc::new(move |j| q.borrow_mut().push_back(j)), stdio));
        let mut prefs = SettingsFile::load(&dir);
        prefs.values.last_page = "mcp".into();
        prefs.values.port = 9100;
        let ctx = PageContext {
            data: Some(data.clone()),
            data_dir: dir.clone(),
            prefs: Rc::new(RefCell::new(prefs)),
            gateway: None,
            tray: None,
        };
        wire_full(&ui, ctx, vec![ctl.clone() as Rc<dyn PageController>]);
        ui.show().unwrap();
        let fx = Fx { ui, dir, dialogs, data, ctl, inbox, jobs };
        fx.settle();
        fx
    }

    /// 執行完所有資料庫查詢與背景工作。資料服務依序處理,所以送一個空查詢當作標記:標記回來時,先前的工作都已送回;
    /// 標記之前若還處理了別的工作(可能又送出新的查詢),就再等一輪。
    fn settle(&self) {
        loop {
            let mark = Arc::new(AtomicBool::new(false));
            let m = mark.clone();
            self.data.query(|_| Ok(()), move |_| m.store(true, Ordering::SeqCst));
            let mut steps = 0;
            while !mark.load(Ordering::SeqCst) {
                self.inbox.recv_timeout(Duration::from_secs(30)).expect("資料服務沒有回應")();
                steps += 1;
            }
            while let Some(j) = self.next_job() {
                j()();
                steps += 1;
            }
            if steps <= 1 {
                return;
            }
        }
    }

    fn next_job(&self) -> Option<Job> {
        self.jobs.borrow_mut().pop_front()
    }

    fn api(&self) -> McpApi<'_> {
        self.ui.global::<McpApi>()
    }
    fn project(&self) -> PathBuf {
        self.dir.join("project")
    }
    fn find(&self, role: AccessibleRole, label: &str) -> Option<ElementHandle> {
        ElementHandle::find_by_accessible_label(&self.ui, label).find(|e| e.accessible_role() == Some(role))
    }
    fn button(&self, label: &str) -> ElementHandle {
        self.find(AccessibleRole::Button, label).unwrap_or_else(|| panic!("找不到按鈕「{label}」"))
    }
    fn click(&self, label: &str) {
        self.button(label).invoke_accessible_default_action();
        self.settle();
    }
    fn tab(&self, label: &str) {
        self.find(AccessibleRole::Tab, label).unwrap().mock_single_click(PointerEventButton::Left);
        self.settle();
    }
    fn variant(&self, label: &str) {
        self.find(AccessibleRole::RadioButton, label).unwrap().mock_single_click(PointerEventButton::Left);
        self.settle();
    }
    fn group(&self, name: &str) {
        let i = self.api().get_groups().iter().position(|g| g == name).unwrap();
        self.api().invoke_group_selected(i as i32);
        self.settle();
    }
    fn files(&self) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(self.project()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }
    fn mcp_json(&self) -> String {
        std::fs::read_to_string(self.project().join(".mcp.json")).unwrap()
    }
    /// 開啟寫入對話框並選專案資料夾。
    fn open_write(&self) {
        self.dialogs.folders.borrow_mut().push_back(Ok(Some(self.project())));
        self.click("寫入專案資料夾…");
        assert!(self.api().get_dialog_open());
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        self.data.shutdown();
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

const SEED: &str = r#"INSERT INTO groups (name, selector) VALUES ('coding', '{}'), ('research', '{}');
    INSERT INTO routes (name, target, mode) VALUES ('review', '{"group": "coding"}', 'task');"#;

#[test]
fn group_tool_and_variant_change_the_content() {
    let fx = Fx::new("select", SEED);
    let groups: Vec<String> = fx.api().get_groups().iter().map(Into::into).collect();
    assert_eq!(groups, ["all", "coding", "research"]);
    assert!(fx.api().get_content().contains("http://127.0.0.1:9100/mcp/all"), "閘道未執行:用 desktop.json 的埠");
    fx.group("coding");
    assert!(fx.api().get_content().contains("\"spillway-coding\""));
    fx.variant("claude mcp add 命令");
    assert!(fx.api().get_content().starts_with("claude mcp add --transport http spillway-coding "));
    fx.tab("Codex");
    assert!(fx.api().get_content().starts_with("[mcp_servers.spillway-coding]"), "換工具後回到第一種放置方式");
    fx.tab("通用 stdio");
    assert!(fx.api().get_content().contains(r"C:\\Spillway\\spillway-rs.exe"));
}

#[test]
fn running_gateway_port_is_used() {
    let fx = Fx::new("port", SEED);
    let running = GatewayStatus::Running { addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9555) };
    fx.ctl.on_gateway_status(&fx.ui, &running);
    assert!(fx.api().get_content().contains("http://127.0.0.1:9555/mcp/all"));
    fx.ctl.on_gateway_status(&fx.ui, &GatewayStatus::Stopped);
    assert!(fx.api().get_content().contains("http://127.0.0.1:9100/mcp/all"));
}

#[test]
fn paused_gateway_port_is_still_the_one_in_use() {
    // CHG-20261216-01 決策 6:暫停時仍監聽同一個位址,不得退回 desktop.json 的埠號
    let fx = Fx::new("paused", SEED);
    let paused = GatewayStatus::Paused { addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9555) };
    fx.ctl.on_gateway_status(&fx.ui, &paused);
    assert!(fx.api().get_content().contains("http://127.0.0.1:9555/mcp/all"));
}

#[test]
fn deleted_group_falls_back_to_all() {
    let fx = Fx::new("deleted", SEED);
    fx.group("research");
    fx.data.write(Domain::Routes, |t| Ok(t.execute("DELETE FROM groups WHERE name = 'research'", [])?), |_| {});
    fx.settle();
    assert_eq!(fx.api().get_groups().iter().collect::<Vec<_>>(), ["all", "coding"]);
    assert_eq!(fx.api().get_group_index(), 0);
    assert!(fx.api().get_content().contains("\"spillway-all\""));
}

#[test]
fn copy_puts_the_whole_content_on_the_clipboard() {
    let fx = Fx::new("copy", SEED);
    fx.click("複製設定內容");
    let bin = PasteBin::new().unwrap();
    bin.invoke_paste();
    assert_eq!(bin.get_text(), fx.api().get_content());
    assert!(fx.find(AccessibleRole::Button, "已複製").is_some());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1600));
    assert!(fx.find(AccessibleRole::Button, "複製設定內容").is_some());
}

#[test]
fn only_project_files_can_be_written_and_only_files_can_be_saved() {
    let fx = Fx::new("enabled", SEED);
    let state = || (fx.button("寫入專案資料夾…").accessible_enabled(), fx.button("另存新檔…").accessible_enabled());
    assert_eq!(state(), (Some(true), Some(true)));
    fx.variant("claude mcp add 命令");
    assert_eq!(state(), (Some(false), Some(false)));
    fx.tab("Codex");
    assert_eq!(state(), (Some(false), Some(true)), "使用者家目錄的設定不寫入");
    fx.tab("Cursor");
    fx.variant("專案 .cursor/mcp.json");
    assert_eq!(state(), (Some(true), Some(true)));
}

#[test]
fn page_says_that_the_gateway_has_no_mcp_endpoint_yet() {
    let fx = Fx::new("notice", SEED);
    let notes: Vec<_> = fx.api().get_notes().iter().collect();
    assert!(notes.iter().any(|n| n.warn && n.text.contains("尚未提供 MCP 端點")));
    assert!(notes.iter().any(|n| n.text.contains("SPILLWAY_TOKEN")));
    assert_eq!(fx.api().get_connection_text(), "此版閘道尚未提供 MCP 端點,無法取得連線狀態");
    fx.variant("claude mcp add 命令");
    assert!(fx.api().get_notes().iter().any(|n| n.text.contains("cmd.exe")));
    fx.tab("Gemini CLI");
    assert!(fx.api().get_notes().iter().all(|n| !n.text.contains("variants[")), "畫面不出現 API 欄位名");
}

#[test]
fn nothing_is_written_until_confirmed() {
    let fx = Fx::new("cancel", SEED);
    std::fs::write(fx.project().join(".mcp.json"), "{\n  \"mcpServers\": {\n    \"github\": {}\n  }\n}\n").unwrap();
    let before = fx.mcp_json();
    fx.open_write();
    assert_eq!(*fx.dialogs.asked.borrow_mut(), ["folder false"]);
    assert!(fx.api().get_diff_title().contains(".mcp.json") && fx.api().get_diff_title().contains("+"));
    assert!(fx.api().get_diff().iter().any(|l| l.text.contains("\"spillway-all\"")));
    fx.click("取消");
    assert!(!fx.api().get_dialog_open());
    assert_eq!((fx.mcp_json(), fx.files()), (before, vec![".mcp.json".to_owned()]));
}

#[test]
fn confirm_merges_backs_up_and_then_reports_up_to_date() {
    let fx = Fx::new("confirm", SEED);
    let before = "{\n  \"mcpServers\": {\n    \"github\": {}\n  }\n}\n";
    std::fs::write(fx.project().join(".mcp.json"), before).unwrap();
    fx.group("coding");
    fx.open_write();
    fx.click("寫入");
    assert!(!fx.api().get_dialog_open() && !fx.api().get_message_error());
    assert!(fx.api().get_message().contains("已寫入") && fx.api().get_message().contains(".mcp.json.bak"));
    assert!(fx.mcp_json().contains("\"github\": {},\n    \"spillway-coding\": {"));
    assert_eq!(std::fs::read_to_string(fx.project().join(".mcp.json.bak")).unwrap(), before);

    // 第二次:記得資料夾,不再詢問;內容相同,不能寫入
    fx.click("寫入專案資料夾…");
    assert_eq!(fx.dialogs.asked.borrow_mut().len(), 1);
    assert_eq!(fx.button("寫入").accessible_enabled(), Some(false));
    assert!(fx.api().get_dialog_notice().contains("已是最新"));
}

#[test]
fn backup_can_be_turned_off() {
    let fx = Fx::new("nobackup", SEED);
    std::fs::write(fx.project().join(".mcp.json"), "{}").unwrap();
    fx.open_write();
    let label = "寫入前先備份為 .mcp.json.bak";
    fx.find(AccessibleRole::Checkbox, label).unwrap().invoke_accessible_default_action();
    fx.click("寫入");
    assert_eq!(fx.files(), [".mcp.json"]);
}

#[test]
fn broken_file_shows_the_reason_and_cannot_be_written() {
    let fx = Fx::new("broken", SEED);
    std::fs::write(fx.project().join(".mcp.json"), "{ // sk-test-0000\n}").unwrap();
    fx.open_write();
    assert!(fx.api().get_dialog_error().contains("不是標準 JSON"));
    assert!(!fx.api().get_dialog_error().contains("sk-test"));
    assert_eq!(fx.button("寫入").accessible_enabled(), Some(false));
    assert_eq!(fx.api().get_diff().row_count(), 0);
}

#[test]
fn file_changed_after_preview_needs_a_second_confirmation() {
    let fx = Fx::new("changed", SEED);
    std::fs::write(fx.project().join(".mcp.json"), "{}").unwrap();
    fx.open_write();
    std::fs::write(fx.project().join(".mcp.json"), "{\n  \"later\": 1\n}").unwrap();
    fx.click("寫入");
    assert!(fx.api().get_dialog_open() && fx.api().get_dialog_notice().contains("預覽後被改過"));
    assert_eq!(fx.mcp_json(), "{\n  \"later\": 1\n}");
    assert!(fx.api().get_diff().iter().any(|l| l.text.contains("later")), "顯示的是新的差異");
    fx.click("寫入");
    assert!(fx.mcp_json().contains("later") && fx.mcp_json().contains("spillway-all"));
}

/// 預覽後專案資料夾消失:拒絕寫入,原因只顯示一次。
#[test]
fn folder_removed_after_preview_is_reported_once() {
    let fx = Fx::new("removed", SEED);
    fx.open_write();
    std::fs::remove_dir(fx.project()).unwrap();
    fx.click("寫入");
    assert!(fx.api().get_dialog_error().contains("資料夾不存在"));
    assert_eq!(fx.api().get_dialog_notice(), "");
    assert!(!fx.project().exists());
    assert_eq!(fx.button("寫入").accessible_enabled(), Some(false));
}

/// 預覽還沒回來就換了資料夾:先回來的舊結果不得蓋掉新的,也不得被寫入。
#[test]
fn late_preview_of_another_folder_is_dropped() {
    let fx = Fx::new("late", SEED);
    fx.open_write();
    let other = fx.dir.join("other");
    std::fs::create_dir(&other).unwrap();
    fx.ctl.choose_folder(&fx.ui, fx.project());
    fx.ctl.choose_folder(&fx.ui, other.clone());
    let (old, new) = {
        let mut q = fx.jobs.borrow_mut();
        (q.pop_front().unwrap(), q.pop_front().unwrap())
    };
    new()();
    old()();
    fx.click("寫入");
    assert!(other.join(".mcp.json").exists());
    assert!(fx.files().is_empty());
}

#[test]
fn save_as_writes_the_content_and_cancel_does_nothing() {
    let fx = Fx::new("save", SEED);
    fx.tab("Codex");
    fx.dialogs.saves.borrow_mut().extend([Ok(None), Ok(Some(fx.project().join("config.toml")))]);
    fx.click("另存新檔…");
    assert!(fx.files().is_empty() && fx.api().get_message().is_empty());
    fx.click("另存新檔…");
    assert_eq!(*fx.dialogs.asked.borrow_mut(), ["save config.toml", "save config.toml"]);
    let saved = std::fs::read_to_string(fx.project().join("config.toml")).unwrap();
    assert_eq!(saved, format!("{}\n", fx.api().get_content()));
    assert!(fx.api().get_message().contains("已儲存"));
}

#[test]
fn without_a_database_the_page_shows_an_error_state() {
    let fx = Fx::new("closed", SEED);
    fx.data.shutdown();
    fx.ctl.on_shown(&fx.ui);
    fx.settle();
    assert_eq!(fx.api().get_state(), ViewState::Error);
}

// ---------------------------------------------------------------- T6 L1:介面參考的檢視模型

fn reference_of(tag: &str, group: &str) -> Vec<RefCategory> {
    let dir = std::env::temp_dir().join(format!("spillway-desktop-mcp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join(db::DB_FILENAME)).unwrap();
    conn.execute_batch(SEED).unwrap();
    let out = reference(&catalog(&conn, group, 9100, "spillway-rs").unwrap());
    drop(conn);
    std::fs::remove_dir_all(&dir).ok();
    out
}

#[test]
fn reference_lists_the_four_categories() {
    let r = reference_of("ref", "coding");
    let index: Vec<(&str, Vec<&str>)> =
        r.iter().map(|c| (c.title, c.items.iter().map(|i| i.name.as_str()).collect())).collect();
    assert_eq!(
        index,
        [
            ("連線", vec!["端點 URL 與傳輸", "驗證(Bearer token)", "stdio 橋接"]),
            ("工具", vec!["ask", "list_routes", "quota_status"]),
            ("通知", vec!["notifications/tools/list_changed"]),
            ("錯誤碼", vec!["HTTP", "工具", "傳輸層"]),
        ]
    );
    let text: String = r.iter().flat_map(|c| &c.items).map(|i| i.text.as_str()).collect::<Vec<_>>().join("\n");
    assert!(!text.contains("/api/") && !text.contains("/v1"), "只列 MCP 介面(AC-22)");
    for want in ["http://127.0.0.1:9100/mcp/coding", "${SPILLWAY_TOKEN}", "mcp-stdio --group coding --port 9100", "no_candidate", "host_not_allowed", "Session not found"] {
        assert!(text.contains(want), "缺少 {want}");
    }
}

#[test]
fn reference_ask_lists_the_routes_of_the_group() {
    let ask = |g: &str, tag: &str| reference_of(tag, g)[1].items[0].text.clone();
    assert!(ask("coding", "ref-a").contains("\"review\"") && ask("coding", "ref-b").contains("inputSchema"));
    assert!(!ask("research", "ref-c").contains("\"review\""));
}

/// 錯誤碼列在工具頁(同 mockup);`ask` 以外的工具不會呼叫成員,只會回參數錯誤與內部錯誤。
#[test]
fn reference_lists_the_error_codes_of_each_tool() {
    let tools = reference_of("ref-err", "coding").remove(1).items;
    let codes = |i: usize| {
        let (_, errors) = tools[i].text.split_once("可能的錯誤碼\n").expect("缺少錯誤碼");
        errors.lines().filter(|l| !l.starts_with(' ') && !l.is_empty()).map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(codes(0), ["route_not_found", "no_candidate", "shutting_down", "internal_error", "validation_error"]);
    assert_eq!(codes(1), ["internal_error", "validation_error"]);
    assert_eq!(codes(2), codes(1));
}

/// 連續切換群組時,前一個群組的結果晚到不可蓋掉目前的選擇。
#[test]
fn late_reference_of_another_group_is_dropped() {
    let fx = Fx::new("reflate", SEED);
    let w = open_reference(&fx);
    let api = w.global::<McpReferenceApi>();
    api.invoke_group_selected(1);
    api.invoke_group_selected(2);
    fx.inbox.recv_timeout(Duration::from_secs(30)).unwrap()();
    fx.ctl.on_gateway_status(&fx.ui, &GatewayStatus::Running { addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9555) });
    fx.settle();
    assert_eq!(api.get_group_index(), 2);
    assert!(api.get_content().contains("http://127.0.0.1:9555/mcp/research"));
}

/// 對話框開著時閘道換了埠:舊的預覽作廢,寫入的必須是新的內容。
#[test]
fn port_change_while_the_dialog_is_open_needs_a_new_preview() {
    let fx = Fx::new("replan", SEED);
    fx.open_write();
    let running = GatewayStatus::Running { addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9555) };
    fx.ctl.on_gateway_status(&fx.ui, &running);
    assert_eq!(fx.button("寫入").accessible_enabled(), Some(false), "新的預覽回來之前不能寫入");
    fx.settle();
    assert!(fx.api().get_dialog_notice().contains("已更新"));
    fx.click("寫入");
    assert!(fx.mcp_json().contains("http://127.0.0.1:9555/mcp/all"));
}

#[test]
fn without_a_data_service_the_page_is_empty() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = std::env::temp_dir().join(format!("spillway-desktop-mcp-nodata-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut prefs = SettingsFile::load(&dir);
    prefs.values.last_page = "mcp".into();
    let prefs = Rc::new(RefCell::new(prefs));
    let ui = MainWindow::new().unwrap();
    let ctx = PageContext { data: None, data_dir: dir.clone(), prefs, gateway: None, tray: None };
    wire_full(&ui, ctx, vec![Rc::new(McpController::default())]);
    assert_eq!(ui.global::<McpApi>().get_state(), ViewState::Empty);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn dialog_failures_are_shown_and_the_buttons_work_again() {
    let fx = Fx::new("dialogfail", SEED);
    fx.dialogs.saves.borrow_mut().push_back(Err(DialogError::Busy));
    fx.click("另存新檔…");
    assert!(fx.api().get_message_error() && fx.api().get_message().contains("已有對話框開啟"));
    fx.dialogs.folders.borrow_mut().push_back(Err(DialogError::Failed("選取的路徑過長".into())));
    fx.click("寫入專案資料夾…");
    assert!(fx.api().get_message().contains("選取的路徑過長") && !fx.api().get_dialog_open());
    fx.open_write();
}

// ---------------------------------------------------------------- T6 L2:介面參考視窗

fn open_reference(fx: &Fx) -> McpReferenceWindow {
    fx.click("MCP 介面參考");
    fx.ctl.reference_window().expect("視窗沒有開啟")
}

fn rows(w: &McpReferenceWindow) -> Vec<String> {
    let mark = |r: &spillway_desktop::McpReferenceRow| match (r.header, r.expanded, r.selected) {
        (true, true, _) => "▾",
        (true, false, _) => "▸",
        (_, _, true) => ">",
        _ => "-",
    };
    w.global::<McpReferenceApi>().get_rows().iter().map(|r| format!("{} {}", mark(&r), r.text)).collect()
}

fn press(w: &McpReferenceWindow, label: &str) {
    let e = ElementHandle::find_by_accessible_label(w, label).next().unwrap_or_else(|| panic!("找不到「{label}」"));
    e.invoke_accessible_default_action();
}

#[test]
fn reference_index_folds_and_selects() {
    let fx = Fx::new("refwin", SEED);
    fx.group("coding");
    let w = open_reference(&fx);
    let api = w.global::<McpReferenceApi>();
    assert!(w.window().is_visible());
    assert_eq!(api.get_groups().row_data(api.get_group_index() as usize).unwrap(), "coding", "沿用主畫面的群組");
    assert_eq!(
        rows(&w),
        ["▾ 連線", "> 端點 URL 與傳輸", "- 驗證(Bearer token)", "- stdio 橋接", "▾ 工具", "- ask", "- list_routes",
         "- quota_status", "▸ 通知", "▸ 錯誤碼"]
    );
    press(&w, "連線");
    assert_eq!(rows(&w)[..2], ["▸ 連線", "▾ 工具"]);
    press(&w, "ask");
    assert_eq!(api.get_breadcrumb(), "工具 › ask");
    assert!(api.get_content().contains("\"review\""));
    press(&w, "錯誤碼");
    press(&w, "HTTP");
    assert!(api.get_content().contains("host_not_allowed"));
}

#[test]
fn reference_follows_group_port_and_route_changes() {
    let fx = Fx::new("reffollow", SEED);
    let w = open_reference(&fx);
    let api = w.global::<McpReferenceApi>();
    assert!(api.get_content().contains("http://127.0.0.1:9100/mcp/all"));
    fx.ctl.on_gateway_status(&fx.ui, &GatewayStatus::Running { addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9555) });
    fx.settle();
    assert!(api.get_content().contains("http://127.0.0.1:9555/mcp/all"));
    press(&w, "ask");
    assert!(api.get_content().contains("\"review\""));
    api.invoke_group_selected(2);
    fx.settle();
    assert_eq!(api.get_breadcrumb(), "工具 › ask", "換群組後保留選取的項目");
    assert!(!api.get_content().contains("\"review\""), "research 沒有 route");
    fx.data.write(Domain::Routes, |t| Ok(t.execute("DELETE FROM groups WHERE name = 'research'", [])?), |_| {});
    fx.settle();
    assert_eq!((api.get_groups().row_count(), api.get_group_index()), (2, 0), "群組被刪除時退回 all");
    assert!(api.get_content().contains("\"review\""));
}

#[test]
fn reference_opens_once_and_copies_and_closes() {
    let fx = Fx::new("refonce", SEED);
    let w = open_reference(&fx);
    press(&w, "ask");
    let again = open_reference(&fx);
    assert_eq!(again.global::<McpReferenceApi>().get_breadcrumb(), "工具 › ask", "同一個視窗");
    press(&w, "複製");
    let bin = PasteBin::new().unwrap();
    bin.invoke_paste();
    assert_eq!(bin.get_text(), w.global::<McpReferenceApi>().get_content());
    press(&w, "關閉");
    assert!(!w.window().is_visible());
    assert!(open_reference(&fx).window().is_visible());
}
