# 桌面版設計稿（Rust 原生 GUI）

Rust 桌面版的畫面設計稿（CHG-20261201-01，knowledge DIR-6），畫面清單與規則以 `docs/spec.md` 10.3–10.7 為準。畫面上的數值皆為示意資料；視窗外框、字型與顏色只表達版面，實際外觀依 Rust 骨架 CHG 選定的 GUI 套件而定。

| 檔案 | 畫面 | 取代 |
| --- | --- | --- |
| `Main.dc.html` | D-1 總覽（含近 7 天趨勢線，spec 10.4） | UI-1 |
| `Members.dc.html` | D-2 成員 | UI-2 |
| `Routes.dc.html` | D-3 Route 與群組 | UI-3、UI-4 |
| `Mcp.dc.html` | D-4 MCP 設定（含 MCP 介面參考說明視窗入口） | UI-5、UI-8 |
| `Ledger.dc.html` | D-5 帳本 | UI-6 |
| `Settings.dc.html` | D-6 設定 | UI-7 |
| `Tray.dc.html` | D-7 系統匣選單 | 新增 |
| `Logs.dc.html` | D-8 日誌（spec 10.5） | 新增 |
| `Context.dc.html` | D-9 Context 視窗（spec 10.6） | 新增 |

首次設定精靈與「暫停閘道」的語意沒有設計稿，由 GUI CHG 出稿與定義（spec 10.3、10.7.3）。

`.dc.html` 是 Claude 設計畫布（Design Component）的格式，需在畫布中開啟才能完整渲染；`canvas.json` 記錄各畫面在畫布上的位置。直接用瀏覽器開啟時，版面與樣式仍可閱讀，左側選單的連結可在畫面之間切換。
