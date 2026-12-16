//! CHG-20261216-01 T1 L2(Windows):`spillway-desktop --headless-test` 啟動與結束後,資料目錄 `logs/` 有資料庫與閘道事件;
//! 資料庫開不了時有 `database_failed`(結束碼 3 不變)。一律用暫存 `SPILLWAY_HOME`。
#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn exe() -> PathBuf {
    let me = std::env::current_exe().unwrap();
    me.ancestors()
        .skip(1)
        .map(|d| d.join("spillway-desktop.exe"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("找不到 spillway-desktop.exe"))
}

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-desktop-logs-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn cmd(home: &Path) -> Command {
    let mut c = Command::new(exe());
    c.env("SPILLWAY_HOME", home).env_remove("SPILLWAY_TEST_CONTROL").creation_flags(CREATE_NO_WINDOW);
    c
}

fn events(home: &Path) -> Vec<String> {
    let mut files: Vec<_> = std::fs::read_dir(home.join("logs")).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    files
        .iter()
        .flat_map(|p| std::fs::read_to_string(p).unwrap().lines().map(str::to_owned).collect::<Vec<_>>())
        .map(|l| l.split("\"event\":\"").nth(1).unwrap().split('"').next().unwrap().to_owned())
        .collect()
}

#[test]
fn headless_start_and_stop_are_logged() {
    let h = home("ok");
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut c = cmd(&h)
        .args(["--headless-test", "--port", &port.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(c.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert!(line.starts_with("ready "), "{line}");
    drop(c.stdin.take());
    assert_eq!(c.wait().unwrap().code(), Some(0));
    assert_eq!(events(&h), ["database_checked", "gateway_started", "gateway_stopped"]);
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn unreadable_database_is_logged() {
    let h = home("baddb");
    std::fs::write(h.join("spillway.db"), vec![0x5a; 4096]).unwrap();
    let st = cmd(&h).arg("--headless-test").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    assert_eq!(st.code(), Some(3));
    assert_eq!(events(&h), ["database_failed"]);
    let _ = std::fs::remove_dir_all(&h);
}
