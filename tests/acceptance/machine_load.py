"""量測 P95 前後的機器負載(CHG-20261230-01):只讀 `/proc`,只產生數字。

`snapshot()` 在計時迴圈的前後各呼叫一次,`between()` 算出 `FIELDS` 的數字。讀不到或格式不對的項目就少那個欄位、不丟例外
(例如 macOS 沒有 `/proc`、核心沒有 PSI):負載紀錄不得使量測失敗,也不參與判定。

- 累計值取前後的差:`cpu_busy_pct`(含 steal)、`cpu_iowait_pct`(占全機 CPU 時間的百分比)、`stall_*_ms`(PSI some:有行程因等待該資源
  而停頓的毫秒數)。都包含 serve 與測試自己的用量,要與同一次閘的其他量測比較。
- 在 WSL 只看得到虛擬機內部,看不到 Windows 主機的負載。
"""
from __future__ import annotations

import os
import time
from collections.abc import Callable
from pathlib import Path

PROC = Path("/proc")
FIELDS = ("started_unix_s", "elapsed_s", "uptime_s", "cpu_count", "load1_before", "load5_before", "load1_after",
          "cpu_busy_pct", "cpu_iowait_pct", "mem_available_mb", "stall_cpu_ms", "stall_io_ms", "stall_memory_ms")


def _line(path: Path, prefix: str) -> list[str]:
    """第一個以 `prefix` 開頭的行,去掉前綴後依空白切開。"""
    text = path.read_text(encoding="utf-8")
    return next(x[len(prefix):].split() for x in text.splitlines() if x.startswith(prefix))


def _stall_ms(path: Path) -> float:
    total = next(x for x in _line(path, "some ") if x.startswith("total="))
    return int(total.removeprefix("total=")) / 1000   # 核心以微秒累計


def snapshot(proc: Path = PROC) -> dict[str, float]:
    """目前的原始數字;讀不到的項目不列。"""
    out: dict[str, float] = {"unix": time.time(), "monotonic": time.monotonic()}

    def add(read: Callable[[], dict[str, float]]) -> None:
        try:
            out.update(read())
        except (OSError, ValueError, OverflowError, IndexError, StopIteration):
            pass

    def loadavg() -> dict[str, float]:
        values = _line(proc / "loadavg", "")
        return {"load1": float(values[0]), "load5": float(values[1])}

    def cpu() -> dict[str, float]:
        # user nice system idle iowait irq softirq steal;之後的 guest 已含在 user 內
        ticks = [int(x) for x in _line(proc / "stat", "cpu ")[:8]]
        return {"cpu_total": sum(ticks), "cpu_idle": ticks[3], "cpu_iowait": ticks[4]}

    add(lambda: {"uptime": float(_line(proc / "uptime", "")[0])})
    add(loadavg)
    add(cpu)
    add(lambda: {"mem_available_mb": round(int(_line(proc / "meminfo", "MemAvailable:")[0]) / 1024, 1)})
    for name in ("cpu", "io", "memory"):
        add(lambda name=name: {f"stall_{name}": _stall_ms(proc / "pressure" / name)})
    return out


def between(before: dict[str, float], after: dict[str, float]) -> dict[str, float]:
    """兩次 `snapshot()` 之間的負載,欄位見 `FIELDS`。"""
    out: dict[str, float] = {"started_unix_s": round(before["unix"], 3),
                             "elapsed_s": round(after["monotonic"] - before["monotonic"], 3)}
    if count := os.cpu_count():
        out["cpu_count"] = count
    for field, source, key in (("uptime_s", before, "uptime"), ("load1_before", before, "load1"),
                               ("load5_before", before, "load5"), ("load1_after", after, "load1"),
                               ("mem_available_mb", before, "mem_available_mb")):
        if key in source:
            out[field] = source[key]
    if "cpu_total" in before and "cpu_total" in after:
        total, idle, iowait = (after[k] - before[k] for k in ("cpu_total", "cpu_idle", "cpu_iowait"))
        if total > 0:
            out["cpu_busy_pct"] = round(100 * (total - idle - iowait) / total, 1)
            out["cpu_iowait_pct"] = round(100 * iowait / total, 1)
    for name in ("cpu", "io", "memory"):
        key = f"stall_{name}"
        if key in before and key in after:
            out[f"{key}_ms"] = round(after[key] - before[key], 1)
    return out
