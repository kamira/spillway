"""兩個實作開同一個資料目錄(CHG-20261108-01 AM-14;CHG-20261201-02 T10 L2;data.md 資料目錄鎖)。不 import spillway。

雙向(Python → Rust、Rust → Python):
- B 開啟 A 建立的資料庫前後,資料列與 schema snapshot 不變;
- A 持鎖(serve 執行中)時 B 的 `serve`、`init` 結束碼 1;
- A 被 SIGKILL 後 B 可開啟且資料完整;A 是 Python 版時斷言確實留下 `-wal`、`-shm`(Rust 骨架每個請求開關一條連線,
  兩個請求之間沒有開著的連線,不會留下這兩個檔,只驗證 B 可開啟與資料完整);
- B 不重印 TOKEN_NOTICE。
另 Rust `init` 的 token 能通過 Python 的 `/mcp/*`(Rust 骨架沒有需驗證的端點,反方向不適用)。

第二實作取 `SPILLWAY_PARITY_CMD_B`;未設時 skip(本機閘一律設定)。一律使用暫存 `SPILLWAY_HOME`。
"""
from __future__ import annotations

import signal
import subprocess
import sys
from pathlib import Path

import httpx
import pytest

from tests.blackbox.db import read_db, schema_snapshot, snapshot
from tests.blackbox.harness import EXIT_PREFLIGHT, Serve, child_env, parse_tokens
from tests.blackbox.mcp import INIT_BODY
from tests.blackbox.ports import free_port
from tests.parity.runner import second_impl_cmd

PYTHON_CMD = [sys.executable, "-m", "spillway"]


def _rust() -> list[str]:
    cmd = second_impl_cmd()
    if cmd is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    return cmd


@pytest.fixture(params=["python_to_rust", "rust_to_python"])
def pair(request) -> tuple[list[str], list[str]]:
    rust = _rust()
    return (PYTHON_CMD, rust) if request.param == "python_to_rust" else (rust, PYTHON_CMD)


def _cli(cmd: list[str], home: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run([*cmd, *args], env=child_env(home), cwd=str(home.parent), capture_output=True, text=True,
                          timeout=60)


def _state(home: Path) -> tuple[dict, dict]:
    with read_db(home) as conn:
        return snapshot(conn), schema_snapshot(conn)


def _init_token(cmd: list[str], home: Path) -> str:
    r = _cli(cmd, home, "init")
    assert r.returncode == 0, r.returncode
    token = r.stdout.strip()
    assert len(token) == 43
    return token


def test_other_side_open_keeps_snapshot_and_does_not_reissue_token(tmp_path, pair):
    a, b = pair
    home = tmp_path / "home"
    _init_token(a, home)
    before = _state(home)
    with Serve(home, cmd=b, control=False) as s:
        assert s.request("GET", "/api/settings/context").status_code == 200
        assert s.request("GET", "/api/settings").json()["token_issued"] is True
        assert parse_tokens(s.stderr_bytes()) == [], "B 不得重印 TOKEN_NOTICE"
    assert _state(home) == before


def test_lock_held_by_one_side_blocks_the_other(tmp_path, pair):
    a, b = pair
    home = tmp_path / "home"
    with Serve(home, cmd=a, control=False):
        r = subprocess.run([*b, "serve", "--port", str(free_port())], env=child_env(home), cwd=str(home.parent),
                           capture_output=True, text=True, timeout=60)
        assert r.returncode == EXIT_PREFLIGHT, r.returncode
        assert _cli(b, home, "init").returncode == EXIT_PREFLIGHT


def test_other_side_opens_after_sigkill(tmp_path, pair):
    a, b = pair
    home = tmp_path / "home"
    s = Serve(home, cmd=a, control=False).start()
    try:
        assert s.request("GET", "/api/settings").json()["token_issued"] is True
        before = _state(home)
        s.proc.send_signal(signal.SIGKILL)
        s.proc.wait(10)
    finally:
        s.kill()
    if a == PYTHON_CMD:
        assert (home / "spillway.db-wal").exists() and (home / "spillway.db-shm").exists(), "Python 版被 SIGKILL 應留下 -wal、-shm"
    with Serve(home, cmd=b, control=False) as s2:
        assert s2.request("GET", "/api/settings").json()["token_issued"] is True
        assert parse_tokens(s2.stderr_bytes()) == []
    assert _state(home) == before


def test_rust_init_token_authenticates_python_mcp(tmp_path):
    rust = _rust()
    home = tmp_path / "home"
    token = _init_token(rust, home)
    with Serve(home, cmd=PYTHON_CMD, control=False) as s:
        headers = {"Accept": "application/json, text/event-stream"}
        ok = httpx.post(s.url("/mcp/all"), json=INIT_BODY, headers={**headers, "Authorization": f"Bearer {token}"},
                        timeout=30, trust_env=False)
        bad = httpx.post(s.url("/mcp/all"), json=INIT_BODY, headers={**headers, "Authorization": "Bearer " + "x" * 43},
                         timeout=30, trust_env=False)
        assert ok.status_code == 200, ok.status_code
        assert bad.status_code == 401, bad.status_code
