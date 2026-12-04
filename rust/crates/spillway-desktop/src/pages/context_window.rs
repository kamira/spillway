//! 分頁控制器佔位(CHG-20261204-01 T2)。歸屬:D-5 帳本 + D-9 Context 視窗 的分頁 CHG——只有該 CHG 修改本檔。
//! 契約見 `super::PageController`;UI 狀態放 `ContextWindowApi` global,資料經 `PageContext::data`。

use super::{PageController, PageId};

#[derive(Default)]
pub struct ContextWindowController {}

impl PageController for ContextWindowController {
    fn id(&self) -> PageId {
        PageId::ContextWindow
    }
}
