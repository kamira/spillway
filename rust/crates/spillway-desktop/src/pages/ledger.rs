//! D-5 帳本分頁(CHG-20261207-04)。歸屬:D-5 帳本 + D-9 Context 視窗 的分頁 CHG。
//!
//! 其他頁帶條件切到帳本:`ui.invoke_navigate(Page::Ledger.index() as i32, LedgerNav { … }.to_json().into())`;
//! 格式見 [`LedgerNav`] 與 spec 10.8.2。

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Map, Value};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use spillway_core::rusqlite::{self, Connection};
use spillway_core::store::{catalog, logs};
use spillway_core::store::ledger::{self, CsvError, LedgerFilter, LedgerOrder, LedgerRow, PayloadView, Period};

use super::{PageContext, PageController, PageId, context_window};
use crate::data::{DataError, DataResult, DataService, Domain};
use crate::dialogs;
use crate::view::Page;
use crate::{LedgerApi, LedgerRowView, MainWindow, ViewState};

/// 每頁筆數(決策 8)。
pub const PAGE_SIZE: i64 = 50;
const DASH: &str = "—";

// ================================================================ 相關日誌筆數

type CountDone = Box<dyn FnOnce(Option<usize>) + Send>;

/// 帳本列的相關日誌筆數(spec 10.5.4;`store::logs::count_by_ledger_id`,CHG-20261207-06 約定由後合併的一方接上)。
/// 要讀全部日誌檔,所以在專用執行緒執行;結果經資料服務回到 GUI 執行緒(資料服務只轉送,不讀資料庫)。
/// 讀檔失敗時回 `None`,畫面只顯示「相關日誌」。
#[derive(Clone)]
pub(super) struct LogCounter {
    tx: mpsc::Sender<(i64, CountDone)>,
}

impl LogCounter {
    fn start(dir: PathBuf, data: DataService) -> Option<LogCounter> {
        let (tx, rx) = mpsc::channel::<(i64, CountDone)>();
        let worker = move || {
            let mut cache = LogCountCache::default();
            while let Ok((id, done)) = rx.recv() {
                let n = cache.count(&dir, id).ok();
                data.query(move |_| Ok(n), move |r| done(r.ok().flatten()));
            }
        };
        std::thread::Builder::new().name("spillway-ledger-logs".into()).spawn(worker).ok()?;
        Some(LogCounter { tx })
    }

    pub(super) fn count(&self, id: i64, done: impl FnOnce(Option<usize>) + Send + 'static) {
        let _ = self.tx.send((id, Box::new(done)));
    }
}

/// 相關日誌筆數的快取(擁有者決定,2026-12-11:「D-5 改成快取」)。窗格與各 Context 視窗共用同一個 [`LogCounter`]
/// 執行緒,也就共用這份快取。
///
/// 每次查詢先列出日誌檔(名稱、大小、修改時間;不讀內容):
/// - 都沒變:直接用已算好的數字。
/// - 只有最新的檔案變長、或多了更新的檔案(正常寫入與輪替):用 [`logs::read_since`] 只讀新增的部分,加到已算好的數字上。
/// - 其他變化(刪除過期檔、舊檔被改、最新的檔案變短或被重建、新增部分超過 1 MB):全部作廢。
///
/// 沒有數字時用 [`logs::count_ledger_ids`] 讀全部日誌檔一次,算出所有列(擁有者 2026-12-11 選 A,驗收發現 2),
/// 所以換列不必再讀檔。
#[derive(Default)]
struct LogCountCache {
    /// `counts` 算到的位置;`None` 表示要重讀。
    cursor: Option<logs::Cursor>,
    /// 算到 `cursor` 時(讀之前)的日誌檔清單。
    stamps: Vec<FileStamp>,
    /// 清單中最新的檔案的開頭,用來認出「同名但已是另一個檔」。
    head: Vec<u8>,
    counts: std::collections::HashMap<i64, usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    /// (日期, 序號);與 `store::logs` 的檔案順序相同。
    key: (u32, u32),
    name: OsString,
    len: u64,
    modified: Option<std::time::SystemTime>,
}

/// 檔名 `spillway-YYYYMMDD-NNN.jsonl` 的(日期, 序號);規則同 `store::logs`(序號至少三位,不多補零)。
/// 日期不存在的檔 `store::logs` 不讀,這裡也不列(否則排在最後,讓每次寫入都被當成舊檔被改)。
fn file_key(name: &str) -> Option<(u32, u32)> {
    let (date, seq) = name.strip_prefix("spillway-")?.strip_suffix(".jsonl")?.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if date.len() != 8 || !digits(date) || !digits(seq) {
        return None;
    }
    let key: (u32, u32) = (date.parse().ok()?, seq.parse().ok()?);
    let (y, m, d) = (key.0 / 10_000, key.0 / 100 % 100, key.0 % 100);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=days).contains(&d) {
        return None;
    }
    (format!("{:03}", key.1) == seq).then_some(key)
}

/// 檔案開頭(最多 64 位元組)。同名的檔被刪掉再建立時,開頭(第一行的時間)會不同。
fn file_head(dir: &Path, name: &OsString) -> Vec<u8> {
    use std::io::Read;
    let mut head = Vec::new();
    if let Ok(f) = File::open(logs::logs_dir(dir).join(name)) {
        let _ = f.take(64).read_to_end(&mut head);
    }
    head
}

/// 日誌檔清單,依檔名排序(檔名含日期與序號,排序即時間順序)。不跟隨連結,與 `store::logs` 一致。
fn file_stamps(dir: &Path) -> io::Result<Vec<FileStamp>> {
    let rd = match fs::read_dir(logs::logs_dir(dir)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    let mut v = Vec::new();
    for e in rd {
        let e = e?;
        let name = e.file_name();
        let Some(key) = name.to_str().and_then(file_key) else { continue };
        if !e.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        // 不用 DirEntry::metadata:Windows 的目錄項目在寫入端還開著檔案時可能是舊的大小
        let Ok(m) = fs::symlink_metadata(e.path()) else { continue };
        v.push(FileStamp { key, name, len: m.len(), modified: m.modified().ok() });
    }
    v.sort_unstable_by_key(|f| f.key);
    Ok(v)
}

impl LogCountCache {
    fn count(&mut self, dir: &Path, id: i64) -> io::Result<usize> {
        let now = file_stamps(dir)?;
        if now != self.stamps {
            self.catch_up(dir, &now)?;
        }
        if self.cursor.is_none() {
            // 一次算出所有列。清單用讀之前的:讀的期間又有寫入時,下次查詢會由位置補上差額
            let (counts, cursor) = logs::count_ledger_ids(dir, &|| false)?;
            self.counts = counts;
            self.cursor = Some(cursor);
            self.head = now.last().map(|f| file_head(dir, &f.name)).unwrap_or_default();
            self.stamps = now;
        }
        Ok(self.counts.get(&id).copied().unwrap_or(0))
    }

    /// 清單變了:只是新增內容就補上差額,否則全部作廢。
    fn catch_up(&mut self, dir: &Path, now: &[FileStamp]) -> io::Result<()> {
        // 最新的檔案變短時 read_since 回 None(作廢);只少了寫到一半的行則不影響筆數
        let appended = match self.stamps.split_last() {
            None => true,
            Some((last, older)) => {
                now.len() > older.len()
                    && now[..older.len()] == *older
                    && now[older.len()].name == last.name
                    && file_head(dir, &last.name).starts_with(&self.head)
            }
        };
        let since = match (&self.cursor, appended) {
            (Some(cursor), true) => logs::read_since(dir, cursor)?,
            _ => None,
        };
        match since {
            Some(page) => {
                for id in page.entries.iter().filter_map(|e| e.ledger_id) {
                    *self.counts.entry(id).or_insert(0) += 1;
                }
                self.cursor = Some(page.cursor);
            }
            None => {
                self.counts.clear();
                self.cursor = None;
            }
        }
        self.head = now.last().map(|f| file_head(dir, &f.name)).unwrap_or_default();
        self.stamps = now.to_vec();
        Ok(())
    }
}

// ================================================================ 跨頁篩選格式

/// 切到帳本時帶的條件(跨頁契約;鍵名同 `/api/ledger` 的參數)。沒給的欄位表示「全部」。
///
/// - `ledger_id`:顯示並選取該列;不得與其他欄位並用。
/// - `period` 不得與 `from`、`to` 並用;`from`(含)、`to`(不含)為 UTC `YYYY-MM-DDTHH:MM:SSZ`。
/// - `min_depth` 為 0–100。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LedgerNav {
    pub ledger_id: Option<i64>,
    pub deployment: Option<String>,
    pub route: Option<String>,
    pub status: Option<String>,
    pub period: Option<Period>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub min_depth: Option<i64>,
}

impl LedgerNav {
    /// 指定一列。
    pub fn row(id: i64) -> LedgerNav {
        LedgerNav { ledger_id: Some(id), ..LedgerNav::default() }
    }

    pub fn to_json(&self) -> String {
        let mut m = Map::new();
        let mut put = |k: &str, v: Option<Value>| {
            if let Some(v) = v {
                m.insert(k.to_owned(), v);
            }
        };
        put("ledger_id", self.ledger_id.map(Value::from));
        put("deployment", self.deployment.clone().map(Value::from));
        put("route", self.route.clone().map(Value::from));
        put("status", self.status.clone().map(Value::from));
        put("period", self.period.map(|p| Value::from(match p {
            Period::Last24Hours => "24h",
            Period::Last7Days => "7d",
        })));
        put("from", self.from.clone().map(Value::from));
        put("to", self.to.clone().map(Value::from));
        put("min_depth", self.min_depth.map(Value::from));
        Value::Object(m).to_string()
    }

    /// 有任何不認得的鍵、不合格的值或並用衝突就回 `None`:漏掉條件會顯示比預期更多的紀錄,使用者看不出來。
    pub fn parse(json: &str) -> Option<LedgerNav> {
        let Ok(Value::Object(map)) = serde_json::from_str(json) else { return None };
        let text = |v: &Value| v.as_str().map(str::to_owned);
        let mut n = LedgerNav::default();
        for (k, v) in &map {
            match k.as_str() {
                "ledger_id" => n.ledger_id = Some(v.as_i64().filter(|i| *i > 0)?),
                "deployment" => n.deployment = Some(text(v)?),
                "route" => n.route = Some(text(v)?),
                "status" => n.status = Some(text(v).filter(|s| ledger::STATUSES.contains(&s.as_str()))?),
                "period" => {
                    n.period = Some(match v.as_str()? {
                        "24h" => Period::Last24Hours,
                        "7d" => Period::Last7Days,
                        _ => return None,
                    })
                }
                "from" => n.from = Some(text(v).filter(|s| ledger::is_utc(s))?),
                "to" => n.to = Some(text(v).filter(|s| ledger::is_utc(s))?),
                "min_depth" => n.min_depth = Some(v.as_i64().filter(|d| (0..=100).contains(d))?),
                _ => return None,
            }
        }
        let clash = (n.ledger_id.is_some() && map.len() > 1) || (n.period.is_some() && (n.from.is_some() || n.to.is_some()));
        (!clash).then_some(n)
    }

    /// 換成查詢條件;期間在查詢當下換算(近 24 小時是滾動的)。
    pub(super) fn filter(&self, conn: &Connection, now: i64) -> rusqlite::Result<LedgerFilter> {
        let since = match self.period {
            Some(p) => Some(ledger::period_since(conn, now, p)?),
            None => self.from.clone(),
        };
        Ok(LedgerFilter {
            deployment: self.deployment.clone(),
            route: self.route.clone(),
            status: self.status.clone(),
            since,
            until: self.to.clone(),
            min_depth: self.min_depth,
        })
    }
}

// ================================================================ 顯示格式(決策 6)

/// 本機時間 `YYYY-MM-DD HH:MM:SS`:同日只留時間,同年省略年份。
pub fn short_time(local_ts: &str, local_now: &str) -> String {
    let same = |n: usize| local_ts.get(..n).is_some_and(|p| local_now.get(..n) == Some(p));
    let cut = if same(11) { 11 } else if same(5) { 5 } else { 0 };
    local_ts[cut..].to_owned()
}

/// 整數加千分位。
pub fn int(v: Option<i64>) -> String {
    let Some(v) = v else { return DASH.to_owned() };
    let digits = v.unsigned_abs().to_string();
    let mut out = if v < 0 { String::from("-") } else { String::new() };
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn cost(v: Option<f64>) -> String {
    v.map_or_else(|| DASH.to_owned(), |c| format!("${c:.4}"))
}

/// 毫秒以一位小數的秒顯示。
pub fn seconds(ms: Option<i64>, unit: &str) -> String {
    ms.map_or_else(|| DASH.to_owned(), |m| format!("{:.1} {unit}", m as f64 / 1000.0))
}

/// 頁碼夾在 1 到最後一頁之間(沒有資料時為 1)。
pub fn clamp_page(total: i64, page: i64) -> i64 {
    page.clamp(1, ((total + PAGE_SIZE - 1) / PAGE_SIZE).max(1))
}

/// `shown` 為畫面上的列數:停在後面的頁時只更新總筆數,起訖仍要與看得到的列相符。
pub fn range_text(total: i64, page: i64, shown: usize) -> String {
    if total == 0 {
        return "共 0 筆".to_owned();
    }
    let before = (page - 1) * PAGE_SIZE;
    format!("共 {} 筆,第 {}–{} 筆", int(Some(total)), int(Some(before + 1)), int(Some(before + shown as i64)))
}

// ================================================================ 控制器

/// 現在時間(Unix 秒);測試注入固定時間(決策 3)。
pub type Clock = fn() -> i64;

/// 存檔對話框的回覆:選了路徑、取消(`None`)或失敗原因。
pub type SaveDone = Box<dyn FnOnce(Result<Option<PathBuf>, String>) + Send>;
/// 開啟存檔對話框(參數為預設檔名);結果回到 GUI 執行緒。測試注入假的對話框。
pub type SaveDialog = Rc<dyn Fn(&str, SaveDone)>;

/// 系統的「另存新檔」(CHG-20261207-07);立即返回,覆寫由系統詢問。
fn system_save_dialog(name: &str, done: SaveDone) {
    dialogs::save_file("匯出帳本", name, &[("CSV 檔案 (*.csv)", "*.csv")], move |r| done(r.map_err(|e| e.to_string())));
}

/// 匯出到 `path`:先寫同目錄的暫存檔,成功才改名;失敗時刪除暫存檔,不動既有檔案(決策 19)。
fn export_csv(conn: &Connection, filter: &LedgerFilter, path: &Path) -> Result<i64, CsvError> {
    let mut tmp = OsString::from(path.file_name().unwrap_or_default());
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(tmp);
    let write = || {
        let mut f = File::create(&tmp)?;
        let n = ledger::write_csv(conn, filter, &mut f)?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(n)
    };
    let r = write();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

pub(super) fn system_clock() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// 帳本目前的篩選與排序;Context 視窗依它翻閱(決策 14)。
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct LedgerQuery {
    pub nav: LedgerNav,
    pub order: LedgerOrder,
}

/// 一筆紀錄與它的內容(帳本的 Context 窗格與 Context 視窗共用)。
pub(super) struct Entry {
    pub row: LedgerRow,
    pub payload: PayloadView,
    /// 成員已不在設定中。
    pub orphan: bool,
}

/// 在同一個讀交易內執行:多個查詢之間閘道寫入時,結果仍彼此一致。
pub(super) fn snapshot<T>(conn: &Connection, f: impl FnOnce(&Connection) -> DataResult<T>) -> DataResult<T> {
    let tx = conn.unchecked_transaction()?; // 只讀;離開時回滾
    f(&tx)
}

pub(super) fn load_entry(conn: &Connection, id: i64, now: i64) -> DataResult<Option<Entry>> {
    let Some(row) = ledger::get(conn, id)? else { return Ok(None) };
    let members = catalog::members(conn)?;
    let orphan = row.deployment_id.as_ref().is_some_and(|d| members.iter().all(|m| m.id != *d));
    Ok(Some(Entry { payload: ledger::payload(conn, id, now)?, orphan, row }))
}

impl Entry {
    pub fn member(&self) -> String {
        member_text(self.row.deployment_id.as_deref(), self.orphan)
    }

    /// `#1042 review → anthropic-api`;沒有 route(直接呼叫成員)時為 `—`。
    pub fn path(&self) -> String {
        format!("{} → {}", self.row.route_name.as_deref().unwrap_or(DASH), self.member())
    }

    /// effort、預估(p90,同 Python 版)、fallback 深度(待決 B1)。
    pub fn details(&self) -> String {
        let r = &self.row;
        let est = if r.est_tokens_in.is_none() && r.est_tokens_out_p90.is_none() && r.est_cost_usd_p90.is_none() {
            DASH.to_owned()
        } else {
            format!("{} / {} token、{}", int(r.est_tokens_in), int(r.est_tokens_out_p90), cost(r.est_cost_usd_p90))
        };
        format!("effort {} · 預估 {est} · fallback {}", r.effort.as_deref().unwrap_or(DASH), r.fallback_depth)
    }

    /// 沒有內容可顯示時的說明。
    pub fn message(&self) -> &'static str {
        match self.payload {
            PayloadView::Ok(_) => "",
            PayloadView::Expired => "已過保存期限",
            PayloadView::NeverRecorded | PayloadView::NotFound => "此次未記錄內容",
        }
    }
}

fn member_text(id: Option<&str>, orphan: bool) -> String {
    match id {
        None => DASH.to_owned(),
        Some(d) if orphan => format!("{d}(已刪除)"),
        Some(d) => d.to_owned(),
    }
}

/// 要載入哪一頁。
#[derive(Clone, Copy)]
enum Want {
    Page(i64),
    /// 該列所在的頁。
    Row(i64),
    /// 只更新總筆數與選單,不動目前的列(決策 9)。
    Counts,
}

struct Loaded {
    total: i64,
    /// `Want::Counts` 時為 `None`。
    page: Option<(i64, Vec<LedgerRow>)>,
    /// `Want::Row` 而該列不存在。
    missing: bool,
    members: Vec<String>,
    routes: Vec<String>,
    local_now: String,
    retention: i64,
}

fn load(conn: &Connection, q: &LedgerQuery, want: Want, now: i64) -> DataResult<Loaded> {
    let filter = q.nav.filter(conn, now)?;
    let total = ledger::count(conn, &filter)?;
    let mut missing = false;
    let number = match want {
        Want::Counts => None,
        Want::Page(n) => Some(clamp_page(total, n)),
        Want::Row(id) => {
            let at = ledger::locate(conn, &filter, q.order, id)?;
            missing = at.is_none();
            Some(at.map_or(1, |l| l.before / PAGE_SIZE + 1))
        }
    };
    let page = match number {
        Some(n) => Some((n, ledger::list(conn, &filter, q.order, PAGE_SIZE, (n - 1) * PAGE_SIZE)?)),
        None => None,
    };
    Ok(Loaded {
        total,
        page,
        missing,
        members: catalog::members(conn)?.into_iter().map(|m| m.id).collect(),
        routes: catalog::routes(conn)?.into_iter().map(|r| r.name).collect(),
        local_now: ledger::local_time(conn, now)?,
        retention: ledger::retention_days(conn)?,
    })
}

struct State {
    ui: slint::Weak<MainWindow>,
    data: Option<DataService>,
    query: LedgerQuery,
    page: i64,
    /// 下一次載入要找的列(跨頁的 `ledger_id`)。
    goto: Option<i64>,
    total: i64,
    rows: Vec<LedgerRow>,
    members: Vec<String>,
    routes: Vec<String>,
    local_now: String,
    selected: Option<i64>,
    /// 最近一次清單查詢的序號;回來的結果序號不同就丟棄。
    list_seq: u64,
    /// 有整頁載入在進行中。
    list_busy: bool,
    entry_seq: u64,
    /// 存檔對話框開著,或正在寫檔。
    exporting: bool,
    counter: Option<LogCounter>,
    /// 窗格目前顯示的帳本列。
    shown: Option<i64>,
}

struct Inner {
    clock: Clock,
    save: SaveDialog,
    st: RefCell<State>,
    /// 定時確認顯示中的內容是否已過保存期限。
    expiry: slint::Timer,
}

thread_local! {
    /// 資料服務的回呼必須是 `Send`,不能帶 `Rc`;回到 GUI 執行緒後由此找到控制器(同 `Pages::current`)。
    static CURRENT: RefCell<Weak<Inner>> = const { RefCell::new(Weak::new()) };
}

fn with_current(f: impl FnOnce(&Rc<Inner>)) {
    if let Some(i) = CURRENT.with(|c| c.borrow().upgrade()) {
        f(&i);
    }
}

pub struct LedgerController {
    inner: Rc<Inner>,
}

impl Default for LedgerController {
    fn default() -> Self {
        Self::with(system_clock, Rc::new(system_save_dialog))
    }
}

impl LedgerController {
    /// 指定時鐘與存檔對話框(測試用)。
    pub fn with(clock: Clock, save: SaveDialog) -> Self {
        let query = LedgerQuery { nav: LedgerNav { period: Some(Period::Last24Hours), ..LedgerNav::default() }, ..LedgerQuery::default() };
        let st = State {
            ui: slint::Weak::default(),
            data: None,
            query,
            page: 1,
            goto: None,
            total: 0,
            rows: Vec::new(),
            members: Vec::new(),
            routes: Vec::new(),
            local_now: String::new(),
            selected: None,
            list_seq: 0,
            list_busy: false,
            entry_seq: 0,
            exporting: false,
            counter: None,
            shown: None,
        };
        LedgerController { inner: Rc::new(Inner { clock, save, st: RefCell::new(st), expiry: slint::Timer::default() }) }
    }
}

impl PageController for LedgerController {
    fn id(&self) -> PageId {
        PageId::Ledger
    }

    fn attach(&self, ui: &MainWindow, ctx: &PageContext) {
        let i = &self.inner;
        {
            let mut st = i.st.borrow_mut();
            st.ui = ui.as_weak();
            st.data = ctx.data.clone();
            st.counter = ctx.data.clone().and_then(|d| LogCounter::start(ctx.data_dir.clone(), d));
        }
        CURRENT.with(|c| *c.borrow_mut() = Rc::downgrade(i));
        let api = ui.global::<LedgerApi>();
        api.set_statuses(strings(std::iter::once(ALL).chain(ledger::STATUSES)));
        api.on_member_picked(|n| with_current(|i| i.pick(|st| st.query.nav.deployment = option(&st.member_options(), n))));
        api.on_route_picked(|n| with_current(|i| i.pick(|st| st.query.nav.route = option(&st.route_options(), n))));
        api.on_status_picked(|n| with_current(|i| i.pick(|st| st.query.nav.status = option(&ledger::STATUSES, n))));
        api.on_period_picked(|n| with_current(|i| i.pick(|st| st.pick_period(n))));
        api.on_fallback_toggled(|on| with_current(|i| i.pick(|st| st.query.nav.min_depth = on.then_some(1))));
        api.on_sort_clicked(|| {
            with_current(|i| {
                i.change(|st| {
                    st.query.order = match st.query.order {
                        LedgerOrder::NewestFirst => LedgerOrder::OldestFirst,
                        LedgerOrder::OldestFirst => LedgerOrder::NewestFirst,
                    };
                    st.page = 1;
                })
            })
        });
        api.on_page_step(|d| with_current(|i| i.change(|st| st.page += i64::from(d))));
        api.on_refresh(|| {
            with_current(|i| {
                i.notice("", false);
                i.reload();
            })
        });
        api.on_row_clicked(|n| with_current(|i| i.select(n)));
        api.on_export_csv(|| with_current(|i| i.export()));
        api.on_open_window(|| with_current(|i| i.open_window()));
        api.on_related_logs(|| {
            with_current(|i| {
                let (ui, id) = {
                    let st = i.st.borrow();
                    (st.ui.upgrade(), st.selected)
                };
                if let (Some(ui), Some(id)) = (ui, id) {
                    open_related_logs(&ui, id);
                }
            })
        });
        i.expiry.start(slint::TimerMode::Repeated, EXPIRY_CHECK, || with_current(|i| i.recheck_expiry()));
        i.render_filters();
        i.render_entry(None, SELECT_HINT);
        if ctx.data.is_none() {
            api.set_list_state(ViewState::Empty);
            api.set_list_message("資料服務未啟動,無法讀取帳本".into());
        }
    }

    fn on_shown(&self, _ui: &MainWindow) {
        self.inner.reload();
    }

    /// 只改狀態;外殼接著呼叫 `on_shown` 才查詢。
    fn on_navigate(&self, _ui: &MainWindow, filter: &str) {
        if filter.is_empty() {
            return;
        }
        let i = &self.inner;
        // 功能表「匯出帳本 CSV…」(CHG-20261218-01 決策 4):以目前的篩選匯出,篩選不變
        if let Some(a) = super::action::parse(filter) {
            if a == super::action::EXPORT_CSV {
                i.export();
            }
            return;
        }
        let Some(mut nav) = LedgerNav::parse(filter) else {
            i.notice("無法套用篩選條件", true);
            return;
        };
        {
            let mut st = i.st.borrow_mut();
            st.goto = nav.ledger_id.take();
            st.query.nav = nav;
            st.page = 1;
            st.selected = None;
            st.entry_seq += 1;
        }
        i.notice("", false);
        i.render_filters();
        i.sync_windows();
        i.render_rows(Some(0));
        i.render_entry(None, SELECT_HINT);
    }

    fn on_data_changed(&self, ui: &MainWindow, domain: Domain) {
        if ui.get_page() != Page::Ledger.index() as i32 {
            return; // 切回本頁時 on_shown 會重新查詢
        }
        let i = &self.inner;
        let full = {
            let st = i.st.borrow();
            st.list_busy || (domain == Domain::Ledger && st.page == 1)
        };
        match domain {
            Domain::Ledger | Domain::Members | Domain::Routes | Domain::Settings => {
                if full {
                    i.reload();
                } else {
                    i.query_list(Want::Counts);
                    i.load_selected();
                }
            }
            Domain::Logs | Domain::Mcp => {}
        }
    }
}

/// 過期只在讀取時判斷;內容停在畫面上時每隔這段時間重讀一次(使用者故事 6)。
const EXPIRY_CHECK: Duration = Duration::from_secs(60);
const ALL: &str = "全部";
const SELECT_HINT: &str = "選取一列以顯示請求與回應";
const PERIODS: [&str; 3] = ["近 24 小時", "近 7 天", "全部時間"];
const CUSTOM_PERIOD: &str = "自訂期間";

fn strings<'a>(v: impl IntoIterator<Item = &'a str>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(v.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

/// 選單第 `n` 項的值;第 0 項是「全部」。
fn option<S: AsRef<str>>(options: &[S], n: i32) -> Option<String> {
    let at = usize::try_from(n).ok()?.checked_sub(1)?;
    options.get(at).map(|s| s.as_ref().to_owned())
}

/// 值在選單中的位置;`None` 是第 0 項「全部」。
fn position<S: AsRef<str>>(options: &[S], value: Option<&str>) -> i32 {
    value.and_then(|v| options.iter().position(|o| o.as_ref() == v)).map_or(0, |p| p as i32 + 1)
}

/// 切到日誌頁並只看該次嘗試的日誌(spec 10.5.4)。格式由日誌頁(CHG-20261207-06)定義,只在這裡產生。
pub(super) fn open_related_logs(ui: &MainWindow, id: i64) {
    ui.invoke_navigate(Page::Logs.index() as i32, format!("{{\"ledger_id\":{id}}}").into());
}

impl State {
    /// 設定中的成員;目前篩選的成員已刪除時附在最後。
    fn member_options(&self) -> Vec<String> {
        with_current_value(&self.members, self.query.nav.deployment.as_deref())
    }

    fn route_options(&self) -> Vec<String> {
        with_current_value(&self.routes, self.query.nav.route.as_deref())
    }

    fn custom_period(&self) -> bool {
        self.query.nav.from.is_some() || self.query.nav.to.is_some()
    }

    fn pick_period(&mut self, n: i32) {
        if n as usize >= PERIODS.len() {
            return; // 「自訂期間」:維持其他頁給的起訖時間
        }
        let nav = &mut self.query.nav;
        (nav.from, nav.to) = (None, None);
        nav.period = [Some(Period::Last24Hours), Some(Period::Last7Days), None][n.max(0) as usize];
    }
}

fn with_current_value(known: &[String], current: Option<&str>) -> Vec<String> {
    let mut v = known.to_vec();
    if let Some(c) = current.filter(|c| known.iter().all(|k| k != c)) {
        v.push(c.to_owned());
    }
    v
}

impl Inner {
    fn ui(&self) -> Option<MainWindow> {
        self.st.borrow().ui.upgrade()
    }

    fn notice(&self, text: &str, error: bool) {
        if let Some(ui) = self.ui() {
            let api = ui.global::<LedgerApi>();
            api.set_notice(text.into());
            api.set_notice_error(error);
        }
    }

    /// 使用者改了篩選:回第 1 頁、清除選取。選到原本的項目時什麼都不做。
    fn pick(&self, f: impl FnOnce(&mut State)) {
        let before = self.st.borrow().query.clone();
        f(&mut self.st.borrow_mut());
        {
            let mut st = self.st.borrow_mut();
            if st.query == before {
                return;
            }
            st.page = 1;
            st.selected = None;
            st.entry_seq += 1;
        }
        self.render_entry(None, SELECT_HINT);
        self.change(|_| {});
    }

    /// 改變要看的清單(篩選、排序、頁碼)後重新載入並捲回頂端。
    fn change(&self, f: impl FnOnce(&mut State)) {
        {
            let mut st = self.st.borrow_mut();
            f(&mut st);
            st.goto = None;
        }
        self.notice("", false);
        self.render_filters();
        self.sync_windows();
        self.reload();
        self.reveal(0);
    }

    /// 已開的 Context 視窗跟著目前的篩選與排序(決策 14)。
    fn sync_windows(&self) {
        let q = self.st.borrow().query.clone();
        context_window::set_query(&q);
    }

    fn export(&self) {
        if std::mem::replace(&mut self.st.borrow_mut().exporting, true) {
            return;
        }
        self.notice("", false);
        self.render_export();
        // 匯出的是按下當時的篩選;對話框開著時帳本仍可操作
        let (now, q) = ((self.clock)(), self.st.borrow().query.clone());
        (self.save)(&ledger::csv_filename(now), Box::new(move |choice| with_current(|i| i.export_to(choice, q, now))));
    }

    fn export_to(&self, choice: Result<Option<PathBuf>, String>, q: LedgerQuery, now: i64) {
        let data = self.st.borrow().data.clone();
        let (path, data) = match (choice, data) {
            (Ok(Some(p)), Some(d)) => (p, d),
            (Ok(_), _) => return self.exported(Ok(String::new())),
            (Err(e), _) => return self.exported(Err(e)),
        };
        data.query(
            move |c| {
                let filter = q.nav.filter(c, now)?;
                let n = export_csv(c, &filter, &path).map_err(|e| DataError::Invalid(e.to_string()))?;
                Ok(format!("已匯出 {} 筆:{}", int(Some(n)), path.display()))
            },
            |r| with_current(|i| i.exported(r.map_err(|e| e.to_string()))),
        );
    }

    fn exported(&self, r: Result<String, String>) {
        self.st.borrow_mut().exporting = false;
        match r {
            Ok(text) => self.notice(&text, false),
            Err(e) => self.notice(&format!("匯出失敗:{e}"), true),
        }
        self.render_export();
    }

    fn render_export(&self) {
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        ui.global::<LedgerApi>().set_can_export(st.data.is_some() && !st.exporting && st.total <= ledger::CSV_MAX_ROWS);
    }

    fn open_window(&self) {
        let (ui, data, id, q, counter) = {
            let st = self.st.borrow();
            (st.ui.upgrade(), st.data.clone(), st.selected, st.query.clone(), st.counter.clone())
        };
        let (Some(ui), Some(data), Some(id)) = (ui, data, id) else { return };
        if let Err(e) = context_window::open(&ui, data, counter, self.clock, &q, id) {
            self.notice(&format!("無法開啟視窗:{e}"), true);
        }
    }

    fn reload(&self) {
        let want = {
            let st = self.st.borrow();
            st.goto.map_or(Want::Page(st.page), Want::Row)
        };
        self.query_list(want);
        self.load_selected();
    }

    fn query_list(&self, want: Want) {
        let (data, q, seq) = {
            let mut st = self.st.borrow_mut();
            let Some(data) = st.data.clone() else { return };
            st.list_seq += 1;
            st.list_busy = !matches!(want, Want::Counts);
            (data, st.query.clone(), st.list_seq)
        };
        let now = (self.clock)();
        data.query(move |c| snapshot(c, |c| load(c, &q, want, now)), move |r| with_current(|i| i.loaded(seq, r)));
    }

    fn loaded(&self, seq: u64, r: DataResult<Loaded>) {
        let Some(ui) = self.ui() else { return };
        let api = ui.global::<LedgerApi>();
        let mut reveal = None;
        let mut missing = None;
        let mut gone = false;
        {
            let mut st = self.st.borrow_mut();
            if seq != st.list_seq {
                return; // 較新的查詢已送出
            }
            st.list_busy = false;
            let l = match r {
                Ok(l) => l,
                Err(e) => {
                    (st.rows, st.total) = (Vec::new(), 0);
                    drop(st);
                    self.render_rows(None);
                    api.set_list_state(ViewState::Error);
                    api.set_list_message(format!("讀取帳本失敗:{e}").into());
                    return;
                }
            };
            (st.total, st.members, st.routes, st.local_now) = (l.total, l.members, l.routes, l.local_now);
            if let Some((page, rows)) = l.page {
                (st.page, st.rows) = (page, rows);
                if let Some(id) = st.goto.take() {
                    if l.missing {
                        missing = Some(id);
                    } else {
                        st.selected = Some(id);
                        reveal = st.rows.iter().position(|r| r.id == id);
                    }
                }
            } else {
                // 只更新了筆數,但畫面上的列已超出總筆數(較舊的列離開滾動期間),或上次讀取失敗而沒有列:整頁重新載入
                gone = (st.page - 1) * PAGE_SIZE + st.rows.len() as i64 > st.total || (st.rows.is_empty() && st.total > 0);
            }
            api.set_retention_text(
                if l.retention > 0 { format!("context 保存 {} 天", l.retention) } else { "context 不保存".to_owned() }.into(),
            );
        }
        if gone {
            let page = self.st.borrow().page;
            self.query_list(Want::Page(page));
            return;
        }
        self.render_filters();
        self.render_rows(reveal);
        if let Some(id) = missing {
            self.notice(&format!("找不到帳本列 #{id}"), true);
        }
        if reveal.is_some() {
            self.load_selected();
        }
    }

    fn select(&self, index: i32) {
        let picked = usize::try_from(index).ok().and_then(|n| self.st.borrow().rows.get(n).map(|r| r.id));
        let Some(id) = picked else { return };
        if self.st.borrow_mut().selected.replace(id) != Some(id) {
            self.render_entry(None, "載入中…");
        }
        self.render_rows(None);
        self.load_selected();
    }

    fn recheck_expiry(&self) {
        if self.ui().is_some_and(|ui| ui.global::<LedgerApi>().get_has_content()) {
            self.load_selected();
        }
        context_window::recheck_expiry();
    }

    /// 重新載入目前選取的紀錄(換選取,或資料改變後確認內容是否已過期)。
    fn load_selected(&self) {
        let (data, id, seq) = {
            let mut st = self.st.borrow_mut();
            let (Some(data), Some(id)) = (st.data.clone(), st.selected) else { return };
            st.entry_seq += 1;
            (data, id, st.entry_seq)
        };
        let now = (self.clock)();
        data.query(
            move |c| snapshot(c, |c| load_entry(c, id, now)),
            move |r| {
                with_current(|i| {
                    if i.st.borrow().entry_seq != seq {
                        return; // 已改選其他列
                    }
                    match r {
                        Ok(Some(e)) => {
                            i.render_entry(Some(&e), e.message());
                            i.count_logs(id, seq);
                        }
                        Ok(None) => i.render_entry(None, &format!("找不到帳本列 #{id}")),
                        Err(e) => i.render_entry(None, &format!("讀取內容失敗:{e}")),
                    }
                })
            },
        );
    }

    /// 讀完紀錄後再算相關日誌筆數;回來時已換選取或重讀就丟棄。
    fn count_logs(&self, id: i64, seq: u64) {
        let Some(counter) = self.st.borrow().counter.clone() else { return };
        counter.count(id, move |n| {
            with_current(|i| {
                if i.st.borrow().entry_seq == seq
                    && let Some(ui) = i.ui()
                {
                    ui.global::<LedgerApi>().set_related_text(related_text(n, false).into());
                }
            })
        });
    }

    fn reveal(&self, row: usize) {
        if let Some(ui) = self.ui() {
            let api = ui.global::<LedgerApi>();
            api.set_reveal_row(row as i32);
            api.set_reveal_seq(api.get_reveal_seq().wrapping_add(1));
        }
    }

    fn render_filters(&self) {
        let Some(ui) = self.ui() else { return };
        let (api, st) = (ui.global::<LedgerApi>(), self.st.borrow());
        let nav = &st.query.nav;
        let (members, routes) = (st.member_options(), st.route_options());
        // `local_now` 有值表示已載入過;之前還不知道有哪些成員
        let labels: Vec<String> = members
            .iter()
            .map(|m| member_text(Some(m), !st.local_now.is_empty() && !st.members.contains(m)))
            .collect();
        // 內容相同時不換 model:ComboBox 會把它當成新清單重設
        let set = |old: ModelRc<SharedString>, new: ModelRc<SharedString>, put: &dyn Fn(ModelRc<SharedString>)| {
            if !old.iter().eq(new.iter()) {
                put(new);
            }
        };
        let all = |v: &[String]| strings(std::iter::once(ALL).chain(v.iter().map(String::as_str)));
        set(api.get_members(), all(&labels), &|m| api.set_members(m));
        set(api.get_routes(), all(&routes), &|m| api.set_routes(m));
        let periods = PERIODS.into_iter().chain(st.custom_period().then_some(CUSTOM_PERIOD));
        set(api.get_periods(), strings(periods), &|m| api.set_periods(m));
        api.set_member(position(&members, nav.deployment.as_deref()));
        api.set_route(position(&routes, nav.route.as_deref()));
        api.set_status(position(&ledger::STATUSES, nav.status.as_deref()));
        api.set_period(match nav.period {
            Some(Period::Last24Hours) => 0,
            Some(Period::Last7Days) => 1,
            None if st.custom_period() => 3,
            None => 2,
        });
        api.set_fallback_only(nav.min_depth.is_some_and(|d| d > 0));
        api.set_fallback_text(match nav.min_depth {
            Some(d) if d > 1 => format!("只看 fallback(深度 ≥ {d})").into(),
            _ => "只看 fallback".into(),
        });
        api.set_oldest_first(st.query.order == LedgerOrder::OldestFirst);
    }

    fn render_rows(&self, reveal: Option<usize>) {
        let Some(ui) = self.ui() else { return };
        {
            let (api, st) = (ui.global::<LedgerApi>(), self.st.borrow());
            let view = |r: &LedgerRow| LedgerRowView {
                time: short_time(&r.local_ts, &st.local_now).into(),
                route: r.route_name.as_deref().unwrap_or(DASH).into(),
                member: member_text(r.deployment_id.as_deref(), r.deployment_id.as_ref().is_some_and(|d| !st.members.contains(d))).into(),
                slot: int(r.slot).into(),
                status: r.status.as_str().into(),
                kind: status_kind(&r.status),
                tokens: format!("{} / {}", int(r.tokens_in), int(r.tokens_out)).into(),
                cost: cost(r.cost_usd).into(),
                latency: seconds(r.latency_ms, "s").into(),
            };
            api.set_rows(ModelRc::new(VecModel::from(st.rows.iter().map(view).collect::<Vec<_>>())));
            api.set_selected(st.selected.and_then(|id| st.rows.iter().position(|r| r.id == id)).map_or(-1, |p| p as i32));
            let limit = if st.total > ledger::CSV_MAX_ROWS { "(超過 100,000 筆無法匯出,請縮小範圍)" } else { "" };
            api.set_range_text((range_text(st.total, st.page, st.rows.len()) + limit).into());
            api.set_has_prev(st.page > 1);
            api.set_has_next(st.page < clamp_page(st.total, i64::MAX));
            if st.data.is_some() && !st.list_busy {
                api.set_list_state(if st.rows.is_empty() { ViewState::Empty } else { ViewState::Ready });
                api.set_list_message("沒有符合條件的紀錄".into());
            }
        }
        self.render_export();
        if let Some(r) = reveal {
            self.reveal(r);
        }
    }

    fn render_entry(&self, e: Option<&Entry>, message: &str) {
        let Some(ui) = self.ui() else { return };
        let api = ui.global::<LedgerApi>();
        let payload = e.and_then(|e| match &e.payload {
            PayloadView::Ok(p) => Some(p),
            _ => None,
        });
        api.set_context_title(e.map_or_else(|| "Context".to_owned(), |e| format!("Context · #{} · {}", e.row.id, e.path())).into());
        api.set_has_row(e.is_some());
        api.set_has_content(payload.is_some());
        // 筆數稍後由 count_logs 補上;同一列重讀時保留原本的筆數
        let id = e.map(|e| e.row.id);
        if std::mem::replace(&mut self.st.borrow_mut().shown, id) != id {
            api.set_related_text(related_text(None, false).into());
        }
        api.set_context_message(message.into());
        api.set_details(e.map(Entry::details).unwrap_or_default().into());
        api.set_error(e.and_then(|e| e.row.error.as_deref()).unwrap_or_default().into());
        api.set_redacted(payload.is_some_and(|p| p.redacted));
        api.set_truncated(payload.is_some_and(|p| p.truncated));
        api.set_request(payload.map(|p| p.request_json.as_str()).unwrap_or_default().into());
        api.set_response(payload.and_then(|p| p.response_text.as_deref()).unwrap_or_default().into());
    }
}

/// 「相關日誌」按鈕與連結的文字:窗格「相關日誌(n)」、視窗「相關日誌 n 筆」(mockup);還不知道筆數時只有「相關日誌」。
pub(super) fn related_text(n: Option<usize>, window: bool) -> String {
    match (n, window) {
        (None, _) => "相關日誌".to_owned(),
        (Some(n), false) => format!("相關日誌({n})"),
        (Some(n), true) => format!("相關日誌 {n} 筆"),
    }
}

/// 結果的顏色(決策 5):0 成功、1 略過、2 失敗。
pub(super) fn status_kind(status: &str) -> i32 {
    match status {
        "ok" => 0,
        "skipped_precheck" => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{Duration, SystemTime};

    /// 暫存資料目錄(不用使用者的資料);結束時刪除。
    struct Home(PathBuf);
    impl Home {
        fn new(tag: &str) -> Home {
            let unique = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("spillway-ledger-cache-{tag}-{}-{unique}", std::process::id()));
            fs::create_dir_all(logs::logs_dir(&dir)).unwrap();
            Home(dir)
        }
        fn file(&self, name: &str) -> PathBuf {
            logs::logs_dir(&self.0).join(format!("spillway-{name}.jsonl"))
        }
        /// 每個 id 一行;`id` 為 0 時不帶 ledger_id。
        fn append(&self, name: &str, ids: &[i64]) {
            let mut f = fs::OpenOptions::new().create(true).append(true).open(self.file(name)).unwrap();
            for id in ids {
                f.write_all(line(*id).as_bytes()).unwrap();
            }
        }
        /// 原地改寫(長度不變),並把修改時間設回 `mtime`:模擬「內容變了但檔案清單、大小與時間都沒變」。
        fn rewrite_quietly(&self, name: &str, from: i64, to: i64, mtime: SystemTime) {
            let p = self.file(name);
            let text = fs::read_to_string(&p).unwrap().replace(&format!("\"ledger_id\":{from}}}"), &format!("\"ledger_id\":{to}}}"));
            fs::write(&p, text).unwrap();
            File::options().write(true).open(&p).unwrap().set_modified(mtime).unwrap();
        }
        fn mtime(&self, name: &str) -> SystemTime {
            fs::metadata(self.file(name)).unwrap().modified().unwrap()
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn line(id: i64) -> String {
        let id = if id == 0 { String::new() } else { format!(",\"ledger_id\":{id}") };
        format!("{{\"v\":1,\"ts\":\"2026-12-10T00:00:00.000Z\",\"level\":\"info\",\"component\":\"cli\",\"event\":\"cli_exited\",\"message\":\"m\"{id}}}\n")
    }

    #[test]
    fn unchanged_files_are_not_read_again() {
        let h = Home::new("same");
        h.append("20261201-001", &[1, 1, 0]);
        h.append("20261202-001", &[1]);
        let mut c = LogCountCache::default();
        assert_eq!(c.count(&h.0, 1).unwrap(), 3);
        // 內容換掉但清單、大小、時間都沒變:快取不重讀,所以還是 3(重讀會得到 1)
        h.rewrite_quietly("20261201-001", 1, 7, h.mtime("20261201-001"));
        assert_eq!(c.count(&h.0, 1).unwrap(), 3);
        assert_eq!(logs::count_by_ledger_id(&h.0, 1).unwrap(), 1, "前提:重讀的結果不同");
    }

    #[test]
    fn appended_lines_and_new_files_are_added_without_rereading_old_files() {
        let h = Home::new("append");
        h.append("20261201-001", &[1, 1]);
        h.append("20261202-001", &[1, 2]);
        let mut c = LogCountCache::default();
        assert_eq!((c.count(&h.0, 1).unwrap(), c.count(&h.0, 2).unwrap()), (3, 1));
        // 舊檔悄悄改掉:之後只讀新增的部分,所以舊檔的 2 筆仍算 id 1
        h.rewrite_quietly("20261201-001", 1, 7, h.mtime("20261201-001"));
        h.append("20261202-001", &[1, 2, 0]);
        assert_eq!((c.count(&h.0, 1).unwrap(), c.count(&h.0, 2).unwrap()), (4, 2));
        // 輪替到新檔
        h.append("20261203-001", &[2, 1]);
        assert_eq!((c.count(&h.0, 1).unwrap(), c.count(&h.0, 2).unwrap()), (5, 3));
    }

    /// 驗收發現 2:讀一次就供所有列使用;寫入中換列只補新增,不讓其他列的數字作廢。
    #[test]
    fn one_read_serves_every_row_even_while_logs_are_written() {
        let h = Home::new("all");
        h.append("20261201-001", &[1, 2, 2]);
        h.append("20261202-001", &[3]);
        let mut c = LogCountCache::default();
        assert_eq!(c.count(&h.0, 1).unwrap(), 1);
        // 舊檔悄悄改掉:別的列不再讀檔,所以仍是第一次讀到的數字(重讀會得到 0)
        h.rewrite_quietly("20261201-001", 2, 7, h.mtime("20261201-001"));
        // 沒有日誌的列也不觸發重讀
        assert_eq!(c.count(&h.0, 8).unwrap(), 0);
        assert_eq!(c.count(&h.0, 2).unwrap(), 2);
        // 新增的部分有第一次出現的列,也一併算上
        h.append("20261202-001", &[3, 2, 9]);
        assert_eq!((c.count(&h.0, 3).unwrap(), c.count(&h.0, 2).unwrap(), c.count(&h.0, 9).unwrap(), c.count(&h.0, 8).unwrap()), (2, 3, 1, 0));
    }

    #[test]
    fn a_half_written_line_is_counted_once_when_complete() {
        let h = Home::new("half");
        h.append("20261201-001", &[1]);
        let mut c = LogCountCache::default();
        assert_eq!(c.count(&h.0, 1).unwrap(), 1);
        let whole = line(1);
        let (head, tail) = whole.split_at(20);
        fs::OpenOptions::new().append(true).open(h.file("20261201-001")).unwrap().write_all(head.as_bytes()).unwrap();
        assert_eq!(c.count(&h.0, 1).unwrap(), 1);
        fs::OpenOptions::new().append(true).open(h.file("20261201-001")).unwrap().write_all(tail.as_bytes()).unwrap();
        assert_eq!(c.count(&h.0, 1).unwrap(), 2);
    }

    #[test]
    fn a_removed_or_rewritten_file_is_counted_again() {
        let h = Home::new("removed");
        h.append("20261201-001", &[1, 1]);
        h.append("20261202-001", &[1]);
        h.append("20261203-001", &[1]);
        let mut c = LogCountCache::default();
        assert_eq!(c.count(&h.0, 1).unwrap(), 4);
        // 過期刪除
        fs::remove_file(h.file("20261201-001")).unwrap();
        assert_eq!(c.count(&h.0, 1).unwrap(), 2);
        // 舊檔改寫且時間變了
        let t = h.mtime("20261202-001") + Duration::from_secs(10);
        h.rewrite_quietly("20261202-001", 1, 7, t);
        assert_eq!(c.count(&h.0, 1).unwrap(), 1);
        // 最新的檔案變短(不是單純增加)
        fs::write(h.file("20261203-001"), "").unwrap();
        assert_eq!(c.count(&h.0, 1).unwrap(), 0);
    }

    #[test]
    fn no_log_folder_counts_zero() {
        let h = Home::new("none");
        fs::remove_dir_all(logs::logs_dir(&h.0)).unwrap();
        let mut c = LogCountCache::default();
        assert_eq!(c.count(&h.0, 1).unwrap(), 0);
        fs::create_dir_all(logs::logs_dir(&h.0)).unwrap();
        h.append("20261201-001", &[1]);
        assert_eq!(c.count(&h.0, 1).unwrap(), 1);
    }

    fn event(id: Option<i64>) -> logs::LogEvent {
        logs::LogEvent::CliExited { member: "m".into(), exit_code: Some(0), duration_ms: 1, timed_out: false, ledger_id: id }
    }

    /// 真正的寫入端:依大小輪替、換日開新檔、刪過期檔,寫入端全程開著檔。每隔幾筆就和重讀全部的結果比對。
    #[test]
    fn matches_a_full_read_while_the_writer_rotates_and_prunes() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicI64, Ordering};
        let h = Home::new("writer");
        let clock = Arc::new(AtomicI64::new(1_765_000_000_000));
        let c2 = clock.clone();
        let w = logs::LogWriter::open_with_clock(
            &h.0,
            logs::LogPolicy { retention_days: 2, max_file_bytes: 1500 },
            Box::new(move || c2.load(Ordering::SeqCst)),
        )
        .unwrap();
        let mut c = LogCountCache::default();
        for i in 0..600i64 {
            w.write(&event(match i % 4 { 0 => None, k => Some(k) }), &[]).unwrap();
            clock.fetch_add(1000, Ordering::SeqCst);
            if i % 150 == 149 {
                clock.fetch_add(86_400_000, Ordering::SeqCst);
                w.prune().unwrap();
            }
            if i % 7 == 0 {
                for q in 1..=3 {
                    assert_eq!(c.count(&h.0, q).unwrap(), logs::count_by_ledger_id(&h.0, q).unwrap(), "第 {i} 筆,id {q}");
                }
            }
        }
    }

    #[test]
    fn the_newest_file_deleted_and_recreated_with_the_same_name_is_counted_again() {
        let h = Home::new("recreated");
        h.append("20261201-001", &[1, 1, 1]);
        let mut c = LogCountCache::default();
        assert_eq!(c.count(&h.0, 1).unwrap(), 3);
        fs::remove_file(h.file("20261201-001")).unwrap();
        // 寫入端每行都有到毫秒的時間,重建的檔第一行與原本不同
        let later = [2, 2, 2, 2, 1].map(|id| line(id).replace("00:00:00.000Z", "00:00:05.000Z")).concat();
        fs::write(h.file("20261201-001"), later).unwrap();
        assert_eq!(c.count(&h.0, 1).unwrap(), 1);
    }

    #[test]
    fn other_file_names_are_ignored() {
        let h = Home::new("names");
        h.append("20261201-001", &[1, 2]);
        for stray in ["spillway-x.jsonl", "spillway-20261201-0002.jsonl", "spillway-2026120-001.jsonl", "spillway-202612011-001.jsonl", "spillway-20261399-001.jsonl", "spillway-20270229-001.jsonl", "other.jsonl"] {
            fs::write(logs::logs_dir(&h.0).join(stray), line(1)).unwrap();
        }
        let mut c = LogCountCache::default();
        assert_eq!((c.count(&h.0, 1).unwrap(), c.count(&h.0, 2).unwrap()), (1, 1));
        // 舊檔悄悄改掉後再寫入:雜檔不影響「只補新增」,所以舊內容仍算 id 1
        h.rewrite_quietly("20261201-001", 2, 7, h.mtime("20261201-001"));
        h.append("20261201-001", &[1]);
        assert_eq!(c.count(&h.0, 1).unwrap(), 2);
        assert_eq!(c.count(&h.0, 2).unwrap(), 1);
    }

    /// 同一天超過 999 個檔:序號依數字排序,`-1000` 才是最新的檔。
    #[test]
    fn sequence_numbers_past_999_keep_file_order() {
        let h = Home::new("seq");
        h.append("20261201-999", &[1, 2]);
        h.append("20261201-1000", &[1]);
        let mut c = LogCountCache::default();
        assert_eq!((c.count(&h.0, 1).unwrap(), c.count(&h.0, 2).unwrap()), (2, 1));
        h.rewrite_quietly("20261201-999", 2, 7, h.mtime("20261201-999"));
        h.append("20261201-1000", &[2]);
        assert_eq!(c.count(&h.0, 2).unwrap(), 2, "只補新增:舊檔的 id 2 仍算");
    }

    #[test]
    fn more_than_one_megabyte_appended_and_overlong_lines() {
        let h = Home::new("big");
        h.append("20261201-001", &[1]);
        let mut c = LogCountCache::default();
        assert_eq!(c.count(&h.0, 1).unwrap(), 1);
        let ids: Vec<i64> = (0..9000).map(|i| if i % 2 == 0 { 1 } else { 2 }).collect();
        h.append("20261201-001", &ids);
        assert_eq!(c.count(&h.0, 1).unwrap(), logs::count_by_ledger_id(&h.0, 1).unwrap());
        let long = line(1).replace("\"message\":\"m\"", &format!("\"message\":\"{}\"", "a".repeat(70_000)));
        fs::OpenOptions::new().append(true).open(h.file("20261201-001")).unwrap().write_all(long.as_bytes()).unwrap();
        h.append("20261201-001", &[1]);
        assert_eq!(c.count(&h.0, 1).unwrap(), logs::count_by_ledger_id(&h.0, 1).unwrap());
    }
}
