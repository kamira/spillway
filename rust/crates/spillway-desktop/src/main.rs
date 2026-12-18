#![cfg_attr(windows, windows_subsystem = "windows")] // 決策 3:windows 子系統,不開主控台視窗(F1)
//! `spillway-desktop`(CHG-20261201-02 T12):主執行緒跑 Slint 事件迴圈,閘道在背景執行緒。
//!
//! 啟動順序:資料目錄 → `spillway.lock`(被占用:訊息框「Spillway 已在執行」後結束碼 1,不開資料庫;決策 13)→
//! 資料庫(失敗:訊息框後結束碼 3)→ `desktop.json` → 主視窗、系統匣、閘道。
//! 關閉主視窗縮到系統匣(`close_to_tray`,預設開);功能表「檔案 › 結束」或系統匣「結束」做與 spec 14.1 相同的正常關閉。
//!
//! 參數:`--autostart`(登入啟動:只放系統匣,不顯示主視窗)、`--port <n>`(覆寫 `desktop.json` 的埠號)、
//! `--headless-test`(L3 測試:不建立視窗,閘道就緒時在 stdout 印 `ready <位址>`,stdin 關閉後正常關閉並結束)、
//! `--test-exit-on-stdin-eof`(L4 測試專用結束通道:照常顯示視窗,stdin 關閉時走與「結束」相同的正常關閉)。
//! 本筆不簽發存取 token(由 D-6 / 首次設定精靈,GUI CHG;或 `spillway-rs init`)。

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use slint::ComponentHandle;
use spillway_core::dirs::{DirInputs, data_dir};
use spillway_core::store::log_sink::{LogSink, database_failure};
use spillway_core::store::logs::{LogEvent, LogWriter};
use spillway_core::{LockError, db, lock_data_dir};
use spillway_desktop::data::{DataService, event_loop_dispatch};
use spillway_desktop::gateway::{GRACE, Gateway, GatewayConfig, GatewayHost, Notify, SESSION_END_LIMIT, end_session_and_flush};
use spillway_desktop::pages::{PageContext, Pages};
use spillway_desktop::settings::SettingsFile;
use spillway_desktop::view::GatewayStatus;
use spillway_desktop::{DesktopTray, MainWindow, Quit, apply_status, apply_tray, pages, tray_image, wire_full};
use spillway_platform::{SessionEndWatcher, message_box};

const TITLE: &str = "Spillway";
const EXIT_LOCKED: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_STARTUP: i32 = 3;
/// 結束前等日誌寫完的上限(不拖延結束)。
const LOG_FLUSH: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Default)]
struct Args {
    autostart: bool,
    headless_test: bool,
    test_exit_on_stdin_eof: bool,
    port: Option<u16>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--autostart" => a.autostart = true,
            "--headless-test" => a.headless_test = true,
            "--test-exit-on-stdin-eof" => a.test_exit_on_stdin_eof = true,
            "--port" => {
                let v = it.next().ok_or("--port 需要埠號")?;
                a.port = Some(v.parse::<u16>().ok().filter(|p| *p > 0).ok_or("--port 必須是 1–65535")?);
            }
            other => return Err(format!("不認得的參數:{other}")),
        }
    }
    Ok(a)
}

fn main() {
    std::process::exit(real_main());
}

/// 錯誤訊息:無頭測試寫 stderr,一般啟動用訊息框。
fn report(headless: bool, text: &str) {
    if headless {
        eprintln!("spillway-desktop: {text}");
    } else {
        message_box(TITLE, text);
    }
}

fn real_main() -> i32 {
    let args = match parse_args() {
        Ok(a) => a,
        Err(m) => {
            report(true, &m);
            return EXIT_USAGE;
        }
    };
    let h = args.headless_test;
    let Some(dir) = data_dir(&DirInputs::from_process()) else {
        report(h, "找不到預設資料目錄(請設定 SPILLWAY_HOME)");
        return EXIT_LOCKED;
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        report(h, &format!("無法建立資料目錄 {}({e})", dir.display()));
        return EXIT_LOCKED;
    }
    let _lock = match lock_data_dir(&dir) {
        Ok(l) => l,
        Err(LockError::Busy) => {
            report(h, &format!("Spillway 已在執行。\n資料目錄:{}", dir.display()));
            return EXIT_LOCKED;
        }
        Err(e) => {
            report(h, &e.to_string());
            return EXIT_LOCKED;
        }
    };
    // 日誌(CHG-20261216-01):取得鎖之後才開(同一資料目錄只有一個寫入端);開不起來時不寫日誌,其餘照常
    // 保存設定取自 desktop.json(CHG-20261218-01 決策 6);設定頁儲存後再以 set_policy 更新
    let prefs = SettingsFile::load(&dir);
    let log = LogWriter::open(&dir, prefs.values.log_policy()).map_or_else(|_| LogSink::disabled(), LogSink::start);
    let db_path = dir.join(db::DB_FILENAME);
    if let Err(e) = db::open(&db_path) {
        log.send(LogEvent::DatabaseFailed { kind: database_failure(&e) });
        log.flush(LOG_FLUSH);
        report(h, &format!("啟動失敗:{e}"));
        return EXIT_STARTUP;
    }
    log.send(LogEvent::DatabaseChecked { schema_version: db::SCHEMA_VERSION as u32 });
    let cfg = GatewayConfig {
        db_path,
        data_dir: dir.clone(),
        port: args.port.unwrap_or(prefs.values.port),
        grace: GRACE,
        log: log.clone(),
    };
    let code = if h {
        headless(cfg)
    } else {
        match gui(cfg, &dir, prefs, args.autostart, args.test_exit_on_stdin_eof) {
            Ok(()) => 0,
            Err(e) => {
                report(false, &format!("無法建立視窗:{e}"));
                EXIT_STARTUP
            }
        }
    };
    log.flush(LOG_FLUSH);
    code
}

fn headless(cfg: GatewayConfig) -> i32 {
    // 資料服務照常啟動與結束(CHG-20261204-01 T4 L3);無頭模式沒有事件迴圈,回呼直接在資料執行緒執行
    let data = match DataService::start(&cfg.db_path, Arc::new(|job| job())) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("spillway-desktop: 資料服務未啟動:{e}");
            return EXIT_STARTUP;
        }
    };
    let (tx, rx) = mpsc::channel();
    let gw = Gateway::start(cfg, Arc::new(move |s| {
        let _ = tx.send(s);
    }));
    for s in rx.iter() {
        match s {
            GatewayStatus::Running { addr } => {
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "ready {addr}");
                let _ = out.flush();
                break;
            }
            GatewayStatus::Failed(r) => {
                eprintln!("spillway-desktop: 閘道未啟動:{r}");
                return EXIT_STARTUP;
            }
            _ => {}
        }
    }
    let mut sink = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut sink);
    data.shutdown();
    gw.shutdown();
    0
}

fn gui(
    cfg: GatewayConfig,
    dir: &std::path::Path,
    prefs: SettingsFile,
    autostart: bool,
    exit_on_stdin_eof: bool,
) -> Result<(), slint::PlatformError> {
    let prefs = Rc::new(RefCell::new(prefs));
    let ui = MainWindow::new()?;
    let tray = DesktopTray::new()?;
    // 資料服務(CHG-20261204-01 T4):開不起來時告知原因,分頁以空狀態顯示,不阻擋外殼與閘道
    let data = DataService::start(&cfg.db_path, event_loop_dispatch())
        .map_err(|e| report(false, &format!("資料服務未啟動,各頁無法顯示資料:{e}")))
        .ok();
    tray.set_tray_image(tray_image());
    apply_tray(&tray, &GatewayStatus::Starting);

    // 背景閘道的狀態 → 主執行緒的狀態列與系統匣
    let (wu, wt) = (ui.as_weak(), tray.as_weak());
    let notify: Notify = Arc::new(move |s: GatewayStatus| {
        let (u, t) = (wu.clone(), wt.clone());
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = u.upgrade() {
                apply_status(&ui, &s);
            }
            if let Some(tray) = t.upgrade() {
                apply_tray(&tray, &s);
            }
            if let (Some(ui), Some(pg)) = (u.upgrade(), Pages::current()) {
                pg.gateway_status(&ui, &s);
            }
        });
    });
    let log = cfg.log.clone();
    let gateway = GatewayHost::start(cfg, notify);
    let ctx = PageContext {
        data: data.clone(),
        data_dir: dir.to_path_buf(),
        prefs: prefs.clone(),
        gateway: Some(gateway.clone()),
        tray: Some(tray.as_weak()),
    };
    let pages = wire_full(&ui, ctx, pages::registry_with_log(log.clone()));

    // 結束:先問目前頁(CHG-20261207-07),再正常關閉閘道(背景執行緒等待,至多 30 秒),完成後才離開事件迴圈;
    // 等待中再按一次「結束」立即離開
    let quit = {
        let (gateway, data) = (gateway.clone(), data.clone());
        let begin = move || {
            let (gw, data) = (gateway.clone(), data.clone());
            std::thread::spawn(move || {
                if let Some(d) = data {
                    d.shutdown();
                }
                gw.shutdown();
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
            });
        };
        Quit::new(&ui, pages, begin, || {
            let _ = slint::quit_event_loop();
        })
    };
    // 登出與關機(CHG-20261208-02 T2):不詢問未儲存的變更(決策 8),在時限內關閉後離開事件迴圈。
    // 監看不起來時只是回到由 Windows 直接終止,不阻擋啟動
    let session_ended = Rc::new(Cell::new(false));
    let _session_end = {
        let (gateway, data, ended, log) = (gateway.clone(), data.clone(), session_ended.clone(), log.clone());
        SessionEndWatcher::new(move || {
            ended.set(true);
            end_session_and_flush(data, &gateway, &log, SESSION_END_LIMIT);
            let _ = slint::quit_event_loop();
        })
    };
    let q = quit.clone();
    ui.on_quit(move || {
        q.request();
    });
    let q = quit.clone();
    tray.on_quit_app(move || {
        q.request();
    });
    let w = ui.as_weak();
    tray.on_open_main(move || {
        if let Some(ui) = w.upgrade() {
            spillway_desktop::bring_to_front(&ui);
        }
    });
    // L4 測試專用結束通道:背景執行緒讀到 stdin 結束就設旗標,主執行緒的計時器看到旗標後走正常的「結束」
    let _exit_timer = exit_on_stdin_eof.then(|| {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let f = flag.clone();
        std::thread::spawn(move || {
            let mut sink = Vec::new();
            let _ = std::io::stdin().read_to_end(&mut sink);
            f.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let timer = slint::Timer::default();
        let q = quit.clone();
        timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(200), move || {
            if flag.swap(false, std::sync::atomic::Ordering::SeqCst) {
                q.request();
            }
        });
        timer
    });
    let q = quit.clone();
    ui.window().on_close_requested(move || {
        let to_tray = prefs.borrow().values.close_to_tray;
        // 縮到系統匣不詢問(草稿還在);要結束而被目前頁擋下時,視窗留著顯示提示
        if to_tray || q.request() { slint::CloseRequestResponse::HideWindow } else { slint::CloseRequestResponse::KeepWindowShown }
    });

    tray.show()?;
    if !autostart {
        ui.show()?;
    }
    slint::run_event_loop_until_quit()?;
    // 正常路徑下閘道已在「結束」時關閉;其他路徑(例如事件迴圈自行結束)在此收尾
    if !quit.started() && !session_ended.get() {
        gateway.shutdown();
    }
    Ok(())
}
