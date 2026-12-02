//! egui PoC 的無頭畫面測試(CHG-20261201-02 T3,P6;GUI 測試第 2 層):依無障礙名稱操作,斷言狀態。

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use spillway_poc_egui::app::{PocApp, Tab, install_cjk_font};
use spillway_poc_egui::model::SortKey;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

fn harness() -> Harness<'static, PocApp> {
    Harness::builder()
        .with_size([1000.0, 900.0])
        .with_context_setup(|ctx| {
            assert!(install_cjk_font(ctx).is_some(), "找不到系統繁中字型(測試須在 Windows 執行)");
        })
        .build_ui_state(|ui, app: &mut PocApp| app.draw(ui), PocApp::new(Arc::new(AtomicU64::new(0))))
}

#[test]
fn p1_clicking_headers_sorts_table() {
    let mut h = harness();
    h.run();
    // 初始:成員升冪
    h.get_by_label("成員 ▲").click();
    h.run();
    assert_eq!(h.state().sort, (SortKey::Name, false));
    let top: Vec<_> = h.state().rows.iter().take(5).map(|m| m.name.clone()).collect();
    assert_eq!(top, ["local-qwen#194", "local-qwen#174", "local-qwen#154", "local-qwen#134", "local-qwen#114"]);
    // 畫面上看得到第一列
    h.get_by_label("local-qwen#194");

    // 換欄:剩餘額度升冪,不回報的排最後
    h.get_by_label("剩餘額度").click();
    h.run();
    assert_eq!(h.state().sort, (SortKey::Remaining, true));
    let rows = &h.state().rows;
    assert!(rows.windows(2).all(|w| match (w[0].remaining, w[1].remaining) {
        (Some(a), Some(b)) => a <= b,
        (Some(_), None) | (None, None) => true,
        (None, Some(_)) => false,
    }));
    assert_eq!(rows.last().unwrap().remaining, None);
}

#[test]
fn p2_drag_member_to_new_slot_and_save_json() {
    let mut h = harness();
    h.get_by_label("拖曳").click();
    h.run();
    assert_eq!(h.state().tab, Tab::Drag);

    // 把 slot 1 的 claude-sub 拖到「新 slot」區
    let from = h.get_by_label_contains("claude-sub  [").rect().center();
    let to = h.get_by_label("拖到這裡建立新 slot").rect().center();
    h.drag_at(from);
    h.run();
    h.hover_at(from + egui::vec2(10.0, 10.0));
    h.run();
    h.hover_at(to);
    h.run();
    h.drop_at(to);
    h.run();

    let slots = &h.state().board.slots;
    assert_eq!(slots.len(), 4, "新增一個 slot:{slots:?}");
    assert_eq!(slots[0], ["codex-sub"]);
    assert_eq!(slots[3], ["claude-sub"]);
    h.get_by_label("● 未儲存的變更");

    h.get_by_label("儲存").click();
    h.run();
    let saved: serde_json::Value = serde_json::from_str(h.state().saved_json.as_deref().unwrap()).unwrap();
    assert_eq!(saved["slots"][0], json!([{"deployment": "codex-sub"}]));
    assert_eq!(saved["slots"][3], json!([{"deployment": "claude-sub"}]));
    assert!(!h.state().board.dirty);
}

#[test]
fn p2_keyboard_alternative_moves_member_down() {
    let mut h = harness();
    h.get_by_label("拖曳").click();
    h.run();
    // 第一個「下移」屬於 slot 1 的 claude-sub
    h.get_all_by_label("下移").next().unwrap().click();
    h.run();
    let slots = &h.state().board.slots;
    assert_eq!(slots[0], ["codex-sub"]);
    assert_eq!(slots[1].last().unwrap(), "claude-sub");
}

#[test]
fn p4_text_input_accepts_traditional_chinese() {
    let mut h = harness();
    h.get_by_label("輸入").click();
    h.run();
    let edit = h.get_by_label("輸入框");
    edit.focus();
    h.run();
    h.get_by_label("輸入框").type_text("測試");
    h.run();
    assert!(h.state().text.ends_with("測試"), "實際內容:{}", h.state().text);
    h.get_by_label_contains("目前內容:溢流閘 Spillway 額度 0%");
}

#[test]
fn p8_command_bar_and_infobar() {
    let mut h = harness();
    h.get_by_label("拖曳").click();
    h.run();
    h.get_by_label("Slot 拖曳排序"); // 頁首標題
    h.get_all_by_label("下移").next().unwrap().click();
    h.run();
    h.get_by_label("● 未儲存的變更"); // 警告訊息列
    h.get_by_label("還原").click(); // 命令列
    h.run();
    assert!(!h.state().board.dirty);
    assert_eq!(h.state().board.slots[0], ["claude-sub", "codex-sub"]);
    assert!(h.query_by_label("● 未儲存的變更").is_none());
    h.get_by_label("已還原為初始順序");
    h.get_by_label("關閉訊息").click();
    h.run();
    assert!(h.state().info.is_none());
    h.get_by_label_contains("閘道執行中"); // 狀態列
}

#[test]
fn p8_menu_view_toggles_sidebar_and_goes_to_page() {
    let mut h = harness();
    h.run();
    assert!(h.state().collapsed, "預設摺疊");
    h.get_by_label("檢視(V)").click();
    h.run();
    h.get_by_label("摺疊側欄").click();
    h.run();
    assert!(!h.state().collapsed, "功能表切換側欄");
    h.get_by_label("檢視(V)").click();
    h.run();
    h.get_by_label("前往").hover();
    h.run();
    h.get_all_by_label("輸入").last().unwrap().click();
    h.run();
    assert_eq!(h.state().tab, Tab::Input);
}

#[test]
fn p8_collapsed_sidebar_extends_only_hovered_item() {
    let mut h = harness();
    h.run();
    let item = h.get_by_label("拖曳").rect().center();
    h.hover_at(item);
    h.run();
    assert_eq!(h.state().nav_hover, Some(Tab::Drag), "只有滑鼠所指的項目延伸");
    assert!(h.state().collapsed, "側欄本身維持摺疊");
    h.hover_at(egui::pos2(700.0, 500.0));
    h.run();
    assert_eq!(h.state().nav_hover, None, "移開後收回");
}

#[test]
fn p8_icon_only_toolbar_buttons_have_names() {
    let mut h = harness();
    h.run();
    h.get_by_label("重新整理").click();
    h.run();
    h.get_by_label("已重新整理");
    h.get_by_label("新增成員");
}
