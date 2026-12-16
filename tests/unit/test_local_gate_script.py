"""CHG-20261216-01 T4:`scripts/local_gate.sh` 的環境設定、絕對路徑、SIGINT 檢查與失敗內容檔。

以暫存 repo 加假的 `.venv/bin/python` 執行真正的腳本:假 python 依 `-m` 的模組回應,並把收到的環境記到檔案。
只在有 bash 與 /proc 的環境(WSL、Linux)執行。
"""
from __future__ import annotations

import os
import shutil
import signal
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "local_gate.sh"

pytestmark = pytest.mark.skipif(sys.platform != "linux" or not Path("/proc/self/status").exists(),
                                reason="需要 bash 與 /proc(WSL、Linux)")

SECRET_LINE = "AssertionError: detail-only-in-failures-file"

FAKE_PY = r"""#!/bin/bash
# 假的 python:記下環境,依 -m 的模組回應
{
  echo "ARGS=$*"
  echo "PATH=$PATH"
  echo "RUSTUP_AUTO_INSTALL=${RUSTUP_AUTO_INSTALL:-}"
  echo "PYTHONPATH=${PYTHONPATH:-}"
  echo "CMD_B=${SPILLWAY_PARITY_CMD_B:-}"
} >>"$FAKE_LOG"
case "$2" in
  pytest)
    for a in "$@"; do case "$a" in --gate-results=*) : >"${a#--gate-results=}";; esac; done
    if [ "${FAKE_FAIL:-0}" = 1 ]; then
      echo "F."
      echo "____ test_x ____"
      echo "AssertionError: detail-only-in-failures-file"
      echo "1 failed, 1 passed in 0.01s"
      exit 1
    fi
    echo ".."; echo "2 passed in 0.01s"; exit 0;;
  behave) exit 0;;
  tests.parity.behave_gate|tests.parity.rust_smoke) exit 0;;
  tests.parity.gate_report) exit 0;;
  *) exit 0;;
esac
"""


def _repo(tmp: Path) -> Path:
    root = tmp / "repo"
    (root / "scripts").mkdir(parents=True)
    shutil.copy(SCRIPT, root / "scripts" / "local_gate.sh")
    venv = root / ".venv" / "bin"
    venv.mkdir(parents=True)
    py = venv / "python"
    py.write_text(FAKE_PY, encoding="utf-8")
    py.chmod(0o755)
    (root / "tests" / "blackbox").mkdir(parents=True)
    (root / "tests" / "blackbox" / "converted_roots.txt").write_text("# none\n", encoding="utf-8")
    b = root / "bin" / "spillway-rs"
    b.parent.mkdir()
    b.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    b.chmod(0o755)
    (root / ".gitignore").write_text("artifacts/\n.venv/\n", encoding="utf-8")
    env = {**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t",
           "GIT_COMMITTER_EMAIL": "t@t"}
    for cmd in (["git", "init", "-q"], ["git", "add", "-A"], ["git", "commit", "-qm", "init"]):
        subprocess.run(cmd, cwd=root, check=True, env=env)
    return root


def _run(root: Path, tmp: Path, *, cmd_b: str = "bin/spillway-rs", fail: bool = False,
         ignore_sigint: bool = False) -> subprocess.CompletedProcess[str]:
    env = {k: v for k, v in os.environ.items() if k not in ("PYTHONPATH", "RUSTUP_AUTO_INSTALL")}
    env.update(SPILLWAY_PARITY_CMD_B=cmd_b, FAKE_LOG=str(tmp / "fake.log"), FAKE_FAIL="1" if fail else "0",
               PATH="/usr/bin:/bin", HOME=str(tmp / "home"))

    def pre() -> None:
        signal.signal(signal.SIGINT, signal.SIG_IGN if ignore_sigint else signal.SIG_DFL)

    return subprocess.run(["bash", str(root / "scripts" / "local_gate.sh")], cwd=tmp, env=env, text=True,
                          capture_output=True, preexec_fn=pre, timeout=120)


def _log(tmp: Path) -> str:
    return (tmp / "fake.log").read_text(encoding="utf-8")


def test_sets_path_rustup_pythonpath_and_absolute_cmd_b(tmp_path: Path) -> None:
    root = _repo(tmp_path)
    r = _run(root, tmp_path)
    assert r.returncode == 0, r.stdout + r.stderr
    log = _log(tmp_path)
    assert f"PATH={tmp_path / 'home'}/.cargo/bin:" in log
    assert "RUSTUP_AUTO_INSTALL=0" in log
    assert f"PYTHONPATH={root}/src" in log
    want_b = f"CMD_B={(root / 'bin' / 'spillway-rs').resolve()}"
    assert want_b in log, "相對路徑必須轉成絕對路徑"
    assert "CMD_B=bin/spillway-rs" not in log


def test_refuses_when_sigint_is_ignored(tmp_path: Path) -> None:
    root = _repo(tmp_path)
    r = _run(root, tmp_path, ignore_sigint=True)
    assert r.returncode == 2
    assert "SIGINT 被忽略" in r.stderr
    assert not (tmp_path / "fake.log").exists(), "拒絕時不得跑任何一段"


def test_failure_details_go_to_file_not_terminal(tmp_path: Path) -> None:
    root = _repo(tmp_path)
    r = _run(root, tmp_path, fail=True)
    assert SECRET_LINE not in r.stdout + r.stderr, "失敗內容不上終端"
    assert "1 failed, 1 passed" in r.stdout, "終端仍有總計"
    sha = subprocess.run(["git", "rev-parse", "HEAD"], cwd=root, text=True, capture_output=True,
                         check=True).stdout.strip()
    f = root / "artifacts" / "gate" / f"{sha}-failures.log"
    text = f.read_text(encoding="utf-8")
    assert SECRET_LINE in text
    assert "===== pytest_full(exit=1)" in text
    assert (f.stat().st_mode & 0o777) == 0o600


def test_passing_run_leaves_no_failures_file(tmp_path: Path) -> None:
    root = _repo(tmp_path)
    sha = subprocess.run(["git", "rev-parse", "HEAD"], cwd=root, text=True, capture_output=True,
                         check=True).stdout.strip()
    stale = root / "artifacts" / "gate" / f"{sha}-failures.log"
    stale.parent.mkdir(parents=True)
    stale.write_text("old", encoding="utf-8")
    r = _run(root, tmp_path)
    assert r.returncode == 0, r.stdout + r.stderr
    assert not stale.exists(), "舊的失敗內容檔不得留下"
