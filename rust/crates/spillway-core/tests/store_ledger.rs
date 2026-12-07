//! CHG-20261207-04 T1、T2 L1:`store::ledger`。暫存目錄與固定的現在時間,不碰真實資料目錄。

use std::collections::BTreeMap;

use serde_json::{json, Value};
use spillway_core::db;
use spillway_core::rusqlite::Connection;
use spillway_core::store::ledger::{self, LedgerFilter, LedgerOrder, Location, Payload, PayloadView, Period, Step};

/// 2026-12-07T12:00:00Z
const NOW: i64 = 1_796_644_800;
const DAY: i64 = 86_400;
const NEW: LedgerOrder = LedgerOrder::NewestFirst;
const OLD: LedgerOrder = LedgerOrder::OldestFirst;

struct Db {
    dir: std::path::PathBuf,
    conn: Option<Connection>,
}

impl std::ops::Deref for Db {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().unwrap()
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        self.conn.take();
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

fn fresh(tag: &str) -> Db {
    let dir = std::env::temp_dir().join(format!("spillway-ledger-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join(db::DB_FILENAME)).unwrap();
    Db { dir, conn: Some(conn) }
}

fn add(c: &Connection, id: i64, ts: &str, dep: Option<&str>, route: Option<&str>, status: &str, depth: i64) {
    c.execute(
        "INSERT INTO usage_ledger (id, ts, deployment_id, route_name, status, fallback_depth) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        (id, ts, dep, route, status, depth),
    )
    .unwrap();
}

fn add_payload(c: &Connection, id: i64) {
    c.execute(
        "INSERT INTO usage_payloads (ledger_id, ts, request_json, response_text, bytes, truncated, redacted)
         SELECT id, ts, 'req <b>\n', NULL, 9, 1, 0 FROM usage_ledger WHERE id = ?1",
        [id],
    )
    .unwrap();
}

fn set(c: &Connection, key: &str, value: &str) {
    c.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", [key, value]).unwrap();
}

/// 六列:1、2、3 同一秒;alpha/beta、r1/r2。
fn sample(tag: &str) -> Db {
    let d = fresh(tag);
    add(&d, 1, "2026-12-07T10:00:00Z", Some("alpha"), Some("r1"), "ok", 0);
    add(&d, 2, "2026-12-07T10:00:00Z", Some("beta"), Some("r1"), "error", 1);
    add(&d, 3, "2026-12-07T10:00:00Z", Some("alpha"), Some("r2"), "quota_exhausted", 0);
    add(&d, 4, "2026-12-07T09:00:00Z", Some("alpha"), Some("r1"), "rate_limited", 2);
    add(&d, 5, "2026-12-07T11:00:00Z", None, None, "ok", 0);
    add(&d, 6, "2026-12-07T08:00:00Z", Some("gone"), Some("r1"), "skipped_precheck", 0);
    d
}

fn ids(c: &Connection, f: &LedgerFilter, o: LedgerOrder) -> Vec<i64> {
    let v: Vec<i64> = ledger::list(c, f, o, 500, 0).unwrap().iter().map(|r| r.id).collect();
    assert_eq!(ledger::count(c, f).unwrap(), v.len() as i64, "count 與 list 不一致");
    v
}

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

#[test]
fn utc_text_round_trip_and_validation() {
    assert_eq!(ledger::utc(NOW), "2026-12-07T12:00:00Z");
    assert_eq!(ledger::utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(ledger::utc(i64::MIN), "0001-01-01T00:00:00Z", "超出範圍時夾在邊界");
    assert_eq!(ledger::utc(i64::MAX), "9999-12-31T23:59:59Z");
    assert!(ledger::is_utc("2026-12-07T12:00:00Z") && ledger::is_utc("2024-02-29T00:00:00Z"));
    for bad in ["", "2026-12-07", "2026-12-07T12:00:00", "2026-12-07T12:00:00+00:00", "2026-02-30T00:00:00Z", "2026-12-07T24:00:00Z",
        "2026-12-07 12:00:00Z", "+026-12-07T12:00:00Z", "２026-12-07T12:00Z"]
    {
        assert!(!ledger::is_utc(bad), "{bad:?}");
    }
}

#[test]
fn list_orders_by_time_then_id() {
    let d = sample("order");
    let all = LedgerFilter::default();
    assert_eq!(ids(&d, &all, NEW), [5, 3, 2, 1, 4, 6]);
    assert_eq!(ids(&d, &all, OLD), [6, 4, 1, 2, 3, 5]);
    let page: Vec<i64> = ledger::list(&d, &all, NEW, 2, 2).unwrap().iter().map(|r| r.id).collect();
    assert_eq!(page, [2, 1]);
    assert!(ledger::list(&d, &all, NEW, 2, 6).unwrap().is_empty());
}

#[test]
fn each_filter_and_their_combination() {
    let d = sample("filter");
    let f = LedgerFilter::default;
    assert_eq!(ids(&d, &LedgerFilter { deployment: s("alpha"), ..f() }, NEW), [3, 1, 4]);
    assert_eq!(ids(&d, &LedgerFilter { route: s("r1"), ..f() }, NEW), [2, 1, 4, 6]);
    assert_eq!(ids(&d, &LedgerFilter { status: s("ok"), ..f() }, NEW), [5, 1]);
    assert_eq!(ids(&d, &LedgerFilter { min_depth: Some(1), ..f() }, NEW), [2, 4]);
    assert_eq!(ids(&d, &LedgerFilter { since: s("2026-12-07T10:00:00Z"), ..f() }, NEW), [5, 3, 2, 1], "since 含");
    assert_eq!(ids(&d, &LedgerFilter { until: s("2026-12-07T10:00:00Z"), ..f() }, NEW), [4, 6], "until 不含");
    let both = LedgerFilter {
        deployment: s("alpha"),
        route: s("r1"),
        status: s("rate_limited"),
        since: s("2026-12-07T09:00:00Z"),
        until: s("2026-12-07T10:00:00Z"),
        min_depth: Some(2),
    };
    assert_eq!(ids(&d, &both, NEW), [4]);
    assert!(ids(&d, &LedgerFilter { deployment: s("' OR 1=1 --"), ..f() }, NEW).is_empty());
}

#[test]
fn row_carries_every_column() {
    let d = fresh("columns");
    d.execute_batch(
        "INSERT INTO usage_ledger VALUES (7, '2026-12-07T10:00:00Z', 'r', 'dep', 'high', 10, 20, 0.5, 'error', 2, 1, 1500, 11, 12, 13, 0.75, 'boom')",
    )
    .unwrap();
    let r = ledger::get(&d, 7).unwrap().unwrap();
    assert_eq!((r.id, r.ts.as_str(), r.status.as_str(), r.slot, r.fallback_depth), (7, "2026-12-07T10:00:00Z", "error", Some(2), 1));
    assert_eq!((r.route_name.as_deref(), r.deployment_id.as_deref(), r.effort.as_deref(), r.error.as_deref()),
        (Some("r"), Some("dep"), Some("high"), Some("boom")));
    assert_eq!((r.tokens_in, r.tokens_out, r.cost_usd, r.latency_ms), (Some(10), Some(20), Some(0.5), Some(1500)));
    assert_eq!((r.est_tokens_in, r.est_tokens_out_p50, r.est_tokens_out_p90, r.est_cost_usd_p90), (Some(11), Some(12), Some(13), Some(0.75)));
    assert_eq!(ledger::list(&d, &LedgerFilter::default(), NEW, 1, 0).unwrap(), [r]);
    assert_eq!(ledger::get(&d, 8).unwrap(), None);
}

#[test]
fn locate_gives_position_inside_and_outside_the_filter() {
    let d = sample("locate");
    let alpha = LedgerFilter { deployment: s("alpha"), ..Default::default() };
    let at = |f: &LedgerFilter, o, id| ledger::locate(&d, f, o, id).unwrap();
    assert_eq!(at(&alpha, NEW, 1), Some(Location { before: 1, in_filter: true }));
    assert_eq!(at(&alpha, OLD, 1), Some(Location { before: 1, in_filter: true }));
    assert_eq!(at(&LedgerFilter::default(), NEW, 4), Some(Location { before: 4, in_filter: true }));
    assert_eq!(at(&LedgerFilter::default(), OLD, 4), Some(Location { before: 1, in_filter: true }));
    assert_eq!(at(&alpha, NEW, 2), Some(Location { before: 1, in_filter: false }));
    assert_eq!(at(&alpha, NEW, 99), None);
}

#[test]
fn neighbor_walks_the_filtered_list() {
    let d = sample("neighbor");
    let alpha = LedgerFilter { deployment: s("alpha"), ..Default::default() };
    let go = |o, id, st| ledger::neighbor(&d, &alpha, o, id, st).unwrap();
    // 新到舊:3、1、4
    assert_eq!((go(NEW, 3, Step::Previous), go(NEW, 3, Step::Next)), (None, Some(1)));
    assert_eq!((go(NEW, 1, Step::Previous), go(NEW, 1, Step::Next)), (Some(3), Some(4)));
    assert_eq!((go(NEW, 4, Step::Previous), go(NEW, 4, Step::Next)), (Some(1), None));
    // 舊到新:4、1、3
    assert_eq!((go(OLD, 1, Step::Previous), go(OLD, 1, Step::Next)), (Some(4), Some(3)));
    // 2 不在篩選內:移到最近的相鄰列
    assert_eq!((go(NEW, 2, Step::Previous), go(NEW, 2, Step::Next)), (Some(3), Some(1)));
    assert_eq!(go(NEW, 99, Step::Next), None);
}

#[test]
fn payload_is_shown_only_within_retention() {
    let d = fresh("payload");
    let at = |id: i64, secs: i64| {
        add(&d, id, &ledger::utc(secs), None, None, "ok", 0);
    };
    at(1, NOW - 7 * DAY); // 剛好等於期限:仍可看(Python:ts < cutoff 才過期)
    at(2, NOW - 7 * DAY - 1);
    at(3, NOW);
    at(4, NOW - 8 * DAY);
    for id in [1, 2] {
        add_payload(&d, id);
    }
    let want = Payload { request_json: "req <b>\n".into(), response_text: None, bytes: 9, truncated: true, redacted: false };
    let see = |id| ledger::payload(&d, id, NOW).unwrap();
    assert_eq!(ledger::retention_days(&d).unwrap(), 7, "缺鍵取預設值");
    assert_eq!(see(1), PayloadView::Ok(want));
    assert_eq!(see(2), PayloadView::Expired);
    assert_eq!(see(3), PayloadView::NeverRecorded);
    assert_eq!(see(4), PayloadView::Expired, "沒有內容但已過期:同 Python 版");
    assert_eq!(see(9), PayloadView::NotFound);
    // 保存天數 0:有內容列 → 過期;沒有 → 未記錄
    set(&d, "context_retention_days", "0");
    assert_eq!((see(1), see(2), see(4)), (PayloadView::Expired, PayloadView::Expired, PayloadView::NeverRecorded));
    // 極大的保存天數不溢位
    set(&d, "context_retention_days", &i64::MAX.to_string());
    assert!(matches!(see(2), PayloadView::Ok(_)));
    set(&d, "context_retention_days", "abc");
    assert!(ledger::retention_days(&d).is_err());
}

/// 由作業系統取得某個時間點的本機時間(不經 SQLite)。
fn os_local(secs: i64) -> String {
    let out = if cfg!(windows) {
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &format!("[DateTimeOffset]::FromUnixTimeSeconds({secs}).ToLocalTime().ToString('yyyy-MM-dd HH:mm:ss')")])
            .output()
    } else {
        std::process::Command::new("date").args(["-d", &format!("@{secs}"), "+%Y-%m-%d %H:%M:%S"]).output()
    };
    String::from_utf8(out.unwrap().stdout).unwrap().trim().to_owned()
}

#[test]
fn local_time_matches_the_operating_system() {
    let d = fresh("local");
    add(&d, 1, &ledger::utc(NOW), None, None, "ok", 0);
    let want = os_local(NOW);
    assert_eq!(want.len(), 19, "{want:?}");
    assert_eq!(ledger::local_time(&d, NOW).unwrap(), want);
    assert_eq!(ledger::get(&d, 1).unwrap().unwrap().local_ts, want);
}

#[test]
fn periods_start_at_rolling_day_and_local_midnight() {
    let d = fresh("period");
    assert_eq!(ledger::period_since(&d, NOW, Period::Last24Hours).unwrap(), ledger::utc(NOW - DAY));
    let since = ledger::period_since(&d, NOW, Period::Last7Days).unwrap();
    assert!(ledger::is_utc(&since), "{since}");
    // 起點換回本機時間是 0 時,日期比今天早六天
    let secs: i64 = d.query_row("SELECT CAST(strftime('%s', ?1) AS INTEGER)", [&since], |r| r.get(0)).unwrap();
    let start = os_local(secs);
    assert!(start.ends_with(" 00:00:00"), "{start}");
    let days: i64 = d
        .query_row("SELECT CAST(julianday(substr(?1, 1, 10)) - julianday(substr(?2, 1, 10)) AS INTEGER)", [os_local(NOW), start], |r| r.get(0))
        .unwrap();
    assert_eq!(days, 6);
}

#[test]
fn aggregates_follow_the_python_rules() {
    let d = fresh("agg");
    let row = |id: i64, secs: i64, dep: Option<&str>, status: &str, cost: Option<f64>| {
        add(&d, id, &ledger::utc(secs), dep, None, status, 0);
        d.execute("UPDATE usage_ledger SET cost_usd = ?1 WHERE id = ?2", (cost, id)).unwrap();
    };
    row(1, NOW, Some("a"), "ok", Some(0.5));
    row(2, NOW - 2 * DAY, Some("a"), "error", Some(0.25));
    row(3, NOW, Some("a"), "skipped_precheck", None);
    row(4, NOW, Some("b"), "ok", None);
    row(5, NOW - 30 * DAY, Some("c"), "ok", Some(1.0));
    row(6, NOW, None, "ok", Some(2.0));
    let key = |k: &str| Some(k.to_owned());
    assert_eq!(
        ledger::recent_activity(&d, &ledger::utc(NOW - DAY), &ledger::utc(NOW - 7 * DAY)).unwrap(),
        BTreeMap::from([(None, (1, 2.0)), (key("a"), (1, 0.75)), (key("b"), (1, 0.0))])
    );
    assert_eq!(
        ledger::spend_by_deployment(&d, None).unwrap(),
        BTreeMap::from([(None, 2.0), (key("a"), 0.75), (key("b"), 0.0), (key("c"), 1.0)])
    );
    assert_eq!(
        ledger::spend_by_deployment(&d, Some((&ledger::utc(NOW - 2 * DAY), &ledger::utc(NOW)))).unwrap(),
        BTreeMap::from([(key("a"), 0.25)]),
        "起含、訖不含"
    );
}

const CSV_HEADER: &str = "\u{feff}id,ts,route_name,deployment_id,effort,tokens_in,tokens_out,cost_usd,status,slot,fallback_depth,latency_ms,\
                          est_tokens_in,est_tokens_out_p50,est_tokens_out_p90,est_cost_usd_p90,error\r\n";

fn csv(c: &Connection, f: &LedgerFilter) -> (i64, String) {
    let mut out = Vec::new();
    let n = ledger::write_csv(c, f, &mut out).unwrap();
    (n, String::from_utf8(out).unwrap())
}

#[test]
fn csv_has_bom_header_and_blank_for_null() {
    let d = fresh("csv-basic");
    assert_eq!(csv(&d, &LedgerFilter::default()), (0, CSV_HEADER.to_owned()));
    add(&d, 1, "2026-12-07T10:00:00Z", None, None, "ok", 0);
    d.execute_batch(
        "INSERT INTO usage_ledger VALUES (7, '2026-12-07T11:00:00Z', 'r', 'dep', 'high', 10, 20, 0.5, 'error', 2, 1, 1500, 11, 12, 13, 0.75, 'boom')",
    )
    .unwrap();
    let want = format!(
        "{CSV_HEADER}7,2026-12-07T11:00:00Z,r,dep,high,10,20,0.5,error,2,1,1500,11,12,13,0.75,boom\r\n1,2026-12-07T10:00:00Z,,,,,,,ok,,0,,,,,,\r\n"
    );
    assert_eq!(csv(&d, &LedgerFilter::default()), (2, want), "新到舊");
    assert_eq!(csv(&d, &LedgerFilter { status: s("ok"), ..Default::default() }).0, 1, "套用篩選");
}

#[test]
fn csv_quotes_and_guards_formulas() {
    let d = fresh("csv-text");
    for (text, cell) in [
        ("a,b", "\"a,b\""),
        ("say \"hi\"", "\"say \"\"hi\"\"\""),
        ("two\nlines", "\"two\nlines\""),
        ("cr\rhere", "\"cr\rhere\""),
        (" space ", " space "),
        ("", ""),
        ("=1+1", "'=1+1"),
        ("+1", "'+1"),
        ("-1", "'-1"),
        ("@x", "'@x"),
        ("\ttab", "'\ttab"),
        ("\rcr", "\"'\rcr\""),
        ("=a,\"b\"", "\"'=a,\"\"b\"\"\""),
        ("中文;分號", "中文;分號"),
    ] {
        d.execute("DELETE FROM usage_ledger", []).unwrap();
        d.execute("INSERT INTO usage_ledger (id, ts, status, error) VALUES (1, '2026-12-07T10:00:00Z', 'ok', ?1)", [text]).unwrap();
        assert_eq!(csv(&d, &LedgerFilter::default()).1, format!("{CSV_HEADER}1,2026-12-07T10:00:00Z,,,,,,,ok,,0,,,,,,{cell}\r\n"), "{text:?}");
    }
}

#[test]
fn csv_numbers_are_written_like_python_repr() {
    let d = fresh("csv-float");
    for (v, cell) in [
        (0.0, "0.0"),
        (1.0, "1.0"),
        (0.1, "0.1"),
        (0.0001, "0.0001"),
        (0.00001, "1e-05"),
        (0.0000123, "1.23e-05"),
        (1e-100, "1e-100"),
        (-0.5, "-0.5"),
        (123456789.125, "123456789.125"),
        (1e15, "1000000000000000.0"),
        (1e16, "1e+16"),
        (1.5e22, "1.5e+22"),
        (0.1 + 0.2, "0.30000000000000004"),
    ] {
        d.execute("DELETE FROM usage_ledger", []).unwrap();
        d.execute("INSERT INTO usage_ledger (id, ts, status, cost_usd) VALUES (1, '2026-12-07T10:00:00Z', 'ok', ?1)", [v]).unwrap();
        assert_eq!(csv(&d, &LedgerFilter::default()).1, format!("{CSV_HEADER}1,2026-12-07T10:00:00Z,,,,,,{cell},ok,,0,,,,,,\r\n"));
    }
}

#[test]
fn csv_refuses_more_than_the_limit_without_writing() {
    let d = fresh("csv-limit");
    d.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100001)
         INSERT INTO usage_ledger (id, ts, status) SELECT i, '2026-12-07T10:00:00Z', iif(i = 1, 'error', 'ok') FROM n",
    )
    .unwrap();
    let mut out = Vec::new();
    assert!(matches!(ledger::write_csv(&d, &LedgerFilter::default(), &mut out), Err(ledger::CsvError::TooMany(100_001))));
    assert!(out.is_empty());
    let ok = LedgerFilter { status: s("ok"), ..Default::default() };
    let t = std::time::Instant::now();
    assert_eq!(ledger::write_csv(&d, &ok, &mut out).unwrap(), 100_000);
    println!("匯出 100,000 列:{:?}", t.elapsed());
    assert_eq!(out.iter().filter(|b| **b == b'\n').count(), 100_001);
    assert!(d.is_autocommit(), "讀交易必須結束");
}

#[test]
fn csv_write_failure_is_reported_and_releases_the_transaction() {
    struct Full;
    impl std::io::Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let d = sample("csv-io");
    assert!(matches!(ledger::write_csv(&d, &LedgerFilter::default(), &mut Full), Err(ledger::CsvError::Io(_))));
    assert!(d.is_autocommit());
}

#[test]
fn csv_filename_carries_the_utc_time() {
    assert_eq!(ledger::csv_filename(NOW), "spillway-ledger-20261207T120000Z.csv");
}

// ---- T3:讀 Python 版寫入的資料庫(由 tests/parity/test_cross_ledger.py 驅動)

/// 浮點數寫成位元字串,與預期檔逐位元比對。
fn bits(v: Option<f64>) -> Value {
    v.map_or(Value::Null, |f| Value::String(format!("f64:{:016x}", f.to_bits())))
}

fn row_json(r: &ledger::LedgerRow) -> Value {
    json!({
        "id": r.id, "ts": r.ts, "route_name": r.route_name, "deployment_id": r.deployment_id, "effort": r.effort,
        "tokens_in": r.tokens_in, "tokens_out": r.tokens_out, "cost_usd": bits(r.cost_usd), "status": r.status, "slot": r.slot,
        "fallback_depth": r.fallback_depth, "latency_ms": r.latency_ms, "est_tokens_in": r.est_tokens_in,
        "est_tokens_out_p50": r.est_tokens_out_p50, "est_tokens_out_p90": r.est_tokens_out_p90,
        "est_cost_usd_p90": bits(r.est_cost_usd_p90), "error": r.error,
    })
}

fn filter_of(v: &Value) -> LedgerFilter {
    let text = |k: &str| v.get(k).map(|x| x.as_str().unwrap().to_owned());
    LedgerFilter {
        deployment: text("deployment"),
        route: text("route"),
        status: text("status"),
        since: text("from"),
        until: text("to"),
        min_depth: v.get("min_depth").map(|x| x.as_i64().unwrap()),
    }
}

/// `SPILLWAY_CROSS_DB` 是 Python 版的 `spillway.db`;`SPILLWAY_CROSS_EXPECT` 是 Python 版管理 API 回應整理成的 JSON。
/// 單獨執行時沒有環境變數,直接通過。
#[test]
#[ignore = "由 tests/parity/test_cross_ledger.py 以環境變數驅動"]
fn cross_reads_python_ledger() {
    let (Some(db_path), Some(expect)) = (std::env::var_os("SPILLWAY_CROSS_DB"), std::env::var_os("SPILLWAY_CROSS_EXPECT"))
    else {
        return;
    };
    let conn = db::open(std::path::Path::new(&db_path)).unwrap();
    let want: Value = serde_json::from_str(&std::fs::read_to_string(expect).unwrap()).unwrap();
    let items = |k: &str| want[k].as_array().filter(|a| !a.is_empty()).unwrap_or_else(|| panic!("預期檔沒有 {k}"));
    let now = want["now"].as_i64().unwrap();

    for w in items("lists") {
        let f = filter_of(&w["filter"]);
        let got = ledger::list(&conn, &f, NEW, w["limit"].as_i64().unwrap(), w["offset"].as_i64().unwrap()).unwrap();
        assert_eq!(Value::Array(got.iter().map(row_json).collect()), w["items"], "{f:?}");
        assert_eq!(ledger::count(&conn, &f).unwrap(), w["total"].as_i64().unwrap(), "{f:?}");
    }
    for w in items("csvs") {
        let mut got = Vec::new();
        ledger::write_csv(&conn, &filter_of(&w["filter"]), &mut got).unwrap();
        let python = std::fs::read(w["path"].as_str().unwrap()).unwrap();
        assert!(got == python, "CSV 不同 {}:\n{}\n----\n{}", w["filter"], String::from_utf8_lossy(&got), String::from_utf8_lossy(&python));
        assert_eq!(ledger::csv_filename(now), w["filename"].as_str().unwrap());
    }
    for w in items("payloads") {
        let id = w["id"].as_i64().unwrap();
        let (status, body) = match ledger::payload(&conn, id, now).unwrap() {
            PayloadView::Ok(p) => (
                200,
                json!({"request_json": p.request_json, "response_text": p.response_text, "bytes": p.bytes,
                       "truncated": p.truncated, "redacted": p.redacted}),
            ),
            PayloadView::Expired => (410, Value::Null),
            PayloadView::NeverRecorded | PayloadView::NotFound => (404, Value::Null),
        };
        assert_eq!((status, &body), (w["status"].as_i64().unwrap(), &w["body"]), "內容 {id}");
    }
    let recent = ledger::recent_activity(&conn, &ledger::utc(now - DAY), &ledger::utc(now - 7 * DAY)).unwrap();
    for w in items("activity") {
        let (n, spend) = recent.get(&s(w["id"].as_str().unwrap())).copied().unwrap_or((0, 0.0));
        assert_eq!((json!(n), bits(Some(spend / 7.0))), (w["requests_24h"].clone(), w["daily_spend_7d"].clone()), "{}", w["id"]);
    }
    for (id, local) in want["local_ts"].as_object().unwrap() {
        let row = ledger::get(&conn, id.parse().unwrap()).unwrap().unwrap();
        assert_eq!(row.local_ts, local.as_str().unwrap(), "{id}");
    }
    assert_eq!(ledger::period_since(&conn, now, Period::Last24Hours).unwrap(), want["since_24h"].as_str().unwrap());
    assert_eq!(ledger::period_since(&conn, now, Period::Last7Days).unwrap(), want["since_7d"].as_str().unwrap());
}
