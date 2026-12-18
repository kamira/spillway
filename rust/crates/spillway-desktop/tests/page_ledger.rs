//! CHG-20261207-04 T4、T5、T7:帳本分頁(D-5)。暫存資料目錄與固定的現在時間,不碰真實資料。

#[path = "page_ledger/harness.rs"]
mod harness;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use harness::*;
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::{Key, PointerEventButton};
use slint::{ComponentHandle, LogicalSize};
use spillway_core::store::ledger::{self, LedgerFilter, Period};
use spillway_desktop::MainWindow;
use spillway_desktop::data::Domain;
use spillway_desktop::pages::ledger::{self as page, LedgerNav, SaveDialog};
use spillway_desktop::settings::SettingsFile;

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
    assert_eq!(page::range_text(214, 1, 50), "共 214 筆,第 1–50 筆");
    assert_eq!(page::range_text(214, 5, 14), "共 214 筆,第 201–214 筆");
    assert_eq!(page::range_text(0, 1, 0), "共 0 筆");
    assert_eq!(page::range_text(12_345, 21, 50), "共 12,345 筆,第 1,001–1,050 筆");
}

/// 頁碼夾擠(T5 L1):沒有資料時仍是第 1 頁,超過最後一頁時取最後一頁。
#[test]
fn page_number_is_clamped() {
    for (total, page_no, want) in [(0, 1, 1), (0, 9, 1), (50, 2, 1), (51, 2, 2), (120, 9, 3), (120, 0, 1), (120, -5, 1)] {
        assert_eq!(page::clamp_page(total, page_no), want, "{total} {page_no}");
    }
}

// ---------------------------------------------------------------- T5:畫面

/// Scenario: 篩選條件同時套用到清單、筆數與匯出
#[test]
fn filters_apply_to_list_count_and_export() {
    let d = out_dir("filters");
    let target = d.join("帳本.csv");
    std::fs::write(&target, "會被覆寫").unwrap(); // 覆寫由對話框確認過
    let (f, _) = dialog(Ok(Some(target.clone())));
    let a = App::start_with("filters", f, |c| {
        member(c, "alpha");
        member(c, "beta");
        for (i, st) in ["ok", "error", "quota_exhausted", "rate_limited", "skipped_precheck"].into_iter().enumerate() {
            let i = i as i64;
            add(c, 10 + i, NOW - 100 - i, "r1", Some("alpha"), st);
            add(c, 20 + i, NOW - 200 - i, "r2", Some("alpha"), st);
            add(c, 30 + i, NOW - 300 - i, "r1", Some("beta"), st);
        }
        add(c, 40, NOW - 30 * HOUR, "r1", Some("alpha"), "error");
        add(c, 41, NOW - 30 * 24 * HOUR, "r1", Some("alpha"), "error");
        c.execute_batch("INSERT INTO routes (name, target, mode) VALUES ('r1', '{}', 'chat'), ('r2', '{}', 'chat')").unwrap();
        c.execute("UPDATE usage_ledger SET fallback_depth = 1 WHERE id = 40", []).unwrap();
    });
    assert_eq!(a.picked(), ["全部", "全部", "全部", "近 24 小時"]);
    assert!(a.has("共 15 筆,第 1–15 筆"));
    a.pick("成員", "alpha");
    assert!(a.has("共 10 筆,第 1–10 筆"));
    a.pick("Route", "r1");
    assert!(a.has("共 5 筆,第 1–5 筆"));
    a.pick("結果", "error");
    let today = a.rows();
    assert_eq!(today.len(), 1, "{today:?}");
    assert!(today[0].ends_with(" r1 alpha error"));
    a.pick("期間", "近 7 天");
    assert!(a.has("共 2 筆,第 1–2 筆"));
    assert_eq!(a.rows()[0], today[0], "由新到舊");
    a.pick("期間", "全部時間");
    assert!(a.has("共 3 筆,第 1–3 筆"));
    a.by(AccessibleRole::Checkbox, "只看 fallback").mock_single_click(PointerEventButton::Left);
    a.settle();
    assert!(a.has("共 1 筆,第 1–1 筆"));
    a.by(AccessibleRole::Checkbox, "只看 fallback").mock_single_click(PointerEventButton::Left);
    a.settle();
    assert!(a.has("共 3 筆,第 1–3 筆"));
    a.click("匯出 CSV");
    assert_eq!(a.api().get_notice(), format!("已匯出 3 筆:{}", target.display()).as_str());
    let csv = std::fs::read_to_string(&target).unwrap();
    let ids: Vec<&str> = csv.lines().skip(1).map(|l| l.split(',').next().unwrap()).collect();
    assert_eq!(ids, ["11", "40", "41"], "與清單相同");
    let filter = LedgerFilter { deployment: s("alpha"), route: s("r1"), status: s("error"), ..LedgerFilter::default() };
    let mut want = Vec::new();
    ledger::write_csv(&a.conn, &filter, &mut want).unwrap();
    assert_eq!((csv.into_bytes(), files(&d)), (want, vec!["帳本.csv".to_owned()]));
    std::fs::remove_dir_all(&d).ok();
    a.pick("結果", "skipped_precheck");
    a.pick("期間", "近 24 小時");
    a.pick("成員", "beta");
    assert_eq!(a.rows().len(), 1);
    a.pick("Route", "r2");
    assert!(a.has("共 0 筆") && a.has("沒有符合條件的紀錄"));
}

/// Scenario: 分頁每頁 50 筆
#[test]
fn fifty_rows_per_page() {
    let a = App::start("pages", |c| many(c, 120));
    assert!(a.has("共 120 筆,第 1–50 筆"));
    assert_eq!(a.names()[0], "r120");
    assert_eq!(a.by(AccessibleRole::Button, "上一頁").accessible_enabled(), Some(false));
    a.click("下一頁");
    a.click("下一頁");
    assert!(a.has("共 120 筆,第 101–120 筆"));
    assert_eq!((a.names().len(), a.names()[19].as_str()), (20, "r1"));
    assert_eq!(a.by(AccessibleRole::Button, "下一頁").accessible_enabled(), Some(false));
    a.click("上一頁");
    assert!(a.has("共 120 筆,第 51–100 筆"));
}

/// Scenario: 選取一列顯示請求與回應原文
#[test]
fn selecting_a_row_shows_raw_text_and_copies_it() {
    let (req, resp) = ("[{\"role\":\"user\",\"content\":\"<b>粗</b>\\n\"}]\n第二行 🎉", "# 標題\n\n**不是**粗體\t&amp;");
    let a = App::start("raw", |c| {
        many(c, 3);
        payload(c, 2, req, Some(resp));
        c.execute(
            "UPDATE usage_ledger SET effort = 'high', est_tokens_in = 1180, est_tokens_out_p90 = 900, est_cost_usd_p90 = 0.015,
             fallback_depth = 1, error = '上游 <500>' WHERE id = 2",
            [],
        )
        .unwrap();
    });
    assert!(a.has("選取一列以顯示請求與回應") && a.has("context 保存 7 天"));
    assert_eq!(a.by(AccessibleRole::Button, "相關日誌").accessible_enabled(), Some(false));
    a.select("r2");
    assert_eq!(a.selected().as_deref(), Some("r2"));
    assert_eq!((a.text("請求").as_str(), a.text("回應").as_str()), (req, resp));
    assert!(a.has("Context · #2 · r2 → —") && a.has("已遮罩") && a.has("已截斷"));
    assert!(a.has("effort high · 預估 1,180 / 900 token、$0.0150 · fallback 1"));
    assert!(a.has("錯誤:上游 <500>"));
    let target = PasteTarget::new().unwrap();
    for (label, want) in [("複製請求", req), ("複製回應", resp)] {
        a.click(label);
        target.set_text("".into());
        target.invoke_paste();
        assert_eq!(target.get_text(), want, "{label}");
    }
}

/// Scenario: 已過保存期限的內容不顯示
#[test]
fn expired_content_is_not_shown() {
    let a = App::start("expired", |c| {
        add(c, 1, NOW - 8 * 24 * HOUR, "old", None, "ok");
        payload(c, 1, "SECRET-REQ", Some("SECRET-RESP"));
    });
    a.navigate("{}");
    a.select("old");
    assert!(a.has("已過保存期限"));
    assert!(!a.has("請求") && !a.has("已遮罩"));
    assert_eq!((a.api().get_request().as_str(), a.api().get_response().as_str()), ("", ""));
}

/// Scenario: 沒有記錄內容的嘗試
#[test]
fn attempt_without_recorded_content() {
    let a = App::start("never", |c| many(c, 2));
    a.select("r1");
    assert!(a.has("此次未記錄內容") && a.has("effort — · 預估 — · fallback 0"));
}

/// Scenario: 其他頁帶成員與期間切到帳本
#[test]
fn navigate_with_member_and_period() {
    let a = App::start("nav", |c| {
        member(c, "alpha");
        add(c, 1, NOW - HOUR, "new", Some("alpha"), "ok");
        add(c, 2, NOW - 5 * 24 * HOUR, "week", Some("alpha"), "error");
        add(c, 3, NOW - 9 * 24 * HOUR, "old", Some("alpha"), "ok");
        add(c, 4, NOW - HOUR, "other", Some("beta"), "ok");
    });
    a.pick("結果", "error");
    a.pick("結果", "全部");
    a.select("new");
    a.navigate(r#"{"deployment":"alpha","period":"7d"}"#);
    assert_eq!(a.selected(), None, "帶條件切入時清除選取");
    assert_eq!(a.picked(), ["alpha", "全部", "全部", "近 7 天"]);
    assert_eq!(a.names(), ["new", "week"]);
    // 已刪除的成員、自訂期間
    a.navigate(&LedgerNav { deployment: s("beta"), from: Some(utc(NOW - 2 * HOUR)), ..LedgerNav::default() }.to_json());
    assert_eq!(a.picked(), ["beta(已刪除)", "全部", "全部", "自訂期間"]);
    assert_eq!(a.names(), ["other"]);
    assert!(a.rows()[0].contains("beta(已刪除)"));
    // 空字串:保留目前的篩選
    a.navigate("");
    assert_eq!(a.names(), ["other"]);
    // 離開自訂期間後,選單不再有這一項
    a.pick("期間", "近 7 天");
    assert_eq!(slint::Model::row_count(&a.api().get_periods()), 3);
}

/// Scenario: 其他頁帶帳本列 id 切到帳本
#[test]
fn navigate_to_a_row_on_another_page() {
    let a = App::start("goto", |c| {
        many(c, 120);
        payload(c, 7, "req7", None);
    });
    a.pick("結果", "error");
    a.navigate(r#"{"ledger_id":7}"#);
    assert_eq!(a.picked(), ["全部", "全部", "全部", "全部時間"]);
    assert!(a.has("共 120 筆,第 101–120 筆"));
    assert_eq!(a.selected().as_deref(), Some("r7"));
    assert_eq!(a.text("請求"), "req7");
    // 該列在捲動範圍內看得到
    let table = ElementHandle::find_by_accessible_label(&a.ui, "帳本紀錄").next().unwrap();
    let (row, top) = (a.row("r7").absolute_position().y, table.absolute_position().y);
    assert!(row >= top + 32.0 && row + 30.0 <= top + table.size().height + 1.0, "列 {row},表格 {top}+{}", table.size().height);
    a.navigate(r#"{"ledger_id":999}"#);
    assert!(a.has("找不到帳本列 #999"));
    assert_eq!(a.selected(), None);
    assert!(a.has("共 120 筆,第 1–50 筆"));
}

/// 由其他頁跳到某一頁的最後一列:表格剛顯示、版面還沒定時也要捲到該列(ACC-20261207-04 F18)
#[test]
fn navigate_from_another_page_to_the_last_row_of_a_page() {
    let a = App::start("goto-edge", |c| many(c, 120));
    a.ui.invoke_navigate(0, "".into());
    a.settle();
    a.navigate(r#"{"ledger_id":1}"#);
    // 測試後端只在讀取幾何時排版;先讀一次表格大小代替真實視窗的重畫,
    // 再讓延後執行的 changed(表格高度定了之後重捲)跑完
    let table = ElementHandle::find_by_accessible_label(&a.ui, "帳本紀錄").next().unwrap();
    let _ = table.size();
    a.settle();
    assert!(a.has("共 120 筆,第 101–120 筆"));
    let rows = a.items();
    let shown: Vec<_> = rows.iter().filter_map(|e| e.accessible_item_index()).collect();
    let row = rows.iter().find(|e| e.accessible_item_selected() == Some(true)).unwrap_or_else(|| panic!("選取的列不在可視範圍內,看得到 {shown:?}"));
    let (y, top) = (row.absolute_position().y, table.absolute_position().y);
    assert!(y >= top + 32.0 && y + 30.0 <= top + table.size().height + 1.0, "列 {y},表格 {top}+{}", table.size().height);
}

/// 跳入後使用者捲動或點選過,調整視窗大小時不再拉回跳入的列(ACC-20261207-04 F18)
#[test]
fn after_scrolling_a_resize_keeps_the_position() {
    resize_keeps_the_position("捲動");
}

#[test]
fn after_clicking_a_resize_keeps_the_position() {
    resize_keeps_the_position("點選");
}

fn resize_keeps_the_position(how: &str) {
    {
        let a = App::start(if how == "捲動" { "goto-keep-scroll" } else { "goto-keep-click" }, |c| many(c, 120));
        a.ui.invoke_navigate(0, "".into());
        a.settle();
        a.navigate(r#"{"ledger_id":1}"#);
        let table = ElementHandle::find_by_accessible_label(&a.ui, "帳本紀錄").next().unwrap();
        let _ = table.size();
        a.settle();
        if how == "捲動" {
            let (p, s) = (table.absolute_position(), table.size());
            let position = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
            a.ui.window().dispatch_event(slint::platform::WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: 90.0 });
        } else {
            a.row("r6").mock_single_click(PointerEventButton::Left);
        }
        a.settle();
        let y = |a: &App| a.row("r6").absolute_position().y;
        let before = y(&a);
        a.ui.window().set_size(LogicalSize::new(1040.0, 600.0));
        let _ = table.size();
        a.settle();
        assert_eq!(y(&a), before, "{how}後調整大小,位置不變");
    }
}

/// Scenario: 不合格的篩選條件不改變畫面
#[test]
fn invalid_filter_changes_nothing() {
    let a = App::start("bad", |c| many(c, 3));
    a.select("r2");
    let before = a.picked();
    a.navigate(r#"{"id":1}"#);
    assert!(a.has("無法套用篩選條件"));
    assert_eq!((a.picked(), a.selected().as_deref()), (before, Some("r2")));
    a.navigate(r#"{"status":"ok"}"#);
    assert!(!a.has("無法套用篩選條件"));
}

#[test]
fn external_writes_refresh_page_one_and_keep_the_selection() {
    let a = App::start("live1", |c| many(c, 3));
    a.select("r2");
    add(&a.conn, 50, NOW - 1, "fresh", None, "ok");
    a.until("新的一列", |a| a.names().first().is_some_and(|n| n == "fresh"));
    assert_eq!(a.selected().as_deref(), Some("r2"));
    assert!(a.has("共 4 筆,第 1–4 筆"));
}

#[test]
fn external_writes_on_later_pages_only_update_the_count() {
    let a = App::start("live2", |c| many(c, 120));
    a.click("下一頁");
    let before = a.names();
    add(&a.conn, 500, NOW - 1, "fresh", None, "ok");
    a.until("總筆數", |a| a.has("共 121 筆,第 51–100 筆"));
    assert_eq!(a.names(), before);
    a.key(Key::F5);
    assert_eq!(a.names()[0], before[0].replace("r70", "r71"), "重新整理後才移動");
}

#[test]
fn table_fits_without_horizontal_scrolling() {
    let a = App::start("fit", |c| many(c, 60));
    let table = ElementHandle::find_by_accessible_label(&a.ui, "帳本紀錄").next().unwrap();
    assert!(a.items()[0].size().width <= table.size().width - 2.0, "列 {:?},表格 {:?}", a.items()[0].size(), table.size());
    // 右側留給垂直捲軸,不壓到最後一欄
    let right = table.absolute_position().x + table.size().width;
    let cells: Vec<_> = ElementHandle::find_by_element_type_name(&a.ui, "LedgerCell").collect();
    let edge = cells.iter().map(|c| c.absolute_position().x + c.size().width).fold(0.0, f32::max);
    assert!(!cells.is_empty() && edge <= right - 8.0, "最右欄到 {edge},表格右緣 {right}");
    // 寬視窗時核取方塊在篩選列(mockup)
    let (check, period) = (a.by(AccessibleRole::Checkbox, "只看 fallback"), a.by(AccessibleRole::Combobox, "期間"));
    let middle = |e: &ElementHandle| e.absolute_position().y + e.size().height / 2.0;
    assert!((middle(&check) - middle(&period)).abs() < 4.0, "核取方塊與「期間」同一列");
}

#[test]
fn time_header_toggles_the_order() {
    let a = App::start("sort", |c| many(c, 120));
    a.click("下一頁");
    a.click("時間,新到舊");
    assert_eq!(a.names()[0], "r1", "改排序回第 1 頁");
    a.click("時間,舊到新");
    assert_eq!(a.names()[0], "r120");
}

#[test]
fn late_results_of_older_queries_are_dropped() {
    let a = App::start("late", |c| {
        add(c, 1, NOW - 10, "a", None, "ok");
        add(c, 2, NOW - 20, "b", None, "error");
    });
    a.api().invoke_status_picked(1); // ok
    let first = a.hold();
    a.api().invoke_status_picked(2); // error
    let second = a.hold();
    for j in second.into_iter().chain(first) {
        j();
    }
    assert_eq!(a.names(), ["b"]);
}

/// 較慢的內容查詢不得蓋掉後來選的列,也不得在切換篩選後出現。
#[test]
fn late_content_is_dropped() {
    let a = App::start("late-entry", |c| {
        many(c, 3);
        for i in 1..=3 {
            payload(c, i, &format!("req{i}"), None);
        }
    });
    a.api().invoke_row_clicked(0); // r3
    let first = a.hold();
    a.api().invoke_row_clicked(1); // r2
    let second = a.hold();
    for j in second.into_iter().chain(first) {
        j();
    }
    assert_eq!((a.api().get_request().as_str(), a.selected().as_deref()), ("req2", Some("r2")));
    a.api().invoke_row_clicked(2); // r1
    let old = a.hold();
    a.navigate(r#"{"status":"ok"}"#);
    for j in old {
        j();
    }
    assert_eq!((a.api().get_request().as_str(), a.selected()), ("", None));
    assert!(a.has("選取一列以顯示請求與回應"));
}

/// 內容顯示中過了保存期限:不必有寫入或操作,也會收起(使用者故事 6)。
#[test]
fn shown_content_disappears_when_it_expires() {
    let a = App::start("expire-live", |c| {
        many(c, 1);
        payload(c, 1, "SECRET-REQ", Some("SECRET-RESP"));
    });
    a.select("r1");
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(61));
    a.settle();
    assert_eq!(a.text("請求"), "SECRET-REQ", "還沒到期");
    a.pass(8 * 24 * HOUR);
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(61));
    a.settle();
    assert!(a.has("已過保存期限") && !a.has("請求"));
    assert_eq!((a.api().get_request().as_str(), a.api().get_response().as_str()), ("", ""));
}

/// 停在後面的頁時,較舊的列離開滾動期間:筆數與列要一致。
#[test]
fn shrinking_total_reloads_a_page_that_no_longer_exists() {
    let a = App::start("shrink", |c| {
        for i in 1..=60 {
            add(c, i, NOW - if i <= 30 { 23 * HOUR } else { HOUR }, &format!("r{i}"), None, "ok");
        }
    });
    a.click("下一頁");
    assert!(a.has("共 60 筆,第 51–60 筆"));
    a.pass(2 * HOUR);
    add(&a.conn, 100, NOW + HOUR, "fresh", None, "ok");
    a.until("回到最後一頁", |a| a.has("共 31 筆,第 1–31 筆"));
    assert_eq!((a.names().len(), a.names()[0].as_str()), (31, "fresh"));
}

#[test]
fn losing_rows_on_the_last_page_reloads_it() {
    let a = App::start("shrink-few", |c| many(c, 60));
    a.click("下一頁");
    a.conn.execute("DELETE FROM usage_ledger WHERE id = 1", []).unwrap();
    a.until("少一列", |a| a.has("共 59 筆,第 51–59 筆"));
    assert_eq!(a.names().len(), 9);
}

/// 停在最後一頁時筆數增加:列不動,起訖仍是看得到的列。
#[test]
fn range_describes_the_rows_on_screen() {
    let a = App::start("range", |c| many(c, 60));
    a.click("下一頁");
    add(&a.conn, 100, NOW - 1, "fresh", None, "ok");
    a.until("總筆數", |a| a.has("共 61 筆,第 51–60 筆"));
    assert_eq!(a.names().len(), 10);
}

#[test]
fn deep_fallback_threshold_is_visible() {
    let a = App::start("depth", |c| many(c, 1));
    let box_ = |l| a.by(AccessibleRole::Checkbox, l).accessible_checked();
    assert_eq!(box_("只看 fallback"), Some(false));
    a.navigate(r#"{"min_depth":1}"#);
    assert_eq!(box_("只看 fallback"), Some(true));
    a.navigate(r#"{"min_depth":2}"#);
    assert_eq!(box_("只看 fallback(深度 ≥ 2)"), Some(true));
    a.navigate("{}");
    assert_eq!(box_("只看 fallback"), Some(false));
}

#[test]
fn deleted_member_is_marked_even_without_any_members() {
    let a = App::start("no-members", |c| add(c, 1, NOW - 10, "x", Some("gone"), "ok"));
    a.navigate(r#"{"deployment":"gone"}"#);
    assert_eq!(a.picked()[0], "gone(已刪除)");
}

#[test]
fn member_menu_follows_member_changes() {
    let a = App::start("menu", |c| {
        member(c, "alpha");
        add(c, 1, NOW - 10, "x", Some("beta"), "ok");
    });
    assert!(a.rows()[0].contains("beta(已刪除)"));
    a.data.write(
        Domain::Members,
        |t| {
            member(t, "beta");
            Ok(())
        },
        |r| r.unwrap(),
    );
    a.until("選單出現 beta", |a| slint::Model::row_count(&a.api().get_members()) == 3);
    assert!(!a.rows()[0].contains("已刪除"));
}

#[test]
fn related_logs_carries_the_ledger_id() {
    let a = App::start("logs", |c| many(c, 3));
    a.select("r3");
    a.click("相關日誌");
    assert_eq!(*a.logs.borrow(), [r#"{"ledger_id":3}"#]);
    assert_eq!(a.ui.get_page(), 5);
    // 回到帳本:選取還在
    a.navigate("");
    assert_eq!(a.selected().as_deref(), Some("r3"));
}

#[test]
fn database_error_offers_retry() {
    let a = App::start("error", |c| many(c, 2));
    a.conn.execute_batch("ALTER TABLE usage_ledger RENAME TO hidden").unwrap();
    a.until("錯誤訊息", |a| a.api().get_list_message().starts_with("讀取帳本失敗:資料庫錯誤"));
    assert!(a.has("重試") && a.names().is_empty());
    a.conn.execute_batch("ALTER TABLE hidden RENAME TO usage_ledger").unwrap();
    a.click("重試");
    a.until("恢復", |a| a.names() == ["r2", "r1"]);
    assert!(!a.has("重試"));
}

/// 第 2 頁讀取失敗後由外部寫入觸發更新:列要回來,不能顯示成沒有紀錄。
#[test]
fn later_page_recovers_from_an_error_by_itself() {
    let a = App::start("error2", |c| many(c, 120));
    a.click("下一頁");
    a.conn.execute_batch("ALTER TABLE usage_ledger RENAME TO hidden").unwrap();
    a.until("錯誤訊息", |a| a.has("重試"));
    a.conn.execute_batch("ALTER TABLE hidden RENAME TO usage_ledger").unwrap();
    a.until("恢復", |a| !a.has("重試"));
    assert!(a.has("共 120 筆,第 51–100 筆") && !a.has("沒有符合條件的紀錄"));
    assert_eq!(a.names().len(), 50);
}

#[test]
fn without_a_data_service_the_page_explains_itself() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = std::env::temp_dir().join(format!("spillway-page-ledger-none-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1040.0, 680.0));
    spillway_desktop::wire(&ui, &dir, Rc::new(RefCell::new(SettingsFile::load(&dir))));
    ui.show().unwrap();
    ui.invoke_navigate(LEDGER, r#"{"ledger_id":1}"#.into());
    assert!(ElementHandle::find_by_accessible_label(&ui, "資料服務未啟動,無法讀取帳本").next().is_some());
    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------- T7:匯出 CSV

/// 假的存檔對話框:記下預設檔名,立即回覆固定的結果。
fn dialog(reply: Result<Option<PathBuf>, String>) -> (SaveDialog, Rc<RefCell<Vec<String>>>) {
    let asked: Rc<RefCell<Vec<String>>> = Rc::default();
    let a = asked.clone();
    let f: SaveDialog = Rc::new(move |name, done| {
        a.borrow_mut().push(name.to_owned());
        done(reply.clone());
    });
    (f, asked)
}

fn out_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-page-ledger-out-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn files(d: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

#[test]
fn cancelling_the_dialog_writes_nothing() {
    let (f, asked) = dialog(Ok(None));
    let a = App::start_with("cancel", f, |c| many(c, 2));
    a.click("匯出 CSV");
    assert_eq!(*asked.borrow(), ["spillway-ledger-20261207T120000Z.csv"]);
    assert_eq!(a.api().get_notice(), "");
    assert_eq!(a.by(AccessibleRole::Button, "匯出 CSV").accessible_enabled(), Some(true), "可以再按一次");
}

#[test]
fn export_to_a_missing_folder_reports_the_error() {
    let d = out_dir("nodir");
    let (f, _) = dialog(Ok(Some(d.join("missing/x.csv"))));
    let a = App::start_with("nodir", f, |c| many(c, 2));
    a.click("匯出 CSV");
    assert!(a.api().get_notice().starts_with("匯出失敗:無法寫入檔案:") && a.api().get_notice_error());
    assert!(files(&d).is_empty());
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn failed_export_keeps_the_existing_file() {
    let d = out_dir("sql");
    let target = d.join("x.csv");
    std::fs::write(&target, "原本的內容").unwrap();
    let (f, _) = dialog(Ok(Some(target.clone())));
    let a = App::start_with("sql", f, |c| many(c, 2));
    a.conn.execute_batch("ALTER TABLE usage_ledger RENAME TO hidden").unwrap();
    a.api().invoke_export_csv();
    a.until("失敗訊息", |a| a.api().get_notice().starts_with("匯出失敗:資料庫錯誤:"));
    assert_eq!((files(&d), std::fs::read_to_string(&target).unwrap()), (vec!["x.csv".to_owned()], "原本的內容".to_owned()));
    std::fs::remove_dir_all(&d).ok();
}

/// 對話框開著時不能再開一個:按鈕停用,快速連按的第二次也不算。
#[test]
fn export_ignores_a_second_press_while_the_dialog_is_open() {
    let waiting: Rc<RefCell<Vec<page::SaveDone>>> = Rc::default();
    let w = waiting.clone();
    let a = App::start_with("twice", Rc::new(move |_, done| w.borrow_mut().push(done)), |c| many(c, 2));
    let enabled = || a.by(AccessibleRole::Button, "匯出 CSV").accessible_enabled();
    a.click("匯出 CSV");
    assert_eq!(enabled(), Some(false));
    a.api().invoke_export_csv();
    assert_eq!(waiting.borrow().len(), 1);
    waiting.take().pop().unwrap()(Ok(None));
    assert_eq!(enabled(), Some(true));
}

#[test]
fn dialog_errors_are_shown() {
    let (f, _) = dialog(Err("已有對話框開啟".into()));
    let a = App::start_with("dialog", f, |c| many(c, 2));
    a.click("匯出 CSV");
    assert_eq!(a.api().get_notice(), "匯出失敗:已有對話框開啟");
}

#[test]
fn export_is_disabled_above_the_row_limit() {
    let (f, asked) = dialog(Ok(None));
    let a = App::start_with("limit", f, |c| {
        c.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100001)
             INSERT INTO usage_ledger (id, ts, status, fallback_depth) SELECT i, ?1, CASE i WHEN 1 THEN 'error' ELSE 'ok' END, 0 FROM n",
            [utc(NOW - 60)],
        )
        .unwrap();
    });
    let button = || a.by(AccessibleRole::Button, "匯出 CSV").accessible_enabled();
    assert_eq!(button(), Some(false));
    assert!(a.has("共 100,001 筆,第 1–50 筆(超過 100,000 筆無法匯出,請縮小範圍)"));
    a.click("匯出 CSV");
    assert!(asked.borrow().is_empty());
    a.pick("結果", "ok");
    assert_eq!(button(), Some(true), "剛好 100,000 筆可以匯出");
}

// ---------------------------------------------------------------- 行為規格與測試一一對應

/// `page_ledger.feature` 的每個 Scenario 恰有一個測試,以緊接在 `#[test]` 前的 `/// Scenario: 名稱` 標示。
#[test]
fn every_scenario_has_exactly_one_test() {
    let mut want: Vec<&str> =
        include_str!("page_ledger.feature").lines().filter_map(|l| l.trim().strip_prefix("Scenario: ")).collect();
    let mut got = Vec::new();
    for src in [include_str!("page_ledger.rs"), include_str!("page_context_window.rs")] {
        let lines: Vec<&str> = src.lines().collect();
        got.extend(lines.windows(2).filter(|w| w[1] == "#[test]").filter_map(|w| w[0].strip_prefix("/// Scenario: ")));
    }
    want.sort_unstable();
    got.sort_unstable();
    assert!(!want.is_empty());
    assert_eq!(got, want);
}

#[test]
fn smallest_window_keeps_everything_reachable() {
    let a = App::start("small", |c| {
        many(c, 60);
        payload(c, 60, "請求內容", Some("回應內容"));
    });
    // 主視窗最小 640×420,扣掉系統功能表列
    a.ui.window().set_size(LogicalSize::new(640.0, 400.0));
    a.select("r60");
    a.settle();
    let check = a.by(AccessibleRole::Checkbox, "只看 fallback");
    assert!(check.absolute_position().x + check.size().width <= 640.0, "核取方塊超出視窗 {:?}", check.absolute_position());
    assert!(!a.has("回應"), "一開始在可視範圍外");
    let position = slint::LogicalPosition::new(300.0, 98.0);
    a.ui.window().dispatch_event(slint::platform::WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -2000.0 });
    a.settle();
    let r = a.by(AccessibleRole::TextInput, "回應");
    let bottom = r.absolute_position().y + r.size().height;
    assert!(r.size().height >= 60.0 && bottom <= 374.0, "捲到底看得到整個回應:高 {}、底 {bottom}", r.size().height);
}

#[test]
fn long_error_leaves_room_for_the_pane() {
    let a = App::start("long-error", |c| {
        many(c, 60);
        payload(c, 60, "請求內容", Some("回應內容"));
        c.execute("UPDATE usage_ledger SET error = ?1 WHERE id = 60", ["錯誤內容 ".repeat(400)]).unwrap();
    });
    a.select("r60");
    let r = a.by(AccessibleRole::TextInput, "請求");
    assert!(r.size().height >= 60.0 && r.absolute_position().y + r.size().height <= 654.0, "{:?} {:?}", r.absolute_position(), r.size());
}

/// 視窗變窄時核取方塊換位置;焦點原本在它上面,F5 仍要有作用。
#[test]
fn f5_works_after_the_focused_checkbox_moves() {
    let a = App::start_with("narrow-focus", Rc::new(|_, _| {}), |c| many(c, 120));
    // 以 Tab 把焦點移到核取方塊(點擊不會給它焦點):空白鍵勾得起來就是到了,再按一次取消
    let mut found = false;
    for _ in 0..20 {
        a.key(Key::Tab);
        a.key(Key::Space);
        if a.api().get_fallback_only() {
            a.key(Key::Space);
            found = true;
            break;
        }
        a.key(Key::Escape);
    }
    assert!(found && !a.api().get_fallback_only(), "Tab 到得了核取方塊");
    a.api().invoke_page_step(1);
    a.settle();
    let before = a.names();
    a.ui.window().set_size(LogicalSize::new(640.0, 680.0));
    a.settle();
    add(&a.conn, 500, NOW - 1, "fresh", None, "ok");
    a.until("總筆數", |a| a.has("共 121 筆,第 51–100 筆"));
    assert_eq!(a.names(), before);
    a.key(Key::F5);
    assert_ne!(a.names(), before, "F5 重新整理");
}

/// 窗格的「相關日誌」顯示筆數(spec 10.5.4),換選取時先清掉舊的筆數。
#[test]
fn related_logs_button_shows_the_count() {
    let a = App::start("related-count", |c| many(c, 3));
    logs_for(&a.dir, &[3, 3, 2, 99]);
    assert_eq!(a.api().get_related_text(), "相關日誌");
    a.select("r3");
    a.until("r3 的筆數", |a| a.api().get_related_text() == "相關日誌(2)");
    // 筆數的結果先不執行:讀完 r1 的紀錄時,還不能顯示 r3 的筆數
    a.row("r1").mock_single_click(PointerEventButton::Left);
    for job in a.hold() {
        job();
    }
    assert_eq!(a.api().get_related_text(), "相關日誌", "換選取後不留舊的筆數");
    a.until("r1 的筆數", |a| a.api().get_related_text() == "相關日誌(0)");
    assert!(a.has("相關日誌"), "無障礙名稱不帶筆數");
}

/// 舊列的筆數比新列的紀錄晚回來時丟棄,不顯示在新列上(ACC-20261207-04 F19)。
#[test]
fn late_count_of_the_previous_row_is_dropped() {
    let a = App::start("related-late", |c| many(c, 3));
    logs_for(&a.dir, &[3, 3, 2]);
    a.row("r3").mock_single_click(PointerEventButton::Left);
    a.run_queued();
    let late = a.gather(300);
    assert!(!late.is_empty(), "r3 的筆數已送回");
    a.row("r2").mock_single_click(PointerEventButton::Left);
    a.run_queued();
    for job in late {
        job();
    }
    assert_eq!(a.api().get_related_text(), "相關日誌", "不顯示 r3 的筆數");
    a.until("r2 的筆數", |a| a.api().get_related_text() == "相關日誌(1)");
}

/// 同一列重讀時保留原本的筆數;選取的列被刪除時不計算筆數(ACC-20261207-04 F19)。
#[test]
fn rereading_keeps_the_count_and_missing_rows_have_none() {
    let a = App::start("related-reread", |c| {
        many(c, 3);
        payload(c, 3, "req3", None);
    });
    logs_for(&a.dir, &[3, 3]);
    a.select("r3");
    a.until("r3 的筆數", |a| a.api().get_related_text() == "相關日誌(2)");
    // 重新整理(不等筆數回來)
    a.api().invoke_refresh();
    a.run_queued();
    assert_eq!(a.text("請求"), "req3");
    assert_eq!(a.api().get_related_text(), "相關日誌(2)", "重讀同一列時不先清掉");
    a.settle();
    // 選取的列被刪除:讀紀錄時找不到,不再計算它的筆數
    a.conn.execute("DELETE FROM usage_ledger WHERE id = 3", []).unwrap();
    a.api().invoke_refresh();
    a.run_queued();
    for job in a.gather(300) {
        job();
    }
    a.settle();
    assert_eq!(a.api().get_related_text(), "相關日誌", "找不到的列沒有筆數");
}

/// CHG-20261218-01 T1 L2:功能表「匯出帳本 CSV…」切到帳本並以目前的篩選打開存檔對話框,篩選不變。
#[test]
fn the_menu_export_opens_the_save_dialog_with_the_current_filter() {
    let waiting: Rc<RefCell<Vec<page::SaveDone>>> = Rc::default();
    let w = waiting.clone();
    let a = App::start_with("menu-export", Rc::new(move |_, done| w.borrow_mut().push(done)), |c| many(c, 2));
    a.pick("結果", "error");
    let before = a.picked();
    a.ui.invoke_page_selected(0);
    a.ui.invoke_menu_action("export-csv".into());
    a.settle();
    assert_eq!(a.ui.get_page(), LEDGER);
    assert_eq!(waiting.borrow().len(), 1, "打開存檔對話框");
    assert_eq!(a.picked(), before, "篩選不變");
    waiting.take().pop().unwrap()(Ok(None));
}
