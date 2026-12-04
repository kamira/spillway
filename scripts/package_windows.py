"""Windows 可攜式 zip(CHG-20261201-02 T14;決策 15)。在 WSL 執行(建置目標定案:WSL 交叉建置 x86_64-pc-windows-gnu)。

    python3 scripts/package_windows.py [--offline] [--target-dir ~/cargo-target/spillway] [--out artifacts/m5-skel/spillway-windows-x64.zip]

步驟:① `cargo build --release --locked [--offline] --target x86_64-pc-windows-gnu -p spillway-desktop -p spillway-rs`;
② `Cargo.lock`、`cargo metadata --locked [--offline] --filter-platform <Windows gnu、Linux>` 與 `rust/supply-chain/lock-audit.toml`
的套件集合依 `gen_licenses.check_sets` 檢查(否則結束碼 2,不產出);
③ 以 mingw 的 strip 去除兩個執行檔副本的符號;④ 產生 `LICENSES/`(`scripts/gen_licenses.py`)與 `README.txt`;
⑤ 打包成 zip(頂層目錄 `spillway/`)。安裝程式與程式碼簽章屬發行 CHG。
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import gen_licenses  # noqa: E402

TARGET = "x86_64-pc-windows-gnu"
EXES = ("spillway-desktop.exe", "spillway-rs.exe")
README = """Spillway 溢流閘(Rust 版,可攜式)
================================

spillway-desktop.exe  桌面程式:主視窗、系統匣與閘道(127.0.0.1:8787)。關閉主視窗會縮到系統匣,
                      從系統匣選單「結束」才會關閉。
spillway-rs.exe       命令列:spillway-rs init(產生存取 token,只印一次)、spillway-rs serve。

資料目錄:%LOCALAPPDATA%\\spillway\\spillway(可用環境變數 SPILLWAY_HOME 改到別處)。
同一資料目錄同時只能有一個桌面程式或 serve。

本版未經程式碼簽章,第一次執行時 Windows SmartScreen 可能顯示「未知的發行者」。
第三方授權見 LICENSES\\THIRD-PARTY.md;Slint 依其免權利金授權 2.0 使用(全文在 LICENSES\\crates\\slint-*)。
"""


def run(cmd: list[str], env: dict[str, str], **kw) -> subprocess.CompletedProcess:
    print("$ " + " ".join(cmd), flush=True)
    return subprocess.run(cmd, env=env, check=True, **kw)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--offline", action="store_true")
    ap.add_argument("--target-dir", default=os.path.expanduser("~/cargo-target/spillway"))
    ap.add_argument("--out", type=Path, default=ROOT / "artifacts" / "m5-skel" / "spillway-windows-x64.zip")
    a = ap.parse_args(argv)
    env = {**os.environ, "CARGO_TARGET_DIR": a.target_dir, "RUSTUP_AUTO_INSTALL": "0",
           "PATH": os.path.expanduser("~/.cargo/bin") + os.pathsep + os.environ.get("PATH", "")}
    net = ["--offline"] if a.offline else []
    rust = ROOT / "rust"
    run(["cargo", "build", "--release", "--locked", *net, "--target", TARGET, "-p", "spillway-desktop", "-p", "spillway-rs"],
        env, cwd=rust)
    metas = [json.loads(run(["cargo", "metadata", "--format-version", "1", "--locked", *net, "--filter-platform", t], env,
                            cwd=rust, capture_output=True, text=True).stdout)
             for t in (TARGET, "x86_64-unknown-linux-gnu")]
    meta = gen_licenses.merge_meta(metas)
    lock = tomllib.loads((rust / "Cargo.lock").read_text(encoding="utf-8"))
    audit = tomllib.loads((rust / "supply-chain" / "lock-audit.toml").read_text(encoding="utf-8"))
    try:
        gen_licenses.check_sets(lock, meta, audit)
    except gen_licenses.SetMismatch as exc:
        print(f"package_windows: {exc};不產出", file=sys.stderr)
        return 2
    rows = gen_licenses.rows(lock, meta)
    release = Path(a.target_dir) / TARGET / "release"
    with tempfile.TemporaryDirectory(prefix="spillway-pkg-") as tmp:
        stage = Path(tmp) / "spillway"
        stage.mkdir()
        for exe in EXES:
            shutil.copyfile(release / exe, stage / exe)
            strip = shutil.which("x86_64-w64-mingw32-strip")
            if strip:
                run([strip, "--strip-all", str(stage / exe)], env)
        copied, missing = gen_licenses.write(stage / "LICENSES", rows)
        (stage / "README.txt").write_text(README.replace("\n", "\r\n"), encoding="utf-8-sig")
        a.out.parent.mkdir(parents=True, exist_ok=True)
        if a.out.exists():
            a.out.unlink()
        with zipfile.ZipFile(a.out, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as z:
            for f in sorted(stage.rglob("*")):
                if f.is_file():
                    z.write(f, f.relative_to(stage.parent).as_posix())
        sizes = {exe: (stage / exe).stat().st_size for exe in EXES}
    digest = hashlib.sha256(a.out.read_bytes()).hexdigest()
    print(f"package_windows: {a.out}({a.out.stat().st_size} bytes,sha256 {digest})")
    print(f"package_windows: 執行檔 {sizes};授權列 {len(rows)};授權檔 {copied};只有授權字串 {len(missing)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
