//! D-6 設定頁的控制器(CHG-20261207-05 T5–T7)。歸屬:D-6 設定 + D-7 系統匣 的分頁 CHG——只有該 CHG 修改本檔。
//!
//! 畫面狀態在 `SettingsApi`:`form` 是草稿,`base` 是目前生效的值。外部變更只更新使用者沒動過的欄位(決策 1)。
//! 套用依決策 2:驗證與試綁 → 資料庫 → `desktop.json` → 登入啟動 → 重新啟動閘道;某一步失敗就停下並列出未生效的項目。
//!
//! token 明文只存在於 `Secret` 與 `SettingsApi.token-value`(決策 9);外殼沒有「離開分頁」的通知,所以顯示期間以計時器
//! 檢查分頁與視窗,離開或隱藏時清空。

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use spillway_core::store::log_sink::LogSink;
use spillway_core::store::logs::{ImportMode as LogImportMode, LogEvent};
use spillway_core::store::settings::{self as store, ContextSettings, Counts, ImportError, ImportMode, ImportSummary, Overview};
use spillway_core::time::OffsetDateTime;
use spillway_core::token;
use spillway_platform::Secret;
use spillway_platform::autostart::{Autostart, AutostartState};

use super::{PageContext, PageController, PageId};
use crate::data::{DataError, DataResult, Domain};
use crate::dialogs::{self, DialogResult};
use crate::settings::{LOG_DAYS, LOG_FILE_MB, Origin};
use crate::view::{self, GatewayStatus, Page};
use crate::{MainWindow, SettingsApi, SettingsForm, SettingsImportRow, SettingsTokenDialog};

const YAML: dialogs::Filters = &[("YAML 檔案 (*.yaml)", "*.yaml")];

/// 顯示 token 時檢查分頁與視窗的間隔。
const TOKEN_CHECK: Duration = Duration::from_millis(250);

/// 「另存新檔」:預設檔名與結果的接收者。
type SaveFile = Box<dyn Fn(&str, Box<dyn FnOnce(DialogResult) + Send>)>;
/// 「開啟舊檔」:結果的接收者。
type OpenFile = Box<dyn Fn(Box<dyn FnOnce(DialogResult) + Send>)>;
type OpenDir = Box<dyn Fn(&Path) -> std::io::Result<()>>;

/// 可注入的外部動作;`None` 用正式實作。
#[derive(Default)]
pub struct Deps {
    /// 未注入時:有閘道(正式程式)才使用真實的 Run 機碼,否則停用登入啟動(決策 5)。
    pub autostart: Option<Arc<dyn Autostart>>,
    /// 登入啟動要指向的執行檔;預設為目前的執行檔。
    pub exe: Option<PathBuf>,
    pub open_dir: Option<OpenDir>,
    pub save_file: Option<SaveFile>,
    pub open_file: Option<OpenFile>,
    /// 日誌(CHG-20261218-01 決策 6、7);預設 `LogSink::disabled()`。
    pub log: LogSink,
}

#[derive(Default)]
pub struct SettingsController {
    deps: RefCell<Deps>,
    state: RefCell<Option<Rc<State>>>,
}

impl SettingsController {
    pub fn new(deps: Deps) -> Self {
        Self { deps: RefCell::new(deps), state: RefCell::default() }
    }

    fn state(&self) -> Option<Rc<State>> {
        self.state.borrow().clone()
    }
}

impl PageController for SettingsController {
    fn id(&self) -> PageId {
        PageId::Settings
    }

    fn attach(&self, ui: &MainWindow, ctx: &PageContext) {
        let deps = self.deps.take();
        let state = Rc::new(State {
            ui: ui.as_weak(),
            autostart: deps.autostart.or_else(|| system_autostart(ctx)),
            exe: deps.exe.or_else(|| std::env::current_exe().ok()),
            open_dir: deps.open_dir.unwrap_or_else(|| Box::new(open_in_explorer)),
            save_file: deps.save_file.unwrap_or_else(|| Box::new(|name, done| dialogs::save_file("匯出設定", name, YAML, done))),
            open_file: deps.open_file.unwrap_or_else(|| Box::new(|done| dialogs::open_file("匯入設定", YAML, done))),
            import: RefCell::default(),
            log: deps.log,
            pending: RefCell::default(),
            ctx: ctx.clone(),
            max_bytes: RefCell::new(MENU_BYTES.to_vec()),
            running: Cell::new(None),
            token_timer: Timer::default(),
        });
        CURRENT.with(|c| *c.borrow_mut() = Rc::downgrade(&state));

        let api = ui.global::<SettingsApi>();
        api.set_data_dir(ctx.data_dir.display().to_string().into());
        api.set_prefs_ok(ctx.prefs.borrow().origin != Origin::Corrupt);
        api.set_data_ok(ctx.data.is_some());
        api.set_token_text("—".into());
        api.set_max_bytes_options(labels(&MENU_BYTES));
        if ctx.data.is_none() {
            api.set_context_note("沒有資料庫連線,無法讀取。".into());
        }
        let first = state.with_prefs(with_context(SettingsForm::default(), &ContextSettings::default(), &MENU_BYTES));
        api.set_base(first.clone());
        api.set_form(first);
        show_status(&api, &GatewayStatus::Starting);
        api.set_has_gateway(ctx.gateway.is_some());
        if let Some(g) = &ctx.gateway {
            let g = g.clone();
            api.on_pause_toggled(move || if g.is_paused() { g.resume() } else { g.pause() });
        }

        let s = Rc::downgrade(&state);
        api.on_apply(move || {
            if let Some(s) = s.upgrade() {
                s.apply();
            }
        });
        let s = Rc::downgrade(&state);
        api.on_cancel(move || {
            if let Some(ui) = s.upgrade().and_then(|s| s.ui.upgrade()) {
                let api = ui.global::<SettingsApi>();
                api.set_form(api.get_base());
                say(&api, "", false);
            }
        });
        let s = Rc::downgrade(&state);
        api.on_open_data_dir(move || {
            if let Some(s) = s.upgrade() {
                s.open_data_dir();
            }
        });
        let s = Rc::downgrade(&state);
        api.on_export_config(move || {
            if let Some(s) = s.upgrade() {
                s.export();
            }
        });
        macro_rules! on {
            ($set:ident, $method:ident) => {{
                let s = Rc::downgrade(&state);
                api.$set(move || {
                    if let Some(s) = s.upgrade() {
                        s.$method();
                    }
                });
            }};
        }
        on!(on_import_config, import_open);
        on!(on_import_browse, import_browse);
        on!(on_import_mode_changed, import_mode_changed);
        on!(on_import_preview, import_preview);
        on!(on_import_run, import_run);
        on!(on_import_close, import_close);
        let s = Rc::downgrade(&state);
        api.on_token_request(move || {
            if let Some(s) = s.upgrade() {
                s.token_request();
            }
        });
        let s = Rc::downgrade(&state);
        api.on_token_confirm(move || {
            if let Some(s) = s.upgrade() {
                s.issue_token(true);
            }
        });
        let s = Rc::downgrade(&state);
        api.on_token_close(move || {
            if let Some(s) = s.upgrade() {
                s.close_token();
            }
        });
        // 功能表的勾選狀態(決策 5)
        state.refresh_local();
        *self.state.borrow_mut() = Some(state);
    }

    fn on_shown(&self, ui: &MainWindow) {
        if let Some(s) = self.state() {
            if ui.global::<SettingsApi>().get_token_dialog() == SettingsTokenDialog::Confirm {
                s.close_token();
            }
            s.refresh_local();
            s.reload();
            // 功能表要求的動作在重讀之後執行:上面會關掉留著的確認對話框
            let pending = s.pending.take();
            match pending.as_deref() {
                Some(super::action::IMPORT) => s.import_open(),
                Some(super::action::EXPORT) => s.export(),
                Some(super::action::ROTATE_TOKEN) => s.token_request(),
                _ => {}
            }
        }
    }

    /// 功能表的動作(CHG-20261218-01 決策 4):先記下,外殼接著呼叫 `on_shown` 時執行。
    fn on_navigate(&self, _ui: &MainWindow, filter: &str) {
        if let Some(s) = self.state() {
            *s.pending.borrow_mut() = super::action::parse(filter);
        }
    }

    fn on_data_changed(&self, ui: &MainWindow, domain: Domain) {
        // 外部寫入(例如管理 API)只以 Ledger、Members 通知,所以 Members 也要重讀
        let mine = matches!(domain, Domain::Settings | Domain::Members);
        if mine && Page::from_index(ui.get_page()) == Page::Settings
            && let Some(s) = self.state()
        {
            s.reload();
        }
    }

    fn on_gateway_status(&self, ui: &MainWindow, status: &GatewayStatus) {
        show_status(&ui.global::<SettingsApi>(), status);
        if let Some(s) = self.state() {
            // 暫停中仍在監聽,埠號算使用中:改其他設定不必試綁也不必重新啟動
            s.running.set(match status {
                GatewayStatus::Running { addr } | GatewayStatus::Paused { addr } => Some(addr.port()),
                _ => None,
            });
        }
    }
}

thread_local! {
    /// 資料服務的 `done` 必須是 `Send`,不能帶 `Rc`;回到 GUI 執行緒後由此找到狀態。
    static CURRENT: RefCell<Weak<State>> = const { RefCell::new(Weak::new()) };
}

fn current() -> Option<Rc<State>> {
    CURRENT.with(|c| c.borrow().upgrade())
}

struct State {
    ui: slint::Weak<MainWindow>,
    ctx: PageContext,
    autostart: Option<Arc<dyn Autostart>>,
    exe: Option<PathBuf>,
    open_dir: OpenDir,
    save_file: SaveFile,
    open_file: OpenFile,
    import: RefCell<Import>,
    log: LogSink,
    /// 功能表經 `navigate` 要求、等 `on_shown` 執行的動作。
    pending: RefCell<Option<String>>,
    /// 「單筆上限」選單各項的位元組數,與 `max-bytes-options` 對齊。
    max_bytes: RefCell<Vec<i64>>,
    /// 閘道目前監聽的埠;不在執行中或正要重新啟動時為 `None`。
    running: Cell<Option<u16>>,
    token_timer: Timer,
}

/// 匯入對話框的狀態(決策 11)。
#[derive(Default)]
struct Import {
    file: Option<PathBuf>,
    /// 預覽時讀入的內容與模式;「匯入」寫入的就是它,之後檔案被改寫也不影響。
    previewed: Option<(Arc<Vec<u8>>, ImportMode)>,
    /// 改檔案、模式或關閉時遞增;晚到的預覽結果比對不符就丟棄。
    generation: u64,
}

/// 一次套用的內容:驗證過的值與要做的步驟。
#[derive(Clone)]
struct Plan {
    context: Option<ContextEdit>,
    prefs: Option<Prefs>,
    autostart: Option<bool>,
    restart: Option<u16>,
}

/// 只帶使用者改過的欄位;其餘沿用寫入當下資料庫的值。
#[derive(Clone, Copy, Default, PartialEq)]
struct ContextEdit {
    record_default: Option<bool>,
    retention_days: Option<i64>,
    max_bytes: Option<i64>,
}

#[derive(Clone, Copy)]
struct Prefs {
    port: u16,
    close_to_tray: bool,
    log_days: u32,
    log_mb: u32,
    low_quota: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Context,
    Prefs,
    Autostart,
    Restart,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::Context => "Context 記錄",
            Step::Prefs => "桌面設定(埠號、系統匣、日誌、通知)",
            Step::Autostart => "登入啟動",
            Step::Restart => "閘道重新啟動",
        }
    }
}

impl Plan {
    fn steps(&self) -> Vec<Step> {
        let all = [
            (self.context.is_some(), Step::Context),
            (self.prefs.is_some(), Step::Prefs),
            (self.autostart.is_some(), Step::Autostart),
            (self.restart.is_some(), Step::Restart),
        ];
        all.into_iter().filter_map(|(on, s)| on.then_some(s)).collect()
    }
}

impl State {
    /// 重讀不在資料庫的值:`desktop.json` 的記憶體副本與登入啟動的系統狀態。
    fn refresh_local(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        let mut base = self.with_prefs(api.get_base());
        let state = match (&self.autostart, &self.exe) {
            (Some(a), Some(exe)) => Some(a.state(exe)),
            _ => None,
        };
        let menu_on = match &state {
            Some(Ok(AutostartState::Enabled | AutostartState::Mismatch(_))) => Some(true),
            Some(Ok(AutostartState::Disabled)) => Some(false),
            _ => None,
        };
        self.sync_menu(&ui, menu_on);
        let (ok, on, note) = match state {
            None => (false, false, String::new()),
            Some(Ok(AutostartState::Disabled)) => (true, false, String::new()),
            Some(Ok(AutostartState::Enabled)) => (true, true, String::new()),
            Some(Ok(AutostartState::Mismatch(_))) => {
                (true, false, "已有登入啟動項目,但指向另一個位置的執行檔。勾選並套用後會改成目前的執行檔。".to_owned())
            }
            Some(Err(e)) => (false, false, e.to_string()),
        };
        base.autostart = on;
        api.set_autostart_ok(ok);
        api.set_autostart_note(note.into());
        rebase(&api, base);
    }

    fn with_prefs(&self, mut f: SettingsForm) -> SettingsForm {
        let p = self.ctx.prefs.borrow();
        f.port = p.values.port.to_string().into();
        f.close_to_tray = p.values.close_to_tray;
        f.log_days = p.values.log_retention_days.to_string().into();
        f.log_mb = p.values.log_max_file_mb.to_string().into();
        f.low_quota = p.values.low_quota_notify;
        f
    }

    fn reload(&self) {
        let Some(data) = &self.ctx.data else { return };
        data.query(|c| Ok(store::overview(c)?), |r| {
            if let Some(s) = current() {
                s.loaded(r);
            }
        });
    }

    fn loaded(&self, r: DataResult<Overview>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        match r {
            Ok(o) => {
                api.set_token_text(if o.token_issued { "已設定(資料庫只存雜湊)" } else { "尚未產生" }.into());
                api.set_token_issued(o.token_issued);
                api.set_token_ok(true);
                self.set_context(&api, &o.context);
            }
            Err(DataError::Closed) => {}
            Err(e) => {
                api.set_context_ok(false);
                api.set_context_note(format!("無法讀取:{e}").into());
            }
        }
    }

    /// 以資料庫的值更新 `base`;選單以外的值另列一項(決策 6)。
    fn set_context(&self, api: &SettingsApi, c: &ContextSettings) {
        let old = self.max_bytes.borrow().clone();
        let (base, form) = (api.get_base(), api.get_form());
        let picked = (form.max_bytes != base.max_bytes).then(|| pick(&old, form.max_bytes)).flatten();
        let mut options = MENU_BYTES.to_vec();
        for v in [Some(c.max_bytes), picked].into_iter().flatten() {
            if !options.contains(&v) {
                options.push(v);
            }
        }
        let next = with_context(base.clone(), c, &options);
        let mut merged = merge(form, &base, &next);
        merged.max_bytes = picked.map_or(next.max_bytes, |v| index_of(&options, v));
        if options != old {
            api.set_max_bytes_options(labels(&options));
            *self.max_bytes.borrow_mut() = options;
        }
        api.set_base(next);
        api.set_form(merged);
        api.set_context_ok(true);
        api.set_context_note(SharedString::new());
    }

    fn open_data_dir(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        match (self.open_dir)(&self.ctx.data_dir) {
            Ok(()) => say(&api, "", false),
            Err(e) => say(&api, &format!("無法開啟資料目錄:{e}"), true),
        }
    }

    // ------------------------------------------------------------ 匯出

    fn export(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        if api.get_export_busy() {
            return;
        }
        api.set_export_busy(true);
        let name = store::export_filename(OffsetDateTime::now_utc());
        (self.save_file)(
            &name,
            Box::new(|r| {
                if let Some(s) = current() {
                    s.export_to(r);
                }
            }),
        );
    }

    fn export_to(&self, picked: DialogResult) {
        let file = match picked {
            Ok(Some(f)) => f,
            Ok(None) => return self.exported(None),
            Err(e) => return self.exported(Some(Err(e.to_string()))),
        };
        let Some(data) = &self.ctx.data else { return self.exported(None) };
        data.query(
            move |c| {
                let text = store::export(c).map_err(|e| DataError::Invalid(e.to_string()))?;
                write_file(&file, text.as_bytes()).map_err(|e| DataError::Invalid(format!("無法寫入 {}:{e}", file.display())))?;
                Ok(file)
            },
            |r| {
                if let Some(s) = current() {
                    s.exported(Some(r.map_err(|e| e.to_string())));
                }
            },
        );
    }

    /// `None`:使用者取消,訊息不變。
    fn exported(&self, r: Option<Result<PathBuf, String>>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        api.set_export_busy(false);
        match r {
            None => {}
            Some(Ok(f)) => say(&api, &format!("已匯出到 {}。", f.display()), false),
            Some(Err(e)) => say(&api, &format!("沒有匯出:{e}"), true),
        }
    }

    // ------------------------------------------------------------ 匯入

    fn import_open(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        if self.ctx.data.is_none() || api.get_import_open() {
            return;
        }
        let generation = self.import.borrow().generation + 1;
        *self.import.borrow_mut() = Import { generation, ..Import::default() };
        api.set_import_file(SharedString::new());
        api.set_import_mode(0);
        api.set_import_busy(false);
        api.set_import_ready(false);
        api.set_import_rows(ModelRc::default());
        api.set_import_privileged(SharedString::new());
        import_note(&api, "", false);
        api.set_import_open(true);
    }

    fn import_close(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        self.import_invalidate(&api);
        api.set_import_open(false);
    }

    /// 先前的預覽作廢。
    fn import_invalidate(&self, api: &SettingsApi) {
        let mut imp = self.import.borrow_mut();
        imp.previewed = None;
        imp.generation += 1;
        api.set_import_ready(false);
    }

    fn import_browse(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        if api.get_import_busy() {
            return;
        }
        api.set_import_busy(true);
        (self.open_file)(Box::new(|r| {
            if let Some(s) = current() {
                s.import_picked(r);
            }
        }));
    }

    fn import_picked(&self, picked: DialogResult) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        api.set_import_busy(false);
        match picked {
            Ok(None) => {}
            Ok(Some(file)) => {
                self.import_invalidate(&api);
                api.set_import_file(file.display().to_string().into());
                self.import.borrow_mut().file = Some(file);
                import_note(&api, "", false);
            }
            Err(e) => import_note(&api, &e.to_string(), true),
        }
    }

    fn import_mode_changed(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        self.import_invalidate(&api);
        import_note(&api, "", false);
    }

    /// 在資料執行緒讀檔、驗證,並在寫入交易內試套用後回滾(決策 12);不發出任何領域的事件。
    fn import_preview(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        let (Some(data), Some(file)) = (&self.ctx.data, self.import.borrow().file.clone()) else { return };
        if api.get_import_busy() {
            return;
        }
        self.import_invalidate(&api);
        let generation = self.import.borrow().generation;
        let mode = mode_of(api.get_import_mode());
        api.set_import_busy(true);
        import_note(&api, "", false);
        // F1(CHG-20261218-01 決策 8):先在另一條執行緒讀檔(超過上限不讀內容),讀完才進寫入交易,
        // 讀大檔期間不擋其他寫入,也不阻塞畫面
        let data = data.clone();
        std::thread::spawn(move || {
            let read = store::read_config_file(&file);
            data.write(
                [] as [Domain; 0],
                move |tx| {
                    let bytes = read.map_err(DataError::Invalid)?;
                    let plan = store::plan(&bytes).map_err(|e| DataError::Invalid(e.to_string()))?;
                    let summary = store::preview(tx, &plan, mode).map_err(import_error)?;
                    Ok((bytes, summary))
                },
                move |r| {
                    if let Some(s) = current() {
                        s.import_previewed(generation, mode, r);
                    }
                },
            );
        });
    }

    fn import_previewed(&self, generation: u64, mode: ImportMode, r: DataResult<(Vec<u8>, ImportSummary)>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        api.set_import_busy(false);
        if self.import.borrow().generation != generation {
            return; // 預覽期間改了檔案或模式
        }
        match r {
            Ok((bytes, summary)) => {
                self.import.borrow_mut().previewed = Some((Arc::new(bytes), mode));
                api.set_import_rows(ModelRc::new(VecModel::from(import_rows(&summary))));
                api.set_import_privileged(privileged_text(&summary.privileged).into());
                api.set_import_ready(true);
            }
            Err(e) => import_note(&api, &e.to_string(), true),
        }
    }

    fn import_run(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        let Some(data) = &self.ctx.data else { return };
        let Some((bytes, mode)) = self.import.borrow().previewed.clone() else { return };
        if api.get_import_busy() {
            return;
        }
        api.set_import_busy(true);
        let backup_dir = self.ctx.data_dir.join(BACKUP_DIR);
        data.write(
            [Domain::Members, Domain::Routes, Domain::Settings, Domain::Mcp],
            move |tx| {
                let plan = store::plan(&bytes).map_err(|e| DataError::Invalid(e.to_string()))?;
                store::apply(tx, &plan, mode, &backup_dir, OffsetDateTime::now_utc()).map_err(import_error)
            },
            |r| {
                if let Some(s) = current() {
                    s.import_done(r);
                }
            },
        );
    }

    fn import_done(&self, r: DataResult<ImportSummary>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        api.set_import_busy(false);
        match r {
            Ok(summary) => {
                self.log.send(import_event(&summary));
                self.import_invalidate(&api);
                api.set_import_open(false);
                say(&api, &import_message(&summary), false);
            }
            Err(e) => {
                // 交易已回滾,資料不變;要重新預覽才能再匯入
                self.import_invalidate(&api);
                import_note(&api, &format!("沒有匯入:{e}"), true);
            }
        }
    }

    // ------------------------------------------------------------ 存取 token

    fn token_request(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        if api.get_token_issued() {
            api.set_token_dialog(SettingsTokenDialog::Confirm);
        } else {
            self.issue_token(false);
        }
    }

    /// `replace` 為 false 時只在尚未產生的情況下產生;別處已產生就改開確認對話框,不使它失效。
    fn issue_token(&self, replace: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        let Some(data) = &self.ctx.data else { return };
        if api.get_token_busy() {
            return;
        }
        api.set_token_busy(true);
        data.write(
            Domain::Settings,
            move |tx| {
                let r = if replace { token::rotate_access_token(tx).map(Some) } else { token::ensure_access_token(tx) };
                r.map_err(|e| DataError::Invalid(e.to_string()))
            },
            move |r| {
                if let Some(s) = current() {
                    s.token_issued(r, replace);
                }
            },
        );
    }

    fn token_issued(&self, r: DataResult<Option<Secret>>, replaced: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        api.set_token_busy(false);
        // 重新產生(使舊 token 失效)成功才記一筆;首次產生不算輪替。事件不含 token(決策 7)
        if replaced && matches!(r, Ok(Some(_))) {
            self.log.send(LogEvent::TokenRotated);
        }
        match r {
            Ok(Some(_)) if !on_screen(&ui) => {
                api.set_token_dialog(SettingsTokenDialog::None);
                say(&api, "新 token 已產生,但顯示前已離開本頁。請重新產生一次。", true);
            }
            Ok(Some(t)) => {
                say(&api, "", false);
                api.set_token_value(t.expose().into());
                api.set_token_dialog(SettingsTokenDialog::Show);
                self.token_timer.start(TimerMode::Repeated, TOKEN_CHECK, || {
                    if let Some(s) = current()
                        && s.ui.upgrade().is_none_or(|ui| !on_screen(&ui))
                    {
                        s.close_token();
                    }
                });
            }
            Ok(None) => {
                api.set_token_issued(true);
                api.set_token_dialog(SettingsTokenDialog::Confirm);
            }
            Err(e) => {
                api.set_token_dialog(SettingsTokenDialog::None);
                say(&api, &format!("無法產生 token:{e}"), true);
            }
        }
    }

    fn close_token(&self) {
        self.token_timer.stop();
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        api.set_token_value(SharedString::new());
        api.set_token_dialog(SettingsTokenDialog::None);
    }

    // ------------------------------------------------------------ 套用

    fn apply(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        if api.get_busy() {
            return;
        }
        let plan = match self.plan(&api) {
            Ok(p) => p,
            Err(errors) => return say(&api, &format!("沒有套用:{}。", errors.join(";")), true),
        };
        api.set_busy(true);
        say(&api, "套用中…", false);
        let Some(edit) = plan.context else { return self.finish(plan, Vec::new()) };
        let write = move |tx: &spillway_core::rusqlite::Transaction| {
            let mut c = store::context(tx)?;
            c.record_default = edit.record_default.unwrap_or(c.record_default);
            c.retention_days = edit.retention_days.unwrap_or(c.retention_days);
            c.max_bytes = edit.max_bytes.unwrap_or(c.max_bytes);
            store::save_context(tx, &c).map_err(|e| DataError::Invalid(e.to_string()))?;
            Ok(c)
        };
        let done = move |r: DataResult<ContextSettings>| {
            let Some(s) = current() else { return };
            let Some(ui) = s.ui.upgrade() else { return };
            match r {
                Ok(c) => {
                    s.set_context(&ui.global::<SettingsApi>(), &c);
                    s.finish(plan, vec![Step::Context]);
                }
                Err(e) => s.stop(&plan, &[], &format!("無法寫入資料庫:{e}")),
            }
        };
        match &self.ctx.data {
            Some(d) => d.write(Domain::Settings, write, done),
            None => done(Err(DataError::Closed)),
        }
    }

    /// 驗證全部欄位並試綁新埠;有任何錯誤就什麼都不做。
    fn plan(&self, api: &SettingsApi) -> Result<Plan, Vec<String>> {
        let (mut form, base) = (api.get_form(), api.get_base());
        let mut errors = Vec::new();
        let mut number = |text: &mut SharedString, name: &str, min: i64, max: i64| {
            let v = text.trim().parse::<i64>().ok().filter(|v| (min..=max).contains(v));
            match v {
                Some(v) => *text = v.to_string().into(),
                None => errors.push(format!("{name}必須是 {min}–{max} 的整數")),
            }
            v.unwrap_or(min)
        };
        let port = number(&mut form.port, "埠號", 1, 65_535) as u16;
        let log_days = number(&mut form.log_days, "日誌保存天數", LOG_DAYS.min.into(), LOG_DAYS.max.into()) as u32;
        let log_mb = number(&mut form.log_mb, "日誌單檔大小", LOG_FILE_MB.min.into(), LOG_FILE_MB.max.into()) as u32;
        let mut context = ContextEdit::default();
        if api.get_context_ok() {
            let days = number(&mut form.retention_days, "Context 保存天數", 0, store::RETENTION_DAYS_MAX);
            context = ContextEdit {
                record_default: (form.record_context != base.record_context).then_some(form.record_context),
                retention_days: (form.retention_days != base.retention_days).then_some(days),
                max_bytes: (form.max_bytes != base.max_bytes).then(|| pick(&self.max_bytes.borrow(), form.max_bytes)).flatten(),
            };
        }
        let port_changed = form.port != base.port;
        // 已在這個埠執行(`--port` 覆寫)時不必試綁也不必重新啟動
        let must_start = self.ctx.gateway.is_some() && (port_changed || api.get_restart_pending()) && self.running.get() != Some(port);
        if errors.is_empty() && must_start
            && let Err(e) = spillway_platform::probe_bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
        {
            errors.push(if e.kind() == std::io::ErrorKind::AddrInUse {
                format!("埠 {port} 已被占用")
            } else {
                format!("無法使用埠 {port}({e})")
            });
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        let prefs_changed = port_changed
            || form.close_to_tray != base.close_to_tray
            || form.log_days != base.log_days
            || form.log_mb != base.log_mb
            || form.low_quota != base.low_quota;
        let plan = Plan {
            context: (context != ContextEdit::default()).then_some(context),
            prefs: prefs_changed.then_some(Prefs { port, close_to_tray: form.close_to_tray, log_days, log_mb, low_quota: form.low_quota }),
            autostart: (form.autostart != base.autostart).then_some(form.autostart),
            restart: must_start.then_some(port),
        };
        // 前後空白、前導零寫成一致的文字,套用後才不會仍顯示為有變更
        api.set_form(form);
        Ok(plan)
    }

    /// 資料庫之後的步驟(都在 GUI 執行緒,很短)。
    fn finish(&self, plan: Plan, mut done: Vec<Step>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        if let Some(p) = plan.prefs {
            if let Err(e) = self.save_prefs(p) {
                return self.stop(&plan, &done, &e);
            }
            done.push(Step::Prefs);
            api.set_restart_pending(plan.restart.is_some());
            // 連同功能表的勾選狀態一起更新
            self.refresh_local();
        }
        if let Some(on) = plan.autostart {
            let r = match (&self.autostart, &self.exe) {
                (Some(a), Some(exe)) if on => a.enable(exe).map_err(|e| e.to_string()),
                (Some(a), _) if !on => a.disable().map_err(|e| e.to_string()),
                _ => Err("此環境不能設定登入啟動".to_owned()),
            };
            if let Err(e) = r {
                return self.stop(&plan, &done, &e);
            }
            done.push(Step::Autostart);
            self.refresh_local();
        }
        let restarting = match (plan.restart, &self.ctx.gateway) {
            (Some(port), Some(g)) => {
                self.running.set(None);
                g.restart(port);
                true
            }
            _ => false,
        };
        api.set_restart_pending(false);
        api.set_busy(false);
        say(&api, if restarting { "已套用,閘道正在以新的埠號重新啟動。" } else { "已套用。" }, false);
    }

    /// 改 `PageContext::prefs` 這份再存檔;沒有寫入時還原記憶體的值,避免外殼之後把未生效的值存進去。
    fn save_prefs(&self, p: Prefs) -> Result<(), String> {
        let mut prefs = self.ctx.prefs.borrow_mut();
        let before = prefs.values.clone();
        prefs.values.port = p.port;
        prefs.values.close_to_tray = p.close_to_tray;
        prefs.values.log_retention_days = p.log_days;
        prefs.values.log_max_file_mb = p.log_mb;
        prefs.values.low_quota_notify = p.low_quota;
        let r = match prefs.save() {
            Ok(true) => {
                // 日誌保存設定立即生效(決策 6:縮短天數不立刻刪檔)
                self.log.set_policy(prefs.values.log_policy());
                return Ok(());
            }
            Ok(false) => "desktop.json 無法讀取,不覆寫原檔".to_owned(),
            Err(e) => format!("無法寫入 desktop.json:{e}"),
        };
        prefs.values = before;
        Err(r)
    }

    fn stop(&self, plan: &Plan, done: &[Step], reason: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<SettingsApi>();
        let names = |steps: &[Step]| steps.iter().map(|s| s.name()).collect::<Vec<_>>().join("、");
        let rest: Vec<Step> = plan.steps().into_iter().filter(|s| !done.contains(s)).collect();
        let applied = if done.is_empty() { String::new() } else { format!("已生效:{}。", names(done)) };
        api.set_busy(false);
        say(&api, &format!("{reason}。{applied}未生效:{}。", names(&rest)), true);
    }
}

/// 寫同目錄的暫存檔再改名:中途失敗時原檔不變,也不留暫存檔。
/// 資料目錄下的備份資料夾(spec 3.1.11)。
const BACKUP_DIR: &str = "backups";

fn mode_of(index: i32) -> ImportMode {
    if index == 1 { ImportMode::Replace } else { ImportMode::Merge }
}

fn import_error(e: ImportError) -> DataError {
    match e {
        ImportError::Db(e) => e.into(),
        other => DataError::Invalid(other.to_string()),
    }
}

fn import_note(api: &SettingsApi, text: &str, error: bool) {
    api.set_import_note(text.into());
    api.set_import_note_error(error);
}

/// 預覽表的三列:成員、群組、Route 的新增、更新、刪除數。
pub fn import_rows(s: &ImportSummary) -> Vec<SettingsImportRow> {
    let n = |v: usize| i32::try_from(v).unwrap_or(i32::MAX);
    let row = |name: &str, pick: fn(Counts) -> usize| SettingsImportRow {
        name: name.into(),
        created: n(pick(s.created)),
        updated: n(pick(s.updated)),
        deleted: n(pick(s.deleted)),
    };
    vec![row("成員", |c| c.members), row("群組", |c| c.groups), row("Route", |c| c.routes)]
}

/// privileged 欄位有變更的成員(spec 3.1.12);沒有時為空字串。
pub fn privileged_text(ids: &[String]) -> String {
    if ids.is_empty() { String::new() } else { format!("憑證參照、上游位址或 CLI 參數有變更:{}", ids.join("、")) }
}

/// 匯入完成的訊息;replace 另列備份檔名。
/// 匯入成功後寫入日誌的事件(CHG-20261218-01 決策 7):模式與三個數量,不含檔案路徑與內容。
pub fn import_event(s: &ImportSummary) -> LogEvent {
    let total = |c: Counts| u32::try_from(c.members + c.groups + c.routes).unwrap_or(u32::MAX);
    let mode = match s.mode {
        ImportMode::Merge => LogImportMode::Merge,
        ImportMode::Replace => LogImportMode::Replace,
    };
    LogEvent::ConfigImported { mode, added: total(s.created), updated: total(s.updated), removed: total(s.deleted) }
}

pub fn import_message(s: &ImportSummary) -> String {
    let total = |c: Counts| c.members + c.groups + c.routes;
    let mut text = format!("已匯入:新增 {}、更新 {}、刪除 {} 項。", total(s.created), total(s.updated), total(s.deleted));
    if let Some(name) = &s.backup {
        text += &format!("匯入前的設定已備份為資料目錄的 {BACKUP_DIR}/{name}。");
    }
    text
}

fn write_file(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut tmp = std::ffi::OsString::from(".");
    tmp.push(name);
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let r = f.write_all(content).and_then(|()| f.sync_all());
    drop(f);
    let r = r.and_then(|()| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

// ---------------------------------------------------------------- 表單

/// 選單固定列出的單筆上限(mockup)。
const MENU_BYTES: [i64; 2] = [65_536, 262_144];

fn labels(options: &[i64]) -> ModelRc<SharedString> {
    let text = |v: &i64| if MENU_BYTES.contains(v) { format!("{} KB", v / 1024) } else { format!("{v} 位元組") };
    ModelRc::new(VecModel::from(options.iter().map(|v| text(v).into()).collect::<Vec<SharedString>>()))
}

fn index_of(options: &[i64], v: i64) -> i32 {
    options.iter().position(|o| *o == v).map_or(-1, |i| i as i32)
}

fn pick(options: &[i64], index: i32) -> Option<i64> {
    usize::try_from(index).ok().and_then(|i| options.get(i).copied())
}

fn with_context(mut f: SettingsForm, c: &ContextSettings, options: &[i64]) -> SettingsForm {
    f.record_context = c.record_default;
    f.retention_days = c.retention_days.to_string().into();
    f.max_bytes = index_of(options, c.max_bytes);
    f
}

/// 逐欄合併:使用者沒動過(草稿等於舊的 `base`)的欄位取新值,動過的保留。
fn merge(form: SettingsForm, old: &SettingsForm, new: &SettingsForm) -> SettingsForm {
    macro_rules! keep {
        ($($f:ident),*) => {
            SettingsForm { $($f: if form.$f == old.$f { new.$f.clone() } else { form.$f }),* }
        };
    }
    keep!(port, autostart, close_to_tray, record_context, retention_days, max_bytes, log_days, log_mb, low_quota)
}

fn rebase(api: &SettingsApi, new: SettingsForm) {
    let form = merge(api.get_form(), &api.get_base(), &new);
    api.set_base(new);
    api.set_form(form);
}

/// 設定頁是目前頁,而且視窗沒有隱藏(縮到系統匣)。
fn on_screen(ui: &MainWindow) -> bool {
    Page::from_index(ui.get_page()) == Page::Settings && ui.window().is_visible()
}

fn say(api: &SettingsApi, text: &str, error: bool) {
    api.set_message(text.into());
    api.set_message_error(error);
}

fn show_status(api: &SettingsApi, status: &GatewayStatus) {
    let m = view::gateway_menu(status);
    api.set_gateway_paused(m.paused);
    api.set_pause_enabled(m.pause_enabled);
    let (dot, text) = view::gateway_text(status);
    api.set_gateway_dot(dot.index());
    api.set_gateway_text(text.strip_prefix("閘道").unwrap_or(&text).into());
}

// ---------------------------------------------------------------- 功能表(CHG-20261218-01 決策 4、5)
//
// 不切頁的項目直接呼叫本頁的函式。失敗時切到設定頁,原因顯示在頁尾(其他頁看不到設定頁的訊息)。

/// 「開啟資料目錄」。
pub fn menu_open_data_dir() {
    if let Some(s) = current() {
        s.open_data_dir();
    }
}

/// 「開啟日誌資料夾」:沒有時先建立(與日誌寫入端相同的位置)。
pub fn menu_open_logs_dir() {
    let Some(s) = current() else { return };
    let dir = spillway_core::store::logs::logs_dir(&s.ctx.data_dir);
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| (s.open_dir)(&dir)) {
        s.menu_failed(&format!("無法開啟日誌資料夾:{e}"));
    }
}

/// 「清除所有冷卻」:與系統匣相同的 `clear_all_cooldowns`;成功時由 `Members` 事件更新各頁。
pub fn menu_clear_cooldowns() {
    let Some(s) = current() else { return };
    let Some(data) = &s.ctx.data else { return s.menu_failed("沒有資料庫連線,無法清除冷卻") };
    data.write(Domain::Members, |tx| Ok(store::clear_all_cooldowns(tx)?), |r| {
        if let Err(e) = r
            && !matches!(e, DataError::Closed)
            && let Some(s) = current()
        {
            s.menu_failed(&format!("無法清除冷卻:{e}"));
        }
    });
}

/// 「登入時自動啟動」:依系統的實際狀態切換(`Mismatch` 視為開啟,決策 5)。
pub fn menu_toggle_autostart() {
    let Some(s) = current() else { return };
    let (Some(a), Some(exe)) = (&s.autostart, &s.exe) else { return s.menu_failed("此環境不能設定登入啟動") };
    let on = matches!(a.state(exe), Ok(AutostartState::Enabled | AutostartState::Mismatch(_)));
    let r = if on { a.disable() } else { a.enable(exe) };
    s.refresh_local();
    if let Err(e) = r {
        s.menu_failed(&format!("無法{}登入啟動:{e}", if on { "關閉" } else { "開啟" }));
    }
}

/// 「低額度通知」:切換 `desktop.json` 的值並存檔;存不了時還原。
pub fn menu_toggle_low_quota() {
    let Some(s) = current() else { return };
    let r = {
        let mut prefs = s.ctx.prefs.borrow_mut();
        prefs.values.low_quota_notify = !prefs.values.low_quota_notify;
        let r = match prefs.save() {
            Ok(true) => Ok(()),
            Ok(false) => Err("desktop.json 無法讀取,不覆寫原檔".to_owned()),
            Err(e) => Err(format!("無法寫入 desktop.json:{e}")),
        };
        if r.is_err() {
            prefs.values.low_quota_notify = !prefs.values.low_quota_notify;
        }
        r
    };
    s.refresh_local();
    if let Err(e) = r {
        s.menu_failed(&e);
    }
}

impl State {
    /// 功能表的勾選狀態跟著系統與 `desktop.json`。
    fn sync_menu(&self, ui: &MainWindow, autostart: Option<bool>) {
        ui.set_menu_autostart_enabled(autostart.is_some());
        ui.set_menu_autostart(autostart.unwrap_or(false));
        ui.set_menu_low_quota(self.ctx.prefs.borrow().values.low_quota_notify);
    }

    fn menu_failed(&self, text: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        say(&ui.global::<SettingsApi>(), text, true);
        ui.invoke_page_selected(Page::Settings.index() as i32);
    }
}

// ---------------------------------------------------------------- 正式實作

#[cfg(windows)]
fn system_autostart(ctx: &PageContext) -> Option<Arc<dyn Autostart>> {
    use spillway_platform::autostart::RegistryAutostart;
    ctx.gateway.as_ref().map(|_| Arc::new(RegistryAutostart::current_user()) as Arc<dyn Autostart>)
}

#[cfg(not(windows))]
fn system_autostart(_ctx: &PageContext) -> Option<Arc<dyn Autostart>> {
    None
}

/// 以檔案總管開啟,不經 shell。路徑自行加引號:檔案總管以逗號分隔參數,而標準函式庫只在有空白時加引號。
#[cfg(windows)]
fn open_in_explorer(dir: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut arg = std::ffi::OsString::from("\"");
    arg.push(dir);
    arg.push("\"");
    std::process::Command::new(Path::new(&root).join("explorer.exe")).raw_arg(arg).spawn().map(drop)
}

#[cfg(not(windows))]
fn open_in_explorer(_dir: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
