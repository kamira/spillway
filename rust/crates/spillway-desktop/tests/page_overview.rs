//! CHG-20261216-02 T4、T5:總覽分頁(D-1)。暫存資料目錄與固定的現在時間,不碰真實資料。
//! L1:格式化純函式;L2/L3:主視窗 + 真實 `DataService` + 暫存資料庫,依無障礙名稱操作(`page_overview.feature` 每個 Scenario 一個測試)。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, LogicalSize, Model};
use spillway_core::db;
use spillway_core::quota::{self, MemberQuota};
use spillway_core::rusqlite::Connection;
use spillway_core::store::ledger::{self, Day, DailyUsage, Period, Summary};
use spillway_core::time::OffsetDateTime;
use spillway_core::time::format_description::well_known::Rfc3339;
use spillway_desktop::data::DataService;
use spillway_desktop::gateway::{GatewayConfig, GatewayHost};
use spillway_desktop::pages::overview::{self as page, OverviewController, Trend};
use spillway_desktop::pages::{PageContext, PageController, PageId, Pages};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::view::GatewayStatus;
use spillway_desktop::{MainWindow, OverviewApi, ViewState, wire_full};

/// 2026-12-07T12:00:00Z
const NOW: i64 = 1_796_644_800;
const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

// ================================================================ L1:純函式

fn q(id: &str, kind: &str) -> MemberQuota {
    MemberQuota {
        id: id.into(),
        model_name: id.into(),
        kind: kind.into(),
        provider: "p".into(),
        enabled: true,
        budget_type: None,
        limit_amount: None,
        window: None,
        period_start: None,
        next_reset: None,
        period_spend: 0.0,
        remaining: None,
        unlimited: true,
        ratio: 1.0,
        cooling_until: None,
        cooling_reason: None,
        requests_24h: 0,
        est_days_left: None,
        daily_spend_7d: 0.0,
    }
}

fn limited(id: &str, budget: &str, limit: f64, spend: f64) -> MemberQuota {
    let rem = limit - spend;
    MemberQuota {
        budget_type: Some(budget.into()),
        limit_amount: Some(limit),
        period_spend: spend,
        remaining: Some(rem),
        unlimited: false,
        ratio: if limit > 0.0 { (rem / limit).clamp(0.0, 1.0) } else { 0.0 },
        ..q(id, "api")
    }
}

#[test]
fn kind_numbers_and_money() {
    assert_eq!([page::kind_text("cli"), page::kind_text("api"), page::kind_text("local"), page::kind_text("x")], ["訂閱 CLI", "API", "local", "x"]);
    for (n, want) in [(0, "0"), (999, "999"), (1204, "1,204"), (1_234_567, "1,234,567"), (-1204, "-1,204")] {
        assert_eq!(page::int(n), want);
    }
    assert_eq!([page::usd(1.42), page::usd(0.0), page::usd(-0.3), page::usd(-0.001)], ["$1.42", "$0.00", "-$0.30", "$0.00"]);
}

#[test]
fn remaining_column_cases() {
    let r = |m: &MemberQuota| page::remaining(m);
    // 沒有上限:訂閱 CLI「不回報」不畫條;其他「無限制」條為滿
    assert_eq!(r(&q("c", "cli")), page::Remaining { text: "不回報".into(), bar: None, level: 0, negative: false });
    assert_eq!(r(&q("l", "local")), page::Remaining { text: "無限制".into(), bar: Some(1.0), level: 0, negative: false });
    // usd:金額;剩 72% 綠、剩 20% 橘、剩 5% 紅
    assert_eq!(r(&limited("a", "usd", 50.0, 13.9)).text, "$36.10");
    assert_eq!(r(&limited("a", "usd", 50.0, 13.9)).level, 0);
    assert_eq!(r(&limited("a", "usd", 10.0, 8.0)).level, 1);
    assert_eq!(r(&limited("a", "usd", 10.0, 9.5)).level, 2);
    // 超支:負值紅字、條為 0
    let over = r(&limited("a", "usd", 10.0, 10.3));
    assert_eq!((over.text.as_str(), over.bar, over.negative, over.level), ("-$0.30", Some(0.0), true, 2));
    // credit_pool:百分比
    assert_eq!(r(&limited("p", "credit_pool", 100.0, 25.0)).text, "75%");
    // 冷卻中:百分比;沒有上限的視為 0%
    let mut cool = q("c", "cli");
    cool.cooling_until = Some(OffsetDateTime::from_unix_timestamp(NOW + HOUR).unwrap());
    assert_eq!(r(&cool), page::Remaining { text: "0%".into(), bar: Some(0.0), level: 2, negative: false });
    let mut cool2 = limited("a", "usd", 10.0, 4.0);
    cool2.cooling_until = cool.cooling_until;
    assert_eq!(r(&cool2).text, "60%");
}

#[test]
fn days_and_status_text() {
    assert_eq!(page::days_text(None), "—");
    assert_eq!(page::days_text(Some(0.4)), "不到 1 天");
    assert_eq!(page::days_text(Some(25.9)), "約 25 天");
    assert_eq!(page::days_text(Some(90.0)), "約 90 天");
    assert_eq!(page::days_text(Some(90.5)), "90 天以上");
    let today = "2026-12-07";
    assert_eq!(page::status(Some("2026-12-07 14:00:00"), today, true), ("冷卻至 14:00".into(), 1));
    assert_eq!(page::status(Some("2026-12-08 01:30:00"), today, false), ("冷卻至 12-08 01:30".into(), 1));
    assert_eq!(page::status(None, today, false), ("已停用".into(), 2));
    assert_eq!(page::status(None, today, true), ("可用".into(), 0));
}

fn usage(id: &str, f: impl Fn(usize) -> Day) -> DailyUsage {
    DailyUsage { deployment_id: id.into(), days: (0..7).map(f).collect() }
}

fn day(requests: i64, cost: Option<f64>, cooled: bool) -> Day {
    Day { date: "d".into(), requests, cost: cost.unwrap_or(0.0), has_cost: cost.is_some(), cooled }
}

#[test]
fn trend_values_scaling_and_markers() {
    let none = Trend::from_usage(None);
    assert_eq!((none.values, none.cost), ([0.0; 7], false));
    assert!(none.points().iter().all(|p| p.1 == 20.0), "全 0 時畫在底線");
    assert_eq!(none.path(), "M 2 20 L 15 20 L 28 20 L 41 20 L 54 20 L 67 20 L 80 20");
    assert_eq!(none.cooled_path(), "");
    assert_eq!(none.average_text(), "日均 0 次");

    // 花費:有一天有花費就整列畫花費(10.4.2);最大值在 y=3
    let u = usage("a", |i| day(i as i64, if i == 1 { Some(2.0) } else { None }, i == 2));
    let t = Trend::from_usage(Some(&u));
    assert!(t.cost);
    assert_eq!(t.values, [0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    assert_eq!(t.points()[1], (15.0, 3.0));
    assert_eq!(t.cooled, [false, false, true, false, false, false, false]);
    assert_eq!(t.cooled_path(), "M 28 16.5 L 31.5 20 L 28 23.5 L 24.5 20 Z");
    assert_eq!(t.average_text(), "日均 $0.29");

    // 請求數:每列各自縮放
    let r = Trend::from_usage(Some(&usage("b", |i| day(2 * i as i64, None, false))));
    assert!(!r.cost);
    assert_eq!(r.points()[6], (80.0, 3.0));
    assert_eq!(r.points()[3], (41.0, 11.5));
    assert_eq!(r.average_text(), "日均 6 次");
    let odd = Trend::from_usage(Some(&usage("b", |i| day(i64::from(i == 0), None, false))));
    assert_eq!(odd.average_text(), "日均 0.1 次");
    assert_eq!(odd.values_text(), "1、0、0、0、0、0、0");
}

#[test]
fn cards_and_infobar_text() {
    let s = Summary { requests_24h: 214, requests_prev_24h: 196, api_spend_today: 1.42, api_spend_month: 23.8, overflow_api: 31, overflow_local: 4 };
    let c = page::cards(&s, &["claude-cli".into()]);
    assert_eq!(c[0], ("近 24 小時請求".into(), "214".into(), "比前 24 小時多 18".into()));
    assert_eq!(c[1], ("今日 API 花費".into(), "$1.42".into(), "本月 $23.80".into()));
    assert_eq!(c[2], ("溢流到 API/local".into(), "31 / 4".into(), "近 24 小時".into()));
    assert_eq!(c[3], ("冷卻中成員".into(), "1".into(), "claude-cli".into()));
    let fewer = Summary { requests_prev_24h: 300, ..s.clone() };
    assert_eq!(page::cards(&fewer, &[])[0].2, "比前 24 小時少 86");
    assert_eq!(page::cards(&Summary::default(), &[])[0].2, "與前 24 小時相同");
    assert_eq!(page::cards(&s, &[])[3].2, "沒有成員冷卻中");
    let many: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
    assert_eq!(page::cards(&s, &many)[3].2, "a、b、c 等 4 個");

    assert_eq!(page::infobar(&[], "2026-12-07"), None);
    let one = [("claude-cli".to_owned(), Some("quota_exhausted".to_owned()), "2026-12-07 14:00:00".to_owned())];
    assert_eq!(
        page::infobar(&one, "2026-12-07"),
        Some(("claude-cli 冷卻中".into(), "上游回報額度用完,14:00 自動恢復。".into(), "清除冷卻".into()))
    );
    // CHG-20261218-01 T5:不是今天時加上月日,與狀態欄相同
    assert_eq!(page::infobar(&one, "2026-12-06").unwrap().1, "上游回報額度用完,12-07 14:00 自動恢復。");
    assert_eq!(page::status(Some("2026-12-07 14:00:00"), "2026-12-06", true).0, "冷卻至 12-07 14:00");
    // 跨午夜:00:30 到期,今天還是前一天
    assert_eq!(page::until_text("2026-12-08 00:30:00", "2026-12-07"), "12-08 00:30");
    assert_eq!(page::until_text("2026-12-08 00:30:00", "2026-12-08"), "00:30");
    let two = [one[0].clone(), ("b".to_owned(), Some("rate_limited".to_owned()), "2026-12-07 15:00:00".to_owned())];
    assert_eq!(page::infobar(&two, "2026-12-07"), Some(("2 個成員冷卻中".into(), "claude-cli、b".into(), "清除所有冷卻".into())));
}

/// 契約:送到 D-5、D-2 的字串(CHG-20261207-04 跨頁篩選格式;D-2 的 `member` 鍵)。
#[test]
fn navigation_filters_are_fixed_strings() {
    assert_eq!(page::ledger_filter("A"), r#"{"deployment":"A","period":"7d"}"#);
    assert_eq!(page::member_filter("A"), r#"{"member":"A"}"#);
    assert_eq!(page::member_filter("說\"q"), r#"{"member":"說\"q"}"#);
}

// ================================================================ 測試環境

type Jobs = Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>;

/// 記錄外殼送給某頁的 navigate。
struct Recorder(PageId, Rc<RefCell<Vec<String>>>);

impl PageController for Recorder {
    fn id(&self) -> PageId {
        self.0
    }
    fn on_navigate(&self, _ui: &MainWindow, filter: &str) {
        self.1.borrow_mut().push(filter.to_owned());
    }
}

struct App {
    ui: MainWindow,
    conn: Connection,
    data: DataService,
    jobs: Jobs,
    pages: Rc<Pages>,
    overview: Rc<OverviewController>,
    ledger: Rc<RefCell<Vec<String>>>,
    members: Rc<RefCell<Vec<String>>>,
    dir: PathBuf,
    gateway: Option<GatewayHost>,
    status: Mutex<mpsc::Receiver<GatewayStatus>>,
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(g) = &self.gateway {
            g.shutdown();
        }
        self.data.shutdown();
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

impl App {
    fn start(tag: &str, seed: impl FnOnce(&Connection)) -> App {
        Self::start_full(tag, false, seed)
    }

    fn start_full(tag: &str, with_gateway: bool, seed: impl FnOnce(&Connection)) -> App {
        i_slint_backend_testing::init_no_event_loop();
        let dir = std::env::temp_dir().join(format!("spillway-page-overview-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(db::DB_FILENAME);
        let conn = db::open(&path).unwrap();
        seed(&conn);
        let jobs: Jobs = Arc::default();
        let q = jobs.clone();
        let data =
            DataService::start_with_interval(&path, Arc::new(move |j| q.lock().unwrap().push(j)), Duration::from_millis(20)).unwrap();
        let (tx, rx) = mpsc::channel::<GatewayStatus>();
        let tx = Mutex::new(tx);
        let gateway = with_gateway.then(|| {
            let cfg = GatewayConfig { db_path: path.clone(), data_dir: dir.clone(), port: 0, grace: Duration::from_secs(5), log: spillway_core::store::log_sink::LogSink::disabled() };
            GatewayHost::start(cfg, Arc::new(move |s| drop(tx.lock().unwrap().send(s))))
        });
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1280.0, 800.0));
        let prefs = Rc::new(RefCell::new(SettingsFile::load(&dir)));
        let ctx = PageContext { data: Some(data.clone()), data_dir: dir.clone(), prefs, gateway: gateway.clone(), tray: None };
        let overview = Rc::new(OverviewController::with_clock(|| NOW));
        let ledger = Rc::new(RefCell::new(Vec::new()));
        let members = Rc::new(RefCell::new(Vec::new()));
        let pages = wire_full(
            &ui,
            ctx,
            vec![
                overview.clone(),
                Rc::new(Recorder(PageId::Members, members.clone())),
                Rc::new(Recorder(PageId::Ledger, ledger.clone())),
            ],
        );
        ui.show().unwrap();
        let app = App { ui, conn, data, jobs, pages, overview, ledger, members, dir, gateway, status: Mutex::new(rx) };
        app.settle();
        app
    }

    /// 執行佇列中的回呼,直到連續兩輪資料執行緒都沒有新結果。
    fn settle(&self) {
        let mut quiet = 0;
        while quiet < 2 {
            let (tx, rx) = mpsc::channel();
            self.data.query(move |_| Ok(tx.send(()).is_ok()), |_| {});
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            std::thread::sleep(Duration::from_millis(2));
            let jobs: Vec<_> = self.jobs.lock().unwrap().drain(..).collect();
            quiet = if jobs.len() <= 1 { quiet + 1 } else { 0 };
            for j in jobs {
                j();
            }
        }
        slint::platform::update_timers_and_animations();
    }

    fn until(&self, what: &str, f: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !f(self) {
            assert!(Instant::now() < end, "逾時:{what}");
            std::thread::sleep(Duration::from_millis(10));
            self.settle();
        }
    }

    fn api(&self) -> OverviewApi<'_> {
        self.ui.global::<OverviewApi>()
    }

    fn has(&self, label: &str) -> bool {
        ElementHandle::find_by_accessible_label(&self.ui, label).next().is_some()
    }

    fn click(&self, label: &str) {
        ElementHandle::find_by_accessible_label(&self.ui, label)
            .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .unwrap_or_else(|| panic!("找不到按鈕「{label}」"))
            .mock_single_click(PointerEventButton::Left);
        self.settle();
    }

    fn cards(&self) -> Vec<(String, String, String)> {
        self.api().get_cards().iter().map(|c| (c.title.to_string(), c.value.to_string(), c.sub.to_string())).collect()
    }

    fn row(&self, id: &str) -> spillway_desktop::OverviewRow {
        self.api().get_rows().iter().find(|r| r.id == id).unwrap_or_else(|| panic!("沒有 {id} 這一列"))
    }

    fn summary(&self) -> Summary {
        ledger::summary(&self.conn, NOW).unwrap()
    }
}

fn member(c: &Connection, id: &str, kind: &str) {
    c.execute("INSERT INTO deployments (id, model_name, kind, provider, model) VALUES (?1, ?1, ?2, 'p', 'x')", (id, kind)).unwrap();
}

fn add(c: &Connection, ts: i64, dep: &str, status: &str, cost: Option<f64>) {
    c.execute(
        "INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES (?1, ?2, ?3, ?4)",
        (ledger::utc(ts), dep, status, cost),
    )
    .unwrap();
}

fn cool(c: &Connection, id: &str, until: i64, reason: &str) {
    c.execute("INSERT INTO cooldowns VALUES (?1, ?2, ?3)", (id, ledger::utc(until), reason)).unwrap();
}

/// 7 日起點(六天前本機 0 時)的 Unix 秒。
fn start(c: &Connection) -> i64 {
    let s = ledger::period_since(c, NOW, Period::Last7Days).unwrap();
    OffsetDateTime::parse(&s, &Rfc3339).unwrap().unix_timestamp()
}

// ================================================================ L2

#[test]
fn without_data_service_shows_error_instead_of_panicking() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = std::env::temp_dir().join(format!("spillway-page-overview-nodata-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ui = MainWindow::new().unwrap();
    let ctx = PageContext { data: None, data_dir: dir.clone(), prefs: Rc::new(RefCell::new(SettingsFile::load(&dir))), gateway: None, tray: None };
    wire_full(&ui, ctx, vec![Rc::new(OverviewController::with_clock(|| NOW))]);
    let api = ui.global::<OverviewApi>();
    assert_eq!(api.get_state(), ViewState::Error);
    assert!(!api.get_can_pause(), "沒有閘道時暫停停用");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn refresh_timer_runs_while_shown_and_rows_sort_by_member() {
    let a = App::start("timer", |c| {
        member(c, "beta", "api");
        member(c, "alpha", "api");
    });
    assert!(a.overview.timer_running(), "顯示時啟動 30 秒計時");
    let ids = |a: &App| a.api().get_rows().iter().map(|r| r.id.to_string()).collect::<Vec<_>>();
    assert_eq!(ids(&a), ["alpha", "beta"]);
    a.click("成員,升冪");
    assert_eq!(ids(&a), ["beta", "alpha"]);
    assert!(a.has("成員,降冪"));
}

#[test]
fn hidden_page_does_not_query_and_timer_stops() {
    let a = App::start("hidden", |c| member(c, "A", "api"));
    a.ui.invoke_navigate(4, "".into()); // 帳本頁
    a.settle();
    add(&a.conn, NOW - HOUR, "A", "ok", None);
    // 等資料版本輪詢送出 Ledger 事件;不在本頁時不重查
    let end = Instant::now() + Duration::from_millis(300);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
        a.settle();
    }
    assert_eq!(a.cards()[0].1, "0", "不在本頁時不重查");
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(31));
    slint::platform::update_timers_and_animations();
    assert!(!a.overview.timer_running(), "不在本頁時,計時器到點就停");
    a.ui.invoke_navigate(0, "".into());
    a.settle();
    assert!(a.overview.timer_running(), "切回本頁重新啟動");
    assert_eq!(a.cards()[0].1, "1", "切回本頁時重查");
}

#[test]
fn failed_clear_shows_error_and_keeps_cooling() {
    let a = App::start("clearfail", |c| {
        member(c, "secret-member", "api");
        cool(c, "secret-member", NOW + HOUR, "quota_exhausted");
        c.execute_batch("CREATE TRIGGER no_clear BEFORE DELETE ON cooldowns BEGIN SELECT RAISE(ABORT, 'locked'); END;").unwrap();
    });
    a.click("清除冷卻");
    let notice = a.api().get_notice().to_string();
    assert!(a.api().get_notice_error(), "{notice}");
    assert!(notice.starts_with("清除冷卻失敗:"), "{notice}");
    assert!(!notice.contains("secret-member"), "訊息不含參數值:{notice}");
    assert!(a.api().get_info_visible());
    assert!(a.row("secret-member").cooling);
}

// ================================================================ L3(page_overview.feature)

/// Scenario: 摘要卡顯示近 24 小時請求、今日 API 花費、溢流與冷卻中成員
#[test]
fn summary_cards() {
    let a = App::start("cards", |c| {
        member(c, "sub", "cli");
        member(c, "api1", "api");
        member(c, "loc", "local");
        add(c, NOW - HOUR, "sub", "ok", None);
        add(c, NOW - HOUR, "api1", "ok", Some(0.25));
        add(c, NOW - 2 * HOUR, "api1", "error", Some(0.5));
        add(c, NOW - 3 * HOUR, "loc", "ok", None);
        add(c, NOW - 30 * HOUR, "api1", "ok", Some(1.0));
        add(c, NOW - HOUR, "api1", "skipped_precheck", None);
        cool(c, "sub", NOW + 2 * HOUR, "quota_exhausted");
    });
    let s = a.summary();
    let c = a.cards();
    assert_eq!(c[0], ("近 24 小時請求".into(), "4".into(), "比前 24 小時多 3".into()));
    let quota_sum: i64 = quota::member_quota_rows(&a.conn, OffsetDateTime::from_unix_timestamp(NOW).unwrap())
        .unwrap()
        .iter()
        .map(|q| q.requests_24h)
        .sum();
    assert_eq!(quota_sum, 4, "與表格的 24h 請求欄同口徑");
    assert_eq!(c[1], ("今日 API 花費".into(), page::usd(s.api_spend_today), format!("本月 {}", page::usd(s.api_spend_month))));
    assert_eq!(c[2], ("溢流到 API/local".into(), "2 / 1".into(), "近 24 小時".into()));
    assert_eq!(c[3], ("冷卻中成員".into(), "1".into(), "sub".into()));
}

/// Scenario: 額度表的剩餘額度與狀態與額度計算相同
#[test]
fn quota_table_matches_quota_rows() {
    let a = App::start("quota", |c| {
        for (id, kind) in [("usd", "api"), ("pool", "api"), ("sub", "cli"), ("free", "api"), ("off", "api"), ("cool", "api")] {
            member(c, id, kind);
        }
        c.execute_batch(
            "INSERT INTO budgets (deployment_id, type, limit_amount, window) VALUES ('usd', 'usd', 50.0, 'monthly'), ('pool', 'credit_pool', 100.0, 'monthly');
             UPDATE deployments SET enabled = 0 WHERE id = 'off';",
        )
        .unwrap();
        add(c, NOW - HOUR, "usd", "ok", Some(13.9));
        add(c, NOW - HOUR, "pool", "ok", Some(25.0));
        cool(c, "cool", NOW + 2 * HOUR, "rate_limited");
    });
    let rows = quota::member_quota_rows(&a.conn, OffsetDateTime::from_unix_timestamp(NOW).unwrap()).unwrap();
    for q in &rows {
        let r = a.row(&q.id);
        assert_eq!(r.remaining.as_str(), page::remaining(q).text, "{}", q.id);
        assert_eq!(r.days.as_str(), page::days_text(q.est_days_left), "{}", q.id);
        assert_eq!(r.requests.as_str(), page::int(q.requests_24h), "{}", q.id);
    }
    assert_eq!(a.row("usd").remaining.as_str(), "$36.10");
    assert_eq!(a.row("pool").remaining.as_str(), "75%");
    assert_eq!(a.row("sub").remaining.as_str(), "不回報");
    assert_eq!(a.row("free").remaining.as_str(), "無限制");
    assert_eq!(a.row("off").status.as_str(), "已停用");
    let local = ledger::local_time(&a.conn, NOW + 2 * HOUR).unwrap();
    assert_eq!(a.row("cool").status.as_str(), page::status(Some(&local), &ledger::local_time(&a.conn, NOW).unwrap()[..10], true).0);
    assert!(a.row("cool").status.starts_with("冷卻至 "));
}

/// Scenario: 有花費的成員畫每日花費並標出冷卻日
#[test]
fn cost_trend_with_cooled_day() {
    let a = App::start("costtrend", |c| {
        member(c, "A", "api");
        let s = start(c);
        for k in 0..7 {
            add(c, s + k * DAY + HOUR, "A", "ok", Some(0.5 + k as f64 * 0.25));
        }
        add(c, s + 2 * DAY + 2 * HOUR, "A", "quota_exhausted", None);
    });
    let r = a.row("A");
    let total: f64 = (0..7).map(|k| 0.5 + k as f64 * 0.25).sum();
    assert_eq!(r.avg.as_str(), format!("日均 {}", page::usd(total / 7.0)));
    assert_eq!(r.cooled.matches('M').count(), 1, "只有第 3 天是冷卻日:{}", r.cooled);
    assert!(r.cooled.starts_with("M 28 "), "{}", r.cooled);
    assert_eq!((r.today.x, r.today.y), (80.0, 3.0), "最後一點(當日)為最大值");
    assert!(r.trend_label.contains("每日花費"));
    assert!(r.trend_values.contains("$0.50"));
}

/// Scenario: 沒有花費的成員畫每日請求數
#[test]
fn request_trend_without_costs() {
    let a = App::start("reqtrend", |c| {
        member(c, "B", "cli");
        let s = start(c);
        for k in [0, 1, 1, 4, 6, 6, 6] {
            add(c, s + k * DAY + HOUR, "B", "ok", None);
        }
    });
    let r = a.row("B");
    assert!(r.trend_label.contains("每日請求數"));
    assert_eq!(r.trend_values.as_str(), "每日請求數:1、2、0、0、1、0、3");
    assert_eq!(r.avg.as_str(), "日均 1 次");
    assert_eq!(r.cooled.as_str(), "");
}

/// Scenario: 點趨勢線開啟帳本並篩選該成員近 7 天
#[test]
fn trend_opens_ledger() {
    let a = App::start("toledger", |c| {
        member(c, "A", "api");
        add(c, NOW - HOUR, "A", "ok", Some(1.0));
    });
    let label = a.row("A").trend_label.to_string();
    a.click(&label);
    assert_eq!(a.ui.get_page(), 4);
    assert_eq!(*a.ledger.borrow(), [r#"{"deployment":"A","period":"7d"}"#]);
}

/// Scenario: 點成員名稱開啟成員頁並選取該成員
#[test]
fn name_opens_member() {
    let a = App::start("tomember", |c| member(c, "A", "api"));
    a.click("A");
    assert_eq!(a.ui.get_page(), 1);
    assert_eq!(*a.members.borrow(), [r#"{"member":"A"}"#]);
}

/// Scenario: 清除單一成員的冷卻
#[test]
fn clear_one_cooldown() {
    let a = App::start("clearone", |c| {
        member(c, "A", "api");
        cool(c, "A", NOW + 2 * HOUR, "quota_exhausted");
    });
    assert!(a.api().get_info_visible());
    assert_eq!(a.api().get_info_title().as_str(), "A 冷卻中");
    a.click("清除冷卻");
    a.until("清除後重查", |a| a.row("A").status == "可用");
    assert!(!a.api().get_info_visible());
    assert_eq!(a.api().get_notice().as_str(), "已清除 A 的冷卻");
    assert!(!a.api().get_notice_error());
}

/// Scenario: 清除所有冷卻
#[test]
fn clear_all_cooldowns() {
    let a = App::start("clearall", |c| {
        for id in ["A", "B", "C"] {
            member(c, id, "api");
        }
        cool(c, "A", NOW + HOUR, "quota_exhausted");
        cool(c, "C", NOW + HOUR, "rate_limited");
    });
    assert!(a.api().get_can_clear_all());
    assert_eq!(a.api().get_info_title().as_str(), "2 個成員冷卻中");
    a.click("清除所有冷卻");
    a.until("清除後重查", |a| a.row("A").status == "可用" && a.row("C").status == "可用");
    assert!(!a.api().get_can_clear_all());
    assert_eq!(a.api().get_notice().as_str(), "已清除 2 個成員的冷卻");
}

/// Scenario: 閘道寫入帳本後總覽自動更新
#[test]
fn external_write_refreshes() {
    let a = App::start("external", |c| member(c, "A", "api"));
    assert_eq!(a.cards()[0].1, "0");
    add(&a.conn, NOW - HOUR, "A", "ok", None); // 另一個連線(模擬閘道)
    a.until("Ledger 事件後重查", |a| a.cards()[0].1 == "1");
    assert_eq!(a.row("A").requests.as_str(), "1");
}

/// Scenario: 暫停與恢復閘道
#[test]
fn pause_and_resume_gateway() {
    let a = App::start_full("pause", true, |c| member(c, "A", "api"));
    let gw = a.gateway.clone().unwrap();
    assert!(a.api().get_can_pause());
    // 外殼把閘道狀態轉給分頁;測試自行轉送,直到收到想要的狀態
    let forward = |want: fn(&GatewayStatus) -> bool| {
        let rx = a.status.lock().unwrap();
        loop {
            let s = rx.recv_timeout(Duration::from_secs(10)).expect("逾時:等閘道狀態");
            a.pages.gateway_status(&a.ui, &s);
            if want(&s) {
                break;
            }
        }
        drop(rx);
        a.settle();
    };
    forward(|s| matches!(s, GatewayStatus::Running { .. }));
    assert!(!a.api().get_paused() && a.has("暫停閘道"));
    a.click("暫停閘道");
    assert!(gw.is_paused());
    forward(|s| matches!(s, GatewayStatus::Paused { .. }));
    assert!(a.api().get_paused() && a.has("恢復閘道"));
    a.click("恢復閘道");
    assert!(!gw.is_paused());
    forward(|s| matches!(s, GatewayStatus::Running { .. }));
    assert!(!a.api().get_paused() && a.has("暫停閘道"));
}

/// Scenario: 沒有成員時顯示空狀態
#[test]
fn empty_state_without_members() {
    let a = App::start("empty", |_| {});
    assert_eq!(a.api().get_state(), ViewState::Empty);
    assert!(a.has("尚未加入成員"));
    assert_eq!(a.cards()[0].1, "0");
    assert_eq!(a.cards()[3].1, "0");
    a.click("前往成員");
    assert_eq!(a.ui.get_page(), 1);
    assert_eq!(*a.members.borrow(), [""]);
}

/// 每個 Scenario 恰有一個測試(多寫或漏寫都失敗)。
#[test]
fn every_scenario_has_one_test() {
    let mut want: Vec<&str> =
        include_str!("page_overview.feature").lines().filter_map(|l| l.trim().strip_prefix("Scenario: ")).collect();
    let src: Vec<&str> = include_str!("page_overview.rs").lines().collect();
    let mut got: Vec<&str> = src.windows(2).filter(|w| w[1] == "#[test]").filter_map(|w| w[0].strip_prefix("/// Scenario: ")).collect();
    want.sort_unstable();
    got.sort_unstable();
    assert!(!want.is_empty());
    assert_eq!(got, want);
}

// ================================================================ 驗收操作 (3) 的資料(手動執行)

/// 在 Windows 暫存目錄建立驗收用的資料目錄(現在時間為實際時間,不碰真實資料):
/// `spillway-accept-chg-20261216-02\ac23`:AC-23 的成員 A(每日花費、第 3 天冷卻)、B(訂閱 CLI,花費皆 NULL)、
/// C(冷卻中)、L(local);`...\bulk`:另加 100 個成員與 10,000 列帳本(NFR-2 量級,量測一次更新的時間)。
/// 執行:`cargo test -p spillway-desktop --test page_overview -- --ignored --exact seed_acceptance_data`
#[test]
#[ignore = "手動執行:建立驗收資料"]
fn seed_acceptance_data() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let root = std::env::temp_dir().join("spillway-accept-chg-20261216-02");
    let _ = std::fs::remove_dir_all(&root);
    for (name, bulk) in [("ac23", false), ("bulk", true)] {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let c = db::open(&dir.join(db::DB_FILENAME)).unwrap();
        let s = OffsetDateTime::parse(&ledger::period_since(&c, now, Period::Last7Days).unwrap(), &Rfc3339).unwrap().unix_timestamp();
        let at = |k: i64, h: i64| (s + k * DAY + h * HOUR).min(now - 60);
        member(&c, "A", "api");
        member(&c, "B", "cli");
        member(&c, "C", "api");
        member(&c, "L", "local");
        c.execute("UPDATE deployments SET model_name = 'codex-cli' WHERE id = 'B'", []).unwrap();
        c.execute("INSERT INTO budgets (deployment_id, type, limit_amount, window) VALUES ('A', 'usd', 50.0, 'monthly')", []).unwrap();
        for k in 0..7 {
            add(&c, at(k, 2), "A", "ok", Some(0.8 + 0.3 * k as f64));
            for j in 0..(k % 3 + 1) {
                add(&c, at(k, 3 + j), "B", "ok", None);
            }
            add(&c, at(k, 4), "L", "ok", None);
        }
        add(&c, at(2, 5), "A", "quota_exhausted", None);
        add(&c, now - 120, "A", "skipped_precheck", None);
        add(&c, now - 600, "C", "rate_limited", None);
        cool(&c, "C", now + 2 * HOUR, "rate_limited");
        if bulk {
            for i in 0..100 {
                member(&c, &format!("m{i:03}"), ["api", "cli", "local"][i % 3]);
            }
            let tx = c.unchecked_transaction().unwrap();
            for n in 0..10_000_i64 {
                let id = format!("m{:03}", n % 100);
                tx.execute(
                    "INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES (?1, ?2, 'ok', ?3)",
                    (ledger::utc(now - 60 - n * 60), id, (n % 2 == 0).then_some(0.01)),
                )
                .unwrap();
            }
            tx.commit().unwrap();
            let t = Instant::now();
            page::load(&c, now).unwrap();
            println!("bulk load: {:?}", t.elapsed());
        }
    }
    println!("SPILLWAY_HOME={}", root.join("ac23").display());
}
