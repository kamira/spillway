//! iced PoC(CHG-20261201-02 T5):P1 表格、P2 拖曳、P4 繁中輸入;
//! P8 外殼依擁有者確認的 mockup(F8):功能表列(iced 沒有內建,自製下拉)、圖示工具列(內建 tooltip)、
//! 可摺疊側欄(只延伸滑鼠所指項目,iced::Animation)、InfoBar、分格狀態列。不接核心;T15 合併前刪除。
//! 畫面與狀態轉移在此(Elm 架構:`update` / `view`),系統匣與視窗行為在 `main.rs`,讓 `iced_test` 可直接驅動。
pub mod model;

use iced::time::Instant;
use iced::widget::{
    Space, button, column, container, mouse_area, row, scrollable, stack, table, text, text_input, tooltip,
};
use iced::{Animation, Background, Border, Color, Element, Fill, Font, Length, Shadow, Vector};
use model::{Drop, Member, SlotBoard, SortKey, avg_7d, fixtures, sort_rows, table_rows};
use std::collections::HashMap;

pub const INPUT_ID: &str = "input";
pub const ICONS: Font = Font::with_name("Segoe Fluent Icons");

/// Segoe Fluent Icons(Windows 11 內建)的字碼。
pub mod icon {
    pub const MENU: &str = "\u{E700}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const ADD_PERSON: &str = "\u{E8FA}";
    pub const SAVE: &str = "\u{E74E}";
    pub const UNDO: &str = "\u{E7A7}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const TABLE: &str = "\u{E80A}";
    pub const DRAG: &str = "\u{E8CB}";
    pub const KEYBOARD: &str = "\u{E765}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const INFO: &str = "\u{E946}";
    pub const CANCEL: &str = "\u{E711}";
    pub const CHECK: &str = "\u{E73E}";
}

const ACCENT: Color = Color::from_rgb8(0, 95, 184);
const LINE: Color = Color::from_rgb8(225, 225, 225);
const CHROME: Color = Color::from_rgb8(247, 247, 247);
const HOVER: Color = Color::from_rgb8(232, 232, 232);
const SELECTED: Color = Color::from_rgb8(229, 229, 229);
const INK: Color = Color::from_rgb8(27, 27, 27);
const MENU_H: f32 = 30.0;
const TOOL_H: f32 = 44.0;
const MENU_W: f32 = 78.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Table,
    Drag,
    Input,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Table, Tab::Drag, Tab::Input];
    pub fn label(self) -> &'static str {
        match self {
            Tab::Table => "表格",
            Tab::Drag => "拖曳",
            Tab::Input => "輸入",
        }
    }
    /// 側欄項目的元件 id(摺疊時沒有文字,測試以 id 選取)。
    pub fn nav_id(self) -> &'static str {
        match self {
            Tab::Table => "nav-table",
            Tab::Drag => "nav-drag",
            Tab::Input => "nav-input",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Tab::Table => icon::TABLE,
            Tab::Drag => icon::DRAG,
            Tab::Input => icon::KEYBOARD,
        }
    }
    fn title(self) -> &'static str {
        match self {
            Tab::Table => "成員額度表",
            Tab::Drag => "Slot 拖曳排序",
            Tab::Input => "繁中輸入",
        }
    }
    fn index(self) -> usize {
        match self {
            Tab::Table => 0,
            Tab::Drag => 1,
            Tab::Input => 2,
        }
    }
}

/// 拖曳中的物件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragItem {
    Member { slot: usize, idx: usize },
    Slot(usize),
}

#[derive(Debug, Clone)]
pub enum Message {
    Tab(Tab),
    Sort(SortKey),
    DragStart(DragItem),
    /// 放開滑鼠:`Some(slot)` 為某個 slot,`None` 為「新 slot」區。
    DropOn(Option<usize>),
    /// 在拖曳區其他地方放開:取消拖曳。
    DragCancel,
    Hover(Option<Option<usize>>),
    KeyMove { slot: usize, idx: usize, to: Drop },
    Save,
    Restore,
    Refresh,
    Export,
    CloseInfo,
    TextChanged(String),
    Tick,
    /// P8 功能表:開啟第 n 個選單;`None` 關閉。
    Menu(Option<usize>),
    ToggleSidebar,
    /// P8 側欄:滑鼠進入/離開某一項。
    NavHover(Tab, bool),
    /// 動畫影格(main.rs 在動畫進行中訂閱 window::frames)。
    Frame(Instant),
    Quit,
    // 以下只由 main.rs 使用
    TrayOpen,
    TrayQuit,
    CloseRequested(iced::window::Id),
    WindowKnown(Option<iced::window::Id>),
}

pub struct PocApp {
    pub tab: Tab,
    pub rows: Vec<Member>,
    pub sort: (SortKey, bool),
    pub board: SlotBoard,
    pub saved_json: Option<String>,
    pub text: String,
    pub ticks: u64,
    pub dragging: Option<DragItem>,
    pub hover: Option<Option<usize>>,
    pub info: Option<String>,
    pub collapsed: bool,
    pub open_menu: Option<usize>,
    pub quit_requested: bool,
    /// 目前延伸中的側欄項目(測試用)。
    pub nav_hover: Option<Tab>,
    nav_anim: HashMap<Tab, Animation<bool>>,
    now: Instant,
    kinds: HashMap<String, (String, Option<f64>)>,
}

impl Default for PocApp {
    fn default() -> Self {
        let f = fixtures();
        let mut rows = table_rows(&f, 200);
        sort_rows(&mut rows, SortKey::Name, true);
        PocApp {
            tab: Tab::Table,
            rows,
            sort: (SortKey::Name, true),
            board: SlotBoard::from_fixtures(&f),
            saved_json: None,
            text: "溢流閘 Spillway 額度 0%".to_owned(),
            ticks: 0,
            dragging: None,
            hover: None,
            info: None,
            collapsed: true,
            open_menu: None,
            quit_requested: false,
            nav_hover: None,
            nav_anim: Tab::ALL.into_iter().map(|t| (t, Animation::new(false).quick())).collect(),
            now: Instant::now(),
            kinds: f.members.iter().map(|m| (m.name.clone(), (m.kind.clone(), m.remaining))).collect(),
        }
    }
}

fn pct(r: Option<f64>) -> String {
    r.map_or("不回報".to_owned(), |r| format!("{:.0}%", r * 100.0))
}

fn glyph(g: &str) -> iced::widget::Text<'_> {
    text(g).font(ICONS).size(16)
}

fn ghost(theme: &iced::Theme, status: button::Status) -> button::Style {
    let _ = theme;
    button::Style {
        background: match status {
            button::Status::Hovered | button::Status::Pressed => Some(Background::Color(HOVER)),
            _ => None,
        },
        text_color: INK,
        border: Border { radius: 4.0.into(), ..Border::default() },
        ..button::Style::default()
    }
}

fn panel(color: Color) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border { color: LINE, width: 1.0, radius: 0.0.into() },
        ..container::Style::default()
    }
}

impl PocApp {
    /// 是否有側欄動畫進行中(main.rs 據此訂閱 window::frames)。
    pub fn animating(&self) -> bool {
        self.nav_anim.values().any(|a| a.is_animating(self.now))
    }

    /// 畫面狀態轉移(系統匣與視窗訊息由 main.rs 先處理)。
    pub fn update(&mut self, message: Message) {
        match message {
            Message::Tab(t) => {
                self.tab = t;
                self.open_menu = None;
            }
            Message::Sort(key) => {
                let asc = if self.sort.0 == key { !self.sort.1 } else { true };
                self.sort = (key, asc);
                sort_rows(&mut self.rows, key, asc);
            }
            Message::DragStart(item) => self.dragging = Some(item),
            Message::DropOn(target) => {
                if let Some(item) = self.dragging.take() {
                    let to = target.map_or(Drop::NewSlot, Drop::IntoSlot);
                    match (item, to) {
                        (DragItem::Member { slot, idx }, to) => {
                            self.board.move_member(slot, idx, to);
                        }
                        (DragItem::Slot(from), Drop::IntoSlot(t)) => {
                            self.board.move_slot(from, t);
                        }
                        _ => {}
                    }
                }
                self.hover = None;
            }
            Message::DragCancel => {
                self.dragging = None;
                self.hover = None;
            }
            Message::Hover(h) => self.hover = h,
            Message::KeyMove { slot, idx, to } => {
                self.board.move_member(slot, idx, to);
            }
            Message::Save => {
                self.saved_json = Some(self.board.to_order_json().to_string());
                self.board.dirty = false;
                self.info = Some("已儲存".to_owned());
            }
            Message::Restore => {
                self.board = SlotBoard::from_fixtures(&fixtures());
                self.info = Some("已還原為初始順序".to_owned());
            }
            Message::Refresh => {
                sort_rows(&mut self.rows, self.sort.0, self.sort.1);
                self.info = Some("已重新整理".to_owned());
                self.open_menu = None;
            }
            Message::Export => self.info = Some(format!("已匯出 {} 列(示意)", self.rows.len())),
            Message::CloseInfo => self.info = None,
            Message::TextChanged(t) => self.text = t,
            Message::Tick => self.ticks += 1,
            Message::Menu(m) => self.open_menu = m,
            Message::ToggleSidebar => {
                self.collapsed = !self.collapsed;
                self.open_menu = None;
            }
            Message::NavHover(tab, on) => {
                self.now = Instant::now();
                if let Some(a) = self.nav_anim.get_mut(&tab) {
                    a.go_mut(on, self.now);
                }
                self.nav_hover = if on { Some(tab) } else if self.nav_hover == Some(tab) { None } else { self.nav_hover };
            }
            Message::Frame(now) => self.now = now,
            Message::Quit => {
                self.quit_requested = true;
                self.open_menu = None;
            }
            Message::TrayOpen | Message::TrayQuit | Message::CloseRequested(_) | Message::WindowKnown(_) => {}
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let main = column![self.view_menubar(), self.view_toolbar(), self.view_body(), self.view_status()];
        let mut layers = stack![main].width(Fill).height(Fill);
        // 側欄層:蓋在內容上,延伸的項目才看得到(不推擠版面)
        layers = layers.push(container(self.view_nav()).padding(iced::Padding { top: MENU_H + TOOL_H + 6.0, left: 6.0, right: 0.0, bottom: 0.0 }));
        if let Some(i) = self.open_menu {
            // 點選單外面就關閉
            layers = layers.push(mouse_area(Space::new().width(Fill).height(Fill)).on_press(Message::Menu(None)));
            layers = layers.push(
                container(self.view_dropdown(i)).padding(iced::Padding { top: MENU_H, left: 6.0 + MENU_W * i as f32, right: 0.0, bottom: 0.0 }),
            );
        }
        layers.into()
    }

    /// XP 功能表列:iced 沒有內建,用按鈕列自製。
    fn view_menubar(&self) -> Element<'_, Message> {
        let titles = ["檔案(F)", "編輯(E)", "檢視(V)", "閘道(G)", "工具(T)", "說明(H)"];
        let mut r = row![].spacing(0).align_y(iced::Center);
        for (i, t) in titles.into_iter().enumerate() {
            let open = self.open_menu == Some(i);
            r = r.push(
                button(text(t).size(13))
                    .width(Length::Fixed(MENU_W))
                    .padding([4, 9])
                    .style(move |th, st| {
                        let mut s = ghost(th, st);
                        if open {
                            s.background = Some(Background::Color(SELECTED));
                        }
                        s
                    })
                    .on_press(Message::Menu(if open { None } else { Some(i) })),
            );
        }
        container(r).padding([0, 6]).height(Length::Fixed(MENU_H)).width(Fill).align_y(iced::Center).style(|_| container::Style {
            background: Some(Background::Color(CHROME)),
            ..container::Style::default()
        })
        .into()
    }

    fn view_dropdown(&self, i: usize) -> Element<'_, Message> {
        let item = |label: String, key: &'static str, check: bool, msg: Option<Message>| -> Element<'_, Message> {
            let content = row![
                container(if check { glyph(icon::CHECK).size(12) } else { text("") }).width(Length::Fixed(20.0)),
                text(label).size(13).width(Fill),
                text(key).size(12).color(Color::from_rgb8(92, 92, 92)),
            ]
            .spacing(6)
            .align_y(iced::Center);
            let mut b = button(content).width(Fill).padding([6, 8]).style(ghost);
            if let Some(m) = msg {
                b = b.on_press(m);
            }
            b.into()
        };
        let sep = || -> Element<'_, Message> { container(Space::new().height(1)).width(Fill).padding([4, 6]).style(panel(LINE)).height(Length::Fixed(9.0)).into() };
        let items: Vec<Element<'_, Message>> = match i {
            0 => vec![
                item("匯入設定…".into(), "Ctrl+O", false, Some(Message::Menu(None))),
                item("匯出設定…".into(), "Ctrl+S", false, Some(Message::Menu(None))),
                sep(),
                item("結束(X)".into(), "Ctrl+Q", false, Some(Message::Quit)),
            ],
            1 => vec![
                item("復原".into(), "Ctrl+Z", false, Some(Message::Menu(None))),
                item("重做".into(), "Ctrl+Y", false, None),
                sep(),
                item("尋找…".into(), "Ctrl+F", false, Some(Message::Menu(None))),
            ],
            2 => {
                let mut v: Vec<Element<'_, Message>> = Tab::ALL
                    .into_iter()
                    .map(|t| item(format!("前往 › {}", t.label()), ["Ctrl+1", "Ctrl+2", "Ctrl+3"][t.index()], false, Some(Message::Tab(t))))
                    .collect();
                v.push(sep());
                v.push(item("摺疊側欄".into(), "Ctrl+B", self.collapsed, Some(Message::ToggleSidebar)));
                v.push(item("重新整理".into(), "F5", false, Some(Message::Refresh)));
                v
            }
            3 => vec![
                item("● 執行中 · 127.0.0.1:8787".into(), "", false, None),
                item("暫停閘道".into(), "", false, Some(Message::Menu(None))),
                item("清除所有冷卻".into(), "", false, Some(Message::Menu(None))),
            ],
            4 => vec![item("首次設定精靈…".into(), "", false, Some(Message::Menu(None))), item("測試呼叫…".into(), "", false, Some(Message::Menu(None)))],
            _ => vec![item("使用說明".into(), "F1", false, Some(Message::Menu(None))), item("關於 Spillway".into(), "", false, Some(Message::Menu(None)))],
        };
        container(iced::widget::Column::with_children(items).width(Length::Fixed(250.0)))
            .padding(4)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::WHITE)),
                border: Border { color: LINE, width: 1.0, radius: 4.0.into() },
                shadow: Shadow { color: Color::from_rgba8(0, 0, 0, 0.14), offset: Vector::new(0.0, 4.0), blur_radius: 12.0 },
                ..container::Style::default()
            })
            .into()
    }

    /// XP 工具列:常用動作只放圖示(內建 tooltip 顯示提示),其餘圖示加文字。
    fn view_toolbar(&self) -> Element<'_, Message> {
        let icon_btn = |g: &'static str, id: &'static str, tip: &'static str, msg: Message| -> Element<'_, Message> {
            tooltip(
                container(button(glyph(g)).padding([7, 10]).style(ghost).on_press(msg)).id(id),
                container(text(tip).size(12)).padding([5, 9]).style(|_| container::Style {
                    background: Some(Background::Color(Color::WHITE)),
                    border: Border { color: LINE, width: 1.0, radius: 4.0.into() },
                    ..container::Style::default()
                }),
                tooltip::Position::Bottom,
            )
            .into()
        };
        let text_btn = |g: &'static str, label: &'static str, msg: Message| -> Element<'_, Message> {
            button(row![glyph(g), text(label).size(13)].spacing(6).align_y(iced::Center)).padding([7, 10]).style(ghost).on_press(msg).into()
        };
        let mut r = row![
            icon_btn(icon::REFRESH, "tool-refresh", "重新整理(F5)", Message::Refresh),
            icon_btn(icon::ADD_PERSON, "tool-add", "新增成員(Ctrl+N)", Message::Menu(None)),
            container(container(Space::new().width(1).height(22)).style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgb8(209, 209, 209))),
                ..container::Style::default()
            }))
            .padding([0, 6]),
        ]
        .spacing(2)
        .align_y(iced::Center);
        match self.tab {
            Tab::Table => r = r.push(text_btn(icon::DOWNLOAD, "匯出 CSV", Message::Export)),
            Tab::Drag => {
                r = r.push(text_btn(icon::SAVE, "儲存", Message::Save));
                r = r.push(text_btn(icon::UNDO, "還原", Message::Restore));
            }
            Tab::Input => {}
        }
        container(r).padding([4, 6]).height(Length::Fixed(TOOL_H)).width(Fill).align_y(iced::Center).style(panel(CHROME)).into()
    }

    /// Win11 側欄(浮在內容上的一層):摺疊時只有圖示;滑鼠移上去只有該項以動畫向右延伸顯示名稱。
    fn view_nav(&self) -> Element<'_, Message> {
        let mut col = column![
            container(button(glyph(icon::MENU)).padding([8, 10]).style(ghost).on_press(Message::ToggleSidebar)).id("nav-toggle")
        ]
        .spacing(2);
        for tab in Tab::ALL {
            let selected = self.tab == tab;
            let full = 38.0 + 15.0 * tab.label().chars().count() as f32 + 22.0;
            let (w, t) = if self.collapsed {
                let t = self.nav_anim[&tab].interpolate(0.0f32, 1.0f32, self.now);
                (38.0 + (full - 38.0) * t, t)
            } else {
                (186.0, 1.0)
            };
            let mut content = row![container(glyph(tab.icon())).width(Length::Fixed(28.0)).padding([0, 0])].align_y(iced::Center);
            if t > 0.01 {
                content = content.push(text(tab.label()).size(14).color(Color { a: t, ..INK }));
            }
            let extended = self.collapsed && t > 0.01;
            let bar = container(Space::new().width(3).height(16)).style(move |_| container::Style {
                background: Some(Background::Color(if selected { ACCENT } else { Color::TRANSPARENT })),
                border: Border { radius: 2.0.into(), ..Border::default() },
                ..container::Style::default()
            });
            let pill = container(row![bar, container(content).padding([0, 8])].align_y(iced::Center))
                .id(tab.nav_id())
                .width(Length::Fixed(w))
                .height(Length::Fixed(38.0))
                .align_y(iced::Center)
                .clip(true)
                .style(move |_| container::Style {
                    background: Some(Background::Color(if selected {
                        SELECTED
                    } else if extended {
                        HOVER
                    } else {
                        Color::TRANSPARENT
                    })),
                    border: Border { radius: 4.0.into(), ..Border::default() },
                    shadow: if extended {
                        Shadow { color: Color::from_rgba8(0, 0, 0, 0.16), offset: Vector::new(0.0, 2.0), blur_radius: 10.0 }
                    } else {
                        Shadow::default()
                    },
                    ..container::Style::default()
                });
            col = col.push(
                mouse_area(pill).on_press(Message::Tab(tab)).on_enter(Message::NavHover(tab, true)).on_exit(Message::NavHover(tab, false)),
            );
        }
        col.into()
    }

    fn view_body(&self) -> Element<'_, Message> {
        let nav_bg = container(Space::new()).width(Length::Fixed(if self.collapsed { 50.0 } else { 200.0 })).height(Fill).style(panel(CHROME));
        let mut main = column![text(self.tab.title()).size(20)].spacing(10);
        if self.tab == Tab::Drag && self.board.dirty {
            main = main.push(
                container(row![glyph(icon::WARNING).color(Color::from_rgb8(157, 93, 0)), text("● 未儲存的變更").color(Color::from_rgb8(94, 59, 0))].spacing(8))
                    .padding(8)
                    .width(Fill)
                    .style(|_| container::Style {
                        background: Some(Background::Color(Color::from_rgb8(255, 244, 206))),
                        border: Border { color: LINE, width: 1.0, radius: 4.0.into() },
                        ..container::Style::default()
                    }),
            );
        }
        if let Some(msg) = &self.info {
            main = main.push(
                container(
                    row![
                        glyph(icon::INFO).color(ACCENT),
                        text(msg.as_str()).width(Fill),
                        container(button(glyph(icon::CANCEL).size(12)).padding([4, 8]).style(ghost).on_press(Message::CloseInfo)).id("close-info"),
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                )
                .padding([4, 8])
                .width(Fill)
                .style(|_| container::Style {
                    background: Some(Background::Color(Color::from_rgb8(222, 236, 249))),
                    border: Border { color: LINE, width: 1.0, radius: 4.0.into() },
                    ..container::Style::default()
                }),
            );
        }
        let body: Element<'_, Message> = match self.tab {
            Tab::Table => self.view_table(),
            Tab::Drag => self.view_drag(),
            Tab::Input => self.view_input(),
        };
        main = main.push(body);
        row![nav_bg, container(main).padding([14, 20]).width(Fill).height(Fill)].height(Fill).into()
    }

    /// XP 分格狀態列。
    fn view_status(&self) -> Element<'_, Message> {
        let sep = || container(Space::new().width(1).height(16)).style(panel(Color::from_rgb8(209, 209, 209)));
        container(
            row![
                text("●").color(Color::from_rgb8(16, 124, 16)),
                text("閘道執行中 127.0.0.1:8787").size(13),
                sep(),
                text("MCP 連線 2").size(13),
                sep(),
                text(format!("背景計數:{} 秒", self.ticks)).size(13),
                sep(),
                text(r"資料目錄 %LOCALAPPDATA%\spillway\spillway").size(13),
            ]
            .spacing(10)
            .align_y(iced::Center),
        )
        .padding([3, 12])
        .width(Fill)
        .style(panel(CHROME))
        .into()
    }

    fn view_table(&self) -> Element<'_, Message> {
        let (cur, asc) = self.sort;
        let header = |key: SortKey| {
            let arrow = if key == cur { if asc { " ▲" } else { " ▼" } } else { "" };
            button(text(format!("{}{}", key.title(), arrow)).size(13))
                .on_press(Message::Sort(key))
                .padding([3, 8])
                .style(|th, st| {
                    let mut s = ghost(th, st);
                    if s.background.is_none() {
                        s.background = Some(Background::Color(CHROME));
                    }
                    s
                })
        };
        let columns = [
            table::column(header(SortKey::Name), |m: &Member| text(m.name.clone())).width(Length::Fixed(180.0)),
            table::column(header(SortKey::Kind), |m: &Member| text(m.kind.clone())),
            table::column(header(SortKey::Remaining), |m: &Member| text(pct(m.remaining))),
            table::column(header(SortKey::EstDays), |m: &Member| {
                text(m.est_days.map_or("—".to_owned(), |d| format!("約{d}天")))
            }),
            table::column(header(SortKey::Avg7d), |m: &Member| {
                let unit = if m.trend_unit == "usd" { "$" } else { "次" };
                text(format!("{unit}{:.1}", avg_7d(m)))
            }),
            table::column(header(SortKey::Req24h), |m: &Member| text(m.req_24h.to_string())),
            table::column(header(SortKey::Status), |m: &Member| text(m.status.clone())),
        ];
        scrollable(table(columns, self.rows.iter()).padding_x(8).padding_y(2)).height(Fill).into()
    }

    fn view_drag(&self) -> Element<'_, Message> {
        let mut col = column![].spacing(6);
        if let Some(item) = self.dragging {
            col = col.push(text(format!("拖曳中:{item:?}")));
        }
        let highlight = |on: bool| {
            move |theme: &iced::Theme| {
                let p = theme.extended_palette();
                container::Style::default().border(Border {
                    color: if on { p.primary.strong.color } else { p.background.strong.color },
                    width: 1.0,
                    radius: 4.0.into(),
                })
            }
        };
        // 「新 slot」區放最上方(與 mockup 相同)
        col = col.push(
            mouse_area(
                container(text("拖到這裡建立新 slot"))
                    .padding(12)
                    .width(Fill)
                    .style(highlight(self.dragging.is_some() && self.hover == Some(None))),
            )
            .on_release(Message::DropOn(None))
            .on_enter(Message::Hover(Some(None))),
        );

        let n = self.board.slots.len();
        for (s, members) in self.board.slots.iter().enumerate() {
            let mut inner = column![
                mouse_area(text(format!("Slot {} ≡", s + 1)).font(Font { weight: iced::font::Weight::Bold, ..Default::default() }))
                    .on_press(Message::DragStart(DragItem::Slot(s)))
            ]
            .spacing(4);
            for (i, name) in members.iter().enumerate() {
                let (kind, rem) = self.kinds.get(name).cloned().unwrap_or_default();
                let card = mouse_area(container(text(format!("{name}  [{kind}]  {}", pct(rem)))).width(Length::Fixed(320.0)))
                    .on_press(Message::DragStart(DragItem::Member { slot: s, idx: i }));
                let mut r = row![card].spacing(6).align_y(iced::Center);
                if s > 0 {
                    r = r.push(button(text("上移")).on_press(Message::KeyMove { slot: s, idx: i, to: Drop::IntoSlot(s - 1) }));
                }
                let down = if s + 1 < n { Drop::IntoSlot(s + 1) } else { Drop::NewSlot };
                r = r.push(button(text("下移")).on_press(Message::KeyMove { slot: s, idx: i, to: down }));
                inner = inner.push(r);
            }
            col = col.push(
                mouse_area(
                    container(inner)
                        .padding(6)
                        .width(Fill)
                        .style(highlight(self.dragging.is_some() && self.hover == Some(Some(s)))),
                )
                .on_release(Message::DropOn(Some(s)))
                .on_enter(Message::Hover(Some(Some(s)))),
            );
        }
        if let Some(json) = &self.saved_json {
            col = col.push(text(format!("已儲存(spec 9.3):{json}")));
        }
        mouse_area(scrollable(col).height(Fill)).on_release(Message::DragCancel).into()
    }

    fn view_input(&self) -> Element<'_, Message> {
        column![
            text("輸入框"),
            text_input("", &self.text).id(INPUT_ID).on_input(Message::TextChanged).width(Length::Fixed(360.0)),
            text(format!("目前內容:{}", self.text)),
        ]
        .spacing(6)
        .into()
    }
}
