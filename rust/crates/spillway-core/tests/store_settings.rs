//! CHG-20261207-05 T1–T3:`store::settings`。暫存目錄,不碰真實資料目錄。
//! `cross_*` 由 `tests/parity/test_cross_settings.py` 以環境變數驅動。

use spillway_core::rusqlite::{Connection, OptionalExtension, params};
use spillway_core::store::settings::{self, ContextSettings, SettingsError};
use spillway_core::{db, token};
use time::OffsetDateTime;
use time::macros::format_description;

struct Tmp(std::path::PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// 連線在前、目錄在後:解構時先關連線再刪目錄(Windows 不能刪開啟中的檔案)。
fn fresh(tag: &str) -> (Connection, Tmp) {
    let d = std::env::temp_dir().join(format!("spillway-settings-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let conn = db::open(&d.join(db::DB_FILENAME)).unwrap();
    (conn, Tmp(d))
}

fn stored(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional().unwrap()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

fn member(conn: &Connection, id: &str, kind: &str) {
    conn.execute(
        "INSERT INTO deployments (id, model_name, kind, provider, model) VALUES (?1, 'm', ?2, 'p', 'x')",
        params![id, kind],
    )
    .unwrap();
}

// ---------------------------------------------------------------- context 設定

#[test]
fn context_defaults_are_returned_without_writing() {
    let (conn, _d) = fresh("ctx-default");
    let got = settings::context(&conn).unwrap();
    assert_eq!(got, ContextSettings { record_default: true, retention_days: 7, max_bytes: 262_144 });
    assert_eq!(count(&conn, "settings"), 0);
}

#[test]
fn saved_context_uses_the_python_text_format() {
    let (conn, _d) = fresh("ctx-save");
    let want = ContextSettings { record_default: false, retention_days: 0, max_bytes: 1024 };
    settings::save_context(&conn, &want).unwrap();
    assert_eq!(stored(&conn, "record_context_default").as_deref(), Some("0"));
    assert_eq!(stored(&conn, "context_retention_days").as_deref(), Some("0"));
    assert_eq!(stored(&conn, "context_max_bytes").as_deref(), Some("1024"));
    assert_eq!(settings::context(&conn).unwrap(), want);

    settings::save_context(&conn, &ContextSettings { record_default: true, retention_days: 36_500, ..want }).unwrap();
    assert_eq!(stored(&conn, "record_context_default").as_deref(), Some("1"));
    assert_eq!(stored(&conn, "context_retention_days").as_deref(), Some("36500"));
}

#[test]
fn out_of_range_context_is_rejected_and_nothing_is_written() {
    let (conn, _d) = fresh("ctx-range");
    let ok = ContextSettings { record_default: true, retention_days: 7, max_bytes: 262_144 };
    for (bad, field) in [
        (ContextSettings { retention_days: -1, ..ok }, "context_retention_days"),
        (ContextSettings { retention_days: 36_501, ..ok }, "context_retention_days"),
        (ContextSettings { max_bytes: 1023, ..ok }, "context_max_bytes"),
    ] {
        match settings::save_context(&conn, &bad) {
            Err(SettingsError::Invalid { field: f, .. }) => assert_eq!(f, field),
            other => panic!("{bad:?} → {other:?}"),
        }
    }
    assert_eq!(count(&conn, "settings"), 0);
}

#[test]
fn unreadable_context_value_is_an_error_not_a_default() {
    let (conn, _d) = fresh("ctx-bad");
    conn.execute("INSERT INTO settings VALUES ('context_retention_days', 'abc')", []).unwrap();
    assert!(settings::context(&conn).is_err());
}

// ---------------------------------------------------------------- 總覽

#[test]
fn overview_counts_match_the_spec() {
    let (conn, _d) = fresh("overview");
    let o = settings::overview(&conn).unwrap();
    assert!(o.first_run && !o.token_issued);
    assert_eq!((o.deployments, o.groups, o.routes, o.ledger_ok, o.payload_count, o.payload_bytes), (0, 0, 0, 0, 0, 0));

    member(&conn, "a", "api");
    conn.execute_batch(
        "INSERT INTO groups VALUES ('g', '{}');
         INSERT INTO routes (name, target) VALUES ('r1', '{}'), ('r2', '{}');
         INSERT INTO usage_ledger (id, ts, status) VALUES (1, '2026-12-07T00:00:00Z', 'ok'), (2, '2026-12-07T00:00:00Z', 'error');
         INSERT INTO usage_payloads (ledger_id, ts, request_json, bytes) VALUES
           (1, '2026-12-07T00:00:00Z', '[]', 30), (2, '2026-12-07T00:00:00Z', '[]', 12);",
    )
    .unwrap();
    drop(token::rotate_access_token(&conn).unwrap());
    let o = settings::overview(&conn).unwrap();
    assert!(!o.first_run && o.token_issued);
    assert_eq!((o.deployments, o.groups, o.routes, o.ledger_ok, o.payload_count, o.payload_bytes), (1, 1, 2, 1, 2, 42));
}

// ---------------------------------------------------------------- 今日花費、清除冷卻

fn iso(t: OffsetDateTime) -> String {
    t.format(format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z")).unwrap()
}

#[test]
fn spend_today_counts_only_current_api_members_since_local_midnight() {
    let (conn, _d) = fresh("spend");
    member(&conn, "api-1", "api");
    member(&conn, "cli-1", "cli");
    let now = OffsetDateTime::now_utc();
    assert_eq!(settings::api_spend_today(&conn, now).unwrap(), 0.0);
    let midnight: String = conn
        .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', ?1, 'localtime', 'start of day', 'utc')", [iso(now)], |r| r.get(0))
        .unwrap();
    let before: String =
        conn.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', ?1, '-1 second')", [&midnight], |r| r.get(0)).unwrap();
    for (ts, dep, cost) in [
        (&midnight, "api-1", Some(1.25)),
        (&iso(now), "api-1", Some(0.5)),
        (&iso(now), "api-1", None),
        (&before, "api-1", Some(100.0)),
        (&iso(now), "cli-1", Some(200.0)),
        (&iso(now), "deleted-member", Some(400.0)),
    ] {
        conn.execute(
            "INSERT INTO usage_ledger (ts, deployment_id, cost_usd, status) VALUES (?1, ?2, ?3, 'error')",
            params![ts, dep, cost],
        )
        .unwrap();
    }
    assert_eq!(settings::api_spend_today(&conn, now).unwrap(), 1.75);
}

#[test]
fn clearing_cooldowns_leaves_budgets_alone() {
    let (conn, _d) = fresh("cooldown");
    member(&conn, "a", "api");
    member(&conn, "b", "cli");
    conn.execute_batch(
        "INSERT INTO budgets (deployment_id, type, limit_amount) VALUES ('a', 'usd', 5);
         INSERT INTO cooldowns VALUES ('a', '2026-12-08T00:00:00Z', 'rate_limited'), ('b', '2026-12-08T00:00:00Z', 'quota_exhausted');",
    )
    .unwrap();
    assert_eq!(settings::clear_all_cooldowns(&conn).unwrap(), 2);
    assert_eq!((count(&conn, "cooldowns"), count(&conn, "budgets"), count(&conn, "deployments")), (0, 1, 2));
    assert_eq!(settings::clear_all_cooldowns(&conn).unwrap(), 0);
}

// ---------------------------------------------------------------- 交叉測試(由 pytest 驅動)

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("缺少環境變數 {name}"))
}

fn context_line(c: &ContextSettings) -> String {
    format!("{}\t{}\t{}", u8::from(c.record_default), c.retention_days, c.max_bytes)
}

/// 讀出的值等於 `SPILLWAY_CROSS_EXPECT`,再寫入 `SPILLWAY_CROSS_WRITE`(格式皆為 `0|1<TAB>天數<TAB>位元組`)。
#[test]
#[ignore = "由 tests/parity/test_cross_settings.py 以環境變數驅動"]
fn cross_context_read_then_write() {
    let conn = db::open(std::path::Path::new(&env("SPILLWAY_CROSS_DB"))).unwrap();
    assert_eq!(context_line(&settings::context(&conn).unwrap()), env("SPILLWAY_CROSS_EXPECT"));
    let write = env("SPILLWAY_CROSS_WRITE");
    let f: Vec<&str> = write.split('\t').collect();
    let value = ContextSettings {
        record_default: f[0] == "1",
        retention_days: f[1].parse().unwrap(),
        max_bytes: f[2].parse().unwrap(),
    };
    settings::save_context(&conn, &value).unwrap();
}

/// 重新產生 token 後直接以它呼叫執行中的 Python 版 `/mcp/all`(`SPILLWAY_CROSS_PORT`)。明文不離開本行程。
#[test]
#[ignore = "由 tests/parity/test_cross_settings.py 以環境變數驅動"]
fn cross_rotated_token_is_accepted_by_python() {
    use std::io::{Read, Write};
    let conn = db::open(std::path::Path::new(&env("SPILLWAY_CROSS_DB"))).unwrap();
    let port: u16 = env("SPILLWAY_CROSS_PORT").parse().unwrap();
    let token = token::rotate_access_token(&conn).unwrap();
    let status = |bearer: &str| -> u16 {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#;
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
        write!(
            s,
            "POST /mcp/all HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\n\
             Accept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut head = [0u8; 12];
        s.read_exact(&mut head).unwrap();
        std::str::from_utf8(&head[9..]).unwrap().parse().unwrap()
    };
    assert_eq!(status(token.expose()), 200);
    assert_eq!(status("not-the-token"), 401);
}
