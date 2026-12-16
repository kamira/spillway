"""Rust 版的委派驗證(CHG-20261201-02 驗收;autopilot `### Quality checks`)。只用標準庫,在 WSL 執行。

    python3 scripts/quality_rust.py typecheck --out artifacts/quality/typecheck-report.jsonl
    python3 scripts/quality_rust.py osv --out artifacts/quality/audit-report.json

- `typecheck`:對 Windows gnu 與 Linux 兩個目標跑 `cargo clippy --workspace --all-targets --offline --locked
  --message-format=json`(Rust 的型別檢查由編譯器完成,clippy 另加常見錯誤樣式),把每則 error 或 warning 的
  compiler-message 轉成 mypy `--output=json` 的格式(一行一個物件,`severity: error`),交給 autopilot 的判讀器。
  建置目錄為 `CARGO_TARGET_DIR`,沒設時為 `~/cargo-target/spillway`;平行的 worktree 要各設一個(CHG-20261208-02)。
  manifest 層級的 unused-dependency 提示不是 compiler-message,不在報告內(兩個未使用相依已記入 CHG)。
- `osv`:把 `rust/Cargo.lock` 每個 crates.io 套件送到 OSV(https://api.osv.dev/v1/querybatch,生態系 `crates.io`),
  命中的公告以 pip-audit 的 JSON 格式寫出(`{"dependencies":[{"name","version","vulns":[{"id","description"}]}]}`)。
  送出的只有公開套件名稱與版本。CHG-20261108-01 AM-16 的公告查核。
結束碼:0 產物已寫出(是否有發現由判讀器決定);2 執行失敗。
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tomllib
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / "rust"
TARGETS = ("x86_64-pc-windows-gnu", "x86_64-unknown-linux-gnu")
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
OSV_BATCH = "https://api.osv.dev/v1/querybatch"
OSV_VULN = "https://api.osv.dev/v1/vulns/"
UA = "spillway-quality/0.1 (governance tooling)"


def target_dir() -> str:
    """建置目錄:有設 `CARGO_TARGET_DIR` 時用它(平行的 worktree 各用各的,不沿用彼此的舊產物),沒設或為空時用預設。"""
    return os.environ.get("CARGO_TARGET_DIR") or os.path.expanduser("~/cargo-target/spillway")


def typecheck(out: Path) -> int:
    env = {**os.environ, "RUSTUP_AUTO_INSTALL": "0",
           "CARGO_TARGET_DIR": target_dir(),
           "PATH": os.path.expanduser("~/.cargo/bin") + os.pathsep + os.environ.get("PATH", "")}
    lines: list[str] = []
    for t in TARGETS:
        # Linux 只建 CLI 相關 crate(決策 4:不建 Slint 桌面程式的 Linux 版)
        pkgs = ["--workspace"] if t.endswith("windows-gnu") else ["-p", "spillway-core", "-p", "spillway-platform",
                                                                 "-p", "spillway-http", "-p", "spillway-rs"]
        p = subprocess.run(["cargo", "clippy", *pkgs, "--all-targets", "--offline", "--locked", "--target", t,
                            "--message-format=json"], cwd=RUST, env=env, capture_output=True, text=True)
        built = False
        for raw in p.stdout.splitlines():
            try:
                m = json.loads(raw)
            except ValueError:
                continue
            if m.get("reason") == "build-finished":
                built = bool(m.get("success"))
            if m.get("reason") != "compiler-message":
                continue
            msg = m.get("message") or {}
            if msg.get("level") not in ("error", "warning"):
                continue
            span = next((s for s in msg.get("spans") or [] if s.get("is_primary")), {})
            lines.append(json.dumps({"file": span.get("file_name", m.get("target", {}).get("name", "")),
                                     "line": span.get("line_start", 0), "severity": "error",
                                     "code": (msg.get("code") or {}).get("code") or msg.get("level"),
                                     "message": f"[{t}] {msg.get('message', '')}"}, ensure_ascii=False))
        if not built:
            print(f"quality_rust: clippy({t})沒有成功結束(rc={p.returncode})", file=sys.stderr)
            print(p.stderr[-1500:], file=sys.stderr)
            return 2
    out.parent.mkdir(parents=True, exist_ok=True)
    # 沒有發現時也寫一行說明(空檔會被視為沒跑過);判讀器只讀以 { 開頭的行
    out.write_text("\n".join(lines or ["# clippy(Windows gnu、Linux):0 個 error/warning"]) + "\n", encoding="utf-8")
    print(f"quality_rust: typecheck 發現 {len(lines)} 則,寫入 {out}")
    return 0


def _post(url: str, body: dict) -> dict:
    req = urllib.request.Request(url, data=json.dumps(body).encode(), headers={"Content-Type": "application/json",
                                                                               "User-Agent": UA})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.loads(r.read().decode())


def _get(url: str) -> dict:
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": UA}), timeout=60) as r:
        return json.loads(r.read().decode())


def osv(out: Path) -> int:
    lock = tomllib.loads((RUST / "Cargo.lock").read_text(encoding="utf-8"))
    pkgs = sorted({(p["name"], p["version"]) for p in lock["package"] if p.get("source") == CRATES_IO})
    deps: list[dict] = []
    hits = 0
    for i in range(0, len(pkgs), 500):
        chunk = pkgs[i:i + 500]
        res = _post(OSV_BATCH, {"queries": [{"package": {"name": n, "ecosystem": "crates.io"}, "version": v}
                                            for n, v in chunk]})
        for (name, version), r in zip(chunk, res.get("results", [])):
            vulns = []
            for v in r.get("vulns") or []:
                detail = _get(OSV_VULN + v["id"])
                vulns.append({"id": v["id"], "description": (detail.get("summary") or detail.get("details") or "")[:300]})
            hits += len(vulns)
            deps.append({"name": name, "version": version, "vulns": vulns})
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps({"source": "osv.dev crates.io", "packages": len(pkgs), "dependencies": deps},
                              ensure_ascii=False, indent=1), encoding="utf-8")
    print(f"quality_rust: OSV 查詢 {len(pkgs)} 個套件,命中 {hits} 則公告,寫入 {out}")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("action", choices=("typecheck", "osv"))
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args(argv)
    out = a.out if a.out.is_absolute() else ROOT / a.out
    try:
        return typecheck(out) if a.action == "typecheck" else osv(out)
    except OSError as exc:
        print(f"quality_rust: {type(exc).__name__}: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
