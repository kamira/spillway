"""產生 Cargo.lock 的相依稽核檔(CHG-20261201-02 T2;CHG-20261108-01 AM-16)。

只讀 crates.io 的 sparse index 中繼資料(https://index.crates.io/),不下載 crate、不執行任何建置。
輸出寫到 lock 同層的 `supply-chain/lock-audit.toml`,由 `tests/contract/test_cargo_lock.py` 讀取檢查。

用法:
    python scripts/gen_lock_audit.py <Cargo.lock 路徑> [...]
    python scripts/gen_lock_audit.py --meta <cargo metadata JSON> --tree <cargo tree 輸出> <Cargo.lock 路徑>

`--meta`:擁有者執行 `cargo fetch --locked` 後(fetch 不執行 build script),agent 以
`cargo metadata --offline --locked --format-version 1` 取得確切的 build script 與 proc-macro
目標,寫入稽核檔的 `build_script`、`proc_macro` 欄;`--tree` 為
`cargo tree --offline --target <triple> -e all --prefix none --format "{p}"` 的輸出,界定該平台實際會編譯的
套件(cargo metadata 的 resolve 不依目標平台區分功能,會多列;以 cargo tree 為準);未提供時只寫中繼資料推得的
`build_script_hint`、`proc_macro_hint`(推定,不保證完整)。
"""

from __future__ import annotations

import argparse
import concurrent.futures
import datetime as dt
import json
import pathlib
import sys
import tomllib
import urllib.request

CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
INDEX = "https://index.crates.io/"
USER_AGENT = "spillway-lock-audit/0.1 (governance tooling)"
COOLDOWN = dt.timedelta(days=7)


def index_path(name: str) -> str:
    n = name.lower()
    if len(n) <= 2:
        return f"{len(n)}/{n}"
    if len(n) == 3:
        return f"3/{n[0]}/{n}"
    return f"{n[:2]}/{n[2:4]}/{n}"


def fetch_index(name: str) -> list[dict]:
    req = urllib.request.Request(INDEX + index_path(name), headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=60) as resp:
        body = resp.read().decode("utf-8")
    return [json.loads(line) for line in body.splitlines() if line.strip()]


def toml_str(value: str) -> str:
    return json.dumps(value, ensure_ascii=False)


def tree_set(tree_path: pathlib.Path) -> set[tuple[str, str]]:
    out = set()
    for line in tree_path.read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[1].startswith("v"):
            out.add((parts[0], parts[1][1:]))
    return out


def exact_targets(meta_path: pathlib.Path | None, tree_paths: list[pathlib.Path]) -> dict[tuple[str, str], tuple[bool, bool]]:
    if meta_path is None:
        return {}
    if not tree_paths:
        raise SystemExit("--meta 必須搭配 --tree(界定實際會編譯的套件)")
    meta = json.loads(meta_path.read_text(encoding="utf-8"))
    built = set().union(*(tree_set(t) for t in tree_paths))
    out: dict[tuple[str, str], tuple[bool, bool]] = {}
    for pkg in meta["packages"]:
        if (pkg["name"], pkg["version"]) not in built:
            continue
        kinds = {k for t in pkg["targets"] for k in t["kind"]}
        out[(pkg["name"], pkg["version"])] = ("custom-build" in kinds, "proc-macro" in kinds)
    return out


def audit(lock_path: pathlib.Path, meta_path: pathlib.Path | None, tree_paths: list[pathlib.Path], targets: list[str]) -> int:
    lock = tomllib.loads(lock_path.read_text(encoding="utf-8"))
    pkgs = [p for p in lock["package"] if "source" in p]
    names = sorted({p["name"] for p in pkgs})
    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        index = dict(zip(names, pool.map(fetch_index, names)))
    exact = exact_targets(meta_path, tree_paths)
    now = dt.datetime.now(dt.timezone.utc).replace(microsecond=0)
    problems: list[str] = []
    rows: list[str] = []
    for p in sorted(pkgs, key=lambda p: (p["name"], p["version"])):
        name, vers = p["name"], p["version"]
        if p["source"] != CRATES_IO:
            problems.append(f"{name} {vers}: source 不是 crates.io:{p['source']}")
        entry = next((e for e in index[name] if e["vers"] == vers), None)
        if entry is None:
            problems.append(f"{name} {vers}: index 查無此版本")
            continue
        if entry["cksum"] != p.get("checksum"):
            problems.append(f"{name} {vers}: checksum 與 index 不符")
        pubtime = entry.get("pubtime")
        if not pubtime:
            problems.append(f"{name} {vers}: index 沒有 pubtime")
            pubtime = ""
        elif now - dt.datetime.fromisoformat(pubtime.replace("Z", "+00:00")) < COOLDOWN:
            problems.append(f"{name} {vers}: 上架 {pubtime} 未滿 7 天")
        if entry["yanked"]:
            problems.append(f"{name} {vers}: 已 yanked")
        dep_names = {d.get("package", d["name"]) for d in entry["deps"] if d["kind"] == "normal"}
        build_hint = []
        if entry.get("links"):
            build_hint.append(f"links={entry['links']}")
        if any(d["kind"] == "build" for d in entry["deps"]):
            build_hint.append("build-dependencies")
        proc_hint = "proc-macro2" in dep_names and bool({"syn", "quote"} & dep_names)
        row = [
            "[[package]]",
            f"name = {toml_str(name)}",
            f"version = {toml_str(vers)}",
            f"checksum = {toml_str(entry['cksum'])}",
            f"published_at = {toml_str(pubtime)}",
            f"yanked = {'true' if entry['yanked'] else 'false'}",
        ]
        if entry.get("rust_version"):
            row.append(f"rust_version = {toml_str(entry['rust_version'])}")
        if (name, vers) in exact:
            bs, pm = exact[(name, vers)]
            row.append(f"build_script = {'true' if bs else 'false'}")
            row.append(f"proc_macro = {'true' if pm else 'false'}")
        else:
            row.append(f"build_script_hint = {toml_str(', '.join(build_hint))}")
            row.append(f"proc_macro_hint = {'true' if proc_hint else 'false'}")
        rows.append("\n".join(row))
    out_dir = lock_path.parent / "supply-chain"
    out_dir.mkdir(exist_ok=True)
    header = [
        "# 相依稽核檔(CHG-20261201-02 T2;CHG-20261108-01 AM-16)。由 scripts/gen_lock_audit.py 產生,勿手改。",
        "# 來源:crates.io sparse index 中繼資料;未下載 crate、未執行建置。",
        "# build_script_hint / proc_macro_hint 為推定;擁有者 cargo fetch 後以 --meta 重產,改為確切的 build_script / proc_macro。",
        "# exact_targets = true 時,確切欄只涵蓋 cargo tree 列出、該目標平台實際會編譯的套件;其他套件仍是推定欄。",
        f"audited_at = {toml_str(now.isoformat().replace('+00:00', 'Z'))}",
        f"lock = {toml_str(lock_path.name)}",
        f"exact_targets = {'true' if exact else 'false'}",
        *([f"exact_target = {toml_str(', '.join(targets))}"] if exact and targets else []),
        "",
    ]
    (out_dir / "lock-audit.toml").write_text("\n".join(header) + "\n\n".join(rows) + "\n", encoding="utf-8", newline="\n")
    n_bs = sum(1 for r in rows if 'build_script = true' in r or ('build_script_hint = ""' not in r and 'build_script_hint' in r))
    n_pm = sum(1 for r in rows if 'proc_macro = true' in r or 'proc_macro_hint = true' in r)
    print(f"{lock_path}: {len(rows)} 個 registry 套件;build script {n_bs};proc-macro {n_pm};問題 {len(problems)}")
    for line in problems:
        print("  - " + line)
    return 1 if problems else 0


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--meta", type=pathlib.Path)
    ap.add_argument("--tree", type=pathlib.Path, action="append", default=[], help="可重複;多個目標平台時取聯集")
    ap.add_argument("--target", action="append", default=[], help="可重複;確切編譯集合對應的目標平台(寫入稽核檔 exact_target)")
    ap.add_argument("locks", nargs="+", type=pathlib.Path)
    args = ap.parse_args(argv)
    if args.meta and len(args.locks) != 1:
        ap.error("--meta 只能搭配一個 lock")
    return max(audit(p, args.meta, args.tree, args.target) for p in args.locks)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
