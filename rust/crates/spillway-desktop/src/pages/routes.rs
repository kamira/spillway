//! 分頁控制器佔位(CHG-20261204-01 T2)。歸屬:D-3 Route 與群組 的分頁 CHG——只有該 CHG 修改本檔。
//! 契約見 `super::PageController`;UI 狀態放 `RoutesApi` global,資料經 `PageContext::data`。

use super::{PageController, PageId};

#[derive(Default)]
pub struct RoutesController {}

impl PageController for RoutesController {
    fn id(&self) -> PageId {
        PageId::Routes
    }
}
