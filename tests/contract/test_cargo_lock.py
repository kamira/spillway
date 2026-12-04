"""Rust 相依稽核契約(CHG-20261201-02 T2、T7;CHG-20261108-01 AM-16)。

只讀檔,不連網、不需要 cargo:`rust/` 底下每個 `Cargo.lock`(主 workspace;PoC 期間另有 `rust/poc/*`,T15 已刪除)都要有同層的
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


# 主 workspace 允許的直接相依(CHG-20261201-02「### 相依清單與稽核」、決策 1 定案;hyper 依 AM-16 列入但未必使用)
ALLOWED_DIRECT = frozenset({
    "tokio", "axum", "hyper", "serde", "serde_json", "rusqlite", "clap", "tracing", "tracing-subscriber",
    "sha2", "getrandom", "base64", "time", "libc", "windows-sys", "slint", "slint-build",
    "i-slint-backend-testing", "embed-resource",
})
# 只允許出現在特定平台區段的相依
PLATFORM_ONLY = {"libc": "cfg(unix)", "windows-sys": "cfg(windows)", "embed-resource": "cfg(windows)"}
DEP_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def _crate_manifests() -> list[Path]:
    return sorted((RUST / "crates").glob("*/Cargo.toml")) if (RUST / "crates").is_dir() else []


def _direct_deps(manifest: dict) -> list[tuple[str, str | None]]:
    """(相依名稱, 平台條件或 None);排除 path 相依(workspace 成員)。"""
    out = []
    for table in DEP_TABLES:
        for name, spec in manifest.get(table, {}).items():
            out.append((name, None, spec))
    for cond, sections in manifest.get("target", {}).items():
        for table in DEP_TABLES:
            for name, spec in sections.get(table, {}).items():
                out.append((name, cond, spec))
    return [(n, c) for n, c, spec in out if not (isinstance(spec, dict) and "path" in spec)]


@pytest.mark.skipif(not (RUST / "Cargo.toml").is_file(), reason="主 workspace 尚未建立")
def test_main_workspace_direct_dependencies_are_allowed() -> None:
    ws = tomllib.loads((RUST / "Cargo.toml").read_text(encoding="utf-8"))
    ws_deps = {n for n, spec in ws["workspace"]["dependencies"].items() if not (isinstance(spec, dict) and "path" in spec)}
    assert ws_deps <= ALLOWED_DIRECT, f"workspace 有未核准的相依:{sorted(ws_deps - ALLOWED_DIRECT)}"
    members = {tomllib.loads(m.read_text(encoding="utf-8"))["package"]["name"] for m in _crate_manifests()}
    for m in _crate_manifests():
        crate = tomllib.loads(m.read_text(encoding="utf-8"))
        for name, cond in _direct_deps(crate):
            if name in members:
                continue
            assert name in ALLOWED_DIRECT, f"{m.parent.name} 有未核准的直接相依 {name}"
            if name in PLATFORM_ONLY:
                assert cond == PLATFORM_ONLY[name], f"{m.parent.name}:{name} 只能放在 [target.'{PLATFORM_ONLY[name]}']"


@pytest.mark.skipif(not (RUST / "Cargo.toml").is_file(), reason="主 workspace 尚未建立")
def test_main_workspace_slint_without_skia() -> None:
    slint = tomllib.loads((RUST / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["dependencies"]["slint"]
    assert slint.get("default-features") is False, "slint 必須關閉預設功能(預設會引入 Skia)"
    assert not [f for f in slint.get("features", []) if "skia" in f], "slint 不得開啟 Skia 算繪"


def test_direct_dependency_check_rejects_unlisted_and_misplaced() -> None:
    """檢查本身會擋下未核准與放錯平台的相依(不依賴實際檔案)。"""
    deps = _direct_deps({"dependencies": {"reqwest": "1", "spillway-core": {"path": "x"}},
                         "target": {"cfg(windows)": {"dependencies": {"libc": "1"}}}})
    assert ("reqwest", None) in deps and ("spillway-core", None) not in deps
    assert "reqwest" not in ALLOWED_DIRECT
    assert ("libc", "cfg(windows)") in deps and PLATFORM_ONLY["libc"] != "cfg(windows)"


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
