//! T13 L4:真實的 `spillway-desktop.exe`(暫存 `SPILLWAY_HOME`)經 UI Automation:
//! 走訪並記錄元件樹;依名稱點七個導覽項(各截一張圖,並確認 `desktop.json` 記下該頁);關閉主視窗後
//! `GET /api/settings/context` 仍回 200(縮到系統匣);同一資料目錄的第二個實例顯示「已在執行」訊息框、按確定後結束碼 1
//! 且沒有監聽埠;以測試專用結束通道(關閉 stdin)結束後結束碼 0、行程不殘留。系統匣選單本身由擁有者目視(D47)。
//!
//! 產物:`artifacts/m5-skel/desktop/`(`*.png`、`uia-walk.txt`)。需要互動式桌面工作階段:
//! `cargo test -p spillway-desktop -p spillway-desktop-e2e --offline --locked -- --ignored`(先建好 spillway-desktop.exe)。
#![cfg(windows)]

use std::io::Read;
use std::net::TcpStream;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use spillway_desktop_e2e::serde_json_free::parse;
use spillway_desktop_e2e::{UIA_SCRIPT, contains, format_walk};

const MAIN_TITLE: &str = "Spillway 分洪道";
const BOX_TITLE: &str = "Spillway";
const PAGES: [(&str, &str); 7] = [
    ("總覽", "overview"),
    ("成員", "members"),
    ("Route 與群組", "routes"),
    ("MCP 設定", "mcp"),
    ("帳本", "ledger"),
    ("日誌", "logs"),
    ("設定", "settings"),
];
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// 兩個測試都依視窗標題找視窗,不能同時執行。
static SCREEN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn desktop_exe() -> PathBuf {
    let me = std::env::current_exe().unwrap();
    me.ancestors()
        .skip(1)
        .map(|d| d.join("spillway-desktop.exe"))
        .find(|p| p.is_file())
        .expect("找不到 spillway-desktop.exe(以 cargo test -p spillway-desktop -p spillway-desktop-e2e 一起建置)")
}

/// cargo test 以套件目錄為工作目錄:repo 根目錄在上三層。
fn artifacts() -> PathBuf {
    let d = Path::new("../../../artifacts/m5-skel/desktop");
    std::fs::create_dir_all(d).unwrap();
    // canonicalize 回傳 `\\?\` 形式,.NET Framework 的 Image.Save 不接受:去掉前綴
    let full = std::fs::canonicalize(d).unwrap();
    PathBuf::from(full.to_string_lossy().trim_start_matches(r"\\?\").to_string())
}

struct Uia {
    script: PathBuf,
}

impl Uia {
    fn new() -> Uia {
        let script = std::env::temp_dir().join(format!("spillway-uia-{}.ps1", std::process::id()));
        // PowerShell 5.1 讀無 BOM 的檔案時以系統字碼頁解碼:加 UTF-8 BOM
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(UIA_SCRIPT.as_bytes());
        std::fs::write(&script, bytes).unwrap();
        Uia { script }
    }

    fn run(&self, args: &[&str]) -> String {
        let out = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&self.script)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        assert!(out.status.success(), "uia {args:?} 失敗:{}", String::from_utf8_lossy(&out.stderr));
        stdout
    }
}

impl Drop for Uia {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.script);
    }
}

struct Proc(Child);
impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn http_status(port: u16, path: &str) -> Option<u16> {
    use std::io::Write;
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").ok()?;
    let mut b = Vec::new();
    s.read_to_end(&mut b).ok()?;
    String::from_utf8_lossy(&b).split(' ').nth(1)?.parse().ok()
}

fn wait<T>(what: &str, secs: u64, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < deadline, "等待逾時:{what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// 訊息框的確定鈕:UIA 角色可能是 Button 或 Pane(實測為 Pane),依名稱找。
fn first_button(n: &spillway_desktop_e2e::serde_json_free::Node) -> Option<String> {
    if ["確定", "OK"].contains(&n.name.as_str()) {
        return Some(n.name.clone());
    }
    n.children.iter().find_map(first_button)
}

fn last_page(home: &Path) -> Option<String> {
    let text = std::fs::read_to_string(home.join("desktop.json")).ok()?;
    let key = "\"last_page\": \"";
    let i = text.find(key)? + key.len();
    Some(text[i..].split('"').next()?.to_owned())
}

#[test]
#[ignore = "需要互動式桌面工作階段;以 --ignored 執行"]
fn real_desktop_exe_navigation_tray_close_single_instance_and_exit() {
    let _screen = SCREEN.lock().unwrap_or_else(|e| e.into_inner());
    let out = artifacts();
    let uia = Uia::new();
    let home = std::env::temp_dir().join(format!("spillway-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let port = free_port();
    let mut app = Proc(
        Command::new(desktop_exe())
            .args(["--port", &port.to_string(), "--test-exit-on-stdin-eof"])
            .env("SPILLWAY_HOME", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait("閘道就緒", 30, || (http_status(port, "/api/settings/context") == Some(200)).then_some(()));

    // 走訪並記錄
    let tree = parse(&uia.run(&["walk", MAIN_TITLE])).expect("走訪結果不是預期的 JSON");
    std::fs::write(out.join("uia-walk.txt"), format_walk(&tree)).unwrap();
    for (title, _) in PAGES {
        assert!(contains(&tree, "Button", title), "元件樹沒有導覽項「{title}」");
    }
    assert!(format_walk(&tree).contains("閘道執行中 127.0.0.1:"), "狀態列未顯示閘道執行中");

    // 七個導覽項:點擊 → desktop.json 記下該頁 → 截圖
    for (i, (title, key)) in PAGES.iter().enumerate() {
        uia.run(&["invoke", MAIN_TITLE, title]);
        wait(&format!("切到 {title}"), 10, || (last_page(&home).as_deref() == Some(*key)).then_some(()));
        let png = out.join(format!("{}-{key}.png", i + 1));
        uia.run(&["shot", MAIN_TITLE, png.to_str().unwrap()]);
        assert!(std::fs::metadata(&png).unwrap().len() > 1000, "{png:?} 太小");
    }

    // 關閉主視窗 → 縮到系統匣:行程仍在、閘道仍回應
    uia.run(&["close", MAIN_TITLE]);
    std::thread::sleep(Duration::from_secs(1));
    assert!(app.0.try_wait().unwrap().is_none(), "關閉主視窗後行程不應結束");
    assert_eq!(http_status(port, "/api/settings/context"), Some(200));

    // 第二個實例:訊息框 → 確定 → 結束碼 1,沒有監聽埠
    let p2 = free_port();
    let mut second = Proc(
        Command::new(desktop_exe())
            .args(["--port", &p2.to_string()])
            .env("SPILLWAY_HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let walk2 = wait("單一實例訊息框", 20, || {
        let o = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&uia.script)
            .args(["walk", BOX_TITLE])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
    });
    let box_tree = parse(walk2.trim()).unwrap();
    assert!(format_walk(&box_tree).contains("Spillway 已在執行"), "訊息框文字:\n{}", format_walk(&box_tree));
    uia.run(&["shot", BOX_TITLE, out.join("8-single-instance.png").to_str().unwrap()]);
    std::fs::write(out.join("uia-walk-single-instance.txt"), format_walk(&box_tree)).unwrap();
    // 訊息框只有一個按鈕(MB_OK);名稱依系統語言而異(例如「確定」「OK」),取樹中的那一個
    let ok_button = first_button(&box_tree).expect("訊息框沒有按鈕");
    uia.run(&["press", BOX_TITLE, &ok_button]);
    let code = wait("第二個實例結束", 15, || second.0.try_wait().unwrap().map(|s| s.code()));
    assert_eq!(code, Some(1));
    assert!(TcpStream::connect(("127.0.0.1", p2)).is_err(), "第二個實例不應監聽");

    // 測試專用結束通道:關閉 stdin → 正常關閉 → 結束碼 0,不殘留
    drop(app.0.stdin.take());
    let code = wait("主程式結束", 40, || app.0.try_wait().unwrap().map(|s| s.code()));
    assert_eq!(code, Some(0));
    assert!(http_status(port, "/api/settings/context").is_none(), "結束後不應再監聽");
    let _ = std::fs::remove_dir_all(&home);
}

/// CHG-20261208-02 T1、T2 L4:從視窗功能表暫停(`/v1` 回 503、狀態列改變、`/api` 照常)、暫停中重新啟動仍暫停、恢復;
/// 再對登出監看視窗送與登出相同的訊息:行程在 5 秒內以結束碼 0 結束。不會登出目前的使用者。
#[test]
#[ignore = "需要互動式桌面工作階段;以 --ignored 執行"]
fn gateway_menu_pause_and_simulated_logoff() {
    let _screen = SCREEN.lock().unwrap_or_else(|e| e.into_inner());
    let out = artifacts();
    let uia = Uia::new();
    let home = std::env::temp_dir().join(format!("spillway-e2e-pause-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let port = free_port();
    let mut app = Proc(
        Command::new(desktop_exe())
            .args(["--port", &port.to_string(), "--test-exit-on-stdin-eof"])
            .env("SPILLWAY_HOME", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait("閘道就緒", 30, || (http_status(port, "/api/settings/context") == Some(200)).then_some(()));
    let running = http_status(port, "/v1/models");
    assert!(running.is_some() && running != Some(503), "{running:?}");
    let shows = |text: &str| {
        let want = format!("{text} 127.0.0.1:{port}");
        wait(&want, 20, || format_walk(&parse(&uia.run(&["walk", MAIN_TITLE])).ok()?).contains(&want).then_some(()));
    };
    shows("閘道執行中");

    uia.run(&["menu", MAIN_TITLE, "暫停閘道"]);
    shows("閘道已暫停");
    assert_eq!(http_status(port, "/v1/models"), Some(503));
    assert_eq!(http_status(port, "/mcp"), Some(503));
    assert_eq!(http_status(port, "/api/settings/context"), Some(200));
    uia.run(&["shot", MAIN_TITLE, out.join("9-paused.png").to_str().unwrap()]);

    uia.run(&["menu", MAIN_TITLE, "重新啟動閘道"]);
    std::thread::sleep(Duration::from_secs(2));
    shows("閘道已暫停");
    assert_eq!(http_status(port, "/v1/models"), Some(503), "重新啟動後仍暫停");

    uia.run(&["menu", MAIN_TITLE, "恢復閘道"]);
    shows("閘道執行中");
    assert_eq!(http_status(port, "/v1/models"), running);

    let reply = uia.run(&["endsession", MAIN_TITLE]);
    assert!(reply.contains("\"agreed\":true"), "{reply}");
    let code = wait("登出後結束", 5, || app.0.try_wait().unwrap().map(|s| s.code()));
    assert_eq!(code, Some(0));
    let _ = std::fs::remove_dir_all(&home);
}

/// CHG-20261218-01 T1 L4:真實執行檔的功能表——「匯入設定…」切到設定頁並打開匯入對話框(截圖);
/// 「工具 › 低額度通知」寫入 desktop.json;「閘道 › 清除所有冷卻」可執行。只用暫存資料目錄。
#[test]
#[ignore = "需要互動式桌面工作階段;以 --ignored 執行"]
fn menu_items_open_dialogs_and_toggle_settings() {
    let _screen = SCREEN.lock().unwrap_or_else(|e| e.into_inner());
    let out = Path::new("../../../artifacts/chg-20261218-01");
    std::fs::create_dir_all(out).unwrap();
    let out = PathBuf::from(std::fs::canonicalize(out).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string());
    let uia = Uia::new();
    let home = std::env::temp_dir().join(format!("spillway-e2e-menu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let port = free_port();
    let _app = Proc(
        Command::new(desktop_exe())
            .args(["--port", &port.to_string(), "--test-exit-on-stdin-eof"])
            .env("SPILLWAY_HOME", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait("閘道就緒", 30, || (http_status(port, "/api/settings/context") == Some(200)).then_some(()));
    let walk = || format_walk(&parse(&uia.run(&["walk", MAIN_TITLE])).unwrap());

    uia.run(&["menu", MAIN_TITLE, "匯入設定…"]);
    wait("匯入對話框", 20, || walk().contains("預覽匯入").then_some(()));
    assert_eq!(last_page(&home).as_deref(), Some("settings"), "切到設定頁");
    uia.run(&["shot", MAIN_TITLE, out.join("menus.png").to_str().unwrap()]);
    assert!(std::fs::metadata(out.join("menus.png")).unwrap().len() > 0);

    // 本 crate 不依賴 serde_json:去掉空白後比對
    let low_quota = || -> Option<bool> {
        let text: String = std::fs::read_to_string(home.join("desktop.json")).ok()?.split_whitespace().collect();
        if text.contains("\"low_quota_notify\":false") {
            Some(false)
        } else if text.contains("\"low_quota_notify\":true") {
            Some(true)
        } else {
            None
        }
    };
    uia.run(&["menu", MAIN_TITLE, "低額度通知"]);
    wait("低額度通知關閉", 20, || (low_quota() == Some(false)).then_some(()));
    uia.run(&["menu", MAIN_TITLE, "低額度通知"]);
    wait("低額度通知開啟", 20, || (low_quota() == Some(true)).then_some(()));

    uia.run(&["menu", MAIN_TITLE, "清除所有冷卻"]);
    std::fs::write(out.join("menu-walk.txt"), walk()).unwrap();
    drop(_app);
    let _ = std::fs::remove_dir_all(&home);
}
