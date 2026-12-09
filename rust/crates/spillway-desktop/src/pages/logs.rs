//! D-8 日誌的控制器(CHG-20261207-06 T5)。歸屬:D-8 日誌 的分頁 CHG——只有該 CHG 修改本檔。
//! 契約見 `super::PageController`;UI 狀態放 `LogsApi` global。
//!
//! 讀檔全部在一條背景執行緒 `spillway-logs`(決策 6),結果經 `Dispatch` 回到 GUI 執行緒。每次改變條件就把查詢編號加一:
//! 讀到一半的舊查詢自行停止,已送出的舊結果在 GUI 執行緒丟棄。跟隨最新時每秒檢查一次,只讀新增的部分(決策 7、8)。

use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use slint::{ComponentHandle, Model, ModelRc, VecModel};
use spillway_core::store::logs::{
    Component, Counts, Cursor, Level, LocalClock, LogEntry, LogFilter, LogPolicy, count_since, export, logs_dir, read_latest, read_since,
};

use super::{PageContext, PageController, PageId};
use crate::data::{Dispatch, Domain, event_loop_dispatch};
use crate::dialogs::{self, DialogResult};
use crate::settings::{DesktopSettings, SettingsFile};
use crate::view::Page;
use crate::{LogsApi, LogsRow, MainWindow, ViewState};

/// 清單最多顯示的筆數(決策 6)。
const LIMIT: usize = 1000;
const POLL: Duration = Duration::from_secs(1);

/// 開啟資料夾的方式(測試以替身取代檔案總管)。
pub type Opener = Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// 開啟存檔對話框:(預設檔名, 回呼);回呼在 GUI 執行緒執行(測試以替身取代系統對話框)。
pub type Saver = Rc<dyn Fn(&str, Box<dyn FnOnce(DialogResult) + Send>)>;

pub struct LogsController {
    dispatch: Dispatch,
    opener: Opener,
    saver: Saver,
    timer: slint::Timer,
    inner: RefCell<Option<Rc<Inner>>>,
}

impl Default for LogsController {
    fn default() -> Self {
        Self::with(
            event_loop_dispatch(),
            Arc::new(open_in_explorer),
            Rc::new(|name, done| dialogs::save_file("匯出日誌", name, &[("JSON Lines 檔案 (*.jsonl)", "*.jsonl")], done)),
        )
    }
}

impl LogsController {
    pub fn with(dispatch: Dispatch, opener: Opener, saver: Saver) -> Self {
        LogsController { dispatch, opener, saver, timer: slint::Timer::default(), inner: RefCell::new(None) }
    }

    fn inner(&self) -> Option<Rc<Inner>> {
        self.inner.borrow().clone()
    }
}

/// GUI 執行緒與背景執行緒共用。
#[derive(Default)]
struct Shared {
    /// 目前的查詢編號;0 表示還沒查過。
    seq: AtomicU64,
    /// 已送出、背景還沒做完的定時檢查。
    polling: AtomicBool,
    /// 關閉「跟隨最新」後丟棄過定時檢查的結果:畫面落後於背景執行緒,重新開啟時要整個重讀。
    missed: AtomicBool,
    list: Mutex<List>,
}

impl Shared {
    fn seq(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }

    fn list(&self) -> MutexGuard<'_, List> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 畫面上的事件,只在 GUI 執行緒使用(放在 Mutex 是因為送回結果的閉包必須是 `Send`)。
#[derive(Default)]
struct List {
    entries: Vec<LogEntry>,
    /// 選取的事件,以及清單中排在它後面(較舊)、內容完全相同的筆數;新事件只會加在前面,這個數字不變。
    selected: Option<(LogEntry, usize)>,
}

enum Msg {
    Query { seq: u64, filter: LogFilter },
    Poll { seq: u64 },
}

struct Inner {
    ui: slint::Weak<MainWindow>,
    tx: mpsc::Sender<Msg>,
    shared: Arc<Shared>,
    prefs: Rc<RefCell<SettingsFile>>,
}

impl PageController for LogsController {
    fn id(&self) -> PageId {
        PageId::Logs
    }

    fn attach(&self, ui: &MainWindow, ctx: &PageContext) {
        let (tx, rx) = mpsc::channel();
        let shared: Arc<Shared> = Arc::default();
        let worker = Worker { dir: ctx.data_dir.clone(), dispatch: self.dispatch.clone(), ui: ui.as_weak(), shared: shared.clone(), auto: Cell::new(false) };
        let api = ui.global::<LogsApi>();
        if let Err(e) = std::thread::Builder::new().name("spillway-logs".into()).spawn(move || worker.run(&rx)) {
            api.set_state(ViewState::Error);
            api.set_message(format!("無法啟動讀取執行緒:{e}").into());
            return;
        }
        let inner = Rc::new(Inner { ui: ui.as_weak(), tx, shared, prefs: ctx.prefs.clone() });
        inner.show_retention();

        let i = inner.clone();
        api.on_filter_changed(move || i.query());
        let i = inner.clone();
        api.on_refresh(move || {
            i.show_retention();
            i.query();
        });
        let i = inner.clone();
        api.on_follow_changed(move || i.catch_up());
        let i = inner.clone();
        api.on_row_selected(move |row| i.select(row));
        let w = ui.as_weak();
        api.on_open_ledger(move |id| {
            if let (Some(ui), Ok(id)) = (w.upgrade(), id.parse()) {
                ui.invoke_navigate(Page::Ledger.index() as i32, ledger_filter_json(id).into());
            }
        });
        let i = inner.clone();
        api.on_clear_ledger_filter(move || {
            if let Some(ui) = i.ui.upgrade() {
                ui.global::<LogsApi>().set_ledger_filter("".into());
                i.query();
            }
        });
        let (w, dir, dispatch, opener) = (ui.as_weak(), logs_dir(&ctx.data_dir), self.dispatch.clone(), self.opener.clone());
        api.on_open_folder(move || open_folder(w.clone(), dir.clone(), dispatch.clone(), opener.clone()));

        let (w, dir, dispatch, saver) = (ui.as_weak(), ctx.data_dir.clone(), self.dispatch.clone(), self.saver.clone());
        api.on_export(move || {
            if let Some(ui) = w.upgrade() {
                start_export(&ui, dir.clone(), dispatch.clone(), &saver);
            }
        });

        let i = inner.clone();
        self.timer.start(slint::TimerMode::Repeated, POLL, move || i.tick());
        *self.inner.borrow_mut() = Some(inner);
    }

    fn on_shown(&self, _ui: &MainWindow) {
        let Some(i) = self.inner() else { return };
        i.show_retention();
        if i.shared.seq() == 0 {
            i.query();
        } else {
            i.catch_up();
        }
    }

    fn on_navigate(&self, ui: &MainWindow, filter: &str) {
        let Some(i) = self.inner() else { return };
        let api = ui.global::<LogsApi>();
        api.set_level_index(0);
        api.set_component_index(0);
        api.set_search("".into());
        api.set_ledger_filter(parse_ledger_filter(filter).map(|id| id.to_string()).unwrap_or_default().into());
        i.query();
    }

    fn on_data_changed(&self, _ui: &MainWindow, domain: Domain) {
        if let (Domain::Settings, Some(i)) = (domain, self.inner()) {
            i.show_retention();
        }
    }
}

impl Inner {
    /// 以畫面上的條件重新讀取。
    fn query(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let api = ui.global::<LogsApi>();
        let seq = self.shared.seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.missed.store(false, Ordering::SeqCst);
        if api.get_state() != ViewState::Ready {
            api.set_state(ViewState::Loading);
            api.set_message("".into());
        }
        api.set_notice("載入中…".into());
        api.set_action_message("".into());
        let _ = self.tx.send(Msg::Query { seq, filter: filter_of(&api) });
    }

    /// 跟隨最新時立即補上新事件。
    fn catch_up(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if !ui.global::<LogsApi>().get_follow() {
            return;
        }
        if self.shared.missed.load(Ordering::SeqCst) {
            self.query();
        } else if !self.shared.polling.swap(true, Ordering::SeqCst) {
            let _ = self.tx.send(Msg::Poll { seq: self.shared.seq() });
        }
    }

    /// 每秒一次;不在日誌頁或看不到視窗時不讀檔。
    fn tick(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let seen = ui.window().is_visible() && !ui.window().is_minimized();
        if seen && ui.get_page() == Page::Logs.index() as i32 && self.shared.seq() != 0 {
            self.catch_up();
        }
    }

    fn select(&self, row: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let mut list = self.shared.list();
        list.selected = usize::try_from(row).ok().and_then(|r| {
            let e = list.entries.get(r)?;
            Some((e.clone(), list.entries[r + 1..].iter().filter(|o| *o == e).count()))
        });
        show_selection(&ui, &list);
    }

    fn show_retention(&self) {
        if let Some(ui) = self.ui.upgrade() {
            let (days, mb) = retention(&self.prefs.borrow().values);
            ui.global::<LogsApi>().set_retention_text(format!("logs\\ 保存 {days} 天 · 單檔 {mb} MB").into());
        }
    }
}

/// 選取跟著事件走,不跟著列號走;事件不在清單時取消選取。
fn show_selection(ui: &MainWindow, list: &List) {
    let api = ui.global::<LogsApi>();
    let at = list.selected.as_ref().and_then(|(s, older)| {
        list.entries.iter().enumerate().rev().filter(|(_, e)| *e == s).nth(*older).map(|(i, _)| i)
    });
    match at.and_then(|i| api.get_rows().row_data(i).map(|row| (i, row))) {
        Some((i, row)) => {
            api.set_detail(row);
            api.set_selected(i as i32);
        }
        None => api.set_selected(-1),
    }
}

fn filter_of(api: &LogsApi) -> LogFilter {
    const COMPONENTS: [Component; 6] =
        [Component::Gateway, Component::Router, Component::Mcp, Component::Cli, Component::Database, Component::Config];
    LogFilter {
        min_level: match api.get_level_index() {
            1 => Level::Warning,
            2 => Level::Error,
            _ => Level::Info,
        },
        component: usize::try_from(api.get_component_index() - 1).ok().and_then(|i| COMPONENTS.get(i)).copied(),
        text: api.get_search().trim().to_owned(),
        ledger_id: api.get_ledger_filter().parse().ok(),
    }
}

/// 沒有任何事件符合時的說明。
fn empty_text(f: &LogFilter) -> String {
    let only_ledger = f.min_level == Level::Info && f.component.is_none() && f.text.is_empty();
    match f.ledger_id {
        Some(id) if only_ledger => format!("沒有帳本列 #{id} 的日誌"),
        None if only_ledger => "還沒有日誌".to_owned(),
        _ => "沒有符合條件的事件".to_owned(),
    }
}

// ── 跨頁 JSON 與設定(格式只寫在這裡)────────────────────────

/// `{"ledger_id":n}`;日誌與帳本兩個方向同一格式。
fn ledger_filter_json(id: i64) -> String {
    serde_json::json!({ "ledger_id": id }).to_string()
}

fn parse_ledger_filter(filter: &str) -> Option<i64> {
    serde_json::from_str::<serde_json::Value>(filter).ok()?.get("ledger_id")?.as_i64().filter(|id| *id > 0)
}

/// 保存天數與單檔上限(MB)。先轉成 JSON 再依鍵取值:鍵在 `extra` 或成為具名欄位都讀得到(決策 5)。
fn retention(values: &DesktopSettings) -> (u64, u64) {
    let v = serde_json::to_value(values).unwrap_or_default();
    let get = |key: &str, max: u64, default: u64| v.get(key).and_then(|n| n.as_u64()).filter(|n| (1..=max).contains(n)).unwrap_or(default);
    let d = LogPolicy::default();
    (get("log_retention_days", 365, d.retention_days.into()), get("log_max_file_mb", 100, d.max_file_bytes / (1024 * 1024)))
}

// ── 開啟資料夾與匯出 ─────────────────────────────────────

/// 顯示動作的結果;`Ok` 空字串為清除。
fn show_action(ui: &MainWindow, result: Result<String, String>) {
    let api = ui.global::<LogsApi>();
    api.set_action_failed(result.is_err());
    api.set_action_message(result.unwrap_or_else(|e| e).into());
}

/// 選位置,再於背景寫檔(決策 13)。條件取按下按鈕當時的。
fn start_export(ui: &MainWindow, dir: PathBuf, dispatch: Dispatch, saver: &Saver) {
    let api = ui.global::<LogsApi>();
    show_action(ui, Ok(String::new()));
    api.set_exporting(true);
    let (filter, w) = (filter_of(&api), ui.as_weak());
    let finish = move |w: &slint::Weak<MainWindow>, result| {
        if let Some(ui) = w.upgrade() {
            ui.global::<LogsApi>().set_exporting(false);
            show_action(&ui, result);
        }
    };
    let done = move |picked: DialogResult| match picked {
        Ok(None) => finish(&w, Ok(String::new())),
        Err(e) => finish(&w, Err(format!("匯出失敗:{e}"))),
        Ok(Some(dest)) => {
            std::thread::spawn(move || {
                let result = match export(&dir, &filter, &dest) {
                    Ok(n) => Ok(format!("已匯出 {} 筆到 {}", grouped(n), dest.display())),
                    Err(e) => Err(format!("匯出失敗:{e}")),
                };
                dispatch(Box::new(move || finish(&w, result)));
            });
        }
    };
    saver(&export_name(), Box::new(done));
}

/// `spillway-logs-YYYYMMDD-HHMMSS.jsonl`(本機時間)。
fn export_name() -> String {
    let now = LocalClock::new().and_then(|c| c.text(now_ms())).unwrap_or_default();
    let digits: String = now.chars().take(19).filter(char::is_ascii_digit).collect();
    match digits.split_at_checked(8) {
        Some((date, time)) => format!("spillway-logs-{date}-{time}.jsonl"),
        None => "spillway-logs.jsonl".to_owned(),
    }
}

fn open_folder(ui: slint::Weak<MainWindow>, dir: PathBuf, dispatch: Dispatch, opener: Opener) {
    if let Some(ui) = ui.upgrade() {
        show_action(&ui, Ok(String::new()));
    }
    std::thread::spawn(move || {
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| opener(&dir)) {
            dispatch(Box::new(move || {
                if let Some(ui) = ui.upgrade() {
                    show_action(&ui, Err(format!("無法開啟日誌資料夾:{e}")));
                }
            }));
        }
    });
}

/// 直接啟動檔案總管,不經 shell;參數只有資料夾路徑。一律加引號:檔案總管以逗號分隔參數,而標準函式庫只在有空白時加
/// (Windows 路徑不會含引號)。
#[cfg(windows)]
fn open_in_explorer(dir: &Path) -> io::Result<()> {
    let root = std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
    let mut arg = std::ffi::OsString::from("\"");
    arg.push(std::path::absolute(dir)?);
    arg.push("\"");
    std::os::windows::process::CommandExt::raw_arg(&mut std::process::Command::new(Path::new(&root).join("explorer.exe")), arg).spawn().map(drop)
}

#[cfg(not(windows))]
fn open_in_explorer(_dir: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

// ── 背景執行緒 ───────────────────────────────────────────

struct Worker {
    dir: PathBuf,
    dispatch: Dispatch,
    ui: slint::Weak<MainWindow>,
    shared: Arc<Shared>,
    /// 正在做定時檢查(不是使用者要求的查詢)。
    auto: Cell<bool>,
}

/// 目前的查詢;`loaded` 為 `None` 表示上次讀取失敗,下次檢查時重讀。
struct Active {
    seq: u64,
    filter: LogFilter,
    loaded: Option<Loaded>,
}

struct Loaded {
    entries: Vec<LogEntry>,
    more: bool,
    unreadable: usize,
    cursor: Cursor,
    /// 今日零時(本機時區,Unix 毫秒)與今日筆數。
    today: i64,
    counts: Counts,
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl Worker {
    fn run(&self, rx: &mpsc::Receiver<Msg>) {
        let clock = LocalClock::new();
        let mut active: Option<Active> = None;
        while let Ok(msg) = rx.recv() {
            self.auto.set(matches!(msg, Msg::Poll { .. }));
            match (msg, &clock) {
                (Msg::Query { seq, filter }, Ok(clock)) => {
                    let loaded = self.load(clock, seq, &filter);
                    active = Some(Active { seq, filter, loaded });
                }
                (Msg::Query { seq, .. }, Err(e)) => self.fail(seq, &e.to_string()),
                (Msg::Poll { seq }, clock) => {
                    if let (Some(a), Ok(clock)) = (active.as_mut().filter(|a| a.seq == seq), clock) {
                        self.poll(clock, a);
                    }
                    self.shared.polling.store(false, Ordering::SeqCst);
                }
            }
        }
    }

    fn stale(&self, seq: u64) -> bool {
        self.shared.seq() != seq
    }

    /// 整個重讀:先送清單,再算今日筆數。
    fn load(&self, clock: &LocalClock, seq: u64, filter: &LogFilter) -> Option<Loaded> {
        let page = match read_latest(&self.dir, filter, LIMIT, &|| self.stale(seq)) {
            Ok(p) => p,
            Err(e) => {
                // 被新查詢取消時編號已改變,這個訊息會被丟棄
                self.fail(seq, &e.to_string());
                return None;
            }
        };
        let mut l = Loaded {
            entries: page.entries,
            more: page.more,
            unreadable: page.unreadable,
            cursor: page.cursor,
            today: 0,
            counts: Counts::default(),
        };
        self.send_rows(clock, seq, filter, &l, true);
        self.recount(clock, seq, &mut l).then_some(l)
    }

    /// 重算今日筆數並送出;被取消或失敗時回 `false`(下次檢查時整個重讀)。
    fn recount(&self, clock: &LocalClock, seq: u64, l: &mut Loaded) -> bool {
        let Ok(today) = clock.day_start(now_ms()) else { return false };
        let Ok(counts) = count_since(&self.dir, today, &l.cursor, &|| self.stale(seq)) else { return false };
        (l.today, l.counts) = (today, counts);
        self.send_counts(seq, &l.counts);
        true
    }

    fn poll(&self, clock: &LocalClock, a: &mut Active) {
        let (l, new) = match a.loaded.as_mut().map(|l| (read_since(&self.dir, &l.cursor), l)) {
            Some((Ok(Some(page)), l)) => (l, page),
            // 檔案消失或變短,或讀取失敗
            _ => {
                a.loaded = self.load(clock, a.seq, &a.filter);
                return;
            }
        };
        let new_day = clock.day_start(now_ms()).is_ok_and(|d| d != l.today);
        l.cursor = new.cursor;
        l.unreadable += new.unreadable;
        new.entries.iter().filter(|e| e.ts_ms >= l.today).for_each(|e| l.counts.add(e));
        let (any, matches) = (!new.entries.is_empty(), a.filter.matcher());
        let mut entries: Vec<LogEntry> = new.entries.into_iter().filter(|e| matches(e)).collect();
        let added = !entries.is_empty();
        if added {
            entries.append(&mut l.entries);
            l.more |= entries.len() > LIMIT;
            entries.truncate(LIMIT);
            l.entries = entries;
        }
        if added || new.unreadable > 0 || new_day {
            self.send_rows(clock, a.seq, &a.filter, l, added);
        }
        if new_day {
            if !self.recount(clock, a.seq, l) {
                a.loaded = None;
            }
        } else if any {
            self.send_counts(a.seq, &l.counts);
        }
    }

    /// 在 GUI 執行緒執行 `f`;查詢編號已改變,或定時檢查的結果送到時「跟隨最新」已關閉,就丟棄。
    fn send(&self, seq: u64, f: impl FnOnce(&MainWindow, &Shared) + Send + 'static) {
        let (ui, shared, auto) = (self.ui.clone(), self.shared.clone(), self.auto.get());
        (self.dispatch)(Box::new(move || {
            if let Some(ui) = ui.upgrade()
                && shared.seq() == seq
            {
                if auto && !ui.global::<LogsApi>().get_follow() {
                    shared.missed.store(true, Ordering::SeqCst);
                } else {
                    f(&ui, &shared);
                }
            }
        }));
    }

    fn send_rows(&self, clock: &LocalClock, seq: u64, filter: &LogFilter, l: &Loaded, scroll: bool) {
        let local = |ms| clock.text(ms).unwrap_or_default();
        let today = local(now_ms());
        let rows: Vec<LogsRow> = l.entries.iter().map(|e| row_of(e, &today, local)).collect();
        let (entries, notice) = (l.entries.clone(), notice_text(l.more, l.unreadable));
        let (state, message) = if rows.is_empty() { (ViewState::Empty, empty_text(filter)) } else { (ViewState::Ready, String::new()) };
        self.send(seq, move |ui, shared| {
            let api = ui.global::<LogsApi>();
            api.set_state(state);
            api.set_message(message.into());
            api.set_notice(notice.into());
            show_rows(ui, shared, rows, entries);
            if scroll {
                api.set_scroll_tick(api.get_scroll_tick().wrapping_add(1));
            }
        });
    }

    fn send_counts(&self, seq: u64, c: &Counts) {
        let text = format!("今日 {} 筆 · 警告 {} · 錯誤 {}", grouped(c.total), grouped(c.warning), grouped(c.error));
        self.send(seq, move |ui, _| ui.global::<LogsApi>().set_counts_text(text.into()));
    }

    fn fail(&self, seq: u64, reason: &str) {
        let message = format!("讀取日誌失敗:{reason}");
        self.send(seq, move |ui, shared| {
            let api = ui.global::<LogsApi>();
            api.set_state(ViewState::Error);
            api.set_message(message.into());
            api.set_notice("".into());
            show_rows(ui, shared, Vec::new(), Vec::new());
        });
    }
}

fn show_rows(ui: &MainWindow, shared: &Shared, rows: Vec<LogsRow>, entries: Vec<LogEntry>) {
    ui.global::<LogsApi>().set_rows(ModelRc::new(VecModel::from(rows)));
    let mut list = shared.list();
    list.entries = entries;
    show_selection(ui, &list);
}

// ── 顯示文字 ─────────────────────────────────────────────

/// `local` 把 Unix 毫秒轉成本機時間 `YYYY-MM-DD HH:MM:SS.mmm`;`today` 為現在的同格式文字。
fn row_of(e: &LogEntry, today: &str, local: impl Fn(i64) -> String) -> LogsRow {
    fn part(s: &str, from: usize, to: usize) -> &str {
        s.get(from..to).unwrap_or_default()
    }
    let full = local(e.ts_ms);
    let time = part(&full, if part(&full, 0, 10) == part(today, 0, 10) { 11 } else { 5 }, 23);
    let mut message = e.message.clone();
    if let Some(until) = e.until_ms.map(&local) {
        let same_day = part(&until, 0, 10) == part(&full, 0, 10);
        message += &format!(",至 {}", part(&until, if same_day { 11 } else { 5 }, 16));
    }
    let (level, level_kind) = match e.level {
        Level::Info => ("資訊", 0),
        Level::Warning => ("警告", 1),
        Level::Error => ("錯誤", 2),
    };
    let component = match e.component {
        Component::Gateway => "閘道",
        Component::Router => "路由",
        Component::Mcp => "MCP",
        Component::Cli => "CLI",
        Component::Database => "資料庫",
        Component::Config => "設定",
    };
    LogsRow {
        time: time.into(),
        full_time: format!("{full}(本機時間)").into(),
        level: level.into(),
        level_kind,
        component: component.into(),
        message: message.into(),
        ledger: e.ledger_id.map(|n| n.to_string()).unwrap_or_default().into(),
    }
}

fn notice_text(more: bool, unreadable: usize) -> String {
    let mut parts = Vec::new();
    if more {
        parts.push(format!("只顯示最新 {} 筆,請縮小篩選範圍", grouped(LIMIT)));
    }
    if unreadable > 0 {
        parts.push(format!("{} 行無法解讀", grouped(unreadable)));
    }
    parts.join(" · ")
}

/// 千分位。
fn grouped(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_filter_round_trip_and_bad_input() {
        assert_eq!(ledger_filter_json(1041), r#"{"ledger_id":1041}"#);
        assert_eq!(parse_ledger_filter(&ledger_filter_json(5_000_000_000)), Some(5_000_000_000));
        for bad in ["", "x", "[]", "7", "{}", r#"{"ledger_id":0}"#, r#"{"ledger_id":1.5}"#, r#"{"ledger_id":"1"}"#, r#"{"ledger_id":null}"#] {
            assert_eq!(parse_ledger_filter(bad), None, "{bad}");
        }
    }

    #[test]
    fn retention_defaults_and_limits() {
        let of = |json: &str| retention(&serde_json::from_str(json).unwrap());
        assert_eq!(of("{}"), (14, 10));
        assert_eq!(of(r#"{"log_retention_days": 365, "log_max_file_mb": 100}"#), (365, 100));
        assert_eq!(of(r#"{"log_retention_days": 1, "log_max_file_mb": 1}"#), (1, 1));
        assert_eq!(of(r#"{"log_retention_days": 366, "log_max_file_mb": 101}"#), (14, 10));
        assert_eq!(of(r#"{"log_retention_days": -1, "log_max_file_mb": "20"}"#), (14, 10));
    }

    #[test]
    fn row_text_for_today_and_other_days() {
        // 替身時鐘:毫秒值就是日
        let local = |ms: i64| format!("2026-12-0{ms} 12:41:07.912");
        let mut e = LogEntry {
            ts_ms: 2,
            level: Level::Warning,
            component: Component::Router,
            event: "route_skipped".into(),
            message: "略過 m:冷卻中".into(),
            until_ms: Some(2),
            ledger_id: Some(1041),
        };
        let r = row_of(&e, &local(2), local);
        assert_eq!((r.time.as_str(), r.message.as_str()), ("12:41:07.912", "略過 m:冷卻中,至 12:41"));
        assert_eq!((r.level.as_str(), r.level_kind, r.component.as_str(), r.ledger.as_str()), ("警告", 1, "路由", "1041"));
        assert_eq!(r.full_time, "2026-12-02 12:41:07.912(本機時間)");
        (e.until_ms, e.ledger_id) = (Some(3), None);
        let r = row_of(&e, &local(4), local);
        assert_eq!((r.time.as_str(), r.message.as_str(), r.ledger.as_str()), ("12-02 12:41:07.912", "略過 m:冷卻中,至 12-03 12:41", ""));
    }

    #[test]
    fn notices_and_thousands() {
        assert_eq!([0, 999, 1000, 1_234_567].map(grouped), ["0", "999", "1,000", "1,234,567"]);
        assert_eq!(notice_text(false, 0), "");
        assert_eq!(notice_text(true, 2), "只顯示最新 1,000 筆,請縮小篩選範圍 · 2 行無法解讀");
    }
}
