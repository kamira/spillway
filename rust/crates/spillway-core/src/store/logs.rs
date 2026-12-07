//! 日誌檔(D-8;CHG-20261207-06;spec 10.5)。歸屬:D-8 日誌 的分頁 CHG。
//!
//! 檔案在資料目錄的 `logs/`,JSON Lines(UTF-8、LF),每行一筆事件:`v`(1)、`ts`(UTC,毫秒)、`level`、`component`、
//! `event`(代碼)、`message`,以及可省略的 `until`(冷卻至,UTC)與 `ledger_id`。檔名 `spillway-YYYYMMDD-NNN.jsonl`
//! (UTC 日期加序號),輪替只開新檔、不改名。
//!
//! 寫入只收 [`LogEvent`]:每種事件只有固定欄位,**沒有可放 prompt、回應或上游錯誤內文的欄位**;名稱類欄位去除控制字元、
//! 遮罩並截短,整則訊息再遮罩一次(規則同 Python 版 `redact.py`,spec 2.4.4)。新增事件時不得加入任意文字欄位。
//!
//! 正式程式尚未呼叫 [`LogWriter`]:把閘道事件接上由協調 CHG 施作(介面見 CHG-20261207-06)。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;

// ── 格式 ────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Component {
    Gateway,
    Router,
    Mcp,
    Cli,
    Database,
    Config,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayFailure {
    PortInUse,
    PermissionDenied,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseFailure {
    Busy,
    Newer,
    Corrupt,
    Other,
}

/// slot 內的優先權重(spec 4.4)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    High,
    Medium,
    Low,
}

/// 成員被篩掉的原因(spec 4.5.3)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Disabled,
    ModeChatExcludesCli,
    CtxExceeded,
    ToolsUnsupported,
    VisionUnsupported,
    AdapterUnavailable,
    Cooling,
    ConcurrencyFull,
    QuotaExhausted,
    Unhealthy,
    SkippedPrecheck,
    ShuttingDown,
}

impl SkipReason {
    pub const ALL: [SkipReason; 12] = [
        SkipReason::Disabled,
        SkipReason::ModeChatExcludesCli,
        SkipReason::CtxExceeded,
        SkipReason::ToolsUnsupported,
        SkipReason::VisionUnsupported,
        SkipReason::AdapterUnavailable,
        SkipReason::Cooling,
        SkipReason::ConcurrencyFull,
        SkipReason::QuotaExhausted,
        SkipReason::Unhealthy,
        SkipReason::SkippedPrecheck,
        SkipReason::ShuttingDown,
    ];

    pub fn text(self) -> &'static str {
        match self {
            SkipReason::Disabled => "已停用",
            SkipReason::ModeChatExcludesCli => "chat route 不使用 CLI 成員",
            SkipReason::CtxExceeded => "超過 context 上限",
            SkipReason::ToolsUnsupported => "不支援工具呼叫",
            SkipReason::VisionUnsupported => "不支援影像",
            SkipReason::AdapterUnavailable => "adapter 無法使用",
            SkipReason::Cooling => "冷卻中",
            SkipReason::ConcurrencyFull => "已達並行上限",
            SkipReason::QuotaExhausted => "額度用完",
            SkipReason::Unhealthy => "健康檢查未通過",
            SkipReason::SkippedPrecheck => "預估花費超過剩餘額度",
            SkipReason::ShuttingDown => "閘道關閉中",
        }
    }
}

/// 上游失敗與冷卻的種類(`usage_ledger.status` 的三種失敗)。不帶錯誤內文:內文可能回顯 prompt。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamFailure {
    Error,
    RateLimited,
    QuotaExhausted,
}

impl UpstreamFailure {
    fn text(self) -> &'static str {
        match self {
            UpstreamFailure::Error => "呼叫失敗",
            UpstreamFailure::RateLimited => "請求過於頻繁",
            UpstreamFailure::QuotaExhausted => "額度用完",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    Merge,
    Replace,
}

/// 可寫入的事件(spec 10.5.1)。`ledger_id` 是相關的 `usage_ledger.id`;時間為 Unix 毫秒。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogEvent {
    GatewayStarted { addr: SocketAddr },
    GatewayFailed { addr: SocketAddr, kind: GatewayFailure },
    GatewayStopped,
    DatabaseChecked { schema_version: u32 },
    DatabaseFailed { kind: DatabaseFailure },
    RouteSelected { route: String, member: String, slot: u32, weight: Weight, ledger_id: Option<i64> },
    /// 被略過的成員沒有自己的帳本列:`ledger_id` 填同一次請求下一次嘗試的列(AC-24)。
    RouteSkipped { route: String, member: String, reason: SkipReason, until_ms: Option<i64>, ledger_id: Option<i64> },
    NoCandidate { route: String },
    UpstreamFailed { member: String, kind: UpstreamFailure, http_status: Option<u16>, ledger_id: Option<i64> },
    CoolingStarted { member: String, kind: UpstreamFailure, until_ms: Option<i64>, ledger_id: Option<i64> },
    CliExited { member: String, exit_code: Option<i32>, duration_ms: u64, timed_out: bool, ledger_id: Option<i64> },
    McpSessionOpened { group: String, client: Option<String> },
    McpSessionClosed { group: String },
    ConfigImported { mode: ImportMode, added: u32, updated: u32, removed: u32 },
    TokenRotated,
}

impl LogEvent {
    /// 檔案中的 `event` 代碼。
    pub fn code(&self) -> &'static str {
        match self {
            LogEvent::GatewayStarted { .. } => "gateway_started",
            LogEvent::GatewayFailed { .. } => "gateway_failed",
            LogEvent::GatewayStopped => "gateway_stopped",
            LogEvent::DatabaseChecked { .. } => "database_checked",
            LogEvent::DatabaseFailed { .. } => "database_failed",
            LogEvent::RouteSelected { .. } => "route_selected",
            LogEvent::RouteSkipped { .. } => "route_skipped",
            LogEvent::NoCandidate { .. } => "no_candidate",
            LogEvent::UpstreamFailed { .. } => "upstream_failed",
            LogEvent::CoolingStarted { .. } => "cooling_started",
            LogEvent::CliExited { .. } => "cli_exited",
            LogEvent::McpSessionOpened { .. } => "mcp_session_opened",
            LogEvent::McpSessionClosed { .. } => "mcp_session_closed",
            LogEvent::ConfigImported { .. } => "config_imported",
            LogEvent::TokenRotated => "token_rotated",
        }
    }

    pub fn level(&self) -> Level {
        match self {
            LogEvent::GatewayFailed { .. }
            | LogEvent::DatabaseFailed { .. }
            | LogEvent::NoCandidate { .. }
            | LogEvent::UpstreamFailed { .. }
            | LogEvent::CliExited { timed_out: true, .. } => Level::Error,
            LogEvent::CliExited { exit_code: Some(0), .. } => Level::Info,
            LogEvent::CliExited { .. }
            | LogEvent::RouteSkipped { .. }
            | LogEvent::CoolingStarted { .. }
            | LogEvent::TokenRotated => Level::Warning,
            _ => Level::Info,
        }
    }

    pub fn component(&self) -> Component {
        match self {
            LogEvent::GatewayStarted { .. } | LogEvent::GatewayFailed { .. } | LogEvent::GatewayStopped => Component::Gateway,
            LogEvent::DatabaseChecked { .. } | LogEvent::DatabaseFailed { .. } => Component::Database,
            LogEvent::RouteSelected { .. }
            | LogEvent::RouteSkipped { .. }
            | LogEvent::NoCandidate { .. }
            | LogEvent::UpstreamFailed { .. }
            | LogEvent::CoolingStarted { .. } => Component::Router,
            LogEvent::CliExited { .. } => Component::Cli,
            LogEvent::McpSessionOpened { .. } | LogEvent::McpSessionClosed { .. } => Component::Mcp,
            LogEvent::ConfigImported { .. } | LogEvent::TokenRotated => Component::Config,
        }
    }

    fn ledger_id(&self) -> Option<i64> {
        match self {
            LogEvent::RouteSelected { ledger_id, .. }
            | LogEvent::RouteSkipped { ledger_id, .. }
            | LogEvent::UpstreamFailed { ledger_id, .. }
            | LogEvent::CoolingStarted { ledger_id, .. }
            | LogEvent::CliExited { ledger_id, .. } => *ledger_id,
            _ => None,
        }
    }

    fn until_ms(&self) -> Option<i64> {
        match self {
            LogEvent::RouteSkipped { until_ms, .. } | LogEvent::CoolingStarted { until_ms, .. } => *until_ms,
            _ => None,
        }
    }

    /// 顯示文字;名稱類欄位一律經 [`clean_name`]。
    fn message(&self, secrets: &[&str]) -> String {
        let n = |s: &str| clean_name(s, secrets);
        match self {
            LogEvent::GatewayStarted { addr } => format!("啟動,綁定 {addr}"),
            LogEvent::GatewayFailed { addr, kind } => {
                let why = match kind {
                    GatewayFailure::PortInUse => "埠號已被占用",
                    GatewayFailure::PermissionDenied => "沒有權限",
                    GatewayFailure::Other => "其他錯誤",
                };
                format!("無法監聽 {addr}:{why}")
            }
            LogEvent::GatewayStopped => "已停止".into(),
            LogEvent::DatabaseChecked { schema_version } => format!("資料庫檢查完成(schema v{schema_version})"),
            LogEvent::DatabaseFailed { kind } => {
                let why = match kind {
                    DatabaseFailure::Busy => "資料庫忙碌",
                    DatabaseFailure::Newer => "schema 版本較新",
                    DatabaseFailure::Corrupt => "檔案毀損",
                    DatabaseFailure::Other => "其他錯誤",
                };
                format!("資料庫檢查失敗:{why}")
            }
            LogEvent::RouteSelected { route, member, slot, weight, .. } => {
                let w = match weight {
                    Weight::High => "高",
                    Weight::Medium => "中",
                    Weight::Low => "低",
                };
                format!("選擇 {}({},slot {slot},權重 {w})", n(member), n(route))
            }
            LogEvent::RouteSkipped { route, member, reason, .. } => format!("略過 {}:{}({})", n(member), reason.text(), n(route)),
            LogEvent::NoCandidate { route } => format!("沒有可用的候選成員({})", n(route)),
            LogEvent::UpstreamFailed { member, kind, http_status, .. } => {
                let http = http_status.map(|s| format!("(HTTP {s})")).unwrap_or_default();
                format!("{} 上游錯誤:{}{http}", n(member), kind.text())
            }
            LogEvent::CoolingStarted { member, kind, .. } => format!("{} 進入冷卻:{}", n(member), kind.text()),
            LogEvent::CliExited { member, exit_code, duration_ms, timed_out, .. } => {
                let secs = format!("{}.{} 秒", duration_ms / 1000, duration_ms % 1000 / 100);
                match (timed_out, exit_code) {
                    (true, _) => format!("{} 子行程逾時 {secs},已終止", n(member)),
                    (false, Some(c)) => format!("{} 子行程結束碼 {c},耗時 {secs}", n(member)),
                    (false, None) => format!("{} 子行程異常結束,耗時 {secs}", n(member)),
                }
            }
            LogEvent::McpSessionOpened { group, client } => {
                let c = client.as_deref().map(|c| format!("({})", n(c))).unwrap_or_default();
                format!("session 開啟:{}{c}", n(group))
            }
            LogEvent::McpSessionClosed { group } => format!("session 關閉:{}", n(group)),
            LogEvent::ConfigImported { mode, added, updated, removed } => {
                let m = match mode {
                    ImportMode::Merge => "merge",
                    ImportMode::Replace => "replace",
                };
                format!("匯入設定({m}):新增 {added}、更新 {updated}、刪除 {removed}")
            }
            LogEvent::TokenRotated => "存取 token 已重新產生".into(),
        }
    }
}

/// 讀出的一筆事件;時間為 Unix 毫秒。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub ts_ms: i64,
    pub level: Level,
    pub component: Component,
    pub event: String,
    pub message: String,
    pub until_ms: Option<i64>,
    pub ledger_id: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct Line {
    v: u32,
    ts: String,
    level: Level,
    component: Component,
    event: String,
    message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ledger_id: Option<i64>,
}

fn utc(ms: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

fn ts_text(ms: i64) -> String {
    utc(ms)
        .format(format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"))
        .expect("固定格式")
}

fn ts_parse(s: &str) -> Option<i64> {
    let t = OffsetDateTime::parse(s, &Rfc3339).ok()?;
    i64::try_from(t.unix_timestamp_nanos().div_euclid(1_000_000)).ok()
}

/// 一筆事件的檔案內容(含結尾換行)。`secrets` 為當下已知的秘密值(例如 `credential_ref` 解析出的值)。
pub fn encode(ts_ms: i64, event: &LogEvent, secrets: &[&str]) -> String {
    let line = Line {
        v: 1,
        ts: ts_text(ts_ms),
        level: event.level(),
        component: event.component(),
        event: event.code().to_owned(),
        message: redact(&event.message(secrets), secrets).0,
        until: event.until_ms().map(ts_text),
        ledger_id: event.ledger_id(),
    };
    let mut s = serde_json::to_string(&line).expect("只有字串與整數");
    s.push('\n');
    s
}

/// 解析一行(不含換行);不是有效事件時為 `None`。未知欄位略過。
pub fn parse_line(line: &str) -> Option<LogEntry> {
    let l: Line = serde_json::from_str(line).ok()?;
    Some(LogEntry {
        ts_ms: ts_parse(&l.ts)?,
        level: l.level,
        component: l.component,
        event: l.event,
        message: l.message,
        until_ms: l.until.as_deref().and_then(ts_parse),
        ledger_id: l.ledger_id,
    })
}

// ── 遮罩 ────────────────────────────────────────────────

pub const MASK: &str = "[REDACTED]";
const MIN_SECRET_LEN: usize = 4;
const MAX_NAME_CHARS: usize = 128;

/// Python 的空白定義(`str.isspace`):Unicode 空白加 U+001C–U+001F。
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// 名稱類欄位:去除控制字元、行分隔與雙向文字控制,遮罩後截到 128 字元。去除前後各遮罩一次——
/// 秘密本身可能含控制字元,去除後也可能拼出新的 `sk-`;截短最後做,以免截斷的秘密認不出來。
fn clean_name(s: &str, secrets: &[&str]) -> String {
    let drop = |c: char| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let once: String = redact(s, secrets).0.chars().filter(|c| !drop(*c)).collect();
    redact(&once, secrets).0.chars().take(MAX_NAME_CHARS).collect()
}

/// 遮罩疑似金鑰的文字,回傳(結果, 是否命中)。規則與 Python 版 `redact.py` 逐字相同(`tests/parity/test_cross_logs.py`):
/// 呼叫端給的秘密(去頭尾空白後至少 4 字元)、`sk-` 加至少 4 個金鑰字元、`Bearer` 之後的值。
pub fn redact(text: &str, secrets: &[&str]) -> (String, bool) {
    let mut extra: Vec<&str> = secrets
        .iter()
        .flat_map(|s| [*s, s.trim_matches(is_space)])
        .filter(|s| s.trim_matches(is_space).chars().count() >= MIN_SECRET_LEN)
        .collect();
    extra.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
    let mut out = text.to_owned();
    let mut hit = false;
    for s in extra {
        if out.contains(s) {
            out = out.replace(s, MASK);
            hit = true;
        }
    }
    for rule in [sk_match as fn(&str, usize) -> Option<(usize, usize)>, bearer_match] {
        let (next, n) = substitute(&out, rule);
        out = next;
        hit |= n;
    }
    (out, hit)
}

/// 由左到右以 [`MASK`] 取代 `rule(文字, 起點)` 回傳的範圍(值的起點與終點)。
fn substitute(text: &str, rule: fn(&str, usize) -> Option<(usize, usize)>) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut i, mut hit) = (0, 0, false);
    while i < text.len() {
        if let Some((from, to)) = rule(text, i) {
            out.push_str(&text[copied..from]);
            out.push_str(MASK);
            (copied, i, hit) = (to, to, true);
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&text[copied..]);
    (out, hit)
}

fn sk_match(text: &str, i: usize) -> Option<(usize, usize)> {
    let rest = text[i..].strip_prefix("sk-")?;
    let n = rest.bytes().take_while(|b| b.is_ascii_alphanumeric() || b"_.+/=-".contains(b)).count();
    (n >= 4 && sk_boundary(&text.as_bytes()[..i])).then_some((i, i + 3 + n))
}

/// `sk-` 前面是邊界:前一字元不是英數字,或前面是 JSON 跳脫、`\uXXXX`、`%XX`。
fn sk_boundary(before: &[u8]) -> bool {
    let hex = |b: &[u8]| b.iter().all(u8::is_ascii_hexdigit);
    match before {
        [] => true,
        [.., b] if !b.is_ascii_alphanumeric() => true,
        [.., b'\\', b'n' | b'r' | b't' | b'b' | b'f'] => true,
        _ => {
            let n = before.len();
            (n >= 6 && &before[n - 6..n - 4] == b"\\u" && hex(&before[n - 4..])) || (n >= 3 && before[n - 3] == b'%' && hex(&before[n - 2..]))
        }
    }
}

fn bearer_match(text: &str, i: usize) -> Option<(usize, usize)> {
    const WORD: usize = "bearer".len();
    if !text.as_bytes()[i..].get(..WORD)?.eq_ignore_ascii_case(b"bearer") {
        return None;
    }
    if text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let sep = &text[i + WORD..];
    let sep_len: usize = sep.chars().take_while(|c| is_space(*c) || matches!(c, ':' | '=')).map(char::len_utf8).sum();
    // 分隔至少一個字元;值從最長的分隔之後開始,不成立就逐字元退回(同 regex 的回溯,例如 `Bearer ==`)
    let starts = sep[..sep_len].char_indices().map(|(p, c)| i + WORD + p + c.len_utf8());
    for from in starts.collect::<Vec<_>>().into_iter().rev() {
        let value = &text[from..];
        let len: usize = value.chars().take_while(|c| !is_space(*c) && !matches!(c, '"' | '\'')).map(char::len_utf8).sum();
        if len > 0 && &value[..len] != MASK {
            return Some((from, from + len));
        }
    }
    None
}

// ── 檔案 ────────────────────────────────────────────────

pub fn logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

/// 日誌檔的身分;順序即時間順序。日期為 `YYYYMMDD` 的整數(UTC)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct FileId {
    date: u32,
    seq: u32,
}

impl FileId {
    fn name(self) -> String {
        format!("spillway-{:08}-{:03}.jsonl", self.date, self.seq)
    }

    /// 檔名必須與 [`name`](Self::name) 產生的完全相同,日期必須存在(刪除過期檔以此為準)。
    fn parse(name: &str) -> Option<FileId> {
        let (date, seq) = name.strip_prefix("spillway-")?.strip_suffix(".jsonl")?.split_once('-')?;
        let id = FileId { date: date.parse().ok()?, seq: seq.parse().ok()? };
        time::Date::parse(date, format_description!("[year][month][day]")).ok()?;
        (id.name() == name).then_some(id)
    }
}

fn date_of(ms: i64) -> u32 {
    let d = utc(ms).date();
    d.year().unsigned_abs() * 10_000 + u32::from(u8::from(d.month())) * 100 + u32::from(d.day())
}

/// `logs/` 內的日誌檔(一般檔案、檔名符合),舊到新。目錄不存在時為空。
fn list_files(data_dir: &Path) -> io::Result<Vec<FileId>> {
    let rd = match fs::read_dir(logs_dir(data_dir)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    let mut v = Vec::new();
    for e in rd {
        let e = e?;
        // DirEntry::file_type 不跟隨連結
        if let Some(id) = e.file_name().to_str().and_then(FileId::parse).filter(|_| e.file_type().is_ok_and(|t| t.is_file())) {
            v.push(id);
        }
    }
    v.sort_unstable();
    Ok(v)
}

/// 輪替與保存(spec 10.5.3;D-6 可調)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogPolicy {
    /// 保存天數;0 視為 1。
    pub retention_days: u32,
    pub max_file_bytes: u64,
}

impl Default for LogPolicy {
    fn default() -> Self {
        LogPolicy { retention_days: 14, max_file_bytes: 10 * 1024 * 1024 }
    }
}

type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

struct Current {
    id: FileId,
    file: File,
    len: u64,
}

struct WriterState {
    policy: LogPolicy,
    current: Option<Current>,
}

/// 日誌寫入端。同一資料目錄只能有一個(由 `spillway.lock` 保證);可跨執行緒共用。
/// `write` 是同步的檔案 I/O:不要在非同步工作或 GUI 執行緒直接呼叫。
pub struct LogWriter {
    data_dir: PathBuf,
    clock: Clock,
    state: Mutex<WriterState>,
}

impl LogWriter {
    pub fn open(data_dir: &Path, policy: LogPolicy) -> io::Result<LogWriter> {
        Self::open_with_clock(data_dir, policy, Box::new(now_ms))
    }

    /// 同 [`open`](Self::open),可注入時鐘(Unix 毫秒;測試用)。
    pub fn open_with_clock(data_dir: &Path, policy: LogPolicy, clock: Clock) -> io::Result<LogWriter> {
        fs::create_dir_all(logs_dir(data_dir))?;
        Ok(LogWriter { data_dir: data_dir.to_path_buf(), clock, state: Mutex::new(WriterState { policy, current: None }) })
    }

    /// 寫一筆事件;`secrets` 為當下已知、不得出現在日誌的值。失敗時下次寫入會重新開檔。
    pub fn write(&self, event: &LogEvent, secrets: &[&str]) -> io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // 在鎖內取時間:檔案內的順序與時間一致
        let now = (self.clock)();
        let line = encode(now, event, secrets);
        let mut cur = match st.current.take() {
            Some(c) => c,
            None => self.open_latest(now)?,
        };
        let full = cur.len > 0 && cur.len + line.len() as u64 > st.policy.max_file_bytes;
        // 時鐘倒退時留在原檔,檔名順序才等於寫入順序
        if date_of(now) > cur.id.date {
            cur = self.create(FileId { date: date_of(now), seq: 1 })?;
        } else if full {
            cur = self.create(FileId { seq: cur.id.seq + 1, ..cur.id })?;
        }
        cur.file.write_all(line.as_bytes())?;
        cur.len += line.len() as u64;
        st.current = Some(cur);
        Ok(())
    }

    pub fn set_policy(&self, policy: LogPolicy) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).policy = policy;
    }

    /// 刪除過期的日誌檔,回傳刪除的檔數。只刪 `logs/` 內檔名完全符合格式的一般檔案;個別檔案刪不掉時繼續,最後回報第一個錯誤。
    pub fn prune(&self) -> io::Result<usize> {
        let days = self.state.lock().unwrap_or_else(PoisonError::into_inner).policy.retention_days.max(1);
        let oldest = date_of((self.clock)() - i64::from(days) * 86_400_000);
        let (mut n, mut failed) = (0, None);
        for id in list_files(&self.data_dir)?.into_iter().filter(|id| id.date < oldest) {
            match fs::remove_file(logs_dir(&self.data_dir).join(id.name())) {
                Ok(()) => n += 1,
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        failed.map_or(Ok(n), Err)
    }

    /// 接續最新的檔案;最後一行沒有換行(當機留下的半行)時先補上。沒有檔案時建立當日的第一個。
    fn open_latest(&self, now: i64) -> io::Result<Current> {
        let Some(id) = list_files(&self.data_dir)?.pop() else {
            return self.create(FileId { date: date_of(now), seq: 1 });
        };
        let mut file = OpenOptions::new().read(true).append(true).open(logs_dir(&self.data_dir).join(id.name()))?;
        let mut len = file.metadata()?.len();
        if len > 0 {
            let mut last = [0];
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
            if last != *b"\n" {
                file.write_all(b"\n")?;
                len += 1;
            }
        }
        Ok(Current { id, file, len })
    }

    fn create(&self, mut id: FileId) -> io::Result<Current> {
        let mut opts = OpenOptions::new();
        opts.append(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        loop {
            match opts.open(logs_dir(&self.data_dir).join(id.name())) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => id.seq += 1,
                r => return Ok(Current { id, file: r?, len: 0 }),
            }
        }
    }
}

fn now_ms() -> i64 {
    i64::try_from(OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap_or(0)
}
