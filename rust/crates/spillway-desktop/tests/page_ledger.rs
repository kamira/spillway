//! CHG-20261207-04 T4、T5、T7:帳本分頁(D-5)。暫存資料目錄與固定的現在時間,不碰真實資料。

use spillway_core::store::ledger::Period;
use spillway_desktop::pages::ledger::{self as page, LedgerNav};

// ---------------------------------------------------------------- T4:跨頁篩選格式

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

/// 契約:這些字串由其他頁(D-1、D-8)產生或寫死,改動等於破壞契約。
#[test]
fn nav_json_is_a_fixed_contract() {
    let none = LedgerNav::default;
    let cases = [
        ("{}", none()),
        (r#"{"ledger_id":1042}"#, LedgerNav::row(1042)),
        (r#"{"deployment":"A","period":"7d"}"#, LedgerNav { deployment: s("A"), period: Some(Period::Last7Days), ..none() }),
        (r#"{"period":"24h"}"#, LedgerNav { period: Some(Period::Last24Hours), ..none() }),
        (r#"{"route":"說明 \"q\""}"#, LedgerNav { route: s("說明 \"q\""), ..none() }),
        (r#"{"status":"quota_exhausted"}"#, LedgerNav { status: s("quota_exhausted"), ..none() }),
        (
            r#"{"from":"2026-12-01T00:00:00Z","min_depth":1,"to":"2026-12-02T00:00:00Z"}"#,
            LedgerNav { from: s("2026-12-01T00:00:00Z"), to: s("2026-12-02T00:00:00Z"), min_depth: Some(1), ..none() },
        ),
    ];
    for (json, nav) in cases {
        assert_eq!(nav.to_json(), json);
        assert_eq!(LedgerNav::parse(json), Some(nav), "{json}");
    }
}

#[test]
fn nav_rejects_anything_it_does_not_fully_understand() {
    for bad in [
        "", "x", "null", "[]", "1042", r#""ledger_id""#,
        r#"{"id":1}"#, r#"{"deployment":"A","unknown":1}"#,
        r#"{"ledger_id":0}"#, r#"{"ledger_id":-1}"#, r#"{"ledger_id":1.5}"#, r#"{"ledger_id":"1"}"#, r#"{"ledger_id":9223372036854775808}"#,
        r#"{"ledger_id":1,"status":"ok"}"#,
        r#"{"deployment":1}"#, r#"{"deployment":null}"#, r#"{"route":[]}"#,
        r#"{"status":"quota"}"#, r#"{"status":""}"#,
        r#"{"period":"30d"}"#, r#"{"period":"7d","from":"2026-12-01T00:00:00Z"}"#, r#"{"period":"24h","to":"2026-12-01T00:00:00Z"}"#,
        r#"{"from":"2026-12-01"}"#, r#"{"to":"2026-12-01T00:00:00+08:00"}"#,
        r#"{"min_depth":-1}"#, r#"{"min_depth":101}"#, r#"{"min_depth":"1"}"#,
    ] {
        assert_eq!(LedgerNav::parse(bad), None, "{bad}");
    }
}

// ---------------------------------------------------------------- T4:顯示格式

#[test]
fn time_shows_only_what_differs_from_now() {
    let now = "2026-12-07 20:00:00";
    assert_eq!(page::short_time("2026-12-07 12:41:08", now), "12:41:08");
    assert_eq!(page::short_time("2026-12-06 23:59:59", now), "12-06 23:59:59");
    assert_eq!(page::short_time("2025-12-07 12:41:08", now), "2025-12-07 12:41:08");
    assert_eq!(page::short_time("壞資料", now), "壞資料");
}

#[test]
fn numbers_are_grouped_and_missing_values_are_dashes() {
    for (n, want) in [(0, "0"), (999, "999"), (1204, "1,204"), (1_234_567, "1,234,567"), (-1204, "-1,204")] {
        assert_eq!(page::int(Some(n)), want);
    }
    assert_eq!(page::int(None), "—");
    assert_eq!(page::cost(Some(0.009)), "$0.0090");
    assert_eq!(page::cost(Some(1234.5)), "$1234.5000");
    assert_eq!(page::cost(None), "—");
    assert_eq!(page::seconds(Some(2149), "s"), "2.1 s");
    assert_eq!(page::seconds(Some(40), "秒"), "0.0 秒");
    assert_eq!(page::seconds(None, "s"), "—");
}

#[test]
fn page_range_text() {
    assert_eq!(page::range_text(214, 1), "共 214 筆,第 1–50 筆");
    assert_eq!(page::range_text(214, 5), "共 214 筆,第 201–214 筆");
    assert_eq!(page::range_text(0, 1), "共 0 筆");
    assert_eq!(page::range_text(12_345, 2), "共 12,345 筆,第 51–100 筆");
}

/// 頁碼夾擠(T5 L1):沒有資料時仍是第 1 頁,超過最後一頁時取最後一頁。
#[test]
fn page_number_is_clamped() {
    for (total, page_no, want) in [(0, 1, 1), (0, 9, 1), (50, 2, 1), (51, 2, 2), (120, 9, 3), (120, 0, 1), (120, -5, 1)] {
        assert_eq!(page::clamp_page(total, page_no), want, "{total} {page_no}");
    }
}
