//! CHG-20261207-01 T5/T6 L2:成員頁(Slint 測試後端,依無障礙名稱操作)。B1–B9 對應 CHG 的「### Behaviour spec」。
//!
//! 一律用暫存資料目錄與記憶體認證管理員。假金鑰以 `sk-test-` 開頭;檢查「找不到金鑰」的斷言不印出內容。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use serde_json::{Map, Value, json};
use slint::{ComponentHandle, LogicalSize, Model};
use spillway_core::db;
use spillway_core::rusqlite::Connection;
use spillway_core::store::members::{self, Budget, Member, Module};
use spillway_desktop::data::DataService;
use spillway_desktop::pages::PageContext;
use spillway_desktop::pages::members::MembersController;
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::{MainWindow, MembersApi, MembersDialogKind, ViewState, wire_full};
use spillway_platform::Secret;
use spillway_platform::credentials::{
    CredError, CredentialStore, KeyringRef, KeyringStore, MemoryCredentials, RawCredentials,
};

const KEY: &str = "sk-test-PAGEMEMBERS-0001";
const KEY2: &str = "sk-test-PAGEMEMBERS-0002";

/// 可切換成失敗的記憶體認證管理員;測試與控制器共用同一份。項目名稱同 Windows,不分大小寫。
/// 只模擬看得到的那一個:真實 Windows 寫入只差大小寫的項目時兩者並存,只顯示其一(ACC-20261207-01 第 2 輪實測)。
#[derive(Clone, Default)]
struct Creds {
    mem: Arc<MemoryCredentials>,
    fail_write: Arc<AtomicBool>,
    fail_remove: Arc<AtomicBool>,
}

impl Creds {
    /// 既有的同名項目(不分大小寫),沒有就是原名。
    fn target(&self, t: &str) -> String {
        self.mem.targets().into_iter().find(|x| x.to_lowercase() == t.to_lowercase()).unwrap_or_else(|| t.to_owned())
    }
}

impl RawCredentials for Creds {
    fn read(&self, t: &str) -> Result<Option<(String, Vec<u8>)>, CredError> {
        self.mem.read(&self.target(t))
    }
    fn write(&self, t: &str, u: &str, b: &[u8]) -> Result<(), CredError> {
        if self.fail_write.load(Ordering::SeqCst) { Err(CredError::Os(5)) } else { self.mem.write(&self.target(t), u, b) }
    }
    fn remove(&self, t: &str) -> Result<(), CredError> {
        if self.fail_remove.load(Ordering::SeqCst) { Err(CredError::Os(5)) } else { self.mem.remove(&self.target(t)) }
    }
}

impl Creds {
    fn put(&self, r: &str, v: &str) {
        KeyringStore(self.clone()).set(&KeyringRef::parse(r).unwrap(), &Secret::new(v.into())).unwrap();
    }
    fn is(&self, r: &str, v: &str) -> bool {
        KeyringStore(self.clone()).get(&KeyringRef::parse(r).unwrap()).unwrap().is_some_and(|s| s.expose() == v)
    }
}

type Jobs = Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>;

struct App {
    ui: MainWindow,
    data: DataService,
    jobs: Jobs,
    dir: PathBuf,
    creds: Creds,
    /// 「別處」的連線(閘道或腳本)。
    other: Connection,
}

impl Drop for App {
    fn drop(&mut self) {
        self.data.shutdown();
        // Windows 刪不掉仍開啟的檔案:先關閉「別處」的連線
        self.other = Connection::open_in_memory().unwrap();
        let gone = std::fs::remove_dir_all(&self.dir);
        if !std::thread::panicking() {
            gone.expect("暫存資料目錄沒有清掉");
        }
    }
}

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-desktop-members-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn start(tag: &str, seed: &[Member]) -> App {
    start_with(tag, seed, members::modules().to_vec())
}

fn start_with(tag: &str, seed: &[Member], modules: Vec<Module>) -> App {
    i_slint_backend_testing::init_no_event_loop();
    let dir = home(tag);
    let other = db::open(&dir.join(db::DB_FILENAME)).unwrap();
    for m in seed {
        members::insert(&other, m, members::modules()).unwrap();
    }
    let jobs: Jobs = Arc::default();
    let q = jobs.clone();
    // 外部寫入的偵測間隔拉長:測試自己決定何時重新整理
    let data = DataService::start_with_interval(
        &dir.join(db::DB_FILENAME),
        Arc::new(move |job| q.lock().unwrap().push(job)),
        Duration::from_secs(3600),
    )
    .unwrap();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1280.0, 1400.0));
    let creds = Creds::default();
    let controller = MembersController::with(Some(Arc::new(KeyringStore(creds.clone()))), modules);
    let prefs = Rc::new(RefCell::new(SettingsFile::load(&dir)));
    let ctx = PageContext { data: Some(data.clone()), data_dir: dir.clone(), prefs, gateway: None, tray: None };
    wire_full(&ui, ctx, vec![Rc::new(controller)]);
    ui.show().unwrap();
    let app = App { ui, data, jobs, dir, creds, other };
    app.ui.invoke_navigate(1, "".into());
    app.settle();
    app
}

impl App {
    /// 執行到資料執行緒與 GUI 佇列都沒有工作(回呼可能再送出查詢,所以多走幾輪)。
    fn settle(&self) {
        for _ in 0..5 {
            let done = Arc::new(AtomicBool::new(false));
            let d = done.clone();
            self.data.query(|_| Ok(()), move |_| d.store(true, Ordering::SeqCst));
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done.load(Ordering::SeqCst) {
                assert!(Instant::now() < deadline, "資料執行緒沒有回應");
                let jobs: Vec<_> = self.jobs.lock().unwrap().drain(..).collect();
                jobs.into_iter().for_each(|j| j());
                std::thread::sleep(Duration::from_millis(1));
            }
            // 執行 Slint 的 changed 回呼(實際執行時由事件迴圈觸發)
            slint::platform::update_timers_and_animations();
        }
    }
    fn api(&self) -> MembersApi<'_> {
        self.ui.global::<MembersApi>()
    }
    fn find(&self, role: AccessibleRole, label: &str) -> Option<ElementHandle> {
        ElementHandle::find_by_accessible_label(&self.ui, label).find(|e| e.accessible_role() == Some(role))
    }
    #[track_caller]
    fn get(&self, role: AccessibleRole, label: &str) -> ElementHandle {
        self.find(role, label).unwrap_or_else(|| panic!("找不到 {role:?}「{label}」"))
    }
    #[track_caller]
    fn press(&self, label: &str) {
        let b = self.get(AccessibleRole::Button, label);
        assert_ne!(b.accessible_enabled(), Some(false), "「{label}」停用中");
        b.invoke_accessible_default_action();
        self.settle();
    }
    #[track_caller]
    fn type_in(&self, label: &str, text: &str) {
        self.get(AccessibleRole::TextInput, label).set_accessible_value(text);
        self.settle();
    }
    #[track_caller]
    fn select(&self, id: &str) {
        self.get(AccessibleRole::ListItem, id).invoke_accessible_default_action();
        self.settle();
    }
    /// 開啟選單,回傳全部項目(文字, 可選)。
    #[track_caller]
    fn options(&self, menu: &str) -> Vec<(String, bool)> {
        let m = self.get(AccessibleRole::Combobox, menu);
        m.invoke_accessible_expand_action();
        let all = m
            .query_descendants()
            .match_accessible_role(AccessibleRole::ListItem)
            .find_all()
            .iter()
            .map(|e| (e.accessible_label().unwrap().to_string(), e.accessible_enabled() != Some(false)))
            .collect();
        self.ui.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
        all
    }
    #[track_caller]
    fn pick(&self, menu: &str, text: &str) {
        let m = self.get(AccessibleRole::Combobox, menu);
        m.invoke_accessible_expand_action();
        let o = m
            .query_descendants()
            .match_accessible_role(AccessibleRole::ListItem)
            .find_all()
            .into_iter()
            .find(|e| e.accessible_label().as_deref() == Some(text))
            .unwrap_or_else(|| panic!("「{menu}」沒有「{text}」"));
        o.invoke_accessible_default_action();
        self.settle();
    }
    fn value(&self, role: AccessibleRole, label: &str) -> String {
        self.get(role, label).accessible_value().unwrap_or_default().to_string()
    }
    fn message(&self) -> String {
        self.api().get_message().to_string()
    }
    fn member(&self, id: &str) -> Option<Member> {
        members::load(&self.other, id).unwrap().map(|s| s.member)
    }
    fn count(&self, table: &str) -> i64 {
        self.other.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    }
    /// 畫面狀態、無障礙樹與資料目錄的全部檔案都找不到 `secret`。
    #[track_caller]
    fn assert_absent(&self, secret: &str) {
        let a = self.api();
        let state = format!(
            "{:?} {} {} {} {} {} {}",
            a.get_form(),
            a.get_message(),
            a.get_key_status(),
            a.get_cred_note(),
            a.get_cred_ref(),
            a.get_dialog_text(),
            a.get_title()
        );
        assert!(!state.contains(secret), "MembersApi 含金鑰");
        let mut seen = false;
        let root = ElementHandle::query_from_window(&self.ui);
        for e in root {
            for t in [e.accessible_label(), e.accessible_value(), e.accessible_description()].into_iter().flatten() {
                seen |= t.contains(secret);
            }
        }
        assert!(!seen, "無障礙樹含金鑰");
        let wide: Vec<u8> = secret.encode_utf16().flat_map(u16::to_le_bytes).collect();
        for f in std::fs::read_dir(&self.dir).unwrap() {
            let p = f.unwrap().path();
            let Ok(bytes) = std::fs::read(&p) else { continue };
            let hit = |n: &[u8]| bytes.windows(n.len()).any(|w| w == n);
            assert!(!hit(secret.as_bytes()) && !hit(&wide), "{} 含金鑰", p.file_name().unwrap().to_string_lossy());
        }
    }
}

/// 整個視窗的元件(含開啟中的彈出選單)。
trait WholeWindow {
    fn query_from_window(ui: &MainWindow) -> Vec<ElementHandle>;
}
impl WholeWindow for ElementHandle {
    fn query_from_window(ui: &MainWindow) -> Vec<ElementHandle> {
        i_slint_backend_testing::ElementQuery::from_root(ui).match_descendants().find_all()
    }
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn member(id: &str, kind: &str, provider: &str, model: &str) -> Member {
    Member {
        id: id.into(),
        model_name: model.into(),
        kind: kind.into(),
        provider: provider.into(),
        model: model.into(),
        params: if kind == "local" { obj(json!({"api_base": "http://127.0.0.1:9/v1"})) } else { Map::new() },
        credential_ref: None,
        capabilities: obj(json!({"ctx": 1000, "tools": true, "vision": false, "efforts": ["low"]})),
        enabled: true,
        tags: vec![],
        budget: None,
    }
}

fn api_member(id: &str) -> Member {
    Member {
        credential_ref: Some(format!("keyring:spillway:{id}")),
        tags: vec!["coding".into(), "paid".into()],
        budget: Some(Budget { kind: "usd".into(), limit_amount: Some(50.0), window: "monthly".into(), reset_anchor: None }),
        ..member(id, "api", "anthropic", "claude-sonnet-5-5")
    }
}

fn three() -> Vec<Member> {
    vec![member("my-claude", "cli", "claude-cli", "claude-opus-5-5"), api_member("main-api"), member("qwen", "local", "hosted_vllm", "qwen")]
}

/// 分組標題與其下的成員(名稱, 附註)。
fn groups(app: &App) -> Vec<(String, Vec<(String, String)>)> {
    app.api()
        .get_groups()
        .iter()
        .map(|g| (g.title.to_string(), g.items.iter().map(|i| (i.id.to_string(), i.note.to_string())).collect()))
        .collect()
}

// ---------------------------------------------------------------- T5:清單與唯讀顯示

#[test]
fn b1_members_are_grouped_with_quota_and_cooldown() {
    let app = start("b1", &three());
    app.other
        .execute_batch(
            "INSERT INTO cooldowns VALUES ('my-claude', '2999-01-01T00:00:00Z', 'quota_exhausted');
             INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), 'main-api', 'ok', 13.9);
             INSERT INTO deployments (id, model_name, kind, provider, model, enabled) VALUES ('off', 'm', 'api', 'openai', 'x', 0);",
        )
        .unwrap();
    app.press("重新整理");
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        groups(&app),
        [
            ("訂閱 CLI".to_string(), vec![s("my-claude", "冷卻")]),
            ("API".to_string(), vec![s("main-api", "$36.10"), s("off", "停用")]),
            ("local".to_string(), vec![s("qwen", "")]),
        ]
    );
    assert!(app.find(AccessibleRole::Text, "成員 4 個(啟用 3)").is_some());
    app.select("my-claude");
    assert!(app.api().get_detail().contains("冷卻至 2999-01-01 00:00 UTC(額度用完)"));
    assert!(app.find(AccessibleRole::Text, "冷卻中").is_some());
    app.select("main-api");
    assert!(app.api().get_detail().contains("剩餘 $36.10"));
}

#[test]
fn search_matches_name_or_tag_and_keyboard_selection_follows_the_list() {
    let app = start("search", &three());
    app.type_in("搜尋成員", "PAID");
    assert_eq!(groups(&app).iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["API"]);
    app.type_in("搜尋成員", "nothing");
    assert_eq!(app.api().get_list_state(), ViewState::Empty);
    assert!(app.find(AccessibleRole::Text, "沒有符合的成員").is_some());
    app.type_in("搜尋成員", "");
    app.api().invoke_move_selection(1);
    app.api().invoke_move_selection(1);
    assert_eq!(app.api().get_selected(), "main-api");
    app.api().invoke_move_selection(-1);
    app.api().invoke_move_selection(-1);
    assert_eq!(app.api().get_selected(), "my-claude", "到頂就停");
}

#[test]
fn form_shows_the_selected_member() {
    let mut cli = member("my-claude", "cli", "claude-cli", "claude-opus-5-5");
    cli.params = obj(json!({"extra_args": ["--a", "b c"], "timeout": 12.5, "max_concurrency": 2, "note": {"x": 1}}));
    let app = start("form", &[cli, api_member("main-api"), member("qwen", "local", "hosted_vllm", "qwen")]);
    app.select("main-api");
    assert_eq!(app.value(AccessibleRole::Combobox, "類型"), "api");
    assert_eq!(app.value(AccessibleRole::Combobox, "供應商"), "anthropic");
    assert_eq!(app.value(AccessibleRole::Combobox, "模型"), "Claude Sonnet 5.5(claude-sonnet-5-5)");
    assert_eq!(app.value(AccessibleRole::TextInput, "上限(美元)"), "50.00");
    assert_eq!(app.value(AccessibleRole::TextInput, "Context 長度"), "1,000");
    assert_eq!(app.value(AccessibleRole::TextInput, "Tag"), "coding, paid");
    assert_eq!(app.get(AccessibleRole::TextInput, "名稱").accessible_enabled(), Some(false), "建立後不可改");
    assert!(app.find(AccessibleRole::Text, "keyring:spillway:main-api").is_some());
    assert!(app.find(AccessibleRole::Text, "尚未儲存").is_some());
    assert!(app.find(AccessibleRole::Groupbox, "CLI 參數").is_none());

    app.select("my-claude");
    assert_eq!(app.value(AccessibleRole::TextInput, "附加參數"), "--a\nb c");
    assert_eq!(app.value(AccessibleRole::TextInput, "逾時(秒)"), "12.5");
    assert!(app.find(AccessibleRole::TextInput, "上游網址").is_none());
    assert_eq!(serde_json::from_str::<Value>(&app.api().get_form().advanced).unwrap(), json!({"note": {"x": 1}}));

    app.select("qwen");
    assert_eq!(app.value(AccessibleRole::Combobox, "供應商"), "litellm");
    assert_eq!(app.value(AccessibleRole::TextInput, "LiteLLM provider"), "hosted_vllm");
    assert_eq!(app.value(AccessibleRole::Combobox, "模型"), "其他(手動輸入)");
    assert_eq!(app.value(AccessibleRole::TextInput, "模型 id"), "qwen");
    let test_call = app.get(AccessibleRole::Button, "測試呼叫(adapter 移植後提供)");
    assert_eq!(test_call.accessible_enabled(), Some(false));
}

#[test]
fn navigate_filter_selects_the_member_even_when_the_search_hides_it() {
    let app = start("navigate", &three());
    app.type_in("搜尋成員", "qwen");
    app.ui.invoke_navigate(1, r#"{"member":"main-api"}"#.into());
    app.settle();
    assert_eq!(app.api().get_selected(), "main-api");
    assert_eq!(app.api().get_search(), "");
    app.ui.invoke_navigate(1, r#"{"member":"ghost"}"#.into());
    app.settle();
    assert_eq!(app.message(), "找不到成員 ghost");
    app.ui.invoke_navigate(1, "not json".into());
    app.settle();
    assert_eq!(app.api().get_selected(), "main-api");
}

#[test]
fn empty_error_and_missing_data_service_states() {
    let app = start("empty", &[]);
    assert!(app.find(AccessibleRole::Text, "還沒有成員").is_some());
    app.other.execute_batch("ALTER TABLE budgets RENAME TO budgets_x").unwrap();
    app.press("重新整理");
    assert_eq!(app.api().get_list_state(), ViewState::Error);
    app.other.execute_batch("ALTER TABLE budgets_x RENAME TO budgets").unwrap();
    app.press("重試");
    assert_eq!(app.api().get_list_state(), ViewState::Empty);

    // 沒有資料服務:空狀態,操作不 panic
    let d = home("nodata");
    let ui = MainWindow::new().unwrap();
    let ctx = PageContext {
        data: None,
        data_dir: d.clone(),
        prefs: Rc::new(RefCell::new(SettingsFile::load(&d))),
        gateway: None,
        tray: None,
    };
    wire_full(&ui, ctx, vec![Rc::new(MembersController::with(None, members::modules().to_vec()))]);
    ui.invoke_navigate(1, "".into());
    let api = ui.global::<MembersApi>();
    assert_eq!(api.get_list_state(), ViewState::Empty);
    api.invoke_add();
    api.invoke_id_edited();
    assert!(!api.invoke_apply("".into()));
    api.invoke_cancel();
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn external_change_refreshes_a_clean_form_but_not_a_dirty_one() {
    let app = start("external", &three());
    app.select("main-api");
    app.other.execute("UPDATE deployments SET model_name = 'outside' WHERE id = 'main-api'", []).unwrap();
    app.press("重新整理");
    assert_eq!(app.value(AccessibleRole::TextInput, "對外模型名"), "outside");
    app.type_in("對外模型名", "mine");
    app.other.execute("UPDATE deployments SET model_name = 'again' WHERE id = 'main-api'", []).unwrap();
    app.press("重新整理");
    assert_eq!(app.value(AccessibleRole::TextInput, "對外模型名"), "mine");
    app.press("取消");
    assert_eq!(app.value(AccessibleRole::TextInput, "對外模型名"), "again");
    members::delete(&app.other, "main-api").unwrap();
    app.press("重新整理");
    assert!(!app.api().get_form_open());
    assert_eq!(app.message(), "成員 main-api 已被刪除");
}

#[test]
fn broken_json_member_is_view_only() {
    let app = start("broken", &[api_member("main-api")]);
    app.other.execute("UPDATE deployments SET params = '[1]'", []).unwrap();
    app.press("重新整理");
    app.select("main-api");
    assert!(app.message().contains("params"));
    assert_eq!(app.get(AccessibleRole::Button, "套用").accessible_enabled(), Some(false));
    app.press("停用");
    assert!(!app.member("main-api").unwrap().enabled);
}

// ---------------------------------------------------------------- T6:編輯

#[test]
fn b2_linked_menus_list_only_matching_modules_and_fill_capabilities() {
    let app = start("b2", &[]);
    app.press("新增成員");
    app.pick("類型", "cli");
    let names = |v: Vec<(String, bool)>| v.into_iter().map(|(t, _)| t).collect::<Vec<_>>();
    assert_eq!(names(app.options("供應商")), ["claude-cli", "codex-cli"]);
    app.pick("供應商", "codex-cli");
    let codex = members::modules().iter().find(|m| m.name == "codex_cli").unwrap();
    let mut want: Vec<String> = codex.models.iter().map(|m| format!("{}({})", m.label, m.id)).collect();
    want.push("其他(手動輸入)".into());
    assert_eq!(names(app.options("模型")), want);
    app.pick("模型", &want[1]);
    let f = app.api().get_form();
    assert_eq!((f.ctx.as_str(), f.tools, f.effort_high, f.effort_max), ("272,000", false, true, false));
    assert_eq!(f.model_name, "gpt-5.4-mini");
    assert_eq!(f.cred_mode, 2, "cli 預設不使用憑證");

    // 手動輸入:能力清空,對外模型名跟著輸入;自己填過就不再跟
    app.pick("模型", "其他(手動輸入)");
    assert_eq!(app.api().get_form().ctx, "");
    app.type_in("模型 id", "custom");
    assert_eq!(app.value(AccessibleRole::TextInput, "對外模型名"), "custom");
    app.type_in("對外模型名", "mine");
    app.type_in("模型 id", "custom2");
    assert_eq!(app.value(AccessibleRole::TextInput, "對外模型名"), "mine");

    // local:只有後備模組,模型手動輸入,上游網址必填
    app.pick("類型", "local");
    assert_eq!(names(app.options("供應商")), ["litellm"]);
    assert_eq!(names(app.options("模型")), ["其他(手動輸入)"]);
    app.type_in("LiteLLM provider", "hosted_vllm");
    app.type_in("模型 id", "qwen");
    app.type_in("名稱", "local-qwen");
    app.press("套用");
    assert_eq!(app.message(), "local 成員必須填寫上游網址");
    app.type_in("上游網址", "http://127.0.0.1:9/v1");
    app.press("套用");
    let m = app.member("local-qwen").unwrap();
    assert_eq!((m.provider.as_str(), m.model.as_str(), m.kind.as_str()), ("hosted_vllm", "qwen", "local"));
    assert_eq!(m.params, obj(json!({"api_base": "http://127.0.0.1:9/v1"})));
    assert_eq!(app.api().get_selected(), "local-qwen");
}

#[test]
fn b3_single_module_with_a_member_is_disabled_with_reason() {
    let app = start("b3", &three());
    app.press("新增成員");
    app.pick("類型", "cli");
    let opts = app.options("供應商");
    assert_eq!(opts, [("claude-cli(已有 1 個,僅限 1 個)".to_string(), false), ("codex-cli".to_string(), true)]);
    assert_eq!(app.api().get_form().provider, "codex-cli", "預設選可用的");
    app.pick("供應商", "claude-cli(已有 1 個,僅限 1 個)");
    assert_eq!(app.api().get_form().provider, "codex-cli", "停用項目選不到");
    app.press("取消");
    // 編輯既有的那一個:自己的供應商不停用
    app.select("my-claude");
    assert_eq!(app.options("供應商")[0], ("claude-cli".to_string(), true));
}

#[test]
fn b4_unavailable_module_is_disabled_with_reason() {
    let mut mods = members::modules().to_vec();
    mods.iter_mut().find(|m| m.name == "anthropic_api").unwrap().unavailable = Some("載入失敗".into());
    let app = start_with("b4", &[api_member("main-api")], mods);
    app.press("新增成員");
    let opts = app.options("供應商");
    assert!(opts.contains(&("anthropic(模組不可用:載入失敗)".to_string(), false)), "{opts:?}");
    assert!(opts.contains(&("openai".to_string(), true)));
    assert_ne!(app.api().get_form().provider, "anthropic");
}

#[test]
fn b5_new_member_key_goes_only_to_the_vault() {
    let app = start("b5", &[]);
    app.press("新增成員");
    app.pick("供應商", "openai");
    app.type_in("名稱", "new-api");
    assert!(app.find(AccessibleRole::Text, "keyring:spillway:new-api").is_some());
    app.type_in("新金鑰", &format!("  {KEY}\n"));
    assert_eq!(app.value(AccessibleRole::TextInput, "新金鑰"), "已輸入", "無障礙樹只說有沒有輸入");
    app.assert_absent(KEY);
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    assert_eq!(app.member("new-api").unwrap().credential_ref.as_deref(), Some("keyring:spillway:new-api"));
    assert!(app.creds.is("keyring:spillway:new-api", KEY), "前後空白已去除");
    assert!(app.find(AccessibleRole::Text, "已儲存").is_some());
    assert!(app.find(AccessibleRole::TextInput, "新金鑰").is_none());
    app.assert_absent(KEY);
    // 再開輸入框:是空的
    app.press("更換…");
    assert_eq!(app.value(AccessibleRole::TextInput, "新金鑰"), "");
}

#[test]
fn b6_vault_failure_leaves_the_database_unchanged() {
    let app = start("b6", &[]);
    app.press("新增成員");
    app.type_in("名稱", "new-api");
    app.type_in("新金鑰", KEY);
    app.creds.fail_write.store(true, Ordering::SeqCst);
    app.press("套用");
    assert!(app.message().contains("金鑰未儲存,成員設定也未變更"));
    assert!(app.api().get_message_error());
    assert_eq!(app.count("deployments"), 0);
    app.assert_absent(KEY);
    // 表單還在,重新輸入後可以成功
    app.creds.fail_write.store(false, Ordering::SeqCst);
    assert_eq!(app.value(AccessibleRole::TextInput, "名稱"), "new-api");
    assert_eq!(app.value(AccessibleRole::TextInput, "新金鑰"), "", "送出後即清空");
    app.type_in("新金鑰", KEY);
    app.press("套用");
    assert_eq!(app.message(), "已套用");
}

#[test]
fn form_error_keeps_the_typed_key_for_the_next_try() {
    let app = start("keepkey", &[]);
    app.press("新增成員");
    app.type_in("新金鑰", KEY);
    app.press("套用");
    assert_eq!(app.message(), "請填寫名稱");
    app.type_in("名稱", "a");
    app.press("套用");
    assert!(app.creds.is("keyring:spillway:a", KEY));
    app.press("更換…");
    app.type_in("新金鑰", "   ");
    app.press("套用");
    assert_eq!(app.message(), "金鑰不可只有空白");
}

#[test]
fn replacing_a_key_leaves_no_old_copy_and_other_accounts_survive() {
    let app = start("replace", &[api_member("a"), api_member("b")]);
    app.creds.put("keyring:spillway:b", "sk-test-other");
    app.creds.put("keyring:spillway:a", KEY);
    app.select("a");
    assert!(app.find(AccessibleRole::Text, "已儲存").is_some());
    app.press("更換…");
    app.type_in("新金鑰", KEY2);
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    assert!(app.creds.is("keyring:spillway:a", KEY2));
    assert!(app.creds.is("keyring:spillway:b", "sk-test-other"));
    let old: Vec<u8> = KEY.encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert!(app.creds.mem.targets().iter().all(|t| app.creds.mem.read(t).unwrap().unwrap().1 != old), "舊金鑰仍在認證管理員");

    // 舊副本清不掉:設定照樣儲存,但要提醒
    app.creds.fail_remove.store(true, Ordering::SeqCst);
    app.press("更換…");
    app.type_in("新金鑰", KEY);
    app.press("套用");
    assert!(app.message().contains("舊金鑰的副本未能"));
    assert!(app.creds.is("keyring:spillway:a", KEY));
}

#[test]
fn b7_unsaved_changes_are_confirmed_before_switching() {
    let app = start("b7", &three());
    app.select("main-api");
    app.type_in("對外模型名", "edited");
    app.select("qwen");
    assert_eq!(app.api().get_dialog(), MembersDialogKind::Discard);
    app.press("繼續編輯");
    assert_eq!(app.api().get_selected(), "main-api");
    assert_eq!(app.value(AccessibleRole::TextInput, "對外模型名"), "edited");
    app.press("新增成員");
    app.press("捨棄");
    assert!(app.api().get_is_new());
    app.select("qwen");
    assert_eq!(app.api().get_selected(), "qwen", "沒有變更時不詢問");
    // 只輸入了金鑰也算變更
    app.select("main-api");
    app.press("更換…");
    app.type_in("新金鑰", KEY);
    app.select("qwen");
    assert_eq!(app.api().get_dialog(), MembersDialogKind::Discard);
    app.press("捨棄");
    app.select("main-api");
    assert_eq!(app.count("deployments"), 3);
    assert!(app.creds.mem.targets().is_empty(), "捨棄的金鑰沒有寫入");
    app.press("更換…");
    assert_eq!(app.value(AccessibleRole::TextInput, "新金鑰"), "", "上一次輸入的金鑰不殘留");
}

#[test]
fn typed_key_never_carries_over_to_another_form() {
    let app = start("carry", &[api_member("a")]);
    app.select("a");
    app.press("更換…");
    app.type_in("新金鑰", KEY);
    app.press("新增成員");
    app.press("捨棄");
    assert!(app.api().get_is_new());
    assert_eq!(app.value(AccessibleRole::TextInput, "新金鑰"), "", "新表單的金鑰輸入框是空的");
    app.type_in("名稱", "b");
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    assert!(app.creds.mem.targets().is_empty(), "給 a 輸入的金鑰不得存到 b");
}

#[test]
fn typed_key_is_dropped_when_the_credential_mode_changes() {
    let app = start("mode", &[]);
    app.press("新增成員");
    app.type_in("名稱", "b");
    app.type_in("新金鑰", KEY);
    for mode in ["環境變數", "Windows 認證管理員"] {
        app.get(AccessibleRole::RadioButton, mode).invoke_accessible_default_action();
        app.settle();
    }
    assert_eq!(app.value(AccessibleRole::TextInput, "新金鑰"), "", "換方式後輸入框是空的");
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    assert!(app.creds.mem.targets().is_empty(), "換方式前輸入的金鑰不得寫入");
}

#[test]
fn b8_apply_is_rejected_when_changed_elsewhere() {
    let app = start("b8", &[api_member("main-api")]);
    app.select("main-api");
    app.type_in("對外模型名", "mine");
    app.press("更換…");
    app.type_in("新金鑰", KEY);
    app.other.execute("UPDATE deployments SET model_name = 'outside'", []).unwrap();
    app.press("套用");
    assert!(app.message().contains("已被別處修改"), "{}", app.message());
    assert_eq!(app.member("main-api").unwrap().model_name, "outside");
    assert!(app.creds.mem.targets().is_empty(), "拒絕時金鑰也不寫入");
    app.press("取消");
    assert_eq!(app.value(AccessibleRole::TextInput, "對外模型名"), "outside");
}

#[test]
fn b9_delete_lists_consequences_and_handles_the_key_by_choice() {
    let app = start("b9", &[api_member("a"), api_member("b")]);
    app.other
        .execute_batch(
            "INSERT INTO routes (name, target) VALUES ('r1', '{}'), ('r2', '{}');
             INSERT INTO route_targets (route_name, deployment_id, slot, position) VALUES ('r1', 'a', 1, 0), ('r2', 'a', 1, 0);
             INSERT INTO usage_ledger (ts, deployment_id, status) VALUES ('2026-12-07T00:00:00Z', 'a', 'ok');",
        )
        .unwrap();
    app.creds.put("keyring:spillway:a", KEY);
    app.creds.put("keyring:spillway:b", KEY2);
    app.select("a");
    app.press("刪除");
    assert!(app.api().get_dialog_text().contains("2 個 route"));
    let check = "同時刪除認證管理員中的金鑰(無法復原)";
    assert_eq!(app.get(AccessibleRole::Checkbox, check).accessible_checked(), Some(false), "預設不勾");
    app.press("保留");
    assert!(app.member("a").is_some());
    app.press("刪除");
    app.press("刪除成員");
    assert_eq!(app.message(), "已刪除成員 a");
    assert!(app.member("a").is_none());
    assert_eq!((app.count("route_targets"), app.count("deployment_tags"), app.count("budgets")), (0, 2, 1));
    assert_eq!(app.count("usage_ledger"), 1);
    assert!(app.creds.is("keyring:spillway:a", KEY), "沒勾就保留金鑰");

    app.select("b");
    app.press("刪除");
    app.get(AccessibleRole::Checkbox, check).invoke_accessible_default_action();
    // 金鑰刪不掉:成員也不刪
    app.creds.fail_remove.store(true, Ordering::SeqCst);
    app.press("刪除成員");
    assert!(app.message().contains("成員未刪除"));
    assert!(app.member("b").is_some());
    app.creds.fail_remove.store(false, Ordering::SeqCst);
    app.press("刪除");
    app.get(AccessibleRole::Checkbox, check).invoke_accessible_default_action();
    app.press("刪除成員");
    assert!(app.member("b").is_none());
    assert!(!app.creds.is("keyring:spillway:b", KEY2));
}

#[test]
fn shared_key_is_noted_and_not_offered_for_deletion() {
    let shared = "keyring:spillway:shared";
    let with = |id: &str| Member { credential_ref: Some(shared.into()), ..api_member(id) };
    let app = start("shared", &[with("a"), with("b")]);
    app.creds.put(shared, KEY);
    app.select("a");
    assert!(app.api().get_cred_note().contains("另有 1 個成員"));
    assert!(app.find(AccessibleRole::Text, shared).is_some(), "既有參照沿用");
    app.press("刪除");
    assert!(!app.api().get_delete_key_offered());
    app.press("刪除成員");
    assert!(app.creds.is(shared, KEY));
}

#[test]
fn edit_preserves_unknown_settings_and_changes_only_what_was_edited() {
    let mut m = api_member("a");
    m.params = obj(json!({"api_base": "http://127.0.0.1:9/v1", "timeout": null, "signals": {"quota": [{"http_status": 402}]}}));
    m.capabilities = obj(json!({"ctx": 5, "cli_overhead_tokens": 7}));
    m.tags = vec!["a,b".into(), "c".into()];
    let app = start("preserve", &[m.clone()]);
    app.select("a");
    app.press("套用");
    assert_eq!(app.message(), "沒有變更");
    app.type_in("對外模型名", "renamed");
    app.press("套用");
    assert_eq!(app.member("a").unwrap(), Member { model_name: "renamed".into(), ..m.clone() });
    app.type_in("上限(美元)", "12.345");
    app.type_in("重置日", "29");
    app.press("套用");
    assert_eq!(app.message(), "重置日必須是 1–28 的整數");
    app.type_in("重置日", "28");
    app.type_in("Tag", "z\u{ff0c} y,y,"); // 全形逗號也是分隔
    app.type_in("Context 長度", "2,000");
    app.press("套用");
    let got = app.member("a").unwrap();
    assert_eq!(got.tags, ["y", "z"]);
    assert_eq!(got.capabilities, obj(json!({"ctx": 2000, "cli_overhead_tokens": 7})));
    assert_eq!(got.budget.unwrap().limit_amount, Some(12.345));
    assert_eq!(app.value(AccessibleRole::TextInput, "上限(美元)"), "12.345");
}

#[test]
fn cli_parameters_and_advanced_json() {
    let app = start("cli", &[member("my-claude", "cli", "claude-cli", "claude-opus-5-5")]);
    app.select("my-claude");
    app.type_in("附加參數", "--strict-mcp-config\r\n\n--x y\n");
    app.type_in("Effort 參數", "--effort\n{effort}");
    app.type_in("逾時(秒)", "0");
    app.press("套用");
    assert!(app.message().contains("逾時"));
    app.type_in("逾時(秒)", "90");
    app.type_in("同時執行上限", "2");
    app.press("展開進階 params(JSON)");
    for (text, why) in [("[1]", "必須是 JSON 物件"), ("{\n x", "第 2 行"), (r#"{"timeout": 5}"#, "重複")] {
        app.type_in("進階 params(JSON)", text);
        app.press("套用");
        assert!(app.message().contains(why), "{text} → {}", app.message());
    }
    app.type_in("進階 params(JSON)", r#"{"nested": {"api_key": "sk-test-INPARAMS"}}"#);
    app.press("套用");
    assert!(app.message().contains("params.nested.api_key"));
    assert!(!app.message().contains("INPARAMS"));
    app.type_in("進階 params(JSON)", r#"{"k": 1}"#);
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    assert_eq!(
        app.member("my-claude").unwrap().params,
        obj(json!({"extra_args": ["--strict-mcp-config", "--x y"], "effort_args": ["--effort", "{effort}"], "timeout": 90, "max_concurrency": 2, "k": 1}))
    );
}

#[test]
fn environment_variable_reference_never_echoes_a_pasted_key() {
    let app = start("env", &[api_member("a")]);
    app.creds.put("keyring:spillway:a", KEY);
    app.select("a");
    app.get(AccessibleRole::RadioButton, "環境變數").invoke_accessible_default_action();
    app.settle();
    assert!(app.api().get_cred_note().contains("留在認證管理員"));
    app.type_in("變數名稱", "sk-test-PASTED");
    app.press("套用");
    assert!(app.message().contains("環境變數名稱"));
    assert!(!app.message().contains("PASTED"));
    app.type_in("變數名稱", "SPILLWAY_TEST_SURELY_UNSET");
    assert!(app.find(AccessibleRole::Text, "此程式讀不到這個變數").is_some());
    app.press("套用");
    assert_eq!(app.member("a").unwrap().credential_ref.as_deref(), Some("env:SPILLWAY_TEST_SURELY_UNSET"));
    app.get(AccessibleRole::RadioButton, "不使用").invoke_accessible_default_action();
    app.press("套用");
    assert_eq!(app.member("a").unwrap().credential_ref, None);
}

#[test]
fn toggle_keeps_unsaved_edits_and_they_can_still_be_applied() {
    let app = start("toggle", &[api_member("a")]);
    app.select("a");
    app.type_in("對外模型名", "edited");
    app.press("停用");
    assert!(!app.member("a").unwrap().enabled);
    assert_eq!(app.member("a").unwrap().model_name, "claude-sonnet-5-5", "只改啟用");
    assert_eq!(app.value(AccessibleRole::TextInput, "對外模型名"), "edited");
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    let m = app.member("a").unwrap();
    assert_eq!((m.model_name.as_str(), m.enabled), ("edited", false));
    app.press("啟用");
    assert!(app.member("a").unwrap().enabled);
}

#[test]
fn shortcuts_work_on_this_page_only_and_not_behind_a_dialog() {
    use slint::platform::{Key, WindowEvent};
    let app = start("keys", &[api_member("a")]);
    let ctrl_n = || {
        app.ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
        app.ui.window().dispatch_event(WindowEvent::KeyPressed { text: "n".into() });
        app.ui.window().dispatch_event(WindowEvent::KeyReleased { text: "n".into() });
        app.ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
        app.settle();
    };
    ctrl_n();
    assert!(app.api().get_is_new());
    app.press("取消");
    app.select("a");
    app.press("刪除");
    ctrl_n();
    assert!(!app.api().get_is_new());
    app.ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
    app.settle();
    assert_eq!(app.api().get_dialog(), MembersDialogKind::None);
    app.ui.invoke_navigate(0, "".into());
    ctrl_n();
    assert!(!app.api().get_is_new());
}

#[test]
fn duplicate_name_is_rejected() {
    let app = start("dup", &[api_member("a")]);
    app.press("新增成員");
    app.type_in("名稱", "a");
    app.type_in("新金鑰", KEY);
    app.press("套用");
    assert!(app.message().contains("已有同名的成員"));
    assert!(app.creds.mem.targets().is_empty(), "同名被拒時不覆寫既有成員的金鑰");
}

// ---------------------------------------------------------------- 審查發現的情境

impl App {
    fn key(&self, text: impl Into<slint::SharedString>) {
        use slint::platform::WindowEvent;
        let text = text.into();
        self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.ui.window().dispatch_event(WindowEvent::KeyReleased { text });
        self.settle();
    }
}

#[test]
fn key_only_change_keeps_the_conflict_message() {
    let app = start("keyconflict", &[api_member("a")]);
    app.creds.put("keyring:spillway:a", KEY);
    app.select("a");
    app.press("更換…");
    app.type_in("新金鑰", KEY2);
    app.other.execute("UPDATE deployments SET model_name = 'outside'", []).unwrap();
    app.press("套用");
    assert!(app.message().contains("已被別處修改") && app.message().contains("金鑰請重新輸入"), "{}", app.message());
    assert!(app.creds.is("keyring:spillway:a", KEY), "金鑰沒有更換");
    app.press("取消");
    assert_eq!(app.value(AccessibleRole::TextInput, "對外模型名"), "outside");
}

#[test]
fn choosing_the_current_page_again_keeps_the_typed_key() {
    let app = start("samepage", &[]);
    app.press("新增成員");
    app.type_in("名稱", "b");
    app.type_in("新金鑰", KEY);
    app.ui.invoke_page_selected(1);
    app.settle();
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    assert!(app.creds.is("keyring:spillway:b", KEY), "畫面上還在的金鑰要存入");
    // 真的換頁:輸入框重建,是空的,也不算有未套用的變更
    app.press("更換…");
    app.type_in("新金鑰", KEY2);
    app.ui.invoke_navigate(0, "".into());
    app.settle();
    assert!(app.find(AccessibleRole::TextInput, "新金鑰").is_none());
    app.ui.invoke_navigate(1, "".into());
    app.settle();
    assert_eq!(app.value(AccessibleRole::TextInput, "新金鑰"), "");
    app.press("套用");
    assert_eq!(app.message(), "沒有變更");
}

#[test]
fn nothing_behind_a_dialog_can_be_operated() {
    let app = start("behind", &[api_member("a"), api_member("b")]);
    app.select("a");
    app.type_in("對外模型名", "edited");
    app.press("更換…");
    let off = |role, label: &str| assert_eq!(app.get(role, label).accessible_enabled(), Some(false), "{label}");
    app.select("b");
    assert_eq!(app.api().get_dialog(), MembersDialogKind::Discard);
    for b in ["套用", "取消", "停用", "刪除"] {
        off(AccessibleRole::Button, b);
    }
    off(AccessibleRole::TextInput, "對外模型名");
    off(AccessibleRole::TextInput, "新金鑰");
    assert_eq!(app.member("a").unwrap().model_name, "claude-sonnet-5-5");
    app.press("繼續編輯");
    app.press("套用");
    assert_eq!(app.member("a").unwrap().model_name, "edited");
    // 新增表單的名稱欄也一樣
    app.press("新增成員");
    app.type_in("名稱", "c");
    app.select("b");
    assert_eq!(app.api().get_dialog(), MembersDialogKind::Discard);
    off(AccessibleRole::TextInput, "名稱");
}

// ---------------------------------------------------------------- 獨立驗收發現的情境

/// 讓成員資料表的下一次寫入在提交時失敗(延後檢查的外鍵),寫入本身成功。
fn fail_commit(app: &App, event: &str) {
    app.other
        .execute_batch(&format!(
            "CREATE TABLE t_parent (id INTEGER PRIMARY KEY);
             CREATE TABLE t_child (p INTEGER REFERENCES t_parent (id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER t_boom AFTER {event} ON deployments BEGIN INSERT INTO t_child VALUES (1); END;"
        ))
        .unwrap();
}

#[test]
fn names_differing_only_in_case_cannot_share_the_vault() {
    let app = start("case", &[api_member("foo")]);
    app.creds.put("keyring:spillway:foo", KEY);
    app.press("新增成員");
    app.type_in("名稱", "Foo");
    assert!(app.api().get_cred_note().contains("與成員 foo 只差大小寫"), "{}", app.api().get_cred_note());
    assert_eq!(app.api().get_key_status(), "無法確認", "讀到的可能是 foo 的金鑰");
    // 不論有沒有輸入金鑰都擋下
    app.press("套用");
    assert!(app.message().contains("與成員 foo 只差大小寫"), "{}", app.message());
    app.type_in("新金鑰", KEY2);
    app.press("套用");
    assert!(app.message().contains("與成員 foo 只差大小寫"), "{}", app.message());
    assert!(app.member("Foo").is_none());
    assert!(app.creds.is("keyring:spillway:foo", KEY));
    assert!(!app.creds.is("keyring:spillway:Foo", KEY2));
    app.assert_absent(KEY2);
    // 改用環境變數就可以
    app.get(AccessibleRole::RadioButton, "環境變數").invoke_accessible_default_action();
    app.settle();
    app.type_in("變數名稱", "SPILLWAY_TEST_NONE");
    app.press("套用");
    assert_eq!(app.message(), "已套用");
}

#[test]
fn existing_members_differing_only_in_case_are_flagged_and_keep_their_keys() {
    let app = start("case2", &[api_member("Foo"), api_member("foo")]);
    app.creds.put("keyring:spillway:Foo", KEY);
    app.select("Foo");
    assert!(app.api().get_cred_note().contains("與成員 foo 只差大小寫"));
    // 其他欄位照常可改
    app.type_in("對外模型名", "edited");
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    app.press("更換…");
    app.type_in("新金鑰", KEY2);
    app.press("套用");
    assert!(app.message().contains("與成員 foo 只差大小寫"), "{}", app.message());
    assert!(app.creds.is("keyring:spillway:Foo", KEY));
    app.press("取消");
    app.press("刪除");
    assert!(!app.api().get_delete_key_offered(), "可能刪到另一個成員的金鑰");
}

/// 已刪除的 Foo 留下金鑰後新增 foo。`moved`:後來又存了別的成員的金鑰,留下的項目已搬到 `Foo@spillway`。
fn leftover_key(moved: bool) {
    let app = start(if moved { "orphan-moved" } else { "orphan" }, &[api_member("bar")]);
    app.creds.put("keyring:spillway:Foo", KEY);
    if moved {
        app.creds.put("keyring:spillway:bar", "sk-test-other");
    }
    app.press("新增成員");
    app.type_in("名稱", "foo");
    assert_eq!(app.api().get_key_status(), "無法確認", "moved={moved}");
    assert!(app.api().get_cred_note().contains("帳號 Foo 的金鑰"), "{}", app.api().get_cred_note());
    app.press("套用");
    assert!(app.message().contains("帳號 Foo 的金鑰"), "{}", app.message());
    app.type_in("新金鑰", KEY2);
    app.press("套用");
    assert!(app.message().contains("帳號 Foo 的金鑰"), "{}", app.message());
    assert!(app.member("foo").is_none());
    assert!(app.creds.is("keyring:spillway:Foo", KEY), "使用者保留的金鑰不動");
    // 使用者在 Windows 認證管理員刪掉後就可以
    KeyringStore(app.creds.clone()).delete(&KeyringRef::parse("keyring:spillway:Foo").unwrap()).unwrap();
    app.type_in("新金鑰", KEY2);
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    assert!(app.creds.is("keyring:spillway:foo", KEY2));
    assert_eq!(app.api().get_key_status(), "已儲存");
}

#[test]
fn key_left_behind_by_a_deleted_member_differing_in_case_is_not_adopted() {
    leftover_key(false);
}

#[test]
fn key_left_behind_and_moved_to_the_compound_item_is_not_adopted() {
    leftover_key(true);
}

#[test]
fn key_of_another_account_is_not_offered_for_deletion() {
    let app = start("orphan-delete", &[api_member("foo")]);
    app.creds.put("keyring:spillway:Foo", KEY);
    app.creds.put("keyring:spillway:bar", "sk-test-other");
    app.select("foo");
    assert_eq!(app.api().get_key_status(), "無法確認");
    app.press("刪除");
    assert!(!app.api().get_delete_key_offered(), "讀到的是 Foo 的項目");
}

#[test]
fn name_cannot_be_edited_while_applying() {
    let app = start("busyname", &[]);
    app.press("新增成員");
    app.type_in("名稱", "a");
    app.get(AccessibleRole::Button, "套用").invoke_accessible_default_action();
    // 還沒處理 GUI 佇列:寫入的結果未回到畫面
    assert_eq!(app.get(AccessibleRole::TextInput, "名稱").accessible_enabled(), Some(false));
    app.settle();
    assert_eq!(app.message(), "已套用");
}

#[test]
fn typed_key_is_dropped_when_the_kind_changes_the_credential_mode() {
    let app = start("kindkey", &[]);
    app.press("新增成員");
    app.type_in("名稱", "b");
    app.type_in("新金鑰", KEY);
    app.pick("類型", "cli");
    app.pick("類型", "api");
    assert_eq!(app.value(AccessibleRole::TextInput, "新金鑰"), "", "換類型後輸入框是空的");
    app.type_in("名稱", "b");
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    assert!(app.creds.mem.targets().is_empty());
}

#[test]
fn failed_commit_after_the_key_was_written_is_reported() {
    let app = start("commit", &[api_member("a")]);
    fail_commit(&app, "UPDATE");
    app.select("a");
    app.press("更換…");
    app.type_in("新金鑰", KEY);
    app.press("套用");
    // 只更換金鑰:沒有別的設定要存,不能叫使用者再按一次
    assert!(app.message().starts_with("金鑰已更新"), "{}", app.message());
    assert!(!app.message().contains("再按一次"), "{}", app.message());
    assert!(app.creds.is("keyring:spillway:a", KEY));
    assert_eq!(app.api().get_key_status(), "已儲存");

    app.type_in("對外模型名", "edited");
    app.type_in("新金鑰", KEY2);
    app.press("套用");
    assert!(app.message().contains("成員設定未儲存,請再按一次「套用」"), "{}", app.message());
    assert!(app.creds.is("keyring:spillway:a", KEY2));
    assert_eq!(app.member("a").unwrap().model_name, "claude-sonnet-5-5");
    app.other.execute_batch("DROP TRIGGER t_boom").unwrap();
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    assert_eq!(app.member("a").unwrap().model_name, "edited");
}

#[test]
fn failed_commit_after_the_key_was_deleted_is_reported() {
    let app = start("commitdel", &[api_member("a")]);
    app.creds.put("keyring:spillway:a", KEY);
    fail_commit(&app, "DELETE");
    app.select("a");
    app.press("刪除");
    app.get(AccessibleRole::Checkbox, "同時刪除認證管理員中的金鑰(無法復原)").invoke_accessible_default_action();
    app.press("刪除成員");
    assert!(app.message().starts_with("金鑰已刪除,但成員未刪除"), "{}", app.message());
    assert!(app.member("a").is_some());
}

#[test]
fn key_taken_over_by_another_member_while_the_dialog_is_open_is_kept() {
    let app = start("recheck", &[api_member("a"), api_member("b")]);
    app.creds.put("keyring:spillway:a", KEY);
    app.select("a");
    app.press("刪除");
    app.get(AccessibleRole::Checkbox, "同時刪除認證管理員中的金鑰(無法復原)").invoke_accessible_default_action();
    app.other.execute("UPDATE deployments SET credential_ref = 'keyring:spillway:a' WHERE id = 'b'", []).unwrap();
    app.press("刪除成員");
    assert_eq!(app.message(), "已刪除成員 a;金鑰仍被其他成員使用,未刪除");
    assert!(app.creds.is("keyring:spillway:a", KEY));
}

#[test]
fn toggle_does_not_hide_a_change_made_elsewhere() {
    let app = start("togglebase", &[api_member("a")]);
    app.select("a");
    app.type_in("對外模型名", "mine");
    app.other.execute("UPDATE deployments SET model = 'outside'", []).unwrap();
    app.press("停用");
    app.press("套用");
    assert!(app.message().contains("已被別處修改"), "{}", app.message());
    assert_eq!(app.member("a").unwrap().model, "outside");
}

#[test]
fn key_pasted_into_an_ordinary_field_is_rejected_without_echo() {
    let app = start("pasted", &[]);
    app.press("新增成員");
    app.pick("供應商", "litellm");
    app.pick("模型", "其他(手動輸入)");
    let fields = [("名稱", "a"), ("對外模型名", "m"), ("LiteLLM provider", "openai"), ("模型 id", "x"), ("Tag", "t")];
    for (label, good) in fields {
        app.type_in(label, good);
    }
    for (label, good) in fields {
        app.type_in(label, KEY);
        app.press("套用");
        assert!(app.message().contains("疑似金鑰"), "{label}");
        assert!(!app.message().contains(KEY), "{label} 的訊息含金鑰");
        assert_eq!(app.count("deployments"), 0, "{label}");
        app.type_in(label, good);
    }
    app.assert_absent(KEY);
    app.press("套用");
    assert_eq!(app.message(), "已套用");
}

#[test]
fn existing_value_that_looks_like_a_key_does_not_block_other_edits() {
    // 別處(Python 版)寫入的成員:沒改的欄位不擋
    let m = Member { model_name: KEY.into(), tags: vec![KEY2.into()], ..api_member("sk-test-name") };
    let app = start("oldlook", &[m]);
    app.select("sk-test-name");
    app.type_in("Tag", &format!("{KEY2}, new"));
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    app.type_in("Tag", "sk-test-another");
    app.press("套用");
    assert!(app.message().contains("疑似金鑰"));
}

#[test]
fn commas_are_accepted_only_as_thousands_separators() {
    let app = start("thousands", &[api_member("a")]);
    app.select("a");
    for bad in ["1,5", "1,50", "1,0000", ",100", "1.5,000", "1234,567", "0,500", "0,125"] {
        app.type_in("上限(美元)", bad);
        app.press("套用");
        assert_eq!(app.message(), "上限必須是 0 以上的數字", "{bad}");
    }
    app.type_in("上限(美元)", "1,234.5");
    app.type_in("Context 長度", "1,5");
    app.press("套用");
    assert_eq!(app.message(), "Context 長度必須是正整數");
    app.type_in("Context 長度", "200,000");
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    let m = app.member("a").unwrap();
    assert_eq!(m.budget.unwrap().limit_amount, Some(1234.5));
    assert_eq!(m.capabilities["ctx"], json!(200000));
}

#[test]
fn delete_dialog_closes_when_the_member_is_deleted_elsewhere() {
    let app = start("gone", &[api_member("a")]);
    app.select("a");
    app.press("刪除");
    assert_eq!(app.api().get_dialog(), MembersDialogKind::Delete);
    members::delete(&app.other, "a").unwrap();
    app.press("重新整理");
    assert_eq!(app.api().get_dialog(), MembersDialogKind::None);
    assert_eq!(app.message(), "成員 a 已被刪除");
}

#[test]
fn tags_containing_a_comma_are_noted_before_editing() {
    let mut m = api_member("a");
    m.tags = vec!["x,y".into(), "z".into()];
    let app = start("comma", &[m, api_member("b")]);
    let note = "有 tag 本身含逗號:不改此欄會原樣保留,修改後會被拆開";
    app.select("a");
    assert!(app.find(AccessibleRole::Text, note).is_some());
    app.select("b");
    assert!(app.find(AccessibleRole::Text, note).is_none());
}

#[test]
fn renaming_leaves_the_params_text_untouched() {
    let app = start("rawparams", &[api_member("a")]);
    // 這些數字經 serde_json 再解析一次會改變
    let raw = r#"{"x":   8.447179488895175e-08, "n": 981981992580278057578890447302}"#;
    app.other.execute("UPDATE deployments SET params = ?1", [raw]).unwrap();
    app.press("重新整理");
    app.select("a");
    app.type_in("對外模型名", "renamed");
    app.press("套用");
    assert_eq!(app.message(), "已套用");
    let got: String = app.other.query_row("SELECT params FROM deployments", [], |r| r.get(0)).unwrap();
    assert_eq!(got, raw);
}

#[test]
fn arrow_keys_work_after_clicking_a_row() {
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    let app = start("arrows", &three());
    let row = app.get(AccessibleRole::ListItem, "my-claude");
    let (p, s) = (row.absolute_position(), row.size());
    let position = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
    app.ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    app.ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    app.ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    app.settle();
    assert_eq!(app.api().get_selected(), "my-claude");
    app.key(Key::DownArrow);
    assert_eq!(app.api().get_selected(), "main-api");
    app.key(Key::UpArrow);
    assert_eq!(app.api().get_selected(), "my-claude");
}

#[test]
fn form_fits_the_default_window_width() {
    let app = start("width", &[Member { id: "a-rather-long-member-name".into(), ..api_member("x") }]);
    app.other
        .execute_batch("INSERT INTO cooldowns VALUES ('a-rather-long-member-name', '2999-12-07T10:00:00Z', 'quota_exhausted');")
        .unwrap();
    app.ui.window().set_size(LogicalSize::new(1040.0, 700.0));
    app.press("重新整理");
    app.select("a-rather-long-member-name");
    assert!(app.api().get_detail().contains("冷卻至"), "{}", app.api().get_detail());
    for e in ElementHandle::query_from_window(&app.ui) {
        let right = e.absolute_position().x + e.size().width;
        assert!(e.accessible_role().is_none() || right <= 1040.5, "{:?} 超出視窗:{right}", e.accessible_label());
    }
}

/// T7 L4:真實的 `spillway-desktop.exe`、暫存資料目錄、真實的 Windows 認證管理員(只用 `spillway-test-<隨機>` 服務)。
/// 產物在 `artifacts/chg-20261207-01/`。執行時會在桌面開啟視窗並截圖,執行前先確認畫面空閒。
#[cfg(windows)]
mod real_exe {
    use super::*;
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    use spillway_platform::credentials::WindowsCredentials;

    const TITLE: &str = "Spillway 溢流閘";
    /// 走訪與截圖沿用 spillway-desktop-e2e 的腳本(唯讀引用)。
    const UIA: &str = include_str!("../../spillway-desktop-e2e/src/uia.ps1");
    /// 該腳本沒有「選取清單項目」與「填值」。這裡只用 UIA 的 pattern,不移動滑鼠、不送按鍵;要填的值由 stdin 傳入。
    const ACT: &str = r#"param([string]$Action, [string]$Title, [string]$Name)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$AE = [System.Windows.Automation.AutomationElement]
$S = [System.Windows.Automation.TreeScope]
$win = $AE::RootElement.FindFirst($S::Children, (New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $Title)))
if (-not $win) { throw "window not found" }
if ($Action -eq "maximize") {
  $win.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState("Maximized")
  exit 0
}
$pattern = switch ($Action) {
  "press" { [System.Windows.Automation.InvokePattern]::Pattern }
  "select" { [System.Windows.Automation.SelectionItemPattern]::Pattern }
  "set" { [System.Windows.Automation.ValuePattern]::Pattern }
}
$cond = New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $Name)
for ($i = 0; $i -lt 40; $i++) {
  foreach ($el in $win.FindAll($S::Descendants, $cond)) {
    $p = $null
    if ($el.Current.IsEnabled -and $el.TryGetCurrentPattern($pattern, [ref]$p)) {
      switch ($Action) {
        "press" { $p.Invoke() }
        "select" { $p.Select() }
        "set" { $p.SetValue([Console]::In.ReadToEnd()) }
      }
      exit 0
    }
  }
  Start-Sleep -Milliseconds 250
}
throw "no enabled element with that pattern: $Action $Name"
"#;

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

    /// 結束時(含失敗)刪除測試用的認證項目。
    struct TestCred(KeyringRef);
    impl Drop for TestCred {
        fn drop(&mut self) {
            let _ = WindowsCredentials.remove(self.0.primary_target());
            let _ = WindowsCredentials.remove(&self.0.compound_target());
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

    fn files(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() { files(&p, out) } else { out.push(p) }
        }
    }

    #[test]
    #[ignore = "會在桌面開啟視窗並使用真實的認證管理員(測試專用項目);以 --ignored 執行"]
    fn real_exe_select_replace_key_disable_and_delete() {
        let nonce = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        );
        let scratch = Scratch(home("exe"));
        let data = scratch.0.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let (uia, act) = (script(&scratch.0, "uia.ps1", UIA), script(&scratch.0, "act.ps1", ACT));
        let art = Path::new("../../../artifacts/chg-20261207-01");
        std::fs::create_dir_all(art).unwrap();
        // .NET Framework 的 Image.Save 不接受 `\\?\` 前綴
        let art = PathBuf::from(std::fs::canonicalize(art).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_owned());

        let reference = format!("keyring:spillway-test-{nonce}:main-api");
        let cred = TestCred(KeyringRef::parse(&reference).unwrap());
        let store = KeyringStore(WindowsCredentials);
        store.set(&cred.0, &Secret::new(KEY.into())).unwrap();
        let db = db::open(&data.join(db::DB_FILENAME)).unwrap();
        for mut m in three() {
            if m.id == "main-api" {
                m.credential_ref = Some(reference.clone());
            }
            members::insert(&db, &m, members::modules()).unwrap();
        }

        let exe = std::env::current_exe().unwrap();
        let exe = exe.ancestors().skip(1).map(|d| d.join("spillway-desktop.exe")).find(|p| p.is_file()).expect("找不到 spillway-desktop.exe");
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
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
        wait("閘道就緒", || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());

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
        let load = |id: &str| members::load(&db, id).unwrap().map(|s| s.member);

        walk("啟動");
        press("成員");
        let mut text = String::new();
        wait("成員清單", || {
            text = walk("成員清單");
            text.contains("\"qwen\"")
        });
        for id in ["my-claude", "main-api", "qwen"] {
            assert!(text.contains(&format!("ListItem \"{id}\"")), "清單沒有 {id}");
        }
        shot("members-list.png");

        // 選取,更換真實認證管理員中的金鑰
        powershell(&act, &["select", TITLE, "main-api"], "");
        shot("members-selected.png");
        // 憑證卡在預設高度下要捲動才看得到;畫面外的元件不在 UIA 樹中
        powershell(&act, &["maximize", TITLE, ""], "");
        wait("金鑰狀態", || walk("選取 main-api").contains("\"已儲存\""));
        press("更換…");
        powershell(&act, &["set", TITLE, "新金鑰"], KEY2);
        shot("members-edit.png");
        press("套用");
        let is_new = || store.get(&cred.0).unwrap().is_some_and(|s| s.expose() == KEY2);
        wait("認證管理員的金鑰已更換", is_new);
        wait("已套用", || walk("套用後").contains("\"已套用\""));
        assert!(WindowsCredentials.read(&cred.0.compound_target()).unwrap().is_none(), "舊金鑰的副本還在");
        assert_eq!(load("main-api").unwrap().credential_ref.as_deref(), Some(reference.as_str()));

        // 停用
        press("停用");
        wait("停用寫入資料庫", || !load("main-api").unwrap().enabled);

        // 刪除(預設不刪金鑰)
        press("刪除");
        wait("刪除確認", || walk("刪除確認").contains("\"刪除成員\""));
        shot("members-delete.png");
        press("刪除成員");
        wait("刪除寫入資料庫", || load("main-api").is_none());
        assert!(load("my-claude").is_some() && load("qwen").is_some());
        assert!(is_new(), "沒勾選時金鑰要保留");
        walk("刪除後");

        drop(app.0.stdin.take());
        let mut code = None;
        wait("程式結束", || {
            code = app.0.try_wait().unwrap();
            code.is_some()
        });
        assert_eq!(code.unwrap().code(), Some(0));

        // 元件樹與資料目錄都找不到假金鑰
        assert!(!log.contains(KEY) && !log.contains(KEY2), "元件樹含金鑰");
        drop(db);
        let mut all = Vec::new();
        files(&data, &mut all);
        assert!(!all.is_empty());
        for p in all {
            let bytes = std::fs::read(&p).unwrap();
            for k in [KEY, KEY2] {
                let wide: Vec<u8> = k.encode_utf16().flat_map(u16::to_le_bytes).collect();
                let hit = |n: &[u8]| bytes.windows(n.len()).any(|w| w == n);
                assert!(!hit(k.as_bytes()) && !hit(&wide), "{} 含金鑰", p.display());
            }
        }
    }
}
