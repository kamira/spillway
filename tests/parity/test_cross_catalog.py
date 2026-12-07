"""Python 版建立的成員、群組、route,Rust `spillway_core::store::catalog` 讀出相同清單(CHG-20261204-01 T3 L2)。不 import spillway。

Python 版經管理 API(`POST /api/deployments`、`/api/groups`、`/api/routes`)建立資料,預期清單取自同一個 API 的 GET 回應
(依 id/名稱排序);Rust 側以 `cargo test -p spillway-core --test store_catalog -- --ignored cross_reads_python_created_db`
讀同一個資料庫比對(環境變數 `SPILLWAY_CROSS_DB`、`SPILLWAY_CROSS_EXPECT`)。桌面分頁不經 HTTP,黑箱閘蓋不到,
以此驗證兩個實作對同一個資料庫的解讀一致(CHG-20261204-01 決策 10)。

與 `test_cross_open.py` 相同:未設 `SPILLWAY_PARITY_CMD_B`(沒有第二實作)時 skip,本機閘一律設定;設了卻找不到 cargo 判失敗
(DIR-5 規則 5 (c) 不得略過)。一律使用暫存 `SPILLWAY_HOME`。
"""
from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

from tests.blackbox.harness import Serve, python_cmd
from tests.parity.runner import second_impl_cmd

REPO = Path(__file__).resolve().parents[2]
LOCAL = {"kind": "local", "provider": "hosted_vllm", "model": "local-model", "params": {"api_base": "http://127.0.0.1:9/v1"},
         "capabilities": {"ctx": 32768, "tools": False, "vision": False, "efforts": []}}


def _cargo() -> str:
    found = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")
    if not Path(found).exists():
        pytest.fail("找不到 cargo:雙實作閘必須能建置 Rust 側(DIR-5 規則 5 (c))")
    return found


def test_rust_catalog_reads_python_created_entries(tmp_path: Path) -> None:
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    cargo = _cargo()
    home = tmp_path / "home"
    with Serve(home, cmd=python_cmd(), control=False) as s:
        for dep_id, tags, enabled in [("zeta", ["b"], True), ("alpha", ["a"], False), ("mid", ["a", "b"], True)]:
            body = {"id": dep_id, "model_name": f"m-{dep_id}", **LOCAL, "tags": tags, "enabled": enabled}
            assert s.request("POST", "/api/deployments", json=body).status_code == 201
        for g in ["g2", "g1"]:
            body = {"name": g, "selector": {"all": [], "any": ["a"], "none": []}}
            assert s.request("POST", "/api/groups", json=body).status_code == 201
        assert s.request("POST", "/api/routes", json={"name": "r-task", "target": {"tags": {"all": ["a"]}},
                                                     "mode": "task"}).status_code == 201
        assert s.request("POST", "/api/routes", json={"name": "r-chat", "target": {"group": "g1"}}).status_code == 201
        deps = s.request("GET", "/api/deployments").json()["deployments"]
        groups = s.request("GET", "/api/groups").json()["groups"]
        routes = s.request("GET", "/api/routes").json()["routes"]
    rows = [f"member\t{d['id']}\t{d['model_name']}\t{d['kind']}\t{int(bool(d['enabled']))}"
            for d in sorted(deps, key=lambda d: d["id"])]
    rows += [f"route\t{r['name']}\t{r['mode']}" for r in sorted(routes, key=lambda r: r["name"])]
    rows += [f"group\t{g['name']}" for g in sorted(groups, key=lambda g: g["name"])]
    assert any(r.endswith("\t0") for r in rows if r.startswith("member")), "應有一個停用成員"
    expect = tmp_path / "expect.tsv"
    expect.write_text("\n".join(rows) + "\n", encoding="utf-8")
    env = {**os.environ, "SPILLWAY_CROSS_DB": str(home / "spillway.db"), "SPILLWAY_CROSS_EXPECT": str(expect),
           "RUSTUP_AUTO_INSTALL": "0"}
    r = subprocess.run([cargo, "test", "-p", "spillway-core", "--test", "store_catalog", "--offline", "--locked", "--",
                        "--ignored", "--exact", "cross_reads_python_created_db"],
                       cwd=REPO / "rust", env=env, capture_output=True, text=True, timeout=1200)
    assert r.returncode == 0, r.stdout[-3000:] + r.stderr[-3000:]
    assert "1 passed" in r.stdout, r.stdout[-2000:]
