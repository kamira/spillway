//! 分頁控制器佔位(CHG-20261204-01 T2)。歸屬:D-6 設定 + D-7 系統匣 的分頁 CHG——只有該 CHG 修改本檔。
//! 契約見 `super::PageController`;UI 狀態放 `SettingsApi` global,資料經 `PageContext::data`。

use super::{PageController, PageId};

#[derive(Default)]
pub struct SettingsController {}

impl PageController for SettingsController {
    fn id(&self) -> PageId {
        PageId::Settings
    }
}
