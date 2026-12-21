//! CHG-20261207-05 T8:系統匣選單的花費、額度與清除冷卻。選單內容由 `TrayApi` 決定,以此驗證;
//! 原生選單的外觀由擁有者目視(L4)。真實的資料服務,暫存資料目錄;不呼叫 `DesktopTray::show`。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slint::Model;
use spillway_core::db;
use spillway_core::rusqlite::Connection;
use spillway_core::quota;
use spillway_core::time::{self, OffsetDateTime};
use spillway_desktop::data::{DataService, Domain};
use spillway_desktop::gateway::{GatewayConfig, GatewayHost};
use spillway_desktop::pages::tray::{
    Low, NOTIFIED_KEY, Notifier, TrayController, TrayDeps, bar, due, low_members, low_message, member_rows, retain_notified,
};
use spillway_desktop::pages::{PageContext, PageController, Pages};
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

// ---------------------------------------------------------------- L1 低額度通知(T10)

fn quotas(sql: &str) -> Vec<quota::MemberQuota> {
    let conn = db::open(std::path::Path::new(":memory:")).unwrap();
    conn.execute_batch(sql).unwrap();
    quota::member_quota_rows(&conn, OffsetDateTime::now_utc()).unwrap()
}

#[test]
fn only_enabled_limited_members_at_or_below_ten_percent_are_low() {
    let sql = [
        member("edge", Some(100.0), 90.0),
        member("above", Some(100.0), 89.0),
        member("over", Some(10.0), 50.0),
        member("off", Some(10.0), 10.0),
        "UPDATE deployments SET enabled = 0 WHERE id = 'off';".into(),
        member("unlimited", None, 5.0),
        member("typed-none", Some(10.0), 10.0),
        "UPDATE budgets SET type = 'none' WHERE deployment_id = 'typed-none';".into(),
    ]
    .concat();
    let low = low_members(&quotas(&sql));
    let ids: Vec<&str> = low.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["edge", "over"]);
    assert!(low.iter().all(|l| l.period == "none"), "不重置的額度沒有期間:{low:?}");
}

#[test]
fn a_resetting_budget_uses_its_period_start() {
    let sql = member("m", Some(10.0), 10.0) + "UPDATE budgets SET window = 'monthly' WHERE deployment_id = 'm';";
    let all = quotas(&sql);
    let start = all[0].period_start.expect("每月重置有期間起點");
    assert_eq!(low_members(&all)[0].period, start.unix_timestamp().to_string());
}

#[test]
fn each_member_is_due_once_per_period() {
    let low = |id: &str, period: &str| Low { id: id.into(), period: period.into(), ratio: 0.05 };
    let all = [low("a", "100"), low("b", "none")];
    let map = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>();
    assert_eq!(due(&all, &map(&[])), all);
    assert!(due(&all, &map(&[("a", "100"), ("b", "none")])).is_empty());
    assert_eq!(due(&all, &map(&[("a", "99"), ("b", "none")])), [low("a", "100")], "換期間可再通知");
}

#[test]
fn low_members_are_merged_into_one_message() {
    let l = |id: &str, ratio: f64| Low { id: id.into(), period: "none".into(), ratio };
    let (title, body) = low_message(&[l("a", 0.05), l("b", 0.0), l("c", -0.3), l("d", 0.099)]);
    assert_eq!(title, "Spillway:成員額度偏低");
    assert_eq!(body, "a 剩 5%、b 剩 0%、c 剩 0%、d 剩 9%");
}

// ---------------------------------------------------------------- L2

/// 通知的替身:記下每次呼叫;可讓它失敗,或卡住直到測試放行。
#[derive(Clone, Default)]
struct Notes {
    calls: Arc<Mutex<Vec<String>>>,
    fail: Arc<AtomicBool>,
    hold: Arc<Mutex<Option<Receiver<()>>>>,
}

impl Notes {
    fn notifier(&self) -> Notifier {
        let n = self.clone();
        Arc::new(move |title: &str, body: &str| {
            n.calls.lock().unwrap().push(format!("{title}|{body}"));
            if let Some(rx) = n.hold.lock().unwrap().take() {
                let _ = rx.recv();
            }
            if n.fail.load(Ordering::SeqCst) { Err(std::io::Error::other("替身失敗")) } else { Ok(()) }
        })
    }

    fn hold(&self) -> Sender<()> {
        let (tx, rx) = mpsc::channel();
        *self.hold.lock().unwrap() = Some(rx);
        tx
    }

    fn bodies(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(|c| c.split_once('|').unwrap().1.to_owned()).collect()
    }
}

struct Tray {
    ui: MainWindow,
    tray: DesktopTray,
    pages: Rc<Pages>,
    data: Option<DataService>,
    gateway: Option<GatewayHost>,
    status: Receiver<GatewayStatus>,
    jobs: Receiver<Job>,
    events: Arc<Mutex<Vec<Domain>>>,
    notes: Notes,
    dir: PathBuf,
}

#[derive(Default)]
struct Opts<'a> {
    desktop_json: Option<&'a str>,
    gateway: bool,
    notes: Option<Notes>,
}

fn open(tag: &str, with_data: bool, seed: &str) -> Tray {
    open_with(tag, with_data, seed, Opts::default())
}

thread_local! {
    /// 測試後端每個執行緒只能初始化一次;同一個測試開兩次時略過第二次。
    static BACKEND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn open_with(tag: &str, with_data: bool, seed: &str, opts: Opts) -> Tray {
    if !BACKEND.replace(true) {
        i_slint_backend_testing::init_no_event_loop();
    }
    let dir = std::env::temp_dir().join(format!("spillway-desktop-tray-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if let Some(text) = opts.desktop_json {
        std::fs::write(dir.join("desktop.json"), text).unwrap();
    }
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
    let (st, status) = mpsc::channel();
    let gateway = opts.gateway.then(|| {
        GatewayHost::start(
            GatewayConfig { db_path: path.clone(), data_dir: dir.clone(), port: 0, grace: Duration::from_secs(2), log: spillway_core::store::log_sink::LogSink::disabled() },
            Arc::new(move |s| {
                let _ = st.send(s);
            }),
        )
    });
    let ui = MainWindow::new().unwrap();
    let tray = DesktopTray::new().unwrap();
    let ctx = PageContext {
        data: data.clone(),
        data_dir: dir.clone(),
        prefs: Rc::new(RefCell::new(SettingsFile::load(&dir))),
        gateway: gateway.clone(),
        tray: Some(tray.as_weak()),
    };
    // 測試一律用替身:正式的通知會出現在桌面
    let notes = opts.notes.unwrap_or_default();
    let controller = TrayController::new(TrayDeps { notify: Some(notes.notifier()) });
    let pages = wire_full(&ui, ctx, vec![Rc::new(controller) as Rc<dyn PageController>]);
    Tray { ui, tray, pages, data, gateway, status, jobs, events, notes, dir }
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

    fn calls(&self) -> usize {
        self.notes.calls.lock().unwrap().len()
    }

    fn desktop_json(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("desktop.json")).ok()
    }

    fn recorded(&self) -> Option<serde_json::Value> {
        let v: serde_json::Value = serde_json::from_str(&self.desktop_json()?).ok()?;
        v.get(NOTIFIED_KEY).cloned()
    }

    /// 寫一筆零元帳本,觸發 `Ledger` 事件與重查。
    fn touch(&self) {
        self.events.lock().unwrap().clear();
        self.sql("INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES (strftime('%Y-%m-%dT%H:%M:%SZ','now'), 'a', 'ok', 0);");
        self.pump_until("重查", |t| t.events.lock().unwrap().contains(&Domain::Ledger));
        self.pump_for(Duration::from_millis(400));
    }

    /// 等閘道送出符合條件的狀態,並轉給控制器。
    fn wait_status(&self, want: impl Fn(&GatewayStatus) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let s = self.status.recv_timeout(end.saturating_duration_since(Instant::now())).expect("閘道狀態逾時");
            self.pages.gateway_status(&self.ui, &s);
            if want(&s) {
                return;
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(g) = &self.gateway {
            g.shutdown();
        }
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

// ---------------------------------------------------------------- 暫停與低額度通知(T10)

#[test]
fn the_pause_item_follows_the_gateway() {
    let t = open("no-gateway", true, "");
    assert!(!t.api().get_has_gateway(), "沒有閘道時不顯示");
    drop(t);

    let t = open_with("pause", true, "", Opts { gateway: true, ..Opts::default() });
    assert!(t.api().get_has_gateway() && !t.api().get_pause_enabled(), "啟動中停用");
    t.wait_status(|s| matches!(s, GatewayStatus::Running { .. }));
    assert!(t.api().get_pause_enabled() && !t.api().get_paused());
    t.api().invoke_pause_toggled();
    t.wait_status(|s| matches!(s, GatewayStatus::Paused { .. }));
    assert!(t.api().get_paused() && t.api().get_pause_enabled() && t.gateway.as_ref().unwrap().is_paused());
    t.api().invoke_pause_toggled();
    t.wait_status(|s| matches!(s, GatewayStatus::Running { .. }));
    assert!(!t.api().get_paused() && !t.gateway.as_ref().unwrap().is_paused());
}

#[test]
fn a_low_member_is_notified_once_and_not_again_after_a_restart() {
    let seed = member("a", Some(100.0), 95.0) + &member("ok", Some(100.0), 10.0);
    let t = open("notify", true, &seed);
    t.pump_until("通知", |t| t.calls() == 1);
    assert_eq!(t.notes.calls.lock().unwrap()[0], "Spillway:成員額度偏低|a 剩 5%");
    t.pump_until("紀錄", |t| t.recorded().is_some());
    assert_eq!(t.recorded().unwrap(), serde_json::json!({"a": "none"}));
    t.touch();
    assert_eq!(t.calls(), 1, "同一期間不重送");

    let saved = t.desktop_json().unwrap();
    drop(t);
    let t = open_with("notify", true, &seed, Opts { desktop_json: Some(&saved), ..Opts::default() });
    t.pump_until("載入", |t| !t.rows().is_empty());
    t.pump_for(Duration::from_millis(400));
    assert_eq!(t.calls(), 0, "重開程式後同一期間不重送");
}

#[test]
fn with_the_switch_off_nothing_is_sent_or_recorded() {
    let text = "{\"low_quota_notify\": false}";
    let t = open_with("notify-off", true, &member("a", Some(100.0), 95.0), Opts { desktop_json: Some(text), ..Opts::default() });
    t.pump_until("載入", |t| !t.rows().is_empty());
    t.touch();
    assert_eq!(t.calls(), 0);
    assert_eq!(t.desktop_json().unwrap(), text);
}

#[test]
fn a_corrupt_desktop_json_keeps_the_record_in_memory_only() {
    let t = open_with("notify-corrupt", true, &member("a", Some(100.0), 95.0), Opts { desktop_json: Some("不是 JSON"), ..Opts::default() });
    t.pump_until("通知", |t| t.calls() == 1);
    t.touch();
    assert_eq!(t.calls(), 1, "記在記憶體,本次執行不重送");
    assert_eq!(t.desktop_json().unwrap(), "不是 JSON", "不覆寫原檔");
}

#[test]
fn a_stuck_notification_does_not_block_and_new_members_join_the_next_one() {
    let notes = Notes::default();
    let release = notes.hold();
    let t = open_with("notify-stuck", true, &member("a", Some(100.0), 95.0), Opts { notes: Some(notes), ..Opts::default() });
    t.pump_until("第一則", |t| t.calls() == 1);
    t.sql(&member("b", Some(100.0), 96.0));
    t.pump_until("GUI 執行緒照常更新", |t| t.rows().iter().any(|r| r.starts_with("b\t")));
    t.touch();
    assert_eq!(t.calls(), 1, "前一則返回前不送下一則");
    assert!(t.recorded().is_none(), "還沒返回,不記為已通知");
    release.send(()).unwrap();
    t.pump_until("第二則", |t| t.calls() == 2);
    assert_eq!(t.notes.bodies(), ["a 剩 5%", "b 剩 4%"]);
    t.pump_until("紀錄", |t| t.recorded() == Some(serde_json::json!({"a": "none", "b": "none"})));
}

#[test]
fn a_failed_notification_is_not_recorded_and_is_retried() {
    let notes = Notes::default();
    notes.fail.store(true, Ordering::SeqCst);
    let t = open_with("notify-fail", true, &member("a", Some(100.0), 95.0), Opts { notes: Some(notes), ..Opts::default() });
    t.pump_until("通知", |t| t.calls() == 1);
    t.pump_for(Duration::from_millis(400));
    assert!(t.recorded().is_none());
    assert_eq!(t.calls(), 1, "失敗後不立即重送");
    t.notes.fail.store(false, Ordering::SeqCst);
    t.touch();
    t.pump_until("重送", |t| t.calls() == 2);
    t.pump_until("紀錄", |t| t.recorded().is_some());
}

/// ACC-20261207-05 F4(CHG-20261218-01 T3):已刪除成員的通知紀錄移除,其他不動;沒有移除時回報不需寫回。
#[test]
fn notified_records_of_deleted_members_are_removed() {
    let dir = std::env::temp_dir().join(format!("spillway-tray-retain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("desktop.json"), format!(r#"{{"{NOTIFIED_KEY}": {{"a": "1", "gone": "2", "b": "none"}}, "keep": 1}}"#)).unwrap();
    let mut prefs = SettingsFile::load(&dir);
    let ids: std::collections::BTreeSet<String> = ["a", "b", "c"].map(String::from).into();
    assert!(retain_notified(&mut prefs, &ids));
    assert!(!retain_notified(&mut prefs, &ids), "第二次沒有可移除的");
    let map = prefs.values.extra.get(NOTIFIED_KEY).unwrap().as_object().unwrap();
    assert_eq!(map.keys().collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(prefs.values.extra.get("keep"), Some(&serde_json::json!(1)), "其他欄位不動");
    let _ = std::fs::remove_dir_all(&dir);
}
