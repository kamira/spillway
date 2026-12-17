"""Python 版寫入的帳本與冷卻,Rust 總覽用的查詢讀出相同結果;Rust 清除冷卻後 Python 版看到同樣的狀態
(CHG-20261216-02 T3 L2)。不 import spillway。

Python 版經管理 API 建立成員(含一個之後刪除的成員),經測試控制介面凍結時間、種入跨 8 個本機日的帳本與冷卻。
Python 版沒有每日彙總,預期值由種入的資料以 `zoneinfo` 計算(`TZ=Asia/Taipei` 與 `TZ=UTC` 各一次);近 24 小時請求數另與
同一個行程的 `GET /api/dashboard` 對照。Rust 側以 `cargo test -p spillway-core --test store_overview -- --ignored
cross_reads_python_overview` 讀同一個資料庫比對(環境變數 `SPILLWAY_CROSS_DB`、`SPILLWAY_CROSS_EXPECT`、`SPILLWAY_CROSS_NOW`),
並以 `clear_cooldowns(["a"])` 清除 a 的冷卻;之後重新啟動 Python 版,`/api/dashboard` 的 a 不再冷卻、loc 仍冷卻。
skip 與 cargo 的規則同 `test_cross_catalog.py`。
"""
from __future__ import annotations

import json
import os
import subprocess
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any
from zoneinfo import ZoneInfo

import pytest

from tests.blackbox.harness import Serve, python_cmd
from tests.parity.runner import second_impl_cmd
from tests.parity.test_cross_catalog import LOCAL, REPO, _cargo

NOW = datetime(2026, 12, 7, 12, 0, 0, tzinfo=timezone.utc)
ZONES = ["Asia/Taipei", "UTC"]
STATUSES = ["ok", "error", "quota_exhausted", "rate_limited", "skipped_precheck"]
API = {"kind": "api", "provider": "openai", "model": "gpt-5.5", "params": {}, "capabilities": {}}


def _iso(t: datetime) -> str:
    return t.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _rows() -> list[dict[str, Any]]:
    """每 7 小時一列,往回 9 天(跨過兩個時區的 8 個本機日);成員、結果、花費輪流。"""
    deps = ["a", "a2", "loc", "gone", None]
    rows = []
    for i in range(0, 9 * 24, 7):
        dep = deps[i % len(deps)]
        status = STATUSES[(i // 7) % len(STATUSES)]
        cost = None if (i // 7) % 3 == 0 else round(0.01 * (i % 13 + 1), 4)
        rows.append({"ts": NOW - timedelta(hours=i, minutes=i % 60), "deployment_id": dep, "status": status, "cost_usd": cost})
    # 邊界:剛好 24 小時前、剛好 48 小時前
    rows.append({"ts": NOW - timedelta(hours=24), "deployment_id": "loc", "status": "ok", "cost_usd": None})
    rows.append({"ts": NOW - timedelta(hours=48), "deployment_id": "a", "status": "ok", "cost_usd": 0.5})
    return rows


def _expect(rows: list[dict[str, Any]], zone: str, existing: dict[str, str]) -> dict[str, Any]:
    tz = ZoneInfo(zone)
    midnight = NOW.astimezone(tz).replace(hour=0, minute=0, second=0, microsecond=0)
    since, until = midnight - timedelta(days=6), midnight + timedelta(days=1)
    dates = [(midnight - timedelta(days=6 - k)).strftime("%Y-%m-%d") for k in range(7)]
    daily: dict[str, dict[str, dict[str, Any]]] = {}
    for r in rows:
        if r["deployment_id"] is None or not since <= r["ts"] < until:
            continue
        days = daily.setdefault(r["deployment_id"], {d: {"requests": 0, "cost": 0.0, "has_cost": False, "cooled": False} for d in dates})
        day = days[r["ts"].astimezone(tz).strftime("%Y-%m-%d")]
        day["requests"] += r["status"] != "skipped_precheck"
        if r["cost_usd"] is not None:
            day["cost"] += r["cost_usd"]
            day["has_cost"] = True
        day["cooled"] |= r["status"] in ("quota_exhausted", "rate_limited")
    live = [r for r in rows if r["deployment_id"] in existing and r["status"] != "skipped_precheck"]
    in24 = [r for r in live if r["ts"] >= NOW - timedelta(hours=24)]
    month = midnight.replace(day=1)
    api = [r for r in rows if existing.get(r["deployment_id"]) == "api" and r["cost_usd"] is not None]
    return {
        "daily": [{"id": k, "days": [{"date": d, **v[d]} for d in dates]} for k, v in sorted(daily.items())],
        "summary": {
            "requests_24h": len(in24),
            "requests_prev_24h": sum(NOW - timedelta(hours=48) <= r["ts"] < NOW - timedelta(hours=24) for r in live),
            "overflow_api": sum(existing[r["deployment_id"]] == "api" for r in in24),
            "overflow_local": sum(existing[r["deployment_id"]] == "local" for r in in24),
            "api_spend_today": sum(r["cost_usd"] for r in api if r["ts"] >= midnight),
            "api_spend_month": sum(r["cost_usd"] for r in api if r["ts"] >= month),
        },
    }


def _cooling(s: Serve) -> set[str]:
    r = s.request("GET", "/api/dashboard")
    assert r.status_code == 200, r.text
    return {m["id"] for m in r.json()["deployments"] if m["cooling"]}


def test_rust_overview_reads_python_rows_and_clears_cooldown(tmp_path: Path) -> None:
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    cargo = _cargo()
    home = tmp_path / "home"
    rows = _rows()
    existing = {"a": "api", "a2": "api", "loc": "local"}
    with Serve(home, cmd=python_cmd(), control=True, start_time=NOW) as s:
        for dep, base in [("a", API), ("a2", API), ("loc", LOCAL), ("gone", LOCAL)]:
            r = s.request("POST", "/api/deployments", json={"id": dep, "model_name": f"m-{dep}", **base, "tags": []})
            assert r.status_code == 201, r.text
        assert s.request("DELETE", "/api/deployments/gone").status_code in (200, 204)
        s.control.ledger(rows)
        s.control.cooldown("a", NOW + timedelta(hours=2), "quota_exhausted")
        s.control.cooldown("loc", NOW + timedelta(hours=3), "rate_limited")
        dash = s.request("GET", "/api/dashboard").json()["deployments"]
        assert _cooling(s) == {"a", "loc"}
        assert s.control.now() == NOW, "時間必須凍結"
    dashboard_24h = sum(m["requests_24h"] for m in dash)
    for zone in ZONES:
        expect = _expect(rows, zone, existing)
        assert expect["summary"]["requests_24h"] == dashboard_24h, "預期值與 Python /api/dashboard 不一致"
        assert any(d["cooled"] for m in expect["daily"] for d in m["days"]), "資料必須含冷卻日"
        path = tmp_path / f"expect-{zone.replace('/', '-')}.json"
        path.write_text(json.dumps(expect, ensure_ascii=False), encoding="utf-8")
        env = {**os.environ, "SPILLWAY_CROSS_DB": str(home / "spillway.db"), "SPILLWAY_CROSS_EXPECT": str(path),
               "SPILLWAY_CROSS_NOW": _iso(NOW), "RUSTUP_AUTO_INSTALL": "0", "TZ": zone}
        p = subprocess.run([cargo, "test", "-p", "spillway-core", "--test", "store_overview", "--offline", "--locked", "--",
                            "--ignored", "--exact", "cross_reads_python_overview"],
                           cwd=REPO / "rust", env=env, capture_output=True, text=True, timeout=1200)
        assert p.returncode == 0, zone + "\n" + p.stdout[-3000:] + p.stderr[-3000:]
        assert "1 passed" in p.stdout, p.stdout[-2000:]
    with Serve(home, cmd=python_cmd(), control=True, start_time=NOW) as s:
        assert _cooling(s) == {"loc"}, "Rust 清除 a 的冷卻後,Python 版應只剩 loc 冷卻"
