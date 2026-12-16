//! CHG-20261216-02 T1、T2 L1:總覽用的 `store::ledger::{daily_usage, summary}` 與 `store::members::clear_cooldowns`。
//! 暫存目錄與固定的現在時間,不碰真實資料目錄。本機日界以 `ledger::period_since` 取得,測試在任何時區都成立
//! (假設 7 日內沒有日光節約時間切換;WSL 與 Windows 的驗收環境是 UTC 或 Asia/Taipei)。

use spillway_core::db;
use spillway_core::quota;
use spillway_core::rusqlite::Connection;
use spillway_core::store::ledger::{self, Period};
use spillway_core::store::members;
use spillway_core::time::OffsetDateTime;
use spillway_core::time::format_description::well_known::Rfc3339;

/// 2026-12-07T12:00:00Z
const NOW: i64 = 1_796_644_800;
const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;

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
    let dir = std::env::temp_dir().join(format!("spillway-overview-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join(db::DB_FILENAME)).unwrap();
    Db { dir, conn: Some(conn) }
}

fn member(c: &Connection, id: &str, kind: &str) {
    c.execute("INSERT INTO deployments (id, model_name, kind, provider, model) VALUES (?1, ?1, ?2, 'p', 'x')", (id, kind))
        .unwrap();
}

fn add(c: &Connection, ts: i64, dep: Option<&str>, status: &str, cost: Option<f64>) {
    c.execute(
        "INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES (?1, ?2, ?3, ?4)",
        (ledger::utc(ts), dep, status, cost),
    )
    .unwrap();
}

fn unix(s: &str) -> i64 {
    OffsetDateTime::parse(s, &Rfc3339).unwrap().unix_timestamp()
}

/// 7 日起點(六天前本機 0 時)的 Unix 秒。
fn start(c: &Connection) -> i64 {
    unix(&ledger::period_since(c, NOW, Period::Last7Days).unwrap())
}

fn local_date(c: &Connection, t: i64) -> String {
    ledger::local_time(c, t).unwrap()[..10].to_owned()
}

#[test]
fn empty_database_has_no_usage_and_zero_summary() {
    let d = fresh("empty");
    assert!(ledger::daily_usage(&d, NOW).unwrap().is_empty());
    assert_eq!(ledger::summary(&d, NOW).unwrap(), ledger::Summary::default());
}

#[test]
fn seven_local_days_oldest_first_with_zero_days_filled() {
    let d = fresh("days");
    member(&d, "a", "api");
    let s = start(&d);
    add(&d, s - 1, Some("a"), "ok", Some(9.0)); // 前一日的最後一秒:不算
    add(&d, s, Some("a"), "ok", Some(1.0)); // 起點本身:算
    add(&d, s + 3 * DAY + HOUR, Some("a"), "ok", Some(2.0));
    add(&d, s + 3 * DAY + 2 * HOUR, Some("a"), "error", Some(0.5));
    add(&d, s + 7 * DAY, Some("a"), "ok", Some(9.0)); // 明日 0 時:不算
    let u = ledger::daily_usage(&d, NOW).unwrap();
    assert_eq!(u.len(), 1);
    let a = &u[0];
    assert_eq!(a.deployment_id, "a");
    assert_eq!(a.days.len(), 7);
    for (i, day) in a.days.iter().enumerate() {
        assert_eq!(day.date, local_date(&d, s + i as i64 * DAY + HOUR), "第 {i} 天的日期");
    }
    assert_eq!(a.days[6].date, local_date(&d, NOW), "最後一天是當日");
    let costs: Vec<f64> = a.days.iter().map(|x| x.cost).collect();
    assert_eq!(costs, [1.0, 0.0, 0.0, 2.5, 0.0, 0.0, 0.0]);
    let reqs: Vec<i64> = a.days.iter().map(|x| x.requests).collect();
    assert_eq!(reqs, [1, 0, 0, 2, 0, 0, 0]);
    assert!(a.days[0].has_cost && a.days[3].has_cost && !a.days[1].has_cost);
}

#[test]
fn cooled_days_come_from_quota_exhausted_and_rate_limited_only() {
    let d = fresh("cooled");
    member(&d, "a", "api");
    let s = start(&d);
    add(&d, s + 2 * DAY + HOUR, Some("a"), "quota_exhausted", None);
    add(&d, s + 4 * DAY + HOUR, Some("a"), "rate_limited", None);
    add(&d, s + 5 * DAY + HOUR, Some("a"), "error", None);
    add(&d, s + 6 * DAY + HOUR, Some("a"), "skipped_precheck", None);
    let a = &ledger::daily_usage(&d, NOW).unwrap()[0];
    let cooled: Vec<bool> = a.days.iter().map(|x| x.cooled).collect();
    assert_eq!(cooled, [false, false, true, false, true, false, false]);
}

#[test]
fn null_costs_leave_has_cost_false_and_skipped_precheck_is_not_a_request() {
    let d = fresh("nullcost");
    member(&d, "b", "cli");
    let s = start(&d);
    for k in 0..7 {
        add(&d, s + k * DAY + HOUR, Some("b"), "ok", None);
    }
    add(&d, s + 6 * DAY + 2 * HOUR, Some("b"), "ok", None);
    add(&d, s + 6 * DAY + 3 * HOUR, Some("b"), "skipped_precheck", None); // 決策 D1:不算
    let b = &ledger::daily_usage(&d, NOW).unwrap()[0];
    assert!(b.days.iter().all(|x| !x.has_cost && x.cost == 0.0));
    let reqs: Vec<i64> = b.days.iter().map(|x| x.requests).collect();
    assert_eq!(reqs, [1, 1, 1, 1, 1, 1, 2]);
}

#[test]
fn members_sorted_by_id_and_rows_without_member_ignored() {
    let d = fresh("sorted");
    let s = start(&d);
    add(&d, s + HOUR, Some("zeta"), "ok", None);
    add(&d, s + HOUR, Some("alpha"), "ok", None);
    add(&d, s + HOUR, None, "ok", Some(1.0));
    let ids: Vec<String> = ledger::daily_usage(&d, NOW).unwrap().into_iter().map(|u| u.deployment_id).collect();
    assert_eq!(ids, ["alpha", "zeta"], "已刪除的成員也回傳(由畫面決定是否顯示),沒有成員的列不回傳");
}

#[test]
fn summary_windows_kinds_and_spend() {
    let d = fresh("summary");
    member(&d, "sub", "cli");
    member(&d, "api1", "api");
    member(&d, "api2", "api");
    member(&d, "loc", "local");
    // 近 24 小時(含邊界 now − 24h)
    add(&d, NOW - DAY, Some("sub"), "ok", Some(5.0));
    add(&d, NOW - HOUR, Some("api1"), "ok", Some(0.25));
    add(&d, NOW - HOUR, Some("api2"), "error", Some(0.5));
    add(&d, NOW - HOUR, Some("api2"), "skipped_precheck", None);
    add(&d, NOW - HOUR, Some("loc"), "ok", None);
    add(&d, NOW - HOUR, Some("gone"), "ok", Some(100.0)); // 已刪除的成員:不算
    // 前 24 小時(now − 48h 含、now − 24h 不含)
    add(&d, NOW - DAY - 1, Some("api1"), "ok", Some(0.125));
    add(&d, NOW - 2 * DAY, Some("loc"), "ok", None);
    add(&d, NOW - 2 * DAY - 1, Some("loc"), "ok", None); // 更早:不算
    let sm = ledger::summary(&d, NOW).unwrap();
    assert_eq!(sm.requests_24h, 4);
    assert_eq!(sm.requests_prev_24h, 2);
    assert_eq!(sm.overflow_api, 2);
    assert_eq!(sm.overflow_local, 1);

    // 花費:本機今日 0 時起、本機本月 1 日 0 時起,只算現存 api 成員,不分結果
    let today: i64 = d
        .query_row("SELECT CAST(strftime('%s', ?1, 'localtime', 'start of day', 'utc') AS INTEGER)", [ledger::utc(NOW)], |r| r.get(0))
        .unwrap();
    let month: i64 = d
        .query_row("SELECT CAST(strftime('%s', ?1, 'localtime', 'start of month', 'utc') AS INTEGER)", [ledger::utc(NOW)], |r| r.get(0))
        .unwrap();
    let want_today: f64 = [(NOW - HOUR, 0.75), (NOW - DAY - 1, 0.125)].iter().filter(|(t, _)| *t >= today).map(|(_, c)| c).sum();
    let want_month: f64 = [(NOW - HOUR, 0.75), (NOW - DAY - 1, 0.125)].iter().filter(|(t, _)| *t >= month).map(|(_, c)| c).sum();
    assert_eq!(sm.api_spend_today, want_today);
    assert_eq!(sm.api_spend_month, want_month);
    add(&d, month - 1, Some("api1"), "ok", Some(7.0)); // 上個月:不算
    add(&d, NOW - HOUR, Some("sub"), "ok", Some(3.0)); // cli:不算
    let sm2 = ledger::summary(&d, NOW).unwrap();
    assert_eq!(sm2.api_spend_month, want_month);
    assert_eq!(sm2.api_spend_today, want_today);
}

#[test]
fn requests_24h_equals_sum_of_quota_rows() {
    let d = fresh("quota-sum");
    member(&d, "a", "api");
    member(&d, "b", "cli");
    add(&d, NOW - HOUR, Some("a"), "ok", Some(1.0));
    add(&d, NOW - 2 * HOUR, Some("b"), "rate_limited", None);
    add(&d, NOW - 3 * HOUR, Some("b"), "skipped_precheck", None);
    add(&d, NOW - HOUR, Some("gone"), "ok", None);
    let now = OffsetDateTime::from_unix_timestamp(NOW).unwrap();
    let total: i64 = quota::member_quota_rows(&d, now).unwrap().iter().map(|r| r.requests_24h).sum();
    assert_eq!(ledger::summary(&d, NOW).unwrap().requests_24h, total);
}

#[test]
fn clear_cooldowns_removes_only_listed_members() {
    let d = fresh("clear");
    member(&d, "a", "api");
    member(&d, "b", "api");
    member(&d, "c", "cli");
    d.execute("INSERT INTO budgets (deployment_id, type, limit_amount, window) VALUES ('a', 'usd', 10.0, 'monthly')", [])
        .unwrap();
    for id in ["a", "b", "c"] {
        d.execute("INSERT INTO cooldowns VALUES (?1, '2026-12-07T13:00:00Z', 'quota_exhausted')", [id]).unwrap();
    }
    add(&d, NOW - HOUR, Some("a"), "quota_exhausted", None);

    assert_eq!(members::clear_cooldowns(&d, &["a", "c", "nobody"]).unwrap(), 2);
    assert_eq!(members::clear_cooldowns(&d, &[]).unwrap(), 0);
    assert_eq!(members::clear_cooldowns(&d, &["nobody"]).unwrap(), 0);

    let now = OffsetDateTime::from_unix_timestamp(NOW).unwrap();
    let rows = quota::member_quota_rows(&d, now).unwrap();
    let cooling: Vec<(&str, bool)> = rows.iter().map(|r| (r.id.as_str(), r.cooling())).collect();
    assert_eq!(cooling, [("a", false), ("b", true), ("c", false)]);
    let budgets: i64 = d.query_row("SELECT COUNT(*) FROM budgets", [], |r| r.get(0)).unwrap();
    let ledger_rows: i64 = d.query_row("SELECT COUNT(*) FROM usage_ledger", [], |r| r.get(0)).unwrap();
    assert_eq!((budgets, ledger_rows), (1, 1), "額度設定與帳本不變");
}

/// T3 L2:Python 版建立的資料庫(`tests/parity/test_cross_overview.py` 呼叫;單獨執行時缺環境變數會失敗)。
/// 比對 `daily_usage`、`summary` 與預期值後,清除成員 a 的冷卻,由 Python 版重新啟動後確認。
#[test]
#[ignore = "由 tests/parity/test_cross_overview.py 呼叫"]
fn cross_reads_python_overview() {
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("缺環境變數 {k}"));
    let conn = db::open(std::path::Path::new(&var("SPILLWAY_CROSS_DB"))).unwrap();
    let now = unix(&var("SPILLWAY_CROSS_NOW"));
    let want: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(var("SPILLWAY_CROSS_EXPECT")).unwrap()).unwrap();
    let close = |a: f64, b: f64| (a - b).abs() <= 1e-9 * b.abs().max(1.0); // 兩側的 SQLite 版本不同,SUM 的最後一位可能不同

    let got = ledger::daily_usage(&conn, now).unwrap();
    let wd = want["daily"].as_array().unwrap();
    assert_eq!(got.iter().map(|u| u.deployment_id.as_str()).collect::<Vec<_>>(),
               wd.iter().map(|w| w["id"].as_str().unwrap()).collect::<Vec<_>>());
    for (u, w) in got.iter().zip(wd) {
        let days = w["days"].as_array().unwrap();
        assert_eq!(u.days.len(), days.len());
        for (d, w) in u.days.iter().zip(days) {
            let at = format!("{} {}", u.deployment_id, d.date);
            assert_eq!(d.date, w["date"].as_str().unwrap(), "{at}");
            assert_eq!(d.requests, w["requests"].as_i64().unwrap(), "{at} requests");
            assert!(close(d.cost, w["cost"].as_f64().unwrap()), "{at} cost {} != {}", d.cost, w["cost"]);
            assert_eq!(d.has_cost, w["has_cost"].as_bool().unwrap(), "{at} has_cost");
            assert_eq!(d.cooled, w["cooled"].as_bool().unwrap(), "{at} cooled");
        }
    }

    let s = ledger::summary(&conn, now).unwrap();
    let ws = &want["summary"];
    let int = |k: &str| ws[k].as_i64().unwrap();
    assert_eq!(
        (s.requests_24h, s.requests_prev_24h, s.overflow_api, s.overflow_local),
        (int("requests_24h"), int("requests_prev_24h"), int("overflow_api"), int("overflow_local"))
    );
    assert!(close(s.api_spend_today, ws["api_spend_today"].as_f64().unwrap()), "today {}", s.api_spend_today);
    assert!(close(s.api_spend_month, ws["api_spend_month"].as_f64().unwrap()), "month {}", s.api_spend_month);

    members::clear_cooldowns(&conn, &["a"]).unwrap();
}
