//! Spillway 桌面程式(CHG-20261201-02 T12):Slint 主視窗、側欄導覽(D-1–D-8 佔位頁)、狀態列、系統匣(D-7)、
//! 背景閘道、`desktop.json`。`main.rs` 只負責啟動順序;接線與狀態更新放在這裡,測試(`i-slint-backend-testing`)共用。
//! CHG-20261204-01:分頁拆成 `pages/`(控制器與註冊表)、資料服務 `data`;本檔為協調檔,凍結(design D48)。

pub mod data;
pub mod dialogs;
pub mod gateway;
pub mod pages;
pub mod settings;
pub mod view;

slint::include_modules!();

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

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
    let ctx = PageContext { data: None, data_dir: data_dir.to_path_buf(), prefs, gateway: None, tray: None };
    wire_full(ui, ctx, pages::registry())
}

/// 接上主視窗:頁面清單、`desktop.json` 的初始狀態、導覽與側欄的變更寫回 `desktop.json`;
/// 九個分頁控制器 `attach`,目前頁 `on_shown`;外殼的 `navigate` 與資料服務的變更事件分派給控制器。
pub fn wire_full(ui: &MainWindow, ctx: PageContext, controllers: Vec<Rc<dyn pages::PageController>>) -> Rc<Pages> {
    let prefs = ctx.prefs.clone();
    ui.set_pages(nav_entries());
    {
        let p = prefs.borrow();
        ui.set_collapsed(p.values.sidebar_collapsed);
        ui.set_page(Page::from_key(&p.values.last_page).unwrap_or(Page::Overview).index() as i32);
    }
    ui.set_data_dir_text(view::status_bar(&GatewayStatus::Starting, &ctx.data_dir).data_dir.into());
    ui.set_version_text(format!("版本 {}", env!("CARGO_PKG_VERSION")).into());
    apply_status(ui, &GatewayStatus::Starting);

    if let Some(gw) = &ctx.gateway {
        let g = gw.clone();
        ui.on_gateway_pause_toggled(move || if g.is_paused() { g.resume() } else { g.pause() });
        let g = gw.clone();
        ui.on_gateway_restart(move || g.restart_same_port());
    }

    let pages = Pages::new(controllers);
    pages.install();
    // 先訂閱再 attach:控制器在 attach 內送出的寫入也會收到事件
    if let Some(d) = &ctx.data {
        let w = ui.as_weak();
        d.subscribe(move |domain| {
            if let (Some(ui), Some(pg)) = (w.upgrade(), Pages::current()) {
                pg.data_changed(&ui, domain);
            }
        });
    }
    pages.attach_all(ui, &ctx);
    pages.shown(ui, Page::from_index(ui.get_page()));

    let sw = Rc::new(Switcher { ui: ui.as_weak(), pages: pages.clone(), prefs: prefs.clone() });
    let s = sw.clone();
    ui.on_page_selected(move |i| s.request(Page::from_index(i), None));
    let s = sw.clone();
    ui.on_menu_action(move |a| menu_action(&s, a.as_str()));
    ui.on_navigate(move |i, filter| sw.request(Page::from_index(i), Some(filter)));
    let pr = prefs;
    ui.on_collapse_toggled(move |c| {
        let mut p = pr.borrow_mut();
        p.values.sidebar_collapsed = c;
        let _ = p.save();
    });
    pages
}

/// 功能表項目(CHG-20261218-01 決策 2–4)。有對話框的項目切到所屬頁並交給該頁(經離開前攔截);
/// 其他項目直接呼叫設定頁的函式,不切頁。
fn menu_action(sw: &Rc<Switcher>, action: &str) {
    use pages::{action as act, settings};
    let go = |page: Page, a: &str| sw.request(page, Some(act::filter(a).into()));
    match action {
        "import" => go(Page::Settings, act::IMPORT),
        "export" => go(Page::Settings, act::EXPORT),
        "rotate-token" => go(Page::Settings, act::ROTATE_TOKEN),
        "export-csv" => go(Page::Ledger, act::EXPORT_CSV),
        "open-data-dir" => settings::menu_open_data_dir(),
        "open-logs" => settings::menu_open_logs_dir(),
        "clear-cooldowns" => settings::menu_clear_cooldowns(),
        "autostart" => settings::menu_toggle_autostart(),
        "low-quota" => settings::menu_toggle_low_quota(),
        "close-window" => {
            if let Some(ui) = sw.ui.upgrade() {
                ui.window().dispatch_event(slint::platform::WindowEvent::CloseRequested);
            }
        }
        _ => {}
    }
}

/// 切頁(側欄、功能表、`navigate` 共用):先問目前頁能不能離開,可以才換頁、寫回 `desktop.json`、通知目標頁。
struct Switcher {
    ui: slint::Weak<MainWindow>,
    pages: Rc<Pages>,
    prefs: Rc<RefCell<SettingsFile>>,
}

impl Switcher {
    /// `filter`:經 `navigate` 時為 `Some`,目標頁會收到 `on_navigate`。
    fn request(self: &Rc<Self>, page: Page, filter: Option<SharedString>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let current = Page::from_index(ui.get_page());
        if page != current {
            // 重做時直接呼叫本函式,不經 Slint callback(callback 執行中再觸發會被忽略)
            let (s, f) = (self.clone(), filter.clone());
            if !self.pages.can_leave(&ui, current, Rc::new(move || s.request(page, f.clone()))) {
                return;
            }
        }
        ui.set_page(page.index() as i32);
        {
            let mut p = self.prefs.borrow_mut();
            p.values.last_page = page.key().to_owned();
            let _ = p.save();
        }
        if let Some(f) = &filter {
            self.pages.navigate(&ui, page, f.as_str());
        }
        self.pages.shown(&ui, page);
    }
}

/// 主視窗標題(`ui/main.slint`);找自己的視窗時用(CHG-20261208-03 決策 2)。
pub const MAIN_WINDOW_TITLE: &str = "Spillway 分洪道";

/// 把主視窗帶到前面(CHG-20261208-03 決策 1):隱藏時顯示、最小化時還原、再移到最前面;最大化狀態保留。
/// 系統拒絕移到前面時不強制,也不回報錯誤(決策 3)。
pub fn bring_to_front(ui: &MainWindow) {
    if !ui.window().is_visible() {
        let _ = ui.show();
    }
    // 最小化的視窗仍算可見,show() 不會還原它;還原後回到最小化前的大小(含最大化)
    if ui.window().is_minimized() {
        ui.window().set_minimized(false);
    }
    spillway_platform::foreground::bring_to_foreground(MAIN_WINDOW_TITLE);
}

/// 結束程式的判斷(功能表、系統匣、關閉視窗共用):先問目前頁能不能離開,可以才開始正常關閉。
pub struct Quit {
    ui: slint::Weak<MainWindow>,
    pages: Rc<Pages>,
    started: Cell<bool>,
    begin: Box<dyn Fn()>,
    force: Box<dyn Fn()>,
}

impl Quit {
    /// `begin`:開始正常關閉(只呼叫一次);`force`:關閉進行中再按一次「結束」,立即離開。
    pub fn new(ui: &MainWindow, pages: Rc<Pages>, begin: impl Fn() + 'static, force: impl Fn() + 'static) -> Rc<Quit> {
        Rc::new(Quit { ui: ui.as_weak(), pages, started: Cell::new(false), begin: Box::new(begin), force: Box::new(force) })
    }

    /// 要求結束。回 `false` 表示目前頁擋下(主視窗隱藏或最小化時先顯示,否則看不到提示);之後由該頁的 `resume` 重做。
    pub fn request(self: &Rc<Self>) -> bool {
        if self.started.get() {
            (self.force)();
            return true;
        }
        if let Some(ui) = self.ui.upgrade() {
            let q = self.clone();
            let resume = Rc::new(move || {
                q.request();
            });
            if !self.pages.can_leave(&ui, Page::from_index(ui.get_page()), resume) {
                bring_to_front(&ui);
                return false;
            }
        }
        self.started.set(true);
        (self.begin)();
        true
    }

    /// 已開始正常關閉。
    pub fn started(&self) -> bool {
        self.started.get()
    }
}

/// 把閘道狀態寫到狀態列與功能表「閘道」(主執行緒呼叫)。
pub fn apply_status(ui: &MainWindow, status: &GatewayStatus) {
    let (dot, text) = view::gateway_text(status);
    ui.set_status_dot(dot.index());
    ui.set_status_text(SharedString::from(text));
    let m = view::gateway_menu(status);
    ui.set_gateway_paused(m.paused);
    ui.set_gateway_pause_enabled(m.pause_enabled);
    ui.set_gateway_restart_enabled(m.restart_enabled);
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
        // 藍底,中間一道白色「分流」橫線
        *px = if (7..=8).contains(&y) && (3..13).contains(&x) {
            slint::Rgba8Pixel { r: 0xff, g: 0xff, b: 0xff, a: 0xff }
        } else {
            slint::Rgba8Pixel { r: 0x00, g: 0x5f, b: 0xb8, a: 0xff }
        };
    }
    slint::Image::from_rgba8(buf)
}

