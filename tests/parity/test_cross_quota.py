"""Python 版的 `GET /api/dashboard` 與 Rust `spillway_core::quota::member_quota_rows` 對同一個資料庫給出相同額度
(CHG-20261207-07 T1 L2)。不 import spillway。

Python 版經管理 API 建立成員與額度,經控制介面凍結時間、種入帳本與冷卻;預期值取自 `GET /api/dashboard` 的 `deployments`。
Rust 側以 `cargo test -p spillway-core --test quota -- --ignored cross_matches_python_dashboard` 讀同一個資料庫逐欄比對
(環境變數 `SPILLWAY_CROSS_DB`、`SPILLWAY_CROSS_NOW`、`SPILLWAY_CROSS_EXPECT`)。略過與失敗的條件同 `test_cross_catalog.py`。
"""
from __future__ import annotations

import os
import subprocess
from datetime import timedelta
from pathlib import Path
from typing import Any

import pytest

from tests.blackbox.harness import Serve, python_cmd
from tests.parity.runner import second_impl_cmd
from tests.parity.test_cross_catalog import LOCAL, REPO, _cargo

TEXT = ("id", "model_name", "kind", "provider", "enabled", "budget_type", "window", "period_start", "next_reset",
        "unlimited", "cooling", "cooling_until", "cooling_reason", "requests_24h")
NUMBERS = ("limit_amount", "period_spend", "remaining", "ratio", "est_days_left", "daily_spend_7d")


def _budget(kind: str, limit: float | None, window: str, anchor: int | None = None) -> dict[str, Any]:
    return {"type": kind, "limit_amount": limit, "window": window, "reset_anchor": anchor}


BUDGETS: dict[str, dict[str, Any] | None] = {
    "none": None,
    "daily": _budget("usd", 10.0, "daily"),
    "weekly": _budget("usd", 0.3, "weekly"),
    "month-1": _budget("usd", 20.0, "monthly"),
    "month-28": _budget("credit_pool", 100.0, "monthly", 28),
    "total": _budget("usd", 50.0, "none"),
    "zero": _budget("usd", 0.0, "monthly"),
    "no-limit": _budget("usd", None, "monthly", 5),
    "type-none": _budget("none", None, "weekly"),
    "v1-row": _budget("none", None, "none"),
}


def _cell(v: Any) -> str:
    if v is None:
        return ""
    return str(v).lower() if isinstance(v, bool) else repr(v) if isinstance(v, float) else str(v)


# 週一凌晨;跨年且重置日未到;閏年二月底
@pytest.mark.parametrize("now", ["2026-12-07T00:30:00Z", "2027-01-03T12:00:00Z", "2028-02-29T23:59:59Z"])
def test_rust_quota_matches_python_dashboard(tmp_path: Path, now: str) -> None:
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    cargo = _cargo()
    home = tmp_path / "home"
    with Serve(home, cmd=python_cmd(), control=True, start_time=now) as s:
        t = s.control.now()
        for dep, budget in BUDGETS.items():
            body = {"id": dep, "model_name": f"m-{dep}", **LOCAL, "tags": [], "enabled": dep != "daily", "budget": budget}
            r = s.request("POST", "/api/deployments", json=body)
            assert r.status_code == 201, r.text
        rows = []
        for dep in BUDGETS:
            for hours, cost, status in [(0, 0.1, "ok"), (1, 0.2, "ok"), (24, 0.7, "ok"), (25, 1.3, "error"), (2, None, "skipped_precheck"),
                                        (24 * 6, 2.1, "ok"), (24 * 7, 0.01, "ok"), (24 * 20, 3.3, "ok"), (24 * 40, 5.7, "ok")]:
                rows.append({"ts": t - timedelta(hours=hours), "deployment_id": dep, "cost_usd": cost, "status": status})
        s.control.ledger(rows)
        s.control.cooldown("weekly", t + timedelta(minutes=5), "rate_limited")
        s.control.cooldown("total", t + timedelta(hours=1), "quota_exhausted")
        s.control.cooldown("zero", t, "quota_exhausted")       # 剛好到期:不算冷卻
        r = s.request("GET", "/api/dashboard")
        assert r.status_code == 200, r.text
        members = r.json()["deployments"]
        assert s.control.now() == t, "時間必須凍結"
    assert [m["id"] for m in members] == sorted(BUDGETS)
    assert all(set(m) == {*TEXT, *NUMBERS} for m in members), "回應欄位與比對欄位不一致"
    assert {m["id"] for m in members if m["cooling"]} == {"weekly", "total"}
    expect = tmp_path / "expect.tsv"
    expect.write_text("".join("\t".join(_cell(m[k]) for k in (*TEXT, *NUMBERS)) + "\n" for m in members), encoding="utf-8")
    env = {**os.environ, "SPILLWAY_CROSS_DB": str(home / "spillway.db"), "SPILLWAY_CROSS_EXPECT": str(expect),
           "SPILLWAY_CROSS_NOW": now, "RUSTUP_AUTO_INSTALL": "0"}
    p = subprocess.run([cargo, "test", "-p", "spillway-core", "--test", "quota", "--offline", "--locked", "--",
                        "--ignored", "--exact", "cross_matches_python_dashboard"],
                       cwd=REPO / "rust", env=env, capture_output=True, text=True, timeout=1200)
    assert p.returncode == 0, p.stdout[-3000:] + p.stderr[-3000:]
    assert "1 passed" in p.stdout, p.stdout[-2000:]
