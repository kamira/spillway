//! T12 L3(Windows):`spillway-desktop --headless-test` 內的閘道對 AM-13 範圍的 `/api` 情境,回應與 `spillway-rs serve` 相同;
//! 第二個實例遇到 `spillway.lock` 以結束碼 1 結束;stdin 關閉後正常關閉、結束碼 0。
//! 兩邊各用暫存 `SPILLWAY_HOME`,先以 `spillway-rs init` 簽發 token(桌面程式本筆不簽發),讓 `token_issued` 一致。
//! 需要同一 target 目錄下已建好 `spillway-rs.exe`:`cargo test -p spillway-desktop -p spillway-rs`。
#![cfg(windows)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn exe(name: &str) -> PathBuf {
    let me = std::env::current_exe().unwrap();
    me.ancestors()
        .skip(1)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("找不到 {name}(請以 cargo test -p spillway-desktop -p spillway-rs 一起建置)"))
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-desktop-l3-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn cmd(path: &Path, home: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new(path);
    c.env("SPILLWAY_HOME", home).env_remove("SPILLWAY_TEST_CONTROL").creation_flags(CREATE_NO_WINDOW);
    c
}

/// (狀態碼, 經正規化的 body)
fn request(port: u16, head: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(s, "{head}\r\nConnection: close\r\n\r\n").unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (h, body) = text.split_once("\r\n\r\n").unwrap();
    let status = h.split(' ').nth(1).unwrap().parse().unwrap();
    // `/api/settings` 的 port、data_dir 兩邊必然不同,其餘欄位逐一比
    let body = match serde_json::from_str::<serde_json::Value>(body) {
        Ok(mut v) => {
            if let Some(o) = v.as_object_mut() {
                for k in ["port", "data_dir"] {
                    if o.contains_key(k) {
                        o.insert(k.into(), serde_json::Value::Null);
                    }
                }
            }
            v.to_string()
        }
        Err(_) => body.to_owned(),
    };
    (status, body)
}

fn scenarios(port: u16) -> Vec<(u16, String)> {
    let host = format!("Host: 127.0.0.1:{port}");
    [
        format!("GET /api/settings/context HTTP/1.1\r\n{host}"),
        format!("GET /api/settings HTTP/1.1\r\n{host}"),
        format!("GET /no-such-path HTTP/1.1\r\n{host}"),
        format!("DELETE /api/settings/context HTTP/1.1\r\n{host}"),
        format!("GET /__test__/clock HTTP/1.1\r\n{host}"),
        "GET /api/settings/context HTTP/1.1\r\nHost: evil.example".to_owned(),
        format!("GET /api/settings/context HTTP/1.1\r\n{host}\r\nOrigin: http://evil.example"),
    ]
    .iter()
    .map(|h| request(port, h))
    .collect()
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_ready_http(port: u16, child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        assert!(child.try_wait().unwrap().is_none(), "serve 提前結束");
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("serve 未就緒");
}

#[test]
fn headless_gateway_matches_serve_and_single_instance() {
    let (rs, desk) = (exe("spillway-rs.exe"), exe("spillway-desktop.exe"));
    let (hd, hs) = (home("desk"), home("serve"));
    for h in [&hd, &hs] {
        assert!(cmd(&rs, h).arg("init").stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success());
    }

    // 桌面程式(無頭)
    let pd = free_port();
    let mut d = Kill(
        cmd(&desk, &hd)
            .args(["--headless-test", "--port", &pd.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(d.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert_eq!(line.trim(), format!("ready 127.0.0.1:{pd}"));

    // spillway-rs serve
    let ps = free_port();
    let mut s = Kill(cmd(&rs, &hs).args(["serve", "--port", &ps.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    wait_ready_http(ps, &mut s.0);

    let (a, b) = (scenarios(pd), scenarios(ps));
    assert_eq!(a, b, "桌面程式內的閘道與 spillway-rs serve 回應不同");
    assert_eq!(a[0].0, 200);
    assert!(a[1].1.contains("\"token_issued\":true"));

    // 單一實例:同一資料目錄的第二個桌面程式結束碼 1,不監聽
    let p2 = free_port();
    let second = cmd(&desk, &hd).args(["--headless-test", "--port", &p2.to_string()]).stdin(Stdio::null()).output().unwrap();
    assert_eq!(second.status.code(), Some(1));
    assert!(TcpStream::connect(("127.0.0.1", p2)).is_err());

    // stdin 關閉 → 正常關閉,結束碼 0
    drop(d.0.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(15);
    let code = loop {
        if let Some(st) = d.0.try_wait().unwrap() {
            break st.code();
        }
        assert!(Instant::now() < deadline, "stdin 關閉後未結束");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(code, Some(0));
    drop(s);
    let _ = std::fs::remove_dir_all(&hd);
    let _ = std::fs::remove_dir_all(&hs);
}
