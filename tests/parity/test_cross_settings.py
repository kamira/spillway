"""設定頁的資料存取:Python 版與 Rust `spillway_core::store::settings` 對同一個資料庫、同一份設定檔的解讀一致
(CHG-20261207-05 T1–T3 L2)。不 import spillway。

桌面程式不經 HTTP,黑箱閘蓋不到;以 `cargo test -p spillway-core --test store_settings -- --ignored cross_*` 驅動 Rust 側。
與 `test_cross_catalog.py` 相同:未設 `SPILLWAY_PARITY_CMD_B` 時 skip,設了卻找不到 cargo 判失敗。一律使用暫存 `SPILLWAY_HOME`。
存取 token 的明文不寫檔、不進命令列:Rust 測試重新產生後,自己以它呼叫執行中的 Python 版。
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

pytestmark = pytest.mark.skipif(second_impl_cmd() is None, reason="未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")


def _cargo() -> str:
    found = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")
    if not Path(found).exists():
        pytest.fail("找不到 cargo:雙實作閘必須能建置 Rust 側(DIR-5 規則 5 (c))")
    return found


def run_rust(test: str, **env: object) -> None:
    """執行一個 `cross_*` 測試;環境變數名為 `SPILLWAY_CROSS_<大寫鍵>`。"""
    full = {**os.environ, "RUSTUP_AUTO_INSTALL": "0", **{f"SPILLWAY_CROSS_{k.upper()}": str(v) for k, v in env.items()}}
    r = subprocess.run([_cargo(), "test", "-p", "spillway-core", "--test", "store_settings", "--offline", "--locked", "--",
                        "--ignored", "--exact", test],
                       cwd=REPO / "rust", env=full, capture_output=True, text=True, timeout=1200)
    assert r.returncode == 0, r.stdout[-3000:] + r.stderr[-3000:]
    assert "1 passed" in r.stdout, r.stdout[-2000:]


def _get_context(s: Serve) -> str:
    c = s.request("GET", "/api/settings/context").json()
    return f"{int(c['record_context_default'])}\t{c['context_retention_days']}\t{c['context_max_bytes']}"


def test_context_settings_agree_in_both_directions(tmp_path: Path) -> None:
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s:
        # 缺鍵:兩邊的預設值相同
        run_rust("cross_context_read_then_write", db=s.db_path, expect=_get_context(s), write="0\t0\t1024")
        assert _get_context(s) == "0\t0\t1024"
        body = {"record_context_default": True, "context_retention_days": 36500, "context_max_bytes": 65536}
        assert s.request("PUT", "/api/settings/context", json=body).status_code == 200
        run_rust("cross_context_read_then_write", db=s.db_path, expect="1\t36500\t65536", write="1\t14\t262144")
        assert _get_context(s) == "1\t14\t262144"


def test_python_accepts_the_token_rotated_by_rust(tmp_path: Path) -> None:
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s:
        old = s.auth_headers()
        run_rust("cross_rotated_token_is_accepted_by_python", db=s.db_path, port=s.port)
        assert s.request("POST", "/mcp/all", headers=old, json={}).status_code == 401, "舊 token 應立即失效"
