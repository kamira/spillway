"""CHG-20261201-02 acceptance step (6): sentinel scan on Windows with the packaged executables.

usage (Windows): python -I scripts/acceptance_sentinel_scan.py <extracted zip>/spillway <repo root>

1. temp SPILLWAY_HOME; `spillway-rs.exe init` -> token (the sentinel; never printed by this script).
2. `spillway-rs.exe serve --port P` with the same home: GET /api/settings/context with the token, then Ctrl-Break.
3. `spillway-desktop.exe --headless-test --port Q` with the same home: wait for `ready`, close stdin.
4. scan for the token (plain, UTF-16LE, base64 of the raw bytes is not applicable): every file under the temp home
   (DB, -wal, -shm, desktop.json, logs), stdout/stderr of steps 2-3, artifacts/m5-skel/desktop/* contents and names.
   Also scan UIA records and screenshot names for any 43-char base64url run (token shape) as a proxy for the e2e run's
   own token, which is not kept.
Prints counts only. Exit 0 when hits == 0.
"""
from __future__ import annotations

import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

TOKEN_SHAPE = re.compile(rb"(?<![A-Za-z0-9_-])[A-Za-z0-9_-]{43}(?![A-Za-z0-9_-])")


def free_port() -> int:
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def wait_http(port: int, token: str, secs: float = 20) -> int:
    end = time.time() + secs
    while time.time() < end:
        try:
            req = urllib.request.Request(f"http://127.0.0.1:{port}/api/settings/context",
                                         headers={"Authorization": f"Bearer {token}"})
            with urllib.request.urlopen(req, timeout=2) as r:
                return r.status
        except OSError:
            time.sleep(0.2)
    return -1


def main() -> int:
    exe_dir, repo = Path(sys.argv[1]), Path(sys.argv[2])
    rs, desk = exe_dir / "spillway-rs.exe", exe_dir / "spillway-desktop.exe"
    home = Path(tempfile.mkdtemp(prefix="spillway-sentinel-"))
    env = {**os.environ, "SPILLWAY_HOME": str(home)}
    outputs: list[bytes] = []
    try:
        p = subprocess.run([str(rs), "init"], env=env, capture_output=True, timeout=60)
        outputs.append(p.stderr)
        token = p.stdout.decode().strip().splitlines()[-1].strip()
        assert p.returncode == 0 and len(token) == 43, f"init rc={p.returncode} len={len(token)}"

        port = free_port()
        srv = subprocess.Popen([str(rs), "serve", "--port", str(port)], env=env, stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
        st = wait_http(port, token)
        srv.send_signal(signal.CTRL_BREAK_EVENT)
        o, e = srv.communicate(timeout=60)
        outputs += [o, e]
        print(f"serve: context={st} exit={srv.returncode}")

        port2 = free_port()
        d = subprocess.Popen([str(desk), "--headless-test", "--port", str(port2)], env=env, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        st2 = wait_http(port2, token)
        o, e = d.communicate(input=b"", timeout=90)
        outputs += [o, e]
        print(f"desktop headless: context={st2} exit={d.returncode} ready_line={b'ready ' in o}")

        tok = token.encode()
        tok16 = token.encode("utf-16-le")
        hits: list[str] = []
        files = [f for f in home.rglob("*") if f.is_file()]
        for f in files:
            b = f.read_bytes()
            if tok in b or tok16 in b:
                hits.append(f"home:{f.name}")
        for i, b in enumerate(outputs):
            if tok in b:
                hits.append(f"output#{i}")
        art = repo / "artifacts" / "m5-skel" / "desktop"
        art_files = [f for f in art.rglob("*") if f.is_file()] if art.is_dir() else []
        shape_hits = []
        for f in art_files:
            b = f.read_bytes()
            if tok in b or tok.decode() in f.name:
                hits.append(f"artifact:{f.name}")
            if f.suffix == ".txt" and TOKEN_SHAPE.search(b):
                shape_hits.append(f.name)
            if TOKEN_SHAPE.search(f.name.encode()):
                shape_hits.append(f.name)
        print(f"scanned: home files={len(files)} ({', '.join(sorted(x.name for x in files))}); "
              f"process outputs={len(outputs)}; artifact files={len(art_files)}")
        print(f"token hits: {len(hits)} {hits}")
        print(f"token-shaped strings in UIA records / file names: {len(shape_hits)} {shape_hits}")
        return 0 if not hits and not shape_hits and st == 200 and st2 == 200 else 1
    finally:
        shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
