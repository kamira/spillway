//! 分頁控制器佔位(CHG-20261204-01 T2)。歸屬:D-2 成員 的分頁 CHG——只有該 CHG 修改本檔。
//! 契約見 `super::PageController`;UI 狀態放 `MembersApi` global,資料經 `PageContext::data`。

use super::{PageController, PageId};

#[derive(Default)]
pub struct MembersController {}

impl PageController for MembersController {
    fn id(&self) -> PageId {
        PageId::Members
    }
}
