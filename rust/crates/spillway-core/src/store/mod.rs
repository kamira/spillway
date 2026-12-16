//! 資料存取(CHG-20261204-01 T3;design D48)。協調檔,凍結:各分頁 CHG 只改自己的領域檔。
//!
//! | 模組 | 歸屬 |
//! |------|------|
//! | `catalog` | 本筆(協調):跨頁共用的唯讀清單 |
//! | `members` | D-2 成員 的分頁 CHG |
//! | `routes` | D-3 Route 與群組 的分頁 CHG |
//! | `mcp` | D-4 MCP 設定 的分頁 CHG |
//! | `ledger` | D-5 帳本 + D-9 Context 視窗 的分頁 CHG |
//! | `settings` | D-6 設定 + D-7 系統匣 的分頁 CHG |
//! | `logs` | D-8 日誌 的分頁 CHG |
//! | `log_sink` | 協調(CHG-20261216-01):日誌的佇列與專用寫入執行緒 |
//!
//! 所有函式都接 `&Connection`(或交易),不自行開連線;桌面程式經 `spillway-desktop` 的資料服務執行緒呼叫。
//! schema 以 Python 版的 `src/spillway/store/*.sql` 為準(data.md);移植查詢時以 `tests/parity/test_cross_<領域>.py` 驗證兩個實作的解讀一致。

pub mod catalog;
pub mod ledger;
pub mod log_sink;
pub mod logs;
pub mod mcp;
pub mod members;
pub mod routes;
pub mod settings;
