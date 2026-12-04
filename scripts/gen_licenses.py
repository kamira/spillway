"""產生可攜式 zip 的 `LICENSES/`(CHG-20261201-02 T14;決策 15)。只用標準庫,不連網。

    python scripts/gen_licenses.py --lock rust/Cargo.lock --audit rust/supply-chain/lock-audit.toml \
        --meta <metadata(Windows gnu)> --meta <metadata(Linux)> --out <目錄>

- 套件集合(T14 L2;不符時結束碼 2,不產出):`Cargo.lock` 的 crates.io 套件與稽核檔(`lock-audit.toml`)的 `[[package]]`
  完全相同;`cargo metadata --offline --locked --filter-platform <目標>`(可多個,取聯集)的套件都在稽核檔內;稽核檔標為
  該目標確切編譯的套件(有 `build_script`/`proc_macro` 欄)都在 metadata 中(授權字串取得到)。不加 `--filter-platform`
  的 metadata 需要下載只用於其他平台(iOS、macOS 等)的 crate,離線取不到。
- `THIRD-PARTY.md`:`Cargo.lock` 每個套件一列(名稱、版本、授權字串;授權取 `Cargo.toml` 的 `license`,只有 `license-file`
  時寫「見授權檔」,兩者皆無寫「未聲明」;只用於其他平台、未下載者寫「其他平台專用,不在本 zip 的執行檔內」)。
- `crates/<名稱>-<版本>/`:複製該 crate 原始碼目錄頂層的 `LICENSE*`、`COPYING*`、`NOTICE*`、`UNLICENSE`、
  `license-file` 指定的檔案,以及 REUSE 慣例的 `LICENSES/` 子目錄(Slint 的授權全文,含免權利金授權 2.0,在這裡)。
"""
from __future__ import annotations

import argparse
import json
import shutil
import sys
import tomllib
from collections.abc import Iterable, Mapping
from pathlib import Path
from typing import Any, NamedTuple

CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
LICENSE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")


class Row(NamedTuple):
    name: str
    version: str
    license: str
    manifest_dir: str
    license_file: str | None


class SetMismatch(ValueError):
    """cargo metadata 與稽核檔的套件集合不同。"""


OTHER_PLATFORM = "其他平台專用,不在本 zip 的執行檔內"


def registry_packages(meta: Mapping[str, Any]) -> list[dict[str, Any]]:
    return [p for p in meta["packages"] if p.get("source") == CRATES_IO]


def merge_meta(metas: Iterable[Mapping[str, Any]]) -> dict[tuple[str, str], dict[str, Any]]:
    """多份(各目標平台)metadata 的 crates.io 套件聯集。"""
    out: dict[tuple[str, str], dict[str, Any]] = {}
    for m in metas:
        for p in registry_packages(m):
            out.setdefault((p["name"], p["version"]), p)
    return out


def lock_set(lock: Mapping[str, Any]) -> set[tuple[str, str]]:
    return {(p["name"], p["version"]) for p in lock.get("package", []) if p.get("source") == CRATES_IO}


def audit_set(audit: Mapping[str, Any]) -> set[tuple[str, str]]:
    return {(p["name"], p["version"]) for p in audit.get("package", [])}


def compiled_set(audit: Mapping[str, Any]) -> set[tuple[str, str]]:
    """稽核檔中確切編譯集合內的套件(gen_lock_audit 只為它們寫 `build_script`/`proc_macro` 欄)。"""
    return {(p["name"], p["version"]) for p in audit.get("package", []) if "build_script" in p}


def check_sets(lock: Mapping[str, Any], meta: Mapping[tuple[str, str], Any], audit: Mapping[str, Any]) -> None:
    lk, au = lock_set(lock), audit_set(audit)
    if lk != au:
        raise SetMismatch(f"Cargo.lock 與稽核檔的套件集合不同:只在 lock {sorted(lk - au)[:10]};只在稽核檔 {sorted(au - lk)[:10]}")
    extra = sorted(set(meta) - au)
    if extra:
        raise SetMismatch(f"cargo metadata 有稽核檔沒有的套件:{extra[:10]}")
    missing = sorted(compiled_set(audit) - set(meta))
    if missing:
        raise SetMismatch(f"稽核檔標為確切編譯的套件不在 cargo metadata 中(取不到授權):{missing[:10]}")


def rows(lock: Mapping[str, Any], meta: Mapping[tuple[str, str], Any]) -> list[Row]:
    out = []
    for key in lock_set(lock):
        p = meta.get(key)
        if p is None:
            out.append(Row(key[0], key[1], OTHER_PLATFORM, "", None))
            continue
        lic = p.get("license") or ("見授權檔" if p.get("license_file") else "未聲明")
        out.append(Row(p["name"], p["version"], lic, str(Path(p["manifest_path"]).parent), p.get("license_file")))
    return sorted(out, key=lambda r: (r.name.lower(), r.version))


def render_table(rs: Iterable[Row]) -> str:
    lines = ["# 第三方套件授權", "",
             "Spillway 的 Rust 版以下列 crates.io 套件建置(`rust/Cargo.lock` 的全部套件;部分只用於 Linux 或建置期)。",
             "各套件的授權檔在 `crates/<名稱>-<版本>/`。", "",
             "| 套件 | 版本 | 授權 |", "|------|------|------|"]
    lines += [f"| {r.name} | {r.version} | {r.license.replace('|', '/')} |" for r in rs]
    return "\n".join(lines) + "\n"


def license_files(r: Row) -> list[tuple[Path, str]]:
    """(來源檔, 在 `crates/<名稱>-<版本>/` 下的相對路徑)。"""
    if not r.manifest_dir:
        return []
    d = Path(r.manifest_dir)
    if not d.is_dir():
        return []
    found = [(f, f.name) for f in sorted(d.iterdir()) if f.is_file() and f.name.upper().startswith(LICENSE_PREFIXES)]
    for sub in sorted(x for x in d.iterdir() if x.is_dir() and x.name.upper() == "LICENSES"):
        found += [(f, f"{sub.name}/{f.name}") for f in sorted(sub.iterdir()) if f.is_file()]
    if r.license_file:
        extra = d / r.license_file
        if extra.is_file() and all(src != extra for src, _ in found):
            found.append((extra, extra.name))
    return found


def write(out: Path, rs: list[Row]) -> tuple[int, list[str]]:
    """回傳(複製的授權檔數, 有原始碼但沒有授權檔的套件)。其他平台專用、未下載的套件只列在表中。"""
    out.mkdir(parents=True, exist_ok=True)
    (out / "THIRD-PARTY.md").write_text(render_table(rs), encoding="utf-8", newline="\n")
    copied, missing = 0, []
    for r in rs:
        if r.license == OTHER_PLATFORM:
            continue
        files = license_files(r)
        if not files:
            missing.append(f"{r.name}-{r.version}")
            continue
        dest = out / "crates" / f"{r.name}-{r.version}"
        for src, rel in files:
            (dest / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dest / rel)
            copied += 1
    return copied, missing


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--lock", required=True, type=Path)
    ap.add_argument("--meta", required=True, type=Path, action="append", help="可重複:各目標平台的 metadata")
    ap.add_argument("--audit", required=True, type=Path)
    ap.add_argument("--out", required=True, type=Path)
    a = ap.parse_args(argv)
    lock = tomllib.loads(a.lock.read_text(encoding="utf-8"))
    meta = merge_meta(json.loads(m.read_text(encoding="utf-8")) for m in a.meta)
    audit = tomllib.loads(a.audit.read_text(encoding="utf-8"))
    try:
        check_sets(lock, meta, audit)
    except SetMismatch as exc:
        print(f"gen_licenses: {exc}", file=sys.stderr)
        return 2
    rs = rows(lock, meta)
    copied, missing = write(a.out, rs)
    print(f"gen_licenses: {len(rs)} 個套件;授權檔 {copied} 個;只有授權字串、沒有授權檔 {len(missing)} 個")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
