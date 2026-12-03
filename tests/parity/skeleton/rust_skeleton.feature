# CHG-20261201-02 使用者故事 3、5;spec 13.1、14.1、14.2、14.4;data.md 資料目錄鎖
# 本檔於 CHG 草稿階段先寫行為規格;步驟(steps/)與本機閘接線由 CHG-20261201-02 T10 新增。
# 情境只經子行程與 HTTP 操作 spillway,以 SPILLWAY_CMD 切換實作,兩個實作都必須通過。
# 一律使用暫存 SPILLWAY_HOME。
Feature: Rust 骨架的行程契約與資料目錄互通

  Scenario: init 產生存取 token 且只印一次
    Given 一個空的暫存資料目錄
    When 執行 init
    Then 結束碼為 0,stdout 只有一行 43 個字元的 token
    And 資料庫存的是該 token 的 sha256 十六進位,資料庫檔案不含 token 明文
    When 再執行一次 init
    Then 結束碼為 0,stdout 沒有 token

  Scenario: serve 就緒後只監聽 127.0.0.1
    Given 一個空的暫存資料目錄
    When 啟動 serve 並等待就緒
    Then GET /api/settings/context 回傳 HTTP 200
    And 行程只在 127.0.0.1 監聽
    And stderr 恰有一行 TOKEN_NOTICE,其餘 stderr 與 stdout 不含 token

  Scenario: 同一資料目錄不能有第二個 serve 或 init
    Given 一個已在執行 serve 的暫存資料目錄
    When 對同一資料目錄再啟動一個 serve
    Then 第二個 serve 的結束碼為 1,且沒有開始監聽
    When 對同一資料目錄執行 init
    Then init 的結束碼為 1

  Scenario: 一側 init 的 token 能被另一側接受
    Given 第一實作在空的暫存資料目錄執行 init 取得 token
    When 第二實作以同一資料目錄啟動 serve
    Then 以該 token 呼叫第二實作的已驗證端點成功
    And 第二實作不印 TOKEN_NOTICE
