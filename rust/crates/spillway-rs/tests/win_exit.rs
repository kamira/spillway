//! T9 L4(Windows):實際啟動 `spillway-rs serve`(暫存 `SPILLWAY_HOME`),就緒判定(spec 14.4)成立、
//! 只監聽 127.0.0.1;Ctrl-C → 結束碼 130,Ctrl-Break → 143(決策 8)。
//!
//! 受測行程以 `CREATE_NO_WINDOW` 啟動(有自己的隱藏主控台),本測試暫時附加到該主控台送事件
//! (`spillway_platform::send_console_ctrl`)。主控台附加是行程層級的狀態,兩個情境放在同一個測試依序執行。
//!
//! 經 WSL interop 執行時主控台事件送不到受測行程(實測 Ctrl-C、Ctrl-Break 皆然),故標 `#[ignore]`:
//! 在 WSL 交叉建置後,從 Windows PowerShell 直接執行測試檔並加 `--ignored`。
#![cfg(windows)]

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 往上層找 `spillway-rs.exe`(整合測試執行檔的位置依 cargo 的 build-dir 版面而定,
/// 1.100 為 `<profile>/build/<crate>/<hash>/out/`,bin 在 `<profile>/`)。不用編譯期的 `CARGO_BIN_EXE_*`:
/// WSL 交叉建置時那是 `/home/...` 路徑,Windows 讀不到。
fn exe() -> PathBuf {
    let me = std::env::current_exe().unwrap();
    me.ancestors()
        .skip(1)
        .map(|d| d.join("spillway-rs.exe"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("在 {me:?} 的上層找不到 spillway-rs.exe"))
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn get_status(port: u16, path: &str) -> Option<u16> {
    let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(500)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).ok()?;
    String::from_utf8_lossy(&buf).split(' ').nth(1)?.parse().ok()
}

/// 對外的本機 IPv4(UDP connect 不送封包);沒有時為 None。
fn lan_ip() -> Option<IpAddr> {
    let u = UdpSocket::bind("0.0.0.0:0").ok()?;
    u.connect("192.0.2.1:9").ok()?;
    Some(u.local_addr().ok()?.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

struct Serve {
    child: Child,
    port: u16,
}

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(home: &PathBuf) -> Serve {
    let port = free_port();
    let child = Command::new(exe())
        .args(["serve", "--port", &port.to_string()])
        .env("SPILLWAY_HOME", home)
        .env_remove("SPILLWAY_TEST_CONTROL")
        .env("SPILLWAY_TEST_GRACEFUL_TIMEOUT", "3")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("無法啟動 {:?}:{e}", exe()));
    let mut s = Serve { child, port };
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(s.child.try_wait().unwrap().is_none(), "serve 提前結束");
        if get_status(port, "/api/settings/context") == Some(200) {
            return s;
        }
        assert!(Instant::now() < deadline, "serve 未在 30 秒內就緒");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_code(s: &mut Serve) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(st) = s.child.try_wait().unwrap() {
            return st.code().unwrap();
        }
        assert!(Instant::now() < deadline, "送出主控台事件後 20 秒內未結束");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "主控台事件經 WSL interop 送不到子行程;在 Windows 主控台直接執行測試檔並加 --ignored"]
fn serve_ready_loopback_only_and_console_exit_codes() {
    let home = std::env::temp_dir().join(format!("spillway-rs-win-exit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);

    let mut s = start(&home);
    if let Some(ip) = lan_ip() {
        assert!(
            TcpStream::connect_timeout(&SocketAddr::new(ip, s.port), Duration::from_secs(1)).is_err(),
            "不得在 {ip} 上監聽"
        );
    }
    spillway_platform::send_console_ctrl(s.child.id(), false).expect("送 Ctrl-C");
    assert_eq!(wait_code(&mut s), 130, "Ctrl-C");

    let mut s = start(&home);
    spillway_platform::send_console_ctrl(s.child.id(), true).expect("送 Ctrl-Break");
    assert_eq!(wait_code(&mut s), 143, "Ctrl-Break");

    let _ = std::fs::remove_dir_all(&home);
}
