//! CHG-20261207-04 T4、T5、T7:帳本分頁(D-5)。暫存資料目錄與固定的現在時間,不碰真實資料。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalSize};
use spillway_core::db;
use spillway_core::rusqlite::Connection;
use spillway_core::store::ledger::Period;
use spillway_desktop::data::{DataService, Domain};
use spillway_desktop::pages::context_window::ContextWindowController;
use spillway_desktop::pages::ledger::{self as page, LedgerController, LedgerNav};
use spillway_desktop::pages::{PageContext, PageController, PageId};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::{LedgerApi, MainWindow, wire_full};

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

// ---------------------------------------------------------------- T5:畫面

/// 2026-12-07T12:00:00Z
const NOW: i64 = 1_796_644_800;
const HOUR: i64 = 3600;
const LEDGER: i32 = 4;

fn utc(t: i64) -> String {
    spillway_core::store::ledger::utc(t)
}

slint::slint! {
    #[edition = "1.19"]
    import { TextEdit } from "std-widgets.slint";
    export component PasteTarget inherits Window {
        in-out property <string> text <=> t.text;
        public function paste() { t.paste(); }
        t := TextEdit { }
    }
}

type Jobs = Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>;

/// 記錄外殼送給日誌頁的 navigate。
struct LogsRecorder(Rc<RefCell<Vec<String>>>);

impl PageController for LogsRecorder {
    fn id(&self) -> PageId {
        PageId::Logs
    }
    fn on_navigate(&self, _ui: &MainWindow, filter: &str) {
        self.0.borrow_mut().push(filter.to_owned());
    }
}

/// 主視窗 + 真實 `DataService` + 暫存資料庫;回呼進佇列,由測試執行緒取出執行(模擬事件迴圈)。
struct App {
    ui: MainWindow,
    conn: Connection,
    data: DataService,
    jobs: Jobs,
    logs: Rc<RefCell<Vec<String>>>,
    dir: PathBuf,
}

impl Drop for App {
    fn drop(&mut self) {
        self.data.shutdown();
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

impl App {
    /// `seed` 在畫面啟動前寫入資料;啟動後切到帳本頁並等第一次載入。
    fn start(tag: &str, seed: impl FnOnce(&Connection)) -> App {
        i_slint_backend_testing::init_no_event_loop();
        let dir = std::env::temp_dir().join(format!("spillway-page-ledger-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(db::DB_FILENAME);
        let conn = db::open(&path).unwrap();
        seed(&conn);
        let jobs: Jobs = Arc::default();
        let q = jobs.clone();
        let data =
            DataService::start_with_interval(&path, Arc::new(move |j| q.lock().unwrap().push(j)), Duration::from_millis(20)).unwrap();
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1040.0, 680.0));
        let logs = Rc::new(RefCell::new(Vec::new()));
        let prefs = Rc::new(RefCell::new(SettingsFile::load(&dir)));
        let ctx = PageContext { data: Some(data.clone()), data_dir: dir.clone(), prefs, gateway: None, tray: None };
        wire_full(
            &ui,
            ctx,
            vec![
                Rc::new(LedgerController::with_clock(|| NOW)),
                Rc::new(ContextWindowController::default()),
                Rc::new(LogsRecorder(logs.clone())),
            ],
        );
        ui.show().unwrap();
        let app = App { ui, conn, data, jobs, logs, dir };
        app.navigate("");
        app
    }

    fn navigate(&self, filter: &str) {
        self.ui.invoke_navigate(LEDGER, filter.into());
        self.settle();
    }

    /// 執行佇列中的回呼,直到連續兩輪資料執行緒都沒有新結果。
    fn settle(&self) {
        let mut quiet = 0;
        while quiet < 2 {
            let (tx, rx) = std::sync::mpsc::channel();
            self.data.query(move |_| Ok(tx.send(()).is_ok()), |_| {});
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            std::thread::sleep(Duration::from_millis(2));
            let jobs: Vec<_> = self.jobs.lock().unwrap().drain(..).collect();
            // 每輪至少有一個:上面那次查詢自己的回呼
            quiet = if jobs.len() <= 1 { quiet + 1 } else { 0 };
            for j in jobs {
                j();
            }
        }
        slint::platform::update_timers_and_animations();
    }

    /// 等到條件成立(外部寫入的偵測有間隔)。
    fn until(&self, what: &str, f: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !f(self) {
            assert!(Instant::now() < end, "逾時:{what};列 {:?}", self.rows());
            std::thread::sleep(Duration::from_millis(10));
            self.settle();
        }
    }

    fn api(&self) -> LedgerApi<'_> {
        self.ui.global::<LedgerApi>()
    }

    fn has(&self, label: &str) -> bool {
        ElementHandle::find_by_accessible_label(&self.ui, label).next().is_some()
    }

    fn by(&self, role: AccessibleRole, label: &str) -> ElementHandle {
        ElementHandle::find_by_accessible_label(&self.ui, label)
            .find(|e| e.accessible_role() == Some(role))
            .unwrap_or_else(|| panic!("找不到 {role:?}「{label}」"))
    }

    fn click(&self, label: &str) {
        self.by(AccessibleRole::Button, label).mock_single_click(PointerEventButton::Left);
        self.settle();
    }

    /// 表格中看得到的列(捲動範圍外的列不在元件樹的查詢結果內)。
    fn items(&self) -> Vec<ElementHandle> {
        let mut v: Vec<_> = ElementHandle::find_by_element_type_name(&self.ui, "Rectangle")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
            .collect();
        v.sort_by_key(|e| e.accessible_item_index());
        v
    }

    /// 看得到的各列的無障礙名稱:`時間 Route 成員 結果`。
    fn rows(&self) -> Vec<String> {
        self.items().iter().map(|e| e.accessible_label().unwrap().to_string()).collect()
    }

    /// 各列的 Route(測試把它當成列的名字)。
    fn names(&self) -> Vec<String> {
        use slint::Model;
        self.api().get_rows().iter().map(|r| r.route.to_string()).collect()
    }

    fn row(&self, route: &str) -> ElementHandle {
        let at = self.names().iter().position(|n| n == route).unwrap_or_else(|| panic!("沒有列 {route}"));
        self.items().into_iter().find(|e| e.accessible_item_index() == Some(at)).unwrap_or_else(|| panic!("列 {route} 不在可視範圍"))
    }

    fn select(&self, route: &str) {
        self.row(route).mock_single_click(PointerEventButton::Left);
        self.settle();
    }

    fn selected(&self) -> Option<String> {
        let v: Vec<_> = self.items().into_iter().filter(|e| e.accessible_item_selected() == Some(true)).collect();
        assert!(v.len() <= 1, "只能選一列");
        v.first().map(|e| self.names()[e.accessible_item_index().unwrap()].clone())
    }

    fn key(&self, k: Key) {
        self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: k.into() });
        self.ui.window().dispatch_event(WindowEvent::KeyReleased { text: k.into() });
        self.settle();
    }

    /// 以滑鼠打開下拉選單、以方向鍵選到 `value`。
    fn pick(&self, label: &str, value: &str) {
        let combo = || self.by(AccessibleRole::Combobox, label);
        combo().mock_single_click(PointerEventButton::Left);
        for _ in 0..6 {
            self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::UpArrow.into() });
            slint::platform::update_timers_and_animations();
        }
        self.settle();
        for _ in 0..12 {
            if combo().accessible_value().as_deref() == Some(value) {
                self.key(Key::Escape);
                return;
            }
            self.key(Key::DownArrow);
        }
        panic!("「{label}」沒有「{value}」");
    }

    fn picked(&self) -> [String; 4] {
        ["成員", "Route", "結果", "期間"].map(|l| self.by(AccessibleRole::Combobox, l).accessible_value().unwrap().to_string())
    }

    fn text(&self, label: &str) -> String {
        self.by(AccessibleRole::TextInput, label).accessible_value().unwrap().to_string()
    }
}

fn member(c: &Connection, id: &str) {
    c.execute(
        "INSERT INTO deployments (id, model_name, kind, provider, model, enabled) VALUES (?1, ?1, 'local', 'p', 'm', 1)",
        [id],
    )
    .unwrap();
}

/// 一列帳本;Route 當作列的名字。
fn add(c: &Connection, id: i64, ts: i64, route: &str, dep: Option<&str>, status: &str) {
    c.execute(
        "INSERT INTO usage_ledger (id, ts, route_name, deployment_id, status, fallback_depth) VALUES (?1, ?2, ?3, ?4, ?5, 0)",
        (id, utc(ts), route, dep, status),
    )
    .unwrap();
}

fn payload(c: &Connection, id: i64, request: &str, response: Option<&str>) {
    c.execute(
        "INSERT INTO usage_payloads (ledger_id, ts, request_json, response_text, bytes, truncated, redacted)
         SELECT id, ts, ?2, ?3, 1, 1, 1 FROM usage_ledger WHERE id = ?1",
        (id, request, response),
    )
    .unwrap();
}

/// `n` 列,名字 r1(最舊)到 rn(最新),每列差一秒,最新的在 NOW 前一分鐘。
fn many(c: &Connection, n: i64) {
    for i in 1..=n {
        add(c, i, NOW - 60 - (n - i), &format!("r{i}"), None, "ok");
    }
}

/// Scenario: 篩選條件同時套用到清單、筆數與匯出
#[test]
fn filters_apply_to_list_and_count() {
    let a = App::start("filters", |c| {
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
    a.navigate(r#"{"deployment":"alpha","period":"7d"}"#);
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
    let wait = || {
        let (tx, rx) = std::sync::mpsc::channel();
        a.data.query(move |_| Ok(tx.send(()).is_ok()), |_| {});
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        std::mem::take(&mut *a.jobs.lock().unwrap())
    };
    wait();
    a.api().invoke_status_picked(1); // ok
    let first = wait();
    a.api().invoke_status_picked(2); // error
    let second = wait();
    for j in second.into_iter().chain(first) {
        j();
    }
    assert_eq!(a.names(), ["b"]);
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
