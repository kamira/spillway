//! 日誌檔(D-8;CHG-20261207-06;spec 10.5)。歸屬:D-8 日誌 的分頁 CHG。
//!
//! 檔案在資料目錄的 `logs/`,JSON Lines(UTF-8、LF),每行一筆事件:`v`(1)、`ts`(UTC,毫秒)、`level`、`component`、
//! `event`(代碼)、`message`,以及可省略的 `until`(冷卻至,UTC)與 `ledger_id`。檔名 `spillway-YYYYMMDD-NNN.jsonl`
//! (UTC 日期加序號),輪替只開新檔、不改名。
//!
//! 寫入只收 [`LogEvent`]:每種事件只有固定欄位,**沒有可放 prompt、回應或上游錯誤內文的欄位**;名稱類欄位去除控制字元、
//! 遮罩並截短,整則訊息再遮罩一次(規則同 Python 版 `redact.py`,spec 2.4.4)。新增事件時不得加入任意文字欄位。
//!
//! 正式程式經 [`super::log_sink::LogSink`](專用執行緒與有上限佇列)寫入(CHG-20261216-01)。

use std::collections::HashMap;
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

/// 100 年。再大會算出西元前的日期,[`date_of`] 取絕對值後變成未來,現有檔案會全部被當成過期。
const MAX_RETENTION_DAYS: u32 = 36_500;

/// 輪替與保存(spec 10.5.3;D-6 可調)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogPolicy {
    /// 保存天數;0 視為 1,超過 100 年視為 100 年。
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

    /// 依本寫入端的時鐘,今天的 UTC 日期(`YYYYMMDD`);換日判斷用。
    pub fn today(&self) -> u32 {
        date_of((self.clock)())
    }

    pub fn set_policy(&self, policy: LogPolicy) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).policy = policy;
    }

    /// 刪除過期的日誌檔,回傳刪除的檔數。只刪 `logs/` 內檔名完全符合格式的一般檔案;個別檔案刪不掉時繼續,最後回報第一個錯誤。
    pub fn prune(&self) -> io::Result<usize> {
        let days = self.state.lock().unwrap_or_else(PoisonError::into_inner).policy.retention_days.clamp(1, MAX_RETENTION_DAYS);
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

// ── 讀取 ────────────────────────────────────────────────

const BLOCK: u64 = 64 * 1024;
/// 超過這個長度的行不解析,算無法解讀。
const MAX_LINE: usize = 64 * 1024;
/// 增量讀取的上限;落後更多時改為重讀。
const MAX_INCREMENT: u64 = 1024 * 1024;

/// 篩選條件;預設為全部。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFilter {
    pub min_level: Level,
    pub component: Option<Component>,
    /// 訊息包含的文字(不分大小寫、去頭尾空白;空白為不限)。
    pub text: String,
    pub ledger_id: Option<i64>,
}

impl Default for LogFilter {
    fn default() -> Self {
        LogFilter { min_level: Level::Info, component: None, text: String::new(), ledger_id: None }
    }
}

impl LogFilter {
    /// 判斷一筆事件是否符合的函式(搜尋文字只轉換一次)。
    pub fn matcher(&self) -> impl Fn(&LogEntry) -> bool + use<> {
        let (min, component, ledger_id) = (self.min_level, self.component, self.ledger_id);
        let needle = self.text.trim().to_lowercase();
        move |e| {
            e.level >= min
                && component.is_none_or(|c| c == e.component)
                && (ledger_id.is_none() || ledger_id == e.ledger_id)
                && (needle.is_empty() || e.message.to_lowercase().contains(&needle))
        }
    }
}

/// 已讀到的位置:最新的檔案與其最後一個完整行的結尾。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cursor {
    file: Option<FileId>,
    offset: u64,
}

/// 一次讀取的結果;`entries` 新到舊。
#[derive(Debug, Default)]
pub struct LogPage {
    pub entries: Vec<LogEntry>,
    /// 還有更舊的符合事件沒有列出。
    pub more: bool,
    /// 讀過的範圍內無法解讀的行數。
    pub unreadable: usize,
    pub cursor: Cursor,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub total: usize,
    pub warning: usize,
    pub error: usize,
}

impl Counts {
    pub fn add(&mut self, e: &LogEntry) {
        self.total += 1;
        self.warning += usize::from(e.level == Level::Warning);
        self.error += usize::from(e.level == Level::Error);
    }
}

/// 開啟日誌檔並取得目前大小;檔案剛被刪除時為 `None`。大小取自開啟的檔案:Windows 上寫入中的檔案,目錄列舉的大小會落後。
fn open_file(data_dir: &Path, id: FileId) -> io::Result<Option<(File, u64)>> {
    match File::open(logs_dir(data_dir).join(id.name())) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        r => {
            let f = r?;
            let len = f.metadata()?.len();
            Ok(Some((f, len)))
        }
    }
}

/// 由後往前分塊讀 `[0, len)` 的完整行,逐行呼叫 `f`(過長的行為 `None`;空行略過),`f` 回 `false` 時停止。
/// 結尾沒有換行的半行不算。回傳最後一個完整行的結尾位置。
fn lines_rev(file: &mut File, len: u64, cancel: &dyn Fn() -> bool, f: &mut dyn FnMut(Option<&[u8]>) -> bool) -> io::Result<u64> {
    let (mut pos, mut end) = (len, None);
    // `tail`:從 `pos` 開始、還沒找到行首的內容;`long`:這一行已超過上限,內容不留
    let (mut tail, mut long) = (Vec::new(), false);
    let mut emit = |head: &[u8], tail: &[u8], long: bool| {
        if long || head.len() + tail.len() > MAX_LINE {
            f(None)
        } else if head.is_empty() && tail.is_empty() {
            true
        } else if tail.is_empty() {
            f(Some(head))
        } else {
            f(Some(&[head, tail].concat()))
        }
    };
    while pos > 0 {
        if cancel() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = BLOCK.min(pos);
        pos -= n;
        let mut block = vec![0; n as usize];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut block)?;
        while let Some(nl) = block.iter().rposition(|b| *b == b'\n') {
            match end {
                None => end = Some(pos + nl as u64 + 1),
                Some(end) if !emit(&block[nl + 1..], &tail, long) => return Ok(end),
                Some(_) => {}
            }
            block.truncate(nl);
            tail.clear();
            long = false;
        }
        if end.is_some() {
            long |= block.len() + tail.len() > MAX_LINE;
            if long {
                tail.clear();
            } else {
                block.append(&mut tail);
                tail = block;
            }
        }
    }
    if end.is_some() {
        emit(&[], &tail, long);
    }
    Ok(end.unwrap_or(0))
}

fn parse_bytes(line: Option<&[u8]>) -> Option<LogEntry> {
    parse_line(std::str::from_utf8(line?).ok()?)
}

/// 最新的 `limit` 筆符合事件,新到舊。`cancel` 回 `true` 時盡快以 `Interrupted` 結束。
pub fn read_latest(data_dir: &Path, filter: &LogFilter, limit: usize, cancel: &dyn Fn() -> bool) -> io::Result<LogPage> {
    let matches = filter.matcher();
    let mut page = LogPage::default();
    for id in list_files(data_dir)?.into_iter().rev() {
        let Some((mut file, len)) = open_file(data_dir, id)? else { continue };
        let end = lines_rev(&mut file, len, cancel, &mut |line| {
            match parse_bytes(line) {
                None => page.unreadable += 1,
                Some(e) if matches(&e) => {
                    page.more = page.entries.len() >= limit;
                    if page.more {
                        return false;
                    }
                    page.entries.push(e);
                }
                Some(_) => {}
            }
            true
        })?;
        if page.cursor.file.is_none() {
            page.cursor = Cursor { file: Some(id), offset: end };
        }
        if page.more {
            break;
        }
    }
    Ok(page)
}

/// `cursor` 之後新增的全部事件(不套篩選),新到舊。檔案消失、變短或落後超過 1 MB 時為 `None`,呼叫端應重讀。
pub fn read_since(data_dir: &Path, cursor: &Cursor) -> io::Result<Option<LogPage>> {
    let files = list_files(data_dir)?;
    if cursor.file.is_some_and(|id| !files.contains(&id)) {
        return Ok(None);
    }
    let mut page = LogPage { cursor: cursor.clone(), ..LogPage::default() };
    let mut budget = MAX_INCREMENT;
    for id in files.into_iter().filter(|id| cursor.file.is_none_or(|c| *id >= c)) {
        let from = if cursor.file == Some(id) { cursor.offset } else { 0 };
        let Some((mut file, len)) = open_file(data_dir, id)? else { return Ok(None) };
        if len < from || len - from > budget {
            return Ok(None);
        }
        budget -= len - from;
        let mut buf = vec![0; (len - from) as usize];
        file.seek(SeekFrom::Start(from))?;
        file.read_exact(&mut buf)?;
        let complete = buf.iter().rposition(|b| *b == b'\n').map_or(0, |p| p + 1);
        for line in buf[..complete].split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
            match parse_bytes((line.len() <= MAX_LINE).then_some(line)) {
                Some(e) => page.entries.push(e),
                None => page.unreadable += 1,
            }
        }
        page.cursor = Cursor { file: Some(id), offset: from + complete as u64 };
    }
    page.entries.reverse();
    Ok(Some(page))
}

/// 時間在 `since_ms` 之後、位置在 `upto` 之前的事件數(今日筆數;之後的由 [`read_since`] 累加)。
pub fn count_since(data_dir: &Path, since_ms: i64, upto: &Cursor, cancel: &dyn Fn() -> bool) -> io::Result<Counts> {
    let mut counts = Counts::default();
    let Some(last) = upto.file else { return Ok(counts) };
    for id in list_files(data_dir)?.into_iter().filter(|id| id.date >= date_of(since_ms) && *id <= last) {
        let Some((mut file, len)) = open_file(data_dir, id)? else { continue };
        let len = if id == last { len.min(upto.offset) } else { len };
        lines_rev(&mut file, len, cancel, &mut |line| {
            if let Some(e) = parse_bytes(line).filter(|e| e.ts_ms >= since_ms) {
                counts.add(&e);
            }
            true
        })?;
    }
    Ok(counts)
}

/// 帶該帳本列 id 的事件數(D-5、D-9 的「相關日誌(n)」)。讀取全部日誌檔:在背景執行緒呼叫。
pub fn count_by_ledger_id(data_dir: &Path, ledger_id: i64) -> io::Result<usize> {
    let filter = LogFilter { ledger_id: Some(ledger_id), ..LogFilter::default() };
    Ok(read_latest(data_dir, &filter, usize::MAX, &|| false)?.entries.len())
}

/// 每個帳本列 id 的事件數,以及讀到的位置(之後的由 [`read_since`] 累加;D-5、D-9 的相關日誌筆數快取,CHG-20261207-04)。
/// 讀取全部日誌檔一次:在背景執行緒呼叫。行的規則與位置都與 [`read_latest`] 相同:過長、無法解讀與結尾沒有換行的行不算,
/// 位置為最新檔案最後一個完整行的結尾。`cancel` 回 `true` 時盡快以 `Interrupted` 結束。
pub fn count_ledger_ids(data_dir: &Path, cancel: &dyn Fn() -> bool) -> io::Result<(HashMap<i64, usize>, Cursor)> {
    let (mut counts, mut cursor) = (HashMap::new(), Cursor::default());
    for id in list_files(data_dir)?.into_iter().rev() {
        let Some((mut file, len)) = open_file(data_dir, id)? else { continue };
        let end = lines_rev(&mut file, len, cancel, &mut |line| {
            if let Some(ledger_id) = parse_bytes(line).and_then(|e| e.ledger_id) {
                *counts.entry(ledger_id).or_insert(0) += 1;
            }
            true
        })?;
        if cursor.file.is_none() {
            cursor = Cursor { file: Some(id), offset: end };
        }
    }
    Ok((counts, cursor))
}

/// 把全部符合的事件原樣寫到 `dest`(舊到新;已存在則取代),回傳筆數。先寫暫存檔再改名,失敗不留下半個檔案。
/// `dest` 在 `logs/`(含子資料夾)內時回 `InvalidInput`,以免蓋掉日誌檔。
pub fn export(data_dir: &Path, filter: &LogFilter, dest: &Path) -> io::Result<usize> {
    let parent = dest.parent().map(fs::canonicalize).transpose()?;
    if parent.zip(fs::canonicalize(logs_dir(data_dir)).ok()).is_some_and(|(p, logs)| p.starts_with(logs)) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "不能存到日誌資料夾,請選其他位置"));
    }
    let mut tmp = dest.as_os_str().to_owned();
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    tmp.push(format!(".{}-{unique}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let r = write_matches(data_dir, filter, &tmp).and_then(|n| fs::rename(&tmp, dest).map(|()| n));
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

fn write_matches(data_dir: &Path, filter: &LogFilter, dest: &Path) -> io::Result<usize> {
    let matches = filter.matcher();
    let mut out = io::BufWriter::new(File::create(dest)?);
    let mut n = 0;
    for id in list_files(data_dir)? {
        let Some((mut file, _)) = open_file(data_dir, id)? else { continue };
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;
        for line in buf.split_inclusive(|b| *b == b'\n') {
            let Some(body) = line.strip_suffix(b"\n").filter(|b| b.len() <= MAX_LINE) else { continue };
            if parse_bytes(Some(body)).is_some_and(|e| matches(&e)) {
                out.write_all(line)?;
                n += 1;
            }
        }
    }
    out.flush()?;
    Ok(n)
}

/// 本機時區換算:用記憶體內的 SQLite(`localtime`),逐筆處理日光節約時間;`time` crate 沒有開 `local-offset`。
pub struct LocalClock(rusqlite::Connection);

impl LocalClock {
    pub fn new() -> rusqlite::Result<LocalClock> {
        rusqlite::Connection::open_in_memory().map(LocalClock)
    }

    /// `YYYY-MM-DD HH:MM:SS.mmm`(本機時間)。
    pub fn text(&self, ms: i64) -> rusqlite::Result<String> {
        let s: String = self.0.query_row(
            "SELECT strftime('%Y-%m-%d %H:%M:%S', ?1, 'unixepoch', 'localtime')",
            [ms.div_euclid(1000)],
            |r| r.get(0),
        )?;
        Ok(format!("{s}.{:03}", ms.rem_euclid(1000)))
    }

    /// `ms` 所在的本機日期的零時(Unix 毫秒)。
    pub fn day_start(&self, ms: i64) -> rusqlite::Result<i64> {
        let s: i64 = self.0.query_row(
            "SELECT unixepoch(?1, 'unixepoch', 'localtime', 'start of day', 'utc')",
            [ms.div_euclid(1000)],
            |r| r.get(0),
        )?;
        Ok(s * 1000)
    }
}
