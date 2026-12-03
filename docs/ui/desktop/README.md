# 桌面版設計稿（Rust 原生 GUI）

Rust 桌面版的畫面設計稿（CHG-20261201-01，knowledge DIR-6），畫面清單與規則以 `docs/spec.md` 10.3–10.7 為準。畫面上的數值皆為示意資料。

2026-12-03 依 CHG-20261201-02 同步為擁有者確認的版本（回饋 F3–F8，確認閘 2 選定 Slint）：Windows XP 的功能表列、圖示工具列、群組框與分格狀態列，加上 Windows 11 的可摺疊側欄（摺疊時只有圖示，滑鼠所指的那一項以動畫延伸顯示名稱）；重新整理、新增成員等工具列按鈕只有圖示（帶提示）。Rust 骨架只做外殼（`rust/crates/spillway-desktop`），各頁內容由 GUI CHG 依本目錄實作。

| 檔案 | 畫面 | 取代 |
| --- | --- | --- |
| `Main.dc.html` | D-1 總覽（含近 7 天趨勢線，spec 10.4） | UI-1 |
| `Members.dc.html` | D-2 成員 | UI-2 |
| `Routes.dc.html` | D-3 Route 與群組 | UI-3、UI-4 |
| `Mcp.dc.html` | D-4 MCP 設定（設定內容附複製圖示；含 MCP 介面參考入口） | UI-5、UI-8 |
| `McpReference.dc.html` | D-4 的 MCP 介面參考說明視窗 | UI-8 |
| `WriteDialog.dc.html` | D-4「寫入專案資料夾」的差異確認對話框 | 新增 |
| `Ledger.dc.html` | D-5 帳本 | UI-6 |
| `Settings.dc.html` | D-6 設定 | UI-7 |
| `Tray.dc.html` | D-7 系統匣選單 | 新增 |
| `Logs.dc.html` | D-8 日誌（spec 10.5） | 新增 |
| `Context.dc.html` | D-9 Context 視窗（spec 10.6） | 新增 |
| `Wizard.dc.html` | 首次設定精靈 | 新增 |
| `Menus.dc.html` | 功能表列六個下拉選單（檔案、編輯、檢視、閘道、工具、說明）的項目、快捷鍵、勾選與停用狀態 | 新增 |

「暫停閘道」的語意（spec 10.7.3）與 MCP 設定輸出的擴充（Antigravity、plugin 包；CHG-20261201-02 後續 CHG 第 5 項，先確認可行性）由後續 CHG 定義。

`.dc.html` 是 Claude 設計畫布（Design Component）的格式，需在畫布中開啟才能完整渲染；`canvas.json` 記錄各畫面在畫布上的位置。直接用瀏覽器開啟時，版面與樣式仍可閱讀，左側選單的連結可在畫面之間切換。
