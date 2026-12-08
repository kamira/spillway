"""Python 版的 MCP 設定輸出與介面目錄,Rust `spillway_core::store::mcp` 產生相同內容(CHG-20261207-03 T3)。不 import spillway。

Python 版經管理 API 建立群組與 route;預期值取自 `GET /api/mcp/config`(5 種工具 × 各群組,逐位元組比對 `content`)與
`GET /api/mcp/catalog`(比對 JSON 值)。Rust 側以 `cargo test -p spillway-core --test store_mcp -- --ignored
cross_matches_python_output` 讀同一個資料庫比對。stdio 的 command 由預期值帶入 Rust(兩個實作的執行檔不同,spec 15.11)。

D-4 不寫資料庫,所以沒有「Rust 寫、Python 讀」的反向測試。與 `test_cross_catalog.py` 相同:未設 `SPILLWAY_PARITY_CMD_B`
時 skip;設了卻找不到 cargo 判失敗(DIR-5 規則 5 (c))。一律使用暫存 `SPILLWAY_HOME`。
"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

from tests.blackbox.harness import Serve, python_cmd
from tests.parity.runner import second_impl_cmd

REPO = Path(__file__).resolve().parents[2]
TOOLS = ["claude-code", "codex", "cursor", "gemini", "stdio"]
# 群組名只禁空白、控制字元與 `/`:中文、BMP 以外字元、引號、反斜線與 HTML 特殊字元都會進入各格式的跳脫
GROUPS = ["coding", "中文群組", "q'\"\\<&>$`", "😀%41~.-_"]


def _cargo() -> str:
    found = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")
    if not Path(found).exists():
        pytest.fail("找不到 cargo:雙實作閘必須能建置 Rust 側(DIR-5 規則 5 (c))")
    return found


def test_rust_mcp_output_matches_python(tmp_path: Path) -> None:
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    cargo = _cargo()
    home = tmp_path / "home"
    configs, catalogs = [], {}
    with Serve(home, cmd=python_cmd(), control=False) as s:
        for g in GROUPS:
            body = {"name": g, "selector": {"all": [], "any": ["a"], "none": []}}
            assert s.request("POST", "/api/groups", json=body).status_code == 201, g
        # 最後一個群組刻意沒有 route;`loose` 不屬於任何群組
        for name, target in [("r-b", {"group": GROUPS[0]}), ("r-a", {"group": GROUPS[0]}), ("審查", {"group": GROUPS[1]}),
                             ("r-q", {"group": GROUPS[2]}), ("loose", {"tags": {"all": ["a"]}})]:
            assert s.request("POST", "/api/routes", json={"name": name, "target": target}).status_code == 201, name
        for g in ["all", *GROUPS]:
            for tool in TOOLS:
                r = s.request("GET", "/api/mcp/config", params={"group": g, "tool": tool})
                assert r.status_code == 200, (g, tool)
                configs.append(r.json())
            r = s.request("GET", "/api/mcp/catalog", params={"group": g})
            assert r.status_code == 200, g
            catalogs[g] = r.json()
    server = json.loads(next(c for c in configs if c["tool"] == "stdio" and c["group"] == "coding")["variants"][0]["content"])
    args = server["mcpServers"]["spillway-coding"]["args"]
    expect = tmp_path / "expect.json"
    expect.write_text(json.dumps({
        "port": int(args[args.index("--port") + 1]),
        "command": server["mcpServers"]["spillway-coding"]["command"],
        "args_prefix": args[:args.index("mcp-stdio")],
        "configs": configs, "catalogs": catalogs}), encoding="utf-8")
    env = {**os.environ, "SPILLWAY_CROSS_DB": str(home / "spillway.db"), "SPILLWAY_CROSS_EXPECT": str(expect),
           "RUSTUP_AUTO_INSTALL": "0"}
    r = subprocess.run([cargo, "test", "-p", "spillway-core", "--test", "store_mcp", "--offline", "--locked", "--",
                        "--ignored", "--exact", "cross_matches_python_output"],
                       cwd=REPO / "rust", env=env, capture_output=True, text=True, timeout=1200)
    assert r.returncode == 0, r.stdout[-3000:] + r.stderr[-3000:]
    assert "1 passed" in r.stdout, r.stdout[-2000:]
