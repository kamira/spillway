//! D-4 MCP 設定的控制器(CHG-20261207-03 T5)。歸屬:D-4 MCP 設定 的分頁 CHG——只有該 CHG 修改本檔。
//!
//! 設定內容由 `spillway_core::store::mcp` 產生;群組名稱經資料服務查詢。系統對話框與專案資料夾的檔案讀寫都不在
//! GUI 執行緒([`crate::dialogs`]、[`Runner`]),結果回到 GUI 執行緒後以 `with_current` 找到本控制器。寫入只有一條路:
//! 預覽(`replan`)→ 使用者按「寫入」→ [`mcp::apply`]。既有檔案的內容不進日誌。

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use serde_json::Value;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use spillway_core::store::catalog;
use spillway_core::store::mcp::{self, DiffKind, Format, Severity, StdioCommand, Tool, Variant, WriteError, WritePlan};

use super::{PageContext, PageController, PageId};
use crate::data::{DataService, Domain};
use crate::dialogs::{self, DialogResult, Filters};
use crate::settings::SettingsFile;
use crate::view::GatewayStatus;
use crate::{MainWindow, McpApi, McpDiffLine, McpNote, McpReferenceApi, McpReferenceRow, McpReferenceWindow, ViewState};

const NO_ENDPOINT: &str = "此版閘道尚未提供 MCP 端點,無法取得連線狀態";
/// 單行差異的顯示上限(字元)。既有檔案可能是一整行 JSON,過長的文字會卡住排版。
const MAX_LINE: usize = 20_000;

/// 在背景執行;回傳的閉包在 GUI 執行緒執行。
pub type Job = Box<dyn FnOnce() -> Box<dyn FnOnce() + Send> + Send>;
pub type Runner = Rc<dyn Fn(Job)>;

pub type Picked = Box<dyn FnOnce(DialogResult) + Send>;

/// 系統的檔案對話框;立即返回,結果以 `done` 回到 GUI 執行緒(契約同 [`crate::dialogs`])。測試以假物件代替。
pub trait McpDialogs {
    fn pick_folder(&self, initial: Option<&Path>, done: Picked);
    fn save_file(&self, default_name: &str, done: Picked);
}

struct SystemDialogs;

impl McpDialogs for SystemDialogs {
    fn pick_folder(&self, initial: Option<&Path>, done: Picked) {
        dialogs::pick_folder("選擇專案資料夾", initial, done);
    }
    fn save_file(&self, default_name: &str, done: Picked) {
        let filters: Filters = if default_name.ends_with(".toml") {
            &[("TOML 檔案 (*.toml)", "*.toml"), ("所有檔案 (*.*)", "*.*")]
        } else {
            &[("JSON 檔案 (*.json)", "*.json"), ("所有檔案 (*.*)", "*.*")]
        };
        dialogs::save_file("另存 MCP 設定", default_name, filters, done);
    }
}

fn thread_runner() -> Runner {
    Rc::new(|job| {
        std::thread::spawn(move || {
            let done = job();
            let _ = slint::invoke_from_event_loop(done);
        });
    })
}

/// 桌面執行檔旁的 `spillway-rs.exe`(決策 4)。
fn bridge_command() -> StdioCommand {
    let exe = std::env::current_exe().unwrap_or_default();
    let command = exe.with_file_name(format!("spillway-rs{}", std::env::consts::EXE_SUFFIX));
    StdioCommand { command: command.to_string_lossy().into_owned(), args_prefix: vec![] }
}

struct Inner {
    dialogs: Rc<dyn McpDialogs>,
    run: Runner,
    stdio: StdioCommand,
    stdio_missing: bool,
    data: RefCell<Option<DataService>>,
    prefs: RefCell<Option<Rc<RefCell<SettingsFile>>>>,
    running_port: Cell<Option<u16>>,
    group: RefCell<String>,
    tool: Cell<usize>,
    variant_index: Cell<usize>,
    variant: RefCell<Option<Variant>>,
    folder: RefCell<Option<PathBuf>>,
    plan: RefCell<Option<Arc<WritePlan>>>,
    /// 預覽的序號:只接受最後一次要求的結果。
    seq: Cell<u64>,
    reference: RefCell<Reference>,
}

pub struct McpController {
    inner: Rc<Inner>,
}

type Current = (slint::Weak<MainWindow>, Rc<Inner>);

thread_local! {
    /// 背景結果(必須是 `Send`)回到 GUI 執行緒後由此找到控制器。
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
}

fn with_current(f: impl FnOnce(&MainWindow, &Inner)) {
    let cur = CURRENT.with(|c| c.borrow().clone());
    if let Some((w, inner)) = cur
        && let Some(ui) = w.upgrade()
    {
        f(&ui, &inner);
    }
}

impl Default for McpController {
    fn default() -> Self {
        McpController::with_parts(Rc::new(SystemDialogs), thread_runner(), bridge_command())
    }
}

impl McpController {
    /// 測試以假的對話框與手動執行的背景工作建立。
    pub fn with_parts(dialogs: Rc<dyn McpDialogs>, run: Runner, stdio: StdioCommand) -> McpController {
        McpController {
            inner: Rc::new(Inner {
                dialogs,
                run,
                stdio_missing: !Path::new(&stdio.command).is_file(),
                stdio,
                data: RefCell::default(),
                prefs: RefCell::default(),
                running_port: Cell::default(),
                group: RefCell::new(mcp::ALL_GROUP.to_owned()),
                tool: Cell::default(),
                variant_index: Cell::default(),
                variant: RefCell::default(),
                folder: RefCell::default(),
                plan: RefCell::default(),
                seq: Cell::default(),
                reference: RefCell::default(),
            }),
        }
    }

    /// 開啟寫入對話框並預覽 `dir`。
    pub fn choose_folder(&self, ui: &MainWindow, dir: PathBuf) {
        self.inner.choose_folder(ui, dir);
    }

    /// 已建立的介面參考視窗。
    pub fn reference_window(&self) -> Option<McpReferenceWindow> {
        self.inner.reference_window()
    }
}

impl PageController for McpController {
    fn id(&self) -> PageId {
        PageId::Mcp
    }

    fn attach(&self, ui: &MainWindow, ctx: &PageContext) {
        let inner = &self.inner;
        *inner.data.borrow_mut() = ctx.data.clone();
        *inner.prefs.borrow_mut() = Some(ctx.prefs.clone());
        CURRENT.with(|c| *c.borrow_mut() = Some((ui.as_weak(), inner.clone())));

        let api = ui.global::<McpApi>();
        api.set_tools(strings(Tool::ALL.iter().map(|t| t.title().into())));
        api.set_connection_text(NO_ENDPOINT.into());
        api.on_retry(|| with_current(|ui, c| c.load_groups(ui)));
        api.on_group_selected(|i| with_current(|ui, c| c.select_group(ui, i)));
        api.on_tool_selected(|i| {
            with_current(|ui, c| {
                c.tool.set((i.max(0) as usize).min(Tool::ALL.len() - 1));
                c.select_variant(ui, 0);
            });
        });
        api.on_variant_selected(|i| with_current(|ui, c| c.select_variant(ui, i)));
        api.on_save_as(|| with_current(|ui, c| c.save_as(ui)));
        api.on_write(|| with_current(|ui, c| c.write(ui)));
        api.on_open_reference(|| with_current(|ui, c| c.open_reference(ui)));
        api.on_browse(|| with_current(|ui, c| c.pick_folder(ui)));
        api.on_confirm(|| with_current(|ui, c| c.confirm(ui)));
        api.on_cancel(|| with_current(|ui, c| c.close_dialog(ui)));
        inner.render(ui);
    }

    fn on_shown(&self, ui: &MainWindow) {
        self.inner.render(ui); // D-6 可能改了埠號
        self.inner.load_groups(ui);
    }

    fn on_data_changed(&self, ui: &MainWindow, domain: Domain) {
        if domain == Domain::Routes {
            self.inner.load_groups(ui);
            self.inner.load_reference();
        }
    }

    fn on_gateway_status(&self, ui: &MainWindow, status: &GatewayStatus) {
        let port = match status {
            GatewayStatus::Running { addr } | GatewayStatus::Paused { addr } => Some(addr.port()),
            _ => None,
        };
        self.inner.running_port.set(port);
        self.inner.render(ui);
        self.inner.load_reference();
    }
}

impl Inner {
    fn port(&self) -> u16 {
        let saved = || self.prefs.borrow().as_ref().map_or(0, |p| p.borrow().values.port);
        self.running_port.get().unwrap_or_else(saved)
    }

    fn say(&self, ui: &MainWindow, text: &str, error: bool) {
        let api = ui.global::<McpApi>();
        api.set_message(text.into());
        api.set_message_error(error);
    }

    // ------------------------------------------------------------ 選取與內容

    fn load_groups(&self, ui: &MainWindow) {
        let Some(data) = self.data.borrow().clone() else {
            let api = ui.global::<McpApi>();
            api.set_state(ViewState::Empty);
            api.set_state_message("沒有資料庫,無法列出群組".into());
            return;
        };
        data.query(
            |conn| Ok(catalog::groups(conn)?.into_iter().map(|g| g.name).collect::<Vec<String>>()),
            |result| {
                with_current(|ui, c| match result {
                    Ok(names) => c.set_groups(ui, names),
                    Err(e) => {
                        let api = ui.global::<McpApi>();
                        api.set_state(ViewState::Error);
                        api.set_state_message(format!("讀取群組失敗:{e}").into());
                    }
                });
            },
        );
    }

    fn set_groups(&self, ui: &MainWindow, names: Vec<String>) {
        let api = ui.global::<McpApi>();
        let mut all = vec![SharedString::from(mcp::ALL_GROUP)];
        all.extend(names.iter().filter(|n| *n != mcp::ALL_GROUP).map(SharedString::from));
        let current = self.group.borrow().clone();
        let found = all.iter().position(|g| *g == current);
        if !api.get_groups().iter().eq(all.iter().cloned()) {
            api.set_groups(strings(all.into_iter()));
        }
        api.set_group_index(found.unwrap_or(0) as i32);
        api.set_state(ViewState::Ready);
        if found.is_none() {
            *self.group.borrow_mut() = mcp::ALL_GROUP.to_owned();
            self.say(ui, &format!("群組「{current}」已不存在,改用 {}", mcp::ALL_GROUP), true);
            self.render(ui);
        }
    }

    fn select_group(&self, ui: &MainWindow, index: i32) {
        let api = ui.global::<McpApi>();
        let Some(name) = api.get_groups().row_data(index.max(0) as usize) else { return };
        api.set_group_index(index);
        *self.group.borrow_mut() = name.into();
        self.say(ui, "", false);
        self.render(ui);
    }

    fn select_variant(&self, ui: &MainWindow, index: i32) {
        self.variant_index.set(index.max(0) as usize);
        self.say(ui, "", false);
        self.render(ui);
    }

    /// 依目前的群組、工具、放置方式與埠號重新產生畫面。
    fn render(&self, ui: &MainWindow) {
        let api = ui.global::<McpApi>();
        let tool = Tool::ALL[self.tool.get()];
        let config = mcp::config(tool, &self.group.borrow(), self.port(), &self.stdio);
        let index = self.variant_index.get().min(config.variants.len() - 1);
        self.variant_index.set(index);
        let variant = config.variants[index].clone();

        api.set_tool_index(self.tool.get() as i32);
        let labels: Vec<SharedString> = config.variants.iter().map(|v| v.label.into()).collect();
        if !api.get_variants().iter().eq(labels.iter().cloned()) {
            api.set_variants(strings(labels.into_iter()));
        }
        api.set_variant_index(index as i32);
        api.set_content(variant.content.as_str().into());
        api.set_filename(variant.filename.unwrap_or_default().into());
        api.set_can_save(variant.filename.is_some());
        api.set_can_write(mcp::writable(&variant));
        api.set_notes(ModelRc::new(VecModel::from(self.notes(&config.notes, &variant))));

        let changed = self.variant.borrow().as_ref() != Some(&variant);
        *self.variant.borrow_mut() = Some(variant);
        // 對話框開著時內容變了(例如閘道換埠):舊的預覽作廢,要求重新確認
        if changed && api.get_dialog_open() && !api.get_writing() {
            self.replan(ui, "設定內容已更新,請確認新的差異");
        }
    }

    fn notes(&self, core: &[mcp::Note], variant: &Variant) -> Vec<McpNote> {
        let note = |warn, text: &str| McpNote { warn, text: text.into() };
        let mut out = vec![
            note(true, "此版閘道尚未提供 MCP 端點,用戶端套用設定後還不能連線。"),
            note(false, "token 由環境變數 SPILLWAY_TOKEN 提供,設定檔不含明文。"),
        ];
        // `variants[1]` 是 HTTP 介面的欄位名,畫面上改成放置方式的名稱
        out.extend(core.iter().map(|n| {
            note(n.severity == Severity::Warn, &n.text.replace("variants[1](stdio)", "放置方式的 stdio 選項"))
        }));
        if variant.format == Format::Command {
            out.push(note(false, "命令含單引號時,請在 PowerShell 或 Git Bash 執行,不要用 cmd.exe。"));
        }
        if self.stdio_missing && variant.content.contains("mcp-stdio") {
            out.push(note(true, &format!("找不到橋接執行檔 {}。", self.stdio.command)));
        }
        if mcp::writable(variant) {
            out.push(note(false, "寫入前會顯示與既有檔案合併後的差異,確認後才寫入。"));
        }
        out
    }

    // ------------------------------------------------------------ 另存新檔

    fn save_as(&self, ui: &MainWindow) {
        let Some(v) = self.variant.borrow().clone() else { return };
        let Some(name) = v.filename else { return };
        if !self.begin_system_dialog(ui) {
            return;
        }
        self.dialogs.save_file(
            name,
            Box::new(move |picked| {
                with_current(|ui, c| match picked {
                    Ok(Some(path)) => c.save_to(path, v.content),
                    Ok(None) => ui.global::<McpApi>().set_busy(false),
                    Err(e) => {
                        ui.global::<McpApi>().set_busy(false);
                        c.say(ui, &format!("無法另存新檔:{e}"), true);
                    }
                });
            }),
        );
    }

    fn save_to(&self, path: PathBuf, content: String) {
        (self.run)(Box::new(move || {
            let result = mcp::save_copy(&path, &content);
            Box::new(move || {
                with_current(|ui, c| {
                    ui.global::<McpApi>().set_busy(false);
                    match result {
                        Ok(()) => c.say(ui, &format!("已儲存 {}", path.display()), false),
                        Err(e) => c.say(ui, &e.to_string(), true),
                    }
                });
            })
        }));
    }

    /// 系統對話框一次只開一個。
    fn begin_system_dialog(&self, ui: &MainWindow) -> bool {
        let api = ui.global::<McpApi>();
        if api.get_busy() {
            return false;
        }
        api.set_busy(true);
        self.say(ui, "", false);
        true
    }

    // ------------------------------------------------------------ 寫入專案資料夾

    fn write(&self, ui: &MainWindow) {
        let folder = self.folder.borrow().clone();
        match folder {
            Some(dir) => self.choose_folder(ui, dir),
            None => self.pick_folder(ui),
        }
    }

    fn pick_folder(&self, ui: &MainWindow) {
        if !self.begin_system_dialog(ui) {
            return;
        }
        let initial = self.folder.borrow().clone();
        // 從寫入對話框的「瀏覽…」開啟時,對話框若先被取消,選到的資料夾就不再使用
        let from_dialog = ui.global::<McpApi>().get_dialog_open();
        self.dialogs.pick_folder(
            initial.as_deref(),
            Box::new(move |picked| {
                with_current(|ui, c| {
                    let api = ui.global::<McpApi>();
                    api.set_busy(false);
                    if from_dialog && !api.get_dialog_open() {
                        return;
                    }
                    match picked {
                        Ok(Some(dir)) => c.choose_folder(ui, dir),
                        Ok(None) => {}
                        Err(e) => {
                            let text = format!("無法選擇資料夾:{e}");
                            if from_dialog {
                                api.set_dialog_error(text.into());
                            } else {
                                c.say(ui, &text, true);
                            }
                        }
                    }
                });
            }),
        );
    }

    fn choose_folder(&self, ui: &MainWindow, dir: PathBuf) {
        let api = ui.global::<McpApi>();
        if api.get_writing() {
            return;
        }
        api.set_folder(dir.to_string_lossy().as_ref().into());
        *self.folder.borrow_mut() = Some(dir);
        if !api.get_dialog_open() {
            api.set_backup(true);
            self.say(ui, "", false);
            api.set_dialog_open(true);
        }
        self.replan(ui, "");
    }

    /// 重新讀取既有檔案並算出差異;結果回來之前不能寫入。
    fn replan(&self, ui: &MainWindow, notice: &str) {
        let api = ui.global::<McpApi>();
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        *self.plan.borrow_mut() = None;
        api.set_can_confirm(false);
        api.set_diff(ModelRc::default());
        api.set_diff_title("讀取中…".into());
        api.set_dialog_notice(notice.into());
        api.set_dialog_error("".into());
        api.set_backup_name("".into());
        let (Some(dir), Some(variant)) = (self.folder.borrow().clone(), self.variant.borrow().clone()) else { return };
        let rel = variant.path.unwrap_or_default();
        let tool = Tool::ALL[self.tool.get()].title();
        api.set_dialog_intro(
            format!("將 {tool} 的設定合併到專案的 {rel}。既有的其他伺服器會保留;請確認下方的差異後再寫入。").into(),
        );
        let group = self.group.borrow().clone();
        (self.run)(Box::new(move || {
            let result = mcp::plan_write(&dir, &group, &variant);
            Box::new(move || {
                with_current(|ui, c| {
                    if c.seq.get() == seq {
                        c.show_plan(ui, rel, result);
                    }
                });
            })
        }));
    }

    fn show_plan(&self, ui: &MainWindow, rel: &str, result: Result<WritePlan, WriteError>) {
        let api = ui.global::<McpApi>();
        let plan = match result {
            Ok(p) => p,
            Err(e) => {
                api.set_diff_title(format!("差異 · {rel}").into());
                let e = SharedString::from(e.to_string());
                // 寫入被拒絕後重新預覽,原因相同時只顯示一次
                if api.get_dialog_notice() == e {
                    api.set_dialog_notice("".into());
                }
                api.set_dialog_error(e);
                return;
            }
        };
        let removed = if plan.removed > 0 { format!("、-{} 行", plan.removed) } else { String::new() };
        api.set_diff_title(format!("差異 · {rel}(+{} 行{removed})", plan.added).into());
        api.set_diff(ModelRc::new(VecModel::from(plan.diff.iter().map(diff_row).collect::<Vec<_>>())));
        if plan.unchanged() {
            api.set_dialog_notice("已是最新:檔案已含相同設定,不需要寫入".into());
            return;
        }
        api.set_backup_name(plan.backup_name.as_deref().unwrap_or_default().into());
        api.set_can_confirm(true);
        *self.plan.borrow_mut() = Some(Arc::new(plan));
    }

    fn confirm(&self, ui: &MainWindow) {
        let api = ui.global::<McpApi>();
        let Some(plan) = self.plan.borrow_mut().take() else { return };
        let backup = api.get_backup();
        api.set_can_confirm(false);
        api.set_writing(true);
        (self.run)(Box::new(move || {
            let result = mcp::apply(&plan, backup);
            Box::new(move || {
                with_current(|ui, c| {
                    ui.global::<McpApi>().set_writing(false);
                    match result {
                        Ok(done) => {
                            c.close_dialog(ui);
                            let saved = done.backup.map_or(String::new(), |b| format!(";原檔備份為 {}", b.display()));
                            c.say(ui, &format!("已寫入 {}{saved}", done.path.display()), false);
                        }
                        // 檔案被改過或寫入失敗:重新讀取,要求再次確認
                        Err(e) => c.replan(ui, &e.to_string()),
                    }
                });
            })
        }));
    }

    fn close_dialog(&self, ui: &MainWindow) {
        let api = ui.global::<McpApi>();
        self.seq.set(self.seq.get() + 1);
        *self.plan.borrow_mut() = None;
        api.set_can_confirm(false);
        api.set_diff(ModelRc::default());
        api.set_dialog_open(false);
    }
}

fn strings(items: impl Iterator<Item = SharedString>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.collect::<Vec<_>>()))
}

fn diff_row(l: &mcp::DiffLine) -> McpDiffLine {
    let kind = match l.kind {
        DiffKind::Context => 0,
        DiffKind::Added => 1,
        DiffKind::Removed => 2,
        DiffKind::Omitted => 3,
    };
    let text = match l.text.char_indices().nth(MAX_LINE) {
        Some((end, _)) => format!("{}…(此行過長,其餘未顯示)", &l.text[..end]),
        None => l.text.clone(),
    };
    McpDiffLine { kind, text: text.into() }
}

// ---------------------------------------------------------------- 介面參考(T6)

pub struct RefItem {
    pub name: String,
    /// 純文字內容;畫面顯示與「複製」都用這一份。
    pub text: String,
}

pub struct RefCategory {
    pub title: &'static str,
    pub items: Vec<RefItem>,
}

/// 把 [`mcp::catalog`] 的 JSON 轉成索引與內容(決策 14)。
pub fn reference(catalog: &Value) -> Vec<RefCategory> {
    let s = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap_or_default();
    let words = |v: &Value| list(v).iter().map(s).collect::<Vec<_>>().join(" ");
    let item = |name: &str, text: String| RefItem { name: name.to_owned(), text };

    let c = &catalog["connection"];
    let groups: Vec<String> = list(&c["groups"]).iter().map(|g| format!("{}  {}", s(&g["name"]), s(&g["url"]))).collect();
    let (auth, stdio) = (&c["auth"], &c["stdio"]);
    let connection = vec![
        item(
            "端點 URL 與傳輸",
            format!("傳輸:{}\n端點:{}\n\n各群組的端點:\n{}", s(&c["transport"]), s(&c["url"]), groups.join("\n")),
        ),
        item(
            "驗證(Bearer token)",
            format!("{}: {}\n\ntoken 由環境變數 {} 提供。", s(&auth["header"]), s(&auth["value"]), s(&auth["env"])),
        ),
        item(
            "stdio 橋接",
            format!(
                "{}\n\n{} {}\n\n環境變數:{}",
                s(&stdio["description"]),
                s(&stdio["command"]),
                words(&stdio["args"]),
                words(&stdio["env"])
            ),
        ),
    ];
    let e = &catalog["errors"];
    let lines = |v: &[Value], head: &dyn Fn(&Value) -> String| {
        v.iter().map(|x| format!("{}\n  {}", head(x), s(&x["description"]))).collect::<Vec<_>>().join("\n\n")
    };
    let tools = list(&catalog["tools"]).into_iter().map(|t| {
        // `ask` 以外的工具不呼叫成員,只會回參數錯誤與內部錯誤(依 Python 版 `api/mcp/tools.py`)
        let mut errors = list(&e["tool"]);
        errors.retain(|x| t["name"] == "ask" || x["code"] == "validation_error" || x["code"] == "internal_error");
        let text = format!(
            "{}\n\ninputSchema\n{}\n\noutputSchema\n{}\n\n可能的錯誤碼\n{}",
            s(&t["description"]),
            pretty(&t["inputSchema"]),
            pretty(&t["outputSchema"]),
            lines(&errors, &|x| s(&x["code"]))
        );
        item(&s(&t["name"]), text)
    });
    let notifications = list(&catalog["notifications"])
        .into_iter()
        .map(|n| item(&s(&n["method"]), format!("{}\n\n送達條件:{}", s(&n["description"]), s(&n["delivery"]))));
    let errors = vec![
        item("HTTP", lines(&list(&e["http"]), &|x| format!("{} {}", s(&x["status"]), s(&x["code"])))),
        item("工具", lines(&list(&e["tool"]), &|x| s(&x["code"]))),
        item("傳輸層", lines(&list(&e["sdk_transport"]), &|x| format!("{} {}", s(&x["status"]), s(&x["message"])))),
    ];
    vec![
        RefCategory { title: "連線", items: connection },
        RefCategory { title: "工具", items: tools.collect() },
        RefCategory { title: "通知", items: notifications.collect() },
        RefCategory { title: "錯誤碼", items: errors },
    ]
}

/// 介面參考視窗的狀態。視窗第一次開啟時建立,之後只顯示或隱藏,所以只會有一個。
struct Reference {
    window: Option<McpReferenceWindow>,
    group: String,
    categories: Vec<RefCategory>,
    expanded: [bool; 4],
    /// (分類, 項目)
    selected: (usize, usize),
    /// 最近一次查詢的編號;較舊的結果丟棄。
    seq: u64,
}

impl Default for Reference {
    fn default() -> Self {
        Reference {
            window: None,
            group: mcp::ALL_GROUP.to_owned(),
            categories: vec![],
            expanded: [true, true, false, false],
            selected: (0, 0),
            seq: 0,
        }
    }
}

impl Inner {
    fn reference_window(&self) -> Option<McpReferenceWindow> {
        self.reference.borrow().window.as_ref().map(|w| w.clone_strong())
    }

    fn open_reference(&self, ui: &MainWindow) {
        let w = match self.reference_window() {
            Some(w) => w,
            None => match McpReferenceWindow::new() {
                Ok(w) => {
                    self.wire_reference(&w);
                    w
                }
                Err(e) => return self.say(ui, &format!("無法開啟介面參考:{e}"), true),
            },
        };
        if !w.window().is_visible() {
            self.reference.borrow_mut().group = self.group.borrow().clone();
        }
        if let Err(e) = w.show() {
            return self.say(ui, &format!("無法開啟介面參考:{e}"), true);
        }
        w.window().set_minimized(false);
        self.load_reference();
    }

    fn wire_reference(&self, w: &McpReferenceWindow) {
        let api = w.global::<McpReferenceApi>();
        api.on_group_selected(|i| {
            with_current(|_, c| {
                let Some(w) = c.reference_window() else { return };
                let name = w.global::<McpReferenceApi>().get_groups().row_data(i.max(0) as usize);
                if let Some(name) = name {
                    c.reference.borrow_mut().group = name.into();
                    c.load_reference();
                }
            });
        });
        api.on_row_clicked(|category, item| {
            with_current(|_, c| {
                let category = (category.max(0) as usize).min(3);
                {
                    let mut r = c.reference.borrow_mut();
                    match usize::try_from(item) {
                        Ok(i) => r.selected = (category, i),
                        Err(_) => r.expanded[category] = !r.expanded[category],
                    }
                }
                c.show_reference();
            });
        });
        api.on_step(|delta| {
            with_current(|_, c| {
                c.reference.borrow_mut().step(delta);
                c.show_reference();
            });
        });
        api.on_retry(|| with_current(|_, c| c.load_reference()));
        let weak = w.as_weak();
        api.on_close(move || {
            if let Some(w) = weak.upgrade() {
                let _ = w.hide();
            }
        });
        self.reference.borrow_mut().window = Some(w.clone_strong());
    }

    /// 視窗開著時重新查詢目錄;群組已刪除時改用 `all`。
    fn load_reference(&self) {
        let Some(w) = self.reference_window().filter(|w| w.window().is_visible()) else { return };
        let Some(data) = self.data.borrow().clone() else {
            w.global::<McpReferenceApi>().set_state(ViewState::Empty);
            return;
        };
        let (group, seq) = {
            let mut r = self.reference.borrow_mut();
            r.seq += 1;
            (r.group.clone(), r.seq)
        };
        let port = self.port();
        data.query(
            move |conn| {
                let group = if mcp::group_exists(conn, &group)? { group } else { mcp::ALL_GROUP.to_owned() };
                Ok((mcp::catalog(conn, &group, port, "spillway-rs")?, group))
            },
            move |result| {
                with_current(|_, c| {
                    if c.reference.borrow().seq != seq {
                        return;
                    }
                    let Some(w) = c.reference_window() else { return };
                    let api = w.global::<McpReferenceApi>();
                    let (catalog, group) = match result {
                        Ok(r) => r,
                        Err(e) => {
                            api.set_state(ViewState::Error);
                            api.set_state_message(format!("讀取失敗:{e}").into());
                            return;
                        }
                    };
                    let names: Vec<SharedString> = catalog["connection"]["groups"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|g| g["name"].as_str().map(Into::into))
                        .collect();
                    let index = names.iter().position(|n| *n == group).unwrap_or(0);
                    if !api.get_groups().iter().eq(names.iter().cloned()) {
                        api.set_groups(strings(names.into_iter()));
                    }
                    api.set_group_index(index as i32);
                    api.set_state(ViewState::Ready);
                    {
                        let mut r = c.reference.borrow_mut();
                        r.group = group;
                        r.categories = reference(&catalog);
                    }
                    c.show_reference();
                });
            },
        );
    }

    fn show_reference(&self) {
        let Some(w) = self.reference_window() else { return };
        let api = w.global::<McpReferenceApi>();
        let r = self.reference.borrow();
        api.set_rows(ModelRc::new(VecModel::from(r.rows())));
        let (c, i) = r.selected;
        let Some((category, item)) = r.categories.get(c).and_then(|c| Some((c.title, c.items.get(i)?))) else { return };
        api.set_breadcrumb(format!("{category} › {}", item.name).into());
        api.set_content(item.text.as_str().into());
    }
}

impl Reference {
    fn rows(&self) -> Vec<McpReferenceRow> {
        let mut out = vec![];
        for (c, category) in self.categories.iter().enumerate() {
            let expanded = self.expanded[c];
            let row = |item: i32, text: &str, selected| McpReferenceRow {
                category: c as i32,
                item,
                header: item < 0,
                expanded,
                selected,
                text: text.into(),
            };
            out.push(row(-1, category.title, false));
            if expanded {
                out.extend(category.items.iter().enumerate().map(|(i, it)| row(i as i32, &it.name, self.selected == (c, i))));
            }
        }
        out
    }

    /// 鍵盤上下鍵:移到前一個或下一個項目,並展開它所在的分類。
    fn step(&mut self, delta: i32) {
        let all: Vec<(usize, usize)> =
            self.categories.iter().enumerate().flat_map(|(c, cat)| (0..cat.items.len()).map(move |i| (c, i))).collect();
        let now = all.iter().position(|p| *p == self.selected).unwrap_or(0);
        if let Some(&next) = now.checked_add_signed(delta as isize).and_then(|i| all.get(i)) {
            self.selected = next;
            self.expanded[next.0] = true;
        }
    }
}
