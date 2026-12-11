//! 畫面狀態的純邏輯(CHG-20261201-02 T12 L1):導覽頁、狀態列文字、系統匣選單項。不碰 Slint,方便單元測試。

use std::net::SocketAddrV4;
use std::path::Path;

/// 側欄導覽的頁面(spec 10.3;順序依確認的 mockup)。D-7 是系統匣選單、D-9 是 Context 視窗,不在側欄。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    Members,
    Routes,
    Mcp,
    Ledger,
    Logs,
    Settings,
}

impl Page {
    pub const ALL: [Page; 7] = [Page::Overview, Page::Members, Page::Routes, Page::Mcp, Page::Ledger, Page::Logs, Page::Settings];

    pub fn code(self) -> &'static str {
        match self {
            Page::Overview => "D-1",
            Page::Members => "D-2",
            Page::Routes => "D-3",
            Page::Mcp => "D-4",
            Page::Ledger => "D-5",
            Page::Logs => "D-8",
            Page::Settings => "D-6",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::Overview => "總覽",
            Page::Members => "成員",
            Page::Routes => "Route 與群組",
            Page::Mcp => "MCP 設定",
            Page::Ledger => "帳本",
            Page::Logs => "日誌",
            Page::Settings => "設定",
        }
    }

    /// `desktop.json` 的 `last_page` 值。
    pub fn key(self) -> &'static str {
        match self {
            Page::Overview => "overview",
            Page::Members => "members",
            Page::Routes => "routes",
            Page::Mcp => "mcp",
            Page::Ledger => "ledger",
            Page::Logs => "logs",
            Page::Settings => "settings",
        }
    }

    pub fn from_key(key: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|p| p.key() == key)
    }

    pub fn index(self) -> usize {
        Page::ALL.iter().position(|p| *p == self).unwrap_or(0)
    }

    /// 超出範圍時回到總覽。
    pub fn from_index(i: i32) -> Page {
        usize::try_from(i).ok().and_then(|i| Page::ALL.get(i).copied()).unwrap_or(Page::Overview)
    }

    /// 佔位頁的說明文字(本筆只做外殼,畫面由 GUI CHG 依 `docs/ui/desktop/` 實作)。
    pub fn placeholder(self) -> String {
        format!("此畫面將於 GUI CHG 實作({})。設計稿:docs/ui/desktop/", self.code())
    }
}

/// 背景閘道的狀態(經通道送到 GUI)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayStatus {
    Starting,
    Running { addr: SocketAddrV4 },
    /// 監聽中但暫停服務(CHG-20261208-02):新的 `/v1`、`/mcp` 請求回 503。
    Paused { addr: SocketAddrV4 },
    /// 無法開始監聽(例如埠被占用);原因不含秘密。
    Failed(String),
    Stopping,
    Stopped,
}

/// 狀態列左側圓點的顏色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dot {
    Green,
    Amber,
    Red,
    Gray,
}

impl Dot {
    /// Slint 端的編號(0 綠、1 黃、2 紅、3 灰)。
    pub fn index(self) -> i32 {
        match self {
            Dot::Green => 0,
            Dot::Amber => 1,
            Dot::Red => 2,
            Dot::Gray => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusBar {
    pub dot: Dot,
    pub gateway: String,
    pub data_dir: String,
}

pub fn gateway_text(status: &GatewayStatus) -> (Dot, String) {
    match status {
        GatewayStatus::Starting => (Dot::Amber, "閘道啟動中".to_owned()),
        GatewayStatus::Running { addr } => (Dot::Green, format!("閘道執行中 {addr}")),
        GatewayStatus::Paused { addr } => (Dot::Amber, format!("閘道已暫停 {addr}")),
        GatewayStatus::Failed(reason) => (Dot::Red, format!("閘道未啟動:{reason}")),
        GatewayStatus::Stopping => (Dot::Amber, "閘道關閉中".to_owned()),
        GatewayStatus::Stopped => (Dot::Gray, "閘道已停止".to_owned()),
    }
}

pub fn status_bar(status: &GatewayStatus, data_dir: &Path) -> StatusBar {
    let (dot, gateway) = gateway_text(status);
    StatusBar { dot, gateway, data_dir: format!("資料目錄 {}", data_dir.display()) }
}

/// 系統匣選單(本筆三項:停用的標題、開啟主視窗、結束;D-7 的其他項目屬 GUI CHG)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenu {
    pub header: String,
    pub open_enabled: bool,
    /// 關閉中再按「結束」沒有意義,停用。
    pub quit_enabled: bool,
}

pub fn tray_menu(status: &GatewayStatus) -> TrayMenu {
    let (_, text) = gateway_text(status);
    let closing = matches!(status, GatewayStatus::Stopping | GatewayStatus::Stopped);
    TrayMenu { header: format!("Spillway · {text}"), open_enabled: !closing, quit_enabled: !closing }
}

/// 功能表「閘道」的兩個項目(CHG-20261208-02 T1)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GatewayMenu {
    /// 暫停中:項目顯示「恢復閘道」。
    pub paused: bool,
    pub pause_enabled: bool,
    /// 沒能啟動時也可按(例如占用埠號的程式已結束)。
    pub restart_enabled: bool,
}

pub fn gateway_menu(status: &GatewayStatus) -> GatewayMenu {
    let paused = matches!(status, GatewayStatus::Paused { .. });
    let pause_enabled = paused || matches!(status, GatewayStatus::Running { .. });
    GatewayMenu { paused, pause_enabled, restart_enabled: pause_enabled || matches!(status, GatewayStatus::Failed(_)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn pages_follow_mockup_order_and_roundtrip() {
        let titles: Vec<_> = Page::ALL.iter().map(|p| p.title()).collect();
        assert_eq!(titles, ["總覽", "成員", "Route 與群組", "MCP 設定", "帳本", "日誌", "設定"]);
        for p in Page::ALL {
            assert_eq!(Page::from_key(p.key()), Some(p));
            assert_eq!(Page::from_index(p.index() as i32), p);
            assert!(p.placeholder().contains(p.code()));
        }
        assert_eq!(Page::from_key("nope"), None);
        assert_eq!(Page::from_index(-1), Page::Overview);
        assert_eq!(Page::from_index(99), Page::Overview);
        assert_eq!(Page::Logs.code(), "D-8");
    }

    #[test]
    fn status_bar_texts() {
        let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8787);
        let s = status_bar(&GatewayStatus::Running { addr }, Path::new("C:/data"));
        assert_eq!((s.dot, s.gateway.as_str()), (Dot::Green, "閘道執行中 127.0.0.1:8787"));
        assert_eq!(s.data_dir, "資料目錄 C:/data");
        assert_eq!(gateway_text(&GatewayStatus::Failed("埠 8787 已被占用".into())).0, Dot::Red);
        assert_eq!(gateway_text(&GatewayStatus::Starting).0, Dot::Amber);
        assert_eq!(gateway_text(&GatewayStatus::Stopped).0, Dot::Gray);
    }

    #[test]
    fn paused_texts_and_gateway_menu() {
        let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8787);
        let paused = GatewayStatus::Paused { addr };
        assert_eq!(gateway_text(&paused), (Dot::Amber, "閘道已暫停 127.0.0.1:8787".to_owned()));
        let t = tray_menu(&paused);
        assert_eq!(t.header, "Spillway · 閘道已暫停 127.0.0.1:8787");
        assert!(t.open_enabled && t.quit_enabled);
        for (s, want) in [
            (paused, (true, true, true)),
            (GatewayStatus::Running { addr }, (false, true, true)),
            (GatewayStatus::Failed("x".into()), (false, false, true)),
            (GatewayStatus::Starting, (false, false, false)),
            (GatewayStatus::Stopping, (false, false, false)),
            (GatewayStatus::Stopped, (false, false, false)),
        ] {
            let m = gateway_menu(&s);
            assert_eq!((m.paused, m.pause_enabled, m.restart_enabled), want, "{s:?}");
        }
    }

    #[test]
    fn tray_items_disabled_while_closing() {
        let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8787);
        let m = tray_menu(&GatewayStatus::Running { addr });
        assert_eq!(m.header, "Spillway · 閘道執行中 127.0.0.1:8787");
        assert!(m.open_enabled && m.quit_enabled);
        let m = tray_menu(&GatewayStatus::Failed("x".into()));
        assert!(m.open_enabled && m.quit_enabled, "閘道沒起來仍可開視窗與結束");
        for s in [GatewayStatus::Stopping, GatewayStatus::Stopped] {
            let m = tray_menu(&s);
            assert!(!m.open_enabled && !m.quit_enabled, "{s:?}");
        }
    }
}
