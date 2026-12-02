//! egui PoC 畫面(CHG-20261201-02 T3):P1 表格、P2 拖曳、P4 繁中輸入;
//! P8 外殼依擁有者確認的 mockup(F8):功能表列、圖示工具列、可摺疊側欄(只延伸滑鼠所指項目)、InfoBar、分格狀態列。
//! 畫面只依賴 `egui::Ui`,系統匣與視窗行為在 `main.rs`,讓無頭測試(egui_kittest)可直接驅動。

use crate::model::{Drop, Member, SlotBoard, SortKey, avg_7d, fixtures, sort_rows, table_rows};
use egui::{Color32, CornerRadius, Role, Stroke, WidgetInfo};
use egui_extras::{Column, TableBuilder};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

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
    pub const SETTINGS: &str = "\u{E713}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const INFO: &str = "\u{E946}";
    pub const CANCEL: &str = "\u{E711}";
}

const ACCENT: Color32 = Color32::from_rgb(0, 95, 184);
const LINE: Color32 = Color32::from_rgb(225, 225, 225);
const CHROME: Color32 = Color32::from_rgb(247, 247, 247);
const HOVER: Color32 = Color32::from_rgb(232, 232, 232);
const SELECTED: Color32 = Color32::from_rgb(229, 229, 229);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}

/// 拖曳中的物件(單一 payload 型別,drop zone 才能同時接受成員與整列 slot)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragItem {
    Member { slot: usize, idx: usize },
    Slot(usize),
}

pub struct PocApp {
    pub tab: Tab,
    pub rows: Vec<Member>,
    pub sort: (SortKey, bool),
    pub board: SlotBoard,
    pub saved_json: Option<String>,
    pub text: String,
    /// 背景執行緒每秒加一(P3:隱藏期間事件迴圈是否仍處理背景更新)。
    pub ticks: Arc<AtomicU64>,
    /// P8 訊息列(InfoBar):(是否為警告, 內容);使用者可關閉。
    pub info: Option<(bool, String)>,
    /// P8 側欄摺疊。
    pub collapsed: bool,
    /// P8 摺疊時滑鼠所指、正在延伸的項目(測試用)。
    pub nav_hover: Option<Tab>,
    /// 功能表「結束」;由 main.rs 處理。
    pub quit_requested: bool,
    kinds: std::collections::HashMap<String, (String, Option<f64>)>,
}

/// 給只有圖示的按鈕一個無障礙名稱(否則名稱會是圖示字元)。
fn named(resp: egui::Response, name: &str) -> egui::Response {
    let name = name.to_owned();
    resp.widget_info(move || WidgetInfo::labeled(Role::Button, true, &name));
    resp
}

impl PocApp {
    pub fn new(ticks: Arc<AtomicU64>) -> Self {
        let f = fixtures();
        let mut rows = table_rows(&f, 200);
        sort_rows(&mut rows, SortKey::Name, true);
        let kinds = f.members.iter().map(|m| (m.name.clone(), (m.kind.clone(), m.remaining))).collect();
        PocApp {
            tab: Tab::Table,
            rows,
            sort: (SortKey::Name, true),
            board: SlotBoard::from_fixtures(&f),
            saved_json: None,
            text: "溢流閘 Spillway 額度 0%".to_owned(),
            ticks,
            info: None,
            collapsed: true,
            nav_hover: None,
            quit_requested: false,
            kinds,
        }
    }

    pub fn set_sort(&mut self, key: SortKey) {
        let asc = if self.sort.0 == key { !self.sort.1 } else { true };
        self.sort = (key, asc);
        sort_rows(&mut self.rows, key, asc);
    }

    fn refresh(&mut self) {
        sort_rows(&mut self.rows, self.sort.0, self.sort.1);
        self.info = Some((false, "已重新整理".to_owned()));
    }

    fn save(&mut self) {
        self.saved_json = Some(self.board.to_order_json().to_string());
        self.board.dirty = false;
        self.info = Some((false, "已儲存".to_owned()));
    }

    fn restore(&mut self) {
        self.board = SlotBoard::from_fixtures(&fixtures());
        self.info = Some((false, "已還原為初始順序".to_owned()));
    }

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("menubar").frame(egui::Frame::new().fill(CHROME).inner_margin(egui::Margin::symmetric(6, 2))).show(ui, |ui| {
            self.draw_menubar(ui);
        });
        egui::Panel::top("toolbar")
            .frame(egui::Frame::new().fill(CHROME).inner_margin(egui::Margin::symmetric(6, 4)).stroke(Stroke::new(1.0, LINE)))
            .show(ui, |ui| self.draw_toolbar(ui));
        egui::Panel::bottom("status").frame(egui::Frame::new().fill(CHROME).inner_margin(egui::Margin::symmetric(4, 3)).stroke(Stroke::new(1.0, LINE))).show(ui, |ui| {
            self.draw_status(ui);
        });
        let w = if self.collapsed { 50.0 } else { 200.0 };
        egui::Panel::left("nav").exact_size(w).resizable(false).frame(egui::Frame::new().fill(CHROME).inner_margin(6).stroke(Stroke::new(1.0, LINE))).show(ui, |ui| {
            self.draw_nav(ui);
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::WHITE).inner_margin(egui::Margin::symmetric(20, 14))).show(ui, |ui| {
            ui.heading(self.tab.title());
            ui.add_space(6.0);
            self.draw_infobar(ui);
            match self.tab {
                Tab::Table => self.draw_table(ui),
                Tab::Drag => self.draw_drag(ui),
                Tab::Input => self.draw_input(ui),
            }
        });
    }

    /// XP 功能表列:真的下拉選單,含快捷鍵文字、勾選項與子選單。
    fn draw_menubar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("檔案(F)", |ui| {
                let _ = ui.add(egui::Button::new("匯入設定…").shortcut_text("Ctrl+O"));
                let _ = ui.add(egui::Button::new("匯出設定…").shortcut_text("Ctrl+S"));
                ui.separator();
                if ui.add(egui::Button::new("結束(X)").shortcut_text("Ctrl+Q")).clicked() {
                    self.quit_requested = true;
                }
            });
            ui.menu_button("編輯(E)", |ui| {
                let _ = ui.add(egui::Button::new("復原").shortcut_text("Ctrl+Z"));
                let _ = ui.add_enabled(false, egui::Button::new("重做").shortcut_text("Ctrl+Y"));
                ui.separator();
                let _ = ui.add(egui::Button::new("尋找…").shortcut_text("Ctrl+F"));
            });
            ui.menu_button("檢視(V)", |ui| {
                ui.menu_button("前往", |ui| {
                    for (i, tab) in Tab::ALL.into_iter().enumerate() {
                        if ui.add(egui::Button::new(tab.label()).shortcut_text(format!("Ctrl+{}", i + 1))).clicked() {
                            self.tab = tab;
                        }
                    }
                });
                ui.separator();
                ui.checkbox(&mut self.collapsed, "摺疊側欄");
                ui.separator();
                if ui.add(egui::Button::new("重新整理").shortcut_text("F5")).clicked() {
                    self.refresh();
                }
            });
            ui.menu_button("閘道(G)", |ui| {
                ui.label(egui::RichText::new("● 執行中 · 127.0.0.1:8787").color(Color32::from_rgb(16, 124, 16)));
                let _ = ui.button("暫停閘道");
                let _ = ui.button("清除所有冷卻");
            });
            ui.menu_button("工具(T)", |ui| {
                let _ = ui.button("首次設定精靈…");
                let _ = ui.button("測試呼叫…");
            });
            ui.menu_button("說明(H)", |ui| {
                let _ = ui.add(egui::Button::new("使用說明").shortcut_text("F1"));
                let _ = ui.button("關於 Spillway");
            });
        });
    }

    /// XP 工具列:常用動作只放圖示(滑鼠移上去顯示提示),其餘圖示加文字。
    fn draw_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let icon_btn = |ui: &mut egui::Ui, glyph: &str, name: &str, tip: &str| {
                let r = ui.add(egui::Button::new(egui::RichText::new(glyph).size(16.0)).frame(false).min_size(egui::vec2(36.0, 32.0)));
                named(r, name).on_hover_text(tip)
            };
            if icon_btn(ui, icon::REFRESH, "重新整理", "重新整理(F5)").clicked() {
                self.refresh();
            }
            let _ = icon_btn(ui, icon::ADD_PERSON, "新增成員", "新增成員(Ctrl+N)");
            ui.separator();
            let text_btn = |ui: &mut egui::Ui, glyph: &str, text: &str| {
                named(ui.add(egui::Button::new(format!("{glyph}  {text}")).frame(false).min_size(egui::vec2(0.0, 32.0))), text)
            };
            match self.tab {
                Tab::Table => {
                    if text_btn(ui, icon::DOWNLOAD, "匯出 CSV").clicked() {
                        self.info = Some((false, format!("已匯出 {} 列(示意)", self.rows.len())));
                    }
                }
                Tab::Drag => {
                    if text_btn(ui, icon::SAVE, "儲存").clicked() {
                        self.save();
                    }
                    if text_btn(ui, icon::UNDO, "還原").clicked() {
                        self.restore();
                    }
                }
                Tab::Input => {}
            }
        });
    }

    /// Win11 側欄:☰ 摺疊/展開;摺疊時滑鼠移到某一項,只有該項以動畫向右延伸顯示名稱(覆蓋內容)。
    fn draw_nav(&mut self, ui: &mut egui::Ui) {
        // 選取項:灰底 + 藍色指示條(mockup),不用 egui 預設的藍底
        ui.visuals_mut().selection.bg_fill = SELECTED;
        ui.visuals_mut().selection.stroke.color = Color32::from_rgb(27, 27, 27);
        let toggle = ui.add(egui::Button::new(egui::RichText::new(icon::MENU).size(16.0)).frame(false).min_size(egui::vec2(36.0, 36.0)));
        if named(toggle, if self.collapsed { "展開側欄" } else { "摺疊側欄" }).clicked() {
            self.collapsed = !self.collapsed;
        }
        ui.add_space(4.0);
        let ctx = ui.ctx().clone();
        let pointer = ctx.pointer_hover_pos();
        let mut hovering = None;
        for tab in Tab::ALL {
            let selected = self.tab == tab;
            let text = if self.collapsed { tab.icon().to_owned() } else { format!("{}    {}", tab.icon(), tab.label()) };
            let item = egui::Button::selectable(selected, text).min_size(egui::vec2(if self.collapsed { 38.0 } else { 186.0 }, 38.0));
            let resp = named(ui.add(item), tab.label());
            if selected {
                // 選取指示條(Win11)
                let r = resp.rect;
                ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(r.left(), r.center().y - 8.0), egui::vec2(3.0, 16.0)), 2, ACCENT);
            }
            let mut clicked = resp.clicked();
            if self.collapsed {
                let id = egui::Id::unique(("nav-extend", tab.label()));
                let label = ui.painter().layout_no_wrap(tab.label().to_owned(), egui::FontId::proportional(14.0), Color32::BLACK);
                let full = egui::Rect::from_min_size(resp.rect.min, egui::vec2(38.0 + label.size().x + 22.0, 38.0));
                let inside = pointer.is_some_and(|p| full.contains(p));
                let t = ctx.animate_bool_with_time(id, resp.hovered() || inside, 0.18);
                if t > 0.0 {
                    hovering = Some(tab);
                    let w = 38.0 + (full.width() - 38.0) * t;
                    let rect = egui::Rect::from_min_size(resp.rect.min, egui::vec2(w, 38.0));
                    egui::Area::new(id.with("area")).order(egui::Order::Foreground).fixed_pos(rect.min).interactable(false).show(&ctx, |ui| {
                        let painter = ui.painter();
                        painter.add(egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(40) }.as_shape(rect, CornerRadius::same(4)));
                        painter.rect_filled(rect, 4, if selected { SELECTED } else { HOVER });
                        if selected {
                            painter.rect_filled(egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 8.0), egui::vec2(3.0, 16.0)), 2, ACCENT);
                        }
                        let clip = painter.with_clip_rect(rect);
                        clip.text(egui::pos2(rect.left() + 11.0, rect.center().y), egui::Align2::LEFT_CENTER, tab.icon(), egui::FontId::proportional(16.0), Color32::from_rgb(27, 27, 27));
                        clip.text(egui::pos2(rect.left() + 38.0, rect.center().y), egui::Align2::LEFT_CENTER, tab.label(), egui::FontId::proportional(14.0), Color32::from_rgb(27, 27, 27).gamma_multiply(t));
                    });
                    if inside && ctx.input(|i| i.pointer.primary_clicked()) {
                        clicked = true;
                    }
                }
            }
            if clicked {
                self.tab = tab;
            }
        }
        self.nav_hover = hovering;
    }

    /// P8 訊息列(InfoBar):未儲存的變更為警告(不可關閉);其他訊息為資訊(可關閉)。
    fn draw_infobar(&mut self, ui: &mut egui::Ui) {
        let warn = Color32::from_rgb(255, 244, 206);
        let note = Color32::from_rgb(222, 236, 249);
        if self.tab == Tab::Drag && self.board.dirty {
            egui::Frame::new().fill(warn).stroke(Stroke::new(1.0, LINE)).inner_margin(8.0).corner_radius(4.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.colored_label(Color32::from_rgb(157, 93, 0), icon::WARNING);
                    ui.colored_label(Color32::from_rgb(94, 59, 0), "● 未儲存的變更");
                });
            });
            ui.add_space(6.0);
        }
        let mut close = false;
        if let Some((is_warn, msg)) = &self.info {
            egui::Frame::new().fill(if *is_warn { warn } else { note }).stroke(Stroke::new(1.0, LINE)).inner_margin(8.0).corner_radius(4.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.colored_label(ACCENT, icon::INFO);
                    ui.label(msg);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = named(ui.add(egui::Button::new(icon::CANCEL).frame(false)), "關閉訊息").clicked();
                    });
                });
            });
            ui.add_space(6.0);
        }
        if close {
            self.info = None;
        }
    }

    /// XP 分格狀態列。
    fn draw_status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.colored_label(Color32::from_rgb(16, 124, 16), "●");
            ui.label("閘道執行中 127.0.0.1:8787");
            ui.separator();
            ui.label("MCP 連線 2");
            ui.separator();
            ui.label(format!("背景計數:{} 秒", self.ticks.load(Ordering::Relaxed)));
            ui.separator();
            ui.label(r"資料目錄 %LOCALAPPDATA%\spillway\spillway");
        });
    }

    fn draw_table(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        let (cur, asc) = self.sort;
        TableBuilder::new(ui)
            .striped(true)
            .column(Column::initial(180.0).resizable(true))
            .columns(Column::auto().at_least(70.0), 6)
            .header(24.0, |mut header| {
                for key in SortKey::ALL {
                    header.col(|ui| {
                        let arrow = if key == cur { if asc { " ▲" } else { " ▼" } } else { "" };
                        if ui.button(format!("{}{}", key.title(), arrow)).clicked() {
                            clicked = Some(key);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, self.rows.len(), |mut row| {
                    let m = &self.rows[row.index()];
                    row.col(|ui| {
                        ui.label(&m.name);
                    });
                    row.col(|ui| {
                        ui.label(&m.kind);
                    });
                    row.col(|ui| {
                        ui.label(m.remaining.map_or("不回報".to_owned(), |r| format!("{:.0}%", r * 100.0)));
                    });
                    row.col(|ui| {
                        ui.label(m.est_days.map_or("—".to_owned(), |d| format!("約{d}天")));
                    });
                    row.col(|ui| {
                        let unit = if m.trend_unit == "usd" { "$" } else { "次" };
                        ui.label(format!("{unit}{:.1}", avg_7d(m)));
                    });
                    row.col(|ui| {
                        ui.label(m.req_24h.to_string());
                    });
                    row.col(|ui| {
                        ui.label(&m.status);
                    });
                });
            });
        if let Some(key) = clicked {
            self.set_sort(key);
        }
    }

    fn draw_drag(&mut self, ui: &mut egui::Ui) {
        let mut action: Option<(DragItem, Drop)> = None;
        let mut key_move: Option<(usize, usize, Drop)> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            // 「新 slot」區放最上方(與 mockup 相同)
            let (_, dropped) = ui.dnd_drop_zone::<DragItem, _>(egui::Frame::group(ui.style()), |ui| {
                ui.set_min_width(420.0);
                ui.label("拖到這裡建立新 slot");
            });
            if let Some(item) = dropped {
                action = Some((*item, Drop::NewSlot));
            }
            let n = self.board.slots.len();
            for s in 0..n {
                let frame = egui::Frame::group(ui.style());
                let (_, dropped) = ui.dnd_drop_zone::<DragItem, _>(frame, |ui| {
                    ui.set_min_width(420.0);
                    ui.dnd_drag_source(egui::Id::unique(("slot", s)), DragItem::Slot(s), |ui| {
                        ui.strong(format!("Slot {} ≡", s + 1));
                    });
                    for (i, name) in self.board.slots[s].iter().enumerate() {
                        let (kind, remaining) = self.kinds.get(name).cloned().unwrap_or_default();
                        ui.horizontal(|ui| {
                            ui.dnd_drag_source(egui::Id::unique(("member", name)), DragItem::Member { slot: s, idx: i }, |ui| {
                                // 10.1.4:卡片顯示類型標籤與剩餘額度
                                ui.label(format!(
                                    "{name}  [{kind}]  {}",
                                    remaining.map_or("不回報".to_owned(), |r| format!("{:.0}%", r * 100.0))
                                ));
                            });
                            // 鍵盤替代操作(C4):移到上一個或下一個 slot
                            if s > 0 && ui.small_button("上移").clicked() {
                                key_move = Some((s, i, Drop::IntoSlot(s - 1)));
                            }
                            if ui.small_button("下移").clicked() {
                                key_move = Some((s, i, if s + 1 < n { Drop::IntoSlot(s + 1) } else { Drop::NewSlot }));
                            }
                        });
                    }
                });
                if let Some(item) = dropped {
                    action = Some((*item, Drop::IntoSlot(s)));
                }
            }
        });
        match action {
            Some((DragItem::Member { slot, idx }, to)) => {
                self.board.move_member(slot, idx, to);
            }
            Some((DragItem::Slot(from), Drop::IntoSlot(to))) => {
                self.board.move_slot(from, to);
            }
            _ => {}
        }
        if let Some((s, i, to)) = key_move {
            self.board.move_member(s, i, to);
        }
        if let Some(json) = &self.saved_json {
            ui.separator();
            ui.label("已儲存(spec 9.3):");
            ui.monospace(json);
        }
    }

    fn draw_input(&mut self, ui: &mut egui::Ui) {
        let label = ui.label("輸入框");
        ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(360.0)).labelled_by(label.id);
        ui.label(format!("目前內容:{}", self.text));
    }
}

/// 載入系統繁中字型(決策 16:Microsoft JhengHei UI 優先,找不到時依序後退)與 Segoe Fluent Icons(圖示,最低優先)。
/// 回傳採用的繁中字型檔路徑。
pub fn install_cjk_font(ctx: &egui::Context) -> Option<&'static str> {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    let families = |priority: FontPriority| {
        [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
            .into_iter()
            .map(move |family| InsertFontFamily { family, priority })
            .collect::<Vec<_>>()
    };
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\SegoeIcons.ttf") {
        ctx.add_font(FontInsert::new("icons", egui::FontData::from_owned(bytes), families(FontPriority::Lowest)));
    }
    // (路徑, ttc 內的 face index):msjh.ttc 的 index 1 為 Microsoft JhengHei UI
    const CANDIDATES: [(&str, u32); 3] =
        [(r"C:\Windows\Fonts\msjh.ttc", 1), (r"C:\Windows\Fonts\msjh.ttc", 0), (r"C:\Windows\Fonts\msyh.ttc", 1)];
    for (path, index) in CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            let mut data = egui::FontData::from_owned(bytes);
            data.index = index;
            ctx.add_font(FontInsert::new("cjk", data, families(FontPriority::Highest)));
            return Some(path);
        }
    }
    None
}
