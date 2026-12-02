#![cfg_attr(windows, windows_subsystem = "windows")] // 擁有者回饋 F1:不開主控台視窗
//! Slint PoC 進入點(CHG-20261201-02 T4):主視窗、Slint 內建系統匣(P3)、關閉時縮到系統匣、P7 量測。

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use spillway_poc_slint::{MainWindow, PocTray, wire};
use std::cell::Cell;
use std::time::{Duration, Instant};

fn tray_image() -> Image {
    // 16×16 藍色方塊(PoC 用,不需圖檔)
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(16, 16);
    for p in buf.make_mut_slice() {
        *p = Rgba8Pixel { r: 0x1f, g: 0x6f, b: 0xeb, a: 0xff };
    }
    Image::from_rgba8(buf)
}

fn main() -> Result<(), slint::PlatformError> {
    let started = Instant::now();
    let ui = MainWindow::new()?;
    let _state = wire(&ui);

    // 首幀時間(P7)
    let logged = Cell::new(false);
    ui.window()
        .set_rendering_notifier(move |state, _| {
            if matches!(state, slint::RenderingState::AfterRendering) && !logged.replace(true) {
                eprintln!("poc-slint: 首幀 {} ms", started.elapsed().as_millis());
            }
        })
        .map_err(|e| eprintln!("poc-slint: 無法掛 rendering notifier:{e:?}"))
        .ok();

    // 背景執行緒:每秒加一(P3:隱藏期間事件迴圈是否仍處理背景更新)
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut n = 0;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            n += 1;
            let w = weak.clone();
            if slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_ticks(n);
                }
            })
            .is_err()
            {
                break;
            }
        }
    });

    // 關閉主視窗 → 縮到系統匣;選單「結束」才結束
    ui.window().on_close_requested(|| slint::CloseRequestResponse::HideWindow);

    let tray = PocTray::new()?;
    tray.set_tray_image(tray_image());
    let w = ui.as_weak();
    tray.on_open_main(move || {
        if let Some(ui) = w.upgrade() {
            ui.show().ok();
        }
    });
    tray.on_quit_app(|| {
        slint::quit_event_loop().ok();
    });
    // 功能表「檔案 › 結束」
    ui.on_quit(|| {
        slint::quit_event_loop().ok();
    });

    ui.show()?;
    tray.show()?;
    slint::run_event_loop_until_quit()
}
