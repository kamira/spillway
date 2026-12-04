//! 分頁控制器佔位(CHG-20261204-01 T2)。歸屬:D-8 日誌 的分頁 CHG——只有該 CHG 修改本檔。
//! 契約見 `super::PageController`;UI 狀態放 `LogsApi` global,資料經 `PageContext::data`。

use super::{PageController, PageId};

#[derive(Default)]
pub struct LogsController {}

impl PageController for LogsController {
    fn id(&self) -> PageId {
        PageId::Logs
    }
}
