//! iced PoC(CHG-20261201-02 T5):P1 表格、P2 拖曳、P4 繁中輸入。不接核心;T15 合併前刪除。
//! 畫面與狀態轉移在此(Elm 架構:`update` / `view`),系統匣與視窗行為在 `main.rs`,讓 `iced_test` 可直接驅動。
pub mod model;

use iced::widget::{button, column, container, mouse_area, row, scrollable, table, text, text_input};
use iced::{Element, Fill, Length};
use model::{Drop, Member, SlotBoard, SortKey, avg_7d, fixtures, sort_rows, table_rows};
use std::collections::HashMap;

pub const INPUT_ID: &str = "input";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Table,
    Drag,
    Input,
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
    TextChanged(String),
    Tick,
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
            kinds: f.members.iter().map(|m| (m.name.clone(), (m.kind.clone(), m.remaining))).collect(),
        }
    }
}

fn pct(r: Option<f64>) -> String {
    r.map_or("不回報".to_owned(), |r| format!("{:.0}%", r * 100.0))
}

impl PocApp {
    /// 畫面狀態轉移(系統匣與視窗訊息由 main.rs 先處理)。
    pub fn update(&mut self, message: Message) {
        match message {
            Message::Tab(t) => self.tab = t,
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
            }
            Message::TextChanged(t) => self.text = t,
            Message::Tick => self.ticks += 1,
            Message::TrayOpen | Message::TrayQuit | Message::CloseRequested(_) | Message::WindowKnown(_) => {}
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let tabs = row![
            tab_button("表格", Tab::Table, self.tab),
            tab_button("拖曳", Tab::Drag, self.tab),
            tab_button("輸入", Tab::Input, self.tab),
            text(format!("背景計數:{} 秒", self.ticks)),
        ]
        .spacing(8)
        .align_y(iced::Center);
        let body: Element<'_, Message> = match self.tab {
            Tab::Table => self.view_table(),
            Tab::Drag => self.view_drag(),
            Tab::Input => self.view_input(),
        };
        container(column![tabs, body].spacing(10)).padding(12).width(Fill).height(Fill).into()
    }

    fn view_table(&self) -> Element<'_, Message> {
        let (cur, asc) = self.sort;
        let header = |key: SortKey| {
            let arrow = if key == cur { if asc { " ▲" } else { " ▼" } } else { "" };
            button(text(format!("{}{}", key.title(), arrow))).on_press(Message::Sort(key)).padding([2, 6])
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
        let mut top = row![].spacing(8).align_y(iced::Center);
        if self.board.dirty {
            top = top.push(text("● 未儲存的變更").color(iced::Color::from_rgb8(200, 120, 0)));
        }
        top = top.push(button(text("儲存")).on_press(Message::Save));
        if let Some(item) = self.dragging {
            top = top.push(text(format!("拖曳中:{item:?}")));
        }
        col = col.push(top);

        // 「新 slot」區放最上方(與 Slint PoC 相同,捲動時仍看得到)
        let highlight = |on: bool| {
            move |theme: &iced::Theme| {
                let p = theme.extended_palette();
                container::Style::default().border(iced::Border {
                    color: if on { p.primary.strong.color } else { p.background.strong.color },
                    width: 1.0,
                    radius: 4.0.into(),
                })
            }
        };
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
                mouse_area(text(format!("Slot {} ≡", s + 1)).font(iced::Font { weight: iced::font::Weight::Bold, ..Default::default() }))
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

fn tab_button(title: &str, tab: Tab, current: Tab) -> iced::widget::Button<'_, Message> {
    let b = button(text(title)).on_press(Message::Tab(tab));
    if tab == current { b.style(button::primary) } else { b.style(button::secondary) }
}
