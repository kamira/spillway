//! CHG-20261207-04 T6:Context 視窗(D-9)。暫存資料目錄與固定的現在時間,不碰真實資料。

#[path = "page_ledger/harness.rs"]
mod harness;

use harness::*;
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::ComponentHandle;
use slint::platform::{Key, PointerEventButton, WindowEvent};
use spillway_core::rusqlite::Connection;
use spillway_desktop::pages::context_window::windows;
use spillway_desktop::{ContextWindow, ContextWindowApi};

fn has(w: &ContextWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(w, label).next().is_some()
}

fn button(w: &ContextWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(w, label)
        .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .unwrap_or_else(|| panic!("找不到按鈕「{label}」"))
}

fn press(a: &App, w: &ContextWindow, label: &str) {
    button(w, label).mock_single_click(PointerEventButton::Left);
    a.settle();
}

fn enabled(w: &ContextWindow) -> (bool, bool) {
    let on = |l| button(w, l).accessible_enabled() == Some(true);
    (on("上一筆"), on("下一筆"))
}

fn text(w: &ContextWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(w, label)
        .find(|e| e.accessible_role() == Some(AccessibleRole::TextInput))
        .unwrap_or_else(|| panic!("找不到文字框「{label}」"))
}

fn title(w: &ContextWindow) -> String {
    w.global::<ContextWindowApi>().get_window_title().to_string()
}

fn position(w: &ContextWindow) -> String {
    w.global::<ContextWindowApi>().get_position_text().to_string()
}

/// 選取一列並開新視窗,回傳該視窗。
fn open(a: &App, route: &str) -> ContextWindow {
    let before = windows().len();
    a.select(route);
    a.click("在新視窗開啟");
    let mut v = windows();
    assert_eq!(v.len(), before + 1);
    v.pop().unwrap()
}

/// a1(最新)、b1、a2、b2、a3(最舊);a 屬 alpha、b 屬 beta;每列都有內容。
fn seed(c: &Connection) {
    member(c, "alpha");
    member(c, "beta");
    for (i, (name, dep)) in [("a1", "alpha"), ("b1", "beta"), ("a2", "alpha"), ("b2", "beta"), ("a3", "alpha")].into_iter().enumerate() {
        let id = 10 - i as i64;
        add(c, id, NOW - 60 - i as i64, name, Some(dep), "ok");
        payload(c, id, &format!("req {name}"), Some(&format!("resp {name}")));
    }
}

/// Scenario: 在新視窗開啟並依帳本的篩選前後翻閱
#[test]
fn steps_through_the_ledger_filter() {
    let a = App::start("ctx-step", seed);
    a.pick("成員", "alpha");
    let w = open(&a, "a1");
    assert_eq!(title(&w), "Context — #10 a1 → alpha");
    assert!(has(&w, "依帳本目前的篩選:第 1 / 3 筆"));
    assert_eq!(enabled(&w), (false, true));
    press(&a, &w, "下一筆");
    assert!(has(&w, "依帳本目前的篩選:第 2 / 3 筆"), "{}", position(&w));
    assert_eq!((title(&w).as_str(), text(&w, "請求").accessible_value().as_deref()), ("Context — #8 a2 → alpha", Some("req a2")));
    assert_eq!(text(&w, "回應").accessible_value().as_deref(), Some("resp a2"));
    assert_eq!(a.selected().as_deref(), Some("a1"), "帳本的選取不變");
    assert_eq!(a.text("請求"), "req a1");
    press(&a, &w, "下一筆");
    assert_eq!(enabled(&w), (true, false));
    press(&a, &w, "上一筆");
    press(&a, &w, "上一筆");
    assert_eq!(position(&w), "依帳本目前的篩選:第 1 / 3 筆");
}

/// Scenario: 同時開啟多個 Context 視窗
#[test]
fn several_windows_are_independent() {
    let a = App::start("ctx-many", seed);
    let (w1, w2) = (open(&a, "a1"), open(&a, "b2"));
    assert_eq!((title(&w1).as_str(), title(&w2).as_str()), ("Context — #10 a1 → alpha", "Context — #7 b2 → beta"));
    press(&a, &w2, "下一筆");
    assert_eq!((position(&w1).as_str(), position(&w2).as_str()), ("依帳本目前的篩選:第 1 / 5 筆", "依帳本目前的篩選:第 5 / 5 筆"));
    w1.window().dispatch_event(WindowEvent::CloseRequested);
    a.settle();
    assert_eq!(windows().len(), 1);
    assert!(!w1.window().is_visible() && w2.window().is_visible());
    let api = w1.global::<ContextWindowApi>();
    assert_eq!((api.get_request().as_str(), api.get_response().as_str()), ("", ""), "關閉後釋放內容");
    // 資料改變只更新還開著的視窗
    add(&a.conn, 50, NOW - 1, "fresh", None, "ok");
    a.until("位置更新", |_| position(&w2) == "依帳本目前的篩選:第 6 / 6 筆");
    assert_eq!(api.get_request(), "");
    press(&a, &w2, "上一筆");
    assert_eq!(text(&w2, "請求").accessible_value().as_deref(), Some("req b2"));
}

#[test]
fn follows_the_current_ledger_filter_and_order() {
    let a = App::start("ctx-follow", seed);
    let w = open(&a, "b1");
    assert_eq!(position(&w), "依帳本目前的篩選:第 2 / 5 筆");
    a.click("時間,新到舊");
    assert_eq!(position(&w), "依帳本目前的篩選:第 4 / 5 筆");
    a.click("時間,舊到新");
    // 帳本改篩選:本筆不在其中,仍可移到最近的相鄰列
    a.pick("成員", "alpha");
    assert_eq!((position(&w).as_str(), enabled(&w)), ("不在目前的篩選內", (true, true)));
    assert_eq!(text(&w, "請求").accessible_value().as_deref(), Some("req b1"), "內容不變");
    press(&a, &w, "下一筆");
    assert_eq!((title(&w).as_str(), position(&w).as_str()), ("Context — #8 a2 → alpha", "依帳本目前的篩選:第 2 / 3 筆"));
    // 經跨頁切換改的篩選也一樣
    a.navigate(r#"{"deployment":"beta"}"#);
    assert_eq!(position(&w), "不在目前的篩選內");
}

#[test]
fn alt_arrows_step_even_when_a_text_box_has_focus() {
    let a = App::start("ctx-keys", seed);
    let w = open(&a, "a1");
    let alt = |k: Key| {
        for (text, down) in [(Key::Alt, true), (k, true), (k, false), (Key::Alt, false)] {
            let text = text.into();
            w.window().dispatch_event(if down { WindowEvent::KeyPressed { text } } else { WindowEvent::KeyReleased { text } });
        }
    };
    alt(Key::RightArrow);
    a.settle();
    assert_eq!(position(&w), "依帳本目前的篩選:第 2 / 5 筆");
    text(&w, "請求").mock_single_click(PointerEventButton::Left);
    // 連按不漏:三次都在結果回來之前送出
    alt(Key::RightArrow);
    alt(Key::RightArrow);
    alt(Key::RightArrow);
    a.settle();
    assert_eq!(position(&w), "依帳本目前的篩選:第 5 / 5 筆");
    alt(Key::RightArrow);
    alt(Key::LeftArrow);
    a.settle();
    assert_eq!(position(&w), "依帳本目前的篩選:第 4 / 5 筆");
}

#[test]
fn summary_shows_every_field() {
    let a = App::start("ctx-summary", |c| {
        add(c, 1042, NOW - 60, "review", Some("gone"), "error");
        c.execute(
            "UPDATE usage_ledger SET slot = 2, tokens_in = 1204, tokens_out = 388, cost_usd = 0.009, latency_ms = 2100, effort = 'high',
             est_tokens_in = 1180, est_tokens_out_p90 = 900, est_cost_usd_p90 = 0.015, fallback_depth = 1, error = '上游 500'",
            [],
        )
        .unwrap();
        payload(c, 1042, "r", None);
    });
    let w = open(&a, "review");
    let local: String = a.conn.query_row("SELECT strftime('%Y-%m-%d %H:%M:%S', ts, 'localtime') FROM usage_ledger", [], |r| r.get(0)).unwrap();
    for want in [
        "review", "gone(已刪除)(slot 2)", "error", "1,204 入 / 388 出", "$0.0090", "2.1 秒",
        "effort high · 預估 1,180 / 900 token、$0.0150 · fallback 1", "錯誤:上游 500", "已截斷", "已遮罩",
        &format!("{local}(本機時間)"),
    ] {
        assert!(has(&w, want), "摘要沒有「{want}」");
    }
}

#[test]
fn expired_and_unrecorded_content_show_a_message() {
    let a = App::start("ctx-expired", |c| {
        add(c, 2, NOW - 8 * 24 * HOUR, "old", None, "ok");
        payload(c, 2, "SECRET-REQ", Some("SECRET-RESP"));
        add(c, 1, NOW - 9 * 24 * HOUR, "older", None, "ok");
    });
    a.navigate("{}");
    let w = open(&a, "old");
    assert!(has(&w, "已過保存期限") && !has(&w, "請求"));
    assert_eq!(w.global::<ContextWindowApi>().get_request(), "");
    assert_eq!(w.global::<ContextWindowApi>().get_redaction_text(), "");
    // 保存天數改長:older 當時沒有記錄
    a.conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('context_retention_days', '30')", []).unwrap();
    a.until("內容出現", |_| has(&w, "請求"));
    press(&a, &w, "下一筆");
    assert!(has(&w, "此次未記錄內容"));
}

/// 開著的視窗過了保存期限就收起內容(使用者故事 6)。
#[test]
fn open_window_hides_content_when_it_expires() {
    let a = App::start("ctx-expire-live", seed);
    let w = open(&a, "a1");
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(61));
    a.settle();
    assert_eq!(text(&w, "請求").accessible_value().as_deref(), Some("req a1"), "還沒到期");
    a.pass(8 * 24 * HOUR);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(61));
    a.settle();
    assert!(has(&w, "已過保存期限") && !has(&w, "請求"));
    let api = w.global::<ContextWindowApi>();
    assert_eq!((api.get_request().as_str(), api.get_response().as_str()), ("", ""));
}

/// 請求文字框裡的 TextInput:換行時高、不換行時寬。
fn inner(w: &ContextWindow) -> ElementHandle {
    let outer = text(w, "請求").absolute_position();
    ElementHandle::find_by_element_type_name(w, "TextInput")
        .filter(|e| e.absolute_position().x < outer.x + 200.0)
        .max_by(|a, b| a.size().height.max(a.size().width).total_cmp(&b.size().height.max(b.size().width)))
        .unwrap()
}

fn scroll(w: &ContextWindow, x: f32, y: f32) {
    text(w, "請求").scroll(x, y);
    slint::platform::update_timers_and_animations();
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(2));
}

/// 相鄰兩筆的請求相同時(同一個請求 fallback 多次)也回到開頭;定時重讀不動捲動位置。
#[test]
fn stepping_always_returns_to_the_start() {
    let long = "字 ".repeat(4000);
    let a = App::start("ctx-same", |c| {
        for (id, request) in [(3, long.clone()), (2, long.clone()), (1, long.replace('字', "文"))] {
            add(c, id, NOW - 60 + id, &format!("s{id}"), None, "ok");
            payload(c, id, &request, Some("resp"));
        }
    });
    let w = open(&a, "s3");
    let top = inner(&w).absolute_position().y;
    for next in ["s2", "s1"] {
        // 先點文字,游標就不在開頭
        text(&w, "請求").mock_single_click(PointerEventButton::Left);
        scroll(&w, 0.0, -600.0);
        let scrolled = inner(&w).absolute_position().y;
        assert!(scrolled < top - 100.0, "有捲動");
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(61));
        a.settle();
        assert_eq!(inner(&w).absolute_position().y, scrolled, "定時重讀不捲動");
        press(&a, &w, "下一筆");
        assert!(title(&w).contains(next), "{}", title(&w));
        assert_eq!(inner(&w).absolute_position().y, top, "換到 {next}");
    }
}

#[test]
fn long_error_leaves_room_for_the_content() {
    let a = App::start("ctx-long-error", |c| {
        add(c, 1, NOW - 60, "x", None, "error");
        payload(c, 1, "req", Some("resp"));
        c.execute("UPDATE usage_ledger SET error = ?1", ["錯誤內容 ".repeat(1000)]).unwrap();
    });
    let w = open(&a, "x");
    w.window().set_size(slint::LogicalSize::new(900.0, 640.0));
    a.settle();
    let r = text(&w, "請求");
    assert!(r.size().height >= 200.0 && r.absolute_position().y + r.size().height <= 614.0, "{:?} {:?}", r.absolute_position(), r.size());
}

#[test]
fn wrap_toggle_and_scroll_reset() {
    let long = "字 ".repeat(4000);
    let a = App::start("ctx-wrap", |c| {
        add(c, 2, NOW - 60, "x", None, "ok");
        payload(c, 2, &long, Some("resp"));
        add(c, 1, NOW - 61, "y", None, "ok");
        payload(c, 1, &long.replace('字', "文"), Some("resp"));
    });
    let w = open(&a, "x");
    let wrapped = inner(&w).size();
    assert!(wrapped.height > wrapped.width, "{wrapped:?}");
    let toggle = || ElementHandle::find_by_accessible_label(&w, "自動換行").find(|e| e.accessible_role() == Some(AccessibleRole::Checkbox)).unwrap();
    assert_eq!(toggle().accessible_checked(), Some(true));
    toggle().mock_single_click(PointerEventButton::Left);
    assert_eq!(toggle().accessible_checked(), Some(false));
    let flat = inner(&w).size();
    assert!(flat.width > wrapped.width * 4.0, "{flat:?}");
    let left = inner(&w).absolute_position().x;
    scroll(&w, -600.0, 0.0);
    let shifted = inner(&w).absolute_position().x;
    assert!(shifted < left - 100.0, "有水平捲動");
    press(&a, &w, "複製請求");
    assert_eq!(inner(&w).absolute_position().x, shifted, "複製後不捲動");
    toggle().mock_single_click(PointerEventButton::Left);
    // 捲到下面再換筆:回到開頭
    let top = inner(&w).absolute_position().y;
    scroll(&w, 0.0, -600.0);
    assert!(inner(&w).absolute_position().y < top - 100.0, "有捲動");
    // 複製不改變捲動位置,換筆後仍回到開頭
    let scrolled = inner(&w).absolute_position().y;
    press(&a, &w, "複製請求");
    assert_eq!(inner(&w).absolute_position().y, scrolled, "複製後不捲動");
    press(&a, &w, "下一筆");
    assert_eq!(inner(&w).absolute_position().y, top);
}

#[test]
fn related_logs_brings_the_main_window_back() {
    let a = App::start("ctx-logs", seed);
    let w = open(&a, "a2");
    a.ui.hide().unwrap();
    press(&a, &w, "相關日誌");
    assert_eq!(*a.logs.borrow(), [r#"{"ledger_id":8}"#]);
    assert!(a.ui.window().is_visible());
    assert_eq!(a.ui.get_page(), 5);
}

/// CHG-20261215-01 T1 L2:主視窗最小化(含最大化後最小化)時按「相關日誌」,主視窗還原且保留最大化。
/// 「被蓋住時移到最前面」測試後端看不到,由 T2 的 S1 在真實畫面驗證。
#[test]
fn related_logs_restores_a_minimized_main_window() {
    let a = App::start("ctx-logs-min", seed);
    let w = open(&a, "a2");
    let main = a.ui.window();
    main.set_minimized(true);
    press(&a, &w, "相關日誌");
    assert!(main.is_visible() && !main.is_minimized(), "最小化時要還原");
    assert_eq!(a.ui.get_page(), 5);

    main.set_maximized(true);
    main.set_minimized(true);
    press(&a, &w, "相關日誌");
    assert!(!main.is_minimized() && main.is_maximized(), "最大化狀態要保留");
    assert_eq!(a.logs.borrow().len(), 2);
}

/// Context 視窗的「相關日誌」顯示筆數(spec 10.5.4),換筆時跟著換。
#[test]
fn related_logs_link_shows_the_count() {
    let a = App::start("ctx-related-count", |c| many(c, 3));
    logs_for(&a.dir, &[3, 3, 2]);
    let w = open(&a, "r3");
    let count = || w.global::<ContextWindowApi>().get_related_text().to_string();
    a.until("r3 的筆數", |_| count() == "相關日誌 2 筆");
    button(&w, "下一筆").mock_single_click(PointerEventButton::Left);
    for job in a.hold() {
        job();
    }
    assert_eq!(count(), "相關日誌", "換筆後不留舊的筆數");
    a.until("r2 的筆數", |_| count() == "相關日誌 1 筆");
    assert!(has(&w, "相關日誌"), "無障礙名稱不帶筆數");
}

/// 定時重讀的筆數比換筆晚回來時丟棄;讀不到紀錄時清掉筆數(ACC-20261207-04 F19)。
#[test]
fn late_count_is_dropped_and_a_missing_row_clears_it() {
    let a = App::start("ctx-related-late", |c| {
        many(c, 3);
        payload(c, 3, "req3", None);
        payload(c, 2, "req2", None);
    });
    logs_for(&a.dir, &[3, 3, 2]);
    let w = open(&a, "r3");
    let count = || w.global::<ContextWindowApi>().get_related_text().to_string();
    a.until("r3 的筆數", |_| count() == "相關日誌 2 筆");
    // 定時重讀 r3,筆數先不執行
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(61));
    slint::platform::update_timers_and_animations();
    a.run_queued();
    let late = a.gather(300);
    assert!(!late.is_empty(), "r3 的筆數已送回");
    button(&w, "下一筆").mock_single_click(PointerEventButton::Left);
    a.run_queued();
    for job in late {
        job();
    }
    assert_eq!(count(), "相關日誌", "不顯示 r3 的筆數");
    a.until("r2 的筆數", |_| count() == "相關日誌 1 筆");
    // r2 被刪除:重讀時找不到,筆數一併清掉
    a.conn.execute("DELETE FROM usage_ledger WHERE id = 2", []).unwrap();
    a.until("找不到 r2", |_| {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(61));
        has(&w, "找不到帳本列 #2")
    });
    assert_eq!(count(), "相關日誌");
}
