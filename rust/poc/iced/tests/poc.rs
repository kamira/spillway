//! iced PoC 的無頭畫面測試(CHG-20261201-02 T5,P6;GUI 測試第 2 層):以 `iced_test::Simulator`
//! 依畫面文字選取元件、模擬滑鼠與鍵盤,收集 Message 後交給 `update`,斷言狀態。

use iced::{Event, Point, mouse};
use iced_test::Simulator;
use serde_json::json;
use spillway_poc_iced::model::SortKey;
use spillway_poc_iced::{INPUT_ID, Message, PocApp, Tab};

const SIZE: (f32, f32) = (1000.0, 900.0);

/// 以目前狀態建一次畫面,執行 `act`,把產生的訊息依序交給 `update`。
fn interact(app: &mut PocApp, act: impl FnOnce(&mut Simulator<'_, Message>)) {
    let msgs: Vec<Message> = {
        let mut ui = Simulator::with_size(iced::Settings::default(), SIZE, app.view());
        act(&mut ui);
        ui.into_messages().collect()
    };
    for m in msgs {
        app.update(m);
    }
}

fn center_of(ui: &mut Simulator<'_, Message>, label: &str) -> Point {
    ui.find(label).unwrap_or_else(|e| panic!("找不到「{label}」:{e:?}")).visible_bounds().expect("不可見").center()
}

#[test]
fn p1_clicking_headers_sorts_table() {
    let mut app = PocApp::default();
    interact(&mut app, |ui| {
        ui.click("成員 ▲").expect("欄頭");
    });
    assert_eq!(app.sort, (SortKey::Name, false));
    let top: Vec<_> = app.rows.iter().take(5).map(|m| m.name.clone()).collect();
    assert_eq!(top, ["local-qwen#194", "local-qwen#174", "local-qwen#154", "local-qwen#134", "local-qwen#114"]);
    interact(&mut app, |ui| {
        ui.find("local-qwen#194").expect("第一列顯示在畫面上");
        ui.click("剩餘額度").expect("欄頭");
    });
    assert_eq!(app.sort, (SortKey::Remaining, true));
    assert_eq!(app.rows.last().unwrap().remaining, None, "不回報的排最後");
}

#[test]
fn p2_drag_member_to_new_slot_and_save_json() {
    let mut app = PocApp::default();
    interact(&mut app, |ui| {
        ui.click(iced_test::selector::id(Tab::Drag.nav_id())).unwrap();
    });
    assert_eq!(app.tab, Tab::Drag);
    // 按下:claude-sub 的卡片
    interact(&mut app, |ui| {
        let from = center_of(ui, "claude-sub  [訂閱]  23%");
        ui.point_at(from);
        ui.simulate([Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))]);
    });
    assert!(app.dragging.is_some(), "按下卡片後應進入拖曳");
    // 移到「新 slot」區並放開
    interact(&mut app, |ui| {
        let to = center_of(ui, "拖到這裡建立新 slot");
        ui.point_at(to);
        ui.simulate([
            Event::Mouse(mouse::Event::CursorMoved { position: to }),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]);
    });
    assert_eq!(app.board.slots.len(), 4, "新增一個 slot:{:?}", app.board.slots);
    assert_eq!(app.board.slots[0], ["codex-sub"]);
    assert_eq!(app.board.slots[3], ["claude-sub"]);
    assert!(app.dragging.is_none());
    interact(&mut app, |ui| {
        ui.find("● 未儲存的變更").expect("未儲存標示");
        ui.click("儲存").unwrap();
    });
    let saved: serde_json::Value = serde_json::from_str(app.saved_json.as_deref().unwrap()).unwrap();
    assert_eq!(saved["slots"][0], json!([{"deployment": "codex-sub"}]));
    assert_eq!(saved["slots"][3], json!([{"deployment": "claude-sub"}]));
}

#[test]
fn p2_keyboard_alternative_moves_member_down() {
    let mut app = PocApp::default();
    interact(&mut app, |ui| {
        ui.click(iced_test::selector::id(Tab::Drag.nav_id())).unwrap();
    });
    // 第一個「下移」屬於 slot 1 的 claude-sub
    interact(&mut app, |ui| {
        ui.click("下移").unwrap();
    });
    assert_eq!(app.board.slots[0], ["codex-sub"]);
    assert_eq!(app.board.slots[1].last().unwrap(), "claude-sub");
}

#[test]
fn p4_text_input_accepts_traditional_chinese() {
    let mut app = PocApp::default();
    interact(&mut app, |ui| {
        ui.click(iced_test::selector::id(Tab::Input.nav_id())).unwrap();
    });
    interact(&mut app, |ui| {
        ui.click(iced_test::selector::id(INPUT_ID)).expect("輸入框");
        // 游標移到最後再輸入
        ui.tap_key(iced::keyboard::Key::Named(iced::keyboard::key::Named::End));
        ui.typewrite("測試");
    });
    assert!(app.text.ends_with("測試"), "實際內容:{}", app.text);
}

#[test]
fn p8_menu_view_toggles_sidebar() {
    let mut app = PocApp::default();
    assert!(app.collapsed, "預設摺疊");
    interact(&mut app, |ui| {
        ui.click("檢視(V)").expect("功能表");
    });
    assert_eq!(app.open_menu, Some(2));
    interact(&mut app, |ui| {
        ui.click("摺疊側欄").expect("下拉選單項目");
    });
    assert!(!app.collapsed, "功能表切換側欄");
    assert_eq!(app.open_menu, None, "選取後關閉選單");
}

#[test]
fn p8_collapsed_sidebar_extends_only_hovered_item() {
    let mut app = PocApp::default();
    interact(&mut app, |ui| {
        let p = ui.find(iced_test::selector::id(Tab::Drag.nav_id())).unwrap().visible_bounds().unwrap().center();
        ui.point_at(p);
        ui.simulate([Event::Mouse(mouse::Event::CursorMoved { position: p })]);
    });
    assert_eq!(app.nav_hover, Some(Tab::Drag), "只有滑鼠所指的項目延伸");
    assert!(app.collapsed, "側欄本身維持摺疊");
    assert!(app.animating(), "延伸有動畫");
}

#[test]
fn p8_icon_only_toolbar_button_works() {
    let mut app = PocApp::default();
    interact(&mut app, |ui| {
        ui.click(iced_test::selector::id("tool-refresh")).expect("重新整理圖示按鈕");
    });
    assert_eq!(app.info.as_deref(), Some("已重新整理"));
    interact(&mut app, |ui| {
        ui.click(iced_test::selector::id("close-info")).expect("關閉訊息");
    });
    assert!(app.info.is_none());
}
