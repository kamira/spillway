# 目錄結構 — Spillway

- 專案:spillway · 分支:main · 版本:v1.30(2026-12-30,CHG-20261230-01:新增 `tests/acceptance/machine_load.py`,本機閘報告列出量測 P95 時的機器負載) · 前版 v1.29(2026-12-29,CHG-20261229-02:`ports.py` 的 `free_port` 改為持有埠,目錄不變) · 前版 v1.28(2026-12-29,CHG-20261229-01:本機閘的 P95 上限與重測,目錄不變) · 前版 v1.27(2026-12-28,CHG-20261228-01:`ports.py` 加 `reserve_port`,新增 `tests/parity/test_runner_start.py`) · 前版 v1.26(2026-12-18,CHG-20261218-03:視窗標題與文件改用中文名「分洪道」,目錄不變) · 前版 v1.25(2026-12-18,CHG-20261218-02:`uia.ps1` 的截圖與點擊只作用於目標視窗) · 前版 v1.24(2026-12-18,CHG-20261218-01 T6:`spillway-desktop` 的 `pages::action`(功能表交給分頁的動作)與 `lib.rs::menu_action`;`tests/e2e.rs` 加功能表測試,產物寫 `artifacts/chg-20261218-01/`;待 CHG 驗收確認) · 前版 v1.23(2026-12-17,CHG-20261207-05 T9:`store/settings.rs` 與 `store/settings/`、`tests/store_settings.rs`、`tests/page_settings.rs`、`tests/page_tray.rs`、`tests/parity/test_cross_settings.py`;`desktop.json` 新鍵;待 CHG 驗收確認) · 前版 v1.22(2026-12-16,CHG-20261216-02 T6:`ui/pages/overview/`、`tests/store_overview.rs`、`tests/page_overview.rs` 與 `page_overview.feature`、`tests/parity/test_cross_overview.py`;待 CHG 驗收確認) · 前版 v1.21(2026-12-16,CHG-20261216-01 T5:`store/log_sink.rs`、`store_log_sink.rs`、`spillway-rs/tests/serve_logs.rs`、`spillway-desktop/tests/headless_logs.rs`、`tests/unit/test_local_gate_script.py`;`local_gate.sh` 的失敗內容檔;待 CHG 驗收確認) · 前版 v1.20(2026-12-09,CHG-20261207-04 T8:`store/ledger.rs`、帳本頁與 Context 視窗的 `ui/pages/ledger/`、對應測試、`tests/parity/test_cross_ledger.py`;待 CHG 驗收確認) · 前版 v1.19(2026-12-14,CHG-20261208-03 T3:`spillway-platform/src/foreground.rs`;待 CHG 驗收確認) · 前版 v1.18(2026-12-09,CHG-20261208-02 T4:`spillway-platform` 的 `notify.rs`、`session_end.rs`、`examples/notify.rs`,`spillway-desktop/tests/session_end.rs`,`tests/unit/test_quality_rust.py`;待 CHG 驗收確認) · 前版 v1.17(2026-12-08,CHG-20261207-01 T8:`store/members.rs`、`ui/pages/members/`、`tests/store_members.rs`、`tests/page_members.rs`、`tests/parity/test_cross_members.py`;待 CHG 驗收確認) · 前版 v1.16(2026-12-09,CHG-20261207-02 T7:`store/routes.rs`、`src/pages/routes.rs`、`ui/pages/routes/` 與對應測試、`tests/parity/test_cross_routes.py`;待 CHG 驗收確認) · 前版 v1.15(2026-12-08,CHG-20261207-06 T6:`store/logs.rs`、`ui/pages/logs/`、`store_logs.rs`、`page_logs.rs`、`test_cross_logs.py`;資料目錄加 `logs/`;待 CHG 驗收確認) · 前版 v1.14(2026-12-08,CHG-20261207-03 T7:`spillway-core` 的 `store/mcp.rs`、`tests/store_mcp.rs`,`spillway-desktop` 的 `ui/pages/mcp/`、`tests/page_mcp.rs`,`tests/parity/test_cross_mcp.py`;待 CHG 驗收確認) · 前版 v1.13(2026-12-07,CHG-20261207-07 T4:`spillway-core/src/quota.rs`、`spillway-platform/src/dialogs.rs`、`spillway-desktop/src/dialogs.rs`、`ui/pages/mcp/reference.slint` 與對應測試、`examples/dialogs.rs`、`tests/parity/test_cross_quota.py`;待 CHG 驗收確認) · 前版 v1.12(2026-12-04,CHG-20261204-01 T6:`spillway-desktop` 的 `ui/` 切為 theme、shell、widgets、pages,`src/data.rs`、`src/pages/`、新測試檔與 `examples/widget_gallery.rs`;`spillway-core/src/store/`;`tests/parity/test_cross_catalog.py`;待 CHG 驗收確認) · 前版 v1.11(2026-12-03,CHG-20261201-02 T15:`rust/`(workspace、六個 crate、`rust-toolchain.toml`、`supply-chain/lock-audit.toml`;`rust/poc/` 已刪除不列)、`scripts/` 的 `gen_lock_audit.py`、`gen_licenses.py`、`gen_icon.py`、`package_windows.py`/`.ps1`、`tests/contract/test_cargo_lock.py`、`test_gen_licenses.py`、`tests/parity/` 的 `rust_smoke.py`、`test_cross_open.py`、`test_rust_compare.py`、`skeleton/`、`artifacts/m5-skel/`、資料目錄 `desktop.json`;待 CHG 驗收確認) · 前版 v1.10(2026-12-01,CHG-20261201-01:docs/ui/desktop/ 桌面設計稿;Rust 程式目錄由 Rust 骨架 CHG 定) · 前版 v1.9(2026-11-08,CHG-20261108-01:`scripts/local_gate.sh`、`tests/parity/`(差距清單、差分 runner、語料、突變 wrapper、閘報告)、`artifacts/gate/`;`tests/parity` 列入 `converted_roots.txt`;使用者於 CHG 確認閘確認,2026-11-08) · 前版 v1.8(2026-11-08,CHG-20261107-03:`src/spillway/api/test_control.py`、`store/migrations/0002.sql`、`tests/blackbox/`(含 `ui/`、`golden/`、`converted_roots.txt`、`boundary_allowlist.toml`、`impl_dependent.toml`)、`tests/contract/test_blackbox_boundary.py`、`tests/contract/test_schema_python.py`、`tests/integration/test_test_control.py`、`artifacts/m5a/baseline/`(進版控);刪除 `tests/helpers/ui_*.py`(移到 `tests/blackbox/ui/`)與 `tests/features/support/mcp_proc.py`(移到 `tests/blackbox/mcp.py`);behave、acceptance、`tests/ui` 改為黑箱;樹狀與 `git ls-tree` 對齊;使用者於 CHG 確認閘確認,2026-11-07) · 前版 v1.7(2026-11-07,CHG-20261107-01:`requirements.lock`、`requirements-dev.lock`、`build-constraints.in`、`build-constraints.lock`、`scripts/check_venv_integrity.py`、`tests/helpers/lockfile.py`、`tests/contract/test_dependency_lock.py`、`tests/unit/test_venv_matches_lock.py`、`tests/unit/test_check_venv_integrity.py`、`sdlc_docs/knowledge/rust-evaluation.md`;升版流程正本見 README「升級相依」) · 前版 v1.6(2026-11-03,CHG-20261103-01:`src/spillway/web/`(`__init__.py` 與 `static/` 的 HTML、CSS、JS,取代原「M4b 預計新增」)、`api/http_headers.py`、`routing/static_plan.py`、`api/admin/config_http.py`(原名 `config_io`)、`tests/ui/`(含 `__init__.py`)、`tests/helpers/ui.py` 與 `ui_*.py`、新增的單元與整合測試、`m4b_ui.feature`、T9 新增的 `m4b_steps.py`、`test_m4b_operation.py` 與 `artifacts/m4b/`;樹狀與 `git ls-tree` 對齊;使用者於 CHG 確認閘確認,2026-11-03) · 前版 v1.5 已確認(2026-11-02,CHG-20261102-02:`configio.py`(由「M4 預計新增」移入樹狀)、`api/admin/config_file.py`、`api/admin/config_io.py`、資料目錄 `backups/`、`tests/unit/data/config_golden.yaml` 與 `tests/helpers/config_golden.py`、新增的單元、合約、整合與操作驗收測試、`m4a_config.feature` 與 `m4a_steps.py`、`artifacts/m4a/`;樹狀與 `git ls-tree` 對齊;使用者於 CHG 確認閘確認,2026-11-02) · 前版 v1.4 已確認(2026-11-02,CHG-20261102-01:`api/mcp/`(含 `sdk_compat.py`、`bridge.py`)、`api/host_origin.py`、`api/drain.py`、`api/admin/mcp_config.py`、`templates/mcp/`、`quota.py` 的 `member_quota_rows`、`adapters/base/cli_common.py` 與 `adapters/base` 全部檔名、`tests/helpers/` 套件與 `live_gateway.py`、`tests/integration/mcp/`、`m3b_mcp.feature` 與 `m3b_steps.py`、`artifacts/m3b/`;樹狀與 `git ls-tree` 對齊;使用者於 CHG 確認閘確認,2026-11-02) · 前版 v1.3 已確認(2026-11-01,CHG-20261101-03:`adapters/base/cli_runner.py`、`cli_prompt.py`、`adapters/claude_cli/`、`adapters/codex_cli/`、`tests/fakes/cli_upstream/`、`tests/fakes/claude_cli/`、`tests/fakes/codex_cli/`、`m3a_cli.feature` 與 `m3a_steps.py`、`artifacts/m3a/`、資料目錄內容;使用者於 CHG 確認閘確認,2026-11-01) · 前前版 v1.2 已確認(2026-11-01,CHG-20261101-02:`api/admin/` 套件、`api/deps.py`、`routing/outcome.py`、`adapters/base/api_adapter.py`、`tests/helpers.py`、`m2c_cleanup.feature` 與 `cleanup_*_steps.py`、`artifacts/m2c/`;移除 tests/contract、tests/unit/adapters、tests/unit/adapters_base、tests/unit/routing 的 conftest;使用者於 CHG 確認閘確認,2026-11-01) · v1.1 已確認(2026-10-30,CHG-20261030-02) · v1.0 已確認(2026-10-29,使用者) · 日期:2026-12-04(UTC+0)
- 依據:sdlc_docs/structure/logical.md、design.md

## 樹狀

```
spillway/
├── AGENTS.md                    # AI 入口
├── README.md
├── .gitignore                   # .venv/、__pycache__/、*.egg-info/、.pytest_cache/、artifacts/
├── pyproject.toml               # 套件、相依(M3b 明列 mcp>=1.30,<2、jinja2>=3、sse-starlette>=3.5.0;M4b dev 加 playwright==1.64.1)、console script `spillway`、package data(含 templates/mcp/*.j2;M4b 加 web/static/** 的 *.html、*.css、*.js)
├── requirements.lock            # 執行期相依的雜湊 lock(Python ≥3.11、三平台;CHG-20261107-01 決策 3;`uv pip sync --require-hashes --no-build`)
├── requirements-dev.lock        # 開發與測試相依的雜湊 lock(Python ≥3.12;決策 3、8)
├── build-constraints.in         # 建置 `-e .` 用的 setuptools 版本(決策 9)
├── build-constraints.lock       # 上者的雜湊 lock(`--build-constraint`)
├── scripts/
│   ├── check_venv_integrity.py  # venv 入侵檢查(`python3 -I -S`;.pth、sitecustomize、RECORD 雜湊;決策 6 ⑤)
│   ├── local_gate.sh            # 本機閘(前景):Python 全量閘四段 + tests/parity,結果寫入 artifacts/gate/<sha>.json(CHG-20261108-01);CHG-20261201-02 起必須設 SPILLWAY_PARITY_CMD_B(Rust 版),另跑第二側 rust_smoke、pytest_rust、behave_rust、behave_skeleton_rust;CHG-20261216-01 起自己設 PATH、RUSTUP_AUTO_INSTALL、PYTHONPATH,CMD_B 轉絕對路徑,SIGINT 被忽略時以結束碼 2 拒絕,pytest 段的失敗內容寫 artifacts/gate/<sha>-failures.log;CHG-20261229-01 起 P95 超過上限時在最後重測,最多 2 次(p95_retest_1、p95_retest_2);CHG-20261230-01 起報告的 environment.load_by_part 列出每次量測當時的機器負載
│   ├── gen_lock_audit.py        # 產生 rust/supply-chain/lock-audit.toml(只讀 crates.io sparse index;--meta/--tree/--target 由 cargo metadata、cargo tree 寫入確切的 build script 與 proc-macro;CHG-20261201-02 T2、T7)
│   ├── gen_licenses.py          # 產生可攜式 zip 的 LICENSES/(THIRD-PARTY.md 一個 lock 套件一列、crates/<名稱>-<版本>/ 授權檔);Cargo.lock、cargo metadata、稽核檔三者集合不符時結束碼 2、不產出(T14)
│   ├── gen_icon.py              # 以標準庫產生 rust/crates/spillway-desktop/res/spillway.ico(16/24/32/48/256,輸出固定;T14)
│   ├── acceptance_sentinel_scan.py # 驗收 (6) 的 sentinel 掃描(Windows,解壓的 zip 執行檔、暫存 SPILLWAY_HOME):真實 init token 在資料目錄、行程輸出、artifacts/m5-skel/desktop/ 內容與檔名中命中 0 才結束碼 0(CHG-20261201-02 驗收)
│   ├── quality_rust.py          # 驗收的委派驗證(autopilot `### Quality checks`):typecheck = 兩個目標的 cargo clippy 轉判讀器格式;osv = Cargo.lock 套件的 OSV 公告查詢(只送公開套件名與版本);建置目錄可由 CARGO_TARGET_DIR 指定;產物在 artifacts/quality/(不進版控;CHG-20261201-02 驗收)
│   ├── package_windows.py       # Windows 可攜式 zip(在 WSL 執行):gnu 交叉建置 → 集合檢查 → strip → LICENSES/、README.txt → artifacts/m5-skel/spillway-windows-x64.zip(T14,決策 15)
│   └── package_windows.ps1      # 上者的 Windows 包裝(`powershell -File scripts/package_windows.ps1 -Offline`,經 wsl 呼叫)
├── rust/                        # Rust 版(CHG-20261201-02;design D45、D46、D47)。在 WSL 以 x86_64-pc-windows-gnu 交叉建置 Windows 執行檔;Linux 只建 spillway-rs(雙實作閘);CARGO_TARGET_DIR 在 WSL 原生檔案系統(~/cargo-target/spillway),不在 repo 內
│   ├── Cargo.toml               # workspace(resolver 3、members = crates/*、edition 2024、rust-version 1.100);[workspace.dependencies] 直接相依一律以 = 釘住(決策 17;tests/contract/test_cargo_lock.py 檢查核准清單);release:lto thin、codegen-units 1
│   ├── Cargo.lock               # 進版控;fetch、build 一律 --locked(建置時 --offline)
│   ├── rust-toolchain.toml      # channel 1.100.0、clippy、rustfmt、profile minimal(工具鏈版本須上架滿 7 天,AM-16)
│   ├── supply-chain/
│   │   ├── quality-baseline.json # 委派驗證基線:OSV 命中但接受的公告,每條署名理由;修掉或升版後刪除(CHG-20261201-02 驗收)
│   │   └── lock-audit.toml      # 相依稽核檔:每個 lock 套件的 checksum、上架時間、yanked、確切 build script / proc-macro(scripts/gen_lock_audit.py 產生,勿手改)
│   └── crates/
│       ├── spillway-platform/   # lib:作業系統呼叫的唯一位置(unix 用 libc、Windows 用 windows-sys)
│       │   └── src/             # lib.rs(資料目錄鎖 acquire_data_dir_lock〔flock / LockFileEx〕、same_file、account_home、local_app_data、short_path_name、probe_bind、message_box、exit_by_sigterm、send_console_ctrl)、secret.rs(Secret)、credentials.rs(KeyringRef、CredentialStore、KeyringStore、WindowsCredentials、MemoryCredentials)、autostart.rs(Autostart、RegistryAutostart〔HKCU Run〕、MemoryAutostart)、dialogs.rs(系統檔案對話框 save_file、open_file、pick_folder,會等待使用者;CHG-20261207-07)、notify.rs(系統通知)、session_end.rs(登出與關機的監看 SessionEndWatcher;CHG-20261208-02)、foreground.rs(把本行程的視窗移到最前面 bring_to_foreground、pick;CHG-20261208-03);examples/notify.rs 為通知樣本
│       ├── spillway-core/       # lib:與 HTTP 無關的核心;重新匯出 rusqlite、time、Secret、資料目錄鎖
│       │   ├── src/             # lib.rs(lock_data_dir)、dirs.rs(預設資料目錄演算法,DirInputs 注入全部輸入;test_home_problem)、db.rs(include_str! 讀 src/spillway/store/schema.sql 與 migrations/0002.sql;user_version 處理表,data.md)、token.rs(存取 token 產生、sha256、ensure / rotate)、quota.rs(期間計算與成員額度 member_quota_rows,唯讀;CHG-20261207-07)、store/(mod.rs 歸屬表;catalog.rs 成員、route、群組唯讀清單;mcp.rs MCP 設定輸出、介面目錄、專案設定檔的合併寫入(design D49);routes.rs 群組與 route 的讀寫、有效順序、成員狀態、試算(design D53);logs.rs 日誌檔的格式、遮罩、寫入、讀取與匯出(design D50);log_sink.rs 日誌的佇列與專用寫入執行緒、啟動與換日時刪除過期檔、失敗分類(design D59,協調);ledger.rs 帳本查詢、payload 狀態、CSV,唯讀,CHG-20261207-04;總覽的每日彙總 daily_usage 與摘要 summary,CHG-20261216-02;members.rs 成員讀寫、寫入驗證、內建模組清單,另有匯入用的 upsert(design D52)、清除冷卻 clear_cooldowns(design D58);settings.rs context 設定、今日 API 花費、清除冷卻,settings/ 為 YAML 的嚴格讀取 yaml.rs、node.rs、scalar.rs,匯出 export.rs、emit.rs、疑似憑證掃描 secrets.rs、匯入 import.rs(plan、preview、apply;design D57))
│       │   └── tests/           # store_catalog.rs(含 #[ignore] 交叉測試 cross_reads_python_created_db,由 tests/parity/test_cross_catalog.py 驅動)、quota.rs(含 #[ignore] cross_matches_python_dashboard,由 test_cross_quota.py 驅動)、store_members.rs(含 #[ignore] cross_with_python,由 test_cross_members.py 驅動)、store_mcp.rs(含 #[ignore] 交叉測試,由 test_cross_mcp.py 驅動)、store_routes.rs(含 #[ignore] 的 cross_*,由 test_cross_routes.py 驅動)、store_logs.rs(含 #[ignore] 交叉測試,由 test_cross_logs.py 驅動)、store_log_sink.rs(佇列、寫入、啟動與換日時刪除過期檔)、store_ledger.rs(含 #[ignore] cross_reads_python_ledger,由 test_cross_ledger.py 驅動)、store_overview.rs(含 #[ignore] cross_reads_python_overview,由 test_cross_overview.py 驅動)、store_settings.rs(含 #[ignore] 的 cross_*,由 test_cross_settings.py 驅動);分頁 CHG 加 store_<領域>.rs
│       ├── spillway-http/       # lib:axum router app(ServerConfig)
│       │   └── src/             # lib.rs(組 router)、front.rs(Host/Origin 前置層、/__test__ 的 %5F 解碼)、api.rs(GET /api/settings/context、/api/settings)、control.rs(/__test__/clock、/__test__/rng;其餘控制端點 501)、testctl.rs(spec 13.2 旋鈕文法、graceful timeout)、clock.rs、error.rs(錯誤物件、404、405)、tests.rs
│       ├── spillway-rs/         # bin(console 子系統):spillway-rs serve、init [--rotate]
│       │   ├── src/main.rs      # 啟動順序同 Python 的 _run_server;結束碼與訊號(POSIX SIGINT 130、SIGTERM 重送;Windows Ctrl-C 130、Ctrl-Break 等 143)
│       │   └── tests/           # win_exit.rs(Windows 主控台事件與結束碼;#[ignore],從 Windows 主控台以 --ignored 執行)、serve_logs.rs(Linux:serve 的資料庫與閘道事件寫入 logs/,CHG-20261216-01)
│       ├── spillway-desktop/    # bin(windows 子系統):Slint 桌面外殼與行程內閘道(design D47)
│       │   ├── Cargo.toml / build.rs # build.rs:編譯 ui/main.slint(debug 建置帶無障礙除錯資訊);Windows gnu 目標以 mingw windres 編入 res/
│       │   ├── ui/              # main.slint(外殼:功能表列、可摺疊側欄、七個分頁掛點、分格狀態列、關於對話框;再匯出各頁 Api 與元件樣本)、theme.slint(配色)、shell/(外殼元件)、widgets/(共用元件 DataTable、FormRow、Card、Toolbar、SplitPane、EmptyState、SearchBox、Badge、元件樣本 gallery)、pages/<頁>.slint(各頁元件與 <頁>Api;tray.slint 系統匣、context_window.slint D-9 視窗;members/ 為 D-2 的 api、list、form、parts;mcp/ 為 D-4 的 api、code_view、write_dialog 與 MCP 介面參考視窗 reference;routes/ 為 D-3 的 api、parts、editor、forms、page;logs/ 日誌頁的事件表與按鈕;分頁專用元件放 pages/<頁>/,例如 ledger/ledger_table.slint、ledger/ledger_context.slint、overview/overview_table.slint)——歸屬見 design D48
│       │   ├── res/             # spillway.ico、spillway-desktop.manifest(Per-Monitor V2 DPI、Common Controls v6、asInvoker、UTF-8)、spillway-desktop.rc(圖示、資訊清單、繁中版本資訊)
│       │   ├── src/             # main.rs(參數 --autostart、--port、--headless-test、--test-exit-on-stdin-eof;資料目錄 → 鎖 → 資料庫 → 視窗、系統匣、閘道)、lib.rs(wire、wire_full、Quit、apply_status、apply_tray)、view.rs(頁面清單、狀態列、系統匣選單,純邏輯)、settings.rs(desktop.json)、gateway.rs(背景執行緒的 tokio 閘道、暫停、狀態通知、登出時的限時關閉)、data.rs(資料服務執行緒,design D48)、dialogs.rs(檔案對話框,專用執行緒加回呼)、pages/(mod.rs 控制器 trait 與九項註冊表;<頁>.rs 各頁控制器)
│       │   ├── tests/           # gui.rs(第 2 層,i-slint-backend-testing)、headless.rs(第 3 層,--headless-test 與 spillway-rs serve 對照)、headless_logs.rs(--headless-test 的資料庫與閘道事件寫入 logs/,CHG-20261216-01)、pages_contract.rs(分頁註冊表與分派)、data_service.rs(資料服務)、dialogs.rs(對話框的執行緒與回呼)、session_end.rs(模擬登出後資料目錄可用)、widgets.rs(共用元件)、page_members.rs(D-2 第 2 層;#[ignore] 的 real_exe 為第 4 層,產物在 artifacts/chg-20261207-01/)、page_mcp.rs(D-4)、page_routes.rs(D-3 的草稿、畫面與 #[ignore] 真實執行檔測試)、page_logs.rs(D-8;含 #[ignore] 的真實執行檔測試)、page_ledger.rs 與 page_context_window.rs(D-5、D-9;共用 page_ledger/harness.rs,行為規格 page_ledger.feature)、page_overview.rs(D-1;行為規格 page_overview.feature;#[ignore] 的 seed_acceptance_data 在暫存目錄建驗收資料)、page_settings.rs(D-6;含 #[ignore] 的畫面產物,在 artifacts/chg-20261207-05/)、page_tray.rs(D-7 選單、暫停、低額度通知,通知以替身驗);分頁 CHG 加 page_<頁>.rs
│       │   └── examples/            # widget_gallery.rs(共用元件樣本截圖,真實後端,輸出 PNG 供目視)、dialogs.rs(三種檔案對話框的操作樣本)
│       └── spillway-desktop-e2e/ # GUI 測試第 4 層:驅動真實 spillway-desktop.exe
│           ├── src/             # lib.rs(UIA 走訪紀錄格式化、PowerShell JSON 解析)、uia.ps1(.NET UIAutomationClient 驅動,執行時寫到暫存檔;截圖用 PrintWindow、訊息框按鈕送 WM_COMMAND、退回點擊前確認目標在最前面且沒被蓋住,CHG-20261218-02)
│           └── tests/e2e.rs     # #[ignore];需互動式桌面工作階段;產物寫 artifacts/m5-skel/desktop/(功能表測試寫 artifacts/chg-20261218-01/,CHG-20261218-01)
├── docs/                        # 企劃書、規格書、UI 設計稿(需求來源,不放帳本);ui/ 為 Python 版 Web UI 設計稿,ui/desktop/ 為 Rust 桌面版設計稿 D-1–D-9(CHG-20261201-01)
├── sdlc_docs/                   # 治理帳本(knowledge/ 另有 rust-evaluation.md:Rust 評估報告,CHG-20261107-01)
├── artifacts/                   # 驗收與量測產物(不進版控,M2 起;例外為 m5a/baseline/)
│   ├── gate/                    # 本機閘報告 <sha>.json(scripts/local_gate.sh,CHG-20261108-01)與失敗內容 <sha>-failures.log(權限 600,CHG-20261216-01)
│   ├── m2/                      # CHG-20261030-02 的驗收產物
│   ├── m2c/                     # CHG-20261101-02 的驗收產物(integration.xml、contract.xml、http-log.jsonl)
│   ├── m3a/                     # CHG-20261101-03 的驗收產物(integration.xml、contract.xml、http-log.jsonl:只含 method、path、status、elapsed_ms)
│   ├── m3b/                     # CHG-20261102-01 的驗收產物(integration.xml、cli.xml、contract.xml、http-log.jsonl〔四鍵,含 MCP 請求〕、operation-results.json)
│   ├── m4a/                     # CHG-20261102-02 的驗收產物(integration.xml、cli.xml、contract.xml 由 Interaction spec 指令產生,不進版控、不一定存在於工作樹;http-log.jsonl〔四鍵〕、operation-results.json 由操作驗收產生)
│   ├── m4b/                     # CHG-20261103-01 的驗收產物(操作驗收時產生,不進版控):ui.xml、integration.xml、contract.xml(Interaction spec 指令)、operation-results.json、每個畫面一張 1280×800 截圖(不含 token 對話框)、AC-8 計時
│   ├── m5-skel/                 # CHG-20261201-02(不進版控):spillway-windows-x64.zip(scripts/package_windows.py)、desktop/(GUI 測試第 4 層的截圖 *.png 與 UIA 走訪紀錄 uia-walk*.txt)
│   └── m5a/                     # CHG-20261107-03:Interaction spec 產生的 control-process.xml、harness.xml、boundary.xml(不進版控)
│       └── baseline/            # **進版控**(AM-10):黑箱化前(7fadd84)的基準清單 pytest_nodeids.json、behave_scenarios.json、assert_counts.json、summary.json,產生腳本 generate.py 與對照腳本 compare.py
├── src/spillway/
│   ├── __init__.py
│   ├── __main__.py / cli.py     # spillway serve(M2;M3a 加 _preflight 與 graceful shutdown;M3b 停用 sse-starlette auto-drain、shutdown_hooks、drain_expired、Ctrl-C 結束碼 130)、init [--rotate](M3a)、mcp-stdio --group <g> [--port](M3b);serve 讀 SPILLWAY_TEST_CONTROL 與啟動期旋鈕、測試模式的資料目錄檢查、SPILLWAY-LOG handler(CHG-20261107-03,design D44)
│   ├── app.py                   # FastAPI 組裝 create_app(issue_token=False, port=8787)、最外層 HostOriginMiddleware、其內 SecurityHeadersMiddleware(M4b)、/mcp 掛載、mount_web(/ui 與 / 轉址,M4b)、lifespan(背景清理工作、CliRunner 注入、token、MCP session manager 持有 task、D31 關閉順序、terminate_all 後備);CHG-20261107-03:`test_control=True` 時掛載 `/__test__/*`、`start_time`(可控時鐘)、`rng_seed`、`retention_stepped`(保存排程的閘)
│   ├── settings.py              # 資料目錄、埠號、綁定常數;存取 token 產生與雜湊讀寫(M3a,經 store.repo);MCP_ALL_GROUP、EXIT_SIGINT、mcp_url(M3b 終審);TOKEN_ENV、DEPTH_ENV、DEPTH_HEADER(M4a,design D35);package_version()(M4b,版本字串單一定義)
│   ├── clock.py                 # Clock、Rng;utc_strftime、utc_stamp(M4b,檔名時間戳記)
│   ├── configio.py              # 設定檔格式與匯入匯出(M4a,應用層;design D38):dump、FORMAT_VERSION、_Dumper、load_yaml(嚴格 loader)、ConfigPlan、apply、ImportResult、ImportConflict、ConfigSyntaxError、is_privileged_change(M4b);不可 import spillway.api*
│   ├── domain.py                # 跨層值物件 Deployment、Budget、ChatRequest、CallResult(adapters.base 轉匯出);共用常數 KINDS、CLOUD_KINDS、CALL_STATUSES、LEDGER_STATUSES、COOLING_STATUSES、STATUS_SKIPPED_PRECHECK
│   ├── store/
│   │   ├── __init__.py
│   │   ├── db.py                # 連線、PRAGMA、migration(user_version;v1→v2 的外鍵預檢、備份、交易內升級)、資料目錄鎖 spillway.lock(flock LOCK_EX|LOCK_NB)、ConnSource / use_conn(不關閉連線);測試控制介面的種入函式 seed_ledger_rows、seed_payload_rows、set_deployment_params_raw(CHG-20261107-03)
│   │   ├── schema.sql           # schema v1 基線(新庫先套 v1;與 d89118c 相同)
│   │   ├── migrations/
│   │   │   └── 0002.sql         # schema v2 DDL(CHG-20261107-03 AM-4 自 db.py 搬出,內容逐字不變;db.py 讀入為 _SCHEMA_V2);migration 後結果與 spec 2.3 一致
│   │   └── repo.py              # 各表存取(全專案的 SQL 只在 store/;冷卻函式讀寫 cooldowns);M4a:iter_ledger、payload_stats、count_config、「# config 匯出讀取」(read_snapshot、list_all_route_targets)、「# config 匯入寫入」(delete_settings、deployment_ids_by_provider);M4b:read_tx(讀交易)、帳本篩選 min_depth
│   ├── credentials.py
│   ├── redact.py                # Redactor、共用實例 REDACTOR
│   ├── routing/
│   │   ├── __init__.py          # 公開匯出(Router、OrderPlanner、members_of、RouteOutcome 等)
│   │   ├── target.py            # route 目標(group / tags)→ 成員集合(members_of);normalize_selector(M3b 終審)
│   │   ├── resolver.py
│   │   ├── filter.py            # CandidateFilter、HealthCache(invalidate)
│   │   ├── planner.py
│   │   ├── selector.py
│   │   ├── outcome.py           # RouteOutcome、AttemptInfo、Plan、PlanSlot、PlanEntry、PlanExcluded
│   │   ├── static_plan.py       # static_plan(靜態順序計畫;effective-order 與 MCP list_routes 共用,M4b,design D43)
│   │   └── router.py            # Router(invalidate_health)
│   ├── quota.py                 # QuotaService;member_quota_rows(M4b 加 daily_spend_7d)、is_cooling_only(M3b:/api/dashboard 與 MCP quota_status 共用;上游訊號判定 `classify` 在 adapters/base/)
│   ├── estimate.py
│   ├── effort.py                # EffortMapper、normalize_effort、InvalidEffort
│   ├── ledger.py                # LedgerWriter、RetentionJob
│   ├── adapters/
│   │   ├── __init__.py
│   │   ├── base/                # 共用契約(模組只可 import 這一層)
│   │   │   ├── __init__.py      # 公開匯出
│   │   │   ├── protocol.py      # Adapter Protocol、AdapterContext
│   │   │   ├── types.py         # 轉匯出 domain 值物件(CallResult 等)
│   │   │   ├── manifest.py      # AdapterManifest 與驗證
│   │   │   ├── registry.py      # AdapterRegistry(自動發現)
│   │   │   ├── signals.py       # classify(上游訊號歸類)
│   │   │   ├── effort.py        # effort_to_upstream
│   │   │   ├── litellm_call.py  # litellm_call、model_string、load_litellm
│   │   │   ├── api_adapter.py   # LiteLLMApiAdapter(三個 API 模組共用的基底)
│   │   │   ├── probe.py         # probe_http(local 健康探測)
│   │   │   ├── cli_runner.py    # CliRunner、CliOutput、cli_timeout(M3a)
│   │   │   ├── cli_prompt.py    # messages_to_prompt(M3a)
│   │   │   ├── cli_common.py    # cli_cwd、head、tail、nonneg_int、CLI_WORK_SUBDIRS(M3b,CHG-20261102-01 決策 20)
│   │   │   └── contract.py      # 分層與子行程禁用規則
│   │   ├── litellm/             # 通用後備(api/local);每個模組:__init__.py(MANIFEST、create)、adapter.py、models.yaml、README.md(API 模組的 adapter.py 為 LiteLLMApiAdapter 子類別)
│   │   ├── claude_cli/          # 訂閱 CLI · single(M3a):claude -p
│   │   ├── codex_cli/           # 訂閱 CLI · single(M3a):codex exec
│   │   ├── anthropic_api/       # API · multiple
│   │   └── openai_api/          # API · multiple
│   ├── api/
│   │   ├── __init__.py          # ApiError、錯誤格式工具(error_response、redact_echo)、ALLOWED_CHAT_PARAMS(U8 白名單)
│   │   ├── deps.py              # request_conn(每次開一條連線、離開時關閉)
│   │   ├── openai.py            # /v1;Router.route 經 run_until_drain(停機期滿 503 shutting_down)
│   │   ├── host_origin.py       # HostOriginMiddleware(全端點 Host/Origin,純 ASGI;M3b,design D33)
│   │   ├── http_headers.py      # SecurityHeadersMiddleware、headers_for_path、CSP(純 ASGI 安全標頭;M4b,design D42)
│   │   ├── test_control.py      # 測試控制介面 /__test__/*(**僅測試模式**;make_router、PREFIX、parse_time;CHG-20261107-03,design D44,spec 13)
│   │   ├── drain.py             # run_until_drain、Drained、ShutdownHooks、CANCELLED_DRAIN_TIMEOUT(M3b,design D31)
│   │   ├── admin/               # 管理 API 套件:__init__.py(組 router)、common.py(含 tools_changed)、models.py、secrets.py、deployments.py、groups.py(群組名稱規則 group_name_problem 定義於 models.py;M4a,design D22)、routes.py、planning.py、ledger.py(含 GET /api/ledger/export.csv;M4a,design D39)、settings.py(含 GET /api/settings;M4a,design D40)、dashboard.py、adapters.py、mcp_config.py(GET /api/mcp/config、TOOL_FORMATS、render_config;M3b,design D36)、config_file.py(設定檔模型 ConfigFileIn 與 parse;M4a,design D38)、config_http.py(GET /api/config/export、POST /api/config/import;M4a,design D38;原名 config_io,M4b 更名);M4b 新增 POST /api/groups/preview(groups.py)、GET /api/routes/{name}/effective-order(routes.py)、GET /api/mcp/catalog(mcp_config.py),422 一律經 common.invalid(design D43)
│   │   └── mcp/                 # MCP server(M3b,design D6、D34、D35、D37)
│   │       ├── __init__.py      # 匯出 McpEndpoint、McpRuntime、SpillwayServer、mcp_catalog
│   │       ├── auth.py          # McpEndpoint(/mcp 的 ASGI wrapper:depth → Bearer → 停機 → 群組;session 綁群組)
│   │       ├── server.py        # SpillwayServer、McpRuntime、install_shutdown_hook、close_standalone_streams
│   │       ├── tools.py         # ask、list_routes、quota_status 的定義與實作
│   │       ├── events.py        # McpEvents(list_changed)
│   │       ├── catalog.py       # mcp_catalog(UI-8 資料來源)、HTTP_ERRORS、TOOL_ERRORS、SDK_TRANSPORT_ERRORS
│   │       ├── sdk_compat.py    # SDK 私有屬性的唯一存取點(get_stream_open、iter_transports)
│   │       ├── sdk_logging.py   # 丟棄 SDK 經 root logger 寫出的紀錄(避免 prompt 片段;M3b 終審)
│   │       └── bridge.py        # spillway mcp-stdio 的 stdio ↔ Streamable HTTP 轉送與錯誤對應層
│   ├── templates/
│   │   └── mcp/                 # 設定輸出模板(M3b;`<tool>.<kind>.j2`,由 TOOL_FORMATS 對應,可由多個 variant 共用;package data)
│   │       ├── claude-code.project.j2   # .mcp.json(type: http)
│   │       ├── claude-code.command.j2   # claude mcp add 命令
│   │       ├── claude-code.stdio.j2     # stdio:.mcp.json(type: stdio)
│   │       ├── codex.toml.j2            # ~/.codex/config.toml
│   │       ├── codex.command.j2         # codex mcp add 命令
│   │       ├── codex.stdio.j2           # stdio:config.toml
│   │       ├── cursor.http.j2           # ~/.cursor/mcp.json、.cursor/mcp.json
│   │       ├── cursor.stdio.j2          # stdio:~/.cursor/mcp.json
│   │       ├── gemini.http.j2           # ~/.gemini/settings.json(httpUrl)
│   │       └── gemini.stdio.j2          # stdio:~/.gemini/settings.json(gemini variants[1] 與 stdio 共用)
│   └── web/                     # Web UI(M4b,design D41):Python 端只 import 標準庫與 starlette
│       ├── __init__.py          # mount_web(app)、WEB_ROOT、ALLOWED_SUFFIXES、is_allowed_path、StaticFilter(純 ASGI 檔案過濾)、/ 的 302 轉址
│       └── static/              # package data;每頁只以 <script type="module" src="assets/js/<page>.js"> 載入
│           ├── index.html       # UI-1 總覽(/ui/)
│           ├── members.html     # UI-2 成員(#<id> 開啟該成員)
│           ├── groups.html      # UI-3 群組與 Tag
│           ├── routes.html      # UI-4 Route 清單
│           ├── route.html       # UI-4 編輯頁(?name=<route>)
│           ├── mcp.html         # UI-5 MCP 設定
│           ├── ledger.html      # UI-6 帳本
│           ├── settings.html    # UI-7 設定(#token)
│           ├── wizard.html      # 首次設定精靈
│           ├── api-reference.html # UI-8 API 參考
│           └── assets/          # app.css(共用元件)、api-reference.css、groups.css、ledger.css、mcp.css、member-form.css、members.css、overview.css、routes.css、settings.css
│               └── js/          # 共用:api.js、dom.js、ui.js(含 T9 新增的 copyToClipboard)、strings.js、member-form.js、import-dialog.js;各頁:overview.js、members.js、groups.js、routes.js、route-editor.js、mcp.js、ledger.js、settings.js、wizard.js、api-reference.js
└── tests/
    ├── __init__.py
    ├── conftest.py              # anyio_backend(全 tests/ 唯一定義)、載入 tests/fakes/plugin.py 與 tests/blackbox/plugin.py;真實 claude/codex 護欄(session 起始清理 PATH,M3a);HOME 守門;延遲 import,載入時不 import spillway(CHG-20261107-03 決策 9 ⑤)
    ├── blackbox/                # 黑箱 harness 與共用零件(CHG-20261107-03 T2,design D44):只經 HTTP、SPILLWAY_CMD 子行程與唯讀資料庫操作 spillway,不 import spillway、litellm
    │   ├── __init__.py          # 套件說明(模組清單)
    │   ├── harness.py           # Serve(serve 子行程)、run_cli、child_env、spillway_cmd、行程契約常數(spec 14);「SPILLWAY_CMD 的要求」
    │   ├── control.py           # Control:/__test__/* 的同步 client(spec 13)
    │   ├── db.py                # read_db(mode=ro)、snapshot、schema_snapshot(資料庫契約的正規化快照)、build_db(serve 啟動前建測試庫)、ACCESS_TOKEN_KEY
    │   ├── fakeapi.py           # FakeApi(行程內假上游)、shared_fake_api
    │   ├── fakemods.py          # 在暫存目錄寫出假 adapter 模組(由 tests/contract/fakemods.py 複製)
    │   ├── mcp.py               # MCP SDK 驅動(HTTP 與 mcp-stdio;由 tests/features/support/mcp_proc.py 搬來)
    │   ├── ports.py             # reserve_port(取埠並持有,不回 8787,CHG-20261228-01)、free_port(同上,持有到行程結束,CHG-20261229-02)、dead_base、lan_ip
    │   ├── mask.py              # 測試端遮罩函式與 TEST_KEY 常數(不 import spillway.redact)
    │   ├── prices.py            # litellm 價格 JSON 的檔案讀取(不 import litellm)
    │   ├── guard.py             # 執行期守門:converted_roots、sys.meta_path 阻擋器、assert_no_spillway_modules
    │   ├── plugin.py            # pytest fixture:serve_factory、bb_fake_api、blackbox_guard(autouse;由根 conftest 註冊)
    │   ├── conftest.py          # 本目錄的 fixture 說明(守門由 plugin.py 提供)
    │   ├── converted_roots.txt  # 邊界守門與執行期守門的範圍:tests/acceptance、tests/features、tests/ui、tests/parity(tests/blackbox 一律在內)
    │   ├── boundary_allowlist.toml # 邊界守門的允許清單(字面 src/spillway/ 路徑等例外,每項寫明理由)
    │   ├── impl_dependent.toml  # 實作相依清單(AM-13;換實作時要改夾具的測試)
    │   ├── test_control_contract.py # 控制介面的黑箱契約測試(一般 serve 不暴露、端點形狀與錯誤碼、STEPPED tick、HOME 檢查)
    │   ├── test_process_contract.py # 行程契約的黑箱測試(結束碼、SIGTERM、TOKEN_NOTICE、stderr、就緒)
    │   ├── test_schema_contract.py  # 資料庫契約的黑箱測試(空目錄建庫快照 = 黃金檔、表與欄和 data.md、spec 2.3 一致、v1→v2 遷移)
    │   ├── test_harness.py      # harness 與共用零件的測試
    │   ├── golden/              # schema_v1.sql(凍結的 v1 DDL)、schema_v2.json(serve 建出的資料庫的正規化快照,黃金檔)
    │   └── ui/                  # 畫面測試的頁面操作與種資料(由 tests/helpers/ui*.py 搬來的黑箱版):__init__.py(PageGuard、open_context、goto、api、db_snapshot〔唯讀〕、種資料)、ledger.py、mcp.py、members.py、overview.py、routes.py、settings.py
    ├── helpers/                 # 測試輔助套件(M3b 由 tests/helpers.py 改為套件,內容不變)
    │   ├── __init__.py          # 假金鑰 fixture、成員建構器、MemoryKeyring、dead_base、redact_tokens(M4a)
    │   ├── config_golden.py     # 黃金檔的種入資料與全表快照(M4a;T3、T4、T6 共用)
    │   ├── lockfile.py          # 雜湊 lock 解析(`parse_lock`、`canon`、`BLOCKED_LITELLM`;CHG-20261107-01)
    │   ├── live_gateway.py      # live_gateway harness:背景 thread 的 uvicorn.Server,127.0.0.1 隨機埠、create_app(port=…) 同埠(M3b)
    │   └── ui.py                # 行程內畫面 helper(M4b);CHG-20261107-03 起 tests/ui 與 behave 改用 tests/blackbox/ui/,本檔只留給 integration(test_admin_mcp_catalog 的 db_snapshot),留待黑箱化(二)處置
    ├── fakes/
    │   ├── __init__.py
    │   ├── api_upstream/        # __init__.py、__main__.py、server.py:假 API 上游(OpenAI 相容與 Anthropic 協定;三個內建 API 模組共用,M2)
    │   ├── cli_upstream/        # __init__.py、fake.py、harness.py:假 claude、codex 執行檔(以 sys.executable 產生的 wrapper)、控制檔與記錄檔協定(M3a,design D5)
    │   ├── claude_cli/          # __init__.py:claude_cli 的 call_status_harness(供 tests/contract/test_call_status.py,M3a)
    │   ├── codex_cli/           # __init__.py:codex_cli 的 call_status_harness(M3a)
    │   ├── plugin.py            # `fake_api` pytest fixture(由 tests/conftest.py 以 pytest_plugins 載入)
    │   ├── test_api_upstream.py # 假 API 上游自身的測試
    │   └── test_cli_upstream.py # 假 CLI 與護欄自身的測試(M3a)
    ├── contract/                # __init__.py、fakemods.py(在暫存目錄寫出假 adapter 模組)、test_dependency_lock.py(雜湊 lock 檔契約,CHG-20261107-01)、test_adapter_contract.py、test_call_status.py、test_env_names.py(M4a:環境變數名與 adapters 字面值、模板、catalog 相等)、test_exclude_reasons.py、test_import_admin_parity.py(M4a:匯入與管理 API 規則一致)、test_layering.py(分層與 SQL 位置)、test_public_imports.py、test_public_imports_admin.py(含 /api/mcp/config、M4a 新端點)、test_public_imports_routing.py、test_blackbox_boundary.py(黑箱邊界的靜態守門,CHG-20261107-03)、test_schema_python.py(Python 版與黑箱契約的對照:MIGRATIONS 與黃金檔、schema.sql 與 d89118c、字面常數;CHG-20261107-03)、test_cargo_lock.py(Rust 的 Cargo.lock 與 lock-audit.toml:checksum、上架滿 7 天、無 yanked、直接相依在核准清單內、平台限定相依、Slint 無預設功能與 Skia;CHG-20261201-02)、test_gen_licenses.py(scripts/gen_licenses.py 的集合檢查與輸出;CHG-20261201-02 T14);無 conftest
    ├── unit/                    # conftest.py、test_check_venv_integrity.py(CHG-20261107-01)、test_venv_matches_lock.py(漂移偵測,CHG-20261107-01)、test_clock.py、test_configio_dump.py(M4a)、test_configio_parse.py(M4a)、test_credentials.py、test_domain_constants.py、test_effort.py、test_estimate.py、test_estimate_review_w3.py、test_helpers.py、test_ledger.py、test_quota.py、test_quota_rows.py(M3b)、test_redact.py、test_settings.py、test_web_assets.py(M4b:禁用字樣靜態掃描、無 inline script/style、導覽一致、web 的 import 邊界、package-data glob)、test_local_gate_script.py(scripts/local_gate.sh 的環境、絕對路徑、SIGINT 檢查與失敗內容檔,CHG-20261216-01);只有 unit/conftest.py
    │   ├── adapters/            # __init__.py、cases.py、test_api_calls.py、test_api_manifests.py、test_claude_cli.py、test_codex_cli.py、test_litellm_module.py、test_review_w3_fixes.py
    │   ├── adapters_base/       # __init__.py、test_api_adapter_seams.py、test_classify.py、test_cli_common.py(M3b)、test_cli_cwd_adapters.py(M3b)、test_cli_prompt.py、test_cli_runner.py、test_effort_and_protocol.py、test_litellm_call.py、test_litellm_logger.py、test_manifest.py、test_probe.py、test_registry.py、test_review_w3_fixes.py
    │   ├── api/                 # test_admin_invalid.py(M4b)、test_drain.py(M3b;無 __init__.py)
    │   ├── data/                # config_golden.yaml(設定匯出黃金檔,M4a;每欄都有非預設值)
    │   ├── routing/             # __init__.py、helpers.py、router_helpers.py、test_estimate_cli_regression.py、test_filter.py、test_planner_selector.py、test_router.py、test_router_cli_slots.py、test_target_resolver.py
    │   └── store/               # test_db_conn.py、test_migration_nonempty.py、test_migration_v1_v2.py、test_repo.py、test_read_tx.py(M4b)、test_repo_cooldowns.py、test_repo_queries.py、test_schema.py(無 __init__.py)
    ├── integration/             # __init__.py、conftest.py、test_app_admin_mount.py、test_errors_openai.py、test_graceful_shutdown.py、test_host_origin.py(M3b)、test_init_token.py、test_keyring_credential.py、test_mcp_stdio.py(M3b)、test_openai_api.py、test_request_conn.py、test_retention_schedule.py、test_review_final_u10.py、test_review_w6_openai.py、test_router_cli_concurrency.py、test_serve.py、test_test_control.py(CHG-20261107-03:控制介面與旋鈕的 Python 專屬接線)、test_web_static.py(M4b:mount_web 與 SecurityHeadersMiddleware 的路徑、標頭、方法、檔案過濾)
    │   ├── admin/               # 管理 API 整合測試:__init__.py、conftest.py(make_app 呼叫 create_app())、helpers.py、test_admin_adapters.py、test_admin_app_state.py、test_admin_config_io.py(M4a)、test_admin_dashboard.py、test_admin_delete_cascade.py、test_admin_deployments.py、test_admin_groups.py、test_admin_health_invalidate.py、test_admin_ledger.py、test_admin_ledger_csv.py(M4a)、test_admin_mcp_catalog.py(M4b)、test_admin_mcp_config.py(M3b)、test_admin_route_class.py、test_admin_routes.py、test_admin_secret_keys.py、test_admin_settings.py、test_admin_settings_overview.py(M4a)、test_admin_token_rotate.py、test_errors_admin.py、test_review_w6_admin.py
    │   └── mcp/                 # MCP 整合測試(M3b):__init__.py、conftest.py(live_gateway fixture;註明 ASGITransport 只用於 HTTP 層與 POST 類工具呼叫)、test_live_gateway.py、test_mcp_auth.py、test_mcp_catalog.py、test_mcp_groups.py、test_mcp_list_changed.py、test_mcp_log_leak.py、test_mcp_quota_queries.py、test_mcp_shutdown.py、test_mcp_tools.py、test_mcp_version.py(M4b:serverInfo.version)、test_sdk_compat.py(絆線)
    ├── ui/                      # 畫面測試(M4b,pytest + Playwright;design D41):__init__.py(避免與 tests/unit 同名衝突)、conftest.py(make_ui_gateway〔CHG-20261107-03 起為 tests.blackbox.harness.Serve 子行程〕、fake_api、假 CLI、module 範圍的 playwright/browser、new_page、expect_http_errors marker、事件迴圈 teardown 斷言;黑箱,只 import tests.blackbox)、test_shell.py(10 頁骨架、導覽、api.js/dom.js、對話框)、test_overview.py、test_members.py、test_groups.py、test_routes.py、test_mcp.py、test_api_reference.py、test_ledger.py、test_settings.py、test_wizard.py
    ├── features/                # behave:__init__.py、environment.py(含真實 claude/codex 護欄)、m2_adapters.feature、m2_context.feature、m2_estimate.feature、m2_quota.feature、m2_routing.feature、m2c_cleanup.feature、m3a_cli.feature、m3b_mcp.feature(M3b)、m4a_config.feature(M4a)、m4b_ui.feature(M4b,10 個情境);environment.py 由 T9 新增只限 m4b_ui 的 Playwright before_feature/after_feature;CHG-20261107-03 起黑箱(after_all 執行期守門)
    │   ├── steps/               # adapters_steps.py、cleanup_ac4_steps.py、cleanup_admin_steps.py、cleanup_health_steps.py、common_steps.py、context_steps.py、estimate_steps.py、m3a_steps.py、m3b_steps.py(M3b)、m4a_steps.py(M4a)、m4b_steps.py(M4b,T9 新增;CHG-20261107-03 起只匯入 tests/blackbox/ui/)、quota_steps.py、routing_steps.py
    │   └── support/             # __init__.py、gateway.py(每個情境一個 serve 子行程,經 tests.blackbox.harness.Serve 與 /__test__/*;CHG-20261107-03 T4)
    ├── parity/                  # 跨實作一致性(CHG-20261108-01;spec 15;黑箱範圍):__init__.py、gaps.py(差距機制 pytest plugin 與命令列)、behave_gate.py(behave 的差距判定)、rust_gaps.toml(差距清單)、protected.toml(不得列入差距清單的測試)、env_limits.toml(本機閘的具名環境限制,CHG-20261202-01;P95 上限 max_p95_ms,CHG-20261229-01)、runner.py(差分 runner)、normalize.py(正規化與比較)、corpus.py(語料)、mutant_wrapper.py(突變 wrapper,本階段的第二側)、gate_report.py(閘報告與 pytest 結果 plugin)、test_capture.py、test_gaps_file.py、test_gate_report.py、test_mutation.py、test_no_secrets.py、test_normalize.py、test_self_compare.py、test_spec_table.py;CHG-20261201-02 新增 rust_smoke.py(本機閘第二側的冒煙前提:init、就緒、200、SIGTERM、無 panic)、test_cross_open.py(兩實作開同一資料目錄,雙向:snapshot 不變、持鎖互斥、SIGKILL 後可開、不重印 TOKEN_NOTICE、token 互通;AM-14)、test_cross_quota.py(成員額度對 GET /api/dashboard)、test_cross_members.py(成員讀寫、寫入驗證語料、模組清單;CHG-20261207-01)、test_cross_mcp.py(store::mcp 對 GET /api/mcp/config、/api/mcp/catalog)、test_cross_settings.py(CHG-20261207-05:YAML 讀取器對 PyYAML、匯出逐位元組、upsert 與匯入逐步對照 POST /api/config/import、檔案模型變體、匯出與 replace 雙向往返)、test_cross_routes.py(CHG-20261207-02:群組與 route 雙向讀寫、資料列逐位元組相同、名稱字元、試算對 POST /api/routes/{name}/dry-run)、test_cross_logs.py(日誌遮罩對 Python 的 redact)、test_cross_overview.py(總覽的每日彙總、摘要與清除冷卻)、test_cross_ledger.py(帳本清單、payload、彙總、CSV 對 Python 版 API;CHG-20261207-04)、test_rust_compare.py(Python 對 SPILLWAY_PARITY_CMD_B 的語料比對,差距以 strict xfail 套用);CHG-20261204-01 新增 test_cross_catalog.py(Python 版建成員、群組、route → Rust store::catalog 讀出相同清單);rust_gaps.toml 改為依 Rust 骨架實際收集結果產生
    │   ├── features/            # parity.feature、steps/parity_steps.py(比對工具自身的行為情境;不在 tests/features 的基準內)
    │   └── skeleton/            # Rust 骨架的行為情境(CHG-20261201-02 T10;本機閘 behave_skeleton、behave_skeleton_rust):environment.py、rust_skeleton.feature、steps/skeleton_steps.py
    └── acceptance/              # __init__.py、conftest.py(CHG-20261107-03 起 serve 一律為子行程〔tests/blackbox/plugin.py 的 serve_factory〕;test_key_env、artifacts_dir)、machine_load.py(讀 `/proc` 記錄量測前後的機器負載,CHG-20261230-01)、perf.py、procs.py、results.py、seed.py(含 2 個 cli 成員)、test_ac07_dry_run_p95.py、test_m3a_operation.py、test_m3b_operation.py(M3b 操作驗收:認證/工具、list_changed、stdio、停機)、test_m4a_operation.py(M4a 操作驗收:匯出、往返、merge、dry_run、replace 備份、CSV、總覽、max_sessions)、test_m4b_operation.py(M4b 操作驗收,T9 新增:精靈計時、8 個畫面、拖曳、匯入確認、AC-10 往返、NFR-4 搜尋)、test_nfr1_dry_run_p95.py(M3b 補 task route 變體)、test_nfr2_dashboard_p95.py、test_nfr3_bind.py、test_nfr4_prescan.py、test_nfr5_payload_expiry.py、test_operation.py
```

樹狀中的 `src/`、`tests/` 與 `rust/`(每個 crate 都有 `Cargo.toml`,樹狀省略;`crates/*/src/`、`tests/` 與 `res/` 的檔名以註解列出;CHG 分支上的 `rust/poc/` 已於 CHG-20261201-02 T15 刪除,不列入)與 `git ls-tree -r HEAD --name-only` 一致(adapter 模組資料夾內的四個檔、`web/static/assets/` 的 CSS 與 JS,以及 `tests/fakes`、`tests/contract`、`tests/unit`、`tests/integration`、`tests/features`、`tests/acceptance`、`tests/ui`、`tests/blackbox/ui`、`tests/parity` 的檔名以註解列出)。

## 資料目錄(repo 外;design D8)

```
$SPILLWAY_HOME/                  # 未設時為 platformdirs.user_data_dir("spillway")
├── spillway.db                  # SQLite(schema v2);WAL 模式另有 spillway.db-wal、spillway.db-shm
├── spillway.lock                # 資料目錄鎖(serve 與桌面程式持有到行程結束;init 執行期間持有;POSIX flock、Windows LockFileEx;design D28、data.md)
├── desktop.json                 # Rust 桌面程式的偏好(側欄摺疊、上次頁面、縮到系統匣、埠號、日誌保存、低額度通知與已通知紀錄;CHG-20261201-02、CHG-20261207-05,data.md「桌面程式偏好檔」);Python 版不讀寫
├── spillway.db.v1.bak           # v1→v2 升級前的備份(單一檔案);已存在時另存 spillway.db.v1.bak.<UTC 時間戳記>
├── backups/                     # 設定匯入 replace 前的自動備份(M4a,design D38):config-<UTC yyyymmddThhmmssZ>.yaml(同名時 -2、-3…;不覆寫、不自動清理);目錄新建時 0700、檔案 0600
├── logs/                        # Rust 版的日誌檔 spillway-YYYYMMDD-NNN.jsonl(data.md「日誌檔」;寫入端尚未接上);Python 版不寫,serve 的輸出只到 stdout、stderr
└── work/
    ├── claude/                  # claude_cli 未設定 params.cwd 時的工作目錄(spillway init 建立)
    └── codex/                   # codex_cli 未設定 params.cwd 時的工作目錄(spillway init 建立)
```

## 各目錄職責

| 路徑 | 職責 | 對應邏輯模組 |
|------|------|--------------|
| `src/spillway/api/` | HTTP 介面;`admin/` 為管理 API 套件(含 MCP 設定輸出 `mcp_config.py`、設定檔模型 `config_file.py` 與匯入匯出端點 `config_http.py`、畫面用的讀取端點);`host_origin.py` 全端點 Host/Origin;`http_headers.py` 安全標頭(M4b);`drain.py` 停機期滿 helper | `api.openai`、`api.admin`、`api.deps`、`api.host_origin`、`api.http_headers`、`api.drain` |
| `src/spillway/api/mcp/` | MCP server、stdio 橋接(`bridge.py`)、UI-8 資料來源(`catalog.py`)、SDK 私有屬性存取(`sdk_compat.py`) | `api.mcp`、`api.mcp.bridge` |
| `src/spillway/templates/mcp/` | MCP 設定輸出模板(`<tool>.<kind>.j2`,由 `TOOL_FORMATS` 對應,可跨 variant 共用) | `api.admin.mcp_config` |
| `src/spillway/web/` | Web UI(M4b):`__init__.py` 掛載與檔案過濾;`static/` 為靜態 HTML、CSS、ES module JS(不經建置;package data) | `web` |
| `src/spillway/configio.py` | 設定檔格式與匯入匯出(應用層;不可 import `spillway.api*`) | `configio` |
| `src/spillway/routing/` | 路由管線 | `routing` |
| `src/spillway/adapters/base/` | adapter 共用契約、自動發現、訊號歸類與 effort 轉換、CLI 子行程執行器與共用輔助(`cli_runner.py`、`cli_prompt.py`、`cli_common.py`) | `adapters.base` |
| `src/spillway/adapters/<module>/` | 一種 AI 一個模組 | `adapters.<module>` |
| `tests/contract/` | adapter 合約測試、分層 import 檢查 | — |
| `src/spillway/store/` | SQLite | `store` |
| `tests/fakes/` | 假上游(Guideline Q1);API 共用 `api_upstream/`,CLI 共用 `cli_upstream/`(各 CLI 模組的 harness 在 `<module>/`) | — |
| `tests/features/` | behave 行為情境與步驟 | — |
| `tests/parity/` | 跨實作一致性:差距清單與 strict 預期失敗、差分比對(spec 15)、本機閘報告;不 import `spillway`、`litellm`;`protected.toml` 的修改走安全邊界停點 | — |
| `tests/blackbox/` | 黑箱 harness、共用零件與契約測試(控制介面、行程、資料庫 schema);本目錄與 `converted_roots.txt` 列出的目錄不得 import `spillway`、`litellm`(靜態與執行期守門,design D44);共用零件只在這裡新增 | — |
| `tests/helpers/` | 測試輔助套件(unit 與 integration 使用;黑箱目錄不可 import);`live_gateway.py` 為需要 GET SSE、`list_changed`、stdio 或停機的測試用的背景 uvicorn harness;`config_golden.py` 為黃金檔的種入資料與全表快照;`ui.py` 為行程內畫面 helper,CHG-20261107-03 起只留給 integration(畫面測試與 behave 改用 `tests/blackbox/ui/`) | — |
| `tests/ui/` | 畫面測試(pytest + Playwright,Chromium 1248 headless);全量 `pytest -q` 包含本目錄;主 thread 不可使用 asyncio | — |
| `tests/unit/data/` | 單元測試的資料檔(設定匯出黃金檔 `config_golden.yaml`;改動須經修改治理) | — |
| `artifacts/` | 驗收與量測產物,不進版控;每筆 CHG 一個子目錄(`m2/`、`m2c/`、`m3a/`、`m3b/`、`m4a/`、`m4b/`、`m5a/`、`m5b/`),本機閘報告在 `gate/`;`SPILLWAY_IMPL=rust` 時只有 `m2/acceptance-results.json` 改寫入 `m2/rust/`,其餘驗收產物不分流(CHG-20261108-01「後續 CHG」);例外:`m5a/baseline/` 為驗收對照用的基準清單,進版控 | — |
| `tests/acceptance/` | 驗收項,檔名帶 AC 編號 | — |
| `rust/` | Rust 版 workspace(CHG-20261201-02):`Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`、相依稽核檔 `supply-chain/lock-audit.toml`;新增直接相依須先列入 CHG 的核准清單並重產稽核檔 | logical.md「Rust 版模組」 |
| `rust/crates/spillway-platform/` | 作業系統呼叫(鎖、Known Folder、訊息框、認證管理員、登入啟動、檔案對話框、系統通知、登出監看、`Secret`) | `spillway-platform` |
| `rust/crates/spillway-core/` | 資料目錄演算法、資料庫開啟與 schema、存取 token、`quota`(成員額度)、`store/`(桌面各頁的查詢與寫入;`catalog` 唯讀清單、`logs` 日誌檔、`log_sink` 日誌寫入執行緒) | `spillway-core` |
| `rust/crates/spillway-http/` | HTTP 服務(前置層、`/api/settings*`、測試控制介面) | `spillway-http` |
| `rust/crates/spillway-rs/` | 命令列 `spillway-rs`(`serve`、`init`) | `spillway-rs` |
| `rust/crates/spillway-desktop/` | 桌面程式 `spillway-desktop`(Slint 外殼、各頁元件與控制器、共用元件、資料服務、系統匣、背景閘道、`desktop.json`)與 GUI 測試第 2、3 層 | `spillway-desktop` |
| `rust/crates/spillway-desktop-e2e/` | GUI 測試第 4 層(UIA 驅動真實執行檔) | `spillway-desktop-e2e` |
| `scripts/` | 本機閘、venv 檢查、Rust 相依稽核檔與授權產生、圖示產生、Windows 打包 | — |

## 命名與放置規則

- 套件採 `src/` layout;模組名小寫底線。
- 新增一種 AI:只新增 `adapters/<module>/` 子套件(含 `MANIFEST`、`create()`、`models.yaml`、`README.md`)與 `tests/fakes/<module>/`,不修改任何既有檔案;須通過 `tests/contract/`(design D11)。模組名小寫底線,`provider` 值用連字號(例:模組 `gemini_cli` 處理 provider `gemini-cli`)。
- 新增或下架某個 AI 的模型:只改該模組的 `models.yaml`(design D12)。
- 新增 MCP 設定輸出的工具:只加 `templates/mcp/<tool>.<kind>.j2`(可共用既有模板)與 `api/admin/mcp_config.py` 的 `TOOL_FORMATS` 一行(spec 8.2.3、design D36)。
- 驗收測試檔名 `test_ac<編號>_<簡述>.py`(例:`test_ac07_dry_run_p95.py`),NFR 量測檔名 `test_nfr<n>_<簡述>.py`,讓 ACC 可直接指到。以行為情境驗證的 AC(M2:AC-3、4、5、13、14、15、18、19)放在 `tests/features/m2_*.feature`,情境標題帶 AC 編號。
- 黑箱測試(CHG-20261107-03):`tests/blackbox/`、`tests/features/`、`tests/acceptance/`、`tests/ui/`、`tests/parity/` 只經 HTTP、`SPILLWAY_CMD` 子行程與唯讀資料庫操作 spillway,只可 import `tests.blackbox.*` 與 `tests.fakes.{api_upstream,cli_upstream}`;字面指向 `src/spillway/` 的路徑須列入 `tests/blackbox/boundary_allowlist.toml` 並寫明理由;新轉換的目錄加一行到 `tests/blackbox/converted_roots.txt`。
- 不在 repo 存任何憑證、資料庫檔或 payload;資料目錄在 repo 外(design D8)。測試一律以 `tmp_path` 為 `SPILLWAY_HOME`,不可讀寫擁有者的資料目錄。
