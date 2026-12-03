#![cfg_attr(windows, windows_subsystem = "windows")] // 擁有者回饋 F1:不開主控台視窗
//! egui PoC 進入點(CHG-20261201-02 T3):主視窗、系統匣(P3)、關閉時縮到系統匣、P7 量測。

use spillway_poc_egui::app::{PocApp, install_cjk_font};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

struct Shell {
    app: PocApp,
    started: Instant,
    first_frame_logged: bool,
    quitting: Arc<AtomicBool>,
    _tray: Option<TrayIcon>,
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 關閉主視窗 → 縮到系統匣(spec 10.7.1 的 PoC 版);選單「結束」才真的關閉
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        // 功能表「檔案 › 結束」
        if self.app.quit_requested {
            self.app.quit_requested = false;
            self.quitting.store(true, Ordering::SeqCst);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.first_frame_logged {
            self.first_frame_logged = true;
            eprintln!("poc-egui: 首幀 {} ms", self.started.elapsed().as_millis());
        }
        self.app.draw(ui);
    }
}

fn tray_icon_rgba() -> Icon {
    // 16×16 藍色方塊(PoC 用,不需圖檔)
    let rgba = [0x1f, 0x6f, 0xeb, 0xff].repeat(16 * 16);
    Icon::from_rgba(rgba, 16, 16).expect("圖示格式錯誤")
}

fn main() -> eframe::Result {
    let started = Instant::now();
    let ticks = Arc::new(AtomicU64::new(0));
    let quitting = Arc::new(AtomicBool::new(false));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("PoC egui").with_inner_size([960.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native(
        "spillway-poc-egui",
        options,
        Box::new(move |cc| {
            let font = install_cjk_font(&cc.egui_ctx);
            eprintln!("poc-egui: 字型 {}", font.unwrap_or("(找不到系統繁中字型)"));

            // 背景執行緒:每秒加一並要求重繪(P3)
            let ctx = cc.egui_ctx.clone();
            let t = ticks.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    t.fetch_add(1, Ordering::Relaxed);
                    ctx.request_repaint();
                }
            });

            // 系統匣:開啟主視窗、結束
            let open = MenuItem::new("開啟主視窗", true, None);
            let quit = MenuItem::new("結束", true, None);
            let menu = Menu::new();
            menu.append(&MenuItem::new("Spillway PoC · egui", false, None)).ok();
            menu.append(&PredefinedMenuItem::separator()).ok();
            menu.append(&open).ok();
            menu.append(&quit).ok();
            let tray = TrayIconBuilder::new()
                .with_tooltip("Spillway PoC (egui)")
                .with_icon(tray_icon_rgba())
                .with_menu(Box::new(menu))
                .build()
                .map_err(|e| eprintln!("poc-egui: 系統匣建立失敗:{e}"))
                .ok();
            let (open_id, quit_id) = (open.id().clone(), quit.id().clone());
            let ctx = cc.egui_ctx.clone();
            let q = quitting.clone();
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                if ev.id == open_id {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                } else if ev.id == quit_id {
                    q.store(true, Ordering::SeqCst);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ctx.request_repaint();
            }));

            Ok(Box::new(Shell { app: PocApp::new(ticks), started, first_frame_logged: false, quitting, _tray: tray }))
        }),
    )
}
