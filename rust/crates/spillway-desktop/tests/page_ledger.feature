# CHG-20261207-04 使用者故事 1–6;spec 10.3(D-5、D-9)、10.5.4、10.6、AC-25、AC-23 的帳本端
# 本檔於 CHG 草稿階段先寫行為規格。執行方式:tests/page_ledger.rs 與 tests/page_context_window.rs 為每個 Scenario 各寫一個測試,
# 並以 include_str! 讀本檔,檢查 Scenario 名稱與測試一一對應(不用 behave:桌面畫面不經 HTTP,也不新增 crate)。
# 一律使用暫存資料目錄與固定的現在時間。
Feature: 桌面程式的帳本分頁與 Context 視窗

  Scenario: 篩選條件同時套用到清單、筆數與匯出
    Given 帳本有兩個成員、兩條 route、五種結果的紀錄
    When 選擇成員、Route、結果與期間
    Then 清單只列出符合全部條件的紀錄,由新到舊
    And 「共 N 筆」等於符合條件的總筆數
    And 匯出的 CSV 資料列與符合條件的紀錄相同

  Scenario: 分頁每頁 50 筆
    Given 帳本有 120 筆符合條件的紀錄
    When 按「下一頁」兩次
    Then 顯示「共 120 筆,第 101–120 筆」且「下一頁」停用

  Scenario: 選取一列顯示請求與回應原文
    Given 一筆保存期限內、有內容的紀錄,內容含換行與標記符號
    When 選取該列
    Then Context 窗格以純文字顯示與資料庫相同的請求與回應
    And 按「複製」後剪貼簿的文字與資料庫相同

  Scenario: 已過保存期限的內容不顯示
    Given 一筆超過保存天數、但內容列尚未清理的紀錄
    When 選取該列
    Then Context 窗格顯示「已過保存期限」,不顯示請求與回應

  Scenario: 沒有記錄內容的嘗試
    Given 一筆沒有內容列的紀錄
    When 選取該列
    Then Context 窗格顯示「此次未記錄內容」

  Scenario: 其他頁帶成員與期間切到帳本
    When 其他頁以 {"deployment":"alpha","period":"7d"} 切到帳本
    Then 篩選列顯示成員 alpha 與近 7 天,其餘為全部
    And 清單只列出 alpha 自六天前當地 0 時起的紀錄

  Scenario: 其他頁帶帳本列 id 切到帳本
    Given 該列不在第一頁
    When 其他頁以 {"ledger_id":7} 切到帳本
    Then 篩選清為全部,顯示該列所在的那一頁並選取該列

  Scenario: 不合格的篩選條件不改變畫面
    When 其他頁以無法解析的字串切到帳本
    Then 原本的篩選不變,並顯示「無法套用篩選條件」

  Scenario: 在新視窗開啟並依帳本的篩選前後翻閱
    Given 帳本已篩選成員並選取其中一列
    When 按「在新視窗開啟」再按「下一筆」
    Then 視窗顯示同一篩選內較舊的下一筆與其位置「第 2 / 3 筆」
    And 帳本分頁的選取不變

  Scenario: 同時開啟多個 Context 視窗
    When 對兩筆紀錄各開一個視窗
    Then 兩個視窗各自顯示自己的紀錄,關閉其中一個不影響另一個
