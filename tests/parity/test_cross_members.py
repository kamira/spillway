"""成員:Python 版與 Rust `spillway_core::store::members` 對同一個資料庫的讀寫、驗證、剩餘額度與模組清單一致(CHG-20261207-01 T4)。

不 import spillway,只經 Python 版的 HTTP 介面;Rust 側是
`cargo test -p spillway-core --test store_members -- --ignored cross_with_python`,輸入放在 `SPILLWAY_CROSS_MEMBERS` 指向的 JSON。

① Python 建立 → Rust 讀出等於 `GET /api/deployments`;② Rust 寫入 → Python 讀出相同,JSON 欄與 Python 寫入時逐位元組相同;
③ 同一份驗證語料,兩邊接受或拒絕一致;④ 凍結時鐘下剩餘額度與冷卻等於 `GET /api/dashboard`;⑤ 模組清單等於 `GET /api/adapters`。

與 `test_cross_catalog.py` 相同:未設 `SPILLWAY_PARITY_CMD_B` 時 skip,設了卻找不到 cargo 判失敗。一律使用暫存 `SPILLWAY_HOME`。
"""
from __future__ import annotations

import json
import os
import shutil
import sqlite3
import subprocess
from pathlib import Path
from typing import Any

import pytest

from tests.blackbox.harness import Serve, python_cmd
from tests.parity.runner import second_impl_cmd

REPO = Path(__file__).resolve().parents[2]
NOW = "2026-12-07T10:00:00Z"
# litellm 的 list_models 會查 local 端點;指向必定連不上的埠,只留 models.yaml 的清單
NO_LOCAL = {"SPILLWAY_LOCAL_API_BASE": "http://127.0.0.1:9/v1"}
FIELDS = ("id", "model_name", "kind", "provider", "model", "params", "credential_ref", "capabilities", "enabled", "tags", "budget")

BASE: dict[str, Any] = {"id": "x", "model_name": "m", "kind": "api", "provider": "openai", "model": "gpt-5.5", "params": {},
                        "credential_ref": None, "capabilities": {}, "enabled": True, "tags": [], "budget": None}


def usd(limit: float | None, window: str = "monthly", anchor: int | None = None, kind: str = "usd") -> dict[str, Any]:
    return {"type": kind, "limit_amount": limit, "window": window, "reset_anchor": anchor}


MEMBERS: list[dict[str, Any]] = [
    {**BASE, "id": "zeta", "credential_ref": "env:ZETA_KEY", "tags": ["b", "a", "b"], "budget": usd(50, anchor=5),
     "capabilities": {"ctx": 1000, "tools": True, "vision": False, "efforts": ["low", "max"]}},
    {**BASE, "id": "alpha", "kind": "cli", "provider": "claude-cli", "model": "claude-opus-5-5", "enabled": False,
     "params": {"cli": {"args": ["--x", "1"]}, "timeout": 12.5, "neg": -3, "note": "換行\n\"引號\"\\é"}, "budget": usd(100, "weekly", kind="credit_pool")},
    {**BASE, "id": "本機", "kind": "local", "provider": "hosted_vllm", "credential_ref": "keyring:spillway-test-x:a:b",
     "params": {"api_base": "http://127.0.0.1:9/v1", "small": 0.00001, "big": 1e16, "big2": 1.5e300, "edge": 0.0001, "whole": 2.0, "n": None},
     "capabilities": {"ctx": None, "其他": {"z": 1, "a": [True]}}, "budget": usd(7.25, "daily")},
    {**BASE, "id": "cumulative", "budget": usd(3, "none")},
    {**BASE, "id": "unlimited", "budget": usd(None, "monthly", 28)},
    {**BASE, "id": "zero", "budget": usd(0)},
    {**BASE, "id": "none-type", "budget": usd(5, "none", kind="none")},
    {**BASE, "id": "cool-only", "budget": usd(None, "none", kind="none")},
    {**BASE, "id": "no-budget", "params": {"signals": {"quota": [{"http_status": [402, 429], "match": {"message": "a|b"}}]}}},
]

LEDGER = [("2026-12-04T23:59:59Z", 9.0), ("2026-12-05T00:00:00Z", 1.5), ("2026-12-06T23:59:59Z", 0.1), ("2026-12-07T00:00:00Z", 0.2),
          ("2026-11-30T23:59:59Z", 2.0), ("2026-12-01T00:00:00Z", 4.0), ("2026-12-07T09:00:00Z", None)]
COOLDOWNS = [("zeta", NOW, "quota_exhausted"), ("alpha", "2026-12-07T10:00:01Z", "rate_limited"), ("cool-only", "2026-12-08T00:00:00Z", "rate_limited")]


def _corpus() -> list[tuple[str, dict[str, Any]]]:
    out: list[tuple[str, dict[str, Any]]] = []

    def add(name: str, **change: Any) -> None:
        out.append((name, {**BASE, **change}))

    for i in ["a", "a b", "a/b", "a\tb", "a　b", "a b", "a\u001cb", "a​b", "名" * 200, "名" * 201, "", "a:b", "a\nb"]:
        add(f"id {i[:8]!r} len={len(i)}", id=i)
    for f in ("model_name", "provider", "model"):
        add(f"{f} 空", **{f: ""})
        add(f"{f} 空白", **{f: " "})
    add("kind 未知", kind="web")
    for t in ["", "t" * 200, "t" * 201, "含 空白,逗號"]:
        add(f"tag len={len(t)}", tags=["ok", t])
    for r in ["env:A", "env:_a1", "env:", "env:1A", "env:A-B", "env:A\n", "env:é", "ENV:A", "keyring:s:a", "keyring:s:a:b", "keyring:s:a\nb",
              "keyring:s", "keyring::a", "keyring:s:", "keyring: : ", "", "plain"]:
        add(f"ref {r!r}", credential_ref=r)
    for b in [usd(0), usd(-0.01), usd(None), usd(1, "none"), usd(1, "5h"), usd(1, kind="eur"), usd(1, anchor=1), usd(1, anchor=28), usd(1, anchor=0),
              usd(1, anchor=29), usd(1, "daily", 5)]:
        add(f"budget {b}", budget=b)
    for c in [{"ctx": 1}, {"ctx": 0}, {"ctx": -1}, {"ctx": 1.5}, {"ctx": 1.0}, {"ctx": True}, {"ctx": "1"}, {"ctx": None}, {"tools": 1}, {"tools": "true"},
              {"vision": None}, {"efforts": []}, {"efforts": ["low", "low"]}, {"efforts": ["huge"]}, {"efforts": "low"}, {"efforts": None},
              {"x": {"token": 1}}, {"x": "sk-test-1234"}, {"api_key": 1}, {"x": "ok"}]:
        add(f"caps {c}", capabilities=c)
    for k in ["api_key", "API-Key", "x.api.key", "key", "cache_key", "token", "max_tokens", "tokens", "my_access_token", "client secret", "secrets",
              "pass\u001cword", "pass　word", "Authorization", "authorization2", "bearer", "credential", "sk-test-abcd", "xsk-test-abcd", "İapikey", "passwd", "idtoken"]:
        add(f"params 鍵 {k!r}", params={k: "v"})
        add(f"params 巢狀鍵 {k!r}", params={"a": [{"b": {k: None}}]})
    for v in ["sk-test-1234", "sk-abc", "sk-abcd", "SK-abcd", "task-1234", "xsk-abcd", "_sk-abcd", "é sk-abcd", "ésk-abcd", "\\nsk-abcd", "\\xsk-abcd",
              "\\u000ask-abcd", "\\u00zask-abcd", "%3Dsk-abcd", "%GDsk-abcd", "3Dsk-abcd", "sk-....", "sk-é", "sk-sk-abcd", "bearer", "bearer ", "bearer x", "Bearer: x",
              "BEARER==x", "bearerx", "forbearer x", "_bearer x", "é bearer x", "ébearer x", "bearer 'x'", "bearer \"", "bearer [REDACTED]", "bearer [REDACTED]x",
              "bearer [REDACTED] bearer y", "bearer =[REDACTED]", "bearer  [REDACTED]", "bearer\u001cx", "bearer　x", "bearer\n[REDACTED]\n", "bearer [redacted]"]:
        add(f"params 值 {v!r}", params={"a": ["x", {"b": v}]})
    for s in [None, {}, [], "x", {"other": []}, {"quota": None}, {"quota": {}}, {"quota": []}, {"quota": [{}]}, {"quota": ["x"]}, {"rate_limit": [{"http_status": 429}]},
              {"quota": [{"http_status": [402, 429]}]}, {"quota": [{"http_status": []}]}, {"quota": [{"http_status": "402"}]}, {"quota": [{"http_status": 402.0}]},
              {"quota": [{"exit_code": True}]}, {"quota": [{"exit_code_not": 0}]}, {"quota": [{"exit_code": -1}]}, {"quota": [{"error_code": "x"}]},
              {"quota": [{"error_code": ""}]}, {"quota": [{"error_code": ["a", ""]}]}, {"quota": [{"error_code": []}]}, {"quota": [{"match": {"m": "a|b"}}]},
              {"quota": [{"match": {"m": 1}}]}, {"quota": [{"match": {}}]}, {"quota": [{"match": []}]}, {"quota": [{"match": {"m": ""}}]}, {"quota": [{"equals": {"a": None}}]},
              {"quota": [{"equals": {}}]}, {"quota": [{"equals": []}]}, {"quota": [{"what": 1}]}, {"quota": [{"http_status": 402, "what": 1}]},
              {"quota": [{"equals": {"token": 1}}]}]:
        add(f"signals {s}", params={"signals": s})
    return out


def _cargo() -> str:
    found = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")
    if not Path(found).exists():
        pytest.fail("找不到 cargo:雙實作閘必須能建置 Rust 側(DIR-5 規則 5 (c))")
    return found


def _rows(home: Path, sql: str) -> list[tuple[Any, ...]]:
    conn = sqlite3.connect(home / "spillway.db")
    try:
        return conn.execute(sql).fetchall()
    finally:
        conn.close()


def _pick(deps: list[dict[str, Any]]) -> list[dict[str, Any]]:
    return sorted(({k: d[k] for k in FIELDS} for d in deps), key=lambda d: d["id"])


def test_rust_members_match_python(tmp_path: Path) -> None:
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    cargo = _cargo()
    py_home, rust_home, corpus_home = tmp_path / "py", tmp_path / "rust", tmp_path / "corpus"

    with Serve(py_home, cmd=python_cmd(), start_time=NOW, extra_env=NO_LOCAL) as s:
        for body in MEMBERS:
            r = s.request("POST", "/api/deployments", json=body)
            assert r.status_code == 201, (body["id"], r.text)
        rows = [{"ts": ts, "deployment_id": m["id"], "status": "ok", "cost_usd": cost} for m in MEMBERS for ts, cost in LEDGER]
        r = s.request("POST", "/__test__/ledger", json={"rows": rows})
        assert r.status_code == 200, r.text
        for dep, until, reason in COOLDOWNS:
            r = s.request("POST", "/__test__/cooldowns", json={"deployment": dep, "until": until, "reason": reason})
            assert r.status_code == 200, r.text
        expect = _pick(s.request("GET", "/api/deployments").json()["deployments"])
        dash = s.request("GET", "/api/dashboard").json()["deployments"]
        mods = s.request("GET", "/api/adapters").json()["modules"]
    quota_keys = ("id", "budget_type", "limit_amount", "window", "period_start", "next_reset", "period_spend", "remaining", "unlimited", "ratio",
                  "cooling_until", "cooling_reason")
    dashboard = [{k: d[k] for k in quota_keys} for d in dash]
    assert sum(d["cooling_until"] is not None for d in dashboard) == 2
    adapters = [{k: m[k] for k in ("module", "providers", "kinds", "access", "cardinality", "fallback_for_kinds", "models")} for m in mods]

    corpus = []
    with Serve(corpus_home, cmd=python_cmd(), control=False, extra_env=NO_LOCAL) as s:
        for name, body in _corpus():
            before = {r[0] for r in _rows(corpus_home, "SELECT id FROM deployments")}
            # 同一個 id 可能重複使用:已存在時改用 PUT 只驗證 body
            r = s.request("PUT", f"/api/deployments/{body['id']}", json=body) if body["id"] in before else s.request("POST", "/api/deployments", json=body)
            assert r.status_code in (200, 201, 422), (name, r.status_code)
            corpus.append({"name": name, "body": body, "accepted": r.status_code != 422})
    assert 40 < sum(c["accepted"] for c in corpus) < len(corpus) - 40, "語料應兩邊都有足夠案例"

    # ② 的資料庫先由 Python 建好 schema
    with Serve(rust_home, cmd=python_cmd(), control=False, extra_env=NO_LOCAL):
        pass

    job = tmp_path / "job.json"
    job.write_text(json.dumps({"db": str(py_home / "spillway.db"), "expect": expect, "now": NOW, "dashboard": dashboard, "adapters": adapters,
                               "corpus": corpus, "write": {"db": str(rust_home / "spillway.db"), "bodies": MEMBERS}}, ensure_ascii=False), encoding="utf-8")
    env = {**os.environ, "SPILLWAY_CROSS_MEMBERS": str(job), "RUSTUP_AUTO_INSTALL": "0"}
    r = subprocess.run([cargo, "test", "-p", "spillway-core", "--test", "store_members", "--offline", "--locked", "--",
                        "--ignored", "--exact", "cross_with_python"],
                       cwd=REPO / "rust", env=env, capture_output=True, text=True, timeout=1200)
    assert r.returncode == 0, r.stdout[-6000:] + r.stderr[-3000:]
    assert "1 passed" in r.stdout, r.stdout[-2000:]

    for sql in ("SELECT id, model_name, kind, provider, model, params, credential_ref, capabilities, enabled FROM deployments ORDER BY id",
                "SELECT deployment_id, tag FROM deployment_tags ORDER BY 1, 2",
                "SELECT deployment_id, type, limit_amount, window, reset_anchor FROM budgets ORDER BY 1"):
        assert _rows(rust_home, sql) == _rows(py_home, sql)
    with Serve(rust_home, cmd=python_cmd(), control=False, extra_env=NO_LOCAL) as s:
        assert _pick(s.request("GET", "/api/deployments").json()["deployments"]) == expect
