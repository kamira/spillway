//! `/api/settings`(spec 9.2.7)與 `/api/settings/context`(依 data.md 的 settings 預設值;讀取不寫入資料列)。

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use spillway_core::rusqlite::{self, Connection, OptionalExtension};
use serde::Serialize;

use crate::AppState;
use crate::error::ApiError;

/// data.md「settings 鍵」的常數預設值(與 Python `repo.SETTING_DEFAULTS` 相同)。
const SETTING_DEFAULTS: [(&str, &str); 3] =
    [("record_context_default", "1"), ("context_retention_days", "7"), ("context_max_bytes", "262144")];

#[derive(Serialize)]
pub(crate) struct ContextOut {
    record_context_default: bool,
    context_retention_days: i64,
    context_max_bytes: i64,
}

#[derive(Serialize)]
pub(crate) struct Counts {
    deployments: i64,
    groups: i64,
    routes: i64,
    ledger_ok: i64,
}

#[derive(Serialize)]
pub(crate) struct ContextStats {
    record_context_default: bool,
    context_retention_days: i64,
    context_max_bytes: i64,
    payload_count: i64,
    payload_bytes: i64,
}

#[derive(Serialize)]
pub(crate) struct Overview {
    port: u16,
    data_dir: String,
    version: &'static str,
    token_issued: bool,
    first_run: bool,
    counts: Counts,
    context: ContextStats,
}

/// 在阻塞執行緒開一條連線執行 `f`(每個請求一條,與 Python `request_conn` 相同;用完即關)。
pub(crate) async fn with_db<T: Send + 'static>(
    st: &Arc<AppState>,
    f: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, ApiError> {
    let path = st.db_path.clone();
    tokio::task::spawn_blocking(move || {
        let conn = spillway_core::db::open(&path).map_err(|_| ApiError::internal("OpenError"))?;
        f(&conn).map_err(|_| ApiError::internal("sqlite"))
    })
    .await
    .map_err(|_| ApiError::internal("JoinError"))?
}

fn setting(conn: &Connection, key: &str) -> rusqlite::Result<String> {
    let v: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?;
    Ok(v.unwrap_or_else(|| SETTING_DEFAULTS.iter().find(|(k, _)| *k == key).map(|(_, d)| d.to_string()).unwrap_or_default()))
}

fn int_setting(conn: &Connection, key: &str) -> rusqlite::Result<i64> {
    setting(conn, key)?.trim().parse().map_err(|_| rusqlite::Error::InvalidColumnType(0, key.into(), rusqlite::types::Type::Text))
}

fn context_of(conn: &Connection) -> rusqlite::Result<ContextOut> {
    Ok(ContextOut {
        record_context_default: setting(conn, "record_context_default")? == "1",
        context_retention_days: int_setting(conn, "context_retention_days")?,
        context_max_bytes: int_setting(conn, "context_max_bytes")?,
    })
}

fn count(conn: &Connection, sql: &str) -> rusqlite::Result<i64> {
    conn.query_row(sql, [], |r| r.get(0))
}

pub(crate) async fn context(State(st): State<Arc<AppState>>) -> Result<Json<ContextOut>, ApiError> {
    with_db(&st, context_of).await.map(Json)
}

pub(crate) async fn overview(State(st): State<Arc<AppState>>) -> Result<Json<Overview>, ApiError> {
    let (counts, (payload_count, payload_bytes), token_issued, ctx) = with_db(&st, |c| {
        let counts = Counts {
            deployments: count(c, "SELECT COUNT(*) FROM deployments")?,
            groups: count(c, "SELECT COUNT(*) FROM groups")?,
            routes: count(c, "SELECT COUNT(*) FROM routes")?,
            ledger_ok: count(c, "SELECT COUNT(*) FROM usage_ledger WHERE status = 'ok'")?,
        };
        let stats: (i64, i64) =
            c.query_row("SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM usage_payloads", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let token = spillway_core::token::get_access_token_hash(c)?.is_some();
        Ok((counts, stats, token, context_of(c)?))
    })
    .await?;
    Ok(Json(Overview {
        port: st.port,
        data_dir: st.data_dir.to_string_lossy().into_owned(),
        version: env!("CARGO_PKG_VERSION"),
        token_issued,
        first_run: counts.deployments == 0 && counts.routes == 0,
        counts,
        context: ContextStats {
            record_context_default: ctx.record_context_default,
            context_retention_days: ctx.context_retention_days,
            context_max_bytes: ctx.context_max_bytes,
            payload_count,
            payload_bytes,
        },
    }))
}
