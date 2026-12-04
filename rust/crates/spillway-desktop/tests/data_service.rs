//! CHG-20261204-01 T4 L1/L2:資料服務。查詢回呼、寫入成功才發變更事件、錯誤訊息不含參數值、
//! 外部連線的寫入在偵測間隔內被發現、關閉後的呼叫回 `Closed` 且不 panic。暫存目錄,不碰真實資料目錄。

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
    let (tx, rx) = mpsc::channel();
    let s = secret.to_owned();
    svc.write(
        Domain::Settings,
        move |t| Ok(t.execute("INSERT INTO no_such_table (v) VALUES (?1)", [s.as_str()])?),
        move |r| tx.send(r).unwrap(),
    );
    let err = rx.recv_timeout(WAIT).unwrap().unwrap_err();
    let shown = format!("{err} {err:?}");
    assert!(matches!(err, DataError::Sql(_)));
    assert!(!shown.contains(secret), "錯誤訊息洩漏參數值:{shown}");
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
