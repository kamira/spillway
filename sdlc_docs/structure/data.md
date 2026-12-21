# 資料結構 — Spillway

- 專案:spillway · 分支:main · 版本:v1.10(2026-12-14,CHG-20261207-05 T9:無 schema 變更;`desktop.json` 新鍵 `log_retention_days`、`log_max_file_mb`、`low_quota_notify`、`low_quota_notified`;桌面程式寫入 `access_token_sha256` 的時機;Rust 版匯入的備份;待 CHG 驗收確認) · 前版 v1.9(2026-12-08,CHG-20261207-06 T6:新增「日誌檔」節(Rust 版 `logs/`);「不定義日誌檔」改為只限 Python 版;待 CHG 驗收確認) · 前版 v1.8(2026-12-03,CHG-20261201-02 T15:無 schema 變更、無資料遷移;資料目錄鎖加 Windows `LockFileEx` 與跨 OS 限制;Rust 版 `user_version` 處理表(CHG-20261108-01 AM-14);連線設定、檔案權限與 SQLite 最低 3.35;桌面程式偏好檔 `desktop.json`;「共用資料目錄」限定為兩實作支援同一 schema 版本時;待 CHG 驗收確認) · 前版 v1.7(2026-11-08,CHG-20261108-01:無 schema 變更、無資料遷移;資料庫列入跨實作比對面,比對規則見 spec 15.8;使用者於 CHG 確認閘確認,2026-11-08) · 前版 v1.6 已確認(2026-11-08,CHG-20261107-03:無 schema 變更、無資料遷移;資料庫與資料目錄配置宣告為跨語言契約(對象為 serve 在空資料目錄建出的資料庫的正規化快照,AM-2);v2 DDL 由 `store/db.py` 搬到 `store/migrations/0002.sql`(內容逐字不變);資料目錄鎖為 `flock(2)` `LOCK_EX|LOCK_NB`;`access_token_sha256` 鍵名列為契約;不定義日誌檔;使用者於 CHG 確認閘確認,2026-11-07) · 前版 v1.5 已確認(2026-11-03,CHG-20261103-01:無 schema 變更、無資料遷移;畫面只經 `/api` 讀寫;帳本查詢與 CSV 加篩選 `min_depth`(`usage_ledger.fallback_depth >= min_depth`);讀交易 `repo.read_tx`(已在交易內時沿用外層,否則 BEGIN … ROLLBACK);使用者於 CHG 確認閘確認,2026-11-03) · 前版 v1.4 已確認(2026-11-02,CHG-20261102-02:無 schema 變更;資料目錄 `backups/`;設定匯入匯出涵蓋與不含的表、replace 的刪除範圍與保留項;使用者於 CHG 確認閘確認,2026-11-02) · 前版 v1.3 已確認(2026-11-02,CHG-20261102-01:無 schema 變更;`access_token_sha256` 的讀取方補 `/mcp/*` 的 Bearer 驗證;使用者於 CHG 確認閘確認,2026-11-02) · 前版 v1.2 已確認(2026-11-01,CHG-20261101-03:schema v2——冷卻獨立成 `cooldowns` 表、`budgets` 移除 `exhausted_until`;v1→v2 migration 的前置條件、備份與回滾;`access_token_sha256` 由 `spillway init`、serve 首次啟動、rotate 寫入;使用者於 CHG 確認閘確認,2026-11-01) · 前前版 v1.1 已確認(2026-10-30,CHG-20261030-02:`access_token_sha256` 產生時機改 M3 起、`bind_host`/`port` 鍵 M2 不讀取;使用者於 CHG 確認閘確認,2026-10-30) · v1.0 已確認(2026-10-29,使用者) · 日期:2026-12-03(UTC+0)
- 依據:docs/spec.md 第 2 節(DDL 正本)、第 3 節(YAML);sdlc_docs/structure/design.md D2、D3

**DDL 正本是 `docs/spec.md` 2.3**,本文件不重抄欄位;只記關聯、約束、列舉、設定鍵與本設計新增的部分。實作的 `store/schema.sql` 是 schema v1 基線;v2(`cooldowns` 表、`budgets` 移除 `exhausted_until`)的 DDL 在 `store/migrations/0002.sql`(CHG-20261107-03 AM-4 自 `store/db.py` 搬出,內容逐字不變),由 `store/db.py` 讀入為 `_SCHEMA_V2`、經 `MIGRATIONS` 套用,migration 後的結果必須與 spec 2.3 一致,差異走 CHG。

## 資料庫為跨語言契約(CHG-20261107-03 決策 3)

資料庫 schema 與資料目錄配置是跨語言契約:任何 spillway 實作(Python 版、Rust 版)都必須建出同一個 schema;**兩個實作支援同一 schema 版本時**,能直接開啟對方建出的資料目錄,不需要遷移(CHG-20261108-01 AM-14)。schema 版本不同時不保證可切換:Rust 版遇到它不支援的版本一律以結束碼 3 拒絕、不寫入(下方「Rust 版的 `user_version` 處理」)。遷移是單向的,切換實作前先備份資料目錄。

- **契約對象**(AM-2):serve 在**空資料目錄**建出的資料庫,經正規化後的快照——`PRAGMA user_version`、`PRAGMA journal_mode`、`sqlite_master`(type、name、tbl_name;sql 去註解並合併空白)、每張表的 `PRAGMA table_info`、`index_list`(與各索引的 `index_info`)、`foreign_key_list`。凍結黃金檔為 `tests/blackbox/golden/schema_v2.json`;`tests/blackbox/test_schema_contract.py` 以黑箱方式比對,並核對表名集合與本文件「實體 / 資料表」、spec 2.2 一致,欄、索引、外鍵與 spec 2.3 DDL 的執行結果一致;Python 版另以 `tests/contract/test_schema_python.py` 核對 `MIGRATIONS`。schema 變更必須走 CHG,並同步更新黃金檔。
- **migration**:v1 DDL 為 `store/schema.sql`(與 schema v1 的基線 commit d89118c 相同;黑箱測試用的凍結副本為 `tests/blackbox/golden/schema_v1.sql`),v2 為 `store/migrations/0002.sql`;v1 → v2 的行為(含 `spillway.db.v1.bak`)依下方「Schema 版本與 migration」,黑箱測試以 serve 啟動前用 sqlite3 建出的 v1 舊庫驗證。
- **資料目錄配置**:檔名與用途依 directory.md「資料目錄」(`spillway.db` 與 WAL 檔、`spillway.lock`、`spillway.db.v1.bak`、`backups/`、`work/`)。
- **資料目錄鎖**:`spillway.lock` 獨占、非阻塞(取不到即失敗,不等待);serve 與桌面程式持有到行程結束,init 只在執行期間持有。其他實作在同一 OS 上必須用同一種鎖,兩個實作之間才會互斥。
  - POSIX:`flock(2)`,旗標 `LOCK_EX|LOCK_NB`;鎖檔新建時權限 0600;fd 帶 close-on-exec,子行程不繼承(Python 版 `store/db.py`、Rust 版 `spillway-platform::acquire_data_dir_lock`)。
  - Windows(Rust 版,CHG-20261201-02 T8):`LockFileEx`,旗標 `LOCKFILE_EXCLUSIVE_LOCK|LOCKFILE_FAIL_IMMEDIATELY`,鎖第 0 位元組起 1 位元組;handle 不可繼承。被占用時回 `ERROR_LOCK_VIOLATION`,判為「已有實例在執行」。
  - 兩種鎖都以開檔為單位:同一行程對同一鎖檔再取一次也取不到(同行程不得重開鎖檔,AM-14)。
  - **跨 OS 限制**:WSL 內的 Python 版(`flock`)與 Windows 上的 Rust 版(`LockFileEx`)開同一個目錄時**不互斥**;不要讓兩者同時開同一資料目錄(CHG-20261201-02 已知限制)。同 OS 內的互斥由 `tests/parity/test_cross_open.py` 雙向驗證(持鎖時另一側 `serve`、`init` 結束碼 1)。
- **設定鍵名**:`settings` 的鍵名(下方「`settings` 鍵」)屬於契約;黑箱測試以字面值 `access_token_sha256` 經唯讀連線讀取 token 雜湊(決策 11)。
- **日誌檔不屬於跨語言契約**:Python 版的 serve 不在資料目錄寫日誌(Rust 版的 `logs/` 見下方「日誌檔」);輸出只到 stdout、stderr,stderr 承諾的行見 spec 14.3(其他內容不屬於契約)。
- **跨實作比對**(CHG-20261108-01,spec 15.8):parity 在情境結束時以唯讀連線比對 10 張表的全部資料列與 `PRAGMA user_version`;逐欄方式與 JSON 文字欄位的規範形式見 spec 15.8.2、15.8.3,`usage_payloads` 的寫入形式見 spec 15.8.4。兩個實作切換同一資料目錄的保證只在兩實作支援同一 schema 版本時成立;Rust 版的 `user_version` 處理表見下方「Rust 版的 `user_version` 處理」(CHG-20261108-01 決策 8、AM-14;CHG-20261201-02 寫入)。過渡期 Python 版若升 schema,Rust 版以結束碼 3 安全拒絕,該 CHG 列已知限制;差距清單清空後,schema 升版必須同一筆 CHG 帶兩邊。
- **黑箱測試的存取方式**:只可唯讀開啟資料庫檔案(`sqlite3` URI `file:…?mode=ro`,`tests/blackbox/db.read_db`);所有寫入一律經 `/api` 或測試控制介面 `/__test__/*`(spec 13)。例外(AM-2):遷移類案例可在 serve 啟動**之前**以 sqlite3 從 SQL 檔建立測試資料庫(例如 v1 舊庫、設定匯出黃金檔的種入資料;`tests/blackbox/db.build_db`)。

## 實體 / 資料表

| 表 | 主鍵 | 用途 | 回應需求 |
|----|------|------|----------|
| `deployments` | `id` | 成員 | FR-1、FR-3 |
| `deployment_tags` | (`deployment_id`, `tag`) | 成員 tag | FR-3 |
| `budgets` | `deployment_id` | 額度設定(schema v2 起不含冷卻) | FR-8 |
| `cooldowns` | `deployment_id` | 冷卻狀態(執行期狀態:`exhausted_until`、`reason`);schema v2 新增(CHG-20261101-03 決策 3) | FR-4、FR-7、FR-8 |
| `groups` | `name` | 命名選擇器 | FR-18、FR-19 |
| `routes` | `name` | 對外名稱、目標、mode、context 與預估開關 | FR-2、FR-4、FR-14 |
| `route_targets` | (`route_name`, `deployment_id`) | 手動 slot、position、effort、weight | FR-5、FR-6、FR-10 |
| `usage_ledger` | `id` | 每次嘗試(含預估與實際) | FR-7、FR-9 |
| `usage_payloads` | `ledger_id` | 請求與回應內容 | FR-14 |
| `settings` | `key` | 鍵值設定 | NFR-3 |

## 關聯

```mermaid
erDiagram
  deployments ||--o{ deployment_tags : has
  deployments ||--o| budgets : has
  deployments ||--o| cooldowns : has
  routes ||--o{ route_targets : orders
  deployments ||--o{ route_targets : "placed in"
  groups ||..o{ routes : "target.group(JSON 參照,無外鍵)"
  deployments ||..o{ usage_ledger : "deployment_id(無外鍵)"
  usage_ledger ||--o| usage_payloads : has
```

- `routes.target` 以 JSON 參照 `groups.name`,**沒有外鍵**:刪除群組時,`api.admin` 必須拒絕(仍被 route 參照)或要求先改 route——由應用層保證。
- `usage_ledger.deployment_id`、`route_name` **沒有外鍵**:成員或 route 刪除後帳本保留歷史(匯入 `replace` 也保留帳本,spec 3.1.3、3.1.10)。
- 其他關聯 `ON DELETE CASCADE`(spec 2.3);刪除成員時其 `budgets`、`cooldowns` 列一併刪除。
- 額度與冷卻分開存(CHG-20261101-03 決策 3、6):`QuotaService.mark` 只寫 `cooldowns`(單一 upsert,冷卻只延長不縮短),不再為沒有 `budgets` 列的成員建立 `type=none, window=none` 暫行列(取代 CHG-20261030-02 決策 59);`clear` 刪除 `cooldowns` 列;`PUT /api/deployments/{id}` 的 `budget: null` 只刪除 `budgets` 列。`cooldowns` 列到期後不自動刪除,保留到下次 mark 或 clear;API 只在未到期時回傳 `cooling_until`、`cooling_reason`(spec 9.2.4)。

## 索引 / 約束

- 同 `provider` 的成員數:依 spec 2.1.4,由模組 `cardinality` 決定,應用層在同一交易內檢查(design D15、spec 7.6.5);不建立部分唯一索引。`claude_cli`、`codex_cli` 宣告 single,AC-12 仍成立。
- `ix_ledger_dep_ts`:本期花費加總與 P50/P90 統計(NFR-1、NFR-2)。
- `ix_payloads_ts`:每小時清理(NFR-5)。
- 連線後 `PRAGMA journal_mode=WAL`、`PRAGMA foreign_keys=ON`(spec 2.1.1)。
- **連線設定**(兩實作相同,CHG-20261108-01 AM-14):`busy_timeout` 5000 ms(並行寫入短暫等待,不立刻 `database is locked`);`journal_mode=WAL`;`foreign_keys=ON`(每條連線明確設定,不依賴編譯預設——Rust 的 bundled SQLite 預設即開啟,Python 的不一定);autocommit(Python `isolation_level=None`、Rust rusqlite 預設),多敘述要原子時一律明確 `BEGIN IMMEDIATE`;`synchronous` 不設定,用 SQLite 預設。Rust 版在 `user_version` 為 1 或 > 2 時於切換 WAL **之前**就拒絕,不改動檔案。
- **檔案權限**:`spillway.lock` 新建時 0600(POSIX);`backups/` 目錄新建時 0700、備份檔 0600(下方「資料目錄內的設定備份」);`spillway.db`、`-wal`、`-shm` 與資料目錄本身由 SQLite 與 `mkdir` 依 umask 建立,兩實作都不另設權限。Windows 不設 ACL,沿用使用者設定檔目錄的繼承權限。
- **SQLite 最低 3.35**(v1→v2 需要 `ALTER TABLE … DROP COLUMN`)。Rust 版用 `rusqlite` 的 bundled SQLite(`libsqlite3-sys` 0.40.0,SQLite 3.54.1),開庫前檢查版本,低於 3.35 時拒絕開啟;Python 版用執行環境的 `sqlite3` 模組。
- **本設計新增**:`PRAGMA user_version` 記 schema 版本(design D3)。v1 為 M2 的 9 張表;**目前為 2**(CHG-20261101-03:新增 `cooldowns`、移除 `budgets.exhausted_until`),升級方式見下方「Schema 版本與 migration」。
- 時間欄位:UTC ISO 8601 字串,精度到秒(spec 2.1.2)。

## 狀態 / 列舉

| 欄位 | 值 |
|------|----|
| `deployments.kind` | `cli`、`api`、`local` |
| `budgets.type` | `usd`、`credit_pool`、`none` |
| `budgets.window` | `monthly`、`weekly`、`daily`、`none` |
| `cooldowns.reason` | `quota_exhausted`、`rate_limited`(與帳本 status 同名;CHECK 約束) |
| `routes.mode` | `chat`、`task` |
| `route_targets.effort` / `usage_ledger.effort` | `none`、`low`、`medium`、`high`、`max` |
| `route_targets.weight` | `high`(3)、`medium`(2)、`low`(1) |
| `usage_ledger.status` | `ok`、`error`、`quota_exhausted`、`rate_limited`、`skipped_precheck` |

成員可用性狀態機見 logical.md 流程 3。

## `settings` 鍵

| 鍵 | 型別 | 初始值 | 來源 |
|----|------|--------|------|
| `access_token_sha256` | hex 字串(SHA-256,64 個小寫字元) | 不預設;鍵名為跨語言契約(CHG-20261107-03)。寫入時機:`spillway init`(已存在時不變更,`--rotate` 才覆寫)、`spillway serve` 首次啟動且鍵不存在時(`create_app(issue_token=True)`;測試旋鈕 `SPILLWAY_TEST_NO_TOKEN=1` 時不寫入,spec 13.2)、`POST /api/settings/token/rotate`(覆寫)、Rust 桌面程式 D-6 的「產生…」「重新產生…」(覆寫;`spillway_core::token::rotate_access_token` 在 `BEGIN IMMEDIATE` 交易內只寫雜湊,舊 token 立即失效,明文只顯示在對話框,不寫日誌或 `desktop.json`,CHG-20261207-05 決策 8、9)。token 為 `secrets.token_urlsafe(32)`,明文不入庫。讀取方:`/mcp/*` 的 Bearer 驗證(M3b,`api.mcp.auth`)**每次請求**以 `settings.get_access_token_hash(conn)` 讀取並以 `hmac.compare_digest` 比對(rotate 立即生效;鍵不存在時一律 401);`/v1`、`/api` 不比對 | spec 8.1.3;design D9、D30(CHG-20261101-03 決策 14);CHG-20261102-01 決策 10 |
| `bind_host` | 字串 | `127.0.0.1`;**M2 不讀取**,綁定位址唯一來源為 `serve --host` 旗標與 settings.py 常數(design D16) | spec 9.1.1、NFR-3 |
| `port` | 整數 | `8787`;**M2 不讀取**,唯一來源為 `serve --port` 旗標與 settings.py 常數(design D16) | design D9 |
| `record_context_default` | `0`/`1` | `1` | spec 2.4.1 |
| `context_retention_days` | 整數 | `7` | spec 2.4.5 |
| `context_max_bytes` | 整數 | `262144` | spec 2.4.3 |

spec 2 要求「初始化只建表、不寫入資料列」;上表初始值由程式在讀不到鍵時套用預設,**不在建表時寫入**。access token 只在上表所列的三個時機寫入;`create_app()` 預設(測試與內嵌用法)不產生 token。

## Schema 版本與 migration(design D3、D28)

| `user_version` | 開啟時的處理 |
|----------------|--------------|
| 0(空庫) | 單一 `BEGIN IMMEDIATE` 交易內依序套用 v1、v2;不需要鎖與備份 |
| 1(已有資料) | 依下列前置條件升級到 v2 |
| 2 | 直接使用 |
| > 2 | `SchemaVersionError`,不開啟 |

v1 → v2 的內容(單一交易,CHG-20261101-03 決策 4):① 建 `cooldowns`;② 把 `budgets.exhausted_until` 非 NULL 的列搬到 `cooldowns`,`reason` 取該成員帳本最近一筆 `quota_exhausted`/`rate_limited`,找不到時記 `quota_exhausted`;③ `ALTER TABLE budgets DROP COLUMN exhausted_until`;④ `user_version = 2`;完成後 `PRAGMA foreign_key_check` 必須為空。**不刪除任何 `budgets` 列**(含決策 59 的暫行列;其語意等同無上限,擁有者可自行以 `PUT budget: null` 移除)。

升級前置條件與順序(決策 5;`store.db`、`cli._preflight`):

1. `spillway serve` 先以暫時 socket 試綁埠後關閉;失敗則不開資料庫、不 migrate,以非 0 退出(`spillway init` 不做埠檢查)。
2. 取得資料目錄鎖檔 `spillway.lock`(`fcntl.flock`,即 `flock(2)` `LOCK_EX|LOCK_NB`,非阻塞;serve 持有到行程結束,init 只在執行期間持有);取不到則不 migrate、提示已有 serve 在執行,以非 0 退出。舊版程式不使用此鎖,所以升級前必須先停止舊版 serve。
3. 唯讀 `PRAGMA foreign_key_check`:舊庫已有外鍵違反時不備份、不升級(錯誤訊息列出「子表→父表 N 列」),避免每次啟動都多一份必然失敗的備份。
4. 以 SQLite backup API 複製為 `spillway.db.v1.bak`(含尚未 checkpoint 的 WAL 內容;複製後設 `journal_mode=DELETE`,備份為單一自足檔案);已存在時加 UTC 時間戳記後綴 `.YYYYMMDDTHHMMSSZ`(同秒再加序號),一律不覆寫。備份失敗:刪除殘檔(含 `-journal`、`-wal`、`-shm`)、不 migrate、非 0 退出。
5. `BEGIN IMMEDIATE` 後重讀 `user_version`,仍為 1 才套用;失敗回滾、原檔不變,錯誤訊息含備份位置,非 0 退出。

回滾(擁有者手動):停止 serve;刪除 `spillway.db`、`spillway.db-wal`、`spillway.db-shm`;把 `spillway.db.v1.bak` 改名為 `spillway.db`;回退程式版本。v2 期間寫入的資料會遺失;v2 資料庫無法被 v1 程式開啟(`SchemaVersionError`)。

上表與升級步驟是 **Python 版**的行為。

### Rust 版的 `user_version` 處理(CHG-20261108-01 AM-14;CHG-20261201-02 T8)

Rust 版(`spillway-rs`、`spillway-desktop`)以 `include_str!` 讀入 Python 版的 `store/schema.sql`(v1)與 `store/migrations/0002.sql`(v2),不另存 DDL 副本(`spillway-core::db`)。Rust 版**不做 v1 → v2 升級**(含備份)。

| `user_version` | 開啟時的處理 |
|----------------|--------------|
| 0(空庫) | 單一 `BEGIN IMMEDIATE` 交易內依序套用 v1、v2,完成後 `PRAGMA foreign_key_check` 必須為空 |
| 2 | 直接使用 |
| 1 | 結束碼 3;不寫入,檔案逐位元組不變(在切換 WAL 之前拒絕);訊息提示先以 Python 版開啟一次完成升級(升級前備份) |
| > 2 | 結束碼 3;不寫入。不得列入差距清單 |

- 結束碼 3 為 spec 14.1 的「啟動失敗」;`spillway-desktop` 以訊息框顯示同一訊息後結束碼 3。
- v1 舊庫的升級測試(`test_v1_to_v2_migration_with_backup`)對 Rust 版列為不適用(`tests/blackbox/impl_dependent.toml`,CHG-20261201-02 X8);Rust 版拒絕 v1 由 `spillway-core` 的 `cargo test` 驗證。

## 設定匯入匯出涵蓋的資料(CHG-20261102-02,spec 3;design D38)

| 表 / 鍵 | 匯出 | merge 匯入 | replace 匯入 |
|---------|------|------------|--------------|
| `deployments`、`deployment_tags`、`budgets` | 輸出(省略預設值,spec 3.1.6) | 檔案中的成員 UPSERT(tags、budget 整筆取代) | 同 merge,另刪除檔案外的成員(外鍵串聯其 tags、budget、cooldowns、route_targets) |
| `groups` | 輸出 | UPSERT | 同 merge,另刪除檔案外的群組 |
| `routes`、`route_targets` | 輸出(`targets` 只在有手動排序時) | 檔案中的 route UPSERT,排序以檔案的 `targets` 整筆取代(未列 = 清除) | 同 merge,另刪除檔案外的 route |
| `settings`:`record_context_default`、`context_retention_days`、`context_max_bytes` | 只輸出與初始值不同的鍵 | 只覆寫檔案中出現的鍵 | 檔案中沒有的鍵以 `repo.delete_settings` 刪除(回到初始值) |
| `settings`:`access_token_sha256`、`bind_host`、`port` 與其他鍵 | **不含** | 不動 | 不動(禁止整表 DELETE settings) |
| `cooldowns` | **不含** | 不動 | 仍存在的成員保留;被刪成員的列由外鍵串聯刪除 |
| `usage_ledger`、`usage_payloads` | **不含**(spec 2.4.7) | 不動 | 不動 |

匯入的全部寫入在同一個 `BEGIN IMMEDIATE` 交易內;最終狀態檢查(route `target.group` 存在、`single` provider 至多 1 個成員)失敗或 `dry_run` 時整批回滾。`routes.target.group` 沒有外鍵,所以由最終狀態檢查保證;`route_targets` 參照的成員在寫入前檢查存在,不撞外鍵。

## 資料目錄內的設定備份

- `<資料目錄>/backups/config-<UTC yyyymmddThhmmssZ>.yaml`:`replace` 匯入(非 `dry_run`)在寫鎖內、刪除之前,以匯出格式寫入匯入前的設定;同名時加 `-2`、`-3`…,一律不覆寫。資料目錄一律取自 `db_path` 的上層目錄(不呼叫 `settings.data_dir()`)。
- 權限:目錄新建時 0700(既有目錄不收緊),檔案 0600;`backups` 是 symlink 或不是目錄時拒絕匯入(500)。
- 內容與匯出檔相同:不含 token 雜湊、冷卻、帳本、payload;以 `replace` 匯入備份即可還原設定(帳本與 payload 不在備份內,也不受還原影響)。
- 不自動清理;備份不進版控(在 repo 外的資料目錄)。
- Rust 版(`spillway-core::store::settings::apply`,桌面程式 D-6 的匯入;CHG-20261207-05 決策 13):檔名、不覆寫與內容同上,目錄由呼叫端給(桌面程式為 `<資料目錄>/backups`)。檔案以 `create_new` 建立並 `fsync`;0700/0600 只在 Unix 設定,Windows 沿用資料目錄的 ACL。匯入在備份之後失敗時,交易回滾並刪除這次寫的備份檔。先以匯出再解析確認匯入前的設定可還原,不可還原時不匯入。

## 桌面程式偏好檔 `desktop.json`(CHG-20261201-02 決策 12、T12;design D47)

Rust 桌面程式 `spillway-desktop` 自己的偏好,放在資料目錄 `<資料目錄>/desktop.json`(與 `spillway.db` 同層),**不入資料庫**、不進設定匯出檔,Python 版不讀寫。實作為 `spillway-desktop::settings`。

| 鍵 | 型別 | 預設 | 用途 |
|----|------|------|------|
| `sidebar_collapsed` | bool | `true` | 側欄摺疊成只剩圖示 |
| `last_page` | 字串 | `"overview"` | 上次所在頁面(`overview`、`members`、`routes`、`mcp`、`ledger`、`logs`、`settings`) |
| `close_to_tray` | bool | `true` | 關閉主視窗時縮到系統匣(spec 10.7.1) |
| `port` | 整數 | `8787` | 閘道埠號(命令列 `--port` 可覆寫,不寫回) |
| `log_retention_days` | 整數 | `14` | 日誌保存天數(1–365;CHG-20261207-05 決策 7、CHG-20261207-06) |
| `log_max_file_mb` | 整數 | `10` | 日誌單檔大小(MB,1–100;同上) |
| `low_quota_notify` | bool | `true` | 低額度通知開關(spec 10.7.5;CHG-20261207-05) |
| `low_quota_notified` | 物件,可省略 | 無 | 已送出低額度通知的紀錄:成員 id → 期間起點的 Unix 秒數(字串;「不重置」的額度為 `"none"`)。只在送出成功後寫入;成員刪除後項目留著無害。型別不符時當成沒有紀錄。不在 `DesktopSettings` 的具名欄位,沿用「未知鍵原樣保留」寫回(CHG-20261207-05 T10) |

- 缺檔:用預設值;第一次寫回時建立。
- 未知鍵:讀入後原樣保留,寫回時一併寫出(新版加的鍵不會被舊版刪掉)。
- 毀損(不是 JSON 物件、欄位型別錯或讀檔失敗):用預設值,且之後**一律不覆寫原檔**(留給使用者檢查或刪除)。
- 寫入先寫 `desktop.json.tmp` 再改名,不留下寫到一半的檔案。

## 日誌檔(CHG-20261207-06;spec 10.5;design D50)

Rust 版的閘道事件寫在 `<資料目錄>/logs/spillway-YYYYMMDD-NNN.jsonl`,不入資料庫。實作為 `spillway-core::store::logs`。目前只有讀取端(日誌頁)接上,寫入端由後續的協調 CHG 接上,在那之前正式程式不產生日誌檔。

| 欄位 | 型別 | 說明 |
|------|------|------|
| `v` | 整數 | 格式版本,目前為 1 |
| `ts` | 字串 | UTC,RFC 3339,毫秒 |
| `level` | 字串 | `info`、`warning`、`error` |
| `component` | 字串 | `gateway`、`router`、`mcp`、`cli`、`database`、`config` |
| `event` | 字串 | 事件代碼(`LogEvent::code`) |
| `message` | 字串 | 顯示文字,寫入前已遮罩 |
| `until` | 字串,可省略 | UTC;冷卻結束時間 |
| `ledger_id` | 整數,可省略 | `usage_ledger` 的列 id;不是外鍵,該列可能已不存在 |

- 保存:預設 14 天、單檔 10 MB;`desktop.json` 的 `log_retention_days`(1–365)與 `log_max_file_mb`(1–100)可覆寫,缺少或超出範圍時用預設值。
- 匯出檔與日誌檔格式相同,由使用者選位置;不得寫進 `logs/` 或其子資料夾。

## JSON 欄位形狀

| 欄位 | 形狀 |
|------|------|
| `deployments.provider` | 必須是某個已發現 adapter 模組 `MANIFEST.providers` 中的值;否則依 `kind` 由通用 `litellm` 模組處理(spec 7.1.1);同一 provider 能有幾個成員由該模組 `cardinality` 決定 |
| `deployments.model` | 通常取自該模組可用模型清單的 `id`(後台選單,design D13);手動輸入的值不受清單限制。可用模型清單存在模組的 `models.yaml`,**不入資料庫**,也不進匯出檔 |
| `deployments.params` | `{api_base?, timeout?, cwd?, effort_args?: [str], extra_args?: [str], signals?: {quota: regex, rate_limit: regex}, cli_overhead_tokens?: int, max_concurrency?: int}` |
| `deployments.capabilities` | `{ctx: int, tools: bool, vision: bool, efforts: [effort]}` |
| `groups.selector` | `{all: [tag], any: [tag], none: [tag]}` |
| `routes.target` | `{group: name}` 或 `{tags: {all, any, none}}` |
| `routes.tags` | `[tag]` |
