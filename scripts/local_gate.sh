#!/bin/bash
# 本機閘(CHG-20261108-01 T4;AM-11;CHG-20261201-02 T10):Python 全量閘四段 + tests/parity + Rust 側,結果寫入 artifacts/gate/<sha>.json。
#
#   SPILLWAY_PARITY_CMD_B=<Rust 版 spillway-rs 路徑> scripts/local_gate.sh
#
# 必須前景執行(含 SIGINT 類測試,不可放到背景);全程超過 10 分鐘。任一段失敗就以非 0 結束,但每一段都會跑完並回報。
# 終端輸出只有測試 id、狀態與計數,不轉印失敗內容(可能含秘密;spec 15.10.4)。pytest 段失敗時,失敗內容(--tb=short)
# 寫到 artifacts/gate/<sha>-failures.log(權限 600,artifacts/ 不進 git;CHG-20261216-01 決策 9 (d)),不印到終端。
#
# 環境(CHG-20261216-01 決策 9):本腳本自己設 PATH(~/.cargo/bin)、RUSTUP_AUTO_INSTALL=0、PYTHONPATH;
# SPILLWAY_PARITY_CMD_B 的執行檔轉成絕對路徑;SIGINT 被忽略(例如以 nohup 或 & 放到背景)時拒絕執行,結束碼 2。
#
# 第二實作(DIR-5 規則 5 (c)):未設 SPILLWAY_PARITY_CMD_B、或其執行檔不存在、不可執行,判失敗(結束碼 1),不得略過。
# 第一側(Python)各段看不到 SPILLWAY_PARITY_CMD_B 與 SPILLWAY_CMD;需要第二實作的段落(skeleton、cross-open、Rust 側)明確帶入。
#
# 環境限制(CHG-20261202-01):在 WSL 上,tests/parity/env_limits.toml 列出的 3 個 P95 測試照常執行;其 failed 在量到 P95 且
# 不超過 max_p95_ms 時由 gate_report 列為 env_limited,不使 Python 段失敗;沒有量到 P95 的失敗照常判失敗。
# P95 超過 max_p95_ms 時,全部段落跑完後只重跑超過的測試,最多 2 次(p95_retest_1、p95_retest_2):
# 任一次回到上限內就只列警告,都超過才判失敗(CHG-20261229-01)。
# 每次 P95 量測(含重測)當時的機器負載列在報告的 environment.load_by_part,只供查原因,不影響判定;在 WSL 看不到 Windows
# 主機的負載(CHG-20261230-01)。
# 效能測試會受同機負載影響(重負載下 P95 曾到 50–60 ms):
# 跑閘時不要同時跑其他重負載(建置、其他專案的容器或測試)。

set -u

# SIGINT 被忽略時,含 Ctrl+C 的測試結論不可信(12-14 背景啟動的教訓);SigIgn 的位元 1 是 SIGINT
sigign=$(awk '/^SigIgn:/{print $2}' /proc/$$/status 2>/dev/null)
if [ -n "$sigign" ] && (( (16#$sigign & 2) != 0 )); then
  echo "local_gate: SIGINT 被忽略(SigIgn=$sigign);請以前景或 setsid -f 執行,不要用 nohup 或 &" >&2
  exit 2
fi
export PATH="$HOME/.cargo/bin:$PATH" RUSTUP_AUTO_INSTALL=0

ROOT=$(cd "$(dirname "$0")/.." && pwd) || exit 2
cd "$ROOT" || exit 2
PY=.venv/bin/python
if [ ! -x "$PY" ]; then
  echo "local_gate: 找不到 $PY" >&2
  exit 2
fi
B=${SPILLWAY_PARITY_CMD_B:-}
if [ -z "$B" ]; then
  echo "local_gate: 未設 SPILLWAY_PARITY_CMD_B(Rust 版執行檔);雙實作閘不得略過(DIR-5 規則 5 (c))" >&2
  exit 1
fi
read -r B_EXE B_ARGS <<<"$B"
if [ ! -f "$B_EXE" ] || [ ! -x "$B_EXE" ]; then
  echo "local_gate: SPILLWAY_PARITY_CMD_B 的執行檔不存在或不可執行:$B_EXE" >&2
  exit 1
fi
# 各段的工作目錄不同:轉成絕對路徑(CHG-20261216-01 決策 9 (b))
B_EXE=$(realpath "$B_EXE") || exit 2
B="$B_EXE${B_ARGS:+ $B_ARGS}"
SHA=$(git rev-parse HEAD) || exit 2
START_STATUS=$(git status --porcelain) || exit 2
if [ -n "$START_STATUS" ]; then DIRTY=1; else DIRTY=0; fi
# 報告只來自這一次執行:中途中止或彙整被拒時,不留下同一 commit 的舊結論
FAILURES="artifacts/gate/$SHA-failures.log"
rm -f "artifacts/gate/$SHA.json" "$FAILURES"

export PYTHONPATH="$ROOT/src" LITELLM_LOCAL_MODEL_COST_MAP=True
for name in SPILLWAY_CMD SPILLWAY_IMPL SPILLWAY_PARITY_CMD_B SPILLWAY_BLACKBOX_GUARD PYTEST_ADDOPTS PYTEST_PLUGINS; do
  if [ -n "${!name:-}" ] && [ "$name" != SPILLWAY_PARITY_CMD_B ]; then echo "local_gate: 清除環境變數 $name(受測範圍不受呼叫端環境影響)"; fi
  unset "$name"
done

# 各段的結果檔(behave json 含失敗內容)只放暫存目錄,結束時刪除;artifacts/ 只留彙整後的報告。
WORK=$(mktemp -d "${TMPDIR:-/tmp}/spillway-gate.XXXXXX") || exit 2
trap 'rm -rf "$WORK"' EXIT
PARTS="$WORK/parts.tsv"
: >"$PARTS"

record() {  # 段名 種類 結束碼 秒數 結果檔
  printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "$5" >>"$PARTS"
  echo "== $1: exit=$3 seconds=$4"
}

run_pytest() {  # 段名 pytest 參數...
  local name=$1 out="$WORK/$1.json" txt="$WORK/$1.txt" start=$SECONDS rc
  shift
  # --tb=short 的完整輸出只寫暫存檔;終端只印最後的總計一行(失敗內容不上終端)
  "$PY" -m pytest -q --tb=short -rN -p no:cacheprovider -p tests.parity.gate_report "--gate-results=$out" "$@" >"$txt" 2>&1
  rc=$?
  tail -n 1 "$txt"
  if [ "$rc" -ne 0 ]; then
    mkdir -p artifacts/gate
    (umask 077; { echo "===== $name(exit=$rc)"; cat "$txt"; } >>"$FAILURES")
  fi
  record "$name" pytest "$rc" "$((SECONDS - start))" "$out"
}

run_behave() {  # 段名 feature 根目錄
  local name=$1 root=$2 out="$WORK/$1.json" log="$WORK/$1.log" start=$SECONDS rc_behave rc_gate rc
  # behave 自己的輸出含失敗內容,只寫暫存檔。判定(CHG-20261108-01「後續 CHG」②):情境的成敗只看 behave_gate(對照差距清單,
  # 只印 id 與狀態);behave 的結束碼在 rust 下會因預期失敗的差距情境而非 0,不能直接採用。before_all/after_all 的失敗不在
  # json 內,另由輸出中的 HOOK-ERROR 判定,與情境失敗分開。
  "$PY" -m behave "$root" -f json -o "$out" -f plain -o "$log" >/dev/null 2>&1
  rc_behave=$?
  "$PY" -m tests.parity.behave_gate "$out" --root "$root" 2>&1
  rc_gate=$?
  rc=$rc_gate
  if grep -qE 'HOOK-ERROR in (before|after)_all' "$log" 2>/dev/null; then
    echo "hook_error:$root(before_all/after_all)"
    rc=1
  elif [ "$rc_behave" -ne 0 ] && [ "$rc" -eq 0 ] && [ "${SPILLWAY_IMPL:-}" != rust ]; then
    rc=$rc_behave   # Python 側沒有預期失敗:behave 非 0 而 gate 判 0 時不採信
  fi
  record "$name" behave "$rc" "$((SECONDS - start))" "$out"
}

run_plain() {  # 段名 指令...
  local name=$1 start=$SECONDS rc
  shift
  "$@" 2>&1 | tail -15
  rc=${PIPESTATUS[0]}
  record "$name" plain "$rc" "$((SECONDS - start))" ""
}

echo "local_gate: HEAD $SHA"
# ---- 第一側:Python 全量閘四段(CHG-20261107-03)
run_pytest pytest_full
# shellcheck disable=SC2046  # 目錄清單依空白切開
SPILLWAY_BLACKBOX_GUARD=1 run_pytest pytest_guard tests/blackbox $(grep -v -e '^#' -e '^$' tests/blackbox/converted_roots.txt)
run_behave behave_features tests/features
run_plain compare "$PY" artifacts/m5a/baseline/compare.py --behave-json "$WORK/behave_features.json"
# parity(Python 對 Python 與突變 wrapper)
run_pytest pytest_parity tests/parity
run_behave behave_parity tests/parity/features
# Rust 骨架的行程契約(受測 Python;「另一實作」為 Rust)與兩實作開同一資料目錄(AM-14)、
# Rust 讀 Python 版建立的資料(CHG-20261204-01;分頁 CHG 新增的 test_cross_<領域>.py 自動納入,不必改本檔)
SPILLWAY_PARITY_CMD_B=$B run_behave behave_skeleton tests/parity/skeleton
SPILLWAY_PARITY_CMD_B=$B run_pytest pytest_cross tests/parity/test_cross_*.py

# ---- 第二側:Rust(SPILLWAY_IMPL=rust 套用 tests/parity/rust_gaps.toml)
run_plain rust_smoke "$PY" -m tests.parity.rust_smoke "$B"
SPILLWAY_CMD=$B SPILLWAY_IMPL=rust SPILLWAY_BLACKBOX_GUARD=1 SPILLWAY_PARITY_CMD_B=$B \
  run_pytest pytest_rust tests/blackbox --ignore=tests/blackbox/test_harness.py tests/acceptance tests/ui \
  tests/parity/test_rust_compare.py
SPILLWAY_CMD=$B SPILLWAY_IMPL=rust run_behave behave_rust tests/features
SPILLWAY_CMD=$B SPILLWAY_IMPL=rust run_behave behave_skeleton_rust tests/parity/skeleton

# ---- P95 超過上限時重測(CHG-20261229-01 決策 2):放在最後,讓短暫的機器負載有時間結束。
# 列不出清單時不重測;超過上限的項目沒有被解除,仍由最後的彙整判失敗。
for n in 1 2; do
  RETEST=$("$PY" -m tests.parity.gate_report --list-retests --parts "$PARTS") || break
  [ -n "$RETEST" ] || break
  mapfile -t RETEST_IDS <<<"$RETEST"
  run_pytest "p95_retest_$n" "${RETEST_IDS[@]}"
done

# 全程超過 10 分鐘:期間 HEAD 或工作目錄有變動時,報告不能代表 $SHA
if [ "$(git rev-parse HEAD)" != "$SHA" ] || [ "$(git status --porcelain)" != "$START_STATUS" ]; then
  echo "local_gate: 執行期間 HEAD 或工作目錄有變動"
  DIRTY=1
fi
"$PY" -m tests.parity.gate_report --sha "$SHA" --dirty "$DIRTY" --parts "$PARTS" --out "artifacts/gate/$SHA.json"
exit $?
