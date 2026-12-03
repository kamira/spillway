//! Slint PoC 的無頭畫面測試(CHG-20261201-02 T4,P6;GUI 測試第 2 層):以 Slint 測試後端依無障礙名稱操作,斷言狀態。

use i_slint_backend_testing::{ElementHandle, ElementRoot};
use serde_json::json;
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, LogicalPosition, LogicalSize};
use spillway_poc_slint::model::SortKey;
use spillway_poc_slint::{MainWindow, wire};

fn setup() -> (MainWindow, std::rc::Rc<std::cell::RefCell<spillway_poc_slint::State>>) {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1000.0, 900.0));
    let st = wire(&ui);
    ui.show().unwrap();
    (ui, st)
}

fn find(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label).next().unwrap_or_else(|| panic!("找不到無障礙名稱「{label}」"))
}

fn find_prefix(ui: &MainWindow, prefix: &str) -> ElementHandle {
    let p = prefix.to_owned();
    ui.root_element()
        .query_descendants()
        .match_predicate(move |e| e.accessible_label().is_some_and(|l| l.starts_with(p.as_str())))
        .find_first()
        .unwrap_or_else(|| panic!("找不到開頭為「{prefix}」的元件"))
}

fn center(e: &ElementHandle) -> LogicalPosition {
    let (p, s) = (e.absolute_position(), e.size());
    LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
}

#[test]
fn p1_clicking_headers_sorts_table() {
    let (ui, st) = setup();
    // 欄頭:第一次點升冪(初始已是成員升冪,TableView 自己的狀態從未排序開始)
    find(&ui, "成員").mock_single_click(PointerEventButton::Left);
    find(&ui, "成員").mock_single_click(PointerEventButton::Left);
    let sort = st.borrow().sort;
    assert_eq!(sort.0, SortKey::Name, "排序欄");
    let top: Vec<_> = st.borrow().rows.iter().take(5).map(|m| m.name.clone()).collect();
    if !sort.1 {
        assert_eq!(top, ["local-qwen#194", "local-qwen#174", "local-qwen#154", "local-qwen#134", "local-qwen#114"]);
    }
    find(&ui, "剩餘額度").mock_single_click(PointerEventButton::Left);
    let st = st.borrow();
    assert_eq!(st.sort.0, SortKey::Remaining);
    assert_eq!(st.rows.last().unwrap().remaining, None, "不回報的排最後");
}

#[test]
fn p2_drag_member_to_new_slot_and_save_json() {
    let (ui, st) = setup();
    find(&ui, "拖曳").mock_single_click(PointerEventButton::Left);
    assert_eq!(ui.get_tab(), 1);
    let target = center(&find(&ui, "拖到這裡建立新 slot"));
    find_prefix(&ui, "claude-sub  [").mock_drag(target, PointerEventButton::Left);
    {
        let st = st.borrow();
        assert_eq!(st.board.slots.len(), 4, "新增一個 slot:{:?}", st.board.slots);
        assert_eq!(st.board.slots[0], ["codex-sub"]);
        assert_eq!(st.board.slots[3], ["claude-sub"]);
    }
    assert!(ui.get_dirty());
    find(&ui, "儲存").mock_single_click(PointerEventButton::Left);
    let saved: serde_json::Value = serde_json::from_str(st.borrow().saved_json.as_deref().unwrap()).unwrap();
    assert_eq!(saved["slots"][0], json!([{"deployment": "codex-sub"}]));
    assert_eq!(saved["slots"][3], json!([{"deployment": "claude-sub"}]));
}

#[test]
fn p2_keyboard_alternative_moves_member_down() {
    let (ui, st) = setup();
    find(&ui, "拖曳").mock_single_click(PointerEventButton::Left);
    find(&ui, "下移").invoke_accessible_default_action();
    let st = st.borrow();
    assert_eq!(st.board.slots[0], ["codex-sub"]);
    assert_eq!(st.board.slots[1].last().unwrap(), "claude-sub");
}

#[test]
fn p4_text_input_accepts_traditional_chinese() {
    let (ui, _st) = setup();
    find(&ui, "輸入").mock_single_click(PointerEventButton::Left);
    let edit = ui
        .root_element()
        .query_descendants()
        .match_accessible_role(i_slint_backend_testing::AccessibleRole::TextInput)
        .match_accessible_label("輸入框")
        .find_first()
        .expect("找不到輸入框(TextInput)");
    edit.set_accessible_value(format!("{}測試", ui.get_text()));
    assert!(ui.get_text().ends_with("測試"), "實際內容:{}", ui.get_text());
    find_prefix(&ui, "目前內容:溢流閘 Spillway 額度 0%");
}

#[test]
fn p8_command_bar_and_infobar() {
    let (ui, st) = setup();
    find(&ui, "拖曳").mock_single_click(PointerEventButton::Left);
    find(&ui, "Slot 拖曳排序"); // 頁首標題
    find(&ui, "下移").invoke_accessible_default_action();
    find(&ui, "● 未儲存的變更"); // 警告訊息列
    find(&ui, "還原").invoke_accessible_default_action(); // 命令列
    assert!(!st.borrow().board.dirty);
    assert_eq!(st.borrow().board.slots[0], ["claude-sub", "codex-sub"]);
    assert!(ElementHandle::find_by_accessible_label(&ui, "● 未儲存的變更").next().is_none());
    find(&ui, "已還原為初始順序");
    find(&ui, "關閉訊息").invoke_accessible_default_action();
    assert_eq!(ui.get_info_text(), "");
    find_prefix(&ui, "閘道執行中"); // 狀態列
}

#[test]
fn p8_sidebar_toggle_and_hover_extends_only_that_item() {
    let (ui, _st) = setup();
    assert!(ui.get_collapsed(), "預設摺疊");
    let item = center(&find(&ui, "拖曳"));
    ui.window().dispatch_event(slint::platform::WindowEvent::PointerMoved { position: item });
    assert_eq!(ui.get_nav_hover(), "拖曳", "只有滑鼠所指的項目延伸");
    assert!(ui.get_collapsed(), "側欄本身維持摺疊");
    ui.window().dispatch_event(slint::platform::WindowEvent::PointerMoved { position: LogicalPosition::new(700.0, 500.0) });
    assert_eq!(ui.get_nav_hover(), "", "移開後收回");
    find(&ui, "展開側欄").invoke_accessible_default_action();
    assert!(!ui.get_collapsed());
}

#[test]
fn p8_icon_only_toolbar_buttons_have_names() {
    let (ui, _st) = setup();
    find(&ui, "重新整理").invoke_accessible_default_action();
    assert_eq!(ui.get_info_text(), "已重新整理");
    find(&ui, "新增成員");
}

#[test]
fn p8_menubar_items_reachable_from_tests() {
    let (ui, _st) = setup();
    // Slint 的 MenuBar 在測試後端是否進入元件樹(評估 C1)
    find(&ui, "檢視(V)");
}
