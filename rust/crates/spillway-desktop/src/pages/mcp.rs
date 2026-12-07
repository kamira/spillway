//! 分頁控制器佔位(CHG-20261204-01 T2)。歸屬:D-4 MCP 設定 的分頁 CHG——只有該 CHG 修改本檔。
//! 契約見 `super::PageController`;UI 狀態放 `McpApi` global,資料經 `PageContext::data`。

use super::{PageController, PageId};

#[derive(Default)]
pub struct McpController {}

impl PageController for McpController {
    fn id(&self) -> PageId {
        PageId::Mcp
    }
}
