//! iced PoC 進入點(CHG-20261201-02 T5):主視窗、系統匣(P3,tray-icon)、關閉時縮到系統匣、P7 量測。

use iced::futures::{SinkExt, Stream};
use iced::{Subscription, Task, window};
use spillway_poc_iced::{Message, PocApp};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

static STARTED: OnceLock<Instant> = OnceLock::new();
static MENU_IDS: OnceLock<(MenuId, MenuId)> = OnceLock::new();

struct Shell {
    app: PocApp,
    first_view_logged: std::cell::Cell<bool>,
    window: Option<window::Id>,
    _tray: Option<TrayIcon>,
}

fn tray_icon_rgba() -> Icon {
    let rgba = [0x1f, 0x6f, 0xeb, 0xff].repeat(16 * 16);
    Icon::from_rgba(rgba, 16, 16).expect("圖示格式錯誤")
}

fn boot() -> (Shell, Task<Message>) {
    // 系統匣:iced 沒有內建,用 tray-icon;選單事件由背景執行緒轉成 Message
    let open = MenuItem::new("開啟主視窗", true, None);
    let quit = MenuItem::new("結束", true, None);
    let menu = Menu::new();
    menu.append(&MenuItem::new("Spillway PoC · iced", false, None)).ok();
    menu.append(&PredefinedMenuItem::separator()).ok();
    menu.append(&open).ok();
    menu.append(&quit).ok();
    MENU_IDS.set((open.id().clone(), quit.id().clone())).ok();
    let tray = TrayIconBuilder::new()
        .with_tooltip("Spillway PoC (iced)")
        .with_icon(tray_icon_rgba())
        .with_menu(Box::new(menu))
        .build()
        .map_err(|e| eprintln!("poc-iced: 系統匣建立失敗:{e}"))
        .ok();
    (
        Shell { app: PocApp::default(), first_view_logged: false.into(), window: None, _tray: tray },
        window::oldest().map(Message::WindowKnown),
    )
}

fn update(shell: &mut Shell, message: Message) -> Task<Message> {
    match message {
        Message::WindowKnown(id) => {
            shell.window = id;
            Task::none()
        }
        // 關閉主視窗 → 縮到系統匣
        Message::CloseRequested(id) => window::set_mode(id, window::Mode::Hidden),
        Message::TrayOpen => match shell.window {
            Some(id) => window::set_mode(id, window::Mode::Windowed).chain(window::gain_focus(id)),
            None => Task::none(),
        },
        Message::TrayQuit => iced::exit(),
        other => {
            shell.app.update(other);
            // 功能表「檔案 › 結束」
            if shell.app.quit_requested { iced::exit() } else { Task::none() }
        }
    }
}

fn view(shell: &Shell) -> iced::Element<'_, Message> {
    if !shell.first_view_logged.replace(true) {
        eprintln!("poc-iced: 首次 view {} ms", STARTED.get().unwrap().elapsed().as_millis());
    }
    shell.app.view()
}

/// 背景執行緒:每秒一個 Tick(P3),並把系統匣選單事件轉成 Message。
fn background() -> impl Stream<Item = Message> {
    iced::stream::channel(32, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
        let mut tx = out.clone();
        std::thread::spawn(move || {
            let mut last_tick = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(100));
                if let Ok(ev) = MenuEvent::receiver().try_recv() {
                    if let Some((open, quit)) = MENU_IDS.get() {
                        let msg = if ev.id == *open {
                            Some(Message::TrayOpen)
                        } else if ev.id == *quit {
                            Some(Message::TrayQuit)
                        } else {
                            None
                        };
                        if let Some(m) = msg {
                            let _ = tx.try_send(m);
                        }
                    }
                }
                if last_tick.elapsed() >= Duration::from_secs(1) {
                    last_tick = Instant::now();
                    if tx.try_send(Message::Tick).is_err() && tx.is_closed() {
                        break;
                    }
                }
            }
        });
        let _ = out.flush().await;
        iced::futures::future::pending::<()>().await;
    })
}

fn subscription(shell: &Shell) -> Subscription<Message> {
    let mut subs = vec![Subscription::run(background), window::close_requests().map(Message::CloseRequested)];
    // 側欄延伸動畫進行中才訂閱影格,平時不重繪
    if shell.app.animating() {
        subs.push(window::frames().map(Message::Frame));
    }
    Subscription::batch(subs)
}

fn main() -> iced::Result {
    STARTED.set(Instant::now()).ok();
    iced::application(boot, update, view)
        .title("PoC iced")
        .window_size((960.0, 640.0))
        .exit_on_close_request(false)
        .subscription(subscription)
        .run()
}
