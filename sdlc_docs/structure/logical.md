# 邏輯結構 — Spillway

- 專案:spillway · 分支:main · 版本:v1.23(2026-12-18,CHG-20261218-03:中文名「分洪道」、用語「分流」,邏輯不變) · 前版 v1.22(2026-12-18,CHG-20261218-01 T6:外殼功能表的其餘項目(`menu-action` 分派,有對話框的經 `navigate` 交給分頁);`LogSink::set_policy`;設定匯入與 token 重新產生寫入日誌;登出時等日誌寫完;待 CHG 驗收確認) · 前版 v1.21(2026-12-17,CHG-20261207-05 T9:`spillway-core::store::settings`(context 設定、YAML 匯出與匯入);`spillway-desktop` 的 D-6 接上登入啟動、暫停與低額度通知,D-7 選單;待 CHG 驗收確認) · 前版 v1.20(2026-12-16,CHG-20261216-02 T6:`store::ledger` 加總覽的每日彙總與摘要、`store::members` 加清除冷卻、桌面總覽頁;待 CHG 驗收確認) · 前版 v1.19(2026-12-16,CHG-20261216-01 T5:`spillway-core::store` 加 `log_sink`(日誌寫入執行緒);桌面與 `spillway-rs serve` 寫閘道與資料庫事件;待 CHG 驗收確認) · 前版 v1.18(2026-12-09,CHG-20261207-04 T8:`spillway-core::store` 加 `ledger`、桌面帳本頁與 Context 視窗;待 CHG 驗收確認) · 前版 v1.17(2026-12-14,CHG-20261208-03 T3:`spillway-platform` 加 `foreground`;`spillway-desktop` 加 `bring_to_front`(design D56);待 CHG 驗收確認) · 前版 v1.16(2026-12-09,CHG-20261208-02 T4:`spillway-platform` 加 `notify`、`SessionEndWatcher`;`spillway-http` 加暫停旗標;`spillway-desktop` 的閘道可暫停;待 CHG 驗收確認) · 前版 v1.15(2026-12-08,CHG-20261207-01 T8:`spillway-core::store::members` 與 D-2 成員頁,`spillway-desktop` 開始使用 `credentials`;待 CHG 驗收確認) · 前版 v1.14(2026-12-09,CHG-20261207-02 T7:`spillway-core::store::routes` 與 D-3 控制器;待 CHG 驗收確認) · 前版 v1.13(2026-12-08,CHG-20261207-06 T6:`spillway-core::store` 加 `logs`(日誌檔)、`spillway-desktop` 加日誌頁的讀檔執行緒;待 CHG 驗收確認) · 前版 v1.12(2026-12-08,CHG-20261207-03 T7:`spillway-core::store` 加 `mcp`;`spillway-desktop` 的 D-4 控制器讀寫專案資料夾的設定檔;待 CHG 驗收確認) · 前版 v1.11(2026-12-07,CHG-20261207-07 T4:`spillway-core` 加 `quota`、`spillway-platform` 加 `dialogs`、`spillway-desktop` 加 `dialogs` 與離開前攔截;待 CHG 驗收確認) · 前版 v1.10(2026-12-04,CHG-20261204-01 T6:`spillway-desktop` 加分頁控制器與資料服務執行緒、`spillway-core` 加 `store`;待 CHG 驗收確認) · 前版 v1.9(2026-12-03,CHG-20261201-02 T15:新增「Rust 版模組」——六個 crate 的職責與相依方向(`spillway-rs`、`spillway-desktop` → `spillway-http` → `spillway-core` → `spillway-platform`;桌面程式另直接用 `spillway-platform`;`spillway-desktop-e2e` 經 UIA 驅動桌面執行檔);待 CHG 驗收確認) · 前版 v1.8(2026-11-08,CHG-20261108-01:相依方向註明本文描述 Python 版,跨實作只規範對外行為;使用者於 CHG 確認閘確認,2026-11-08) · 前版 v1.7 已確認(2026-11-08,CHG-20261107-03:新增介面層 `api.test_control`(測試控制介面 `/__test__/*`,僅測試模式);`cli` 讀取測試旋鈕並以明確參數交給 `app`;相依方向補控制介面的掛載條件;使用者於 CHG 確認閘確認,2026-11-07) · 前版 v1.6 已確認(2026-11-03,CHG-20261103-01:`web` 改為靜態檔(`spillway.web`)+ `/api`,Python 端只依賴 Starlette;新增 `api.http_headers`(安全標頭);`api.admin` 子模組 `config_http`(原名 `config_io`)與畫面用的讀取端點,依賴加 `api.mcp.catalog`(單向)與 `routing.static_plan`;`configio` 使用 `clock.utc_strftime`;流程「匯入確認」與「畫面載入」;使用者於 CHG 確認閘確認,2026-11-03) · 前版 v1.5 已確認(2026-11-02,CHG-20261102-02:應用層 `configio`(依賴只有 `store`、`domain`、`clock`、`yaml`)、介面層 `api.admin.config_file`(檔案模型與 parse)與 `api.admin.config_io`(匯入匯出端點)、帳本 CSV、設定總覽、`settings` 的環境變數名常數;設定匯入匯出流程與帳本 CSV 串流;`web` 改屬 M4b;使用者於 CHG 確認閘確認,2026-11-02) · 前版 v1.4 已確認(2026-11-02,CHG-20261102-01:`api.mcp`(MCP server、`mcp-stdio` 的 `api.mcp.bridge`、`mcp_catalog`)、`api.host_origin`、`api.drain`、`api.admin.mcp_config`(取代原 M4 的 `mcpconf`)、`quota.member_quota_rows`、`adapters.base.cli_common`;MCP 請求、`list_changed`、停機期滿流程;畫面數 8;使用者於 CHG 確認閘確認,2026-11-02) · 前版 v1.3 已確認(2026-11-01,CHG-20261101-03:`adapters.base.cli_runner`、`adapters.base.cli_prompt`、`claude_cli`/`codex_cli` 模組、`cli` 的 `init` 與停機、Router 的 CLI 守門與停機旗標、冷卻改存 `cooldowns`、`settings` 讀寫 token 雜湊;使用者於 CHG 確認閘確認,2026-11-01) · 前前版 v1.2 已確認(2026-11-01,CHG-20261101-02:`api.admin` 改為套件、新增 `api.deps`、`routing.outcome`、`adapters.base.api_adapter`、SQL 只在 store、LiteLLM 相關 logger 的 INFO 下限;使用者於 CHG 確認閘確認,2026-11-01) · v1.1 已確認(2026-10-30,CHG-20261030-02) · v1.0 已確認(2026-10-29,使用者) · 日期:2026-12-04(UTC+0)
- 依據:sdlc_docs/ai-guideline.md v1.11;docs/spec.md;knowledge DIR-5

## 分層 / 模組

| 層 | 模組 | 職責 | 依賴 | 回應需求 |
|----|------|------|------|----------|
| 介面層 | `api.openai` | `/v1/chat/completions`、`/v1/models`;回應 header(帳本由 Router 寫入,本模組只做 HTTP 轉換) | `routing`、`effort`(`normalize_effort`)、`api.deps`、`store`(`/v1/models` 讀清單)、`redact`(503 訊息防線)、`domain` | FR-2、FR-13 |
| 介面層 | `api.admin`(套件) | `/api/*` 管理端點(CRUD、order、dry-run、estimate、ledger 與帳本 CSV、config 匯入匯出〔M4a〕、settings 與設定總覽〔M4a〕、`/api/adapters` 模組與可用模型)。子模組(CHG-20261101-02 決策 9):`common`(錯誤工具、`_AdminRoute`、`router` 本體、共用 helper)、`models`(成員、群組、route 的請求 body 模型,含憑證掃描與 `validate_signals` 的 validator)、`secrets`(憑證鍵名與值樣式掃描,design D26)、`deployments`(含 test-call)、`groups`、`routes`(含 order)、`planning`(dry-run、estimate)、`ledger`(含 `GET /api/ledger/export.csv`,M4a,design D39)、`settings`(含 `GET /api/settings`,M4a,design D40)、`dashboard`、`adapters`、`mcp_config`(`GET /api/mcp/config`,M3b,design D36)、`config_file`(設定檔的 Pydantic 檔案模型與 `parse(text) -> configio.ConfigPlan`,組合 `models` 的請求模型,M4a,design D38)、`config_http`(原名 `config_io`,CHG-20261103-01 決策 21 ② 更名;`GET /api/config/export`、`POST /api/config/import`,M4a,design D38);M4b 新增畫面用的讀取端點 `POST /api/groups/preview`(`groups`)、`GET /api/routes/{name}/effective-order`(`routes`)、`GET /api/mcp/catalog`(`mcp_config`),並在 `dashboard` 加 `daily_spend_7d`、`ledger` 加 `min_depth`(design D43);422 一律經 `common.invalid(path, reason)`;`__init__` 組 `router`(`__all__ == ["router"]`);logger 名稱一律 `spillway.api.admin` | `store`、`routing`(含 `static_plan`,M4b)、`effort`(`normalize_effort`)、`api.deps`、`estimate`、`quota`、`ledger`、`credentials`、`redact`、`domain`、`clock`、`settings`、`configio`(M4a)、`adapters.base`;`api.mcp.catalog`(M4b:`mcp_config` 經 `mcp_catalog` 提供 `GET /api/mcp/catalog`,單向,`api.mcp` 不引用 `api.admin`);`mcp_config` 另用 `jinja2` 與 `templates/mcp/`;route、群組、order 寫入後經 `app.state.mcp_events.changed()` 通知 MCP(commit 之後) | FR-13、FR-19、FR-21、FR-24、FR-26 |
| 介面層 | `api.deps` | API 層的連線取得 `request_conn(request)`:每次呼叫以 `request.app.state.conn_factory()` 開一條、離開 `with` 時關閉(design D27);`api.openai` 與 `api.admin` 共用 | —(只用標準庫 `sqlite3`;連線工廠由 `app` 注入於 `app.state`) | FR-13 |
| 介面層 | `api.host_origin`(M3b) | 全端點 Host/Origin 檢查,純 ASGI、最外層(design D33) | `api`(錯誤格式) | FR-18;NFR-3 |
| 介面層 | `api.http_headers`(M4b) | `SecurityHeadersMiddleware`:依路徑補安全標頭,純 ASGI;`/`、`/ui` 加 CSP(含 Trusted Types)、nosniff、`no-referrer`、COOP、CORP、`no-cache`,`/api` 加 `no-store` 與 nosniff,`/v1`、`/mcp` 不碰;位於 HostOrigin 之內(design D42) | —(只用 `starlette.types`) | FR-20;NFR-4 |
| 介面層 | `api.test_control`(CHG-20261107-03,**僅測試模式**) | 測試控制介面 `/__test__/*`(spec 13):時鐘、rng 回報、帳本與內容種入、冷卻覆寫、成員 `params` 的損壞狀態、保存清理(含 STEPPED `tick`)、健康快取、CLI 名額、MCP session 串流狀態;`make_router(rng_seed=…)` 只在 `create_app(test_control=True)` 時以 `include_in_schema=False` 掛載,本模組不讀 `os.environ`(design D44) | `api`(錯誤格式)、`api.deps`(`request_conn`)、`api.mcp.sdk_compat`(`get_stream_open`)、`routing.filter`(`max_concurrency`)、`store`(`repo`、`db` 的種入函式與交易)、`clock`(`FakeClock`、時間格式);執行期狀態經 `app.state`(`clock`、`retention`、`router.health_cache`、`cli_runner`) | —(測試用;CHG-20261107-03 決策 2,knowledge DIR-5) |
| 介面層 | `api.mcp`(套件,M3b) | `/mcp/<group>` Streamable HTTP(`auth.McpEndpoint`:depth → Bearer → 停機 → 群組、session 綁群組);`server.SpillwayServer`、`McpRuntime`(每次 lifespan 新建 session manager 與持有 task)、停機掛鉤;`tools`:`ask`/`list_routes`/`quota_status`;`events.McpEvents`(`list_changed`);`catalog.mcp_catalog`(UI-8 資料來源);`sdk_compat`(SDK 私有屬性的唯一存取點)(design D6、D9、D34、D37) | `routing`(`Router.route`、`members_of`、`OrderPlanner`;M4b 起 `list_routes` 經 `static_plan`)、`api.drain`、`quota`(`member_quota_rows`)、`store.repo`、`settings`(token 雜湊)、`redact`、`domain`、`mcp` SDK;不引用 `api.admin` 內部、不直接呼叫 adapter | FR-18、FR-26 |
| 介面層 | `api.mcp.bridge`(M3b) | `spillway mcp-stdio`:stdio ↔ `http://127.0.0.1:<port>/mcp/<group>` 轉送、錯誤對應層、結束碼 0/1/2/3/130,`SPILLWAY_DEPTH` → header(design D35) | 只經 HTTP 呼叫閘道(`mcp` SDK 用戶端與 stdio、`httpx`);不開資料庫、不 import 應用層 | FR-18 |
| 介面層 | `api.drain`(M3b) | `run_until_drain`(停機期滿取消子 task、回 `Drained`)、`ShutdownHooks`、`CANCELLED_DRAIN_TIMEOUT`(design D31) | `adapters.base`(停機常數) | FR-13、FR-18 |
| 介面層 | `web`(`spillway.web`,M4b) | 8 個畫面與首次設定精靈:靜態檔(`src/spillway/web/static/` 的 HTML、CSS、ES module JS,不經建置、不用模板)+ `/api`——瀏覽器以同源 `fetch` 呼叫 `/api/*` 取得全部資料(UI-8「API 參考」經 `GET /api/mcp/catalog`);Python 端 `mount_web(app)` 只以 `StaticFiles` 掛 `/ui`、純 ASGI 檔案過濾、`/` 轉址(design D41) | Python 端只依賴 Starlette(`StaticFiles`)與標準庫;瀏覽器端只經 HTTP 呼叫 `api.admin`(不 import 任何 spillway 模組) | FR-20、FR-22、FR-24、FR-26 |
| 介面層 | `cli` | `spillway serve`(M2;M3a 加啟動前置檢查 `_preflight`——埠試綁、取得 `spillway.lock`——與 graceful shutdown,design D28、D31)、`spillway init [--rotate]`(M3a:資料目錄、`work/claude`、`work/codex`、migration、存取 token,design D30)、`spillway mcp-stdio --group <g> [--port]`(M3b,design D35);serve 停用 sse-starlette auto-drain、第一個訊號觸發 `shutdown_hooks` 並排定 `drain_expired`、Ctrl-C 結束碼 130(M3b,design D31);serve 讀 `SPILLWAY_TEST_CONTROL` 與啟動期測試旋鈕、測試模式的資料目錄檢查(結束碼 2)、`SPILLWAY-LOG` handler(CHG-20261107-03,design D44) | `app`、`settings`、`store`(`db.connect`、資料目錄鎖)、`adapters.base`(`CLI_WORK_SUBDIRS`、`TEST_CONTROL_ENV_NAMES`)、`api.test_control`(`parse_time`)、`api.drain`(`CANCELLED_DRAIN_TIMEOUT`)、`api.mcp.bridge`〔延遲 import〕 | FR-17、FR-18 |
| 應用層 | `routing` | 請求解析 → 候選篩選 → 順序決定 → slot 內選擇 → 呼叫與 fallback;回傳型別(`RouteOutcome`、`AttemptInfo`、`Plan`、`PlanSlot`、`PlanEntry`、`PlanExcluded`)在 `routing.outcome`(CHG-20261101-02 決策 10,`spillway.routing` 與 `routing.router` 轉匯出);健康快取失效 `Router.invalidate_health`;CLI 成員的併發名額篩選(`concurrency_full`)與共用守門 `Router.cli_attempt`(停機拒絕、取名額、成員 env 憑證移除與遮罩;管理 API test-call 也經它)、停機旗標 `shutting_down`(CHG-20261101-03,design D29、D31);靜態順序計畫 `routing.static_plan`(純函式,`effective-order` 與 MCP `list_routes` 共用,M4b,design D43) | `quota`、`estimate`、`effort`、`adapters`、`ledger`、`store`、`credentials`(當次憑證值作遮罩用)、`redact`、`domain`、`clock` | FR-2–FR-7 |
| 應用層 | `quota` | 計算期間、剩餘額度與比例(讀 `budgets`)、冷卻設定與清除(讀寫 `cooldowns`,schema v2;上游訊號判定已移至 `adapters.base` 的 `classify`);成員額度列的共用推導 `member_quota_rows`(`/api/dashboard` 與 MCP `quota_status` 共用,M3b) | `store`、`clock` | FR-8 |
| 應用層 | `estimate` | token 與花費預估(P50/P90) | `store`、`adapters.base`(`model_string`、`load_litellm`)、LiteLLM | FR-9 |
| 應用層 | `effort` | 五級 effort 的來源優先序與降級;`normalize_effort`、`InvalidEffort`(CHG-20261101-02 決策 8) | `domain` | FR-10 |
| 應用層 | `ledger` | 每次嘗試寫入 `usage_ledger`;context 記錄(截斷、遮罩)與保存清理 | `store`、`redact`、`clock` | FR-7、FR-14 |
| 應用層 | `configio`(M4a) | 設定檔格式(design D38):匯出 `dump`、嚴格 YAML 解析 `load_yaml`、單一交易套用 `apply`(merge/replace、`dry_run`、寫鎖內備份、最終狀態檢查、`privileged`);**不可** import `spillway.api*`(`tests/unit/test_configio_dump.py` 以 `sys.modules` 檢查),HTTP 轉換與檔案模型驗證在介面層 `api.admin.config_file`/`config_http`;M4b 起 `privileged` 含既有成員的 `provider` 變更(`is_privileged_change`) | `store`(經 `store.repo`,不寫 SQL)、`domain`、`yaml`、標準庫、`clock`(只用 `utc_strftime` 產生檔名,M4b;時間由呼叫端以 `now` 傳入);cardinality 由呼叫端以 `cardinality_of` 傳入(不 import `adapters`) | FR-21 |
| 整合層 | `adapters.base` | `Adapter` 介面、`AdapterContext`、`AdapterManifest`、自動發現的註冊表、上游訊號歸類 `classify`、effort 上游值轉換 `effort_to_upstream`、共用 LiteLLM 呼叫 `litellm_call`、local 健康探測 `probe_http`(httpx)、經 LiteLLM 呼叫上游的共用 adapter 基底 `api_adapter.LiteLLMApiAdapter`(CHG-20261101-02 決策 11)、子行程執行器 `cli_runner.CliRunner`(M3a:獨立 process group、逾時/取消/停機殺 group、併發名額計數 `try_acquire`/`release`/`in_flight`、`extra_env_remove`、`terminate_all`/`kill_all_sync`;design D29、D31)、messages 轉 CLI prompt 的單一實作 `cli_prompt.messages_to_prompt`(M3a;spec 7.5.1);兩個 CLI 模組共用的輔助函式 `cli_common`(`cli_cwd`、`head`/`tail`、`nonneg_int`、`CLI_WORK_SUBDIRS`;M3b);子行程禁用規則 `contract.layering_violations` | `clock`、`domain`(憑證解析器經 `AdapterContext` 注入,不 import `credentials`;資料目錄經 `AdapterContext.data_dir` 注入) | FR-11、FR-15、FR-16、FR-17 |
| 整合層 | `adapters.<module>` | 一種 AI、一種接入方式一個模組:訂閱 CLI(claude_cli、codex_cli;M3a,只經 `AdapterContext.cli_runner` 起子行程,固定附加隔離旗標)、API(anthropic_api、openai_api)、通用後備(litellm);各宣告唯一或多個;各帶 manifest(effort 對應、訊號預設、能力預設)與可用模型清單 | 只依 `adapters.base` | FR-12、FR-15、FR-16、FR-23 |
| 基礎層 | `domain` | 跨層共用的值物件:`Deployment`、`Budget`、`ChatRequest`、`CallResult`(CHG-20261030-02 審查修正;`adapters.base` 轉匯出);共用常數 `KINDS`、`CLOUD_KINDS`、`CALL_STATUSES`、`LEDGER_STATUSES`、`COOLING_STATUSES`、`STATUS_SKIPPED_PRECHECK`(CHG-20261101-02 決策 6) | — | FR-1、FR-11 |
| 基礎層 | `store` | SQLite 連線(WAL、外鍵)、schema 建立與版本、各表存取;連線取得 `db.ConnSource` / `db.use_conn`(不關閉連線,design D27);全專案唯一放 SQL 的位置 | `domain`、`clock` | FR-1 |
| 基礎層 | `credentials` | 解析 `credential_ref`(`env:`、`keyring:`) | — | FR-1、NFR-4 |
| 基礎層 | `redact` | 疑似金鑰遮罩規則(已解析的憑證值由呼叫端以 `extra_secrets` 傳入);共用實例 `REDACTOR` | — | FR-14、NFR-4 |
| 基礎層 | `clock` / `rng` | 可注入的時間與亂數來源;檔名時間戳記 `utc_strftime`、`utc_stamp`(M4b,CHG-20261103-01 決策 21 ⑤) | — | AC-4、AC-14、AC-17、NFR-5 |
| 基礎層 | `settings` | 資料目錄、埠號、綁定位址(M3 仍只允許 127.0.0.1);存取 token 的產生、雜湊與讀寫(M3a:`ensure_access_token`、`rotate_access_token`,design D30);環境變數與 header 名稱的單一定義 `TOKEN_ENV`、`DEPTH_ENV`、`DEPTH_HEADER`(M4a,design D35;adapters 保留字面值,由合約測試核對);版本字串單一定義 `package_version()`(M4b,`GET /api/settings` 與 MCP `serverInfo.version` 共用) | `store`(`repo.get_setting`/`set_setting`、`transaction`;M3a 起);`store` 不可反向 import 本模組 | NFR-3 |

## 架構圖

```mermaid
flowchart TD
  subgraph 介面層
    OAI[api.openai]
    ADM[api.admin<br/>套件]
    DEP[api.deps]
    HO[api.host_origin<br/>最外層]
    MCPS[api.mcp<br/>M3b]
    BR[api.mcp.bridge<br/>mcp-stdio]
    DRN[api.drain]
    WEB[web<br/>靜態檔 + /api<br/>M4b]
    HH[api.http_headers<br/>安全標頭 M4b]
    TC[api.test_control<br/>/__test__ 僅測試模式]
    CLI[cli]
  end
  subgraph 應用層
    RT[routing]
    QT[quota]
    ES[estimate]
    EF[effort]
    LG[ledger]
    CIO[configio<br/>M4a]
  end
  subgraph 整合層
    AD[adapters.base<br/>registry · manifest · AdapterContext<br/>classify · effort_to_upstream · litellm_call<br/>CliRunner〔M3a〕]
    AM2[adapters.claude_cli<br/>訂閱 · single · M3a]
    AM3[adapters.codex_cli<br/>訂閱 · single · M3a]
    AM4[adapters.anthropic_api<br/>API · multiple]
    AM5[adapters.openai_api<br/>API · multiple]
    AM1[adapters.litellm<br/>通用後備 · multiple]
    AMN[adapters.＜新模組＞]
  end
  subgraph 基礎層
    ST[store]
    CR[credentials]
    RD[redact]
    CK[clock / rng]
    SE[settings]
  end

  WEB -. 瀏覽器 fetch /api .-> ADM
  ADM -. GET /api/mcp/catalog:mcp_catalog .-> MCPS
  HO --> HH -.-> WEB & ADM
  BR -. HTTP .-> MCPS
  HO --> OAI & ADM & MCPS
  HO -. 只在 SPILLWAY_TEST_CONTROL=1 掛載 .-> TC
  TC --> RT & ST & CK
  CLI --> HO
  CLI --> DRN
  CLI --> BR
  CLI -->|init · 鎖 · migration| ST
  CLI --> SE
  OAI --> RT
  OAI & ADM --> DEP
  DEP -. conn_factory .-> ST
  MCPS --> DRN --> RT
  OAI --> DRN
  MCPS --> RT & QT & ST
  ADM -. commit 後 changed() .-> MCPS
  ADM --> RT & ES & QT & CIO & ST
  ADM -->|模組與可用模型| AD
  RT --> QT & ES & EF & AD & LG & ST & CK
  MCPS -->|list_routes:static_plan| RT
  QT --> ST & CK
  ES --> ST
  LG --> ST & RD & CK
  CIO --> ST
  AD --> CR & CK
  AD -. 啟動時自動發現 .-> AM1 & AM2 & AM3 & AM4 & AM5 & AMN
  AM1 & AM2 & AM3 & AM4 & AM5 & AMN --> AD
  EF -. 讀 manifest.effort_map .-> AD
  RD --> CR
  SE -. M3 讀 settings 表 .-> ST

  AM1 & AM2 & AM3 & AM4 & AM5 & AMN ==> UP[(上游:claude / codex CLI、雲端 API、local 端點)]
```

## 主要流程

### 流程 1:一次 `/v1/chat/completions` 呼叫(含 fallback)

```mermaid
sequenceDiagram
  participant C as 客戶端
  participant O as api.openai
  participant R as routing
  participant Q as quota
  participant E as estimate
  participant A as adapter
  participant L as ledger
  C->>O: POST model=review
  O->>R: resolve(model)
  alt local/ 前綴
    R->>A: 直接呼叫該 local 成員(無 fallback)
  else route / model_name
    R->>R: 候選篩選(enabled、能力、mode、CLI 併發名額、健康)
    R->>Q: 剩餘額度(budgets)、冷卻(cooldowns)
    R->>E: 預估(budget_precheck 時比較 P90)
    R->>R: 順序決定(手動 slot 或預設層級)
    loop 每個 slot,slot 內加權選雲端,再依 position 試 local
      opt cli 成員
        R->>R: cli_attempt:停機或名額已滿則排除(不寫帳本、換下一位),否則設 extra_env_remove
      end
      R->>A: call(dep, req, effort)
      A-->>R: CallResult
      R->>L: 寫一列 usage_ledger(+ payload)
      alt quota_exhausted / rate_limited
        R->>Q: mark:寫 cooldowns(exhausted_until、reason)
      end
    end
  end
  R-->>O: 成功結果 或 no_candidate
  O-->>C: 200 + X-Spillway-Served-By / Slot / Est-Cost,或 503
```

錯誤路徑:找不到 route → 404 `route_not_found`;全部 slot 失敗 → 503 `no_candidate`,body 列每次嘗試。停機中(`shutting_down`)不開始新嘗試,回 503 `no_candidate`(excluded 原因 `shutting_down`);停機期滿被取消的嘗試寫帳本 `error="shutdown"`(design D31)。

### 流程 2:MCP 請求(`/mcp/<group>`)與 `ask`

```mermaid
sequenceDiagram
  participant T as AI 工具(HTTP)或 mcp-stdio
  participant H as api.host_origin
  participant E as api.mcp McpEndpoint
  participant S as SDK session manager / SpillwayServer
  participant D as api.drain
  participant R as routing
  T->>H: POST/GET/DELETE /mcp/coding
  H-->>T: 403 host_not_allowed / origin_not_allowed(不符時)
  H->>E: 通過
  E-->>T: 403 recursion_blocked(任一 X-Spillway-Depth 非 0)
  E-->>T: 401 unauthorized + WWW-Authenticate: Bearer(token 雜湊每次從資料庫讀)
  E-->>T: 503 shutting_down(停機中或 lifespan 外)
  E-->>T: 404 not_found(開新 session 而群組不存在且不是 all)
  E->>S: 設 scope user(spillway-group:coding)與 spillway.group
  S-->>T: 404 JSON-RPC(同一 session id 改打別的群組;SDK 產生)
  S->>S: tools/list:依本群組產生工具定義,登記 session(McpEvents)
  S->>S: tools/call ask:依本群組自行驗證(validation_error)
  S->>D: run_until_drain(app, Router.route(route:review))
  D->>R: 子 task(登記 drain_tasks)
  R-->>D: RouteOutcome
  D-->>S: RouteOutcome 或 Drained
  S-->>T: structuredContent {text, served_by, slot, cost_usd, …} 或 CallToolResult(isError) error.code
```

遞迴防護的防線:

```mermaid
flowchart LR
  T[AI 工具] -->|HTTP 或 mcp-stdio:SPILLWAY_DEPTH → X-Spillway-Depth| M[api.mcp /mcp/group]
  M -->|X-Spillway-Depth ≠ 0| X[403 recursion_blocked;mcp-stdio 回 data.code、結束碼 3]
  M -->|深度 0 或未帶| R[routing]
  R --> A[claude-cli adapter]
  A -->|子行程:SPILLWAY_DEPTH=1、--strict-mcp-config、清除 API 金鑰與改道變數(design D29)| CC[claude -p]
  CC -.不載入任何 MCP(實際有效的防線 B2).-x M
```

真實工具通常不把 `SPILLWAY_DEPTH` 傳給它啟動的 stdio server,所以 `mcp-stdio` 的 depth 轉送在真實環境多半不生效;實際有效的遞迴防線是 CLI 子行程不載入任何 MCP(design D29、D35)。

### 流程 2a:`tools/list_changed`

```mermaid
sequenceDiagram
  participant U as 管理 API 呼叫端
  participant A as api.admin(routes / groups)
  participant V as app.state.mcp_events
  participant S as 已登記的 MCP session
  U->>A: POST/PUT/DELETE route、group,或 PUT/DELETE order
  A->>A: 交易 commit
  A->>V: tools_changed(request) → changed()(同步,立即返回)
  A-->>U: 回應(不等通知)
  V-)S: 每個 session 一個背景 task:send_tool_list_changed()(上限 2 秒)
  Note over S: 只有開啟 GET 通知串流的 session 收得到;其他 session 下次 tools/list 取得新清單
  S->>S: 用戶端重取 tools/list(依本群組重算)
```

### 流程 2b:停機期滿(serve 收到 SIGTERM/SIGINT)

```mermaid
sequenceDiagram
  participant G as _GracefulServer(cli)
  participant H as shutdown_hooks
  participant M as api.mcp
  participant D as run_until_drain
  participant L as lifespan
  G->>G: shutting_down = True;uvicorn 停止接新連線
  G->>H: call_soon_threadsafe(fire)
  H->>M: close_standalone_sse_stream()(只關 GET 通知串流;POST 照常)
  G->>G: call_later(max(g*0.5, g-1.5)) → drain_expired.set
  D->>D: cancel → 0.2 秒 → 再 cancel(CliRunner SIGKILL)→ 至多 0.5 秒
  D-->>M: Drained → ask:isError shutting_down;/v1:503 shutting_down
  G->>G: 寬限期滿:取消 server_state.tasks;有限等待(8 秒)server_state.tasks 與 drain_tasks
  G->>L: lifespan 關閉:1 停 manager 持有 task → 2 等 drain_tasks → 3 retention.stop → 4 terminate_all
  G->>G: 重送訊號;SIGINT 時 main 捕捉 KeyboardInterrupt → 結束碼 130
```

### 流程 2c:設定匯入匯出(M4a)

```mermaid
sequenceDiagram
  participant U as 擁有者 / UI-7(M4b)
  participant IO as api.admin.config_http
  participant F as api.admin.config_file
  participant C as configio
  participant S as store.repo
  U->>IO: GET /api/config/export
  IO->>S: read_snapshot:舊列 params/capabilities 憑證掃描(命中 → 422,只列位置)
  IO->>C: dump(conn)
  C-->>U: YAML(attachment、no-store、nosniff)
  U->>IO: POST /api/config/import?mode=merge|replace[&dry_run=true](application/yaml)
  IO->>IO: Content-Type、1 MiB 串流上限、utf-8-sig
  IO->>F: parse(text)
  F->>C: load_yaml(嚴格 loader)
  F->>F: ConfigFileIn 驗證、群組名、route 名、重複 id
  F-->>U: 422 validation_error(全部錯誤,上限 20,不回顯值)
  F-->>IO: ConfigPlan
  IO->>C: apply(conn, plan, mode, cardinality_of, backup_dir, now, dry_run)
  C->>S: BEGIN IMMEDIATE
  C->>C: targets 參照檢查 → replace:dump 寫 backups/(0600)→ UPSERT → replace:刪除檔案外實體與 context 鍵 → 最終狀態檢查
  alt 失敗
    C->>S: ROLLBACK(並移除本次備份)
    C-->>U: 422 / 409 provider_single / 500 internal_error
  else dry_run
    C->>S: ROLLBACK
    C-->>U: 200 {dry_run: true, 計數, backup: null, privileged}
  else 成功
    C->>S: COMMIT
    IO->>IO: 逐 id Router.invalidate_health、tools_changed 一次
    IO-->>U: 200 {mode, created, updated, deleted, backup, privileged}
  end
```

### 流程 2d:帳本 CSV 串流(M4a)

```mermaid
sequenceDiagram
  participant U as 擁有者 / UI-6(M4b)
  participant L as api.admin.ledger
  participant G as async generator(事件迴圈執行緒)
  participant S as store.repo
  U->>L: GET /api/ledger/export.csv?篩選
  L->>S: request_conn 內 count_ledger(> 100,000 → 422)
  L-->>U: _ClosingStreamingResponse(text/csv、BOM)
  G->>G: conn_factory() 自開連線
  loop 每批 1000 列
    G->>S: iter_ledger(BEGIN 讀交易、fetchmany、LIMIT)
    G-->>U: CSV 列(str 欄位注入防護)
    G->>G: await asyncio.sleep(0)
  end
  G->>G: finally:關閉連線(用戶端中斷時由回應類別 aclose())
```

### 流程 2e:畫面載入(M4b)

```mermaid
sequenceDiagram
  participant B as 瀏覽器
  participant H as api.host_origin
  participant S as api.http_headers
  participant W as spillway.web(StaticFiles + 檔案過濾)
  participant A as api.admin
  B->>H: GET /
  H->>S: 通過(Host 與 Origin 檢查)
  S-->>B: 302 /ui/(帶 CSP 等標頭)
  B->>W: GET /ui/、/ui/assets/js/*.js
  W-->>B: 靜態檔(點檔、非 html/css/js、穿越 → 404;只允許 GET、HEAD)
  B->>A: fetch /api/settings(同源;Origin 通過)
  A-->>B: JSON(Cache-Control: no-store)
  alt first_run 且沒有 ?skip_wizard=1
    B->>B: navigate("/ui/wizard.html", {replace: true})
  else
    B->>A: fetch /api/dashboard 等,以 textContent 顯示
  end
```

錯誤路徑:`/api` 回 9.1.2 錯誤時,畫面只顯示 `error.message`;fetch 本身失敗顯示「無法連線到 spillway」(前端的 `network_error`,不是伺服端錯誤碼)。HostOrigin 回的 403 不帶 CSP(design D42 已知限制)。

### 流程 2f:匯入確認(UI-7,M4b)

```mermaid
sequenceDiagram
  participant U as 擁有者
  participant P as settings.html(import-dialog.js)
  participant X as api.admin.config_http
  U->>P: 選檔(瀏覽器先檢查 ≤ 1 MiB)、選 mode,按「預覽匯入」
  P->>X: POST /api/config/import?mode=…&dry_run=true(檔案或 mode 改變後先前的預覽作廢)
  alt 422 / 409
    X-->>P: 9.1.2 錯誤
    P-->>U: 列出全部錯誤(上限 20 條),不出現確認對話框
  else 200
    X-->>P: 計數、privileged(含 provider 變更)
    P-->>U: 確認對話框(replace 為 danger 樣式、刪除數警示、「會先備份到 backups/」、privileged 成員 id)
    U->>P: 匯入 / 取消(預設焦點「取消」)
    P->>X: POST ?mode=…(只在按「匯入」時;送同一份 bytes)
    X-->>P: 計數、backup
    P-->>U: 結果與備份檔名
  end
```

### 流程 3:額度用完 → 冷卻 → 自動恢復

```mermaid
stateDiagram-v2
  [*] --> 可用
  可用 --> 冷卻: 上游回報用完(cooldowns.exhausted_until = 下一個重置點,reason quota_exhausted)
  可用 --> 冷卻: 429(cooldowns.exhausted_until = 現在 + 60s,reason rate_limited)
  可用 --> 可用: budget_precheck 跳過(skipped_precheck,不設冷卻)
  可用 --> 可用: CLI 名額已滿(concurrency_full,本次排除,不設冷卻)
  冷卻 --> 可用: clock.now ≥ cooldowns.exhausted_until(列保留,API 的 cooling_until 為 null)
  冷卻 --> 可用: 使用者手動清除(刪除 cooldowns 列)
```

## 相依方向

- 單向:介面層 → 應用層 → 整合層 → 基礎層;不得反向 import。
- 雙實作(CHG-20261108-01,design D45,spec 15):本文的模組與分層描述 Python 版;spec 15 規範對外行為,不規範內部模組分層,兩個實作只經黑箱介面(HTTP、子行程、唯讀資料庫、假上游)比對。
- `web`(全部 8 個畫面與首次設定精靈)與 `api.mcp.bridge` 只經 HTTP 呼叫,不直接 import 應用層——它們是同一個 API 的客戶端,換掉也不影響核心;靜態檔在換後端時可原樣沿用(knowledge DIR-5,design D41)。UI-8 經 `GET /api/mcp/catalog` 取資料:`api.admin.mcp_config` 呼叫 `api.mcp.mcp_catalog`(純函式、無副作用),方向為 `api.admin` → `api.mcp`,`api.mcp` 不引用 `api.admin`(design D43)。`spillway.web` 的 Python 端只 import 標準庫與 `starlette`(import 之後 `sys.modules` 不含 `spillway.api.admin`、`spillway.store`、`spillway.routing`;`tests/unit/test_web_assets.py` 檢查)。
- `configio`(應用層)只依賴 `store`、`domain`、`clock`、`yaml` 與標準庫,不可 import `spillway.api*`;設定檔的 Pydantic 檔案模型與 `parse` 屬介面層 `api.admin.config_file`(組合 `api.admin.models` 的請求模型,避免應用層反向依賴 fastapi 與循環 import,CHG-20261102-02 決策 18)。YAML 錯誤由 `configio` 丟出、只帶行列與問題描述,`redact_echo` 由介面層套用。
- 資料目錄與時間:`api.admin` 一律以 `Path(app.state.db_path).parent` 為資料目錄(備份、設定總覽)、`app.state.clock.now()` 為時間,不呼叫 `settings.data_dir()`(CHG-20261102-02 決策 19)。
- `api.mcp` 只經 `Router.route`、`api.drain.run_until_drain`、`routing` 的公開純函式(`members_of`、`OrderPlanner`、`static_plan`)、`quota.member_quota_rows`、`store.repo` 公開函式與 `app.state` 取得資料;不直接呼叫 adapter、不引用 `api.admin` 內部;SDK 私有屬性只在 `api/mcp/sdk_compat.py`(design D34)。
- `api.host_origin` 掛在最外層,先於所有路由與 `/mcp`(design D33);`api.http_headers` 緊接在它之內、ExceptionMiddleware 之外,所以 302、307、404、405 都帶安全標頭(design D42)。
- `api.test_control` 只由 `app.create_app(test_control=True)` 掛載;讀環境變數 `SPILLWAY_TEST_CONTROL` 與啟動期旋鈕的只有 `cli._run_server`,再以明確參數傳給 `create_app`——`app` 與 `api.test_control` 都不讀 `os.environ`(CHG-20261107-03 決策 5,design D44)。它是介面層模組,只經 `app.state` 與 `store` 的公開函式操作狀態;其他模組不得 import 它(`cli` 只取 `parse_time` 解析 `SPILLWAY_TEST_START_TIME`)。
- `routing` 不依賴任何 adapter 的內部細節,只認 `Adapter` 介面與註冊表(spec 7.1.2)。上游輸出的歸類由 adapter 在 `call()` 內以 `adapters.base.classify` 完成,`routing` 與 `quota` 只讀取回傳的 status。
- `adapters.<module>` 只依賴 `adapters.base`;模組之間互不 import。新增一種 AI 不修改任何既有檔案(design D11)。
- 所有讀時間、取亂數的地方都經 `clock` / `rng`,讓「推進系統時間」與「400 次分布」可測(AC-4、AC-14、AC-17)。
- **SQL 只在 `store`**:SQL 字串(`SELECT`、`INSERT`、`UPDATE`、`DELETE`、`WITH`、`PRAGMA` 開頭)只可出現在 `src/spillway/store/`;其他模組經 `store.repo` 的函式存取資料(CHG-20261101-02 T3,`tests/contract/test_layering.py::test_sql_only_in_store` 檢查)。
- 連線生命週期:由開啟者關閉——`Router`(`close_conn=True`)與 `api.deps.request_conn`;`store.db.use_conn` 只交回連線、不關閉(design D27)。例外:帳本 CSV 的 async generator 自行以 `conn_factory()` 開連線並在 `finally` 關閉,回應類別在結束時一定 `aclose()` generator(design D27、D39)。
- 日誌:`adapters.base.load_litellm` 把 `LiteLLM`、`LiteLLM Router`、`LiteLLM Proxy`、`openai`、`anthropic`、`httpx`、`httpcore` 七個 logger 的等級下限設為 INFO(低於 INFO〔NOTSET、DEBUG、自訂 1–19〕時改為 INFO),root logger 開到 DEBUG 也不會印出 prompt 原文(CHG-20261101-02 決策 13)。
- Rust 版(CHG-20261201-02)的模組與相依方向另見下方「Rust 版模組」;與 Python 版之間沒有程式碼相依,只共用 `src/spillway/store/schema.sql`、`migrations/0002.sql` 兩個 DDL 檔(`include_str!`)與資料目錄。

## Rust 版模組(CHG-20261201-02;design D45、D46、D47)

Rust workspace 在 `rust/`(directory.md)。相依以 crate 為單位、單向:執行檔 → `spillway-http` → `spillway-core` → `spillway-platform`;下層不得引用上層。作業系統呼叫(`libc`、`windows-sys`)只在 `spillway-platform`。

| 層 | crate | 職責 | 依賴 | 回應需求 |
|----|-------|------|------|----------|
| 執行檔 | `spillway-rs`(console 子系統) | `serve`(啟動順序同 Python 的 `_run_server`:旋鈕 → HOME 檢查 → 試綁埠 → 建目錄與取鎖 → 開資料庫 → TOKEN_NOTICE → 監聽)、`init [--rotate]`;結束碼與訊號(spec 14.1、14.5) | `spillway-http`、`spillway-core`、`spillway-platform`(`probe_bind`、`exit_by_sigterm`)、`tokio`、`clap` | spec 14 |
| 執行檔 | `spillway-desktop`(windows 子系統) | Slint 外殼(功能表、側欄、狀態列、系統匣)、`desktop.json`、背景執行緒的閘道;單一實例(design D47);九個分頁控制器(`pages`)與資料服務執行緒(`data`,經 `spillway-core::store` 讀寫資料庫)、離開前攔截與檔案對話框 `dialogs`(design D48);暫停閘道、登出與關機處理(design D55);把主視窗帶到前面 `bring_to_front`(design D56);D-4 經 `store::mcp` 寫使用者選定的專案資料夾(design D49);日誌頁有自己的讀檔執行緒(design D50);D-6 設定頁與 D-7 系統匣選單,低額度通知在背景執行緒送出(design D57) | `spillway-http`(背景閘道)、`spillway-core`(資料目錄、資料庫、鎖)、`spillway-platform`(`message_box`、`dialogs`、`SessionEndWatcher`、`foreground`;D-2 使用認證管理員 `credentials`,design D52;登入啟動 `autostart` 與系統通知 `notify` 由 D-6、D-7 接上,design D57)、`slint` | spec 10.3、10.7 |
| 介面層 | `spillway-http` | axum router:前置層(Host/Origin 先於路由、`%5F` 解碼、`no-store`/`nosniff`)、`/api/settings/context`、`/api/settings`、全域 404/405、測試控制介面(條件式組 router,未開啟時不存在) | `spillway-core`(含其重新匯出的 `rusqlite`) | spec 9、13 |
| 核心 | `spillway-core` | `dirs`(預設資料目錄演算法,輸入全部可注入)、`db`(開庫、連線設定、`user_version` 處理表,data.md)、`token`(產生、雜湊、ensure / rotate)、`quota`(期間計算與成員額度,唯讀)、`store`(桌面各頁的查詢與寫入,`catalog` 為唯讀清單;`mcp` 產生 MCP 設定並合併寫入專案設定檔;`members` 為成員讀寫、寫入驗證、內建模組清單與清除冷卻;`routes` 為群組與 route 的讀寫、有效順序與試算;`logs` 讀寫日誌檔、不經資料庫;`log_sink` 為日誌寫入的有上限佇列與專用執行緒,啟動與換日時刪除過期檔(design D59);`ledger` 為帳本查詢、payload 狀態、CSV 與總覽的每日彙總、摘要,唯讀;`settings` 為 context 設定、今日 API 花費、清除冷卻與 YAML 匯出、匯入,匯入的驗證沿用 `members`、`routes`;design D48–D50、D52、D53、D57、D58);重新匯出 `rusqlite`、`time`、`Secret` 與資料目錄鎖 | `spillway-platform`、`rusqlite`(bundled) | spec 2、13.1.2、14 |
| 平台 | `spillway-platform` | 資料目錄鎖(flock / `LockFileEx`)、`same_file`、帳號家目錄與 Known Folder、`probe_bind`、`message_box`、`credentials`(認證管理員)、`autostart`(HKCU Run)、`dialogs`(系統檔案對話框)、`notify`(系統通知)、`SessionEndWatcher`(登出與關機)、`Secret` | `libc`(unix)、`windows-sys`(windows) | NFR-4、spec 10.7.2 |
| 測試 | `spillway-desktop-e2e` | GUI 測試第 4 層:以 PowerShell 載入 .NET `UIAutomationClient`,驅動真實的 `spillway-desktop.exe`(**不連結**任何 spillway crate,只經執行檔、UIA 與 HTTP) | 標準庫(執行期依賴建好的 `spillway-desktop.exe`) | spec 12.4 |

```mermaid
flowchart TD
  RS[spillway-rs<br/>serve / init] --> HTTP[spillway-http]
  DT[spillway-desktop<br/>Slint 外殼 + 背景閘道] --> HTTP
  HTTP --> CORE[spillway-core<br/>dirs / db / token]
  CORE --> PF[spillway-platform<br/>鎖 / Known Folder / Secret]
  RS -. 資料目錄、資料庫、鎖 .-> CORE
  DT -. 資料目錄、資料庫、鎖 .-> CORE
  RS -. probe_bind、exit_by_sigterm .-> PF
  DT -. message_box;GUI CHG 起 credentials、autostart .-> PF
  CORE -. include_str! .-> DDL[(src/spillway/store/schema.sql<br/>migrations/0002.sql)]
  E2E[spillway-desktop-e2e] == UIA(PowerShell + .NET UIAutomationClient)、HTTP ==> DTEXE[[spillway-desktop.exe]]
  DT -. 建置產物 .-> DTEXE
```

- 桌面程式的 GUI 在行程內直接呼叫核心,不經 HTTP;`spillway-http` 只服務外部客戶端(黑箱測試、腳本、之後的 `/v1`、`/mcp/*`)(DIR-6 規則 4,design D46)。
- 執行緒:GUI 事件迴圈在主執行緒;閘道在專用背景執行緒的 tokio 執行期,狀態經回呼與 `slint::invoke_from_event_loop` 回到主執行緒(design D47)。日誌寫入在 `spillway-log` 執行緒,閘道與外殼只把事件放進有上限的佇列(design D59)。資料服務另一條專用執行緒擁有自己的 SQLite 連線,查詢結果與變更事件同樣經 `invoke_from_event_loop` 回主執行緒,GUI 執行緒不碰 SQLite(design D48)。讀日誌檔的執行緒也不碰 SQLite:日誌頁的 `spillway-logs` 經 `Dispatch` 回主執行緒(design D50);帳本頁與 Context 視窗的相關日誌筆數由 `spillway-ledger-logs` 計算:以 `store::logs::count_ledger_ids` 一次算出所有列並快取,日誌檔只有新增時以 `read_since` 補上差額,結果交給資料服務轉送回主執行緒(CHG-20261207-04)。
- `spillway-desktop-e2e` 與其他 crate 之間沒有程式碼相依;它只認執行檔路徑、無障礙名稱與 HTTP 回應,換掉 GUI 內部實作不影響它。
