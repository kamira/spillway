"""Python 版寫入的帳本與內容,Rust `spillway_core::store::ledger` 讀出相同結果(CHG-20261207-04 T3 L2、L3)。不 import spillway。

Python 版以測試控制介面(spec 13.4.3)種入帳本列與內容列,預期值取自同一個行程的 `GET /api/ledger`、`/api/ledger/{id}/payload`、
`/api/dashboard` 與 `/api/ledger/export.csv`;Rust 側以 `cargo test -p spillway-core --test store_ledger -- --ignored
cross_reads_python_ledger` 讀同一個資料庫比對(環境變數 `SPILLWAY_CROSS_DB`、`SPILLWAY_CROSS_EXPECT`)。本機時間的預期值以
`zoneinfo` 計算,`TZ=Asia/Taipei` 與 `TZ=UTC` 各跑一次。

浮點數在預期檔中寫成 IEEE 754 位元的十六進位字串,兩側逐位元比對。skip 與 cargo 的規則同 `test_cross_catalog.py`。
"""
from __future__ import annotations

import json
import os
import shutil
import struct
import subprocess
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any
from zoneinfo import ZoneInfo

import pytest

from tests.blackbox.harness import Serve, python_cmd
from tests.parity.runner import second_impl_cmd

REPO = Path(__file__).resolve().parents[2]
NOW = datetime(2026, 12, 7, 12, 0, 0, tzinfo=timezone.utc)
STATUSES = ["ok", "error", "quota_exhausted", "rate_limited", "skipped_precheck"]
ZONES = ["Asia/Taipei", "UTC"]


def _iso(t: datetime) -> str:
    return t.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _bits(v: Any) -> Any:
    """浮點數 → 位元字串(遞迴);其他值不變。"""
    if isinstance(v, float):
        return "f64:" + struct.pack(">d", v).hex()
    if isinstance(v, dict):
        return {k: _bits(x) for k, x in v.items()}
    if isinstance(v, list):
        return [_bits(x) for x in v]
    return v


def _cargo() -> str:
    found = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")
    if not Path(found).exists():
        pytest.fail("找不到 cargo:雙實作閘必須能建置 Rust 側(DIR-5 規則 5 (c))")
    return found


def _rows() -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    # 60 列一般資料:五種結果、三個成員(gone 不存在於 deployments)、每兩列同一秒
    for i in range(60):
        rows.append({"id": i + 1, "ts": _iso(NOW - timedelta(hours=3 * (i // 2), seconds=7)), "status": STATUSES[i % 5],
                     "deployment_id": ["alpha", "beta", "gone"][i % 3], "route_name": ["r1", "r2"][i % 2], "effort": "high",
                     "tokens_in": 1000 + i, "tokens_out": i, "cost_usd": 0.1 * i / 3, "slot": i % 4,
                     "fallback_depth": i % 3, "latency_ms": 37 * i, "est_tokens_in": i, "est_tokens_out_p50": 2 * i,
                     "est_tokens_out_p90": 3 * i, "est_cost_usd_p90": 1e-7 * i})
    # 邊界:全部選填欄位為空;期間起點(含);花費的各種寫法;CSV 特殊字元與公式開頭
    rows.append({"id": 100, "ts": _iso(NOW), "status": "ok"})
    rows.append({"id": 101, "ts": _iso(NOW - timedelta(hours=24)), "status": "ok", "deployment_id": "alpha", "cost_usd": 1.0})
    rows.append({"id": 102, "ts": _iso(NOW - timedelta(days=7)), "status": "ok", "deployment_id": "alpha", "cost_usd": 1e16})
    rows.append({"id": 103, "ts": _iso(NOW - timedelta(days=7, seconds=1)), "status": "ok", "deployment_id": "alpha",
                 "cost_usd": 5.0})
    for n, cost in enumerate([0.0, -0.0, 1e-5, 0.0001, 123456789.125, 1e15, 1.5e22, 5e-324, 0.1 + 0.2]):
        rows.append({"id": 110 + n, "ts": _iso(NOW - timedelta(days=20 + n)), "status": "ok", "deployment_id": "beta",
                     "cost_usd": cost})
    texts = ["=1+1", "+x", "-x", "@x", "\tx", "\rx", 'a "quoted", b', "多行\n第二行\r\n第三行", "'已有引號", "", " 空白 ", "emoji 🎉"]
    for n, text in enumerate(texts):
        rows.append({"id": 130 + n, "ts": _iso(NOW - timedelta(days=40, minutes=n)), "status": "error", "deployment_id": text,
                     "route_name": text, "effort": text, "error": text})
    # 跨日、跨年的本機時間
    rows.append({"id": 150, "ts": "2025-12-31T15:59:59Z", "status": "ok"})
    rows.append({"id": 151, "ts": "2025-12-31T16:00:00Z", "status": "ok"})
    return rows


def _payload_rows(rows: list[dict[str, Any]]) -> list[dict[str, Any]]:
    ts = {r["id"]: r["ts"] for r in rows}
    out = [{"ledger_id": 1, "request_json": '[{"role":"user","content":"嗨 <b>\\n"}]', "response_text": "回應\n第二行 🎉",
            "bytes": 60, "redacted": True},
           {"ledger_id": 2, "request_json": "plain", "response_text": None, "bytes": 5, "truncated": True},
           {"ledger_id": 3, "request_json": "", "response_text": "", "bytes": 0},
           {"ledger_id": 130, "request_json": "old", "response_text": "old", "bytes": 6}]
    return [{"ts": ts[r["ledger_id"]], **r} for r in out]


FILTERS: list[dict[str, Any]] = [
    {}, {"deployment": "alpha"}, {"deployment": "gone"}, {"deployment": ""}, {"route": "r2"}, {"route": "多行\n第二行\r\n第三行"},
    *({"status": s} for s in STATUSES), {"min_depth": 0}, {"min_depth": 1}, {"min_depth": 100},
    {"from": _iso(NOW - timedelta(hours=24))}, {"to": _iso(NOW - timedelta(hours=24))},
    {"from": _iso(NOW - timedelta(days=7)), "to": _iso(NOW)},
    {"deployment": "alpha", "route": "r1", "status": "ok", "min_depth": 0, "from": _iso(NOW - timedelta(days=7)), "to": _iso(NOW)},
]


def _collect(s: Serve, csv_dir: Path) -> dict[str, Any]:
    lists, csvs = [], []
    for n, f in enumerate(FILTERS):
        for page_size, page in [(500, 1), (7, 1), (7, 2), (7, 99)]:
            r = s.request("GET", "/api/ledger", params={**f, "page": page, "page_size": page_size})
            assert r.status_code == 200, r.text
            body = r.json()
            lists.append({"filter": f, "limit": page_size, "offset": (page - 1) * page_size, "total": body["total"],
                          "items": body["items"]})
        r = s.request("GET", "/api/ledger/export.csv", params=f)
        assert r.status_code == 200, r.text
        path = csv_dir / f"{n}.csv"
        path.write_bytes(r.content)
        name = r.headers["content-disposition"].split('filename="')[1].rstrip('"')
        csvs.append({"filter": f, "path": str(path), "filename": name})
    payloads = []
    for ledger_id in [1, 2, 3, 4, 100, 130, 131, 999_999]:
        r = s.request("GET", f"/api/ledger/{ledger_id}/payload")
        keep = ["request_json", "response_text", "bytes", "truncated", "redacted"]
        payloads.append({"id": ledger_id, "status": r.status_code,
                         "body": {k: r.json()[k] for k in keep} if r.status_code == 200 else None})
    assert {p["status"] for p in payloads} == {200, 404, 410}
    members = s.request("GET", "/api/dashboard").json()["deployments"]
    activity = [{k: m[k] for k in ("id", "requests_24h", "daily_spend_7d")} for m in members]
    assert any(a["requests_24h"] for a in activity) and any(a["daily_spend_7d"] for a in activity)
    return {"now": int(NOW.timestamp()), "lists": lists, "csvs": csvs, "payloads": payloads, "activity": activity}


def _local(rows: list[dict[str, Any]], zone: str) -> dict[str, Any]:
    tz = ZoneInfo(zone)
    midnight = NOW.astimezone(tz).replace(hour=0, minute=0, second=0)
    return {"local_ts": {str(r["id"]): datetime.fromisoformat(r["ts"]).astimezone(tz).strftime("%Y-%m-%d %H:%M:%S") for r in rows},
            "since_24h": _iso(NOW - timedelta(hours=24)), "since_7d": _iso(midnight - timedelta(days=6))}


def test_rust_ledger_reads_python_written_rows(tmp_path: Path) -> None:
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    cargo = _cargo()
    home = tmp_path / "home"
    rows = _rows()
    with Serve(home, cmd=python_cmd(), start_time=NOW, retention_stepped=True) as s:
        for dep_id in ["alpha", "beta"]:
            body = {"id": dep_id, "model_name": f"m-{dep_id}", "kind": "local", "provider": "hosted_vllm", "model": "local-model",
                    "params": {"api_base": "http://127.0.0.1:9/v1"},
                    "capabilities": {"ctx": 32768, "tools": False, "vision": False, "efforts": []}}
            assert s.request("POST", "/api/deployments", json=body).status_code == 201
        s.control.ledger(rows)
        s.control.payloads(_payload_rows(rows))
        expect = _collect(s, tmp_path)
    assert expect["lists"][0]["total"] == len(rows)
    for zone in ZONES:
        path = tmp_path / f"expect-{zone.replace('/', '-')}.json"
        path.write_text(json.dumps(_bits({**expect, **_local(rows, zone)}), ensure_ascii=False), encoding="utf-8")
        env = {**os.environ, "SPILLWAY_CROSS_DB": str(home / "spillway.db"), "SPILLWAY_CROSS_EXPECT": str(path),
               "RUSTUP_AUTO_INSTALL": "0", "TZ": zone}
        r = subprocess.run([cargo, "test", "-p", "spillway-core", "--test", "store_ledger", "--offline", "--locked", "--",
                            "--ignored", "--exact", "cross_reads_python_ledger"],
                           cwd=REPO / "rust", env=env, capture_output=True, text=True, timeout=1200)
        assert r.returncode == 0, zone + "\n" + r.stdout[-3000:] + r.stderr[-3000:]
        assert "1 passed" in r.stdout, r.stdout[-2000:]
