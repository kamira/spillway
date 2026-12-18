//! 背景閘道(CHG-20261201-02 T12):tokio 執行期在背景執行緒跑 `spillway-http`,主執行緒留給 GUI 事件迴圈。
//! 狀態變化經呼叫端給的 `notify` 送出(GUI 以 `slint::invoke_from_event_loop` 轉回主執行緒)。
//! `shutdown()` 與 spec 14.1 的正常關閉相同:停止接受新連線,等待進行中的請求至多 `grace`(預設 30 秒),逾時強制結束。

use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use spillway_core::store::log_sink::{LogSink, gateway_failure};
use spillway_core::store::logs::{GatewayFailure, LogEvent};

use crate::data::DataService;
use crate::view::GatewayStatus;

pub const GRACE: Duration = Duration::from_secs(30);
/// 強制結束後留給執行期收尾的時間。
const TAIL: Duration = Duration::from_secs(1);
/// 登出與關機時資料服務與閘道合計的時限(CHG-20261208-02 決策 7)。沒有可見視窗的程式處理 `WM_ENDSESSION`
/// 超過 5 秒會被終止(見 `spillway_platform::SessionEndWatcher`),留 1 秒餘裕。
pub const SESSION_END_LIMIT: Duration = Duration::from_secs(4);

#[derive(Clone)]
pub struct GatewayConfig {
    pub db_path: PathBuf,
    pub data_dir: PathBuf,
    /// 0 表示由系統挑選(測試用)。
    pub port: u16,
    pub grace: Duration,
    /// 閘道事件寫入日誌(CHG-20261216-01);測試可用 `LogSink::disabled()`。
    pub log: LogSink,
}

pub type Notify = Arc<dyn Fn(GatewayStatus) + Send + Sync>;

/// 關閉的時限:等待進行中請求的時間、執行期收尾的時間。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Limits {
    grace: Duration,
    tail: Duration,
}

impl Limits {
    /// 把 `total` 分成兩段,合計不超過 `total`;收尾占八分之一,至多 [`TAIL`]。
    fn within(total: Duration, grace: Duration) -> Limits {
        let tail = TAIL.min(total / 8);
        Limits { grace: grace.min(total - tail), tail }
    }
}

pub struct Gateway {
    grace: Duration,
    stop: Option<tokio::sync::oneshot::Sender<Limits>>,
    thread: Option<JoinHandle<()>>,
}

impl Gateway {
    /// 在背景執行緒啟動;回傳後狀態依序經 `notify` 送出(Starting → Running 或 Failed)。
    pub fn start(cfg: GatewayConfig, notify: Notify) -> Gateway {
        Gateway::start_with(cfg, notify, Arc::default())
    }

    fn start_with(cfg: GatewayConfig, notify: Notify, pause: Arc<PauseState>) -> Gateway {
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<Limits>();
        let grace = cfg.grace;
        let thread = std::thread::Builder::new()
            .name("spillway-gateway".into())
            .spawn(move || run(cfg, notify, pause, stop_rx))
            .expect("無法建立閘道執行緒");
        Gateway { grace, stop: Some(stop_tx), thread: Some(thread) }
    }

    /// 正常關閉並等背景執行緒結束(至多 grace 再加收尾時間)。
    pub fn shutdown(mut self) {
        self.stop_and_join(Limits { grace: self.grace, tail: TAIL });
    }

    fn stop_and_join(&mut self, limits: Limits) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(limits);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop_and_join(Limits { grace: self.grace, tail: TAIL });
    }
}

/// 暫停狀態(CHG-20261208-02 決策 3–6);重新啟動前後共用同一份,所以暫停會延續。不存檔。
#[derive(Default)]
struct PauseState {
    /// 交給 `spillway-http` 前置層的旗標。
    flag: Arc<AtomicBool>,
    /// 監聽中的位址。狀態通知在持有這個鎖時送出,切換暫停與啟動、關閉交錯時順序才不會亂。
    live: Mutex<Option<SocketAddrV4>>,
}

impl PauseState {
    fn status(&self, addr: SocketAddrV4) -> GatewayStatus {
        if self.flag.load(Ordering::SeqCst) { GatewayStatus::Paused { addr } } else { GatewayStatus::Running { addr } }
    }
}

/// 桌面程式的閘道控制(CHG-20261204-01 驗收 F3):分頁經 `PageContext::gateway` 重新啟動閘道(D-6 改埠號),
/// 外殼在「結束」時關閉。方法可在 GUI 執行緒呼叫,除 [`shutdown`](Self::shutdown) 外不阻塞。
/// 狀態變化經 `notify` 送出,外殼轉給 `PageController::on_gateway_status`。
#[derive(Clone)]
pub struct GatewayHost {
    cfg: GatewayConfig,
    notify: Notify,
    slot: Arc<Mutex<Option<Gateway>>>,
    /// 最近一次要求的埠號。
    port: Arc<AtomicU16>,
    closed: Arc<AtomicBool>,
    pause: Arc<PauseState>,
}

impl GatewayHost {
    pub fn start(cfg: GatewayConfig, notify: Notify) -> GatewayHost {
        let pause = Arc::<PauseState>::default();
        let gw = Gateway::start_with(cfg.clone(), notify.clone(), pause.clone());
        let port = Arc::new(AtomicU16::new(cfg.port));
        GatewayHost { cfg, notify, port, slot: Arc::new(Mutex::new(Some(gw))), closed: Arc::default(), pause }
    }

    /// 暫停(CHG-20261208-02):繼續監聽,新的 `/v1`、`/mcp` 請求回 503 `gateway_paused`,進行中的請求做完,`/api` 照常。
    /// 監聽中時送出 `Paused`;還沒開始監聽時先記下,開始監聽就是暫停。重新啟動後維持暫停;不存檔,重開程式即恢復。
    /// 已暫停或已關閉時呼叫無作用。
    pub fn pause(&self) {
        self.set_paused(true);
    }

    /// 恢復;監聽中時送出 `Running`。沒有暫停或已關閉時呼叫無作用。
    pub fn resume(&self) {
        self.set_paused(false);
    }

    /// 目前是否暫停(含還沒開始監聽時記下的)。
    pub fn is_paused(&self) -> bool {
        self.pause.flag.load(Ordering::SeqCst)
    }

    fn set_paused(&self, on: bool) {
        let live = self.pause.live.lock().unwrap();
        if self.closed.load(Ordering::SeqCst) || self.pause.flag.swap(on, Ordering::SeqCst) == on {
            return;
        }
        if let Some(addr) = *live {
            (self.notify)(self.pause.status(addr));
        }
    }

    /// 以最近一次要求的埠號重新啟動(功能表「重新啟動閘道」)。
    pub fn restart_same_port(&self) {
        self.restart(self.port.load(Ordering::SeqCst));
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
                *slot = Some(Gateway::start_with(GatewayConfig { port, ..h.cfg.clone() }, h.notify.clone(), h.pause.clone()));
            }
        });
    }

    /// 正常關閉並等待(至多 grace 再加收尾時間);進行中的 `restart` 不會再啟動新的閘道。重複呼叫無害。
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // 關閉期間持有 slot:同時呼叫的另一方(例如「結束」途中登出)等得到同一次關閉
        let mut slot = self.slot.lock().unwrap();
        if let Some(gw) = slot.take() {
            gw.shutdown();
        }
    }

    /// 與 [`shutdown`](Self::shutdown) 相同,但最多等 `limit`,時間到就返回(登出與關機用;之後行程應立即結束)。
    /// 回傳是否已關閉完成。進行中的 `restart` 或「結束」還在等請求時,不縮短它的等待,只等到時限。
    pub fn shutdown_within(&self, limit: Duration) -> bool {
        self.closed.store(true, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        let h = self.clone();
        std::thread::spawn(move || {
            let begun = Instant::now();
            let mut slot = h.slot.lock().unwrap();
            if let Some(mut gw) = slot.take() {
                gw.stop_and_join(Limits::within(limit.saturating_sub(begun.elapsed()), h.cfg.grace));
            }
            let _ = tx.send(());
        });
        rx.recv_timeout(limit).is_ok()
    }
}

/// 登出與關機(CHG-20261208-02 T2):同時關閉資料服務與閘道,合計最多 `limit`。回傳是否都已關閉完成。
pub fn end_session(data: Option<DataService>, gateway: &GatewayHost, limit: Duration) -> bool {
    let begun = Instant::now();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Some(d) = data {
            d.shutdown();
        }
        let _ = tx.send(());
    });
    let gw = gateway.shutdown_within(limit);
    // recv_timeout(0) 仍會取出已送到的結果
    let data = rx.recv_timeout(limit.saturating_sub(begun.elapsed())).is_ok();
    gw && data
}

/// 登出時等日誌的最短時間(CHG-20261218-01 決策 11)。
pub const LOG_FLUSH_MIN: Duration = Duration::from_millis(200);

/// `end_session` 用掉 `elapsed` 之後,留給日誌寫完的時間:`limit` 的剩餘,至少 [`LOG_FLUSH_MIN`]。
pub fn log_flush_budget(elapsed: Duration, limit: Duration) -> Duration {
    limit.saturating_sub(elapsed).max(LOG_FLUSH_MIN)
}

/// 登出與關機:[`end_session`] 之後在剩餘時間內等日誌寫完(最後的 `GatewayStopped` 不遺失)。
pub fn end_session_and_flush(data: Option<DataService>, gateway: &GatewayHost, log: &LogSink, limit: Duration) -> bool {
    let begun = Instant::now();
    let closed = end_session(data, gateway, limit);
    let flushed = log.flush(log_flush_budget(begun.elapsed(), limit));
    closed && flushed
}

fn run(cfg: GatewayConfig, notify: Notify, pause: Arc<PauseState>, stop: tokio::sync::oneshot::Receiver<Limits>) {
    notify(GatewayStatus::Starting);
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, cfg.port);
            cfg.log.send(LogEvent::GatewayFailed { addr: addr.into(), kind: GatewayFailure::Other });
            notify(GatewayStatus::Failed(format!("無法建立執行期({e})")));
            return;
        }
    };
    let inner_notify = notify.clone();
    let log = cfg.log.clone();
    let inner_log = log.clone();
    // 沒有經過關閉(伺服器自行結束)時用預設
    let mut tail = TAIL;
    let tail_ref = &mut tail;
    let served = rt.block_on(async move {
        let notify = inner_notify;
        let log = inner_log;
        let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, cfg.port);
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                let reason = if e.kind() == std::io::ErrorKind::AddrInUse {
                    format!("埠 {} 已被占用", cfg.port)
                } else {
                    format!("無法監聽 {addr}({e})")
                };
                log.send(LogEvent::GatewayFailed { addr: addr.into(), kind: gateway_failure(&e) });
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
            paused: pause.flag.clone(),
        });
        let (inner_tx, inner_rx) = tokio::sync::oneshot::channel::<()>();
        let mut server = tokio::spawn(spillway_http::run(listener, app, async {
            let _ = inner_rx.await;
        }));
        {
            let mut live = pause.live.lock().unwrap();
            *live = Some(bound);
            log.send(LogEvent::GatewayStarted { addr: bound.into() });
            notify(pause.status(bound));
        }
        tokio::select! {
            _ = &mut server => *pause.live.lock().unwrap() = None,
            limits = stop => {
                let limits = limits.unwrap_or(Limits { grace: cfg.grace, tail: TAIL });
                *tail_ref = limits.tail;
                let _ = inner_tx.send(());
                {
                    let mut live = pause.live.lock().unwrap();
                    *live = None;
                    notify(GatewayStatus::Stopping);
                }
                if tokio::time::timeout(limits.grace, &mut server).await.is_err() {
                    server.abort();
                }
            }
        }
        true
    });
    rt.shutdown_timeout(tail);
    // 沒有開始監聽時,最後的狀態停在 Failed(原因要留在狀態列,系統匣的「結束」也要能按)
    if served {
        log.send(LogEvent::GatewayStopped);
        notify(GatewayStatus::Stopped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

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
            GatewayConfig { db_path: d.join(spillway_core::db::DB_FILENAME), data_dir: d.clone(), port, grace, log: LogSink::disabled() },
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

    /// CHG-20261216-01 T1 L2:閘道事件寫入資料目錄的 `logs/`。
    fn logged(tag: &str, port: u16) -> (Vec<String>, Vec<GatewayStatus>) {
        let d = home(tag);
        let log = LogSink::start(spillway_core::store::logs::LogWriter::open(&d, Default::default()).unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let gw = Gateway::start(
            GatewayConfig { db_path: d.join(spillway_core::db::DB_FILENAME), data_dir: d.clone(), port, grace: GRACE, log: log.clone() },
            Arc::new(move |st| s.lock().unwrap().push(st)),
        );
        if port == 0 {
            wait_running(&seen);
        }
        gw.shutdown();
        assert!(log.flush(Duration::from_secs(5)));
        let mut events = Vec::new();
        for f in std::fs::read_dir(spillway_core::store::logs::logs_dir(&d)).unwrap() {
            for l in std::fs::read_to_string(f.unwrap().path()).unwrap().lines() {
                events.push(l.split("\"event\":\"").nth(1).unwrap().split('"').next().unwrap().to_owned());
            }
        }
        std::fs::remove_dir_all(&d).ok();
        let s = seen.lock().unwrap().clone();
        (events, s)
    }

    #[test]
    fn start_and_stop_are_logged() {
        let (events, _) = logged("logstart", 0);
        assert_eq!(events, ["gateway_started", "gateway_stopped"]);
    }

    #[test]
    fn port_in_use_is_logged() {
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (events, s) = logged("logbusy", busy.local_addr().unwrap().port());
        assert_eq!(events, ["gateway_failed"]);
        assert!(matches!(s.last(), Some(GatewayStatus::Failed(_))), "狀態照舊:{s:?}");
    }

    /// D-6 改埠號:舊閘道正常關閉、新閘道在新埠回應;關閉後的 restart 不再啟動。
    #[test]
    fn host_restarts_on_new_port_and_stays_closed_after_shutdown() {
        let d = home("host");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let host = GatewayHost::start(
            GatewayConfig { db_path: d.join(spillway_core::db::DB_FILENAME), data_dir: d.clone(), port: 0, grace: GRACE, log: LogSink::disabled() },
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

    fn host(tag: &str) -> (GatewayHost, Arc<Mutex<Vec<GatewayStatus>>>, PathBuf) {
        let d = home(tag);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let host = GatewayHost::start(
            GatewayConfig { db_path: d.join(spillway_core::db::DB_FILENAME), data_dir: d.clone(), port: 0, grace: GRACE, log: LogSink::disabled() },
            Arc::new(move |st| s.lock().unwrap().push(st)),
        );
        (host, seen, d)
    }

    fn wait_paused(seen: &Mutex<Vec<GatewayStatus>>) -> SocketAddrV4 {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(GatewayStatus::Paused { addr }) = seen.lock().unwrap().last().cloned() {
                return addr;
            }
            assert!(Instant::now() < deadline, "沒有進入暫停:{:?}", seen.lock().unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// CHG-20261208-02 T1:暫停、恢復各送一次狀態;重複呼叫不重複送;關閉後無作用。
    #[test]
    fn pause_and_resume_switch_v1_and_notify_once() {
        let (host, seen, d) = host("pause");
        let addr = wait_running(&seen);
        host.pause();
        host.pause();
        assert!(host.is_paused());
        assert!(get(addr, "/v1/models").starts_with("HTTP/1.1 503"));
        assert!(get(addr, "/api/settings/context").starts_with("HTTP/1.1 200"));
        host.resume();
        host.resume();
        assert!(!get(addr, "/v1/models").starts_with("HTTP/1.1 503"));
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            &[
                GatewayStatus::Starting,
                GatewayStatus::Running { addr },
                GatewayStatus::Paused { addr },
                GatewayStatus::Running { addr }
            ]
        );
        host.shutdown();
        let n = seen.lock().unwrap().len();
        host.pause();
        assert!(!host.is_paused());
        assert_eq!(seen.lock().unwrap().len(), n, "關閉後不再送狀態");
        std::fs::remove_dir_all(&d).ok();
    }

    /// 決策 5:暫停中重新啟動維持暫停,過程不會出現 `Running`;之後恢復照常。
    #[test]
    fn restart_while_paused_stays_paused() {
        let (host, seen, d) = host("pause-restart");
        wait_running(&seen);
        host.pause();
        seen.lock().unwrap().clear();
        host.restart_same_port();
        let addr = wait_paused(&seen);
        assert!(!seen.lock().unwrap().iter().any(|s| matches!(s, GatewayStatus::Running { .. })), "{:?}", seen.lock().unwrap());
        assert!(get(addr, "/mcp").starts_with("HTTP/1.1 503"));
        host.resume();
        assert_eq!(wait_running(&seen), addr);
        host.shutdown();
        std::fs::remove_dir_all(&d).ok();
    }

    /// 還沒開始監聽就暫停:開始監聽時直接是暫停。
    #[test]
    fn pause_before_listening_takes_effect_on_start() {
        let (host, seen, d) = host("pause-early");
        host.pause();
        let addr = wait_paused(&seen);
        assert!(get(addr, "/v1").starts_with("HTTP/1.1 503"));
        host.shutdown();
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn limits_never_exceed_the_total() {
        let ms = Duration::from_millis;
        assert_eq!(Limits::within(SESSION_END_LIMIT, GRACE), Limits { grace: ms(3500), tail: ms(500) });
        assert_eq!(Limits::within(Duration::from_secs(60), GRACE), Limits { grace: GRACE, tail: TAIL });
        assert_eq!(Limits::within(Duration::ZERO, GRACE), Limits { grace: Duration::ZERO, tail: Duration::ZERO });
    }

    /// 在連線上留一個進行中的請求(header 未結束)。
    fn stuck_request(addr: SocketAddrV4) -> std::net::TcpStream {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        write!(s, "GET /api/settings/context HTTP/1.1\r\nHost: 127.0.0.1\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        s
    }

    /// CHG-20261208-02 T2:有進行中的請求時等到時限附近就返回,不等完整的 grace;之後呼叫立即返回。
    #[test]
    fn shutdown_within_returns_by_the_limit() {
        let (host, seen, d) = host("within");
        let s = stuck_request(wait_running(&seen));
        let limit = Duration::from_millis(1600);
        let t0 = Instant::now();
        assert!(host.shutdown_within(limit), "時限內強制結束");
        let took = t0.elapsed();
        assert!(took >= limit / 2 && took <= limit + Duration::from_millis(300), "{took:?}");
        assert_eq!(seen.lock().unwrap().last(), Some(&GatewayStatus::Stopped));
        let t0 = Instant::now();
        assert!(host.shutdown_within(limit) && t0.elapsed() < Duration::from_millis(500));
        drop(s);
        std::fs::remove_dir_all(&d).ok();
    }

    /// 「結束」正在等請求時登出:不等它的 30 秒,時限到就返回。
    #[test]
    fn shutdown_within_does_not_wait_for_a_slow_quit() {
        let (host, seen, d) = host("within-quit");
        let s = stuck_request(wait_running(&seen));
        let h = host.clone();
        let quit = std::thread::spawn(move || h.shutdown());
        std::thread::sleep(Duration::from_millis(200));
        let t0 = Instant::now();
        assert!(!host.shutdown_within(Duration::from_millis(500)));
        assert!(t0.elapsed() < Duration::from_millis(1500), "{:?}", t0.elapsed());
        drop(s); // 請求消失,「結束」隨即完成
        quit.join().unwrap();
        std::fs::remove_dir_all(&d).ok();
    }

    /// 重新啟動正在等請求時:暫停只記下、不送 `Paused`;此時登出,舊閘道關完後不再啟動新的。
    #[test]
    fn pause_and_session_end_during_a_slow_restart() {
        let (host, seen, d) = host("slow-restart");
        let s = stuck_request(wait_running(&seen));
        let wait_last = |want: GatewayStatus| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while seen.lock().unwrap().last() != Some(&want) {
                assert!(Instant::now() < deadline, "沒有等到 {want:?}:{:?}", seen.lock().unwrap());
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        host.restart_same_port();
        wait_last(GatewayStatus::Stopping);
        host.pause();
        assert!(host.is_paused());
        assert_eq!(seen.lock().unwrap().last(), Some(&GatewayStatus::Stopping), "關閉中不送 Paused");
        assert!(!host.shutdown_within(Duration::from_millis(300)), "舊閘道還在等請求");
        drop(s);
        wait_last(GatewayStatus::Stopped);
        drop(host.slot.lock().unwrap()); // 等 restart 的執行緒做完
        std::thread::sleep(Duration::from_millis(300));
        let all = seen.lock().unwrap().clone();
        assert_eq!(all.iter().filter(|s| **s == GatewayStatus::Starting).count(), 1, "登出後不得再啟動:{all:?}");
        std::fs::remove_dir_all(&d).ok();
    }

    /// 資料服務與閘道同時關閉:資料服務忙碌時,合計仍不超過時限。
    #[test]
    fn end_session_shares_one_limit() {
        let (gw, seen, d) = host("end");
        let s = stuck_request(wait_running(&seen));
        let data = DataService::start(&d.join(spillway_core::db::DB_FILENAME), Arc::new(|job| job())).unwrap();
        data.query(
            |_| {
                std::thread::sleep(Duration::from_secs(3));
                Ok(())
            },
            |_| {},
        );
        std::thread::sleep(Duration::from_millis(100));
        let limit = Duration::from_millis(1000);
        let t0 = Instant::now();
        assert!(!end_session(Some(data.clone()), &gw, limit), "資料服務還沒關完");
        assert!(t0.elapsed() < limit + Duration::from_millis(500), "{:?}", t0.elapsed());
        drop(s);
        data.shutdown();
        assert!(end_session(Some(data), &gw, limit), "都已關閉時立即成功");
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

    /// CHG-20261218-01 T4 L1:留給日誌的時間是剩餘時間,至少 0.2 秒。
    #[test]
    fn log_flush_budget_uses_what_is_left() {
        let limit = Duration::from_secs(4);
        assert_eq!(log_flush_budget(Duration::from_secs(1), limit), Duration::from_secs(3));
        assert_eq!(log_flush_budget(Duration::from_millis(3_900), limit), LOG_FLUSH_MIN);
        assert_eq!(log_flush_budget(Duration::from_secs(9), limit), LOG_FLUSH_MIN);
    }

    /// CHG-20261218-01 T4 L2:登出路徑關閉閘道後,最後的 `gateway_stopped` 已寫進檔案才回傳。
    #[test]
    fn session_end_writes_the_last_log_event() {
        let d = home("sessionlog");
        let log = LogSink::start(spillway_core::store::logs::LogWriter::open(&d, Default::default()).unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let host = GatewayHost::start(
            GatewayConfig { db_path: d.join(spillway_core::db::DB_FILENAME), data_dir: d.clone(), port: 0, grace: GRACE, log: log.clone() },
            Arc::new(move |st| s.lock().unwrap().push(st)),
        );
        wait_running(&seen);
        assert!(end_session_and_flush(None, &host, &log, SESSION_END_LIMIT));
        // 不再 flush:直接讀檔
        let mut text = String::new();
        for f in std::fs::read_dir(spillway_core::store::logs::logs_dir(&d)).unwrap() {
            text += &std::fs::read_to_string(f.unwrap().path()).unwrap();
        }
        assert!(text.lines().last().is_some_and(|l| l.contains("\"event\":\"gateway_stopped\"")), "{text}");
        std::fs::remove_dir_all(&d).ok();
    }
}
