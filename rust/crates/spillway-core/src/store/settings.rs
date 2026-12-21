//! 歸屬:D-6 設定 + D-7 系統匣 的分頁 CHG(CHG-20261207-05)。只有該 CHG 修改本檔與 `settings/`。
//!
//! 對應 Python 版 `store/repo.py` 的 settings 段與 `api/admin/settings.py`。鍵名、文字格式與預設值是跨語言契約
//! (data.md),由 `tests/parity/test_cross_settings.py` 比對。

mod emit;
mod export;
mod import;
mod node;
mod scalar;
mod secrets;
mod yaml;

pub use export::{ExportError, export, export_filename};
pub use import::{
    Counts, ImportError, ImportMode, ImportSummary, MAX_ERRORS, Plan, PlanError, PlanSettings, apply, plan, preview,
};
pub use node::Node;
pub use yaml::{ConfigError, MAX_CONFIG_BYTES, parse, read_config_file};

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, params};
use time::OffsetDateTime;
use time::macros::format_description;

use crate::db::immediate;
use crate::token;

pub const RETENTION_DAYS_MAX: i64 = 36_500;
pub const MAX_BYTES_MIN: i64 = 1024;

const KEY_RECORD: &str = "record_context_default";
const KEY_RETENTION: &str = "context_retention_days";
const KEY_MAX_BYTES: &str = "context_max_bytes";

/// Context 記錄的三個設定(spec 2.4)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextSettings {
    pub record_default: bool,
    /// 0–36500;0 表示不保存內容。
    pub retention_days: i64,
    /// 單筆上限(位元組),至少 1024。
    pub max_bytes: i64,
}

impl Default for ContextSettings {
    fn default() -> Self {
        Self { record_default: true, retention_days: 7, max_bytes: 262_144 }
    }
}

#[derive(Debug)]
pub enum SettingsError {
    /// 欄位超出範圍;什麼都沒有寫入。
    Invalid { field: &'static str, reason: String },
    Db(rusqlite::Error),
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SettingsError::Invalid { field, reason } => write!(f, "{field}: {reason}"),
            SettingsError::Db(e) => write!(f, "資料庫錯誤:{e}"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl From<rusqlite::Error> for SettingsError {
    fn from(e: rusqlite::Error) -> Self {
        SettingsError::Db(e)
    }
}

fn get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()
}

fn set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn get_int(conn: &Connection, key: &str, default: i64) -> rusqlite::Result<i64> {
    match get(conn, key)? {
        None => Ok(default),
        Some(text) => text.trim().parse().map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(e))),
    }
}

/// 讀取;缺鍵取預設值,不寫入。
pub fn context(conn: &Connection) -> rusqlite::Result<ContextSettings> {
    let d = ContextSettings::default();
    Ok(ContextSettings {
        record_default: get(conn, KEY_RECORD)?.map_or(d.record_default, |v| v == "1"),
        retention_days: get_int(conn, KEY_RETENTION, d.retention_days)?,
        max_bytes: get_int(conn, KEY_MAX_BYTES, d.max_bytes)?,
    })
}

/// 三個鍵在同一交易寫入;規則同 `PUT /api/settings/context`。
pub fn save_context(conn: &Connection, value: &ContextSettings) -> Result<(), SettingsError> {
    if !(0..=RETENTION_DAYS_MAX).contains(&value.retention_days) {
        return Err(SettingsError::Invalid { field: KEY_RETENTION, reason: format!("必須為 0–{RETENTION_DAYS_MAX}") });
    }
    if value.max_bytes < MAX_BYTES_MIN {
        return Err(SettingsError::Invalid { field: KEY_MAX_BYTES, reason: format!("必須至少 {MAX_BYTES_MIN}") });
    }
    immediate(conn, |c| {
        set(c, KEY_RECORD, if value.record_default { "1" } else { "0" })?;
        set(c, KEY_RETENTION, &value.retention_days.to_string())?;
        set(c, KEY_MAX_BYTES, &value.max_bytes.to_string())
    })?;
    Ok(())
}

/// 設定總覽中取自資料庫的部分(spec 9.2.7)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    pub context: ContextSettings,
    pub token_issued: bool,
    /// 沒有成員也沒有 route。
    pub first_run: bool,
    pub deployments: i64,
    pub groups: i64,
    pub routes: i64,
    /// `status = 'ok'` 的帳本列數。
    pub ledger_ok: i64,
    pub payload_count: i64,
    pub payload_bytes: i64,
}

pub fn overview(conn: &Connection) -> rusqlite::Result<Overview> {
    let (deployments, groups, routes, ledger_ok, payload_count, payload_bytes) = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM deployments), (SELECT COUNT(*) FROM groups), (SELECT COUNT(*) FROM routes),
                (SELECT COUNT(*) FROM usage_ledger WHERE status = 'ok'),
                (SELECT COUNT(*) FROM usage_payloads), (SELECT COALESCE(SUM(bytes), 0) FROM usage_payloads)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    )?;
    Ok(Overview {
        context: context(conn)?,
        token_issued: token::get_access_token_hash(conn)?.is_some(),
        first_run: deployments == 0 && routes == 0,
        deployments,
        groups,
        routes,
        ledger_ok,
        payload_count,
        payload_bytes,
    })
}

/// 現存 api 成員自本機時區今日 00:00 起的花費(不分 status,NULL 不計;決策 15)。
pub fn api_spend_today(conn: &Connection, now: OffsetDateTime) -> rusqlite::Result<f64> {
    conn.query_row(
        "SELECT COALESCE(SUM(l.cost_usd), 0.0) FROM usage_ledger l JOIN deployments d ON d.id = l.deployment_id
         WHERE d.kind = 'api' AND l.ts >= strftime('%Y-%m-%dT%H:%M:%SZ', ?1, 'localtime', 'start of day', 'utc')",
        [utc_text(now)],
        |r| r.get(0),
    )
}

/// 刪除全部冷卻,回傳筆數;額度設定不動(決策 18)。
pub fn clear_all_cooldowns(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM cooldowns", [])
}

/// 資料庫的時間格式(`%Y-%m-%dT%H:%M:%SZ`)。
fn utc_text(t: OffsetDateTime) -> String {
    let t = t.to_offset(time::UtcOffset::UTC);
    t.format(format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z")).expect("固定格式不會失敗")
}
