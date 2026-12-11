//! L2:真的在 127.0.0.1 的暫時埠上跑 router(含前置層),以原始 HTTP/1.1 請求驗證(不另加 HTTP 用戶端相依)。

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::*;
use crate::clock::parse_time;

struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
    fn code(&self) -> String {
        self.json()["error"]["code"].as_str().unwrap_or_default().to_string()
    }
}

/// 送一個原始請求(`head` 不含結尾空行;自動加 Content-Length 與 Connection: close)。
fn raw(port: u16, head: &str, body: &str) -> Resp {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let req = format!("{head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).unwrap();
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").expect("回應沒有 header 結尾");
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers = lines.filter_map(|l| l.split_once(": ").map(|(k, v)| (k.to_string(), v.to_string()))).collect();
    Resp { status, headers, body: buf[split + 4..].to_vec() }
}

fn req(port: u16, method: &str, path: &str, body: &str) -> Resp {
    raw(port, &format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}"), body)
}

struct Server {
    port: u16,
    dir: PathBuf,
    rt: tokio::runtime::Runtime,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start(tag: &str, control: Option<ControlConfig>) -> Server {
    start_with(tag, control, Arc::default())
}

fn start_with(tag: &str, control: Option<ControlConfig>, paused: Arc<AtomicBool>) -> Server {
    let dir = std::env::temp_dir().join(format!("spillway-http-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join(spillway_core::db::DB_FILENAME);
    drop(spillway_core::db::open(&db_path).unwrap());
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let a = app(ServerConfig { db_path, data_dir: dir.clone(), port, control, paused });
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    rt.spawn(run(listener, a, async {
        let _ = rx.await;
    }));
    Server { port, dir, rt, stop: Some(tx) }
}

const START: &str = "2026-11-01T12:00:00Z";

fn fake_clock() -> Option<ControlConfig> {
    Some(ControlConfig { start_time: parse_time(START), rng_seed: Some(i64::MIN) })
}

#[test]
fn settings_context_defaults_and_overview() {
    let s = start("settings", None);
    let r = req(s.port, "GET", "/api/settings/context", "");
    assert_eq!(r.status, 200);
    assert_eq!(r.body, br#"{"record_context_default":true,"context_retention_days":7,"context_max_bytes":262144}"#);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    let o = req(s.port, "GET", "/api/settings", "").json();
    assert_eq!(o["token_issued"], false);
    assert_eq!(o["first_run"], true);
    assert_eq!(o["port"], s.port);
    assert_eq!(o["counts"]["ledger_ok"], 0);
    assert_eq!(o["context"]["payload_bytes"], 0);
    // token 寫入後 token_issued 變 true;回應不含 token 或雜湊
    let c = spillway_core::db::open(&s.dir.join(spillway_core::db::DB_FILENAME)).unwrap();
    let t = spillway_core::token::ensure_access_token(&c).unwrap().unwrap();
    let r = req(s.port, "GET", "/api/settings", "");
    assert_eq!(r.json()["token_issued"], true);
    let text = String::from_utf8_lossy(&r.body).into_owned();
    assert!(!text.contains(t.expose()) && !text.contains(&spillway_core::token::hash_access_token(t.expose())));
    drop(s.rt.handle().clone());
}

/// CHG-20261208-02 T1:暫停只擋 `/v1`、`/mcp`;Host、Origin 檢查仍在前面;恢復後照舊。
#[test]
fn paused_gateway_refuses_v1_and_mcp_only() {
    let paused = Arc::new(AtomicBool::new(false));
    let s = start_with("paused", None, paused.clone());
    let p = s.port;
    let before = req(p, "POST", "/v1/chat/completions", "{}");
    assert_ne!(before.status, 503);
    paused.store(true, Ordering::SeqCst);
    for (method, path) in
        [("POST", "/v1/chat/completions"), ("GET", "/v1/models?x=1"), ("GET", "/v1"), ("POST", "/mcp"), ("DELETE", "/mcp/all")]
    {
        let r = req(p, method, path, "{}");
        assert_eq!((r.status, r.code().as_str()), (503, "gateway_paused"), "{method} {path}");
    }
    assert_eq!(req(p, "GET", "/v10", "").status, 404);
    assert_eq!(req(p, "GET", "/api/settings/context", "").status, 200);
    let r = raw(p, "POST /v1/chat/completions HTTP/1.1
Host: evil.example", "{}");
    assert_eq!((r.status, r.code().as_str()), (403, "host_not_allowed"));
    let r = raw(p, &format!("POST /mcp HTTP/1.1
Host: 127.0.0.1:{p}
Origin: http://evil.example"), "{}");
    assert_eq!((r.status, r.code().as_str()), (403, "origin_not_allowed"));
    paused.store(false, Ordering::SeqCst);
    let after = req(p, "POST", "/v1/chat/completions", "{}");
    assert_eq!((after.status, after.body), (before.status, before.body));
}

/// 暫停前已進入的請求照常做完(`/v1` 尚未移植,以同一個前置層加一個慢的處理函式驗證)。
#[test]
fn request_in_flight_when_paused_completes() {
    let paused = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(AppState { db_path: PathBuf::new(), data_dir: PathBuf::new(), port, control: None, paused: paused.clone() });
    let (e, r) = (entered.clone(), release.clone());
    let slow = get(move || async move {
        e.notify_one();
        r.notified().await;
        "done"
    });
    let a = Router::new().route("/v1/slow", slow).layer(axum::middleware::from_fn_with_state(state, front::front));
    rt.spawn(run(listener, a, std::future::pending()));
    let t = std::thread::spawn(move || req(port, "GET", "/v1/slow", ""));
    rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), entered.notified()).await }).unwrap();
    paused.store(true, Ordering::SeqCst);
    assert_eq!(req(port, "GET", "/v1/slow", "").status, 503, "新的請求被擋");
    release.notify_one();
    let first = t.join().unwrap();
    assert_eq!((first.status, first.body.as_slice()), (200, b"done".as_slice()));
}

#[test]
fn global_404_and_405_format() {
    let s = start("errors", None);
    let r = req(s.port, "GET", "/no-such-path-xyz", "{}");
    assert_eq!(r.status, 404);
    assert_eq!(r.body, br#"{"error":{"code":"not_found","message":"Not Found"}}"#);
    let r = req(s.port, "DELETE", "/api/settings/context", "");
    assert_eq!(r.status, 405);
    assert_eq!(r.code(), "method_not_allowed");
}

#[test]
fn control_off_every_variant_is_the_global_404() {
    let s = start("off", None);
    let baseline = req(s.port, "GET", "/no-such-path-xyz", "{}").body;
    for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
        for path in [
            "/__test__",
            "/__test__/",
            "/__test__/clock",
            "/__test__/clock/",
            "/%5F%5Ftest__/clock",
            "/__test__/retention/tick",
            "/__test__/raw/deployment-params",
            "/__test__/no-such",
        ] {
            let r = req(s.port, method, path, r#"{"set":"2026-11-01T12:00:00Z"}"#);
            assert_eq!((r.status, &r.body), (404, &baseline), "{method} {path}");
        }
    }
}

#[test]
fn host_and_origin_are_checked_before_routing() {
    let s = start("host", fake_clock());
    let p = s.port;
    let r = raw(p, &format!("GET /__test__/clock HTTP/1.1\r\nHost: evil.example:{p}"), "");
    assert_eq!((r.status, r.code().as_str()), (403, "host_not_allowed"));
    let r = raw(p, "GET /no-such HTTP/1.1\r\nHost: [::1]", "");
    assert_eq!((r.status, r.code().as_str()), (403, "host_not_allowed"), "未知路徑也先檢查 Host");
    let r = raw(p, "GET /api/settings/context HTTP/1.0", "");
    assert_eq!((r.status, r.code().as_str()), (403, "host_not_allowed"), "HTTP/1.0 無 Host");
    let r = raw(p, &format!("GET /api/settings/context HTTP/1.1\r\nHost: localhost:{p}\r\nHost: localhost:{p}"), "");
    assert_eq!(r.status, 403, "重複 Host");
    let r = raw(
        p,
        &format!("POST /__test__/clock HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nOrigin: http://evil.example"),
        r#"{"advance_seconds": 1}"#,
    );
    assert_eq!((r.status, r.code().as_str()), (403, "origin_not_allowed"));
    let r = raw(p, &format!("GET /api/settings/context HTTP/1.1\r\nHost: LOCALHOST:{p}\r\nOrigin: http://localhost:{p}"), "");
    assert_eq!(r.status, 200);
    assert_eq!(req(p, "GET", "/__test__/clock", "").json()["now"], START, "被拒的請求沒有生效");
}

#[test]
fn control_clock_rng_and_headers() {
    let s = start("clock", fake_clock());
    let p = s.port;
    for path in ["/__test__/clock", "/%5F%5Ftest__/clock", "/%5f%5ftest__/clock"] {
        let r = req(p, "GET", path, "");
        assert_eq!(r.status, 200, "{path}");
        assert_eq!(r.json(), serde_json::json!({"controllable": true, "now": START}));
        assert_eq!(r.header("cache-control"), Some("no-store"));
        assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    }
    let adv = |n: &str| req(p, "POST", "/__test__/clock", &format!(r#"{{"advance_seconds": {n}}}"#));
    assert_eq!(adv("90").json()["now"], "2026-11-01T12:01:30Z");
    let r = req(p, "POST", "/__test__/clock", r#"{"set": "2026-10-01T00:00:00Z"}"#);
    assert_eq!(r.body, br#"{"now":"2026-10-01T00:00:00Z"}"#);
    let r = req(p, "POST", "/__test__/clock", r#"{"bogus": 1}"#);
    assert_eq!((r.status, r.code().as_str()), (422, "validation_error"));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    // 上限:9999-12-31T23:59:59Z 再推進 1 秒 → 422,時鐘不變
    req(p, "POST", "/__test__/clock", r#"{"set": "9999-12-31T23:59:59Z"}"#);
    let r = adv("1");
    assert_eq!((r.status, r.code().as_str()), (422, "validation_error"));
    assert_eq!(req(p, "GET", "/__test__/clock", "").json()["now"], "9999-12-31T23:59:59Z");
    let r = req(p, "POST", "/__test__/clock", r#"{"set": "0001-01-01T00:00:00Z"}"#);
    assert_eq!(r.status, 200, "下限可設定");
    assert_eq!(req(p, "GET", "/__test__/rng", "").body, br#"{"seeded":true,"seed":-9223372036854775808}"#);
}

#[test]
fn control_system_clock_and_unseeded_rng() {
    let s = start("sysclock", Some(ControlConfig { start_time: None, rng_seed: None }));
    let p = s.port;
    let body = req(p, "GET", "/__test__/clock", "").json();
    assert_eq!(body["controllable"], false);
    let now = parse_time(body["now"].as_str().unwrap()).unwrap();
    assert!((now - time::OffsetDateTime::now_utc()).whole_seconds().abs() < 120);
    for b in [r#"{"advance_seconds": 1}"#, r#"{"set": "2026-11-01T12:00:00Z"}"#] {
        let r = req(p, "POST", "/__test__/clock", b);
        assert_eq!((r.status, r.code().as_str()), (409, "clock_not_controllable"), "{b}");
    }
    let r = req(p, "POST", "/__test__/clock", "{}");
    assert_eq!(r.status, 422, "body 格式先於狀態檢查");
    assert_eq!(req(p, "GET", "/__test__/rng", "").body, br#"{"seeded":false,"seed":null}"#);
}

#[test]
fn unimplemented_control_endpoints_are_501_with_headers_and_405_for_other_methods() {
    let s = start("gaps", fake_clock());
    let p = s.port;
    for (method, path) in CONTROL_ENDPOINTS {
        let path = format!("/__test__{}", path.replace("{id}", "x"));
        let r = req(p, method, &path, if method == "POST" { "{}" } else { "" });
        assert!(matches!(r.status, 200 | 422 | 501), "{method} {path}: {}", r.status);
        assert_eq!(r.header("cache-control"), Some("no-store"), "{method} {path}");
        assert_eq!(r.header("x-content-type-options"), Some("nosniff"), "{method} {path}");
        for other in ["PUT", "PATCH", "DELETE"] {
            let r = req(p, other, &path, "");
            assert_eq!((r.status, r.code().as_str()), (405, "method_not_allowed"), "{other} {path}");
        }
    }
    assert_eq!(req(p, "GET", "/__test__/no-such", "").status, 404);
}
