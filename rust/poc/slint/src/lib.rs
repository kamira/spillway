//! Slint PoC(CHG-20261201-02 T4)。不接核心;T15 合併前刪除。
pub mod model;

slint::include_modules!();

use model::{Drop, Member, SlotBoard, SortKey, avg_7d, fixtures, sort_rows, table_rows};
use slint::{DataTransfer, ModelRc, SharedString, StandardListViewItem, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// 畫面背後的狀態(與 egui PoC 的 `PocApp` 相同職責)。
pub struct State {
    pub rows: Vec<Member>,
    pub sort: (SortKey, bool),
    pub board: SlotBoard,
    pub saved_json: Option<String>,
    kinds: HashMap<String, (String, Option<f64>)>,
}

fn pct(r: Option<f64>) -> String {
    r.map_or("不回報".to_owned(), |r| format!("{:.0}%", r * 100.0))
}

fn row_items(m: &Member) -> ModelRc<StandardListViewItem> {
    let unit = if m.trend_unit == "usd" { "$" } else { "次" };
    let cells = [
        m.name.clone(),
        m.kind.clone(),
        pct(m.remaining),
        m.est_days.map_or("—".to_owned(), |d| format!("約{d}天")),
        format!("{unit}{:.1}", avg_7d(m)),
        m.req_24h.to_string(),
        m.status.clone(),
    ];
    ModelRc::new(VecModel::from(cells.iter().map(|c| StandardListViewItem::from(SharedString::from(c))).collect::<Vec<_>>()))
}

fn push_rows(ui: &MainWindow, st: &State) {
    ui.set_rows(ModelRc::new(VecModel::from(st.rows.iter().map(row_items).collect::<Vec<_>>())));
}

fn push_board(ui: &MainWindow, st: &State) {
    let slots: Vec<SlotData> = st
        .board
        .slots
        .iter()
        .map(|s| SlotData {
            members: ModelRc::new(VecModel::from(
                s.iter()
                    .map(|n| {
                        let (kind, rem) = st.kinds.get(n).cloned().unwrap_or_default();
                        SlotMember { label: format!("{n}  [{kind}]  {}", pct(rem)).into() }
                    })
                    .collect::<Vec<_>>(),
            )),
        })
        .collect();
    ui.set_slots(ModelRc::new(VecModel::from(slots)));
    ui.set_dirty(st.board.dirty);
    ui.set_saved_json(st.saved_json.clone().unwrap_or_default().into());
}

/// 拖曳 payload:`m:<slot>:<idx>` 或 `s:<slot>`(純文字,經 `DataTransfer`)。
fn parse_payload(data: &DataTransfer) -> Option<(char, usize, usize)> {
    let text = data.plain_text().ok()?;
    let mut it = text.split(':');
    let kind = it.next()?.chars().next()?;
    let a = it.next()?.parse().ok()?;
    let b = it.next().map_or(Some(0), |x| x.parse().ok())?;
    Some((kind, a, b))
}

/// 建立狀態並接上所有 callback。測試與 `main.rs` 共用。
pub fn wire(ui: &MainWindow) -> Rc<RefCell<State>> {
    let f = fixtures();
    let mut rows = table_rows(&f, 200);
    sort_rows(&mut rows, SortKey::Name, true);
    let st = Rc::new(RefCell::new(State {
        rows,
        sort: (SortKey::Name, true),
        board: SlotBoard::from_fixtures(&f),
        saved_json: None,
        kinds: f.members.iter().map(|m| (m.name.clone(), (m.kind.clone(), m.remaining))).collect(),
    }));
    push_rows(ui, &st.borrow());
    push_board(ui, &st.borrow());

    let (w, s) = (ui.as_weak(), st.clone());
    ui.on_sort_by(move |col, asc| {
        let key = SortKey::ALL[col.clamp(0, 6) as usize];
        let mut st = s.borrow_mut();
        st.sort = (key, asc);
        sort_rows(&mut st.rows, key, asc);
        if let Some(ui) = w.upgrade() {
            push_rows(&ui, &st);
        }
    });
    ui.on_member_payload(|s, i| DataTransfer::from(SharedString::from(format!("m:{s}:{i}"))));
    ui.on_slot_payload(|s| DataTransfer::from(SharedString::from(format!("s:{s}"))));

    let (w, s) = (ui.as_weak(), st.clone());
    ui.on_drop_into(move |target, data| {
        let mut st = s.borrow_mut();
        let to = if target < 0 { Drop::NewSlot } else { Drop::IntoSlot(target as usize) };
        match (parse_payload(&data), to) {
            (Some(('m', slot, idx)), to) => {
                st.board.move_member(slot, idx, to);
            }
            (Some(('s', from, _)), Drop::IntoSlot(t)) => {
                st.board.move_slot(from, t);
            }
            _ => {}
        }
        if let Some(ui) = w.upgrade() {
            push_board(&ui, &st);
        }
    });

    let (w, s) = (ui.as_weak(), st.clone());
    ui.on_key_move(move |slot, idx, target| {
        let mut st = s.borrow_mut();
        let to = if target < 0 { Drop::NewSlot } else { Drop::IntoSlot(target as usize) };
        st.board.move_member(slot as usize, idx as usize, to);
        if let Some(ui) = w.upgrade() {
            push_board(&ui, &st);
        }
    });

    let (w, s) = (ui.as_weak(), st.clone());
    ui.on_save(move || {
        let mut st = s.borrow_mut();
        st.saved_json = Some(st.board.to_order_json().to_string());
        st.board.dirty = false;
        if let Some(ui) = w.upgrade() {
            push_board(&ui, &st);
            ui.set_info_text("已儲存".into());
        }
    });

    // P8 命令列與訊息列
    let (w, s) = (ui.as_weak(), st.clone());
    ui.on_refresh(move || {
        let mut st = s.borrow_mut();
        let (key, asc) = st.sort;
        sort_rows(&mut st.rows, key, asc);
        if let Some(ui) = w.upgrade() {
            push_rows(&ui, &st);
            ui.set_info_text("已重新整理".into());
        }
    });
    let (w, s) = (ui.as_weak(), st.clone());
    ui.on_export(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_info_text(format!("已匯出 {} 列(示意)", s.borrow().rows.len()).into());
        }
    });
    let (w, s) = (ui.as_weak(), st.clone());
    ui.on_restore(move || {
        let mut st = s.borrow_mut();
        st.board = SlotBoard::from_fixtures(&fixtures());
        if let Some(ui) = w.upgrade() {
            push_board(&ui, &st);
            ui.set_info_text("已還原為初始順序".into());
        }
    });
    let w = ui.as_weak();
    ui.on_close_info(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_info_text("".into());
        }
    });
    st
}
