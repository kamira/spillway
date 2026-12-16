//! 帳本的唯讀查詢(CHG-20261207-04 T1、T2;spec 2.3、2.4、9.2.6、10.6)。歸屬:D-5 帳本 + D-9 Context 視窗 的分頁 CHG。
//!
//! 移植自 Python 版 `spillway.store.repo`、`spillway.ledger.payload_status`、`spillway.api.admin.ledger`(CSV);
//! 以 `tests/parity/test_cross_ledger.py` 驗證一致。只讀不寫:帳本寫入、遮罩與保存清理屬閘道移植。
//!
//! 時間一律為資料庫的 UTC 字串 `YYYY-MM-DDTHH:MM:SSZ`(固定格式,可字典序比較);「現在」由呼叫端以 Unix 秒傳入。
//! 本機時間由 SQLite 的 `'localtime'` 換算(不需要時區 crate)。

use std::collections::BTreeMap;
use std::io::{self, BufWriter, Write};

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, ToSql, params_from_iter};
use time::format_description::StaticFormatDescription;
use time::macros::format_description;
use time::{OffsetDateTime, PrimitiveDateTime};

/// `usage_ledger.status` 的合法值(Python `domain.LEDGER_STATUSES`)。
pub const STATUSES: [&str; 5] = ["ok", "error", "quota_exhausted", "rate_limited", "skipped_precheck"];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LedgerFilter {
    pub deployment: Option<String>,
    pub route: Option<String>,
    pub status: Option<String>,
    /// 含。
    pub since: Option<String>,
    /// 不含。
    pub until: Option<String>,
    /// `fallback_depth >= min_depth`。
    pub min_depth: Option<i64>,
}

/// 時間排序;同秒以 id 同方向排。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LedgerOrder {
    #[default]
    NewestFirst,
    OldestFirst,
}

/// `usage_ledger` 一列,另帶本機時間 `local_ts`(`YYYY-MM-DD HH:MM:SS`)。
#[derive(Debug, Clone, PartialEq)]
pub struct LedgerRow {
    pub id: i64,
    pub ts: String,
    pub local_ts: String,
    pub route_name: Option<String>,
    pub deployment_id: Option<String>,
    pub effort: Option<String>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub cost_usd: Option<f64>,
    pub status: String,
    pub slot: Option<i64>,
    pub fallback_depth: i64,
    pub latency_ms: Option<i64>,
    pub est_tokens_in: Option<i64>,
    pub est_tokens_out_p50: Option<i64>,
    pub est_tokens_out_p90: Option<i64>,
    pub est_cost_usd_p90: Option<f64>,
    pub error: Option<String>,
}

/// 一列在某個篩選與排序中的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    /// 排在它前面的符合列數(在篩選內時,位置 = `before + 1`)。
    pub before: i64,
    pub in_filter: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 清單中往上一列。
    Previous,
    /// 清單中往下一列。
    Next,
}

/// `usage_payloads` 一列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload {
    pub request_json: String,
    pub response_text: Option<String>,
    pub bytes: i64,
    pub truncated: bool,
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadView {
    Ok(Payload),
    /// 已過保存期限:不讀出內容(即使清理尚未執行)。
    Expired,
    NeverRecorded,
    /// 帳本列不存在。
    NotFound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    /// 滾動 24 小時。
    Last24Hours,
    /// 含當日的 7 個本機日(六天前當地 0 時起;spec 10.4.1、10.4.3)。
    Last7Days,
}

const UTC_FORMAT: StaticFormatDescription = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");
const UTC_MIN: &str = "0001-01-01T00:00:00Z";
const UTC_MAX: &str = "9999-12-31T23:59:59Z";
const DAY: i64 = 86_400;
/// `settings.context_retention_days` 缺鍵時的值(Python `repo.SETTING_DEFAULTS`)。
const DEFAULT_RETENTION_DAYS: i64 = 7;

/// Unix 秒 → 資料庫的時間字串;超出西元 1–9999 年時夾在邊界。
pub fn utc(unix: i64) -> String {
    match OffsetDateTime::from_unix_timestamp(unix) {
        Ok(t) if (1..=9999).contains(&t.year()) => t.format(UTC_FORMAT).unwrap_or_else(|_| UTC_MAX.into()),
        _ if unix < 0 => UTC_MIN.into(),
        _ => UTC_MAX.into(),
    }
}

/// 是否為資料庫的時間格式 `YYYY-MM-DDTHH:MM:SSZ`,且日期存在。
pub fn is_utc(s: &str) -> bool {
    s.len() == 20 && s.as_bytes()[0].is_ascii_digit() && PrimitiveDateTime::parse(s, UTC_FORMAT).is_ok()
}

/// `now` 的本機時間 `YYYY-MM-DD HH:MM:SS`。
pub fn local_time(conn: &Connection, now: i64) -> rusqlite::Result<String> {
    conn.query_row("SELECT strftime('%Y-%m-%d %H:%M:%S', ?1, 'localtime')", [utc(now)], |r| r.get(0))
}

/// 期間的起點(含)。
pub fn period_since(conn: &Connection, now: i64, period: Period) -> rusqlite::Result<String> {
    match period {
        Period::Last24Hours => Ok(utc(now.saturating_sub(DAY))),
        Period::Last7Days => conn.query_row(
            "SELECT strftime('%Y-%m-%dT%H:%M:%SZ', ?1, 'localtime', 'start of day', '-6 days', 'utc')",
            [utc(now)],
            |r| r.get(0),
        ),
    }
}

const COLUMNS: &str = "id, ts, COALESCE(strftime('%Y-%m-%d %H:%M:%S', ts, 'localtime'), ts), route_name, deployment_id, effort, \
     tokens_in, tokens_out, cost_usd, status, slot, fallback_depth, latency_ms, est_tokens_in, est_tokens_out_p50, \
     est_tokens_out_p90, est_cost_usd_p90, error";

fn row(r: &Row) -> rusqlite::Result<LedgerRow> {
    Ok(LedgerRow {
        id: r.get(0)?,
        ts: r.get(1)?,
        local_ts: r.get(2)?,
        route_name: r.get(3)?,
        deployment_id: r.get(4)?,
        effort: r.get(5)?,
        tokens_in: r.get(6)?,
        tokens_out: r.get(7)?,
        cost_usd: r.get(8)?,
        status: r.get(9)?,
        slot: r.get(10)?,
        fallback_depth: r.get(11)?,
        latency_ms: r.get(12)?,
        est_tokens_in: r.get(13)?,
        est_tokens_out_p50: r.get(14)?,
        est_tokens_out_p90: r.get(15)?,
        est_cost_usd_p90: r.get(16)?,
        error: r.get(17)?,
    })
}

type Args<'a> = Vec<&'a dyn ToSql>;

impl LedgerFilter {
    /// `WHERE` 之後的條件(沒有條件時為 `1`)與參數;參數用不編號的 `?`,呼叫端只能接在後面加。
    fn clause(&self) -> (String, Args<'_>) {
        let mut sql = String::from("1");
        let mut args: Args = Vec::new();
        let texts = [
            (" AND deployment_id = ?", &self.deployment),
            (" AND route_name = ?", &self.route),
            (" AND status = ?", &self.status),
            (" AND ts >= ?", &self.since),
            (" AND ts < ?", &self.until),
        ];
        for (cond, value) in texts {
            if let Some(v) = value {
                sql.push_str(cond);
                args.push(v);
            }
        }
        if let Some(d) = &self.min_depth {
            sql.push_str(" AND fallback_depth >= ?");
            args.push(d);
        }
        (sql, args)
    }
}

impl LedgerOrder {
    fn by(self) -> &'static str {
        match self {
            LedgerOrder::NewestFirst => "ts DESC, id DESC",
            LedgerOrder::OldestFirst => "ts ASC, id ASC",
        }
    }

    fn reversed(self) -> LedgerOrder {
        match self {
            LedgerOrder::NewestFirst => LedgerOrder::OldestFirst,
            LedgerOrder::OldestFirst => LedgerOrder::NewestFirst,
        }
    }

    /// 排在某列之前的比較運算子(對 `(ts, id)`)。
    fn before(self) -> &'static str {
        match self {
            LedgerOrder::NewestFirst => ">",
            LedgerOrder::OldestFirst => "<",
        }
    }
}

/// 符合條件的列,自 `offset` 起至多 `limit` 列。
pub fn list(conn: &Connection, filter: &LedgerFilter, order: LedgerOrder, limit: i64, offset: i64) -> rusqlite::Result<Vec<LedgerRow>> {
    let (cond, mut args) = filter.clause();
    args.push(&limit);
    args.push(&offset);
    let mut st = conn.prepare(&format!("SELECT {COLUMNS} FROM usage_ledger WHERE {cond} ORDER BY {} LIMIT ? OFFSET ?", order.by()))?;
    st.query_map(params_from_iter(args), row)?.collect()
}

/// 符合條件的列數。
pub fn count(conn: &Connection, filter: &LedgerFilter) -> rusqlite::Result<i64> {
    let (cond, args) = filter.clause();
    conn.query_row(&format!("SELECT COUNT(*) FROM usage_ledger WHERE {cond}"), params_from_iter(args), |r| r.get(0))
}

pub fn get(conn: &Connection, id: i64) -> rusqlite::Result<Option<LedgerRow>> {
    conn.query_row(&format!("SELECT {COLUMNS} FROM usage_ledger WHERE id = ?1"), [id], row).optional()
}

fn ts_of(conn: &Connection, id: i64) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT ts FROM usage_ledger WHERE id = ?1", [id], |r| r.get(0)).optional()
}

/// `id` 在篩選與排序中的位置;該列不存在時為 `None`。
pub fn locate(conn: &Connection, filter: &LedgerFilter, order: LedgerOrder, id: i64) -> rusqlite::Result<Option<Location>> {
    let Some(ts) = ts_of(conn, id)? else { return Ok(None) };
    let (cond, mut args) = filter.clause();
    let sql = format!("SELECT COUNT(*) FROM usage_ledger WHERE {cond} AND (ts, id) {} (?, ?)", order.before());
    args.push(&ts);
    args.push(&id);
    let before = conn.query_row(&sql, params_from_iter(args), |r| r.get(0))?;
    let (cond, mut args) = filter.clause();
    args.push(&id);
    let in_filter =
        conn.query_row(&format!("SELECT COUNT(*) FROM usage_ledger WHERE {cond} AND id = ?"), params_from_iter(args), |r| r.get::<_, i64>(0))? > 0;
    Ok(Some(Location { before, in_filter }))
}

/// 清單中 `id` 的上一列或下一列(`id` 本身不必符合篩選);沒有時為 `None`。
pub fn neighbor(conn: &Connection, filter: &LedgerFilter, order: LedgerOrder, id: i64, step: Step) -> rusqlite::Result<Option<i64>> {
    let Some(ts) = ts_of(conn, id)? else { return Ok(None) };
    // 往上一列 = 排在前面的列中最靠近的一列:反向排序後取第一列;往下一列同理
    let (cmp, by) = match step {
        Step::Previous => (order.before(), order.reversed().by()),
        Step::Next => (order.reversed().before(), order.by()),
    };
    let (cond, mut args) = filter.clause();
    args.push(&ts);
    args.push(&id);
    let sql = format!("SELECT id FROM usage_ledger WHERE {cond} AND (ts, id) {cmp} (?, ?) ORDER BY {by} LIMIT 1");
    conn.query_row(&sql, params_from_iter(args), |r| r.get(0)).optional()
}

/// context 保存天數(`settings`;缺鍵為 7)。
pub fn retention_days(conn: &Connection) -> rusqlite::Result<i64> {
    let v: Option<String> =
        conn.query_row("SELECT value FROM settings WHERE key = 'context_retention_days'", [], |r| r.get(0)).optional()?;
    match v {
        None => Ok(DEFAULT_RETENTION_DAYS),
        Some(v) => v.trim().parse().map_err(|_| rusqlite::Error::InvalidColumnType(0, "context_retention_days".into(), Type::Text)),
    }
}

/// 該次嘗試的內容(判斷順序同 Python `ledger.payload_status`:先以時間判斷過期,再看內容列)。
pub fn payload(conn: &Connection, id: i64, now: i64) -> rusqlite::Result<PayloadView> {
    let Some(ts) = ts_of(conn, id)? else { return Ok(PayloadView::NotFound) };
    let days = retention_days(conn)?;
    if days > 0 && ts < utc(now.saturating_sub(days.saturating_mul(DAY))) {
        return Ok(PayloadView::Expired);
    }
    if days <= 0 {
        let exists: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM usage_payloads WHERE ledger_id = ?1)", [id], |r| r.get(0))?;
        return Ok(if exists { PayloadView::Expired } else { PayloadView::NeverRecorded });
    }
    let found = conn
        .query_row(
            "SELECT request_json, response_text, bytes, truncated, redacted FROM usage_payloads WHERE ledger_id = ?1",
            [id],
            |r| {
                Ok(Payload {
                    request_json: r.get(0)?,
                    response_text: r.get(1)?,
                    bytes: r.get(2)?,
                    truncated: r.get::<_, i64>(3)? != 0,
                    redacted: r.get::<_, i64>(4)? != 0,
                })
            },
        )
        .optional()?;
    Ok(found.map_or(PayloadView::NeverRecorded, PayloadView::Ok))
}

/// 各成員的花費加總(不分結果,NULL 不計;鍵 `None` 為沒有成員的列,已刪除的成員也在內)。
/// `range` 為 `(起, 訖)`,起含、訖不含;`None` 為累計。
pub fn spend_by_deployment(conn: &Connection, range: Option<(&str, &str)>) -> rusqlite::Result<BTreeMap<Option<String>, f64>> {
    let (from, to) = range.unzip();
    let mut st = conn.prepare(
        "SELECT deployment_id, COALESCE(SUM(cost_usd), 0.0) FROM usage_ledger \
         WHERE (?1 IS NULL OR ts >= ?1) AND (?2 IS NULL OR ts < ?2) GROUP BY deployment_id",
    )?;
    st.query_map((from, to), |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

/// 各成員的(近 24 小時請求數, 近 7 天花費)。請求數不含沒有送出請求的 `skipped_precheck`;只列近 7 天有紀錄的成員。
pub fn recent_activity(conn: &Connection, since_24h: &str, since_7d: &str) -> rusqlite::Result<BTreeMap<Option<String>, (i64, f64)>> {
    let mut st = conn.prepare(
        "SELECT deployment_id, SUM(CASE WHEN ts >= ?1 AND status != 'skipped_precheck' THEN 1 ELSE 0 END), \
         COALESCE(SUM(cost_usd), 0.0) FROM usage_ledger WHERE ts >= ?2 GROUP BY deployment_id",
    )?;
    st.query_map([since_24h, since_7d], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect()
}

// ================================================================ 總覽的彙總(CHG-20261216-02 T1;spec 10.4)

/// 趨勢線的一個本機日。
#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    /// 本機日期 `YYYY-MM-DD`。
    pub date: String,
    /// 帳本列數,不含沒有送出的 `skipped_precheck`(決策 D1)。
    pub requests: i64,
    /// `cost_usd` 的和,NULL 不計。
    pub cost: f64,
    /// 當日有 `cost_usd` 不為 NULL 的列。
    pub has_cost: bool,
    /// 當日有 `quota_exhausted` 或 `rate_limited` 的列(曾進入冷卻,spec 10.4.4)。
    pub cooled: bool,
}

/// 一個成員近 7 個本機日的用量,由舊到新,最後一天為當日。
#[derive(Debug, Clone, PartialEq)]
pub struct DailyUsage {
    pub deployment_id: String,
    pub days: Vec<Day>,
}

/// 各成員(含已刪除的成員,不含沒有成員的列)近 7 個本機日的每日用量,依 id 排序;只列 7 日內有紀錄的成員,
/// 無資料的日子補 0(spec 10.4.1、10.4.3、10.4.6)。範圍同 `period_since(Last7Days)` 起、明日本機 0 時止。
pub fn daily_usage(conn: &Connection, now: i64) -> rusqlite::Result<Vec<DailyUsage>> {
    let now_s = utc(now);
    let dates: Vec<String> = (0..7)
        .rev()
        .map(|back| conn.query_row("SELECT date(?1, 'localtime', ?2)", (&now_s, format!("-{back} days")), |r| r.get(0)))
        .collect::<rusqlite::Result<_>>()?;
    let since = period_since(conn, now, Period::Last7Days)?;
    let until: String = conn.query_row(
        "SELECT strftime('%Y-%m-%dT%H:%M:%SZ', ?1, 'localtime', 'start of day', '+1 day', 'utc')",
        [&now_s],
        |r| r.get(0),
    )?;
    let mut st = conn.prepare(
        "SELECT deployment_id, date(ts, 'localtime'), \
         SUM(CASE WHEN status != 'skipped_precheck' THEN 1 ELSE 0 END), COALESCE(SUM(cost_usd), 0.0), \
         MAX(cost_usd IS NOT NULL), MAX(status IN ('quota_exhausted', 'rate_limited')) \
         FROM usage_ledger WHERE deployment_id IS NOT NULL AND ts >= ?1 AND ts < ?2 \
         GROUP BY 1, 2 ORDER BY 1, 2",
    )?;
    let mut out: Vec<DailyUsage> = Vec::new();
    let rows = st.query_map([&since, &until], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, f64>(3)?, r.get::<_, bool>(4)?, r.get::<_, bool>(5)?))
    })?;
    for row in rows {
        let (id, date, requests, cost, has_cost, cooled) = row?;
        if out.last().is_none_or(|u| u.deployment_id != id) {
            let days = dates
                .iter()
                .map(|d| Day { date: d.clone(), requests: 0, cost: 0.0, has_cost: false, cooled: false })
                .collect();
            out.push(DailyUsage { deployment_id: id, days });
        }
        let u = out.last_mut().expect("剛放入");
        if let Some(day) = u.days.iter_mut().find(|d| d.date == date) {
            *day = Day { date, requests, cost, has_cost, cooled };
        }
    }
    Ok(out)
}

/// 總覽的摘要卡(決策 C1)。請求數只算現存成員、不含 `skipped_precheck`,與 `quota::member_quota_rows` 的 `requests_24h` 同口徑。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    /// 滾動 24 小時(`now − 24h` 起)。
    pub requests_24h: i64,
    /// 前一個 24 小時(`now − 48h` 含、`now − 24h` 不含)。
    pub requests_prev_24h: i64,
    /// 現存 `api` 成員自本機今日 0 時起的花費,不分結果,NULL 不計(與 D-6 系統匣的「今日 API 花費」同定義)。
    pub api_spend_today: f64,
    /// 同上,自本機本月 1 日 0 時起。
    pub api_spend_month: f64,
    /// 近 24 小時 `api` 成員的請求數。
    pub overflow_api: i64,
    /// 近 24 小時 `local` 成員的請求數。
    pub overflow_local: i64,
}

pub fn summary(conn: &Connection, now: i64) -> rusqlite::Result<Summary> {
    let since_24h = utc(now.saturating_sub(DAY));
    let since_48h = utc(now.saturating_sub(2 * DAY));
    let (requests_24h, requests_prev_24h, overflow_api, overflow_local) = conn.query_row(
        "SELECT COALESCE(SUM(l.ts >= ?1), 0), COALESCE(SUM(l.ts < ?1), 0), \
         COALESCE(SUM(l.ts >= ?1 AND d.kind = 'api'), 0), COALESCE(SUM(l.ts >= ?1 AND d.kind = 'local'), 0) \
         FROM usage_ledger l JOIN deployments d ON d.id = l.deployment_id \
         WHERE l.ts >= ?2 AND l.status != 'skipped_precheck'",
        [&since_24h, &since_48h],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let (api_spend_today, api_spend_month) = conn.query_row(
        "SELECT COALESCE(SUM(CASE WHEN l.ts >= strftime('%Y-%m-%dT%H:%M:%SZ', ?1, 'localtime', 'start of day', 'utc') \
                                  THEN l.cost_usd END), 0.0), \
                COALESCE(SUM(l.cost_usd), 0.0) \
         FROM usage_ledger l JOIN deployments d ON d.id = l.deployment_id \
         WHERE d.kind = 'api' AND l.ts >= strftime('%Y-%m-%dT%H:%M:%SZ', ?1, 'localtime', 'start of month', 'utc')",
        [utc(now)],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(Summary { requests_24h, requests_prev_24h, api_spend_today, api_spend_month, overflow_api, overflow_local })
}

/// 匯出的列數上限(spec 9.2.6)。
pub const CSV_MAX_ROWS: i64 = 100_000;

#[derive(Debug)]
pub enum CsvError {
    /// 符合的列數超過 [`CSV_MAX_ROWS`];什麼都沒寫。
    TooMany(i64),
    Sql(rusqlite::Error),
    Io(io::Error),
}

impl std::fmt::Display for CsvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CsvError::TooMany(n) => write!(f, "符合條件的帳本列有 {n} 列,超過上限 {CSV_MAX_ROWS} 列,請縮小範圍"),
            CsvError::Sql(e) => write!(f, "資料庫錯誤:{e}"),
            CsvError::Io(e) => write!(f, "無法寫入檔案:{e}"),
        }
    }
}

impl std::error::Error for CsvError {}

impl From<rusqlite::Error> for CsvError {
    fn from(e: rusqlite::Error) -> Self {
        CsvError::Sql(e)
    }
}

impl From<io::Error> for CsvError {
    fn from(e: io::Error) -> Self {
        CsvError::Io(e)
    }
}

/// 匯出的預設檔名 `spillway-ledger-<UTC yyyymmddThhmmssZ>.csv`(同 Python 版)。
pub fn csv_filename(now: i64) -> String {
    format!("spillway-ledger-{}.csv", utc(now).replace(['-', ':'], ""))
}

const CSV_HEADER: &str = "\u{feff}id,ts,route_name,deployment_id,effort,tokens_in,tokens_out,cost_usd,status,slot,fallback_depth,latency_ms,\
                          est_tokens_in,est_tokens_out_p50,est_tokens_out_p90,est_cost_usd_p90,error\r\n";

/// 把符合條件的列寫成 CSV,新到舊,回傳列數。內容與 Python 版 `GET /api/ledger/export.csv` 逐位元組相同(spec 9.2.6)。
/// 計數與讀取在同一個讀交易內;超過上限時不寫任何內容。
pub fn write_csv(conn: &Connection, filter: &LedgerFilter, out: &mut impl Write) -> Result<i64, CsvError> {
    let tx = conn.unchecked_transaction()?; // 只讀;離開時回滾
    let total = count(&tx, filter)?;
    if total > CSV_MAX_ROWS {
        return Err(CsvError::TooMany(total));
    }
    let mut out = BufWriter::new(out);
    out.write_all(CSV_HEADER.as_bytes())?;
    let (cond, args) = filter.clause();
    let mut st = tx.prepare(&format!("SELECT {COLUMNS} FROM usage_ledger WHERE {cond} ORDER BY {}", LedgerOrder::NewestFirst.by()))?;
    let mut line = String::new();
    for r in st.query_map(params_from_iter(args), row)? {
        line.clear();
        csv_line(&r?, &mut line);
        out.write_all(line.as_bytes())?;
    }
    out.flush()?;
    Ok(total)
}

fn csv_line(r: &LedgerRow, out: &mut String) {
    let int = |v: Option<i64>| v.map_or(String::new(), |v| v.to_string());
    let float = |v: Option<f64>| v.map_or(String::new(), python_repr);
    let text = |v: &Option<String>| v.as_deref().map_or(String::new(), csv_text);
    let cells = [
        r.id.to_string(),
        csv_text(&r.ts),
        text(&r.route_name),
        text(&r.deployment_id),
        text(&r.effort),
        int(r.tokens_in),
        int(r.tokens_out),
        float(r.cost_usd),
        csv_text(&r.status),
        int(r.slot),
        r.fallback_depth.to_string(),
        int(r.latency_ms),
        int(r.est_tokens_in),
        int(r.est_tokens_out_p50),
        int(r.est_tokens_out_p90),
        float(r.est_cost_usd_p90),
        text(&r.error),
    ];
    out.push_str(&cells.join(","));
    out.push_str("\r\n");
}

/// 公式開頭前置 `'`(試算表公式注入),再依 Python `csv.writer` 的 QUOTE_MINIMAL 加引號。
fn csv_text(s: &str) -> String {
    let guard = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { "'" } else { "" };
    if s.contains([',', '"', '\r', '\n']) {
        format!("\"{guard}{}\"", s.replace('"', "\"\""))
    } else {
        format!("{guard}{s}")
    }
}

/// Python `repr(float)`:十進位指數小於 -4 或大於等於 16 時用科學記號(指數至少兩位),否則一定帶小數點。
fn python_repr(v: f64) -> String {
    let sci = format!("{v:e}");
    let Some((digits, exp)) = sci.split_once('e') else { return sci }; // inf、nan
    let exp: i32 = exp.parse().unwrap_or(0);
    if v != 0.0 && !(-4..16).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        return format!("{digits}e{sign}{:02}", exp.abs());
    }
    let plain = v.to_string();
    if plain.contains('.') { plain } else { plain + ".0" }
}
