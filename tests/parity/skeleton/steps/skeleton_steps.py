"""`tests/parity/skeleton/rust_skeleton.feature` 的步驟(CHG-20261201-02 T10;使用者故事 3、5)。不 import spillway。

受測實作是 `SPILLWAY_CMD`(未設為 Python 版);「第一實作」指另一個實作:受測為 Rust(`SPILLWAY_IMPL=rust`)時是 Python 版,
受測為 Python 時是 `SPILLWAY_PARITY_CMD_B`(未設時與受測相同)。「第二實作」就是受測實作。一律使用暫存 `SPILLWAY_HOME`,
情境結束時停掉所有 serve 並刪除暫存目錄(environment.py)。
"""
from __future__ import annotations

import hashlib
import socket
import subprocess
import sys
import tempfile
from pathlib import Path

import httpx
from behave import given, then, when

from tests.blackbox.db import read_db
from tests.blackbox.harness import EXIT_PREFLIGHT, Serve, child_env, parse_tokens, require_implemented, spillway_cmd, spillway_impl
from tests.blackbox.mcp import INIT_BODY
from tests.blackbox.ports import free_port, lan_ip
from tests.parity.runner import second_impl_cmd

PYTHON_CMD = [sys.executable, "-m", "spillway"]


def _other_cmd() -> list[str]:
    if spillway_impl() == "rust":
        return PYTHON_CMD
    return second_impl_cmd() or spillway_cmd()


def _new_home(context) -> Path:
    context.tmp = Path(tempfile.mkdtemp(prefix="spillway-skeleton-"))
    context.home = context.tmp / "home"
    return context.home


def _cli(cmd: list[str], home: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run([*cmd, *args], env=child_env(home), cwd=str(home.parent), capture_output=True, text=True,
                          timeout=60)


def _start(context, cmd: list[str] | None = None) -> Serve:
    s = Serve(context.home, cmd=cmd or spillway_cmd(), control=False)
    context.serves.append(s)
    return s.start()


def _listening(port: int, host: str = "127.0.0.1") -> bool:
    try:
        socket.create_connection((host, port), timeout=1).close()
        return True
    except OSError:
        return False


# ---------------------------------------------------------------- 資料目錄


@given("一個空的暫存資料目錄")
def step_empty_home(context):
    _new_home(context)


@given("一個已在執行 serve 的暫存資料目錄")
def step_running_home(context):
    _new_home(context)
    context.serve = _start(context)


# ---------------------------------------------------------------- init


@when("執行 init")
def step_init(context):
    context.init = _cli(spillway_cmd(), context.home, "init")
    context.token = context.init.stdout.strip()


@when("再執行一次 init")
def step_init_again(context):
    context.init = _cli(spillway_cmd(), context.home, "init")


@then("結束碼為 0,stdout 只有一行 43 個字元的 token")
def step_init_token(context):
    r = context.init
    assert r.returncode == 0, r.returncode
    lines = r.stdout.splitlines()
    assert len(lines) == 1 and len(lines[0]) == 43, len(lines)
    assert lines[0] not in r.stderr


@then("資料庫存的是該 token 的 sha256 十六進位,資料庫檔案不含 token 明文")
def step_token_hashed(context):
    with read_db(context.home) as conn:
        rows = conn.execute("SELECT value FROM settings WHERE key = 'access_token_sha256'").fetchall()
    assert [r[0] for r in rows] == [hashlib.sha256(context.token.encode()).hexdigest()]
    for f in context.home.glob("spillway.db*"):
        assert context.token.encode() not in f.read_bytes(), f.name


@then("結束碼為 0,stdout 沒有 token")
def step_init_no_token(context):
    assert context.init.returncode == 0 and context.init.stdout == "", context.init.returncode


# ---------------------------------------------------------------- serve


@when("啟動 serve 並等待就緒")
def step_serve(context):
    context.serve = _start(context)


@then("GET /api/settings/context 回傳 HTTP 200")
def step_context_200(context):
    assert context.serve.request("GET", "/api/settings/context").status_code == 200


@then("行程只在 127.0.0.1 監聽")
def step_loopback_only(context):
    assert _listening(context.serve.port)
    ip = lan_ip()
    if ip is not None:
        assert not _listening(context.serve.port, ip), "不得在非 loopback 位址監聽"


@then("stderr 恰有一行 TOKEN_NOTICE,其餘 stderr 與 stdout 不含 token")
def step_token_once(context):
    s = context.serve
    tokens = parse_tokens(s.stderr_bytes())
    assert len(tokens) == 1, len(tokens)
    token = tokens[0].encode()
    rest = b"\n".join(ln for ln in s.stderr_bytes().split(b"\n") if not ln.endswith(token))
    assert token not in rest
    assert token not in s._out_pump.raw()


@when("對同一資料目錄再啟動一個 serve")
def step_second_serve(context):
    context.port2 = free_port()
    context.second = subprocess.run([*spillway_cmd(), "serve", "--port", str(context.port2)], env=child_env(context.home),
                                    cwd=str(context.home.parent), capture_output=True, text=True, timeout=60)


@then("第二個 serve 的結束碼為 1,且沒有開始監聽")
def step_second_refused(context):
    assert context.second.returncode == EXIT_PREFLIGHT, context.second.returncode
    assert not _listening(context.port2)


@when("對同一資料目錄執行 init")
def step_init_locked(context):
    context.init = _cli(spillway_cmd(), context.home, "init")


@then("init 的結束碼為 1")
def step_init_refused(context):
    assert context.init.returncode == EXIT_PREFLIGHT, context.init.returncode


# ---------------------------------------------------------------- 跨實作


@given("第一實作在空的暫存資料目錄執行 init 取得 token")
def step_other_init(context):
    _new_home(context)
    r = _cli(_other_cmd(), context.home, "init")
    assert r.returncode == 0, r.returncode
    context.token = r.stdout.strip()


@when("第二實作以同一資料目錄啟動 serve")
def step_tested_serve(context):
    context.serve = _start(context)


@then("以該 token 呼叫第二實作的已驗證端點成功")
def step_token_accepted(context):
    r = httpx.post(context.serve.url("/mcp/all"), json=INIT_BODY, timeout=30, trust_env=False,
                   headers={"Accept": "application/json, text/event-stream", "Authorization": f"Bearer {context.token}"})
    require_implemented(r)
    assert r.status_code == 200, r.status_code


@then("第二實作不印 TOKEN_NOTICE")
def step_no_reissue(context):
    assert parse_tokens(context.serve.stderr_bytes()) == []
