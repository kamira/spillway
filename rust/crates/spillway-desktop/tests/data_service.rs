//! CHG-20261204-01 T4 L1/L2:資料服務。查詢回呼、寫入成功才發變更事件、錯誤訊息不含參數值、
//! 外部連線的寫入在偵測間隔內被發現、關閉後的呼叫回 `Closed` 且不 panic。暫存目錄,不碰真實資料目錄。

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use spillway_core::db;
use spillway_desktop::data::{DataError, DataService, Dispatch, Domain};

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-desktop-data-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 測試用:回呼直接在資料執行緒執行(GUI 執行緒的替身)。
fn inline() -> Dispatch {
    Arc::new(|job| job())
}

/// 收集變更事件。
fn events(svc: &DataService) -> Receiver<Domain> {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    svc.subscribe(move |d| {
        let _ = tx.lock().unwrap().send(d);
    });
    rx
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn query_result_reaches_callback() {
    let d = home("query");
    let svc = DataService::start(&d.join(db::DB_FILENAME), inline()).unwrap();
    let (tx, rx) = mpsc::channel();
    svc.query(|c| Ok(c.query_row("SELECT count(*) FROM deployments", [], |r| r.get::<_, i64>(0))?), move |r| {
        tx.send(r).unwrap();
    });
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Ok(0));
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn successful_write_commits_and_notifies_failed_write_does_neither() {
    let d = home("write");
    let svc = DataService::start(&d.join(db::DB_FILENAME), inline()).unwrap();
    let ev = events(&svc);

    let (tx, rx) = mpsc::channel();
    let t = tx.clone();
    svc.write(Domain::Routes, |t| Ok(t.execute("INSERT INTO groups (name, selector) VALUES ('g1', '{}')", [])?), move |r| {
        t.send(r.map(|_| ())).unwrap();
    });
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Ok(()));
    assert_eq!(ev.recv_timeout(WAIT).unwrap(), Domain::Routes);

    // 閉包回錯:交易回滾,不發事件
    let t = tx.clone();
    svc.write(
        Domain::Routes,
        |t| {
            t.execute("INSERT INTO groups (name, selector) VALUES ('g2', '{}')", [])?;
            Err::<(), _>(DataError::Invalid("拒絕".into()))
        },
        move |r| t.send(r).unwrap(),
    );
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Err(DataError::Invalid("拒絕".into())));
    // SQL 失敗(重複主鍵):不發事件
    svc.write(Domain::Routes, |t| Ok(t.execute("INSERT INTO groups (name, selector) VALUES ('g1', '{}')", [])?), move |r| {
        tx.send(r.map(|_| ())).unwrap();
    });
    assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Err(DataError::Sql(_))));
    assert!(ev.recv_timeout(Duration::from_millis(300)).is_err(), "失敗的寫入不得發變更事件");

    let (tx, rx) = mpsc::channel();
    svc.query(|c| Ok(spillway_core::store::catalog::groups(c)?), move |r| tx.send(r).unwrap());
    let names: Vec<String> = rx.recv_timeout(WAIT).unwrap().unwrap().into_iter().map(|g| g.name).collect();
    assert_eq!(names, ["g1"], "回滾的 g2 不得留下");
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn error_message_does_not_contain_parameter_values() {
    let d = home("secret");
    let svc = DataService::start(&d.join(db::DB_FILENAME), inline()).unwrap();
    let secret = "sk-test-SENTINEL-7f3a9c";
    // 參數已綁定、執行時才違反約束:UNIQUE(第二次寫入同一鍵)、CHECK(kind)、NOT NULL
    for sql in [
        "INSERT INTO settings (key, value) VALUES (?1, ?1)",
        "INSERT INTO deployments (id, model_name, kind, provider, model) VALUES ('a', 'm', ?1, 'p', 'x')",
        "INSERT INTO settings (key, value) VALUES (?1, NULL)",
    ] {
        let (tx, rx) = mpsc::channel();
        svc.write(
            Domain::Settings,
            move |t| {
                t.execute(sql, [secret])?;
                Ok(t.execute(sql, [secret])?)
            },
            move |r| tx.send(r).unwrap(),
        );
        let err = rx.recv_timeout(WAIT).unwrap().unwrap_err();
        let shown = format!("{err} {err:?}");
        assert!(matches!(&err, DataError::Sql(m) if m.contains("constraint")), "應為約束錯誤:{shown}");
        assert!(!shown.contains(secret), "錯誤訊息洩漏參數值:{shown}");
    }
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn outside_write_is_noticed_within_poll_interval() {
    let d = home("outside");
    let path = d.join(db::DB_FILENAME);
    let svc = DataService::start_with_interval(&path, inline(), Duration::from_millis(50)).unwrap();
    let ev = events(&svc);
    // 另一條連線(閘道的替身)寫入
    let other = db::open(&path).unwrap();
    other
        .execute("INSERT INTO deployments (id, model_name, kind, provider, model, enabled) VALUES ('x', 'm', 'api', 'p', 'x', 1)", [])
        .unwrap();
    let mut got = Vec::new();
    while let Ok(e) = ev.recv_timeout(Duration::from_secs(2)) {
        got.push(e);
        if got.len() == 2 {
            break;
        }
    }
    assert_eq!(got, [Domain::Ledger, Domain::Members]);
    // 沒有新的外部寫入:不再發事件
    assert!(ev.recv_timeout(Duration::from_millis(300)).is_err());
    drop(other);
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn calls_after_shutdown_answer_closed_without_panic() {
    let d = home("closed");
    let svc = DataService::start(&d.join(db::DB_FILENAME), inline()).unwrap();
    let copy = svc.clone();
    svc.shutdown();
    svc.shutdown(); // 重複呼叫無害
    let (tx, rx) = mpsc::channel();
    let t = tx.clone();
    copy.query(|_| Ok(1), move |r| t.send(r).unwrap());
    copy.write(Domain::Members, |_| Ok(2), move |r| tx.send(r).unwrap());
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Err(DataError::Closed));
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Err(DataError::Closed));
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn start_fails_cleanly_on_unopenable_path() {
    let d = home("bad");
    // 目錄本身當資料庫檔:開不起來,回錯而不是啟動執行緒
    assert!(matches!(DataService::start(&d, inline()), Err(DataError::Sql(_))));
    std::fs::remove_dir_all(&d).ok();
}

const INSERT_MEMBER: &str = "INSERT INTO deployments (id, model_name, kind, provider, model) VALUES ('x', 'm', 'api', 'p', 'x')";

/// 送一個查詢並等結果(成員數)。
fn count(svc: &DataService) -> i64 {
    let (tx, rx) = mpsc::channel();
    svc.query(|c| Ok(c.query_row("SELECT count(*) FROM deployments", [], |r| r.get(0))?), move |r| tx.send(r).unwrap());
    rx.recv_timeout(WAIT).unwrap().unwrap()
}

/// 驗收 F2:外部寫入之後、下次偵測之前有查詢,事件仍要發;查詢比偵測間隔密集時偵測照常進行。
#[test]
fn outside_write_is_noticed_despite_queries() {
    let d = home("busy");
    let path = d.join(db::DB_FILENAME);
    let poll = Duration::from_millis(300);
    let svc = DataService::start_with_interval(&path, inline(), poll).unwrap();
    let ev = events(&svc);
    let other = db::open(&path).unwrap();

    other.execute(INSERT_MEMBER, []).unwrap();
    assert_eq!(count(&svc), 1);
    assert_eq!(ev.recv_timeout(Duration::from_secs(3)), Ok(Domain::Ledger), "寫入後接一個查詢:事件遺失");
    assert_eq!(ev.recv_timeout(WAIT), Ok(Domain::Members));

    other.execute("DELETE FROM deployments", []).unwrap();
    let t0 = Instant::now();
    let mut got = None;
    while got.is_none() && t0.elapsed() < Duration::from_secs(5) {
        count(&svc);
        got = ev.try_recv().ok();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(got, Some(Domain::Ledger), "持續查詢期間偵測被餓死");
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

/// 本服務自己的寫入只發指定的領域,不會另外被當成外部寫入;可一次發多個領域。
#[test]
fn own_write_notifies_exactly_the_given_domains() {
    let d = home("domains");
    let svc = DataService::start_with_interval(&d.join(db::DB_FILENAME), inline(), Duration::from_millis(50)).unwrap();
    let ev = events(&svc);
    svc.write([Domain::Members, Domain::Routes], |t| Ok(t.execute(INSERT_MEMBER, [])?), |_| {});
    assert_eq!((ev.recv_timeout(WAIT), ev.recv_timeout(WAIT)), (Ok(Domain::Members), Ok(Domain::Routes)));
    assert!(ev.recv_timeout(Duration::from_millis(300)).is_err());
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

/// 驗收 F6:一頁的閉包 panic,該次回呼收到錯誤、寫入回滾、不發事件,其他呼叫照常。
#[test]
fn panicking_closure_is_contained() {
    let d = home("panic");
    let svc = DataService::start(&d.join(db::DB_FILENAME), inline()).unwrap();
    let ev = events(&svc);
    let (tx, rx) = mpsc::channel::<Result<(), DataError>>();
    let t = tx.clone();
    svc.query(|_| panic!("測試用:查詢閉包 panic"), move |r| t.send(r).unwrap());
    svc.write(
        Domain::Members,
        |t| {
            t.execute(INSERT_MEMBER, [])?;
            panic!("測試用:寫入閉包 panic")
        },
        move |r| tx.send(r).unwrap(),
    );
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Err(DataError::Panicked));
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Err(DataError::Panicked));
    assert_eq!(count(&svc), 0, "panic 的寫入要回滾");
    assert!(ev.try_recv().is_err());
    // panic 之後仍可寫入(query_only 已還原)
    let (tx, rx) = mpsc::channel();
    svc.write(Domain::Members, |t| Ok(t.execute(INSERT_MEMBER, [])?), move |r| tx.send(r).unwrap());
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Ok(1));
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

/// 驗收 F7:`query` 內的寫入失敗。
#[test]
fn query_cannot_write() {
    let d = home("readonly");
    let svc = DataService::start(&d.join(db::DB_FILENAME), inline()).unwrap();
    let (tx, rx) = mpsc::channel();
    svc.query(|c| Ok(c.execute(INSERT_MEMBER, [])?), move |r| tx.send(r).unwrap());
    assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Err(DataError::Sql(_))));
    assert_eq!(count(&svc), 0);
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

/// 驗收 F8:`write` 一開始就取得寫鎖(`BEGIN IMMEDIATE`),閉包還沒寫任何東西時別的連線已不能開始寫入。
#[test]
fn write_takes_the_lock_up_front() {
    let d = home("immediate");
    let path = d.join(db::DB_FILENAME);
    let svc = DataService::start(&path, inline()).unwrap();
    let other = db::open(&path).unwrap();
    other.busy_timeout(Duration::ZERO).unwrap();
    let (tx, rx) = mpsc::channel();
    svc.write(Domain::Members, move |_| Ok(other.execute_batch("BEGIN IMMEDIATE; ROLLBACK").is_err()), move |r| tx.send(r).unwrap());
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Ok(true));
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}

/// 驗收 F9:關閉時排隊中的查詢回 `Closed`(不拖長關閉),排隊中的寫入照樣提交。
#[test]
fn shutdown_drops_queued_queries_but_keeps_queued_writes() {
    let d = home("queued");
    let path = d.join(db::DB_FILENAME);
    let svc = DataService::start(&path, inline()).unwrap();
    let (started_tx, started) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    svc.query(
        move |_| {
            started_tx.send(()).unwrap();
            let _ = gate.recv();
            Ok(())
        },
        |_| {},
    );
    started.recv_timeout(WAIT).unwrap();
    let (qtx, qrx) = mpsc::channel();
    let (wtx, wrx) = mpsc::channel();
    svc.query(|_| Ok(()), move |r| qtx.send(r).unwrap());
    svc.write(Domain::Members, |t| Ok(t.execute(INSERT_MEMBER, [])?), move |r| wtx.send(r).unwrap());
    let s = svc.clone();
    let closer = std::thread::spawn(move || s.shutdown());
    // shutdown 開始後(新的呼叫已回 Closed)才放行第一個查詢
    let deadline = Instant::now() + WAIT;
    loop {
        let (tx, rx) = mpsc::channel();
        svc.query(|_| Ok(()), move |r| {
            let _ = tx.send(r);
        });
        if rx.try_recv() == Ok(Err(DataError::Closed)) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    release.send(()).unwrap();
    closer.join().unwrap();
    assert_eq!(qrx.recv_timeout(WAIT).unwrap(), Err(DataError::Closed));
    assert_eq!(wrx.recv_timeout(WAIT).unwrap(), Ok(1));
    let n: i64 = db::open(&path).unwrap().query_row("SELECT count(*) FROM deployments", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
    std::fs::remove_dir_all(&d).ok();
}

/// 驗收 N2:查詢閉包自行 BEGIN 後提早返回,不得把交易留給下一個工作。
#[test]
fn transaction_left_open_by_a_query_is_rolled_back() {
    let d = home("leftover");
    let svc = DataService::start(&d.join(db::DB_FILENAME), inline()).unwrap();
    svc.query(
        |c| {
            c.execute_batch("BEGIN")?;
            Err::<(), _>(DataError::Invalid("提早返回".into()))
        },
        |_| {},
    );
    let (tx, rx) = mpsc::channel();
    svc.write(Domain::Routes, |t| Ok(t.execute("INSERT INTO groups (name, selector) VALUES ('g', '{}')", [])?), move |r| {
        tx.send(r).unwrap();
    });
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Ok(1));
    svc.shutdown();
    std::fs::remove_dir_all(&d).ok();
}
