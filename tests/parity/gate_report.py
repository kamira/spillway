"""本機閘的結果彙整(CHG-20261108-01 T4;AM-11)。不 import spillway,不讀環境變數。

三個用途,都由 `scripts/local_gate.sh` 呼叫:

- pytest plugin:`-p tests.parity.gate_report --gate-results=FILE`,以 node ID 記錄每個測試的結果。用命令列選項而不是環境變數:
  測試自己開的內層 pytest 不會繼承。
- 命令列:`python -m tests.parity.gate_report --sha SHA --dirty 0|1 --parts PARTS.tsv --out FILE`,寫出 `artifacts/gate/<sha>.json`。
  結束碼 0 全部通過、1 有一段未通過、2 輸入不合法或報告含 sentinel(此時不寫檔)。
- 命令列:`python -m tests.parity.gate_report --list-retests --parts PARTS.tsv`,列出需要重測的 P95 測試,不寫檔。

報告與 stdout 只有測試 id、狀態與計數,沒有錯誤內容(15.10.4)。

CHG-20261201-02 T10(CHG-20261108-01「後續 CHG」Rust 骨架段 ① ⑥):
- 段落有第一側(Python,`PYTHON_PARTS`)與第二側(Rust,`RUST_PARTS`);命令列一律要求 `REQUIRED_PARTS` 全部出現(缺段判失敗)。
- 一段通過:結束碼 0、有結果檔、`failed` 清單為空(第二側的 behave 段扣除差距清單內、已由 `behave_gate` 驗證為預期失敗的情境,
  列在 `expected_failures`)、pytest 段不可全部 skip。模組層級的 skip 以模組 node ID 記為 skipped 並列出。
- 兩側 id 比對依 `ID_PAIRS` 配對;pytest 只比共用根目錄(`SHARED_PYTEST_ROOTS`,扣除 `RUST_EXCLUDED`)。差異必須都已登記
  (差距清單,以及 `impl_dependent.toml` 中 rust 下不適用或已替代的項目)。

CHG-20261202-01 決策 3 選項 A(環境限制):`env_limits.toml` 列出的 pytest node id,在 `detect_platform()` 與其 `platform`
相符時,第一側 pytest 段中狀態為 failed 的這些測試改列 `env_limited_failures`,不使該段失敗;此時 pytest 的結束碼 1 也接受
(其他結束碼仍判失敗)。門檻與測試本身不變;報告的 `environment` 列出平台、套用的 id 與 `acceptance-results.json` 的量測值。

CHG-20261229-01(P95 上限):環境限制只接受「量到 P95 且不超過 `max_p95_ms`」的失敗。量測值由測試以 `record_property("p95_ms", …)`
附上,plugin 逐段記錄;沒有量測值的失敗(例如 HTTP 錯誤)照常判失敗。超過上限的 id 由 `--list-retests` 列出,`local_gate.sh`
在全部段落之後重測(`RETEST_PARTS`,最多 2 次):任一次重測回到上限內就解除並列為警告,否則該段失敗。
報告的 `environment.p95_by_part` 是各段的 P95,以它為準;`measurements` 只有最後一次量測(有重測時是重測的數字;
這次沒有量到時,可能是前一次執行留下的數字)。

CHG-20261230-01(機器負載):P95 測試另以 `record_property("machine_load", …)` 附上計時期間的負載,逐段列在
`environment.load_by_part`。只收 `tests/acceptance/machine_load.py` 的 `FIELDS` 中有限的數字;只供查原因,判定不讀它。
"""
from __future__ import annotations

import argparse
import json
import math
import sys
import tomllib
from collections.abc import Collection, Iterable, Mapping
from datetime import UTC, datetime
from pathlib import Path
from typing import Any, NamedTuple

import pytest

from tests.acceptance.machine_load import FIELDS as LOAD_FIELDS

FORMAT = "spillway-local-gate/1"
PYTHON_PARTS = ("pytest_full", "pytest_guard", "behave_features", "compare", "pytest_parity", "behave_parity",
                "behave_skeleton", "pytest_cross")
RUST_PARTS = ("rust_smoke", "pytest_rust", "behave_rust", "behave_skeleton_rust")
REQUIRED_PARTS = PYTHON_PARTS + RUST_PARTS
RETEST_PARTS = ("p95_retest_1", "p95_retest_2")   # 只在 P95 超過上限時出現(CHG-20261229-01)
P95_PROPERTY = "p95_ms"
LOAD_PROPERTY = "machine_load"
ID_PAIRS = (("pytest_guard", "pytest_rust"), ("behave_features", "behave_rust"), ("behave_skeleton", "behave_skeleton_rust"))
SHARED_PYTEST_ROOTS = ("tests/blackbox/", "tests/acceptance/", "tests/ui/")
RUST_EXCLUDED = ("tests/blackbox/test_harness.py",)
_NOT_FAILED = ("passed", "skipped", "xfailed", "xpassed")
_RESULTS_KEY = pytest.StashKey[dict[str, str]]()
_P95_KEY = pytest.StashKey[dict[str, float]]()
_LOAD_KEY = pytest.StashKey[dict[str, dict[str, float]]]()
_REPO = Path(__file__).resolve().parents[2]
ENV_LIMITS_FILE = _REPO / "tests" / "parity" / "env_limits.toml"
ACCEPTANCE_RESULTS = _REPO / "artifacts" / "m2" / "acceptance-results.json"
OSRELEASE = Path("/proc/sys/kernel/osrelease")
PLATFORMS = ("wsl",)
_PYTEST_TESTS_FAILED = 1   # pytest ExitCode.TESTS_FAILED;其他非 0 結束碼(中斷、內部錯誤、用法錯誤、沒有測試)一律判失敗


class EnvLimit(NamedTuple):
    id: str
    platform: str
    result_key: str
    reason: str
    since: str
    max_p95_ms: float


def _number(value: Any) -> float | None:
    """有限的數字才算量測值(bool、NaN、無限大、字串都不算)。"""
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    try:
        number = float(value)
    except OverflowError:   # 超出 float 範圍的整數
        return None
    return number if math.isfinite(number) else None


def load_env_limits(path: Path) -> list[EnvLimit]:
    """讀 `env_limits.toml`;格式不對丟 ValueError(本機閘以結束碼 2 停止)。"""
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    if set(data) - {"limit"}:
        raise ValueError(f"{path}: 未知的頂層鍵 {sorted(set(data) - {'limit'})}")
    rows = data.get("limit", [])
    if not isinstance(rows, list):
        raise ValueError(f"{path}: limit 必須是 [[limit]] 表格陣列")
    limits: list[EnvLimit] = []
    for row in rows:
        if not isinstance(row, dict) or set(row) != set(EnvLimit._fields):
            raise ValueError(f"{path}: 欄位必須恰為 {EnvLimit._fields}:{row}")
        if not all(isinstance(row[f], str) and row[f].strip() for f in EnvLimit._fields if f != "max_p95_ms"):
            raise ValueError(f"{path}: 欄位必須是非空字串:{row}")
        cap = _number(row["max_p95_ms"])
        if cap is None or cap <= 0:
            raise ValueError(f"{path}: max_p95_ms 必須是大於 0 的數字:{row}")
        test_id = row["id"]
        if "::" not in test_id or any(c in test_id for c in "*?"):
            raise ValueError(f"{path}: id 必須是完整的 pytest node id,不可萬用字元:{test_id}")
        if row["platform"] not in PLATFORMS:
            raise ValueError(f"{path}: platform 只能是 {PLATFORMS}:{row['platform']}")
        if any(x.id == test_id for x in limits):
            raise ValueError(f"{path}: id 重複:{test_id}")
        limits.append(EnvLimit(**{**row, "max_p95_ms": cap}))
    return limits


def detect_platform(osrelease: Path | None = None) -> str:
    """`wsl`(WSL 核心)、`linux`(其他 Linux)或 `other`(沒有 `/proc`,例如 macOS)。不讀環境變數。"""
    try:
        release = (osrelease or OSRELEASE).read_text(encoding="utf-8").lower()
    except OSError:
        return "other"
    return "wsl" if "microsoft" in release else "linux"


def _measurements(limits: Iterable[EnvLimit], path: Path) -> dict[str, Any]:
    """套用中的限制所對應的量測值(`acceptance-results.json` 的 `http` 子項,只有數字)。"""
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    out: dict[str, Any] = {}
    for key in sorted({x.result_key for x in limits}):
        http = data.get(key, {}).get("http") if isinstance(data.get(key), dict) else None
        if isinstance(http, dict):
            out[key] = {k: v for k, v in http.items() if isinstance(v, (int, float))}
    return out


# ---------------------------------------------------------------- pytest plugin


def pytest_addoption(parser: pytest.Parser) -> None:
    parser.addoption("--gate-results", default=None, help="把每個測試的結果以 node ID 寫成 JSON(scripts/local_gate.sh 使用)")


def pytest_configure(config: pytest.Config) -> None:
    if config.getoption("--gate-results"):
        config.stash[_RESULTS_KEY] = {}
        config.stash[_P95_KEY] = {}
        config.stash[_LOAD_KEY] = {}
        config.pluginmanager.register(_Recorder(config), "spillway-gate-recorder")


def _outcome(report: pytest.TestReport) -> str | None:
    """這個階段決定的狀態;None 表示這個階段不影響結果。teardown 失敗蓋過 call 的結果。"""
    xfail = hasattr(report, "wasxfail")
    if report.failed:
        return "failed" if report.when == "call" else "error"
    if report.skipped:
        return "xfailed" if xfail else "skipped"
    if report.when == "call":
        return "xpassed" if xfail else "passed"
    return None


class _Recorder:
    def __init__(self, config: pytest.Config) -> None:
        self.path = Path(config.getoption("--gate-results")).resolve()
        self.outcomes = config.stash[_RESULTS_KEY]
        self.p95 = config.stash[_P95_KEY]
        self.load = config.stash[_LOAD_KEY]

    def pytest_runtest_logreport(self, report: pytest.TestReport) -> None:
        outcome = _outcome(report)
        if outcome is not None:
            self.outcomes[report.nodeid] = outcome
        if report.when == "call":
            self.p95.update({report.nodeid: v for k, v in report.user_properties if k == P95_PROPERTY})
            self.load.update({report.nodeid: v for k, v in report.user_properties if k == LOAD_PROPERTY})

    def pytest_collectreport(self, report: pytest.CollectReport) -> None:
        if report.failed:
            self.outcomes[report.nodeid or "<collection>"] = "error"
        elif report.skipped and report.nodeid:   # 模組層級 skip(`pytest.skip(allow_module_level=True)`)也要列出
            self.outcomes[report.nodeid] = "skipped"

    def pytest_sessionfinish(self) -> None:
        self.path.parent.mkdir(parents=True, exist_ok=True)
        data = {"outcomes": self.outcomes, "p95_ms": self.p95, "machine_load": self.load}
        self.path.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")


# ---------------------------------------------------------------- 報告


class Part(NamedTuple):
    name: str
    kind: str                   # pytest、behave、plain(只有結束碼)
    exit_code: int
    seconds: int
    results: Path | None


def _load_outcomes(part: Part) -> dict[str, str] | None:
    """讀該段的結果檔;檔案不存在或不可用時回傳 None。"""
    from tests.parity.behave_gate import ReportError, scenario_outcomes

    if part.results is None:
        return None
    try:
        data = json.loads(part.results.read_text(encoding="utf-8"))
        if part.kind == "pytest":
            return {str(k): str(v) for k, v in data["outcomes"].items()}
        return {k: o.status for k, o in scenario_outcomes(data).items()}
    except (OSError, ValueError, KeyError, TypeError, AttributeError, ReportError):
        return None


def _load_p95(part: Part) -> dict[str, float]:
    """該段 pytest 結果檔中附上的 P95;沒有或不是有限數字的項目略過。"""
    if part.kind != "pytest" or part.results is None:
        return {}
    try:
        values = json.loads(part.results.read_text(encoding="utf-8")).get("p95_ms", {})
        return {str(k): n for k, v in values.items() if (n := _number(v)) is not None}
    except (OSError, ValueError, AttributeError):
        return {}


def _load_machine_load(part: Part) -> dict[str, dict[str, float]]:
    """該段 pytest 結果檔中附上的機器負載;只留 `LOAD_FIELDS` 中有限的數字,其他一律丟棄。"""
    if part.kind != "pytest" or part.results is None:
        return {}
    try:
        rows = json.loads(part.results.read_text(encoding="utf-8")).get("machine_load", {}).items()
    except (OSError, ValueError, AttributeError):
        return {}
    found = {str(test_id): {k: n for k in LOAD_FIELDS if (n := _number(values.get(k))) is not None}
             for test_id, values in rows if isinstance(values, dict)}
    return {test_id: values for test_id, values in found.items() if values}


def _over_limit(parts: Iterable[Part], limits: Mapping[str, float]) -> list[dict[str, Any]]:
    """第一側各段中 P95 超過上限的失敗;`cleared_by_retest` 表示有一次重測回到上限內。"""
    over: list[dict[str, Any]] = []
    cleared: set[str] = set()
    for part in parts:
        if part.kind != "pytest" or part.name in RUST_PARTS:
            continue
        outcomes, p95 = _load_outcomes(part) or {}, _load_p95(part)
        for test_id, limit in sorted(limits.items()):
            status, value = outcomes.get(test_id), p95.get(test_id)
            if status == "failed" and value is not None and value > limit:
                over.append({"part": part.name, "id": test_id, "p95_ms": value, "max_p95_ms": limit})
            elif part.name in RETEST_PARTS and (status == "passed" or (status == "failed" and value is not None)):
                cleared.add(test_id)
    return [{**x, "cleared_by_retest": x["id"] in cleared} for x in over]


def retest_ids(parts: Iterable[Part], limits: Mapping[str, float]) -> list[str]:
    """P95 超過上限、尚未被重測解除的測試 id。"""
    return sorted({x["id"] for x in _over_limit(parts, limits) if not x["cleared_by_retest"]})


def _part_entry(part: Part, outcomes: dict[str, str] | None, expected: Collection[str] = (),
                env_limited: Collection[str] = ()) -> dict[str, Any]:
    """`expected`:第二側 behave 段的差距情境 id(其失敗已由 behave_gate 驗證為預期失敗,不算入 `failed`)。
    `env_limited`:第一側 pytest 段套用中的環境限制 id;其中狀態為 failed 的不算入 `failed`(CHG-20261202-01)。
    呼叫端只傳有量到 P95、且未超過上限或已由重測解除的 id(CHG-20261229-01)。"""
    needs_results = part.kind != "plain"
    found = outcomes or {}
    counts: dict[str, int] = {}
    for status in found.values():
        counts[status] = counts.get(status, 0) + 1
    not_ok = sorted(i for i, s in found.items() if s not in _NOT_FAILED)
    limited = [i for i in not_ok if i in env_limited and found[i] == "failed"]
    failed = [i for i in not_ok if i not in expected and i not in limited]
    all_skipped = part.kind == "pytest" and bool(found) and counts.get("skipped", 0) == len(found)
    exit_ok = part.exit_code == 0 or (bool(limited) and part.kind == "pytest" and part.exit_code == _PYTEST_TESTS_FAILED)
    return {
        "name": part.name,
        "kind": part.kind,
        "side": "rust" if part.name in RUST_PARTS else "python",
        "exit_code": part.exit_code,
        "seconds": part.seconds,
        "passed": exit_ok and (not needs_results or bool(found)) and not failed and not all_skipped,
        "env_limited_failures": limited,
        "results_present": bool(found) if needs_results else None,
        "all_skipped": all_skipped,
        "total": len(found),
        "counts": dict(sorted(counts.items())),
        "failed": failed,
        "expected_failures": [i for i in not_ok if i in expected],
        "skipped": sorted(i for i, s in found.items() if s == "skipped"),
    }


def _shared(ids: Iterable[str]) -> set[str]:
    return {i for i in ids if i.startswith(SHARED_PYTEST_ROOTS) and not i.startswith(RUST_EXCLUDED)}


def _paired_ids(by_part: Mapping[str, dict[str, str]]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    """依 `ID_PAIRS` 取兩側可比對的 id 集合。"""
    first: dict[str, set[str]] = {"pytest": set(), "behave": set()}
    second: dict[str, set[str]] = {"pytest": set(), "behave": set()}
    for a, b in ID_PAIRS:
        kind = "pytest" if a.startswith("pytest") else "behave"
        ids_a, ids_b = set(by_part.get(a, {})), set(by_part.get(b, {}))
        if kind == "pytest":
            ids_a, ids_b = _shared(ids_a), _shared(ids_b)
        first[kind] |= ids_a
        second[kind] |= ids_b
    return first, second


def _is_registered(test_id: str, registered: Iterable[str]) -> bool:
    return any(test_id == r or test_id.startswith((r + "[", r + "::")) for r in registered)


def _id_differences(first: Mapping[str, Collection[str]], second: Mapping[str, Collection[str]] | None,
                    registered: Collection[str]) -> dict[str, Any]:
    if second is None:
        return {"compared": False, "reason": "第二側沒有獨立的測試 id 集合:沒有 Rust 版,突變 wrapper 只在 tests/parity 的突變案例中使用",
                "only_first": [], "only_second": [], "unregistered": []}
    a = {i for ids in first.values() for i in ids}
    b = {i for ids in second.values() for i in ids}
    return {"compared": True, "only_first": sorted(a - b), "only_second": sorted(b - a),
            "unregistered": sorted(i for i in a ^ b if not _is_registered(i, registered))}


def build_report(parts: Iterable[Part], sha: str, *, dirty: bool, gap_count: int,
                 second_ids: Mapping[str, Collection[str]] | None = None, registered: Collection[str] = (),
                 expected_behave: Collection[str] = (), required: Collection[str] = (),
                 deselected_behave: Collection[str] = (), env_limited: Mapping[str, float] | None = None,
                 environment: Mapping[str, Any] | None = None) -> dict[str, Any]:
    """`registered` 是兩側差異已登記的 id(差距清單,以及 `impl_dependent.toml` 中 rust 下不適用或已替代的項目);
    `expected_behave` 是差距清單內的 behave 情境 id;`required` 是必須出現的段名(命令列傳 `REQUIRED_PARTS`)。
    `env_limited` 是套用中的環境限制:id → P95 上限(毫秒)。
    有第二側(Rust)段落且未給 `second_ids` 時,依 `ID_PAIRS` 自行配對。"""
    limits = dict(env_limited or {})
    entries = []
    p95_by_part: dict[str, dict[str, float]] = {}
    load_by_part: dict[str, dict[str, dict[str, float]]] = {}
    first: dict[str, set[str]] = {"pytest": set(), "behave": set()}
    by_part: dict[str, dict[str, str]] = {}
    parts = list(parts)
    over_limit = _over_limit(parts, limits)
    uncleared = {(x["part"], x["id"]) for x in over_limit if not x["cleared_by_retest"]}
    for part in parts:
        if p95 := _load_p95(part):
            p95_by_part[part.name] = p95
        if load := _load_machine_load(part):
            load_by_part[part.name] = load
        outcomes = _load_outcomes(part)
        is_rust = part.name in RUST_PARTS
        if is_rust and part.kind == "behave" and outcomes is not None:
            # behave_gate 已把 Rust 下不適用或已替代的情境移除;報告同樣不列(CHG-20261201-02 T10)
            outcomes = {i: s for i, s in outcomes.items() if not _is_registered(i, deselected_behave)}
        entries.append(_part_entry(part, outcomes, expected_behave if is_rust and part.kind == "behave" else (),
                                   [i for i in limits if i in p95 and (part.name, i) not in uncleared]
                                   if not is_rust and part.kind == "pytest" else ()))
        by_part[part.name] = outcomes or {}
        if outcomes is not None and part.kind in first and not is_rust:
            first[part.kind] |= set(outcomes)
    rust_present = any(p.name in RUST_PARTS for p in parts)
    if second_ids is None and rust_present:
        pair_first, pair_second = _paired_ids(by_part)
        differences = _id_differences(pair_first, pair_second, registered)
        second_ids = pair_second
    else:
        differences = _id_differences(first, second_ids, registered)
    missing = sorted(set(required) - {p.name for p in parts})
    ok = all(e["passed"] for e in entries) and bool(entries) and not differences["unregistered"] and not missing
    return {
        "format": FORMAT,
        "git_sha": sha,
        "git_dirty": dirty,
        "generated_at": datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "result": "pass" if ok else "fail",
        "implementations": {
            "first": {"label": "python", "role": "受測實作:全量閘四段與 tests/parity 都跑這一側"},
            "second": ({"label": "rust",
                        "role": "SPILLWAY_PARITY_CMD_B:共用黑箱根目錄、behave 與語料比對以 SPILLWAY_IMPL=rust 套用差距清單"}
                       if rust_present else
                       {"label": "python+mutant_wrapper",
                        "role": "tests/parity/mutant_wrapper.py 包裝同一份 Python,只用來證明差分管線會抓到差異;不是第二個實作"}),
        },
        "rust_side": ({"exists": True, "parts": [p.name for p in parts if p.name in RUST_PARTS]} if rust_present else
                      {"exists": False, "note": "本次未執行 Rust 版段落"}),
        "missing_parts": missing,
        "environment": {**(environment if environment is not None else
                           {"platform": None, "env_limits_applied": sorted(limits), "measurements": {}}),
                        "max_p95_ms": limits, "p95_by_part": p95_by_part, "p95_over_limit": over_limit,
                        "load_by_part": load_by_part},
        "gap_count": gap_count,
        "parts": entries,
        "test_ids": {"first": {k: sorted(v) for k, v in first.items()},
                     "second": None if second_ids is None else {k: sorted(v) for k, v in second_ids.items()}},
        "id_differences": differences,
    }


def _read_parts(path: Path) -> list[Part]:
    parts = []
    for line in path.read_text(encoding="utf-8").splitlines():
        name, kind, exit_code, seconds, results = line.split("\t")
        parts.append(Part(name, kind, int(exit_code), int(seconds), Path(results) if results else None))
    return parts


def _sentinels() -> tuple[str, ...]:
    from tests.parity.corpus import CORPUS_KEYS, SAMPLE_TOKEN

    return (*CORPUS_KEYS, SAMPLE_TOKEN)


def _print_summary(report: dict[str, Any]) -> None:
    for part in report["parts"]:
        print(f'{part["name"]}: exit={part["exit_code"]} seconds={part["seconds"]} counts={part["counts"]} '
              f'{"ok" if part["passed"] else "FAILED"}')
        for test_id in part["failed"]:
            print(f"failed:{test_id}")
        for test_id in part.get("env_limited_failures", []):
            print(f"env_limited:{test_id}")
        for test_id in part["skipped"]:
            print(f"skipped:{test_id}")
    for test_id in report["id_differences"]["unregistered"]:
        print(f"unregistered:{test_id}")
    for name in report["missing_parts"]:
        print(f"missing_part:{name}")
    env = report.get("environment", {})
    for key, values in env.get("measurements", {}).items():
        print(f"env_measurement:{key} " + " ".join(f"{k}={v}" for k, v in sorted(values.items())))
    for name, values in env.get("p95_by_part", {}).items():
        for test_id, value in sorted(values.items()):
            print(f"p95:{name} p95_ms={value} {test_id}")
    for name, tests in env.get("load_by_part", {}).items():
        for test_id, values in sorted(tests.items()):
            print(f"load:{name} " + " ".join(f"{k}={v}" for k, v in sorted(values.items())) + f" {test_id}")
    for x in env.get("p95_over_limit", []):
        print(f'warning:p95_over_limit part={x["part"]} p95_ms={x["p95_ms"]} max_p95_ms={x["max_p95_ms"]} '
              f'cleared_by_retest={str(x["cleared_by_retest"]).lower()} {x["id"]}')
    side = "present" if report["rust_side"]["exists"] else "none"
    print(f'local_gate: sha={report["git_sha"]} dirty={str(report["git_dirty"]).lower()} gaps={report["gap_count"]} '
          f'rust_side={side} result={report["result"]}')


def main(argv: list[str] | None = None) -> int:
    from tests.parity.gaps import IMPL_DEPENDENT_FILE, RUST_GAPS_FILE, GapFileError, load_gaps, load_impl_dependent

    ap = argparse.ArgumentParser(prog="tests.parity.gate_report")
    ap.add_argument("--sha")
    ap.add_argument("--dirty", choices=("0", "1"))
    ap.add_argument("--parts", required=True, type=Path)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--list-retests", action="store_true", help="只列出 P95 超過上限、需要重測的測試 id,每行一個;不寫報告")
    args = ap.parse_args(argv)
    if not args.list_retests and None in (args.sha, args.dirty, args.out):
        ap.error("需要 --sha、--dirty 與 --out")
    try:
        parts = _read_parts(args.parts)
        gaps = load_gaps(RUST_GAPS_FILE)
        impl_dep = load_impl_dependent(IMPL_DEPENDENT_FILE)
        env_limits = load_env_limits(ENV_LIMITS_FILE)
    except (OSError, ValueError, GapFileError) as exc:   # tomllib.TOMLDecodeError 是 ValueError
        print(f"gate_report:{type(exc).__name__}", file=sys.stderr)
        return 2
    platform = detect_platform()
    applied = [x for x in env_limits if x.platform == platform]
    caps = {x.id: x.max_p95_ms for x in applied}
    if args.list_retests:
        for test_id in retest_ids(parts, caps):
            print(test_id)
        return 0
    registered = [g.id for g in gaps] + [e.id for e in impl_dep if e.action in ("not_applicable", "replace")]
    environment = {"platform": platform, "env_limits_applied": sorted(x.id for x in applied),
                   "measurements": _measurements(applied, ACCEPTANCE_RESULTS)}
    report = build_report(parts, args.sha, dirty=args.dirty == "1", gap_count=len(gaps), registered=registered,
                          expected_behave=[g.id for g in gaps if g.kind == "behave"], required=REQUIRED_PARTS,
                          deselected_behave=[e.id for e in impl_dep if e.kind == "behave" and e.action == "not_applicable"],
                          env_limited=caps, environment=environment)
    text = json.dumps(report, ensure_ascii=False, indent=2) + "\n"
    if any(s in text for s in _sentinels()):
        print("gate_report:報告含金鑰或 token 值,不寫檔", file=sys.stderr)
        return 2
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(text, encoding="utf-8")
    _print_summary(report)
    return 0 if report["result"] == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
