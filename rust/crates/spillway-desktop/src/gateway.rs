//! 背景閘道(CHG-20261201-02 T12):tokio 執行期在背景執行緒跑 `spillway-http`,主執行緒留給 GUI 事件迴圈。
//! 狀態變化經呼叫端給的 `notify` 送出(GUI 以 `slint::invoke_from_event_loop` 轉回主執行緒)。
//! `shutdown()` 與 spec 14.1 的正常關閉相同:停止接受新連線,等待進行中的請求至多 `grace`(預設 30 秒),逾時強制結束。

use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::view::GatewayStatus;

pub const GRACE: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct GatewayConfig {
    pub db_path: PathBuf,
    pub data_dir: PathBuf,
    /// 0 表示由系統挑選(測試用)。
    pub port: u16,
    pub grace: Duration,
}

pub type Notify = Arc<dyn Fn(GatewayStatus) + Send + Sync>;

pub struct Gateway {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Gateway {
    /// 在背景執行緒啟動;回傳後狀態依序經 `notify` 送出(Starting → Running 或 Failed)。
    pub fn start(cfg: GatewayConfig, notify: Notify) -> Gateway {
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("spillway-gateway".into())
            .spawn(move || run(cfg, notify, stop_rx))
            .expect("無法建立閘道執行緒");
        Gateway { stop: Some(stop_tx), thread: Some(thread) }
    }

    /// 正常關閉並等背景執行緒結束(至多 grace 再加收尾時間)。
    pub fn shutdown(mut self) {
        self.stop_and_join();
    }

    fn stop_and_join(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

/// 桌面程式的閘道控制(CHG-20261204-01 驗收 F3):分頁經 `PageContext::gateway` 重新啟動閘道(D-6 改埠號),
/// 外殼在「結束」時關閉。方法可在 GUI 執行緒呼叫,除 [`shutdown`](Self::shutdown) 外不阻塞。
/// 狀態變化經 `notify` 送出,外殼轉給 `PageController::on_gateway_status`。「暫停閘道」的語意尚未定義(spec 10.7.3),不提供。
#[derive(Clone)]
pub struct GatewayHost {
    cfg: GatewayConfig,
    notify: Notify,
    slot: Arc<Mutex<Option<Gateway>>>,
    /// 最近一次要求的埠號。
    port: Arc<AtomicU16>,
    closed: Arc<AtomicBool>,
}

impl GatewayHost {
    pub fn start(cfg: GatewayConfig, notify: Notify) -> GatewayHost {
        let gw = Gateway::start(cfg.clone(), notify.clone());
        let port = Arc::new(AtomicU16::new(cfg.port));
        GatewayHost { cfg, notify, port, slot: Arc::new(Mutex::new(Some(gw))), closed: Arc::default() }
    }

    /// 在背景正常關閉目前的閘道(至多 grace),再以 `port` 啟動;不寫 `desktop.json`(由呼叫端經 `PageContext::prefs` 存)。
    /// 連續呼叫時最後停在最近一次要求的埠號;已關閉後呼叫無作用。
    pub fn restart(&self, port: u16) {
        self.port.store(port, Ordering::SeqCst);
        let h = self.clone();
        std::thread::spawn(move || {
            let mut slot = h.slot.lock().unwrap();
            if let Some(gw) = slot.take() {
                gw.shutdown();
            }
            if !h.closed.load(Ordering::SeqCst) {
                let port = h.port.load(Ordering::SeqCst);
                *slot = Some(Gateway::start(GatewayConfig { port, ..h.cfg.clone() }, h.notify.clone()));
            }
        });
    }

    /// 正常關閉並等待(至多 grace 再加收尾時間);進行中的 `restart` 不會再啟動新的閘道。重複呼叫無害。
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let gw = self.slot.lock().unwrap().take();
        if let Some(gw) = gw {
            gw.shutdown();
        }
    }
}

fn run(cfg: GatewayConfig, notify: Notify, stop: tokio::sync::oneshot::Receiver<()>) {
    notify(GatewayStatus::Starting);
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            notify(GatewayStatus::Failed(format!("無法建立執行期({e})")));
            return;
        }
    };
    let inner_notify = notify.clone();
    let served = rt.block_on(async move {
        let notify = inner_notify;
        let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, cfg.port);
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                let reason = if e.kind() == std::io::ErrorKind::AddrInUse {
                    format!("埠 {} 已被占用", cfg.port)
                } else {
                    format!("無法監聽 {addr}({e})")
                };
                notify(GatewayStatus::Failed(reason));
                return false;
            }
        };
        let bound = match listener.local_addr() {
            Ok(std::net::SocketAddr::V4(a)) => a,
            _ => addr,
        };
        let app = spillway_http::app(spillway_http::ServerConfig {
            db_path: cfg.db_path,
            data_dir: cfg.data_dir,
            port: bound.port(),
            control: None,
        });
        let (inner_tx, inner_rx) = tokio::sync::oneshot::channel::<()>();
        let mut server = tokio::spawn(spillway_http::run(listener, app, async {
            let _ = inner_rx.await;
        }));
        notify(GatewayStatus::Running { addr: bound });
        tokio::select! {
            _ = &mut server => {}
            _ = stop => {
                let _ = inner_tx.send(());
                notify(GatewayStatus::Stopping);
                if tokio::time::timeout(cfg.grace, &mut server).await.is_err() {
                    server.abort();
                }
            }
        }
        true
    });
    rt.shutdown_timeout(Duration::from_secs(1));
    // 沒有開始監聽時,最後的狀態停在 Failed(原因要留在狀態列,系統匣的「結束」也要能按)
    if served {
        notify(GatewayStatus::Stopped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::Mutex;
    use std::time::Instant;

    fn home(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("spillway-desktop-gw-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        drop(spillway_core::db::open(&d.join(spillway_core::db::DB_FILENAME)).unwrap());
        d
    }

    fn start(tag: &str, port: u16, grace: Duration) -> (Gateway, Arc<Mutex<Vec<GatewayStatus>>>, PathBuf) {
        let d = home(tag);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let gw = Gateway::start(
            GatewayConfig { db_path: d.join(spillway_core::db::DB_FILENAME), data_dir: d.clone(), port, grace },
            Arc::new(move |st| s.lock().unwrap().push(st)),
        );
        (gw, seen, d)
    }

    fn wait_running(seen: &Mutex<Vec<GatewayStatus>>) -> SocketAddrV4 {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(GatewayStatus::Running { addr }) = seen.lock().unwrap().last().cloned() {
                return addr;
            }
            assert!(Instant::now() < deadline, "閘道未就緒:{:?}", seen.lock().unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn get(addr: SocketAddrV4, path: &str) -> String {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", addr.port()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn status_sequence_and_serves_api() {
        let (gw, seen, d) = start("seq", 0, GRACE);
        let addr = wait_running(&seen);
        assert!(get(addr, "/api/settings/context").starts_with("HTTP/1.1 200"));
        gw.shutdown();
        let s = seen.lock().unwrap().clone();
        assert_eq!(s.first(), Some(&GatewayStatus::Starting));
        assert!(matches!(s[1], GatewayStatus::Running { .. }));
        assert_eq!(&s[2..], &[GatewayStatus::Stopping, GatewayStatus::Stopped]);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn port_in_use_reports_failed() {
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let (gw, seen, d) = start("busy", port, GRACE);
        drop(gw);
        let s = seen.lock().unwrap().clone();
        assert!(matches!(s.last(), Some(GatewayStatus::Failed(r)) if r.contains(&port.to_string())), "{s:?}");
        std::fs::remove_dir_all(&d).ok();
    }

    /// D-6 改埠號:舊閘道正常關閉、新閘道在新埠回應;關閉後的 restart 不再啟動。
    #[test]
    fn host_restarts_on_new_port_and_stays_closed_after_shutdown() {
        let d = home("host");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let host = GatewayHost::start(
            GatewayConfig { db_path: d.join(spillway_core::db::DB_FILENAME), data_dir: d.clone(), port: 0, grace: GRACE },
            Arc::new(move |st| s.lock().unwrap().push(st)),
        );
        let first = wait_running(&seen);
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        host.restart(port);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(seen.lock().unwrap().last(), Some(GatewayStatus::Running { addr }) if addr.port() == port) {
            assert!(Instant::now() < deadline, "{:?}", seen.lock().unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(get(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), "/api/settings/context").starts_with("HTTP/1.1 200"));
        assert!(std::net::TcpStream::connect(first).is_err(), "舊埠不應再監聽");
        host.shutdown();
        host.shutdown();
        let n = seen.lock().unwrap().len();
        host.restart(port);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(seen.lock().unwrap().len(), n, "關閉後不得再啟動");
        std::fs::remove_dir_all(&d).ok();
    }

    /// 「結束」與 spec 14.1 相同:有進行中的請求時等待(至多 grace),沒有時立即結束。
    #[test]
    fn shutdown_waits_for_in_flight_request_up_to_grace() {
        let grace = Duration::from_millis(1500);
        let (gw, seen, d) = start("grace", 0, grace);
        let addr = wait_running(&seen);
        // 送出一半的請求(header 未結束):連線上有進行中的請求
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        write!(s, "GET /api/settings/context HTTP/1.1\r\nHost: 127.0.0.1\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let t0 = Instant::now();
        gw.shutdown();
        let waited = t0.elapsed();
        assert!(waited >= grace - Duration::from_millis(200), "應等待進行中的請求:{waited:?}");
        assert!(waited < grace + Duration::from_secs(3), "逾時後要強制結束:{waited:?}");
        drop(s);
        std::fs::remove_dir_all(&d).ok();

        let (gw, seen, d) = start("idle", 0, Duration::from_secs(30));
        wait_running(&seen);
        let t0 = Instant::now();
        gw.shutdown();
        assert!(t0.elapsed() < Duration::from_secs(5), "沒有進行中的請求時不必等到上限");
        std::fs::remove_dir_all(&d).ok();
    }
}
