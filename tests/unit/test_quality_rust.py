"""CHG-20261208-02 T5:`scripts/quality_rust.py` 的建置目錄。"""
from __future__ import annotations

import importlib.util
import os
import subprocess
from pathlib import Path
from types import ModuleType

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "quality_rust.py"


@pytest.fixture
def quality() -> ModuleType:
    spec = importlib.util.spec_from_file_location("quality_rust", SCRIPT)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


@pytest.mark.parametrize(("value", "want"), [
    ("/tmp/mine", "/tmp/mine"),
    (None, os.path.expanduser("~/cargo-target/spillway")),
    ("", os.path.expanduser("~/cargo-target/spillway")),
])
def test_typecheck_passes_target_dir_to_cargo(quality: ModuleType, monkeypatch: pytest.MonkeyPatch, tmp_path: Path,
                                              value: str | None, want: str) -> None:
    if value is None:
        monkeypatch.delenv("CARGO_TARGET_DIR", raising=False)
    else:
        monkeypatch.setenv("CARGO_TARGET_DIR", value)
    seen: list[str] = []

    def fake_run(cmd: list[str], *, env: dict[str, str], **_: object) -> subprocess.CompletedProcess[str]:
        seen.append(env["CARGO_TARGET_DIR"])
        return subprocess.CompletedProcess(cmd, 0, '{"reason":"build-finished","success":true}\n', "")

    monkeypatch.setattr(quality.subprocess, "run", fake_run)
    assert quality.typecheck(tmp_path / "report.jsonl") == 0
    assert seen == [want] * len(quality.TARGETS)
