//! 分頁控制器(CHG-20261204-01 T2,決策 2;design D48)。協調檔,凍結。
//!
//! 每個分頁一個控制器(`src/pages/<頁>.rs`,歸屬見各檔檔頭),實作 [`PageController`];[`registry`] 固定列出九項,
//! 分頁 CHG 不需要改本檔。控制器在 GUI 執行緒執行:UI 狀態放在該頁的 `<頁>Api` global(`ui.global::<XxxApi>()`),
//! 資料一律經 [`PageContext::data`](資料服務執行緒)存取,不在 GUI 執行緒碰 SQLite。
//!
//! 命名:`ui/pages/` 下的 `struct`、`enum`、`global` 一律以頁名開頭(`LedgerRow`、`RoutesMode`)。Slint 把全部型別產生在
//! 同一個 Rust 模組,不同頁同名時會默默改名(`Row2`),合併後才出錯;`tests/pages_contract.rs` 檢查。
//!
//! `ui.invoke_navigate` 在 `attach`、`can_leave`、`on_navigate` 與由 navigate 觸發的 `on_shown` 裡呼叫會被忽略(外殼尚未接上,或 callback
//! 正在執行);需要時以 `slint::Timer::single_shot(Duration::ZERO, …)` 延後到下一輪事件迴圈。

pub mod context_window;
pub mod ledger;
pub mod logs;
pub mod mcp;
pub mod members;
pub mod overview;
pub mod routes;
pub mod settings;
pub mod tray;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use crate::data::{DataService, Domain};
use spillway_core::store::log_sink::LogSink;
use crate::gateway::GatewayHost;
use crate::settings::SettingsFile;
use crate::view::{GatewayStatus, Page};
use crate::{DesktopTray, MainWindow};

/// 九個分頁(spec 10.3 D-1–D-9)。前七個對應側欄導覽;`Tray` 是系統匣選單(D-7),`ContextWindow` 是獨立視窗(D-9)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageId {
    Overview,
    Members,
    Routes,
    Mcp,
    Ledger,
    Logs,
    Settings,
    Tray,
    ContextWindow,
}

impl PageId {
    pub const ALL: [PageId; 9] = [
        PageId::Overview,
        PageId::Members,
        PageId::Routes,
        PageId::Mcp,
        PageId::Ledger,
        PageId::Logs,
        PageId::Settings,
        PageId::Tray,
        PageId::ContextWindow,
    ];

    /// 對應的側欄導覽頁(D-7、D-9 沒有)。
    pub fn nav(self) -> Option<Page> {
        match self {
            PageId::Overview => Some(Page::Overview),
            PageId::Members => Some(Page::Members),
            PageId::Routes => Some(Page::Routes),
            PageId::Mcp => Some(Page::Mcp),
            PageId::Ledger => Some(Page::Ledger),
            PageId::Logs => Some(Page::Logs),
            PageId::Settings => Some(Page::Settings),
            PageId::Tray | PageId::ContextWindow => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            PageId::Tray => "D-7",
            PageId::ContextWindow => "D-9",
            p => p.nav().map_or("", Page::code),
        }
    }
}

/// 控制器在 `attach` 時拿到的共用資源。
#[derive(Clone)]
pub struct PageContext {
    /// 資料服務;沒有資料庫時(例如部分測試)為 `None`,控制器應顯示空狀態而不是 panic。
    pub data: Option<DataService>,
    pub data_dir: PathBuf,
    /// `desktop.json` 的唯一一份記憶體副本,與外殼共用(D-6 使用)。要改設定就改這份再 `save()`;
    /// 不要另外 `SettingsFile::load`,否則外殼下次存檔會蓋掉。借用要短,不得跨越 `ui.invoke_*` 呼叫。
    /// 「關閉視窗時縮到系統匣」在關閉當下讀這份,改了立即生效;埠號要再呼叫 `gateway.restart`。
    pub prefs: Rc<RefCell<SettingsFile>>,
    /// 閘道控制(D-6 使用);測試中可為 `None`。
    pub gateway: Option<GatewayHost>,
    /// 系統匣元件(D-7 控制器使用);測試中可為 `None`。
    pub tray: Option<slint::Weak<DesktopTray>>,
}

/// 分頁控制器。全部方法在 GUI 執行緒呼叫;預設實作什麼都不做。
pub trait PageController {
    fn id(&self) -> PageId;
    /// 程式啟動時呼叫一次:接上該頁 `<頁>Api` 的 callback、啟動初次查詢。
    fn attach(&self, _ui: &MainWindow, _ctx: &PageContext) {}
    /// 該頁成為目前頁時呼叫(含啟動時還原的那一頁)。
    fn on_shown(&self, _ui: &MainWindow) {}
    /// 其他頁經外殼的 `navigate(page, filter)` 要求切到本頁時呼叫;`filter` 是呼叫端給的 JSON 字串。
    fn on_navigate(&self, _ui: &MainWindow, _filter: &str) {}
    /// 離開本頁前的詢問(CHG-20261207-07):切到別頁、`navigate` 到別頁、結束程式之前呼叫,只問目前頁。
    ///
    /// 有未儲存的變更時:保存 `resume`(取代先前保存的)、顯示自己的提示,回 `false`,外殼就不做這次動作。
    /// 使用者選了儲存(寫入成功後)或捨棄,清掉草稿再呼叫 `resume()` 重做原動作;選取消就丟掉 `resume`。
    /// `resume` 會再問一次本方法,草稿沒清掉仍會被擋。
    ///
    /// 呼叫 `resume()` 前先放開自己的 `RefCell` 借用(例如 `let r = cell.take();` 再呼叫),它會同步執行本方法與目標頁的
    /// `on_navigate`、`on_shown`。不要在本方法內呼叫 `resume`:沒有東西要存就回 `true`。
    /// 縮到系統匣、點目前頁的導覽項、結束進行中再按一次「結束」都不會詢問;登出與關機也不會。
    fn can_leave(&self, _ui: &MainWindow, _resume: Rc<dyn Fn()>) -> bool {
        true
    }
    /// 資料變更事件(本程式的寫入或外部寫入)廣播給所有控制器。
    fn on_data_changed(&self, _ui: &MainWindow, _domain: Domain) {}
    /// 閘道狀態改變時廣播給所有控制器(狀態列與系統匣標題由外殼更新)。
    fn on_gateway_status(&self, _ui: &MainWindow, _status: &GatewayStatus) {}
}

/// 功能表要求分頁執行的動作(CHG-20261218-01 決策 4):`navigate(頁, {"action": …})`。
pub mod action {
    /// 設定頁:打開匯入對話框。
    pub const IMPORT: &str = "import";
    /// 設定頁:匯出設定(存檔對話框)。
    pub const EXPORT: &str = "export";
    /// 設定頁:重新產生 token(打開既有的確認對話框)。
    pub const ROTATE_TOKEN: &str = "rotate_token";
    /// 帳本頁:以目前的篩選匯出 CSV。
    pub const EXPORT_CSV: &str = "export_csv";

    /// `navigate` 的篩選字串;只有 `action` 一個鍵。
    pub fn filter(action: &str) -> String {
        serde_json::json!({ "action": action }).to_string()
    }

    /// 篩選字串是動作時回傳動作名稱;其他(含一般的篩選條件)回傳 `None`。
    pub fn parse(filter: &str) -> Option<String> {
        let serde_json::Value::Object(map) = serde_json::from_str(filter).ok()? else { return None };
        if map.len() != 1 {
            return None;
        }
        map.get("action")?.as_str().map(str::to_owned)
    }
}

/// 固定的九項註冊表,順序同 [`PageId::ALL`]。
pub fn registry() -> Vec<Rc<dyn PageController>> {
    registry_with_log(LogSink::disabled())
}

/// 同 [`registry`],設定頁寫入 `log`(正式程式用;CHG-20261218-01 決策 6、7)。
pub fn registry_with_log(log: LogSink) -> Vec<Rc<dyn PageController>> {
    let settings = settings::SettingsController::new(settings::Deps { log, ..Default::default() });
    vec![
        Rc::new(overview::OverviewController::default()),
        Rc::new(members::MembersController::default()),
        Rc::new(routes::RoutesController::default()),
        Rc::new(mcp::McpController::default()),
        Rc::new(ledger::LedgerController::default()),
        Rc::new(logs::LogsController::default()),
        Rc::new(settings),
        Rc::new(tray::TrayController::default()),
        Rc::new(context_window::ContextWindowController::default()),
    ]
}

/// 已接上的控制器集合(外殼用來分派事件)。
pub struct Pages {
    list: Vec<Rc<dyn PageController>>,
}

thread_local! {
    /// GUI 執行緒上目前的分頁集合:資料服務的事件回呼(必須是 `Send`)經 `Dispatch` 回到 GUI 執行緒後由此找到控制器。
    static CURRENT: RefCell<Option<Rc<Pages>>> = const { RefCell::new(None) };
}

impl Pages {
    pub fn new(list: Vec<Rc<dyn PageController>>) -> Rc<Pages> {
        Rc::new(Pages { list })
    }

    pub fn controllers(&self) -> &[Rc<dyn PageController>] {
        &self.list
    }

    pub fn attach_all(&self, ui: &MainWindow, ctx: &PageContext) {
        for c in &self.list {
            c.attach(ui, ctx);
        }
    }

    pub fn shown(&self, ui: &MainWindow, page: Page) {
        for c in self.list.iter().filter(|c| c.id().nav() == Some(page)) {
            c.on_shown(ui);
        }
    }

    pub fn navigate(&self, ui: &MainWindow, page: Page, filter: &str) {
        for c in self.list.iter().filter(|c| c.id().nav() == Some(page)) {
            c.on_navigate(ui, filter);
        }
    }

    /// 目前頁 `page` 能不能離開;`resume` 重做被擋下的動作。
    pub fn can_leave(&self, ui: &MainWindow, page: Page, resume: Rc<dyn Fn()>) -> bool {
        self.list.iter().filter(|c| c.id().nav() == Some(page)).all(|c| c.can_leave(ui, resume.clone()))
    }

    pub fn data_changed(&self, ui: &MainWindow, domain: Domain) {
        for c in &self.list {
            c.on_data_changed(ui, domain);
        }
    }

    pub fn gateway_status(&self, ui: &MainWindow, status: &GatewayStatus) {
        for c in &self.list {
            c.on_gateway_status(ui, status);
        }
    }

    /// 設為本執行緒目前的分頁集合(資料事件由此分派)。
    pub fn install(self: &Rc<Self>) {
        CURRENT.with(|c| *c.borrow_mut() = Some(self.clone()));
    }

    /// 本執行緒目前的分頁集合。
    pub fn current() -> Option<Rc<Pages>> {
        CURRENT.with(|c| c.borrow().clone())
    }
}
