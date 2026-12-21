# CHG-20261216-02 使用者故事 1–5;spec 10.3(D-1)、10.4、AC-6、AC-23
# 本檔於 CHG 草稿階段先寫行為規格。執行方式:tests/page_overview.rs 為每個 Scenario 各寫一個測試,
# 並以 include_str! 讀本檔,檢查 Scenario 名稱與測試一一對應(不用 behave:桌面畫面不經 HTTP,也不新增 crate)。
# 一律使用暫存資料目錄與固定的現在時間。
Feature: 桌面程式的總覽分頁

  Scenario: 摘要卡顯示近 24 小時請求、今日 API 花費、分流與冷卻中成員
    Given 帳本有訂閱 CLI、API、local 三類成員近 48 小時的紀錄,其中一個成員冷卻中
    When 開啟總覽
    Then 「近 24 小時請求」等於各成員近 24 小時請求數之和,小字為與前 24 小時的差
    And 「今日 API 花費」等於 API 成員自本機今日 0 時起的花費,小字為本月花費
    And 「分流到 API/local」為 API 成員與 local 成員近 24 小時請求數
    And 「冷卻中成員」為 1,小字為該成員

  Scenario: 額度表的剩餘額度與狀態與額度計算相同
    Given 有 usd 額度、credit_pool 額度、沒有額度的訂閱 CLI、沒有額度的 API、停用與冷卻中的成員
    When 開啟總覽
    Then 每列的剩餘額度、預估可用與 24h 請求與 member_quota_rows 的結果相同
    And 冷卻中的列顯示「冷卻至 HH:MM」,停用的列顯示「已停用」

  Scenario: 有花費的成員畫每日花費並標出冷卻日
    Given 成員 A 近 7 天每日有花費,第 3 天有一筆 quota_exhausted
    When 開啟總覽
    Then A 的趨勢線有 7 個點,值為每日花費
    And 第 3 天的點為冷卻標示,最後一點為當日標示
    And 日均等於 7 天花費加總除以 7

  Scenario: 沒有花費的成員畫每日請求數
    Given 成員 B 為 codex-cli,近 7 天的帳本列 cost_usd 皆為 NULL
    When 開啟總覽
    Then B 的趨勢線值為每日請求數,無資料的日子為 0
    And 日均以「次」為單位

  Scenario: 點趨勢線開啟帳本並篩選該成員近 7 天
    Given 總覽列出成員 A
    When 點 A 的趨勢線
    Then 切到帳本頁,篩選條件為成員 A、近 7 天

  Scenario: 點成員名稱開啟成員頁並選取該成員
    Given 總覽列出成員 A
    When 點 A 的名稱
    Then 切到成員頁並選取 A

  Scenario: 清除單一成員的冷卻
    Given 成員 A 冷卻中
    When 在提示列按「清除冷卻」
    Then A 的冷卻被清除,狀態變為「可用」,提示列消失
    And 顯示「已清除 A 的冷卻」

  Scenario: 清除所有冷卻
    Given 成員 A、C 冷卻中
    When 按工具列的「清除所有冷卻」
    Then A、C 的狀態都變為「可用」,「清除所有冷卻」停用

  Scenario: 閘道寫入帳本後總覽自動更新
    Given 總覽正在顯示
    When 另一個連線寫入一筆帳本列
    Then 總覽在下一次事件後重新查詢,近 24 小時請求加 1

  Scenario: 暫停與恢復閘道
    Given 閘道執行中
    When 按工具列的「暫停閘道」
    Then 閘道暫停,按鈕變為「恢復閘道」
    When 按「恢復閘道」
    Then 閘道恢復,按鈕變為「暫停閘道」

  Scenario: 沒有成員時顯示空狀態
    Given 資料庫沒有成員
    When 開啟總覽
    Then 額度表顯示「尚未加入成員」與「前往成員」,摘要卡為 0 或 —
