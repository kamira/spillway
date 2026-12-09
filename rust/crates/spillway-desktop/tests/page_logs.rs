//! CHG-20261207-06 T4、T5:日誌頁(D-8)。第 2 層以 Slint 測試後端無頭操作,日誌檔放暫存目錄;背景執行緒的結果先進通道,
//! 由測試決定何時在 GUI 執行緒執行。第 4 層 `real_exe_logs_page` 啟動真實執行檔(`--ignored`,會操作真實畫面)。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, mock_elapsed_time};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalSize, Model, SharedString};
use spillway_core::store::logs::{LogEvent, LogPolicy, LogWriter, SkipReason, logs_dir};
use spillway_desktop::dialogs::{DialogError, DialogResult};
use spillway_desktop::pages::logs::LogsController;
use spillway_desktop::pages::{PageContext, PageController, PageId};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::{LogsApi, MainWindow, ViewState, wire_full};

type Job = Box<dyn FnOnce() + Send>;
type Done = Box<dyn FnOnce(DialogResult) + Send>;

/// 記錄跳到帳本頁的篩選。
struct LedgerSpy(Rc<RefCell<Vec<String>>>);
impl PageController for LedgerSpy {
    fn id(&self) -> PageId {
        PageId::Ledger
    }
    fn on_navigate(&self, _ui: &MainWindow, filter: &str) {
        self.0.borrow_mut().push(filter.to_owned());
    }
}

struct Rig {
    ui: MainWindow,
    dir: PathBuf,
    jobs: mpsc::Receiver<Job>,
    opened: Arc<Mutex<Vec<PathBuf>>>,
    /// 開著的存檔對話框:預設檔名與回呼。
    saving: Rc<RefCell<Option<(String, Done)>>>,
    ledger: Rc<RefCell<Vec<String>>>,
    prefs: Rc<RefCell<SettingsFile>>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-page-logs-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

impl Rig {
    /// 主視窗停在日誌頁;`desktop.json` 可先放設定。
    fn new(dir: PathBuf, extra: &str) -> Rig {
        i_slint_backend_testing::init_no_event_loop();
        std::fs::write(dir.join("desktop.json"), format!("{{\"last_page\": \"logs\"{extra}}}")).unwrap();
        let (tx, jobs) = mpsc::channel::<Job>();
        let tx = Mutex::new(tx);
        let opened: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
        let o = opened.clone();
        let saving = Rc::new(RefCell::new(None));
        let s = saving.clone();
        let logs = LogsController::with(
            Arc::new(move |job| drop(tx.lock().unwrap().send(job))),
            Arc::new(move |p: &Path| {
                o.lock().unwrap().push(p.to_path_buf());
                Ok(())
            }),
            Rc::new(move |name, done| {
                assert!(s.borrow().is_none(), "同時開兩個對話框");
                *s.borrow_mut() = Some((name.to_owned(), done));
            }),
        );
        let ledger = Rc::new(RefCell::new(Vec::new()));
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1100.0, 760.0));
        let prefs = Rc::new(RefCell::new(SettingsFile::load(&dir)));
        let ctx = PageContext { data: None, data_dir: dir.clone(), prefs: prefs.clone(), gateway: None, tray: None };
        ui.show().unwrap();
        wire_full(&ui, ctx, vec![Rc::new(LedgerSpy(ledger.clone())), Rc::new(logs)]);
        Rig { ui, dir, jobs, opened, saving, ledger, prefs }
    }

    fn api(&self) -> LogsApi<'_> {
        self.ui.global::<LogsApi>()
    }

    /// 執行背景送回的結果,直到條件成立。
    fn until(&self, what: &str, ok: impl Fn(&Rig) -> bool) {
        for _ in 0..200 {
            while let Ok(job) = self.jobs.try_recv() {
                job();
            }
            if ok(self) {
                return;
            }
            if let Ok(job) = self.jobs.recv_timeout(Duration::from_millis(50)) {
                job();
            }
        }
        panic!("等不到:{what};目前 {:?} {:?}", self.messages(), self.api().get_state());
    }

    /// 等背景執行緒把目前的工作都做完(一段時間沒有新結果)。
    fn settle(&self) {
        while let Ok(job) = self.jobs.recv_timeout(Duration::from_millis(300)) {
            job();
        }
    }

    /// 回答開著的存檔對話框,回傳它的預設檔名。
    fn answer(&self, result: DialogResult) -> String {
        let (name, done) = self.saving.borrow_mut().take().expect("沒有開啟對話框");
        done(result);
        name
    }

    fn messages(&self) -> Vec<String> {
        self.api().get_rows().iter().map(|r| r.message.to_string()).collect()
    }

    fn until_messages(&self, want: &[&str]) {
        self.until(&format!("{want:?}"), |r| r.messages() == want);
    }

    fn find(&self, label: &str) -> ElementHandle {
        self.all(label).into_iter().next().unwrap_or_else(|| panic!("找不到無障礙名稱「{label}」"))
    }

    /// 頁面內容(側欄同名項目不算)。
    fn all(&self, label: &str) -> Vec<ElementHandle> {
        ElementHandle::find_by_accessible_label(&self.ui, label).filter(|e| e.absolute_position().x >= 50.0).collect()
    }

    fn click(&self, label: &str) {
        self.find(label).mock_single_click(PointerEventButton::Left);
    }

    fn key(&self, k: impl Into<SharedString>) {
        let text = k.into();
        self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.ui.window().dispatch_event(WindowEvent::KeyReleased { text });
    }
}

fn writer(dir: &Path) -> (LogWriter, Arc<AtomicI64>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let clock = Arc::new(AtomicI64::new(now));
    let c = clock.clone();
    (LogWriter::open_with_clock(dir, LogPolicy::default(), Box::new(move || c.load(Ordering::SeqCst))).unwrap(), clock)
}

fn cli(member: &str, exit_code: i32, ledger_id: i64) -> LogEvent {
    LogEvent::CliExited { member: member.into(), exit_code: Some(exit_code), duration_ms: 1500, timed_out: exit_code == 9, ledger_id: Some(ledger_id) }
}

fn group(g: &str) -> LogEvent {
    LogEvent::McpSessionClosed { group: g.into() }
}

const GROUP_A: &str = "session 關閉:a";
const GROUP_B: &str = "session 關閉:b";
const CLI_OK: &str = "codex 子行程結束碼 0,耗時 1.5 秒";
const CLI_BAD: &str = "codex 子行程結束碼 1,耗時 1.5 秒";
const CLI_TIMEOUT: &str = "codex 子行程逾時 1.5 秒,已終止";

/// 由舊到新:a(資訊、MCP)、結束碼 0(#1)、結束碼 1(#2)、逾時(#2)。
fn seeded(tag: &str) -> (Rig, LogWriter) {
    let dir = home(tag);
    let (w, _) = writer(&dir);
    for e in [group("a"), cli("codex", 0, 1), cli("codex", 1, 2), cli("codex", 9, 2)] {
        w.write(&e, &[]).unwrap();
    }
    let r = Rig::new(dir, "");
    r.until_messages(&[CLI_TIMEOUT, CLI_BAD, CLI_OK, GROUP_A]);
    (r, w)
}

// ── T4:畫面 ─────────────────────────────────────────────

#[test]
fn page_shows_rows_links_and_details() {
    let (r, _w) = seeded("rows");
    for label in ["日誌工具列", "重新整理", "跟隨最新", "開啟日誌資料夾", "等級", "元件", "搜尋", "日誌清單", "事件細節"] {
        assert!(!r.all(label).is_empty(), "「{label}」沒有無障礙名稱");
    }
    let items: Vec<ElementHandle> = ElementHandle::find_by_element_type_name(&r.ui, "Rectangle")
        .filter(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
        .collect();
    assert_eq!(items.len(), 4);
    let label = items[0].accessible_label().unwrap();
    assert!(label.contains("錯誤") && label.contains("CLI") && label.contains(CLI_TIMEOUT), "{label}");
    assert_eq!((r.all("跳至帳本 #2").len(), r.all("跳至帳本 #1").len()), (2, 1), "沒有帳本列 id 的事件沒有連結");

    items[1].mock_single_click(PointerEventButton::Left);
    assert_eq!(r.api().get_selected(), 1);
    let d = r.api().get_detail();
    assert_eq!((d.message.as_str(), d.component.as_str(), d.ledger.as_str()), (CLI_BAD, "CLI", "2"));
    assert!(d.full_time.ends_with("(本機時間)") && d.full_time.len() > 23, "{}", d.full_time);
    assert_eq!(r.all("跳至帳本 #2").len(), 3, "細節也有連結");
}

#[test]
fn until_is_shown_in_local_time() {
    let dir = home("cooling");
    let (w, clock) = writer(&dir);
    let until_ms = Some(clock.load(Ordering::SeqCst) + 3 * 86_400_000);
    w.write(&LogEvent::RouteSkipped { route: "r".into(), member: "m".into(), reason: SkipReason::Cooling, until_ms, ledger_id: None }, &[]).unwrap();
    let r = Rig::new(dir, "");
    r.until("一筆", |r| r.messages().len() == 1);
    let m = &r.messages()[0];
    // 不同日:帶月日
    let tail = m.strip_prefix("略過 m:冷卻中(r),至 ").unwrap_or_else(|| panic!("{m}"));
    assert_eq!((tail.len(), &tail[2..3], &tail[8..9]), (11, "-", ":"), "{m}");
}

#[test]
fn empty_without_logs() {
    let r = Rig::new(home("empty"), "");
    r.until("空", |r| r.api().get_state() == ViewState::Empty);
    assert!(!r.all("還沒有日誌").is_empty());
    assert!(!logs_dir(&r.dir).exists(), "只看不寫");
}

#[test]
fn empty_when_nothing_matches() {
    let (r, _w) = seeded("nomatch");
    r.api().set_search("不存在的文字".into());
    r.api().invoke_filter_changed();
    r.until("沒有符合", |r| r.api().get_state() == ViewState::Empty);
    assert!(!r.all("沒有符合條件的事件").is_empty());
}

/// `logs` 是一般檔案:讀取失敗;修好後按重試。
#[test]
fn read_error_can_be_retried() {
    let dir = home("error");
    std::fs::write(logs_dir(&dir), "x").unwrap();
    let r = Rig::new(dir, "");
    r.until("錯誤", |r| r.api().get_state() == ViewState::Error);
    std::fs::remove_file(logs_dir(&r.dir)).unwrap();
    let (w, _) = writer(&r.dir);
    w.write(&group("a"), &[]).unwrap();
    r.click("重試");
    r.until_messages(&[GROUP_A]);
    assert_eq!(r.api().get_state(), ViewState::Ready);
}

#[test]
fn export_is_disabled_without_events() {
    let r = Rig::new(home("export-empty"), "");
    r.until("空", |r| r.api().get_state() == ViewState::Empty);
    assert_eq!(r.find("匯出").accessible_enabled(), Some(false));
    r.click("匯出");
    assert!(r.saving.borrow().is_none());
}

#[test]
fn footer_shows_todays_counts_and_retention() {
    let dir = home("footer");
    let (w, clock) = writer(&dir);
    clock.fetch_sub(3 * 86_400_000, Ordering::SeqCst);
    w.write(&cli("old", 9, 1), &[]).unwrap();
    clock.fetch_add(3 * 86_400_000, Ordering::SeqCst);
    for e in [group("a"), cli("codex", 1, 2), cli("codex", 9, 2)] {
        w.write(&e, &[]).unwrap();
    }
    let r = Rig::new(dir, ", \"log_retention_days\": 30, \"log_max_file_mb\": 20");
    r.until("今日筆數", |r| r.api().get_counts_text() == "今日 3 筆 · 警告 1 · 錯誤 1");
    assert_eq!(r.api().get_retention_text(), "logs\\ 保存 30 天 · 單檔 20 MB");
    w.write(&cli("codex", 1, 3), &[]).unwrap();
    mock_elapsed_time(Duration::from_millis(1100));
    r.until("累加", |r| r.api().get_counts_text() == "今日 4 筆 · 警告 2 · 錯誤 1");
    // 前幾天的事件帶月日
    let old = r.api().get_rows().iter().last().unwrap().time;
    assert_eq!(old.len(), "12-01 12:41:08.330".len(), "{old}");
    assert_eq!(r.api().get_rows().row_data(0).unwrap().time.len(), "12:41:08.330".len());
    // 設定超出範圍:用預設值
    r.prefs.borrow_mut().values.extra.insert("log_retention_days".into(), 0.into());
    r.prefs.borrow_mut().values.extra.insert("log_max_file_mb".into(), "x".into());
    r.click("重新整理");
    assert_eq!(r.api().get_retention_text(), "logs\\ 保存 14 天 · 單檔 10 MB");
}

// ── T5:控制器 ───────────────────────────────────────────

#[test]
fn filters_from_the_controls_narrow_the_list() {
    let (r, _w) = seeded("filters");
    // 等級:下拉選單往下一項(警告以上)、再一項(只有錯誤)
    let level = |n: usize| {
        r.click("等級");
        (0..n).for_each(|_| r.key(Key::DownArrow));
        r.key(Key::Return);
    };
    level(1);
    r.until_messages(&[CLI_TIMEOUT, CLI_BAD]);
    level(1);
    r.until_messages(&[CLI_TIMEOUT]);
    r.api().set_level_index(0);
    r.api().invoke_filter_changed();
    // 元件:全部、閘道、路由、MCP
    r.click("元件");
    (0..3).for_each(|_| r.key(Key::DownArrow));
    r.key(Key::Return);
    r.until_messages(&[GROUP_A]);
    r.api().set_component_index(0);
    r.api().invoke_filter_changed();
    r.until("全部", |r| r.messages().len() == 4);
    // 搜尋:逐字輸入即更新
    r.click("搜尋");
    for c in ["逾", "時"] {
        r.key(c);
    }
    r.until_messages(&[CLI_TIMEOUT]);
}

#[test]
fn every_component_choice_maps_to_its_component() {
    let (r, _w) = seeded("components");
    let count = |i: i32| {
        r.api().set_component_index(i);
        r.api().invoke_filter_changed();
        r.settle();
        r.messages().len()
    };
    // 全部、閘道、路由、MCP、CLI、資料庫、設定
    assert_eq!((0..7).map(count).collect::<Vec<_>>(), [4, 0, 0, 1, 3, 0, 0]);
}

#[test]
fn follow_adds_new_events_and_keeps_the_selection() {
    let (r, w) = seeded("follow");
    assert!(r.api().get_follow(), "預設開啟");
    r.api().invoke_row_selected(1);
    r.settle();
    let scrolled = r.api().get_scroll_tick();
    w.write(&group("b"), &[]).unwrap();
    mock_elapsed_time(Duration::from_millis(1100));
    r.until_messages(&[GROUP_B, CLI_TIMEOUT, CLI_BAD, CLI_OK, GROUP_A]);
    assert_eq!(r.api().get_scroll_tick(), scrolled + 1, "捲回最上面");
    assert_eq!(r.api().get_selected(), 2, "同一筆事件往下移一列");
    assert_eq!(r.api().get_detail().message, CLI_BAD);

    r.click("跟隨最新");
    assert_eq!(r.find("跟隨最新").accessible_checked(), Some(false));
    w.write(&group("a"), &[]).unwrap();
    mock_elapsed_time(Duration::from_millis(3000));
    r.settle();
    assert_eq!(r.messages().len(), 5, "關閉後不動");
    r.key(Key::F5);
    r.until("F5", |r| r.messages().len() == 6);
    w.write(&group("a"), &[]).unwrap();
    r.click("跟隨最新");
    r.until("重新開啟後立即更新", |r| r.messages().len() == 7);
}

/// 定時檢查的結果還沒送回就關閉「跟隨最新」:清單不動;重新開啟時補上。
#[test]
fn result_arriving_after_follow_is_off_is_dropped() {
    let (r, w) = seeded("follow-off-late");
    r.settle();
    let (before, scrolled) = (r.messages(), r.api().get_scroll_tick());
    w.write(&group("b"), &[]).unwrap();
    mock_elapsed_time(Duration::from_millis(1100));
    let late = r.jobs.recv_timeout(Duration::from_secs(5)).unwrap();
    r.click("跟隨最新");
    late();
    r.settle();
    assert_eq!((r.messages(), r.api().get_scroll_tick()), (before, scrolled));
    r.click("跟隨最新");
    r.until_messages(&[GROUP_B, CLI_TIMEOUT, CLI_BAD, CLI_OK, GROUP_A]);
}

/// 同一毫秒、內容相同的事件:選到點的那一列,加入新事件後仍是同一列。
#[test]
fn identical_events_are_selected_individually() {
    let dir = home("identical");
    let (w, _) = writer(&dir);
    (0..4).for_each(|_| w.write(&group("a"), &[]).unwrap());
    let r = Rig::new(dir, "");
    r.until_messages(&[GROUP_A; 4]);
    r.api().invoke_row_selected(2);
    assert_eq!(r.api().get_selected(), 2);
    w.write(&group("a"), &[]).unwrap();
    mock_elapsed_time(Duration::from_millis(1100));
    r.until_messages(&[GROUP_A; 5]);
    assert_eq!(r.api().get_selected(), 3);
}

#[test]
fn new_events_respect_the_filter() {
    let (r, w) = seeded("follow-filter");
    r.api().set_level_index(2);
    r.api().invoke_filter_changed();
    r.until_messages(&[CLI_TIMEOUT]);
    w.write(&group("b"), &[]).unwrap();
    w.write(&cli("claude", 9, 3), &[]).unwrap();
    mock_elapsed_time(Duration::from_millis(1100));
    r.until_messages(&["claude 子行程逾時 1.5 秒,已終止", CLI_TIMEOUT]);
}

#[test]
fn other_pages_and_hidden_window_do_not_read() {
    let (r, w) = seeded("hidden");
    r.settle();
    w.write(&group("b"), &[]).unwrap();
    r.ui.set_page(0);
    mock_elapsed_time(Duration::from_millis(5000));
    assert!(r.jobs.recv_timeout(Duration::from_millis(300)).is_err(), "其他頁");
    r.ui.set_page(5);
    r.ui.hide().unwrap();
    mock_elapsed_time(Duration::from_millis(5000));
    assert!(r.jobs.recv_timeout(Duration::from_millis(300)).is_err(), "視窗隱藏");
    r.ui.show().unwrap();
    mock_elapsed_time(Duration::from_millis(1100));
    r.until("重新顯示", |r| r.messages().len() == 5);
}

#[test]
fn late_result_of_an_old_query_is_dropped() {
    let (r, _w) = seeded("late");
    r.settle();
    r.api().set_level_index(1);
    r.api().invoke_filter_changed();
    let old = r.jobs.recv_timeout(Duration::from_secs(5)).unwrap();
    r.api().set_level_index(2);
    r.api().invoke_filter_changed();
    r.until_messages(&[CLI_TIMEOUT]);
    old();
    assert_eq!(r.messages(), [CLI_TIMEOUT]);
}

#[test]
fn reading_large_logs_does_not_block_the_gui_thread() {
    let dir = home("large");
    std::fs::create_dir_all(logs_dir(&dir)).unwrap();
    let line = spillway_core::store::logs::encode(0, &group("x"), &[]);
    std::fs::write(logs_dir(&dir).join("spillway-19700101-001.jsonl"), line.repeat(200_000)).unwrap();
    let r = Rig::new(dir, "");
    r.until("首次載入", |r| !r.messages().is_empty());
    // 找不到的文字要讀完整個檔案;期間操作立即返回,結果還沒到
    r.settle();
    r.api().set_search("找不到".into());
    r.api().invoke_filter_changed();
    r.ui.invoke_page_selected(5);
    r.api().invoke_row_selected(3);
    assert_eq!(r.api().get_selected(), 3);
    assert!(r.jobs.try_recv().is_err(), "讀檔在背景進行");
    r.until("讀完", |r| r.messages().is_empty());
}

#[test]
fn list_is_capped_and_says_so() {
    let dir = home("cap");
    let (w, _) = writer(&dir);
    (0..1005).for_each(|i| w.write(&group(&i.to_string()), &[]).unwrap());
    let path = logs_dir(&dir).join(std::fs::read_dir(logs_dir(&dir)).unwrap().next().unwrap().unwrap().file_name());
    let mut bytes = std::fs::read(&path).unwrap();
    drop(w);
    bytes.extend_from_slice(b"garbage\n");
    std::fs::write(&path, bytes).unwrap();
    let r = Rig::new(dir, "");
    r.until("上限", |r| r.messages().len() == 1000);
    assert_eq!(r.api().get_notice(), "只顯示最新 1,000 筆,請縮小篩選範圍 · 1 行無法解讀");
    let (w, _) = writer(&r.dir);
    w.write(&group("new"), &[]).unwrap();
    mock_elapsed_time(Duration::from_millis(1100));
    r.until("新事件", |r| r.messages()[0] == "session 關閉:new");
    assert_eq!(r.messages().len(), 1000);
}

#[test]
fn link_navigates_to_the_ledger_row() {
    let (r, _w) = seeded("link");
    r.click("跳至帳本 #1");
    assert_eq!(*r.ledger.borrow(), [r#"{"ledger_id":1}"#]);
    assert_eq!(r.ui.get_page(), 4);
}

#[test]
fn navigate_filters_by_ledger_row_and_can_be_cleared() {
    let (r, _w) = seeded("navigate");
    r.api().set_level_index(2);
    r.api().set_component_index(3);
    r.api().set_search("x".into());
    r.ui.invoke_navigate(5, r#"{"ledger_id":2}"#.into());
    r.until_messages(&[CLI_TIMEOUT, CLI_BAD]);
    assert_eq!((r.api().get_level_index(), r.api().get_component_index(), r.api().get_search().as_str()), (0, 0, ""), "清除其他篩選");
    r.click("清除篩選:帳本列 #2");
    r.until("清除", |r| r.messages().len() == 4);
    assert!(r.all("清除篩選:帳本列 #2").is_empty());

    r.ui.invoke_navigate(5, r#"{"ledger_id":77}"#.into());
    r.until("沒有相關日誌", |r| r.api().get_state() == ViewState::Empty);
    assert!(!r.all("沒有帳本列 #77 的日誌").is_empty());
    for bad in ["", "not json", "[]", r#"{"ledger_id":"2"}"#, r#"{"ledger_id":-1}"#, r#"{"other":1}"#] {
        r.ui.invoke_navigate(5, bad.into());
        r.until(bad, |r| r.messages().len() == 4);
    }
}

#[test]
fn export_writes_the_filtered_events_to_the_chosen_file() {
    let (r, _w) = seeded("export");
    r.api().set_level_index(1);
    r.api().invoke_filter_changed();
    r.until_messages(&[CLI_TIMEOUT, CLI_BAD]);
    r.settle();
    r.click("匯出");
    assert_eq!(r.find("匯出").accessible_enabled(), Some(false), "對話框開著時不能再按");
    let dest = r.dir.join("選的 檔案.jsonl");
    let name = r.answer(Ok(Some(dest.clone())));
    assert_eq!((name.len(), &name[..14], &name[29..]), (35, "spillway-logs-", ".jsonl"), "{name}");
    assert_eq!(r.find("匯出").accessible_enabled(), Some(false), "寫檔中不能再按");
    assert!(r.api().get_action_message().is_empty(), "寫檔在背景進行");
    r.until("匯出完成", |r| !r.api().get_action_message().is_empty());
    assert_eq!(r.api().get_action_message(), format!("已匯出 2 筆到 {}", dest.display()));
    assert!(!r.api().get_action_failed());
    let text = std::fs::read_to_string(&dest).unwrap();
    assert_eq!((text.lines().count(), text.contains("mcp")), (2, false), "{text}");
    assert_eq!(r.find("匯出").accessible_enabled(), Some(true));
}

#[test]
fn export_cancel_and_failures() {
    let (r, _w) = seeded("export-fail");
    r.settle();
    r.click("匯出");
    r.answer(Ok(None));
    assert_eq!((r.api().get_action_message().as_str(), r.find("匯出").accessible_enabled()), ("", Some(true)), "取消不是錯誤");
    r.click("匯出");
    r.answer(Err(DialogError::Busy));
    assert_eq!((r.api().get_action_message().as_str(), r.api().get_action_failed()), ("匯出失敗:已有對話框開啟", true));
    r.click("匯出");
    assert_eq!(r.api().get_action_message(), "", "重新開始時清除舊訊息");
    r.answer(Ok(Some(r.dir.join("no-dir").join("x.jsonl"))));
    r.until("寫檔失敗", |r| r.api().get_action_message().starts_with("匯出失敗:"));
    assert!(r.api().get_action_failed());
    assert_eq!(r.find("匯出").accessible_enabled(), Some(true));
}

#[test]
fn open_folder_creates_it_and_runs_in_background() {
    let r = Rig::new(home("folder"), "");
    r.settle();
    r.click("開啟日誌資料夾");
    for _ in 0..100 {
        if !r.opened.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(*r.opened.lock().unwrap(), [logs_dir(&r.dir)]);
    assert!(logs_dir(&r.dir).is_dir());
}

// ── 第 4 層:真實執行檔 ───────────────────────────────────

/// 操作標題為「匯出日誌」的系統存檔對話框:填入路徑、按存檔;出現覆寫詢問時按「是」,直到對話框關閉。
#[cfg(windows)]
const SAVE_DIALOG: &str = r#"param([string]$Title, [string]$Path)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, string l);
[DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "SendMessageW")] public static extern IntPtr GetText(IntPtr h, uint m, IntPtr w, System.Text.StringBuilder l);
[DllImport("user32.dll", EntryPoint = "SendMessageW")] public static extern IntPtr Send(IntPtr h, uint m, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
'@
$AE = [System.Windows.Automation.AutomationElement]
$Scope = [System.Windows.Automation.TreeScope]
$Invoke = [System.Windows.Automation.InvokePattern]::Pattern
function Cond($prop, $value) { New-Object System.Windows.Automation.PropertyCondition($prop, $value) }
# 傳統 Win32 控制項在這裡只顯示成 Pane,沒有 ValuePattern 與 InvokePattern:以類別名稱尋找,以視窗訊息操作
function Find($el, $id, $class) {
  $c = Cond $AE::AutomationIdProperty $id
  if ($class) { $c = New-Object System.Windows.Automation.AndCondition($c, (Cond $AE::ClassNameProperty $class)) }
  $el.FindFirst($Scope::Descendants, $c)
}
function Press($b) {
  $p = $null
  if ($b.TryGetCurrentPattern($Invoke, [ref]$p)) { $p.Invoke(); return }
  $h = [IntPtr]$b.Current.NativeWindowHandle
  if ($h -eq [IntPtr]::Zero) { throw "button has no window: $($b.Current.AutomationId)" }
  [void][W.U]::PostMessageW($h, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero)
}
$main = Cond $AE::NameProperty $Title
$name = Cond $AE::NameProperty "匯出日誌"
function Dialog {
  $d = $AE::RootElement.FindFirst($Scope::Children, $name)
  if (-not $d) { $w = $AE::RootElement.FindFirst($Scope::Children, $main); if ($w) { $d = $w.FindFirst($Scope::Children, $name) } }
  $d
}
for ($i = 0; $i -lt 40 -and -not ($d = Dialog); $i++) { Start-Sleep -Milliseconds 250 }
if (-not $d) { throw "dialog not found" }
for ($i = 0; $i -lt 40 -and -not ($e = Find $d "1001" "Edit"); $i++) { Start-Sleep -Milliseconds 250 }
if (-not $e) { throw "file name box not found" }
$box = [IntPtr]$e.Current.NativeWindowHandle
function Text { $b = New-Object System.Text.StringBuilder 1024; [void][W.U]::GetText($box, 0x000D, [IntPtr]1024, $b); $b.ToString() }
# 對話框稍後才填入預設檔名,太早輸入會被蓋掉;讀回一致才存檔,否則取消,不把檔案存到別的資料夾
for ($i = 0; $i -lt 40 -and -not (Text).StartsWith("spillway-logs"); $i++) { Start-Sleep -Milliseconds 250 }
Start-Sleep -Milliseconds 500
[void][W.U]::Send($box, 0x00B1, [IntPtr]::Zero, [IntPtr](-1))
[void][W.U]::SendMessageW($box, 0x00C2, [IntPtr]1, $Path)
Start-Sleep -Milliseconds 1000
if ((Text) -ne $Path) { $got = Text; Press (Find $d "2" "Button"); throw "file name box holds: $got" }
Press (Find $d "1" "Button")
$asked = $false
for ($i = 0; $i -lt 40; $i++) {
  Start-Sleep -Milliseconds 250
  $d = Dialog
  if (-not $d) { "overwrite=$asked"; exit 0 }
  if (-not $asked -and ($yes = Find $d "CommandButton_6")) { Press $yes; $asked = $true }
}
$all = $d.FindAll($Scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
throw "dialog still open: $(($all | ForEach-Object { "$($_.Current.AutomationId)|$($_.Current.ClassName)" }) -join ', ')"
"#;

/// 暫存 `SPILLWAY_HOME` 放測試日誌,啟動真實的 `spillway-desktop.exe`,經 UI Automation 確認事件列、執行中追加的事件出現、
/// 帳本連結切到帳本頁,截圖並正常結束。產物:`artifacts/chg-20261207-06/`。會操作真實畫面,執行前先確認畫面空閒。
#[cfg(windows)]
#[test]
#[ignore = "需要互動式桌面工作階段;以 --ignored 執行"]
fn real_exe_logs_page() {
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    const TITLE: &str = "Spillway 溢流閘";
    struct Guard(Child, [PathBuf; 2]);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            self.1.iter().for_each(|p| drop(std::fs::remove_file(p)));
        }
    }

    let me = std::env::current_exe().unwrap();
    let exe = me.ancestors().skip(1).map(|d| d.join("spillway-desktop.exe")).find(|p| p.is_file()).expect("找不到 spillway-desktop.exe");
    std::fs::create_dir_all("../../../artifacts/chg-20261207-06").unwrap();
    let out = std::fs::canonicalize("../../../artifacts/chg-20261207-06").unwrap();
    // .NET 的 Image.Save 不接受 `\\?\` 形式
    let out = PathBuf::from(out.to_string_lossy().trim_start_matches(r"\\?\").to_owned());

    let home = home("e2e");
    std::fs::write(home.join("desktop.json"), r#"{"last_page": "logs"}"#).unwrap();
    let (w, clock) = writer(&home);
    let now = clock.load(Ordering::SeqCst);
    let cooling = LogEvent::RouteSkipped {
        route: "coding".into(),
        member: "claude-cli".into(),
        reason: SkipReason::Cooling,
        until_ms: Some(now + 3_600_000),
        ledger_id: Some(1041),
    };
    for e in [group("coding"), cli("codex", 9, 1038), cli("claude", 1, 1041), cooling] {
        w.write(&e, &[]).unwrap();
        clock.fetch_add(7, Ordering::SeqCst);
    }

    // PowerShell 5.1 讀無 BOM 的檔案時以系統字碼頁解碼:加 UTF-8 BOM
    let script = std::env::temp_dir().join(format!("spillway-logs-uia-{}.ps1", std::process::id()));
    let source = include_str!("../../spillway-desktop-e2e/src/uia.ps1");
    std::fs::write(&script, format!("\u{FEFF}{source}")).unwrap();
    let uia = |args: &[&str]| {
        let o = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .args(args)
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        assert!(o.status.success(), "uia {args:?} 失敗:{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };

    let dialog = std::env::temp_dir().join(format!("spillway-logs-dialog-{}.ps1", std::process::id()));
    std::fs::write(&dialog, format!("\u{FEFF}{SAVE_DIALOG}")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let app = Command::new(exe)
        .args(["--port", &port.to_string(), "--test-exit-on-stdin-eof"])
        .env("SPILLWAY_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut app = Guard(app, [script.clone(), dialog.clone()]);
    let walk_until = |what: &str, ok: &dyn Fn(&str) -> bool| {
        for _ in 0..20 {
            let tree = uia(&["walk", TITLE]);
            if ok(&tree) {
                return tree;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        panic!("等不到:{what}");
    };

    walk_until("事件列", &|t| t.contains("略過 claude-cli:冷卻中") && t.contains("codex 子行程逾時") && t.contains("跳至帳本 #1041"));
    w.write(&cli("gemini", 0, 1042), &[]).unwrap();
    let tree = walk_until("執行中追加的事件", &|t| t.contains("gemini 子行程結束碼 0"));
    // 選取一列,讓截圖含事件細節;列名以時間開頭,從元件樹取出
    let row = tree.split("\"name\":\"").filter_map(|s| s.split('"').next()).find(|n| n.contains("略過 claude-cli") && n.contains("警告")).unwrap();
    uia(&["invoke", TITLE, row]);
    let tree = walk_until("事件細節", &|t| t.contains("(本機時間)"));
    std::fs::write(out.join("uia-walk.txt"), tree).unwrap();
    uia(&["shot", TITLE, out.join("logs.png").to_str().unwrap()]);
    assert!(std::fs::metadata(out.join("logs.png")).unwrap().len() > 1000);

    // 匯出:在真的存檔對話框輸入沒有副檔名的路徑,系統補上 .jsonl;再匯出一次,回答覆寫詢問
    let dest = home.join("匯出 測試");
    for asked in ["overwrite=False", "overwrite=True"] {
        uia(&["invoke", TITLE, "匯出"]);
        let o = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&dialog)
            .args([TITLE, dest.to_str().unwrap()])
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        assert!(o.status.success(), "存檔對話框:{}", String::from_utf8_lossy(&o.stderr));
        walk_until("匯出完成", &|t| t.contains("已匯出 5 筆"));
        let names: Vec<_> = std::fs::read_dir(&home).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(dest.with_extension("jsonl").is_file(), "沒有存到指定的路徑(副檔名由系統補上):{names:?}");
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), asked);
        // 重新整理清掉訊息,下一輪才看得出是新的結果
        uia(&["invoke", TITLE, "重新整理"]);
        walk_until("訊息清除", &|t| !t.contains("已匯出"));
    }
    let text = std::fs::read_to_string(dest.with_extension("jsonl")).expect("副檔名由系統補上");
    assert_eq!(text.lines().count(), 5);

    uia(&["invoke", TITLE, "跳至帳本 #1042"]);
    walk_until("切到帳本頁", &|t| !t.contains("日誌工具列"));
    let saved = std::fs::read_to_string(home.join("desktop.json")).unwrap();
    assert!(saved.contains(r#""last_page": "ledger""#), "{saved}");

    drop(app.0.stdin.take());
    let status = (0..200).find_map(|_| {
        std::thread::sleep(Duration::from_millis(200));
        app.0.try_wait().unwrap()
    });
    assert_eq!(status.expect("主程式沒有結束").code(), Some(0));
    drop(w);
    let _ = std::fs::remove_dir_all(&home);
}
