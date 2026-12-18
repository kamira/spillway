//! `spillway-rs`:console 子系統的命令列(CHG-20261201-02 T9;決策 3、8、18;spec 14)。
//!
//! - `serve [--host 127.0.0.1] [--port N]`:與 Python `cli._run_server` 相同的順序——測試旋鈕(13.2,結束碼 2)
//!   → HOME 檢查(13.1.2,結束碼 2)與警告行 → 試綁埠(不 listen,結束碼 1)→ 建資料目錄並取 `spillway.lock`
//!   (結束碼 1)→ 開資料庫與 schema(結束碼 3)→ TOKEN_NOTICE → 開始監聽(結束碼 3)。
//! - 結束語意:POSIX 依 spec 14.1(SIGINT → 130;SIGTERM → 正常關閉後以 SIGTERM 結束);Windows 依決策 8
//!   (Ctrl-C → 130;Ctrl-Break、主控台關閉、登出、關機 → 143)。正常關閉等待進行中的請求至多 30 秒
//!   (`SPILLWAY_TEST_GRACEFUL_TIMEOUT` 可覆寫);停機期間再收到訊號立即結束。
//! - `init [--rotate]`:0 成功;1 鎖被占用或資料庫失敗;2 用法錯誤。token 只印到 stdout。

use std::io::Write;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use clap::{CommandFactory, Parser, Subcommand};
use spillway_core::dirs::{DirInputs, data_dir, test_home_problem};
use spillway_core::store::log_sink::{LogSink, database_failure, gateway_failure};
use spillway_core::store::logs::{GatewayFailure, LogEvent, LogPolicy, LogWriter};
use spillway_core::{LockError, db, lock_data_dir, token};
use spillway_http::testctl::{self, Knobs};

const EXIT_PREFLIGHT: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_STARTUP: i32 = 3;
const EXIT_SIGINT: i32 = 130;
const DEFAULT_PORT: u16 = 8787;
const ALLOWED_HOST: &str = "127.0.0.1";
const GRACEFUL_TIMEOUT: Duration = Duration::from_secs(30);
/// 結束前等日誌寫完的上限(CHG-20261216-01;不拖延結束)。
const LOG_FLUSH: Duration = Duration::from_millis(500);

/// 離開 `serve` 時(任何路徑)等日誌寫完。
struct FlushOnDrop(LogSink);

impl Drop for FlushOnDrop {
    fn drop(&mut self) {
        self.0.flush(LOG_FLUSH);
    }
}
/// spec 14.2.1 的前綴。
const TOKEN_NOTICE: &str = "spillway: 已產生存取 token(只顯示這一次,資料庫只存雜湊): ";
/// CLI 模組未設定 cwd 時的工作目錄(與 Python `CLI_WORK_SUBDIRS` 相同)。
const WORK_SUBDIRS: [&str; 2] = ["claude", "codex"];

#[derive(Parser)]
#[command(name = "spillway", about = "單人使用的 LLM 路由閘道(Rust 版)")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 啟動 HTTP 伺服器
    Serve {
        /// 綁定位址;只允許 127.0.0.1
        #[arg(long, default_value = ALLOWED_HOST)]
        host: String,
        /// 埠號(1–65535)
        #[arg(long, default_value_t = DEFAULT_PORT, value_parser = clap::value_parser!(u16).range(1..))]
        port: u16,
    },
    /// 建立資料目錄、初始化資料庫並產生存取 token
    Init {
        /// 重新產生存取 token(舊 token 失效)
        #[arg(long)]
        rotate: bool,
    },
}

#[derive(Debug, PartialEq, Eq)]
enum Exit {
    Code(i32),
    /// 正常關閉後以終止語意結束(POSIX:SIGTERM 重送給自己;Windows:143)。
    Terminate,
}

fn err(message: impl AsRef<str>) {
    eprintln!("spillway: {}", message.as_ref());
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn main() {
    let exit = real_main();
    let _ = std::io::stdout().flush();
    match exit {
        Exit::Code(c) => std::process::exit(c),
        #[cfg(unix)]
        Exit::Terminate => spillway_platform::exit_by_sigterm(),
        #[cfg(windows)]
        Exit::Terminate => std::process::exit(143),
    }
}

fn real_main() -> Exit {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return Exit::Code(e.exit_code());
        }
    };
    match cli.command {
        None => {
            eprintln!("{}", Cli::command().render_help());
            Exit::Code(EXIT_USAGE)
        }
        Some(Command::Init { rotate }) => Exit::Code(init(rotate)),
        Some(Command::Serve { host, port }) => {
            if host != ALLOWED_HOST {
                err(format!("拒絕綁定 {host:?}:只允許 {ALLOWED_HOST}"));
                return Exit::Code(EXIT_USAGE);
            }
            serve(port)
        }
    }
}

fn init(rotate: bool) -> i32 {
    let Some(home) = data_dir(&DirInputs::from_process()) else {
        err("init 失敗:找不到預設資料目錄(請設定 SPILLWAY_HOME)");
        return EXIT_PREFLIGHT;
    };
    let mut dirs = vec![home.clone()];
    dirs.extend(WORK_SUBDIRS.iter().map(|n| home.join("work").join(n)));
    for d in &dirs {
        if let Err(e) = std::fs::create_dir_all(d) {
            err(format!("init 失敗:無法建立 {}({e})", d.display()));
            return EXIT_PREFLIGHT;
        }
    }
    let _lock = match lock_data_dir(&home) {
        Ok(l) => l,
        Err(e @ LockError::Busy) => {
            err(format!("{e};init 未執行(要重新產生 token 可改用 POST /api/settings/token/rotate)"));
            return EXIT_PREFLIGHT;
        }
        Err(e) => {
            err(format!("init 失敗:{e}"));
            return EXIT_PREFLIGHT;
        }
    };
    let conn = match db::open(&home.join(db::DB_FILENAME)) {
        Ok(c) => c,
        Err(e) => {
            err(format!("init 失敗:{e}"));
            return EXIT_PREFLIGHT;
        }
    };
    let issued = if rotate { token::rotate_access_token(&conn).map(Some) } else { token::ensure_access_token(&conn) };
    match issued {
        Err(e) => {
            err(format!("init 失敗:{e}"));
            EXIT_PREFLIGHT
        }
        Ok(None) => {
            err("存取 token 已存在,未變更(要重新產生請執行 spillway init --rotate)");
            0
        }
        Ok(Some(t)) => {
            err(format!("資料目錄 {};已產生存取 token(印在 stdout,只顯示這一次;資料庫只存 SHA-256 雜湊)", home.display()));
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{}", t.expose());
            let _ = out.flush();
            if rotate {
                // CHG-20261218-01 決策 7:重新產生 token 寫入日誌(仍持有鎖;事件不含 token)。首次產生不算輪替
                if let Ok(w) = LogWriter::open(&home, LogPolicy::default()) {
                    let _ = w.write(&LogEvent::TokenRotated, &[]);
                }
            }
            0
        }
    }
}

fn serve(port: u16) -> Exit {
    let knobs = match testctl::read_test_control(env) {
        Ok(k) => k,
        Err(m) => {
            err(format!("{m};未啟動"));
            return Exit::Code(EXIT_USAGE);
        }
    };
    if let Some(line) = knobs.ignored_line() {
        eprintln!("{line}");
    }
    let inputs = DirInputs::from_process();
    let control = match knobs {
        Knobs::On(tc) => {
            if let Some(problem) = test_home_problem(&inputs) {
                err(format!("{problem};未建立資料目錄、未開啟資料庫"));
                return Exit::Code(EXIT_USAGE);
            }
            eprintln!("{}", testctl::CONTROL_WARNING);
            Some(tc)
        }
        Knobs::Off { .. } => None,
    };
    let Some(home) = data_dir(&inputs) else {
        err("找不到預設資料目錄(請設定 SPILLWAY_HOME);未開啟資料庫");
        return Exit::Code(EXIT_PREFLIGHT);
    };

    // 前置檢查(結束碼 1):試綁埠、建資料目錄、取鎖;都在開資料庫之前
    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    if let Err(e) = spillway_platform::probe_bind(addr) {
        err(format!("無法綁定 {addr}({e});未開啟資料庫、未執行 migration"));
        return Exit::Code(EXIT_PREFLIGHT);
    }
    if let Err(e) = std::fs::create_dir_all(&home) {
        err(format!("無法建立資料目錄 {}({e})", home.display()));
        return Exit::Code(EXIT_PREFLIGHT);
    }
    let _lock = match lock_data_dir(&home) {
        Ok(l) => l,
        Err(e) => {
            err(format!("{e};未執行 migration"));
            return Exit::Code(EXIT_PREFLIGHT);
        }
    };

    // 日誌(CHG-20261216-01 決策 2):取得鎖之後才開;開不起來時不寫日誌,其餘照常。
    // 試綁埠失敗在取鎖之前,不寫日誌(可能有另一個行程持有同一資料目錄的寫入端)
    let log = LogWriter::open(&home, LogPolicy::default()).map_or_else(|_| LogSink::disabled(), LogSink::start);
    let _flush = FlushOnDrop(log.clone());

    // 啟動(結束碼 3):資料庫與 token
    let db_path = home.join(db::DB_FILENAME);
    let conn = match db::open(&db_path) {
        Ok(c) => c,
        Err(e) => {
            log.send(LogEvent::DatabaseFailed { kind: database_failure(&e) });
            err(format!("啟動失敗:{e}"));
            return Exit::Code(EXIT_STARTUP);
        }
    };
    log.send(LogEvent::DatabaseChecked { schema_version: db::SCHEMA_VERSION as u32 });
    if !control.as_ref().is_some_and(|c| c.no_token) {
        match token::ensure_access_token(&conn) {
            Ok(Some(t)) => {
                // 一次寫出整行並 flush(spec 14.2.2:開始監聽之前)
                let line = format!("{TOKEN_NOTICE}{}\n", t.expose());
                let mut e = std::io::stderr().lock();
                let _ = e.write_all(line.as_bytes());
                let _ = e.flush();
            }
            Ok(None) => {}
            Err(e) => {
                err(format!("啟動失敗:{e}"));
                return Exit::Code(EXIT_STARTUP);
            }
        }
    }
    drop(conn);

    let cfg = spillway_http::ServerConfig {
        db_path,
        data_dir: home,
        port,
        control: control.map(|c| spillway_http::ControlConfig { start_time: c.start_time, rng_seed: c.rng_seed }),
        paused: Default::default(),
    };
    let grace = testctl::graceful_timeout(env(testctl::GRACEFUL_TIMEOUT_ENV).as_deref()).unwrap_or(GRACEFUL_TIMEOUT);
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            err(format!("啟動失敗:無法建立執行期({e})"));
            return Exit::Code(EXIT_STARTUP);
        }
    };
    let exit = rt.block_on(run_server(addr, cfg, grace, &log));
    rt.shutdown_timeout(Duration::from_secs(1));
    exit
}

/// 安裝訊號處理失敗(CHG-20261218-01 決策 11):寫 `GatewayFailed`(分類「其他」;日誌格式不變),結束碼不變。
/// 日誌由呼叫端的 `FlushOnDrop` 在離開 `serve` 時寫完。
fn signal_setup_failed(log: &LogSink, addr: SocketAddrV4, e: &std::io::Error) -> Exit {
    log.send(LogEvent::GatewayFailed { addr: addr.into(), kind: GatewayFailure::Other });
    err(format!("啟動失敗:無法安裝訊號處理({e})"));
    Exit::Code(EXIT_STARTUP)
}

async fn run_server(addr: SocketAddrV4, cfg: spillway_http::ServerConfig, grace: Duration, log: &LogSink) -> Exit {
    let mut signals = match Signals::new() {
        Ok(s) => s,
        Err(e) => return signal_setup_failed(log, addr, &e),
    };
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            log.send(LogEvent::GatewayFailed { addr: addr.into(), kind: gateway_failure(&e) });
            err(format!("開始監聽時無法綁定 {addr}({e})"));
            return Exit::Code(EXIT_STARTUP);
        }
    };
    log.send(LogEvent::GatewayStarted { addr: listener.local_addr().unwrap_or(addr.into()) });
    let app = spillway_http::app(cfg);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let mut server = tokio::spawn(spillway_http::run(listener, app, async {
        let _ = rx.await;
    }));
    let first = tokio::select! {
        s = signals.next() => s,
        r = &mut server => {
            log.send(LogEvent::GatewayStopped);
            err(format!("伺服器意外停止:{}", match r { Ok(Ok(())) => "無錯誤".to_string(), Ok(Err(e)) => e.to_string(), Err(e) => e.to_string() }));
            return Exit::Code(EXIT_STARTUP);
        }
    };
    // 正常關閉:停止接受新連線,等待進行中的請求至多 grace;停機期間再收到訊號立即結束
    let _ = tx.send(());
    tokio::select! {
        _ = &mut server => {}
        _ = tokio::time::sleep(grace) => {}
        _ = signals.next() => {}
    }
    log.send(LogEvent::GatewayStopped);
    match first {
        Sig::Interrupt => Exit::Code(EXIT_SIGINT),
        Sig::Terminate => Exit::Terminate,
    }
}

enum Sig {
    Interrupt,
    Terminate,
}

#[cfg(unix)]
struct Signals {
    int: tokio::signal::unix::Signal,
    term: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Signals {
    fn new() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Signals { int: signal(SignalKind::interrupt())?, term: signal(SignalKind::terminate())? })
    }

    async fn next(&mut self) -> Sig {
        tokio::select! {
            _ = self.int.recv() => Sig::Interrupt,
            _ = self.term.recv() => Sig::Terminate,
        }
    }
}

/// Windows(決策 8):Ctrl-C → 中斷;Ctrl-Break、主控台關閉、登出、關機 → 終止。
#[cfg(windows)]
struct Signals {
    c: tokio::signal::windows::CtrlC,
    brk: tokio::signal::windows::CtrlBreak,
    close: tokio::signal::windows::CtrlClose,
    logoff: tokio::signal::windows::CtrlLogoff,
    shutdown: tokio::signal::windows::CtrlShutdown,
}

#[cfg(windows)]
impl Signals {
    fn new() -> std::io::Result<Self> {
        use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_logoff, ctrl_shutdown};
        Ok(Signals { c: ctrl_c()?, brk: ctrl_break()?, close: ctrl_close()?, logoff: ctrl_logoff()?, shutdown: ctrl_shutdown()? })
    }

    async fn next(&mut self) -> Sig {
        tokio::select! {
            _ = self.c.recv() => Sig::Interrupt,
            _ = self.brk.recv() => Sig::Terminate,
            _ = self.close.recv() => Sig::Terminate,
            _ = self.logoff.recv() => Sig::Terminate,
            _ = self.shutdown.recv() => Sig::Terminate,
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// CHG-20261218-01 T4 L3:訊號處理裝不起來時,日誌有 `gateway_failed`,結束碼仍是 3(啟動失敗)。
    #[test]
    fn signal_setup_failure_is_logged() {
        let d = std::env::temp_dir().join(format!("spillway-rs-sigfail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let log = LogSink::start(LogWriter::open(&d, LogPolicy::default()).unwrap());
        let addr = SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 8787);
        let exit = signal_setup_failed(&log, addr, &std::io::Error::other("x"));
        assert_eq!(exit, Exit::Code(EXIT_STARTUP));
        assert!(log.flush(Duration::from_secs(5)));
        let text: String = std::fs::read_dir(spillway_core::store::logs::logs_dir(&d))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        assert!(text.contains("\"event\":\"gateway_failed\"") && text.contains("127.0.0.1:8787"), "{text}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
