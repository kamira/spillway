//! CHG-20261207-05 T8:系統匣選單的花費、額度與清除冷卻。選單內容由 `TrayApi` 決定,以此驗證;
//! 原生選單的外觀由擁有者目視(L4)。真實的資料服務,暫存資料目錄;不呼叫 `DesktopTray::show`。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slint::Model;
use spillway_core::db;
use spillway_core::rusqlite::Connection;
use spillway_core::time::{self, OffsetDateTime};
use spillway_desktop::data::{DataService, Domain};
use spillway_desktop::pages::tray::{TrayController, bar, member_rows};
use spillway_desktop::pages::{PageContext, PageController};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::view::GatewayStatus;
use spillway_desktop::{DesktopTray, MainWindow, TrayApi, apply_tray, wire_full};

type Job = Box<dyn FnOnce() + Send>;

// ---------------------------------------------------------------- L1

#[test]
fn the_text_bar_has_ten_cells() {
    for (ratio, want) in [
        (0.0, "░░░░░░░░░░ 0%"),
        (0.004, "█░░░░░░░░░ 0%"),
        (0.05, "█░░░░░░░░░ 5%"),
        (0.72, "███████░░░ 72%"),
        (0.29, "███░░░░░░░ 29%"),
        (0.999, "██████████ 99%"),
        (1.0, "██████████ 100%"),
    ] {
        assert_eq!(bar(ratio), want, "{ratio}");
    }
}

fn rows(members: &str) -> Vec<String> {
    let conn = db::open(std::path::Path::new(":memory:")).unwrap();
    conn.execute_batch(members).unwrap();
    member_rows(&conn, OffsetDateTime::now_utc()).unwrap().rows
}

fn member(id: &str, limit: Option<f64>, spent: f64) -> String {
    let budget = limit.map_or(String::new(), |l| {
        format!("INSERT INTO budgets (deployment_id, type, limit_amount, window) VALUES ('{id}', 'usd', {l}, 'none');")
    });
    format!(
        "INSERT INTO deployments (id, model_name, kind, provider, model) VALUES ('{id}', 'm', 'api', 'openai', 'x'); {budget}
         INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES (strftime('%Y-%m-%dT%H:%M:%SZ','now'), '{id}', 'ok', {spent});"
    )
}

fn cooldown(id: &str, until: &str) -> String {
    format!(
        "INSERT INTO cooldowns (deployment_id, exhausted_until, reason)
         VALUES ('{id}', strftime('%Y-%m-%dT%H:%M:%SZ', {until}), 'rate_limited');"
    )
}

#[test]
fn members_are_filtered_and_sorted_by_urgency() {
    let sql = [
        member("plenty", Some(100.0), 10.0),
        member("low", Some(100.0), 95.0),
        member("over", Some(10.0), 50.0),
        member("unlimited", None, 5.0),
        member("off", Some(10.0), 1.0),
        "UPDATE deployments SET enabled = 0 WHERE id = 'off';".into(),
        member("cooling", None, 0.0),
        cooldown("cooling", "'now', '+400 days'"),
        member("expired", None, 0.0),
        cooldown("expired", "'now', '-1 minute'"),
    ]
    .concat();
    let got = rows(&sql);
    let ids: Vec<&str> = got.iter().map(|r| r.split('\t').next().unwrap()).collect();
    assert_eq!(ids, ["cooling", "over", "low", "plenty"]);
    assert!(got[1].ends_with("░░░░░░░░░░ 0%") && got[3].ends_with("█████████░ 90%"), "{got:?}");
}

#[test]
fn at_most_eight_members_are_listed() {
    let many = |n: usize| (0..n).map(|i| member(&format!("m{i:02}"), Some(10.0), 1.0)).collect::<String>();
    assert_eq!(rows(&many(8)).len(), 8);
    let got = rows(&many(11));
    assert_eq!((got.len(), got[8].as_str()), (9, "另有 3 個"));
}

#[test]
fn ampersands_are_escaped_for_the_native_menu() {
    assert!(rows(&member("a&b", Some(1.0), 0.0))[0].starts_with("a&&b\t"));
}

/// 冷卻期限以本機時間顯示:今天只顯示時分,其他日子加上月日。
#[test]
fn cooldowns_are_shown_in_local_time() {
    let conn = Connection::open_in_memory().unwrap();
    let local = |fmt: &str, at: &str| -> String { conn.query_row(&format!("SELECT strftime('{fmt}', {at}, 'localtime')"), [], |r| r.get(0)).unwrap() };
    let got = rows(&(member("far", None, 0.0) + &cooldown("far", "'2099-03-04 05:06:07'")));
    assert_eq!(got, [format!("far\t冷卻至 {}", local("%m-%d %H:%M", "'2099-03-04 05:06:07'"))]);

    let conn2 = db::open(std::path::Path::new(":memory:")).unwrap();
    conn2.execute_batch(&(member("near", None, 0.0) + &cooldown("near", "'2026-12-08 04:30:00'"))).unwrap();
    let now = OffsetDateTime::new_utc(
        time::Date::from_calendar_date(2026, time::Month::December, 8).unwrap(),
        time::Time::from_hms(4, 0, 0).unwrap(),
    );
    let got = member_rows(&conn2, now).unwrap().rows;
    assert_eq!(got, [format!("near\t冷卻至 {}", local("%H:%M", "'2026-12-08 04:30:00'"))]);
}

/// 記入施工紀錄用,不設門檻(CHG 的 non-functional defer)。
#[test]
fn measure_a_large_ledger() {
    let conn = db::open(std::path::Path::new(":memory:")).unwrap();
    let members: String = (0..100).map(|i| member(&format!("m{i}"), Some(10.0), 0.0)).collect();
    conn.execute_batch(&members).unwrap();
    conn.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 9999)
         INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd)
         SELECT strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || i || ' minutes'), 'm' || (i % 100), 'ok', 0.001 FROM n;",
    )
    .unwrap();
    let t = Instant::now();
    let r = member_rows(&conn, OffsetDateTime::now_utc()).unwrap();
    println!("100 成員、10,000 列帳本:{:?}", t.elapsed());
    assert_eq!(r.rows.len(), 9);
}

// ---------------------------------------------------------------- L2

struct Tray {
    _ui: MainWindow,
    tray: DesktopTray,
    data: Option<DataService>,
    jobs: Receiver<Job>,
    events: Arc<Mutex<Vec<Domain>>>,
    dir: PathBuf,
}

fn open(tag: &str, with_data: bool, seed: &str) -> Tray {
    i_slint_backend_testing::init_no_event_loop();
    let dir = std::env::temp_dir().join(format!("spillway-desktop-tray-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(db::DB_FILENAME);
    db::open(&path).unwrap().execute_batch(seed).unwrap();
    let (tx, jobs) = mpsc::channel::<Job>();
    let tx = Mutex::new(tx);
    let data = with_data.then(|| {
        DataService::start(
            &path,
            Arc::new(move |job| {
                let _ = tx.lock().unwrap().send(job);
            }),
        )
        .unwrap()
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    if let Some(d) = &data {
        let e = events.clone();
        d.subscribe(move |domain| e.lock().unwrap().push(domain));
    }
    let ui = MainWindow::new().unwrap();
    let tray = DesktopTray::new().unwrap();
    let ctx = PageContext {
        data: data.clone(),
        data_dir: dir.clone(),
        prefs: Rc::new(RefCell::new(SettingsFile::load(&dir))),
        gateway: None,
        tray: Some(tray.as_weak()),
    };
    wire_full(&ui, ctx, vec![Rc::new(TrayController::default()) as Rc<dyn PageController>]);
    Tray { _ui: ui, tray, data, jobs, events, dir }
}

impl Tray {
    fn api(&self) -> TrayApi<'_> {
        self.tray.global::<TrayApi>()
    }

    fn rows(&self) -> Vec<String> {
        self.api().get_rows().iter().map(Into::into).collect()
    }

    fn pump_until(&self, what: &str, done: impl Fn(&Tray) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < end, "逾時:{what};{:?}", self.rows());
            if let Ok(job) = self.jobs.recv_timeout(Duration::from_millis(50)) {
                job();
            }
        }
    }

    fn pump_for(&self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end {
            if let Ok(job) = self.jobs.recv_timeout(Duration::from_millis(20)) {
                job();
            }
        }
    }

    fn sql(&self, sql: &str) {
        db::open(&self.dir.join(db::DB_FILENAME)).unwrap().execute_batch(sql).unwrap();
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(d) = &self.data {
            d.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_menu_follows_the_database_and_clears_cooldowns() {
    let t = open("follow", true, &member("a", Some(10.0), 1.0));
    t.pump_until("初次載入", |t| !t.rows().is_empty());
    assert_eq!(t.rows(), ["a\t█████████░ 90%"]);
    assert_eq!(t.api().get_spend_text(), "今日 API 花費 $1.00");
    assert!(!t.api().get_can_clear(), "沒有冷卻時停用");

    t.sql("INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES (strftime('%Y-%m-%dT%H:%M:%SZ','now'), 'a', 'ok', 4.01);");
    t.pump_until("花費", |t| t.rows() == ["a\t█████░░░░░ 49%"]);
    assert_eq!(t.api().get_spend_text(), "今日 API 花費 $5.01");

    t.sql(&cooldown("a", "'now', '+1 hour'"));
    t.pump_until("冷卻", |t| t.api().get_can_clear());
    assert!(t.rows()[0].starts_with("a\t冷卻至 "));

    t.events.lock().unwrap().clear();
    t.api().invoke_clear_cooldowns();
    t.pump_until("清除", |t| !t.api().get_can_clear());
    assert_eq!(t.rows(), ["a\t█████░░░░░ 49%"]);
    t.pump_until("事件", |t| t.events.lock().unwrap().contains(&Domain::Members));
    let conn = db::open(&t.dir.join(db::DB_FILENAME)).unwrap();
    let n = |table: &str| -> i64 { conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap() };
    assert_eq!((n("cooldowns"), n("budgets")), (0, 1));
}

/// 冷卻到期不會寫資料庫,沒有事件;由每 60 秒的重查更新。
/// 測試不設定圖示:`mock_elapsed_time` 會觸發原生系統匣的建立,沒有圖像時它在加入圖示前就失敗。
#[test]
fn an_expired_cooldown_disappears_on_the_timer() {
    let t = open("timer", true, &(member("a", Some(10.0), 1.0) + &cooldown("a", "'now', '+4 seconds'")));
    t.pump_until("冷卻", |t| t.api().get_can_clear());
    t.pump_for(Duration::from_secs(5));
    assert!(t.api().get_can_clear(), "沒有事件時不會自行更新");
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(61));
    t.pump_until("重查", |t| !t.api().get_can_clear());
    assert_eq!(t.rows(), ["a\t█████████░ 90%"]);
}

#[test]
fn an_unchanged_menu_is_not_replaced() {
    let t = open("same", true, &member("a", Some(10.0), 1.0));
    t.pump_until("初次載入", |t| !t.rows().is_empty());
    let before = t.api().get_rows();
    // 別的成員資料變更,但選單內容相同
    t.sql("UPDATE deployments SET model = 'y' WHERE id = 'a';");
    t.pump_until("事件", |t| t.events.lock().unwrap().contains(&Domain::Members));
    t.pump_for(Duration::from_millis(500));
    assert!(t.api().get_rows() == before, "內容沒變卻換掉整個清單,會重建開啟中的選單");
}

#[test]
fn the_existing_items_keep_working() {
    let t = open("existing", true, "");
    apply_tray(&t.tray, &GatewayStatus::Failed("埠 1 已被占用".into()));
    assert_eq!(t.tray.get_header(), "Spillway · 閘道未啟動:埠 1 已被占用");
    assert!(t.tray.get_open_enabled() && t.tray.get_quit_enabled());
    let hits = Rc::new(RefCell::new(Vec::new()));
    let (a, b) = (hits.clone(), hits.clone());
    t.tray.on_open_main(move || a.borrow_mut().push("open"));
    t.tray.on_quit_app(move || b.borrow_mut().push("quit"));
    t.tray.invoke_open_main();
    t.tray.invoke_quit_app();
    assert_eq!(*hits.borrow(), ["open", "quit"]);
}

#[test]
fn without_a_data_service_only_the_original_items_remain() {
    let t = open("no-data", false, "");
    assert_eq!(t.api().get_spend_text(), "");
    assert!(t.rows().is_empty() && !t.api().get_can_clear());
    t.api().invoke_clear_cooldowns();
    assert_eq!(t.api().get_note(), "");
}
