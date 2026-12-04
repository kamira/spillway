//! Spillway 桌面程式(CHG-20261201-02 T12):Slint 主視窗、側欄導覽(D-1–D-8 佔位頁)、狀態列、系統匣(D-7)、
//! 背景閘道、`desktop.json`。`main.rs` 只負責啟動順序;接線與狀態更新放在這裡,測試(`i-slint-backend-testing`)共用。

pub mod gateway;
pub mod settings;
pub mod view;

slint::include_modules!();

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use slint::{ModelRc, SharedString, VecModel};

use crate::settings::SettingsFile;
use crate::view::{GatewayStatus, Page};

fn glyph(p: Page) -> &'static str {
    match p {
        Page::Overview => "\u{E80F}",
        Page::Members => "\u{E716}",
        Page::Routes => "\u{E8AB}",
        Page::Mcp => "\u{E703}",
        Page::Ledger => "\u{E7C3}",
        Page::Logs => "\u{E9D9}",
        Page::Settings => "\u{E713}",
    }
}

fn nav_entries() -> ModelRc<NavEntry> {
    ModelRc::new(VecModel::from(
        Page::ALL
            .iter()
            .map(|p| NavEntry { title: p.title().into(), glyph: glyph(*p).into(), note: p.placeholder().into() })
            .collect::<Vec<_>>(),
    ))
}

/// 接上主視窗:頁面清單、`desktop.json` 的初始狀態、導覽與側欄的變更寫回 `desktop.json`。
pub fn wire(ui: &MainWindow, data_dir: &Path, prefs: Rc<RefCell<SettingsFile>>) {
    ui.set_pages(nav_entries());
    {
        let p = prefs.borrow();
        ui.set_collapsed(p.values.sidebar_collapsed);
        ui.set_page(Page::from_key(&p.values.last_page).unwrap_or(Page::Overview).index() as i32);
    }
    ui.set_data_dir_text(view::status_bar(&GatewayStatus::Starting, data_dir).data_dir.into());
    ui.set_version_text(format!("版本 {}", env!("CARGO_PKG_VERSION")).into());
    apply_status(ui, &GatewayStatus::Starting);

    let pr = prefs.clone();
    ui.on_page_selected(move |i| {
        let mut p = pr.borrow_mut();
        p.values.last_page = Page::from_index(i).key().to_owned();
        let _ = p.save();
    });
    let pr = prefs;
    ui.on_collapse_toggled(move |c| {
        let mut p = pr.borrow_mut();
        p.values.sidebar_collapsed = c;
        let _ = p.save();
    });
}

/// 把閘道狀態寫到狀態列(主執行緒呼叫)。
pub fn apply_status(ui: &MainWindow, status: &GatewayStatus) {
    let (dot, text) = view::gateway_text(status);
    ui.set_status_dot(dot.index());
    ui.set_status_text(SharedString::from(text));
}

/// 把閘道狀態寫到系統匣選單。
pub fn apply_tray(tray: &DesktopTray, status: &GatewayStatus) {
    let m = view::tray_menu(status);
    tray.set_header(m.header.into());
    tray.set_open_enabled(m.open_enabled);
    tray.set_quit_enabled(m.quit_enabled);
}

/// 系統匣圖示:16×16 的程式產生圖(圖示檔隨 T14 的資源一起加入)。
pub fn tray_image() -> slint::Image {
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(16, 16);
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i % 16, i / 16);
        // 藍底,中間一道白色「溢流」橫線
        *px = if (7..=8).contains(&y) && (3..13).contains(&x) {
            slint::Rgba8Pixel { r: 0xff, g: 0xff, b: 0xff, a: 0xff }
        } else {
            slint::Rgba8Pixel { r: 0x00, g: 0x5f, b: 0xb8, a: 0xff }
        };
    }
    slint::Image::from_rgba8(buf)
}

