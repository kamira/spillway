"""Rust `spillway_core::store::logs::redact` 與 Python 版的遮罩結果相同(CHG-20261207-06 T1 L2)。不 import spillway。

Python 版沒有日誌檔,唯一對應的行為是遮罩規則(spec 2.4.4;日誌依 10.5.2 適用同一組規則)。以黑箱方式取得 Python 版的結果:
經 `/v1/chat/completions` 送出含大量測試字串的請求(每個字串一則 message),讀回 `usage_payloads.request_json`。
遮罩前的文字依 spec 15.8.4 的寫入形式重建,並先以一個沒有秘密的請求確認重建結果與資料庫逐字相同。
Rust 側以 `cargo test -p spillway-core --test store_logs -- --ignored cross_redact_matches_python` 讀同一個案例檔比對
(環境變數 `SPILLWAY_CROSS_CASES`)。

與 `test_cross_catalog.py` 相同:未設 `SPILLWAY_PARITY_CMD_B` 時 skip,本機閘一律設定;設了卻找不到 cargo 判失敗。
"""
from __future__ import annotations

import json
import os
import random
import shutil
import subprocess
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path

import pytest

from tests.blackbox.db import read_db
from tests.blackbox.harness import Serve, python_cmd
from tests.fakes.api_upstream.server import FakeApiServer
from tests.parity.runner import second_impl_cmd

REPO = Path(__file__).resolve().parents[2]
KEY = "cross-secret-1"
NBSP, FS, BS = chr(0xA0), chr(0x1C), chr(0x5C)
FIXED = [
    "sk-test-0000", "task-1234", "sk-abc", "SK-abcd", "sk-sk-abcd sk-a/b+c=d.e_f", f"{BS}nsk-abcd {BS}xsk-abcd {BS}u0041sk-abcd {BS}u004gsk-abcd",
    "%3Dsk-abcd %GGsk-abcd %3sk-abcd", "Bearer tok", f"bearer{NBSP}tok", "BEARER: tok'x", "Bearer ==", "Bearer", "Bearer ",
    "Bearer [REDACTED]", "Bearer =[REDACTED]", "Bearer [REDACTED]x", f"Bearer{FS}tok", "xbearer tok _bearer tok 中bearer tok -bearer tok",
    "bearer bearer tok", "Bearer sk-abcd", f"a {KEY} {KEY}x", "中sk-abcd", "line\nsk-abcd\ttab",
]
PIECES = ["sk-", "abcd", "Bearer", "bearer", " ", ":", "=", "\n", '"', "'", f"{BS}n", f"{BS}u0041", "%3D", "[REDACTED]", "中", "x", "_", "-",
          NBSP, FS, KEY]


@contextmanager
def _fake_upstream() -> Iterator[FakeApiServer]:
    fake = FakeApiServer().start()
    try:
        yield fake
    finally:
        fake.stop()


def test_rust_redact_matches_python(tmp_path: Path) -> None:
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")
    if not Path(cargo).exists():
        pytest.fail("找不到 cargo:雙實作閘必須能建置 Rust 側(DIR-5 規則 5 (c))")
    rng = random.Random(20261207)
    texts = FIXED + ["x" + "".join(rng.choices(PIECES, k=rng.randint(1, 9))) for _ in range(1000)]
    cases = []
    home = tmp_path / "home"
    with _fake_upstream() as fake, Serve(home, cmd=python_cmd(), control=False, extra_env={"SPILLWAY_TEST_KEY": KEY}) as s:
        body = {"id": "m", "model_name": "m", "kind": "api", "provider": "openai", "model": "gpt-4o-mini",
                "params": {"api_base": f"{fake.base_url}/v1"}, "credential_ref": "env:SPILLWAY_TEST_KEY",
                "capabilities": {"ctx": 1_000_000, "tools": False, "vision": False, "efforts": []}}
        r = s.request("POST", "/api/deployments", json=body)
        assert r.status_code == 201, r.text
        for contents in (["沒有秘密", "第二則"], texts):
            messages = [{"role": "user", "content": c} for c in contents]
            r = s.request("POST", "/v1/chat/completions", json={"model": "m", "messages": messages})
            assert r.status_code == 200, r.text
            with read_db(home / "spillway.db") as conn:
                stored, hit, cut = conn.execute("SELECT request_json, redacted, truncated FROM usage_payloads ORDER BY ledger_id DESC LIMIT 1").fetchone()
            assert not cut, "案例太長,被截斷"
            raw = json.dumps(messages, ensure_ascii=False)
            cases.append({"text": raw, "secrets": [KEY], "want": stored, "hit": bool(hit)})
    assert cases[0]["text"] == cases[0]["want"] and not cases[0]["hit"], "遮罩前文字的重建方式與 spec 15.8.4 不符"
    assert cases[1]["hit"] and cases[1]["want"].count("[REDACTED]") > 200
    path = tmp_path / "cases.json"
    path.write_text(json.dumps(cases), encoding="utf-8")
    env = {**os.environ, "SPILLWAY_CROSS_CASES": str(path), "RUSTUP_AUTO_INSTALL": "0"}
    r = subprocess.run([cargo, "test", "-p", "spillway-core", "--test", "store_logs", "--offline", "--locked", "--",
                        "--ignored", "--exact", "cross_redact_matches_python"],
                       cwd=REPO / "rust", env=env, capture_output=True, text=True, timeout=1200)
    assert r.returncode == 0, r.stdout[-3000:] + r.stderr[-3000:]
    assert "1 passed" in r.stdout, r.stdout[-2000:]
