"""驗收量測的共用函式(CHG-20261030-02 T15)。"""
from __future__ import annotations

import json
import math
from pathlib import Path
from typing import Any

from tests.blackbox.harness import spillway_impl

REPO_ROOT = Path(__file__).resolve().parents[2]
ARTIFACTS = REPO_ROOT / "artifacts" / "m2"
RESULTS_FILE = ARTIFACTS / "acceptance-results.json"


def artifacts_dir(milestone: str) -> Path:
    """`artifacts/<milestone>`;`SPILLWAY_IMPL=rust` 時為其下的 `rust/` 子目錄,不覆蓋 Python 版的產物
    (CHG-20261108-01 AM-11;CHG-20261201-02 T10 ⑤:m2 的量測與 http-log,m3a–m4b 的 operation-results 與 http-log)。"""
    root = REPO_ROOT / "artifacts" / milestone
    return root / "rust" if spillway_impl() == "rust" else root


def _results_file() -> Path:
    """`SPILLWAY_IMPL=rust` 時寫入獨立子目錄,不覆蓋 Python 版的量測(AM-11)。"""
    return artifacts_dir("m2") / RESULTS_FILE.name


def record_result(key: str, value: Any) -> None:
    """量測數字(不含任何秘密)合併寫入 `acceptance-results.json`。"""
    results_file = _results_file()
    results_file.parent.mkdir(parents=True, exist_ok=True)
    try:
        data = json.loads(results_file.read_text(encoding="utf-8"))
    except (FileNotFoundError, ValueError):
        data = {}
    data[key] = value
    results_file.write_text(json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
                            encoding="utf-8")


def p95(samples_ms: list[float]) -> float:
    """nearest-rank P95(與 spec 5.4.3 同一百分位定義)。"""
    ordered = sorted(samples_ms)
    return ordered[max(1, math.ceil(0.95 * len(ordered))) - 1]
