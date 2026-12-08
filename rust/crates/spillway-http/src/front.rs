//! 先於路由執行的前置層(spec 9.1.4;CHG-20261108-01 AM-15 ⑥):
//! - Host/Origin 檢查(403 `host_not_allowed` / `origin_not_allowed`);
//! - 暫停中的桌面閘道:新的 `/v1`、`/mcp` 請求回 503 `gateway_paused`(CHG-20261208-02);
//! - 測試控制開啟時才把 `/__test__` 前綴中的 `%5F` 解碼(未開啟時不存在該路由,一律落到全域 404);
//! - `/api/*` 與(開啟時)`/__test__/*` 的回應加 `Cache-Control: no-store`、`X-Content-Type-Options: nosniff`。
//!
//! 不記錄任何 header 值。

use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::error::ApiError;

pub const TEST_PREFIX: &str = "/__test__";

fn ascii_values(headers: &HeaderMap, name: header::HeaderName) -> Option<Vec<&str>> {
    headers
        .get_all(name)
        .iter()
        .map(|v| std::str::from_utf8(v.as_bytes()).ok().filter(|s| s.is_ascii()))
        .collect()
}

/// 剛好一個 Host,且完整符合 `^(127\.0\.0\.1|localhost)(:[0-9]{1,5})?$`(不分大小寫;埠號不比對)。
pub fn host_ok(headers: &HeaderMap) -> bool {
    let Some(values) = ascii_values(headers, header::HOST) else { return false };
    let [host] = values.as_slice() else { return false };
    let (name, port) = match host.split_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (*host, None),
    };
    let name_ok = name.eq_ignore_ascii_case("127.0.0.1") || name.eq_ignore_ascii_case("localhost");
    let port_ok = port.is_none_or(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
    name_ok && port_ok
}

/// 沒有 Origin 放行;有則剛好一個且(不分大小寫)完整等於 `http://127.0.0.1:<port>` 或 `http://localhost:<port>`。
pub fn origin_ok(headers: &HeaderMap, port: u16) -> bool {
    let Some(values) = ascii_values(headers, header::ORIGIN) else { return false };
    match values.as_slice() {
        [] => true,
        [o] => {
            let o = o.to_ascii_lowercase();
            o == format!("http://127.0.0.1:{port}") || o == format!("http://localhost:{port}")
        }
        _ => false,
    }
}

/// 只解碼 `%5F`/`%5f`;解碼後以 `/__test__` 開頭(`/__test__` 本身或其下)才回傳新路徑。
pub fn decode_test_path(path: &str) -> Option<String> {
    if !path.contains('%') {
        return None;
    }
    let decoded = path.replace("%5F", "_").replace("%5f", "_");
    let under = decoded == TEST_PREFIX || decoded.starts_with(&format!("{TEST_PREFIX}/"));
    under.then_some(decoded)
}

fn is_test_path(path: &str) -> bool {
    path == TEST_PREFIX || path.starts_with(&format!("{TEST_PREFIX}/"))
}

/// 暫停時擋下的路徑:`/v1`、`/mcp` 本身與其下(`/v10`、`/api` 不算)。
pub fn pausable(path: &str) -> bool {
    ["/v1", "/mcp"].iter().any(|p| path.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
}

pub(crate) async fn front(State(st): State<Arc<AppState>>, mut req: Request, next: Next) -> Response {
    if !host_ok(req.headers()) {
        return ApiError::new(StatusCode::FORBIDDEN, "host_not_allowed", "Host 必須是 127.0.0.1 或 localhost").into_response();
    }
    if !origin_ok(req.headers(), st.port) {
        return ApiError::new(StatusCode::FORBIDDEN, "origin_not_allowed", "Origin 必須是本機的 spillway 位址").into_response();
    }
    if st.paused.load(Ordering::SeqCst) && pausable(req.uri().path()) {
        return ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "gateway_paused", "閘道已暫停,請在 Spillway 恢復閘道").into_response();
    }
    let control = st.control.is_some();
    if control && let Some(path) = decode_test_path(req.uri().path()) {
        let pq = match req.uri().query() {
            Some(q) => format!("{path}?{q}"),
            None => path,
        };
        let mut parts = req.uri().clone().into_parts();
        if let Ok(pq) = pq.parse() {
            parts.path_and_query = Some(pq);
            if let Ok(uri) = Uri::from_parts(parts) {
                *req.uri_mut() = uri;
            }
        }
    }
    let path = req.uri().path();
    let api_headers = path.starts_with("/api/") || (control && is_test_path(path));
    let mut resp = next.run(req).await;
    if api_headers {
        let h = resp.headers_mut();
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hm(pairs: &[(&str, &[u8])]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(header::HeaderName::from_bytes(k.as_bytes()).unwrap(), HeaderValue::from_bytes(v).unwrap());
        }
        h
    }

    #[test]
    fn host_rules() {
        for ok in ["127.0.0.1", "localhost", "LOCALHOST:8787", "127.0.0.1:1", "localhost:99999"] {
            assert!(host_ok(&hm(&[("host", ok.as_bytes())])), "{ok}");
        }
        for bad in [
            "[::1]",
            "[::1]:8787",
            "localhost.",
            "evil.localhost",
            "",
            "127.0.0.1:",
            "127.0.0.1:123456",
            "127.0.0.1:80a",
            "evil.example",
            "127.0.0.1 ",
        ] {
            assert!(!host_ok(&hm(&[("host", bad.as_bytes())])), "{bad:?}");
        }
        assert!(!host_ok(&hm(&[])), "缺 Host(HTTP/1.0)");
        assert!(!host_ok(&hm(&[("host", b"127.0.0.1"), ("host", b"127.0.0.1")])), "重複");
        assert!(!host_ok(&hm(&[("host", b"localh\xc3\xb6st")])), "非 ASCII");
    }

    #[test]
    fn origin_rules() {
        assert!(origin_ok(&hm(&[]), 8787));
        assert!(origin_ok(&hm(&[("origin", b"http://127.0.0.1:8787")]), 8787));
        assert!(origin_ok(&hm(&[("origin", b"HTTP://LOCALHOST:8787")]), 8787));
        for bad in ["http://127.0.0.1:8787/", "null", "http://127.0.0.1:8788", "http://evil.example", "https://localhost:8787"] {
            assert!(!origin_ok(&hm(&[("origin", bad.as_bytes())]), 8787), "{bad}");
        }
        assert!(!origin_ok(&hm(&[("origin", b"http://localhost:8787"), ("origin", b"http://localhost:8787")]), 8787));
    }

    #[test]
    fn pausable_paths() {
        for p in ["/v1", "/v1/", "/v1/chat/completions", "/mcp", "/mcp/", "/mcp/all"] {
            assert!(pausable(p), "{p}");
        }
        for p in ["/", "/v10", "/v1x/y", "/mcpx", "/api/settings", "/api/v1", "/api/mcp", "/V1", ""] {
            assert!(!pausable(p), "{p}");
        }
    }

    #[test]
    fn underscore_decoding_is_limited_to_test_prefix() {
        assert_eq!(decode_test_path("/%5F%5Ftest__/clock").as_deref(), Some("/__test__/clock"));
        assert_eq!(decode_test_path("/%5f_test__").as_deref(), Some("/__test__"));
        assert_eq!(decode_test_path("/__test__/clock"), None, "沒有 % 不改寫");
        assert_eq!(decode_test_path("/api/%5Fx"), None, "其他前綴不解碼");
        assert_eq!(decode_test_path("/%5F%5Ftest__x"), None);
        assert_eq!(decode_test_path("/%5F%5Ftest__/%41"), Some("/__test__/%41".into()), "只解 %5F");
    }
}
