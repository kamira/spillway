//! CHG-20261216-01 T1 L3(Linux、WSL):`spillway-rs serve` 啟動與停止後,資料目錄 `logs/` 有資料庫與閘道事件,
//! 停止時的結束碼不變;資料庫開不了時有 `database_failed`。一律用暫存 `SPILLWAY_HOME`。
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-rs-logs-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn serve(home: &Path, port: u16) -> Child {
    Command::new(env!("CARGO_BIN_EXE_spillway-rs"))
        .args(["serve", "--port", &port.to_string()])
        .env("SPILLWAY_HOME", home)
        .env_remove("SPILLWAY_TEST_CONTROL")
        .env("SPILLWAY_TEST_GRACEFUL_TIMEOUT", "3")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn ready(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = write!(s, "GET /api/settings/context HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    buf.starts_with(b"HTTP/1.1 200")
}

fn wait_exit(c: &mut Child) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(st) = c.try_wait().unwrap() {
            return st.code().unwrap_or(-1);
        }
        assert!(Instant::now() < deadline, "20 秒內未結束");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `logs/` 內所有事件代碼,依檔名與行序。
fn events(home: &Path) -> Vec<String> {
    let dir = home.join("logs");
    let mut files: Vec<_> = std::fs::read_dir(&dir).map(|r| r.map(|e| e.unwrap().path()).collect()).unwrap_or_default();
    files.sort();
    files
        .iter()
        .flat_map(|p| std::fs::read_to_string(p).unwrap().lines().map(str::to_owned).collect::<Vec<_>>())
        .map(|l| l.split("\"event\":\"").nth(1).unwrap().split('"').next().unwrap().to_owned())
        .collect()
}

#[test]
fn serve_start_and_stop_are_logged() {
    let h = home("startstop");
    let port = free_port();
    let mut c = serve(&h, port);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready(port) {
        assert!(c.try_wait().unwrap().is_none(), "serve 提前結束");
        assert!(Instant::now() < deadline, "serve 未就緒");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(Command::new("kill").args(["-INT", &c.id().to_string()]).status().unwrap().success());
    assert_eq!(wait_exit(&mut c), 130, "SIGINT 的結束碼不變");
    assert_eq!(events(&h), ["database_checked", "gateway_started", "gateway_stopped"]);
    let line = std::fs::read_to_string(std::fs::read_dir(h.join("logs")).unwrap().next().unwrap().unwrap().path()).unwrap();
    assert!(line.contains(&format!("127.0.0.1:{port}")), "啟動事件含實際位址");
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn unreadable_database_is_logged() {
    let h = home("baddb");
    std::fs::write(h.join("spillway.db"), vec![0x5a; 4096]).unwrap();
    let mut c = serve(&h, free_port());
    assert_eq!(wait_exit(&mut c), 3);
    assert_eq!(events(&h), ["database_failed"]);
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn unwritable_logs_dir_does_not_stop_serve() {
    // logs 被一般檔案占住:不寫日誌,閘道照常(全域約束 2)
    let h = home("nologs");
    std::fs::write(h.join("logs"), "not a dir").unwrap();
    let port = free_port();
    let mut c = serve(&h, port);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready(port) {
        assert!(c.try_wait().unwrap().is_none(), "serve 提前結束");
        assert!(Instant::now() < deadline, "serve 未就緒");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(Command::new("kill").args(["-INT", &c.id().to_string()]).status().unwrap().success());
    assert_eq!(wait_exit(&mut c), 130);
    let _ = std::fs::remove_dir_all(&h);
}
