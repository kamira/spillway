//! spillway HTTP 層(CHG-20261201-02 T9;決策 18 / CHG-20261108-01 AM-13 範圍):
//! `GET /api/settings/context`、`GET /api/settings`、9.1.4 Host/Origin、全域 404、9.1.2 格式的 405、
//! 測試控制開啟時的 `GET`/`POST /__test__/clock` 與 `GET /__test__/rng`。13.4 的其他控制端點回 501
//! `not_implemented`(列 `rust_gaps.toml`),仍帶 `no-store` / `nosniff`、不支援的方法仍回 405。

pub mod clock;
pub mod error;
pub mod front;
pub mod testctl;

mod api;
mod control;

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use axum::Router;
use axum::routing::{MethodRouter, get, post};
use time::OffsetDateTime;

use crate::clock::Clock;
use crate::error::ApiError;

/// 啟動 HTTP 層所需的設定。
pub struct ServerConfig {
    pub db_path: PathBuf,
    /// `GET /api/settings` 的 `data_dir`(與 Python 相同:資料庫檔的上層,不另做正規化)。
    pub data_dir: PathBuf,
    /// 綁定埠(Origin 檢查與 `GET /api/settings` 用)。
    pub port: u16,
    /// 測試控制開啟時的設定;None 時不掛載 `/__test__`。
    pub control: Option<ControlConfig>,
    /// 暫停旗標(CHG-20261208-02):為 true 時新的 `/v1`、`/mcp` 請求回 503 `gateway_paused`。
    /// 由桌面程式切換;不提供暫停的呼叫端給 `Arc::default()`。
    pub paused: Arc<AtomicBool>,
}

pub struct ControlConfig {
    pub start_time: Option<OffsetDateTime>,
    pub rng_seed: Option<i64>,
}

pub(crate) struct ControlState {
    pub clock: Clock,
    pub rng_seed: Option<i64>,
}

pub(crate) struct AppState {
    pub db_path: PathBuf,
    pub data_dir: PathBuf,
    pub port: u16,
    pub control: Option<ControlState>,
    pub paused: Arc<AtomicBool>,
}

/// spec 13.4 全部(方法, 路徑);本筆實作 clock 與 rng,其餘回 501。
pub const CONTROL_ENDPOINTS: [(&str, &str); 15] = [
    ("GET", "/clock"),
    ("POST", "/clock"),
    ("GET", "/rng"),
    ("POST", "/ledger"),
    ("POST", "/payloads"),
    ("POST", "/cooldowns"),
    ("POST", "/raw/deployment-params"),
    ("POST", "/retention/run"),
    ("GET", "/retention"),
    ("POST", "/retention/tick"),
    ("GET", "/health-cache"),
    ("GET", "/cli-slots"),
    ("POST", "/cli-slots/acquire"),
    ("POST", "/cli-slots/release"),
    ("GET", "/mcp/sessions/{id}"),
];

/// 建出完整的 app(前置層 + 路由)。
pub fn app(cfg: ServerConfig) -> Router {
    let state = Arc::new(AppState {
        db_path: cfg.db_path,
        data_dir: cfg.data_dir,
        port: cfg.port,
        control: cfg.control.map(|c| ControlState { clock: Clock::new(c.start_time), rng_seed: c.rng_seed }),
        paused: cfg.paused,
    });
    let inner = routes(state.clone());
    // 前置層掛在外層 router 上,內層 router 才依改寫後的 URI 路由(`%5F` 解碼必須先於路由)
    Router::new().fallback_service(inner).layer(axum::middleware::from_fn_with_state(state, front::front))
}

fn routes(state: Arc<AppState>) -> Router {
    let mut r: Router<Arc<AppState>> =
        Router::new().route("/api/settings/context", get(api::context)).route("/api/settings", get(api::overview));
    if state.control.is_some() {
        let mut paths: Vec<(&str, MethodRouter<Arc<AppState>>)> = Vec::new();
        for (method, path) in CONTROL_ENDPOINTS {
            let handler: MethodRouter<Arc<AppState>> = match (method, path) {
                ("GET", "/clock") => get(control::clock_get),
                ("POST", "/clock") => post(control::clock_post),
                ("GET", "/rng") => get(control::rng),
                ("GET", _) => get(not_implemented),
                _ => post(not_implemented),
            };
            match paths.iter_mut().find(|(p, _)| *p == path) {
                Some((_, mr)) => *mr = std::mem::take(mr).merge(handler),
                None => paths.push((path, handler)),
            }
        }
        for (path, mr) in paths {
            r = r.route(&format!("{}{path}", front::TEST_PREFIX), mr);
        }
    }
    r.fallback(|| async { ApiError::not_found() })
        .method_not_allowed_fallback(|| async { ApiError::method_not_allowed() })
        .with_state(state)
}

async fn not_implemented() -> ApiError {
    ApiError::not_implemented()
}

/// 以既有的 listener 服務,`shutdown` 完成時停止接受新連線並等待進行中的請求(上限由呼叫端控制)。
pub async fn run(
    listener: tokio::net::TcpListener,
    app: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, app).with_graceful_shutdown(shutdown).await
}

#[cfg(test)]
mod tests;
