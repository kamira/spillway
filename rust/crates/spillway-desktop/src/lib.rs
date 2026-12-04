//! Spillway 桌面程式(CHG-20261201-02 T12):Slint 主視窗、側欄導覽(D-1–D-8 佔位頁)、狀態列、系統匣(D-7)、
//! 背景閘道、`desktop.json`。`main.rs` 只負責啟動順序;接線與狀態更新放在這裡,測試(`i-slint-backend-testing`)共用。
//! CHG-20261204-01:分頁拆成 `pages/`(控制器與註冊表)、資料服務 `data`;本檔為協調檔,凍結(design D48)。

pub mod data;
pub mod gateway;
pub mod pages;
pub mod settings;
pub mod view;

slint::include_modules!();

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use slint::{ModelRc, SharedString, VecModel};

use crate::data::DataService;
use crate::pages::{PageContext, Pages};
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

/// 接上主視窗(不含資料服務與系統匣;測試用)。見 [`wire_full`]。
pub fn wire(ui: &MainWindow, data_dir: &Path, prefs: Rc<RefCell<SettingsFile>>) -> Rc<Pages> {
    wire_full(ui, data_dir, prefs, None, None, pages::registry())
}

/// 接上主視窗:頁面清單、`desktop.json` 的初始狀態、導覽與側欄的變更寫回 `desktop.json`;
/// 九個分頁控制器 `attach`,目前頁 `on_shown`;外殼的 `navigate` 與資料服務的變更事件分派給控制器。
pub fn wire_full(
    ui: &MainWindow,
    data_dir: &Path,
    prefs: Rc<RefCell<SettingsFile>>,
    data: Option<DataService>,
    tray: Option<slint::Weak<DesktopTray>>,
    controllers: Vec<Rc<dyn pages::PageController>>,
) -> Rc<Pages> {
    ui.set_pages(nav_entries());
    {
        let p = prefs.borrow();
        ui.set_collapsed(p.values.sidebar_collapsed);
        ui.set_page(Page::from_key(&p.values.last_page).unwrap_or(Page::Overview).index() as i32);
    }
    ui.set_data_dir_text(view::status_bar(&GatewayStatus::Starting, data_dir).data_dir.into());
    ui.set_version_text(format!("版本 {}", env!("CARGO_PKG_VERSION")).into());
    apply_status(ui, &GatewayStatus::Starting);

    let pages = Pages::new(controllers);
    pages.install();
    let ctx = PageContext { data: data.clone(), data_dir: data_dir.to_path_buf(), tray };
    pages.attach_all(ui, &ctx);
    pages.shown(ui, Page::from_index(ui.get_page()));

    let remember = {
        let pr = prefs.clone();
        move |page: Page| {
            let mut p = pr.borrow_mut();
            p.values.last_page = page.key().to_owned();
            let _ = p.save();
        }
    };
    let (pg, w, rem) = (pages.clone(), ui.as_weak(), remember.clone());
    ui.on_page_selected(move |i| {
        let page = Page::from_index(i);
        rem(page);
        if let Some(ui) = w.upgrade() {
            pg.shown(&ui, page);
        }
    });
    let (pg, w) = (pages.clone(), ui.as_weak());
    ui.on_navigate(move |i, filter| {
        let page = Page::from_index(i);
        let Some(ui) = w.upgrade() else { return };
        ui.set_page(page.index() as i32);
        remember(page);
        pg.navigate(&ui, page, filter.as_str());
        pg.shown(&ui, page);
    });
    let pr = prefs;
    ui.on_collapse_toggled(move |c| {
        let mut p = pr.borrow_mut();
        p.values.sidebar_collapsed = c;
        let _ = p.save();
    });
    if let Some(d) = data {
        let w = ui.as_weak();
        d.subscribe(move |domain| {
            if let (Some(ui), Some(pg)) = (w.upgrade(), Pages::current()) {
                pg.data_changed(&ui, domain);
            }
        });
    }
    pages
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

