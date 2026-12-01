//! egui PoC 畫面(CHG-20261201-02 T3):P1 表格、P2 拖曳、P4 繁中輸入。
//! 畫面只依賴 `egui::Ui`,系統匣與視窗行為在 `main.rs`,讓無頭測試(egui_kittest)可直接驅動。

use crate::model::{Drop, Member, SlotBoard, SortKey, avg_7d, fixtures, sort_rows, table_rows};
use egui_extras::{Column, TableBuilder};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Table,
    Drag,
    Input,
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
    kinds: std::collections::HashMap<String, (String, Option<f64>)>,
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
            kinds,
        }
    }

    pub fn set_sort(&mut self, key: SortKey) {
        let asc = if self.sort.0 == key { !self.sort.1 } else { true };
        self.sort = (key, asc);
        sort_rows(&mut self.rows, key, asc);
    }

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tab, title) in [(Tab::Table, "表格"), (Tab::Drag, "拖曳"), (Tab::Input, "輸入")] {
                if ui.selectable_label(self.tab == tab, title).clicked() {
                    self.tab = tab;
                }
            }
            ui.separator();
            ui.label(format!("背景計數:{} 秒", self.ticks.load(Ordering::Relaxed)));
        });
        ui.separator();
        match self.tab {
            Tab::Table => self.draw_table(ui),
            Tab::Drag => self.draw_drag(ui),
            Tab::Input => self.draw_input(ui),
        }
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
                body.rows(20.0, self.rows.len(), |mut row| {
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
        ui.horizontal(|ui| {
            if self.board.dirty {
                ui.colored_label(egui::Color32::from_rgb(200, 120, 0), "● 未儲存的變更");
            }
            if ui.button("儲存").clicked() {
                self.saved_json = Some(self.board.to_order_json().to_string());
                self.board.dirty = false;
            }
        });
        let mut action: Option<(DragItem, Drop)> = None;
        let mut key_move: Option<(usize, usize, Drop)> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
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
            let (_, dropped) = ui.dnd_drop_zone::<DragItem, _>(egui::Frame::group(ui.style()), |ui| {
                ui.set_min_width(420.0);
                ui.label("拖到這裡建立新 slot");
            });
            if let Some(item) = dropped {
                action = Some((*item, Drop::NewSlot));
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

/// 載入系統繁中字型(決策 16:Microsoft JhengHei UI 優先,找不到時依序後退)。回傳採用的檔案路徑。
pub fn install_cjk_font(ctx: &egui::Context) -> Option<&'static str> {
    // (路徑, ttc 內的 face index):msjh.ttc 的 index 1 為 Microsoft JhengHei UI
    const CANDIDATES: [(&str, u32); 3] =
        [(r"C:\Windows\Fonts\msjh.ttc", 1), (r"C:\Windows\Fonts\msjh.ttc", 0), (r"C:\Windows\Fonts\msyh.ttc", 1)];
    for (path, index) in CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            let mut data = egui::FontData::from_owned(bytes);
            data.index = index;
            let families = [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
                .into_iter()
                .map(|family| egui::epaint::text::InsertFontFamily { family, priority: egui::epaint::text::FontPriority::Highest })
                .collect();
            ctx.add_font(egui::epaint::text::FontInsert::new("cjk", data, families));
            return Some(path);
        }
    }
    None
}
