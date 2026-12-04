"""`scripts/gen_licenses.py`(CHG-20261201-02 T14 L1、L2):授權清單一套件一列;Cargo.lock、cargo metadata 與稽核檔的
套件集合不符時不產出。"""
from __future__ import annotations

import importlib.util
import json
import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("gen_licenses", ROOT / "scripts" / "gen_licenses.py")
gl = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(gl)

REG = gl.CRATES_IO
LOCK = f"""
[[package]]
name = "serde"
version = "1.0.229"
source = "{REG}"
[[package]]
name = "slint"
version = "1.19.0"
source = "{REG}"
[[package]]
name = "nolic"
version = "0.1.0"
source = "{REG}"
[[package]]
name = "ios-only"
version = "0.2.2"
source = "{REG}"
[[package]]
name = "spillway-core"
version = "0.0.0"
"""
AUDIT = """
audited_at = "2026-12-01T00:00:00Z"
exact_targets = true
[[package]]
name = "serde"
version = "1.0.229"
build_script = true
proc_macro = false
[[package]]
name = "slint"
version = "1.19.0"
build_script = false
proc_macro = false
[[package]]
name = "nolic"
version = "0.1.0"
build_script_hint = ""
proc_macro_hint = false
[[package]]
name = "ios-only"
version = "0.2.2"
build_script_hint = ""
proc_macro_hint = false
"""


def _meta(tmp_path: Path) -> list[dict]:
    """兩份(兩個目標平台)metadata;ios-only 不在其中(離線取不到)。"""
    def pkg(name: str, version: str, **kw) -> dict:
        d = tmp_path / f"{name}-{version}"
        d.mkdir(exist_ok=True)
        return {"name": name, "version": version, "source": REG, "manifest_path": str(d / "Cargo.toml"), **kw}

    serde = pkg("serde", "1.0.229", license="MIT OR Apache-2.0")
    (tmp_path / "serde-1.0.229" / "LICENSE-MIT").write_text("MIT text", encoding="utf-8")
    (tmp_path / "serde-1.0.229" / "LICENSE-APACHE").write_text("Apache text", encoding="utf-8")
    slint = pkg("slint", "1.19.0", license="GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0")
    (tmp_path / "slint-1.19.0" / "LICENSES").mkdir()
    (tmp_path / "slint-1.19.0" / "LICENSES" / "LicenseRef-Slint-Royalty-free-2.0.md").write_text("Royalty-free 2.0 text", encoding="utf-8")
    nolic = pkg("nolic", "0.1.0", license=None)
    member = {"name": "spillway-core", "version": "0.0.0", "source": None, "manifest_path": "/x/Cargo.toml"}
    return [{"packages": [serde, slint, member]}, {"packages": [serde, nolic, member]}]


def test_rows_one_per_lock_package_with_license_string(tmp_path):
    lock = tomllib.loads(LOCK)
    meta = gl.merge_meta(_meta(tmp_path))
    rs = gl.rows(lock, meta)
    assert [(r.name, r.version, r.license) for r in rs] == [
        ("ios-only", "0.2.2", gl.OTHER_PLATFORM),
        ("nolic", "0.1.0", "未聲明"),
        ("serde", "1.0.229", "MIT OR Apache-2.0"),
        ("slint", "1.19.0", "GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0"),
    ]
    table = gl.render_table(rs)
    assert "| serde | 1.0.229 | MIT OR Apache-2.0 |" in table
    assert "spillway-core" not in table, "workspace 成員不列"


def test_set_checks(tmp_path):
    lock, audit = tomllib.loads(LOCK), tomllib.loads(AUDIT)
    meta = gl.merge_meta(_meta(tmp_path))
    gl.check_sets(lock, meta, audit)
    rogue = dict(meta)
    rogue[("rogue", "9.9.9")] = {"name": "rogue"}
    with pytest.raises(gl.SetMismatch, match="rogue"):
        gl.check_sets(lock, rogue, audit)
    with pytest.raises(gl.SetMismatch, match="slint"):
        gl.check_sets(lock, {k: v for k, v in meta.items() if k[0] != "slint"}, audit)   # 確切編譯集合內卻取不到授權
    lock2 = tomllib.loads(LOCK + f'[[package]]\nname = "extra"\nversion = "1.0.0"\nsource = "{REG}"\n')
    with pytest.raises(gl.SetMismatch, match="extra"):
        gl.check_sets(lock2, meta, audit)


def test_write_copies_license_files_and_reports_missing(tmp_path):
    out = tmp_path / "LICENSES"
    copied, missing = gl.write(out, gl.rows(tomllib.loads(LOCK), gl.merge_meta(_meta(tmp_path))))
    assert copied == 3 and missing == ["nolic-0.1.0"]
    # REUSE 慣例的 LICENSES/ 子目錄(Slint 的授權全文)
    assert (out / "crates" / "slint-1.19.0" / "LICENSES" / "LicenseRef-Slint-Royalty-free-2.0.md").read_text(encoding="utf-8")         == "Royalty-free 2.0 text"
    assert sorted(p.name for p in (out / "crates" / "serde-1.0.229").iterdir()) == ["LICENSE-APACHE", "LICENSE-MIT"]
    assert not (out / "crates" / "ios-only-0.2.2").exists()


def test_cli_refuses_mismatch_without_output(tmp_path):
    metas = _meta(tmp_path)
    metas[0]["packages"].append({"name": "rogue", "version": "9.9.9", "source": REG, "manifest_path": str(tmp_path / "C.toml")})
    paths = []
    for i, m in enumerate(metas):
        p = tmp_path / f"meta{i}.json"
        p.write_text(json.dumps(m), encoding="utf-8")
        paths += ["--meta", str(p)]
    (tmp_path / "Cargo.lock").write_text(LOCK, encoding="utf-8")
    (tmp_path / "audit.toml").write_text(AUDIT, encoding="utf-8")
    out = tmp_path / "LICENSES"
    rc = gl.main(["--lock", str(tmp_path / "Cargo.lock"), *paths, "--audit", str(tmp_path / "audit.toml"), "--out", str(out)])
    assert rc == 2 and not out.exists()
