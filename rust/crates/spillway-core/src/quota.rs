//! 剩餘額度與計算期間(spec 5、5.1、5.4.6;CHG-20261207-07 T1;協調檔)。
//!
//! 移植 Python 版 `spillway.quota` 的期間計算與 `member_quota_rows`,口徑與 `GET /api/dashboard` 相同
//! (`tests/parity/test_cross_quota.py` 比對)。各頁顯示剩餘額度一律用這裡,不另寫算法。
//!
//! 只讀。時間由呼叫端給(`spillway_core::time::OffsetDateTime::now_utc()`),捨去秒以下(spec 2.1.2)。
//! 設定與清除冷卻(`mark`、`clear`)不在這裡。不讀 `credential_ref` 與 `params`。

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use rusqlite::types::Type;
use rusqlite::{Connection, params};
use time::{Date, Duration, Month, OffsetDateTime, Time, UtcOffset};

/// `budgets.window`(spec 5.1)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Window {
    Daily,
    Weekly,
    Monthly,
    /// 不重置:累計花費,沒有起點。
    None,
}

impl Window {
    pub fn parse(s: &str) -> Option<Window> {
        Some(match s {
            "daily" => Window::Daily,
            "weekly" => Window::Weekly,
            "monthly" => Window::Monthly,
            "none" => Window::None,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Window::Daily => "daily",
            Window::Weekly => "weekly",
            Window::Monthly => "monthly",
            Window::None => "none",
        }
    }
}

/// 一個成員的額度狀態;欄位與 `GET /api/dashboard` 的 `deployments` 相同。時間為 UTC。
#[derive(Debug, Clone, PartialEq)]
pub struct MemberQuota {
    pub id: String,
    pub model_name: String,
    /// `cli`、`api` 或 `local`。
    pub kind: String,
    pub provider: String,
    pub enabled: bool,
    /// `usd`、`credit_pool`、`none`;沒有設定額度時為 `None`。
    pub budget_type: Option<String>,
    pub limit_amount: Option<f64>,
    /// 沒有設定額度時為 `None`,此時以日曆月計本期花費。
    pub window: Option<Window>,
    /// `window` 為「不重置」時,起點與重置點都是 `None`。
    pub period_start: Option<OffsetDateTime>,
    pub next_reset: Option<OffsetDateTime>,
    pub period_spend: f64,
    /// 上限減本期花費,可為負;沒有上限時為 `None`。
    pub remaining: Option<f64>,
    pub unlimited: bool,
    /// 剩餘比例 0–1;沒有上限時為 1,上限為 0 時為 0。
    pub ratio: f64,
    /// 尚未到期的冷卻期限;已到期或沒有冷卻時為 `None`。
    pub cooling_until: Option<OffsetDateTime>,
    /// `quota_exhausted` 或 `rate_limited`;只在冷卻中才有。
    pub cooling_reason: Option<String>,
    /// 近 24 小時的請求數(不含沒有送出的 `skipped_precheck`)。
    pub requests_24h: i64,
    /// 以近 7 天日均估計的剩餘天數;沒有上限或近 7 天無花費時為 `None`。
    pub est_days_left: Option<f64>,
    pub daily_spend_7d: f64,
}

impl MemberQuota {
    pub fn cooling(&self) -> bool {
        self.cooling_until.is_some()
    }
}

fn utc_seconds(t: OffsetDateTime) -> OffsetDateTime {
    let t = t.to_offset(UtcOffset::UTC);
    t - Duration::nanoseconds(i64::from(t.nanosecond()))
}

/// `YYYY-MM-DDTHH:MM:SSZ`(spec 2.1.2);資料庫的時間字串可直接以字典序比較。
fn iso(t: OffsetDateTime) -> String {
    let t = t.to_offset(UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

fn parse_iso(s: &str) -> Option<OffsetDateTime> {
    if s.len() != 20 || !s.ends_with('Z') {
        return None;
    }
    OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
}

/// 該年月的重置日 00:00 UTC。重置日依 schema 為 1–28;超出時夾到該月最後一天。
fn anchored(year: i32, month: Month, anchor: i64) -> OffsetDateTime {
    let last = i64::from(month.length(year));
    let day = u8::try_from(anchor.clamp(1, last)).unwrap_or(1);
    let date = Date::from_calendar_date(year, month, day).expect("日期已夾在該月範圍內");
    date.with_time(Time::MIDNIGHT).assume_utc()
}

/// 重置日未設定(或 0)時以 1 日計。
fn anchor_or_first(reset_anchor: Option<i64>) -> i64 {
    reset_anchor.filter(|a| *a != 0).unwrap_or(1)
}

/// 本期起點(spec 5.1);「不重置」沒有起點。
pub fn period_start(window: Window, reset_anchor: Option<i64>, now: OffsetDateTime) -> Option<OffsetDateTime> {
    let now = now.to_offset(UtcOffset::UTC);
    let midnight = now.replace_time(Time::MIDNIGHT);
    match window {
        Window::Daily => Some(midnight),
        Window::Weekly => Some(midnight - Duration::days(i64::from(now.weekday().number_days_from_monday()))),
        Window::Monthly => {
            let anchor = anchor_or_first(reset_anchor);
            let start = anchored(now.year(), now.month(), anchor);
            if start <= now {
                return Some(start);
            }
            let year = now.year() - i32::from(now.month() == Month::January);
            Some(anchored(year, now.month().previous(), anchor))
        }
        Window::None => None,
    }
}

/// 下一個重置點(spec 5.1);「不重置」為現在 + 1 小時(用於重新探測)。
pub fn next_reset(window: Window, reset_anchor: Option<i64>, now: OffsetDateTime) -> OffsetDateTime {
    let now = now.to_offset(UtcOffset::UTC);
    let Some(start) = period_start(window, reset_anchor, now) else {
        return now + Duration::hours(1);
    };
    match window {
        Window::Daily => start + Duration::days(1),
        Window::Weekly => start + Duration::days(7),
        Window::Monthly | Window::None => {
            let year = start.year() + i32::from(start.month() == Month::December);
            anchored(year, start.month().next(), anchor_or_first(reset_anchor))
        }
    }
}

type Period = Option<(OffsetDateTime, OffsetDateTime)>;

/// 各成員在期間內的花費(不分狀態,NULL 不計);`None` 為累計。
fn spend_by_member(conn: &Connection, period: Period) -> rusqlite::Result<HashMap<String, f64>> {
    let (from, to) = match period {
        Some((a, b)) => (Some(iso(a)), Some(iso(b))),
        None => (None, None),
    };
    let mut st = conn.prepare(
        "SELECT deployment_id, COALESCE(SUM(cost_usd), 0.0) FROM usage_ledger
         WHERE deployment_id IS NOT NULL AND (?1 IS NULL OR (ts >= ?1 AND ts < ?2)) GROUP BY deployment_id",
    )?;
    st.query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

/// 各成員近 24 小時的請求數與近 7 天的花費。
fn recent_activity(conn: &Connection, now: OffsetDateTime) -> rusqlite::Result<HashMap<String, (i64, f64)>> {
    let mut st = conn.prepare(
        "SELECT deployment_id, SUM(CASE WHEN ts >= ?1 AND status != 'skipped_precheck' THEN 1 ELSE 0 END),
                COALESCE(SUM(cost_usd), 0.0)
         FROM usage_ledger WHERE deployment_id IS NOT NULL AND ts >= ?2 GROUP BY deployment_id",
    )?;
    st.query_map(params![iso(now - Duration::hours(24)), iso(now - Duration::days(7))], |r| {
        Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))
    })?
    .collect()
}

/// 全部成員的額度狀態,依 id 排序(停用的也列出;已刪除成員留下的帳本列不計)。
/// 查詢數與成員數無關:成員一次、每種相異期間一次、近期活動一次。
pub fn member_quota_rows(conn: &Connection, now: OffsetDateTime) -> rusqlite::Result<Vec<MemberQuota>> {
    struct Row {
        quota: MemberQuota,
        period: Period,
    }
    let now = utc_seconds(now);
    let mut st = conn.prepare(
        "SELECT d.id, d.model_name, d.kind, d.provider, d.enabled, b.type, b.limit_amount, b.window, b.reset_anchor,
                c.exhausted_until, c.reason
         FROM deployments d LEFT JOIN budgets b ON b.deployment_id = d.id
         LEFT JOIN cooldowns c ON c.deployment_id = d.id ORDER BY d.id",
    )?;
    let rows: Vec<Row> = st
        .query_map([], |r| {
            let window = match r.get::<_, Option<String>>(7)? {
                Some(w) => Some(
                    Window::parse(&w)
                        .ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(7, Type::Text, "未知的 window".into()))?,
                ),
                None => None,
            };
            let (b_type, limit): (Option<String>, Option<f64>) = (r.get(5)?, r.get(6)?);
            // schema v1 為記錄冷卻而建的列(type 與 window 都是 none、沒有上限)比照沒有設定額度
            let cooling_only = b_type.as_deref() == Some("none") && window == Some(Window::None) && limit.is_none();
            let budget = b_type.zip(window).filter(|_| !cooling_only);
            let (period_window, anchor) = match &budget {
                Some((_, w)) => (*w, r.get(8)?),
                None => (Window::Monthly, None),
            };
            let period = period_start(period_window, anchor, now).map(|s| (s, next_reset(period_window, anchor, now)));
            let unlimited = limit.is_none() || budget.as_ref().is_none_or(|(t, _)| t == "none");
            let until = match r.get::<_, Option<String>>(9)? {
                Some(s) => Some(
                    parse_iso(&s)
                        .ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(9, Type::Text, "時間格式不符".into()))?,
                ),
                None => None,
            }
            .filter(|t| *t > now);
            let quota = MemberQuota {
                id: r.get(0)?,
                model_name: r.get(1)?,
                kind: r.get(2)?,
                provider: r.get(3)?,
                enabled: r.get::<_, i64>(4)? != 0,
                limit_amount: if budget.is_some() { limit } else { None },
                window: budget.as_ref().map(|(_, w)| *w),
                budget_type: budget.map(|(t, _)| t),
                period_start: period.map(|p| p.0),
                next_reset: period.map(|p| p.1),
                period_spend: 0.0,
                remaining: None,
                unlimited,
                ratio: 1.0,
                cooling_until: until,
                cooling_reason: if until.is_some() { r.get(10)? } else { None },
                requests_24h: 0,
                est_days_left: None,
                daily_spend_7d: 0.0,
            };
            Ok(Row { quota, period })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut spent: HashMap<Period, HashMap<String, f64>> = HashMap::new();
    for r in &rows {
        if let Entry::Vacant(e) = spent.entry(r.period) {
            e.insert(spend_by_member(conn, r.period)?);
        }
    }
    let recent = recent_activity(conn, now)?;

    Ok(rows
        .into_iter()
        .map(|Row { mut quota, period }| {
            quota.period_spend = spent[&period].get(&quota.id).copied().unwrap_or(0.0);
            let (n24, spend7) = recent.get(&quota.id).copied().unwrap_or((0, 0.0));
            quota.requests_24h = n24;
            quota.daily_spend_7d = spend7 / 7.0;
            if let (false, Some(limit)) = (quota.unlimited, quota.limit_amount) {
                let left = limit - quota.period_spend;
                quota.remaining = Some(left);
                quota.ratio = if limit <= 0.0 { 0.0 } else { (left / limit).clamp(0.0, 1.0) };
                if quota.daily_spend_7d > 0.0 {
                    quota.est_days_left = Some(left.max(0.0) / quota.daily_spend_7d);
                }
            }
            quota
        })
        .collect())
}
