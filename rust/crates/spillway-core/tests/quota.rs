//! CHG-20261207-07 T1 L1/L2:`quota`(期間邊界、剩餘與比例、冷卻、近期活動、查詢數)。暫存目錄,不碰真實資料目錄。

use spillway_core::db;
use spillway_core::quota::{MemberQuota, Window, member_quota_rows, next_reset, period_start};
use spillway_core::rusqlite::Connection;
use spillway_core::time::OffsetDateTime;
use spillway_core::time::format_description::well_known::Rfc3339;

fn t(s: &str) -> OffsetDateTime {
    OffsetDateTime::parse(s, &Rfc3339).unwrap()
}

fn fresh(tag: &str) -> (std::path::PathBuf, Connection) {
    let d = std::env::temp_dir().join(format!("spillway-quota-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let conn = db::open(&d.join(db::DB_FILENAME)).unwrap();
    (d, conn)
}

fn member(c: &Connection, id: &str) {
    c.execute("INSERT INTO deployments (id, model_name, kind, provider, model) VALUES (?1, 'm', 'api', 'p', 'x')", [id]).unwrap();
}

fn budget(c: &Connection, id: &str, ty: &str, limit: Option<f64>, window: &str, anchor: Option<i64>) {
    c.execute("INSERT INTO budgets (deployment_id, type, limit_amount, window, reset_anchor) VALUES (?1, ?2, ?3, ?4, ?5)",
        (id, ty, limit, window, anchor)).unwrap();
}

fn spend(c: &Connection, id: &str, ts: &str, cost: Option<f64>, status: &str) {
    c.execute("INSERT INTO usage_ledger (ts, deployment_id, cost_usd, status) VALUES (?1, ?2, ?3, ?4)", (ts, id, cost, status)).unwrap();
}

fn one(c: &Connection, id: &str, now: &str) -> MemberQuota {
    member_quota_rows(c, t(now)).unwrap().into_iter().find(|m| m.id == id).unwrap()
}

#[test]
fn period_boundaries() {
    // (window, 重置日, 現在, 起點, 下一個重置點)
    for (w, a, now, start, reset) in [
        (Window::Daily, None, "2026-12-31T23:59:59Z", "2026-12-31T00:00:00Z", "2027-01-01T00:00:00Z"),
        (Window::Weekly, None, "2026-12-07T00:00:00Z", "2026-12-07T00:00:00Z", "2026-12-14T00:00:00Z"), // 週一
        (Window::Weekly, None, "2026-12-06T23:59:59Z", "2026-11-30T00:00:00Z", "2026-12-07T00:00:00Z"), // 週日
        (Window::Monthly, None, "2026-12-01T00:00:00Z", "2026-12-01T00:00:00Z", "2027-01-01T00:00:00Z"),
        (Window::Monthly, Some(0), "2026-12-07T00:00:00Z", "2026-12-01T00:00:00Z", "2027-01-01T00:00:00Z"),
        (Window::Monthly, Some(15), "2026-12-14T23:59:59Z", "2026-11-15T00:00:00Z", "2026-12-15T00:00:00Z"),
        (Window::Monthly, Some(15), "2026-12-15T00:00:00Z", "2026-12-15T00:00:00Z", "2027-01-15T00:00:00Z"),
        (Window::Monthly, Some(10), "2027-01-05T00:00:00Z", "2026-12-10T00:00:00Z", "2027-01-10T00:00:00Z"), // 跨年
        (Window::Monthly, Some(31), "2026-03-01T00:00:00Z", "2026-02-28T00:00:00Z", "2026-03-31T00:00:00Z"), // 夾到月底
        // 非 UTC 的輸入先換成 UTC
        (Window::Daily, None, "2026-12-08T07:00:00+08:00", "2026-12-07T00:00:00Z", "2026-12-08T00:00:00Z"),
    ] {
        assert_eq!(period_start(w, a, t(now)), Some(t(start)), "{w:?} {a:?} {now}");
        assert_eq!(next_reset(w, a, t(now)), t(reset), "{w:?} {a:?} {now}");
    }
    assert_eq!(period_start(Window::None, None, t("2026-12-07T00:00:00Z")), None);
    assert_eq!(next_reset(Window::None, None, t("2026-12-07T00:00:00Z")), t("2026-12-07T01:00:00Z"));
}

#[test]
fn remaining_ratio_and_unlimited() {
    let (d, c) = fresh("remaining");
    let now = "2026-12-07T12:00:00Z";
    assert!(member_quota_rows(&c, t(now)).unwrap().is_empty());
    for id in ["capped", "over", "zero", "nolimit", "typenone", "nobudget", "v1row", "total"] {
        member(&c, id);
        spend(&c, id, "2026-12-01T00:00:00Z", Some(4.0), "ok"); // 期間起點:計入
        spend(&c, id, "2026-11-30T23:59:59Z", Some(100.0), "ok"); // 上一期:不計
        spend(&c, id, "2027-01-01T00:00:00Z", Some(100.0), "ok"); // 下一期起點:不計
        spend(&c, id, "2026-12-02T00:00:00Z", None, "ok"); // 未計價:不計
        spend(&c, id, "2026-12-02T00:00:00Z", Some(1.0), "error"); // 不分狀態
    }
    budget(&c, "capped", "usd", Some(20.0), "monthly", None);
    budget(&c, "over", "credit_pool", Some(2.0), "monthly", Some(1));
    budget(&c, "zero", "usd", Some(0.0), "monthly", None);
    budget(&c, "nolimit", "usd", None, "monthly", None);
    budget(&c, "typenone", "none", Some(9.0), "monthly", None);
    budget(&c, "v1row", "none", None, "none", None);
    budget(&c, "total", "usd", Some(300.0), "none", None);
    spend(&c, "deleted", "2026-12-02T00:00:00Z", Some(50.0), "ok"); // 孤兒列

    let g = |id: &str| one(&c, id, now);
    let sum = |m: &MemberQuota| (m.period_spend, m.remaining, m.ratio, m.unlimited);
    assert_eq!(sum(&g("capped")), (5.0, Some(15.0), 0.75, false));
    assert_eq!(sum(&g("over")), (5.0, Some(-3.0), 0.0, false));
    assert_eq!(sum(&g("zero")), (5.0, Some(-5.0), 0.0, false));
    for id in ["nolimit", "typenone", "nobudget", "v1row"] {
        assert_eq!(sum(&g(id)), (5.0, None, 1.0, true), "{id}");
    }
    assert_eq!((g("nolimit").budget_type.as_deref(), g("nolimit").window), (Some("usd"), Some(Window::Monthly)));
    for id in ["nobudget", "v1row"] {
        let m = g(id);
        assert_eq!((m.budget_type, m.window, m.limit_amount), (None, None, None), "{id}");
        assert_eq!(m.period_start, Some(t("2026-12-01T00:00:00Z")), "{id} 以日曆月計");
    }
    let total = g("total");
    assert_eq!((total.period_start, total.next_reset, total.period_spend, total.remaining), (None, None, 205.0, Some(95.0)));
    let ids: Vec<String> = member_quota_rows(&c, t(now)).unwrap().into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["capped", "nobudget", "nolimit", "over", "total", "typenone", "v1row", "zero"]);
    drop(c);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn cooldown_expires_exactly_at_its_time() {
    let (d, c) = fresh("cooling");
    member(&c, "a");
    c.execute("INSERT INTO cooldowns VALUES ('a', '2026-12-07T12:00:00Z', 'rate_limited')", []).unwrap();
    let m = one(&c, "a", "2026-12-07T11:59:59.9Z");
    assert!(m.cooling());
    assert_eq!((m.cooling_until, m.cooling_reason.as_deref()), (Some(t("2026-12-07T12:00:00Z")), Some("rate_limited")));
    let m = one(&c, "a", "2026-12-07T12:00:00Z");
    assert_eq!((m.cooling(), m.cooling_until, m.cooling_reason), (false, None, None));
    drop(c);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn recent_activity_and_days_left() {
    let (d, c) = fresh("recent");
    member(&c, "a");
    budget(&c, "a", "usd", Some(30.0), "monthly", None);
    let now = "2026-12-20T12:00:00Z";
    spend(&c, "a", "2026-12-19T12:00:00Z", Some(7.0), "ok"); // 剛好 24 小時前:計入
    spend(&c, "a", "2026-12-19T11:59:59Z", Some(7.0), "ok");
    spend(&c, "a", "2026-12-20T00:00:00Z", None, "skipped_precheck"); // 沒有送出:不計請求數
    spend(&c, "a", "2026-12-13T11:59:59Z", Some(2.0), "ok"); // 超過 7 天:不計日均
    let m = one(&c, "a", now);
    assert_eq!((m.requests_24h, m.daily_spend_7d, m.remaining, m.est_days_left), (1, 2.0, Some(14.0), Some(7.0)));
    drop(c);
    std::fs::remove_dir_all(&d).ok();
}

/// 數 SQLite 實際執行的敘述數(rusqlite 未開 trace 功能,直接用它再匯出的 C 介面)。
fn statements(c: &Connection, f: impl FnOnce()) -> usize {
    use spillway_core::rusqlite::ffi;
    use std::ffi::{c_int, c_uint, c_void};
    use std::sync::atomic::{AtomicUsize, Ordering};
    unsafe extern "C" fn on_stmt(_: c_uint, ctx: *mut c_void, _: *mut c_void, _: *mut c_void) -> c_int {
        // SAFETY: ctx 是下方的 AtomicUsize,在取消登記之前一直有效
        unsafe { &*ctx.cast::<AtomicUsize>() }.fetch_add(1, Ordering::SeqCst);
        0
    }
    let n = AtomicUsize::new(0);
    // SAFETY: 連線在整段期間開著;離開前取消登記
    unsafe { ffi::sqlite3_trace_v2(c.handle(), ffi::SQLITE_TRACE_STMT as c_uint, Some(on_stmt), (&raw const n).cast_mut().cast()) };
    f();
    unsafe { ffi::sqlite3_trace_v2(c.handle(), 0, None, std::ptr::null_mut()) };
    n.load(Ordering::SeqCst)
}

#[test]
fn query_count_does_not_grow_with_members() {
    let (d, c) = fresh("count");
    let run = |c: &Connection| statements(c, || drop(member_quota_rows(c, t("2026-12-07T12:00:00Z")).unwrap()));
    member(&c, "a");
    assert_eq!(run(&c), 3, "成員、一種期間、近期活動各一次");
    for i in 0..50 {
        member(&c, &format!("m{i}"));
    }
    assert_eq!(run(&c), 3);
    budget(&c, "m1", "usd", Some(1.0), "daily", None);
    budget(&c, "m2", "usd", Some(1.0), "daily", None);
    assert_eq!(run(&c), 4, "多一種期間多一次");
    drop(c);
    std::fs::remove_dir_all(&d).ok();
}

/// T1 L2:讀 Python 版的資料庫(由 `tests/parity/test_cross_quota.py` 驅動)。`SPILLWAY_CROSS_NOW` 為凍結的時間,
/// `SPILLWAY_CROSS_EXPECT` 每行一個成員,欄位以 TAB 分隔、順序同下方 `line`;null 寫成空字串。
#[test]
#[ignore = "由 tests/parity/test_cross_quota.py 以環境變數驅動"]
fn cross_matches_python_dashboard() {
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("缺環境變數 {k}"));
    let conn = db::open(std::path::Path::new(&var("SPILLWAY_CROSS_DB"))).unwrap();
    let rows = member_quota_rows(&conn, t(&var("SPILLWAY_CROSS_NOW"))).unwrap();
    let expect = std::fs::read_to_string(var("SPILLWAY_CROSS_EXPECT")).unwrap();
    let want: Vec<Vec<&str>> = expect.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(rows.len(), want.len());
    let time = |v: Option<OffsetDateTime>| v.map(|v| v.format(&Rfc3339).unwrap()).unwrap_or_default();
    for (m, w) in rows.iter().zip(&want) {
        let text = [
            m.id.clone(), m.model_name.clone(), m.kind.clone(), m.provider.clone(), m.enabled.to_string(),
            m.budget_type.clone().unwrap_or_default(), m.window.map(Window::as_str).unwrap_or_default().into(),
            time(m.period_start), time(m.next_reset), m.unlimited.to_string(), m.cooling().to_string(),
            time(m.cooling_until), m.cooling_reason.clone().unwrap_or_default(), m.requests_24h.to_string(),
        ];
        assert_eq!(text.as_slice(), &w[..14], "{}", m.id);
        let nums = [m.limit_amount, Some(m.period_spend), m.remaining, Some(m.ratio), m.est_days_left, Some(m.daily_spend_7d)];
        assert_eq!(w.len(), 14 + nums.len());
        for (i, (got, want)) in nums.iter().zip(&w[14..]).enumerate() {
            let want: Option<f64> = if want.is_empty() { None } else { Some(want.parse().unwrap()) };
            // 兩側的 SQLite 版本不同,SUM 的最後一位可能不同
            let same = match (got, want) {
                (Some(a), Some(b)) => (a - b).abs() <= 1e-9 * b.abs().max(1.0),
                (a, b) => a.is_none() && b.is_none(),
            };
            assert!(same, "{} 數值欄 {i}:{got:?} != {want:?}", m.id);
        }
    }
}
