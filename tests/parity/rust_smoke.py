"""本機閘的 Rust 冒煙前提(CHG-20261108-01 AM-16「冒煙前提」;CHG-20261201-02 T10)。不 import spillway。

    python -m tests.parity.rust_smoke <Rust 版命令>

在暫存 `SPILLWAY_HOME`:`init` 結束碼 0 且 stdout 一行 43 字元 token;以測試控制開啟的 `serve` 就緒(spec 14.4)、
`GET /api/settings/context` 200;SIGTERM 後以 −15 結束;stderr 沒有 panic。任一不成立結束碼 1(本機閘把整個 Rust 側判失敗)。
只印項目名稱與成敗,不印 serve 輸出(可能含秘密)。
"""
from __future__ import annotations

import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

from tests.blackbox.harness import EXIT_SIGTERM, Serve, child_env

_PANIC = re.compile(rb"^thread '.*' panicked at ", re.M)


def smoke(cmd: list[str]) -> list[str]:
    """回傳不成立的項目名稱(空清單表示通過)。"""
    problems: list[str] = []
    tmp = Path(tempfile.mkdtemp(prefix="spillway-rust-smoke-"))
    try:
        home = tmp / "home"
        r = subprocess.run([*cmd, "init"], env=child_env(home), cwd=str(tmp), capture_output=True, text=True, timeout=60)
        lines = r.stdout.splitlines()
        if r.returncode != 0 or len(lines) != 1 or len(lines[0]) != 43:
            problems.append("init")
        s = Serve(home, cmd=cmd, control=True)
        try:
            s.start(timeout=60)
        except RuntimeError:
            problems.append("serve_ready")
            s.kill()
            return problems
        try:
            if s.request("GET", "/api/settings/context").status_code != 200:
                problems.append("settings_context")
        finally:
            code = s.stop(signal.SIGTERM)
        if code != EXIT_SIGTERM:
            problems.append("sigterm_exit")
        if _PANIC.search(s.stderr_bytes()):
            problems.append("panic")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return problems


def main(argv: list[str]) -> int:
    if len(argv) != 1:
        print("用法:python -m tests.parity.rust_smoke <Rust 版命令>", file=sys.stderr)
        return 2
    problems = smoke(shlex.split(argv[0]))
    for p in problems:
        print(f"rust_smoke:failed:{p}")
    print(f"rust_smoke:{'ok' if not problems else 'FAILED'}")
    return 0 if not problems else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
