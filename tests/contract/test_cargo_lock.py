"""Rust 相依稽核契約(CHG-20261201-02 T2、T7;CHG-20261108-01 AM-16)。

只讀檔,不連網、不需要 cargo:`rust/` 底下每個 `Cargo.lock`(主 workspace 與 `rust/poc/*`)都要有同層的
`supply-chain/lock-audit.toml`(由 `scripts/gen_lock_audit.py` 產生),且
- lock 內每個 registry 套件在稽核檔恰有一列,checksum 相同;稽核檔沒有多出的列;
- 每個套件的 `source` 是 crates.io 且有 checksum;
- 稽核時(`audited_at`)每個套件都已上架滿 7 天,且沒有 yanked;
- lock 內沒有 webview 相關套件(DIR-6 規則 1);
- repo 內沒有 `.cargo/config(.toml)` 做 source replacement。
"""
from __future__ import annotations

import datetime as dt
import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
RUST = ROOT / "rust"
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
COOLDOWN = dt.timedelta(days=7)
WEBVIEW = frozenset({
    "wry", "webview2-com", "webview2-com-sys", "webview2-com-macros",
    "tauri", "tauri-runtime", "tauri-runtime-wry", "webkit2gtk", "webkit2gtk-sys",
    "javascriptcore-rs", "javascriptcore-rs-sys", "cef", "cef-dll-sys",
})


def _locks() -> list[Path]:
    if not RUST.is_dir():
        return []
    found = [RUST / "Cargo.lock"] if (RUST / "Cargo.lock").is_file() else []
    found += sorted((RUST / "poc").glob("*/Cargo.lock")) if (RUST / "poc").is_dir() else []
    return found


LOCKS = _locks()
IDS = [str(p.relative_to(ROOT)).replace("\\", "/") for p in LOCKS]


def _time(s: str) -> dt.datetime:
    return dt.datetime.fromisoformat(s.replace("Z", "+00:00"))


def _load(lock_path: Path) -> tuple[list[dict], dict]:
    lock = tomllib.loads(lock_path.read_text(encoding="utf-8"))
    audit_path = lock_path.parent / "supply-chain" / "lock-audit.toml"
    assert audit_path.is_file(), f"缺稽核檔 {audit_path.relative_to(ROOT)}"
    return lock["package"], tomllib.loads(audit_path.read_text(encoding="utf-8"))


@pytest.mark.parametrize("lock_path", LOCKS, ids=IDS)
def test_every_registry_package_is_audited_with_same_checksum(lock_path: Path) -> None:
    packages, audit = _load(lock_path)
    rows = {(r["name"], r["version"]): r for r in audit["package"]}
    assert len(rows) == len(audit["package"]), "稽核檔有重複列"
    registry = {(p["name"], p["version"]): p for p in packages if "source" in p}
    missing = sorted(set(registry) - set(rows))
    extra = sorted(set(rows) - set(registry))
    assert not missing, f"lock 有、稽核檔沒有:{missing[:10]}"
    assert not extra, f"稽核檔有、lock 沒有:{extra[:10]}"
    mismatch = sorted(k for k, p in registry.items() if p.get("checksum") != rows[k]["checksum"])
    assert not mismatch, f"checksum 不符:{mismatch[:10]}"


@pytest.mark.parametrize("lock_path", LOCKS, ids=IDS)
def test_sources_are_crates_io_with_checksum(lock_path: Path) -> None:
    packages, _ = _load(lock_path)
    bad = [(p["name"], p["version"], p["source"]) for p in packages
           if "source" in p and (p["source"] != CRATES_IO or not p.get("checksum"))]
    assert not bad, f"非 crates.io 或缺 checksum:{bad[:10]}"


@pytest.mark.parametrize("lock_path", LOCKS, ids=IDS)
def test_published_at_least_seven_days_before_audit_and_not_yanked(lock_path: Path) -> None:
    _, audit = _load(lock_path)
    audited_at = _time(audit["audited_at"])
    young = [(r["name"], r["version"], r["published_at"]) for r in audit["package"]
             if not r["published_at"] or audited_at - _time(r["published_at"]) < COOLDOWN]
    yanked = [(r["name"], r["version"]) for r in audit["package"] if r["yanked"]]
    assert not young, f"上架未滿 7 天:{young[:10]}"
    assert not yanked, f"yanked:{yanked[:10]}"


@pytest.mark.parametrize("lock_path", LOCKS, ids=IDS)
def test_no_webview_packages(lock_path: Path) -> None:
    packages, _ = _load(lock_path)
    hit = sorted({p["name"] for p in packages} & WEBVIEW)
    assert not hit, f"lock 含 webview 套件:{hit}"


# 建置時會從網路下載未經稽核二進位的 crate:不得出現在目標平台實際會編譯的集合(CHG-20261201-02 T2 發現)
BUILD_TIME_DOWNLOAD = frozenset({"skia-bindings"})


@pytest.mark.parametrize("lock_path", LOCKS, ids=IDS)
def test_no_build_time_binary_download_in_compiled_set(lock_path: Path) -> None:
    _, audit = _load(lock_path)
    if not audit.get("exact_targets"):
        pytest.skip("稽核檔尚無確切編譯集合(擁有者 fetch 前)")
    hit = sorted(r["name"] for r in audit["package"] if "build_script" in r and r["name"] in BUILD_TIME_DOWNLOAD)
    assert not hit, f"目標平台會編譯建置時下載二進位的 crate:{hit}"


def test_no_cargo_source_replacement() -> None:
    configs = [p for p in ROOT.rglob("config*") if p.parent.name == ".cargo"
               and p.name in ("config", "config.toml") and ".venv" not in p.parts and "target" not in p.parts]
    offenders = []
    for p in configs:
        data = tomllib.loads(p.read_text(encoding="utf-8"))
        if "source" in data or "registries" in data or "patch" in data:
            offenders.append(str(p.relative_to(ROOT)))
    assert not offenders, f".cargo 設定含 source、registries 或 patch:{offenders}"


def test_cooldown_and_webview_checks_reject_bad_rows() -> None:
    """檢查本身會擋下壞資料(不依賴實際 lock)。"""
    audited_at = _time("2026-12-01T00:00:00Z")
    assert audited_at - _time("2026-11-25T00:00:00Z") < COOLDOWN
    assert not audited_at - _time("2026-11-24T00:00:00Z") < COOLDOWN
    assert {"wry", "serde"} & WEBVIEW == {"wry"}
