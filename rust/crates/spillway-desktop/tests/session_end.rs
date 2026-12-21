//! CHG-20261208-02 T2 L3(Windows):子行程持有資料目錄鎖、資料服務與閘道,有一個進行中的請求;收到與登出相同的視窗訊息後
//! 在時限內關閉,行程隨即不經收尾地結束(模擬 Windows 終止)。之後資料目錄可再上鎖、資料庫可正常開啟。
//! 訊息只送給子行程自己的隱藏視窗,不影響目前的登入工作階段。
#![cfg(windows)]

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use spillway_core::{db, lock_data_dir};
use spillway_desktop::data::DataService;
use spillway_desktop::gateway::{GRACE, GatewayConfig, GatewayHost, SESSION_END_LIMIT, end_session};
use spillway_desktop::view::GatewayStatus;
use spillway_platform::SessionEndWatcher;

const CHILD: &str = "SPILLWAY_TEST_SESSION_END_DIR";
const ENDED: i32 = 42;

fn child(dir: PathBuf) -> ! {
    let _lock = lock_data_dir(&dir).unwrap();
    let db_path = dir.join(db::DB_FILENAME);
    drop(db::open(&db_path).unwrap());
    let data = DataService::start(&db_path, Arc::new(|job| job())).unwrap();
    let (tx, rx) = mpsc::channel();
    let gw = GatewayHost::start(
        GatewayConfig { db_path, data_dir: dir, port: 0, grace: GRACE , log: spillway_core::store::log_sink::LogSink::disabled() },
        Arc::new(move |s| {
            let _ = tx.send(s);
        }),
    );
    let addr = loop {
        if let GatewayStatus::Running { addr } = rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            break addr;
        }
    };
    let mut stuck = std::net::TcpStream::connect(addr).unwrap();
    write!(stuck, "GET /api/settings/context HTTP/1.1\r\nHost: 127.0.0.1\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(100));

    let g = gw.clone();
    let watcher = SessionEndWatcher::new(move || {
        let t0 = Instant::now();
        let done = end_session(Some(data), &g, SESSION_END_LIMIT);
        assert!(done && t0.elapsed() < Duration::from_secs(5), "done={done} {:?}", t0.elapsed());
        std::process::exit(ENDED);
    })
    .unwrap();
    assert!(watcher.simulate(false));
    assert!(std::net::TcpStream::connect(addr).is_ok(), "登出被取消時閘道照常");
    watcher.simulate(true);
    unreachable!("on_end 應已結束行程");
}

#[test]
fn data_directory_is_usable_after_session_end() {
    if let Some(d) = std::env::var_os(CHILD) {
        child(d.into());
    }
    let dir = std::env::temp_dir().join(format!("spillway-session-end-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "data_directory_is_usable_after_session_end", "--nocapture"])
        .env(CHILD, &dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(ENDED), "{}", String::from_utf8_lossy(&out.stderr));
    let lock = lock_data_dir(&dir).expect("鎖應已釋放");
    let conn = db::open(&dir.join(db::DB_FILENAME)).expect("資料庫應可開啟");
    let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(check, "ok");
    drop((conn, lock));
    std::fs::remove_dir_all(&dir).ok();
}
