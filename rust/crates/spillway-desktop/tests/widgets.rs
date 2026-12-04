//! CHG-20261204-01 T5 L2:共用元件(經 `WidgetGallery` 樣本視窗,Slint 測試後端,依無障礙名稱操作)。
//! `DataTable` 列數、選取與排序 callback;`EmptyState` 三態;`SearchBox` 輸入 callback;工具列按鈕(含停用);各元件有無障礙名稱。

use std::cell::RefCell;
use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, LogicalSize, ModelRc, SharedString, VecModel};
use spillway_desktop::{ViewState, WidgetGallery};

fn gallery() -> WidgetGallery {
    i_slint_backend_testing::init_no_event_loop();
    let g = WidgetGallery::new().unwrap();
    g.window().set_size(LogicalSize::new(1040.0, 680.0));
    g.show().unwrap();
    g
}

fn find(g: &WidgetGallery, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(g, label).next().unwrap_or_else(|| panic!("找不到無障礙名稱「{label}」"))
}

/// 資料表的列(無障礙角色 list-item;同名的儲存格文字不算)。
fn item(g: &WidgetGallery, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(g, label)
        .find(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
        .unwrap_or_else(|| panic!("找不到列「{label}」"))
}

fn count(g: &WidgetGallery, label: &str) -> usize {
    ElementHandle::find_by_accessible_label(g, label).count()
}

fn rows(data: &[&[&str]]) -> ModelRc<ModelRc<SharedString>> {
    let v: Vec<ModelRc<SharedString>> =
        data.iter().map(|r| ModelRc::new(VecModel::from(r.iter().map(|c| SharedString::from(*c)).collect::<Vec<_>>()))).collect();
    ModelRc::new(VecModel::from(v))
}

#[test]
fn every_widget_has_an_accessible_name() {
    let g = gallery();
    for label in ["樣本工具列", "新增", "重新整理", "測試呼叫", "刪除", "樣本清單", "搜尋成員", "已啟用", "冷卻中", "錯誤", "task", "停用", "來源(依序選取)", "類型", "名稱", "樣本帳本", "資料狀態"] {
        assert!(count(&g, label) >= 1, "「{label}」沒有無障礙名稱");
    }
    assert_eq!(find(&g, "樣本帳本").accessible_role(), Some(AccessibleRole::Table));
}

#[test]
fn data_table_rows_selection_and_sorting() {
    let g = gallery();
    let items = |g: &WidgetGallery| {
        ElementHandle::find_by_element_type_name(g, "Rectangle")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
            .count()
    };
    assert_eq!(items(&g), 3);

    let picked = Rc::new(RefCell::new(Vec::new()));
    let p = picked.clone();
    g.on_row_selected(move |r| p.borrow_mut().push(r));
    item(&g, "12-04 10:19").mock_single_click(PointerEventButton::Left);
    assert_eq!(*picked.borrow(), [1]);
    assert_eq!(g.get_selected(), 1);
    assert_eq!(item(&g, "12-04 10:19").accessible_item_selected(), Some(true));
    assert_eq!(item(&g, "12-04 10:21").accessible_item_selected(), Some(false));

    // 只有 sortable 的表頭能點;點了發 sort-requested(欄),表頭箭頭依 sort-column / sort-ascending
    let sorts = Rc::new(RefCell::new(Vec::new()));
    let s = sorts.clone();
    g.on_sort_requested(move |c| s.borrow_mut().push(c));
    find(&g, "花費").mock_single_click(PointerEventButton::Left);
    find(&g, "結果").mock_single_click(PointerEventButton::Left);
    assert_eq!(*sorts.borrow(), [3]);
    assert_eq!(find(&g, "花費").accessible_role(), Some(AccessibleRole::Button));
    assert_eq!(find(&g, "結果").accessible_enabled(), Some(false), "不可排序的欄表頭停用");

    // 換資料:列數跟著變;空資料沒有列
    g.set_rows(rows(&[&["a", "b", "c", "d"], &["e", "f", "g", "h"], &["i", "j", "k", "l"], &["m", "n", "o", "p"]]));
    assert_eq!(items(&g), 4);
    g.set_rows(rows(&[]));
    assert_eq!(items(&g), 0);
}

#[test]
fn empty_state_three_states_and_retry() {
    let g = gallery();
    g.set_view_state(ViewState::Empty);
    assert_eq!(count(&g, "沒有資料"), 1);
    g.set_view_state(ViewState::Loading);
    assert_eq!(count(&g, "載入中…"), 1);
    assert_eq!(count(&g, "沒有資料"), 0);
    g.set_view_state(ViewState::Error);
    g.set_view_message("資料庫錯誤:database is locked".into());
    assert_eq!(count(&g, "資料庫錯誤:database is locked"), 1);
    let retried = Rc::new(RefCell::new(0));
    let r = retried.clone();
    g.on_retry(move || *r.borrow_mut() += 1);
    find(&g, "重試").mock_single_click(PointerEventButton::Left);
    assert_eq!(*retried.borrow(), 1);
    g.set_view_state(ViewState::Ready);
    assert_eq!(count(&g, "重試"), 0);
    assert_eq!(count(&g, "資料庫錯誤:database is locked"), 0);
}

#[test]
fn search_box_reports_edits() {
    let g = gallery();
    let got = Rc::new(RefCell::new(Vec::new()));
    let s = got.clone();
    g.on_search_edited(move |t| s.borrow_mut().push(t.to_string()));
    let input = ElementHandle::find_by_accessible_label(&g, "搜尋成員")
        .find(|e| e.accessible_role() == Some(AccessibleRole::TextInput))
        .expect("搜尋框輸入元件");
    input.set_accessible_value("claude");
    assert_eq!(*got.borrow(), ["claude"]);
}

#[test]
fn toolbar_buttons_click_and_disabled_one_does_not() {
    let g = gallery();
    let got = Rc::new(RefCell::new(Vec::new()));
    let s = got.clone();
    g.on_tool_clicked(move |t| s.borrow_mut().push(t.to_string()));
    for name in ["新增", "重新整理", "測試呼叫", "刪除"] {
        find(&g, name).mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(*got.borrow(), ["新增", "重新整理", "測試呼叫"]);
    assert_eq!(find(&g, "刪除").accessible_enabled(), Some(false));
}
