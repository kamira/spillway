"""設定頁的資料存取:Python 版與 Rust `spillway_core::store::settings` 對同一個資料庫、同一份設定檔的解讀一致
(CHG-20261207-05 T1–T3 L2)。不 import spillway。

桌面程式不經 HTTP,黑箱閘蓋不到;以 `cargo test -p spillway-core --test store_settings -- --ignored cross_*` 驅動 Rust 側。
與 `test_cross_catalog.py` 相同:未設 `SPILLWAY_PARITY_CMD_B` 時 skip,設了卻找不到 cargo 判失敗。一律使用暫存 `SPILLWAY_HOME`。
存取 token 的明文不寫檔、不進命令列:Rust 測試重新產生後,自己以它呼叫執行中的 Python 版。
"""
from __future__ import annotations

import json
import os
import random
import re
import shutil
import sqlite3
import struct
import subprocess
from pathlib import Path

import httpx
import pytest

from tests.blackbox.harness import Serve, python_cmd
from tests.parity.runner import second_impl_cmd

REPO = Path(__file__).resolve().parents[2]

pytestmark = pytest.mark.skipif(second_impl_cmd() is None, reason="未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")


def _cargo() -> str:
    found = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")
    if not Path(found).exists():
        pytest.fail("找不到 cargo:雙實作閘必須能建置 Rust 側(DIR-5 規則 5 (c))")
    return found


def run_rust(test: str, **env: object) -> None:
    """執行一個 `cross_*` 測試;環境變數名為 `SPILLWAY_CROSS_<大寫鍵>`。"""
    full = {**os.environ, "RUSTUP_AUTO_INSTALL": "0", **{f"SPILLWAY_CROSS_{k.upper()}": str(v) for k, v in env.items()}}
    r = subprocess.run([_cargo(), "test", "-p", "spillway-core", "--test", "store_settings", "--offline", "--locked", "--",
                        "--ignored", "--exact", test],
                       cwd=REPO / "rust", env=full, capture_output=True, text=True, timeout=1200)
    assert r.returncode == 0, r.stdout[-3000:] + r.stderr[-3000:]
    assert "1 passed" in r.stdout, r.stdout[-2000:]


def _get_context(s: Serve) -> str:
    c = s.request("GET", "/api/settings/context").json()
    return f"{int(c['record_context_default'])}\t{c['context_retention_days']}\t{c['context_max_bytes']}"


def test_context_settings_agree_in_both_directions(tmp_path: Path) -> None:
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s:
        # 缺鍵:兩邊的預設值相同
        run_rust("cross_context_read_then_write", db=s.db_path, expect=_get_context(s), write="0\t0\t1024")
        assert _get_context(s) == "0\t0\t1024"
        body = {"record_context_default": True, "context_retention_days": 36500, "context_max_bytes": 65536}
        assert s.request("PUT", "/api/settings/context", json=body).status_code == 200
        run_rust("cross_context_read_then_write", db=s.db_path, expect="1\t36500\t65536", write="1\t14\t262144")
        assert _get_context(s) == "1\t14\t262144"


def test_python_accepts_the_token_rotated_by_rust(tmp_path: Path) -> None:
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s:
        old = s.auth_headers()
        run_rust("cross_rotated_token_is_accepted_by_python", db=s.db_path, port=s.port)
        assert s.request("POST", "/mcp/all", headers=old, json={}).status_code == 401, "舊 token 應立即失效"


# 需要引號、跳脫、複合鍵(`? `)或特殊浮點數格式的值;放進 `params` 後由兩邊各自匯出。
TRICKY_STRINGS = [
    "", " ", "a ", " a", "true", "Yes", "on", "OFF", "y", "n", "null", "Null", "~", "=", "<<", "!x", "&x", "*x", "%x", "@x", "`x`",
    "0", "-1", "+1", "007", "0b101", "0x1F", "1_000", "1:30", "1:99", "190:20:30.15", "1.", "1.5", ".5", "1e5", "1.0e+5", "1.0e5", ".inf",
    "-.INF", ".nan", "-", "- a", "-a", "?", "? a", "?a", ":", ": a", ":a", "a:", "a: b", "a:b", "#", "a#b", "a #b", "---", "--- x", "...", "....",
    "2026-12-07", "2026-1-7", "2026-12-07 01:02:03", "2026-12-07T01:02:03.5+08:00", "[a]", "{a}", "a,b", "a]", "|", ">", "'", "''", '"', "it's", "\\", "C:\\x y",
    "a\nb", "a\n\nb", "\na", "a\n", "a \nb", "a\n b", "it's\nok", "a\tb", "\t", "a\r\nb", "\x00", "\x07\x1b\x7f", "\x85", "a\u2028b", "\u2029", "\xa0", "\ufeffa",
    "\U0010ffff", "\U0001f600", "中文", "中文:全形", "é\nü", "\ufffe", "\ue000", "長" * 200, "word " * 60 + "end",
]
TRICKY_NUMBERS = [0, -1, 2**63, -(2**70), 0.0, -0.0, 1.0, 0.1, 1 / 3, 1e-4, 1e-5, 1.5e-7, 123456789.125, 1e15, 1e16, 1.7976931348623157e308, 5e-324, 2.0**60]


def _export_both(s: Serve, tmp_path: Path) -> tuple[bytes, bytes]:
    r = s.request("GET", "/api/config/export")
    assert r.status_code == 200, r.text
    out = tmp_path / "rust.yaml"
    run_rust("cross_export", db=s.db_path, out=out)
    return r.content, out.read_bytes()


def test_export_is_byte_identical(tmp_path: Path) -> None:
    api = {"kind": "api", "provider": "openai", "model": "x"}
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s:
        python, rust = _export_both(s, tmp_path)
        assert rust == python, "空資料庫"

        def add(path: str, body: dict) -> None:
            r = s.request("POST", path, json=body)
            assert r.status_code == 201, r.text

        keys = {k: i for i, k in enumerate(TRICKY_STRINGS)} | {"k" * 122: 1, "k" * 123: {"a": [1]}, "q" * 130: "v", "z\nz": [1, [2]]}
        add("/api/deployments", {"id": "strings", "model_name": "m", **api, "params": {"v": TRICKY_STRINGS, "n": [[], {}, [[]], [{}], None, True]},
                                 "budget": {"type": "usd", "limit_amount": 0.1, "window": "monthly", "reset_anchor": 28}})
        add("/api/deployments", {"id": "keys", "model_name": "yes", **api, "tags": ["on"], "params": {"deep": {"keys": keys}, "l": [{"a": 1, "b": [2]}]}})
        add("/api/deployments", {"id": "numbers", "model_name": "1.0", **api, "tags": ["on"], "params": {"v": TRICKY_NUMBERS}, "enabled": False,
                                 "capabilities": {"ctx": 1, "efforts": [], "x": {"y": None}}, "budget": {"type": "credit_pool", "limit_amount": 1e16}})
        add("/api/deployments", {"id": "true", "model_name": "m", **api, "tags": ["on", "#x", "中 文", "a"], "credential_ref": "env:X_KEY",
                                 "budget": {"type": "none", "window": "none"}})
        add("/api/groups", {"name": "123", "selector": {"all": ["on"], "any": [], "none": ["'"]}})
        add("/api/groups", {"name": "群組", "selector": {"all": [], "any": [], "none": []}})
        add("/api/routes", {"name": "null", "target": {"group": "123"}, "mode": "task", "tags": ["b", "a", "b"], "record_context": False,
                            "budget_precheck": True})
        add("/api/routes", {"name": "r", "target": {"tags": {"all": ["on"]}}, "record_context": True})
        order = {"slots": [[{"deployment": "true", "effort": "none"}, {"deployment": "keys", "weight": "low"}], [{"deployment": "numbers"}]]}
        assert s.request("PUT", "/api/routes/r/order", json=order).status_code == 200
        assert s.request("PUT", "/api/settings/context", json={"context_retention_days": 0}).status_code == 200
        python, rust = _export_both(s, tmp_path)
        assert rust == python


def test_both_refuse_to_export_suspected_secrets(tmp_path: Path) -> None:
    """管理 API 擋下新寫入的疑似憑證;舊列直接寫入資料庫模擬。"""
    cases = ['{"api_key": "v"}', '{"X-Api-Key": "v"}', '{"a": [{"db.password": 1}]}', '{"k": "sk-abcd"}', '{"k": "task-abcd1234"}', '{"k": "%3Dsk-abcd"}',
             '{"k": "BEARER:abc"}', '{"k": "bearer [REDACTED]"}', '{"k": "bearer:=[REDACTED]"}', '{"k": "bearer [redacted]"}', '{"k": "xbearer abc"}', '{"max_tokens": 1}',
             '{"cache_key": "v"}', '{"k": "\\\\nsk-abcd"}', '{"k": "sk-abc"}', '{"k": "bearer\\u00a0x"}', '{"k": "bearer \\""}']
    want: list[bytes] = []
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s:
        for i, case in enumerate(cases):
            conn = sqlite3.connect(s.db_path)
            conn.execute("INSERT OR REPLACE INTO deployments (id, model_name, kind, provider, model, params) VALUES ('a','m','api','p','x',?)", (case,))
            conn.commit()
            copy = sqlite3.connect(tmp_path / f"{i}.db")
            conn.backup(copy)
            copy.close()
            conn.close()
            r = s.request("GET", "/api/config/export")
            assert r.status_code in (200, 422), r.text
            want.append(r.content if r.status_code == 200 else b"REFUSED\n")
    assert 0 < want.count(b"REFUSED\n") < len(cases)
    run_rust("cross_export", db="\n".join(str(tmp_path / f"{i}.db") for i in range(len(cases))),
             out="\n".join(str(tmp_path / f"{i}.yaml") for i in range(len(cases))))
    got = [(tmp_path / f"{i}.yaml").read_bytes() for i in range(len(cases))]
    assert dict(zip(cases, got)) == dict(zip(cases, want))


# ================================================================ 嚴格解析(T3)

# 解析的結果由匯入 API 觀察。Python 版拒絕語法時只回一筆錯誤,原因是下列之一(`configio.load_yaml`);
# 其他 422 是解析成功後的驗證,帶有 `_MODEL_ERROR` 的字樣。兩者都不符時測試失敗,不猜測。
_SYNTAX_ERROR = re.compile(
    r"(?:.*: )?(?:line \d+ column \d+: [^;]*|位置 \d+: 不允許的字元|語法錯誤|巢狀過深|無法解析的值\(\w+\)|頂層必須是 mapping|必須為 1|"
    r"(?:鍵)?不可含孤立的代理字元|重複的鍵|不支援的節點)", re.S)
_MODEL_ERROR = re.compile(
    r"Extra inputs are not permitted|Field required|Input should be|should have at (?:least|most)|should match pattern|Value error|should be a valid|"
    r"成員 .* 不存在|群組 .* 不存在|名稱|長度必須為|不可為 \. 或|不可含 /|不可含空白|NFC|重複的成員", re.S)

# 把文件縮排成一個成員的 `params`;匯入後從資料庫讀回,就是 Python 版解析出的值。
_MEMBER = {"id": "m", "model_name": "m", "kind": "local", "provider": "p", "model": "x"}
_LINE_BREAK = re.compile("(\r\n|[\r\n\x85\u2028\u2029])")


def _as_params(text: str) -> str:
    head = "version: 1\ndeployments:\n- " + "  ".join(f"{k}: {v}\n" for k, v in _MEMBER.items()) + "  params:\n"
    return head + "    " + _LINE_BREAK.sub(lambda m: m[0] + "    ", text) + "\n"


def _canon(v: object) -> str:
    """與 Rust 測試的 `canon` 相同;mapping 依鍵排序(資料庫不保留順序)。"""
    if v is None:
        return "~"
    if isinstance(v, bool):
        return f"b{int(v)}"
    if isinstance(v, int):
        return f"i{v}"
    if isinstance(v, float):
        return "fnan" if v != v else "f" + struct.pack(">d", v).hex()
    if isinstance(v, str):
        return "s" + v.encode().hex()
    if isinstance(v, list):
        return "[" + ",".join(map(_canon, v)) + "]"
    assert isinstance(v, dict)
    return "{" + ",".join(sorted(f"{k.encode().hex()}={_canon(x)}" for k, x in v.items())) + "}"


def _python_accepts(c: httpx.Client, text: str, *, dry_run: bool) -> tuple[bool, bool]:
    """(語法被接受, 已匯入)。"""
    r = c.post("/api/config/import", params={"mode": "merge", "dry_run": str(dry_run).lower()},
               content=text.encode(), headers={"Content-Type": "application/yaml"})
    if r.status_code == 200:
        return True, not dry_run
    if r.status_code == 409:  # 套用時違反 provider 的成員數上限
        return True, False
    assert r.status_code == 422, (r.status_code, r.text, text)
    message = r.json()["error"]["message"]
    if _SYNTAX_ERROR.fullmatch(message):
        return False, False
    assert _MODEL_ERROR.search(message), f"無法分辨的錯誤 {message!r}:{text!r}"
    return True, False


# Rust 版比 Python 版嚴的項目,只有這兩種;以 Rust 錯誤的原因辨認。
STRICTER_REASONS = {"不支援 % 指示詞", "數字超出範圍"}

HAND_WRITTEN = [
    "%YAML 1.1\n---\nversion: 1\n", "---\nversion: 1\n...\n", "--- {version: 1}\n", "version: 1\n...\n...\n", "version: 1\n--- \n", "...\nversion: 1\n",
    "version: 1\nv: 999999999999999999999999999999999999999999\n", "version: 0x1\n", "version: 1\nv: 1:2:3.5\n", "version: 1\nv: [0b11, -0x_f, 0_7, 190:20:30, +1., 1._5]\n",
    "version: 1\nv: [a:b, a: b, 'x':1, \"y\":2, ?z, ? k : w, -]\n", "version: 1\nv: {a, b: , 'c':1, ? d, : e}\n", "version: 1\nv: {\n a: 1\n,b: 2}\n",
    "version: 1\nv: a\n b\n\n c\n", "version: 1\nv: a #x\n b\n", "version: 1\nv:\n- a\n- b\nw: 1\n", "version: 1\nv:\n  - a\n - b\n", "version: 1\nv:\n  -\n  - \n    x: 1\n",
    "version: 1\nv: |\n\n   a\n  b\n", "version: 1\nv: >\n  a\n   b\n  c\n\n  d\n", "version: 1\nv: |+\n  a\n\nw: 1\n", "version: 1\nv: >-2 # c\n    a\n  b\n", "version: 1\nv: |0\n  a\n",
    "version: 1\nv: |\na\n", "version: 1\nv: |\n", "version: 1\nv: \"a \\\n   b\\  c\\\t\"\n", "version: 1\nv: \"\\U0001F600\\/\\_\\N\\L\\P\\e\"\n", "version: 1\nv: \"\\ud83d\\ude00\"\n",
    "version: 1\nv: \"\\U00110000\"\n", "version: 1\nv: 'a\n---\n b'\n", "version: 1\nv: a\n---\n", "version: 1\nv: a\u2028b\n", "version: 1\nv: 'a\u2028 b\x85 c'\n", "version: 1\r\nv: a\rw: b\r\n",
    "\ufeffversion: 1\n", "version: 1\nv: \ufeffx\n", "version: 1\n\"v\n w\": 1\n", "version: 1\n" + "k" * 1024 + ": 1\n", "version: 1\n" + "k" * 1025 + ": 1\n", "version: 1\n? " + "k" * 1025 + "\n: 1\n",
    "version: 1\nv: @a\n", "version: 1\nv: `a\n", "version: 1\nv: %a\n", "version: 1\nv: -a\n", "version: 1\nv: ?a\n", "version: 1\nv: :a\n", "version: 1\nv: - a\n", "version: 1\nv: ? a\n",
    "version: 1\nv:\ta\n", "version: 1\nv: a\tb\t#c\n", "version: 1\nv: [a,\tb]\n", "version: 1\n<<: {a: 1}\n", "version: 1\n=: 1\n", "version: 1\non: 1\n", "version: 1\n? a\nb: 1\n", "version: 1\n: a\n",
]


def _mutants(bases: list[str], count: int) -> list[str]:
    """固定種子:在合法文件上插入、刪除、取代或搬移片段,多數結果仍接近合法。"""
    rng = random.Random(20261207)
    pieces = [" ", "  ", "\n", "\n  ", "\n- ", "- ", ": ", ":", ", ", ",", "[", "]", "{", "}", "? ", "# ", "#", "'", '"', "\\", "|", "|-", ">", ">+", "|2", "&a ", "*a", "!x ", "~",
              "=", "<<", "---", "\n---\n", "\n...\n", "%", "@", "\t", "\r", "\x85", "\u2028", "\ufeff", "0", "1", "0x1", "1:2", ".", "1.5", "-", "+", "_", "true", "null", "\\x41", "\\n", "中"]
    out = []
    for _ in range(count):
        text = rng.choice(bases)
        for _ in range(rng.choice([1, 1, 1, 2, 4])):
            i = rng.randrange(len(text) + 1)
            j = min(len(text), i + rng.randint(0, 6))
            text = {0: text[:i] + rng.choice(pieces) + text[i:], 1: text[:i] + text[j:], 2: text[:i] + rng.choice(pieces) + text[j:],
                    3: text[:i] + text[j:] + text[i:j]}[rng.randrange(4)]
        out.append(text)
    return out


def test_parser_agrees_with_python(tmp_path: Path) -> None:
    """兩邊都接受時值相同;Python 拒絕時 Rust 必須拒絕;Rust 較嚴的原因只能是 `STRICTER_REASONS`。"""
    spec = (REPO / "docs" / "spec.md").read_text(encoding="utf-8").split("### 3.2 範例", 1)[1].split("```yaml\n", 1)[1].split("\n```", 1)[0] + "\n"
    golden = (REPO / "tests" / "unit" / "data" / "config_golden.yaml").read_text(encoding="utf-8")
    small = ["version: 1\nv:\n  - a: b\n    c: [d, {e: f}]\n  - 'g h'\n", "version: 1\nv: |\n  a\n  b\nw: >-\n   c\n    d\n\n   e\nx: \"q\\n r\"\n",
             "version: 1\nv: {a: 1, 'b': [x, y: z], \"c\": ~}\nw:\n- 1\n- 2.5\n? k\n: - l\n", "version: 1\nv: plain text\n  more: no\nw: 'a\n  b'\n"]
    texts = [spec, golden, *small, *HAND_WRITTEN, *_mutants([spec, golden], 1500), *_mutants(small, 6000), *_mutants(HAND_WRITTEN, 6000)]
    docs = {f"raw{i}": t for i, t in enumerate(texts)} | {f"params{i}": _as_params(t) for i, t in enumerate(texts)}
    src, rust_out = tmp_path / "docs.json", tmp_path / "rust.json"
    src.write_text(json.dumps(docs), encoding="utf-8")
    run_rust("cross_parse", docs=src, out=rust_out)
    rust = json.loads(rust_out.read_text(encoding="utf-8"))
    both = same_value = stricter = refused = 0
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s, s.http() as c:
        conn = sqlite3.connect(s.db_path)
        for name, text in docs.items():
            accepted, imported = _python_accepts(c, text, dry_run=name.startswith("raw"))
            got = rust[name]
            if not accepted:
                assert "error" in got, f"Python 拒絕、Rust 接受:{text!r}"
                refused += 1
            elif "error" in got:
                assert got["error"] in STRICTER_REASONS, f"Rust 多拒絕({got['error']}):{text!r}"
                stricter += 1
            else:
                both += 1
                if imported:
                    params = json.loads(conn.execute("SELECT params FROM deployments WHERE id = 'm'").fetchone()[0])
                    want = {"version": 1, "deployments": [{**_MEMBER, "params": params}]}
                    assert got["ok"] == _canon(want), f"值不同:{text!r}"
                    same_value += 1
        conn.close()
    print(f"都接受 {both}(其中比對值 {same_value})、都拒絕 {refused}、Rust 較嚴 {stricter}")
    assert both > 4000 and same_value > 2000 and refused > 4000 and stricter >= 2, (both, same_value, refused, stricter)


# ================================================================ 匯入的群組與 route 寫入(T4)

_IMPORT_TABLES = {"groups": "name", "routes": "name", "route_targets": "route_name, slot, position"}


def _sel(all_: list[str] | None = None, any_: list[str] | None = None, none: list[str] | None = None) -> dict[str, list[str]]:
    return {"all": all_ or [], "any": any_ or [], "none": none or []}


def _e(dep: str, weight: str = "medium", effort: str | None = None) -> dict[str, object]:
    return {"deployment": dep, "effort": effort, "weight": weight}


def _import(s: Serve, doc: dict[str, object]) -> None:
    # JSON 也是合法的 YAML,不必另寫輸出器
    r = s.request("POST", "/api/config/import", params={"mode": "merge"}, content=json.dumps({"version": 1, **doc}, ensure_ascii=False).encode(),
                  headers={"Content-Type": "application/yaml"})
    assert r.status_code == 200, r.text


def _import_rows(db: Path) -> dict[str, list[tuple[object, ...]]]:
    conn = sqlite3.connect(db)
    try:
        return {t: conn.execute(f"SELECT * FROM {t} ORDER BY {order}").fetchall() for t, order in _IMPORT_TABLES.items()}
    finally:
        conn.close()


def test_upsert_matches_python_import(tmp_path: Path) -> None:
    """改 target、取代與清除順序、改設定、新建;群組先於 route 寫入,route 可參照同一份檔案的新群組。"""
    members = [{"id": i, "model_name": i, "kind": "api", "provider": "openai", "model": "x", "tags": t}
               for i, t in [("a", ["t"]), ("b", ["t", "u"]), ("c", ["u"]), ("中文-d", [])]]
    first = {
        "deployments": members,
        "groups": {"g1": _sel(["t"]), "g2": _sel(any_=["u"])},
        "routes": {
            "keep": {"target": {"group": "g1"}, "targets": [[_e("a")], [_e("b", "high")]]},
            "retarget": {"target": {"tags": _sel(["t"])}, "targets": [[_e("a"), _e("b", "low", "max")]]},
            "clear": {"target": {"group": "g2"}, "mode": "task", "targets": [[_e("c")]]},
        },
    }
    second = {
        "groups": {"g2": _sel(["u"], none=["t"]), "新群組": _sel(any_=["t", "u"], none=["x"])},
        "routes": {
            "retarget": {"target": {"group": "新群組"}, "mode": "task", "tags": ["z", "a"], "record_context": False,
                         "budget_precheck": True, "targets": [[_e("中文-d", "high", "none"), _e("c")], [_e("a", "low")]]},
            "clear": {"target": {"group": "g2"}, "record_context": True},
            "new": {"target": {"tags": _sel([], ["u"], ["t"])}, "targets": [[_e("b")]]},
        },
    }
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s:
        _import(s, first)
        before = sqlite3.connect(s.db_path)
        copy = sqlite3.connect(tmp_path / "rust.db")
        before.backup(copy)
        copy.close()
        before.close()
        _import(s, second)
        want = _import_rows(s.db_path)

    def route(name: str, r: dict[str, object]) -> dict[str, object]:
        return {"name": name, "mode": "chat", "tags": [], "record_context": None, "budget_precheck": False, "targets": [], **r}

    spec = {"groups": [{"name": n, "selector": sel} for n, sel in second["groups"].items()],
            "routes": [route(n, r) for n, r in second["routes"].items()]}
    (tmp_path / "spec.json").write_text(json.dumps(spec, ensure_ascii=False), encoding="utf-8")
    run_rust("cross_upsert", db=tmp_path / "rust.db", spec=tmp_path / "spec.json")
    got = _import_rows(tmp_path / "rust.db")
    assert got == want
    assert [r[0] for r in want["routes"]] == ["clear", "keep", "new", "retarget"]
    assert not [t for t in want["route_targets"] if t[0] == "clear"], "未列 targets 時清除順序"


_MEMBER_TABLES = {"deployments": "id", "deployment_tags": "deployment_id, tag", "budgets": "deployment_id",
                  "cooldowns": "deployment_id", "route_targets": "route_name, slot, position"}


def _member(id_: str, kind: str = "api", provider: str = "anthropic", **kw: object) -> dict[str, object]:
    base: dict[str, object] = {
        "id": id_, "model_name": f"{id_}-m", "kind": kind, "provider": provider, "model": "x", "params": {}, "credential_ref": None,
        "capabilities": {}, "enabled": True, "tags": [], "budget": None,
    }
    return base | kw


def _rows_of(db: Path, tables: dict[str, str]) -> dict[str, list[tuple[object, ...]]]:
    conn = sqlite3.connect(db)
    try:
        return {t: conn.execute(f"SELECT * FROM {t} ORDER BY {order}").fetchall() for t, order in tables.items()}
    finally:
        conn.close()


def _snapshot(s: Serve, to: Path) -> None:
    src, dst = sqlite3.connect(s.db_path), sqlite3.connect(to)
    src.backup(dst)
    dst.close()
    src.close()


def _import_mode(s: Serve, mode: str, doc: dict[str, object]) -> None:
    body = json.dumps({"version": 1, **doc}, ensure_ascii=False).encode()
    r = s.request("POST", "/api/config/import", params={"mode": mode}, content=body, headers={"Content-Type": "application/yaml"})
    assert r.status_code == 200, r.text


def test_member_upsert_matches_python_import(tmp_path: Path) -> None:
    """merge:整筆取代、tag 與額度一併取代、冷卻與 route 排序保留;replace:同一 single provider 換掉舊成員。"""
    budget = {"type": "usd", "limit_amount": 50.0, "window": "weekly", "reset_anchor": None}
    first = {
        "deployments": [
            _member("a", params={"timeout": 30}, credential_ref="env:A_KEY", capabilities={"ctx": 1000, "tools": True}, tags=["x", "y"], budget=budget),
            _member("old-cli", "cli", "claude-cli", tags=["cli"]),
        ],
        "routes": {"r": {"target": {"tags": {"all": [], "any": [], "none": []}}, "targets": [[{"deployment": "a"}], [{"deployment": "old-cli"}]]}},
    }
    merged = [
        _member("a", model="y", params={"z": [1, None], "a": "中文"}, capabilities={"efforts": ["low"]}, enabled=False, tags=["y", "新"]),
        _member("b", "local", "litellm", params={"api_base": "http://127.0.0.1:9/v1"}, tags=["l"],
                budget={"type": "credit_pool", "limit_amount": 7.5, "window": "monthly", "reset_anchor": 3}),
    ]
    replaced = [_member("new-cli", "cli", "claude-cli", tags=["cli"]), merged[1]]
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s:
        _import_mode(s, "merge", first)
        conn = sqlite3.connect(s.db_path)
        conn.execute("INSERT INTO cooldowns (deployment_id, exhausted_until, reason) VALUES ('a', '2099-01-01T00:00:00Z', 'rate_limited')")
        conn.commit()
        conn.close()
        _snapshot(s, tmp_path / "merge.db")
        _import_mode(s, "merge", {"deployments": merged})
        want_merge = _rows_of(s.db_path, _MEMBER_TABLES)
        _snapshot(s, tmp_path / "replace.db")
        _import_mode(s, "replace", {"deployments": replaced})
        want_replace = _rows_of(s.db_path, {k: v for k, v in _MEMBER_TABLES.items() if k != "route_targets"})

    for mode, members, db, want in [("merge", merged, "merge.db", want_merge), ("replace", replaced, "replace.db", want_replace)]:
        (tmp_path / "spec.json").write_text(json.dumps({"mode": mode, "members": members}, ensure_ascii=False), encoding="utf-8")
        run_rust("cross_upsert_members", db=tmp_path / db, spec=tmp_path / "spec.json")
        assert _rows_of(tmp_path / db, {t: o for t, o in _MEMBER_TABLES.items() if t in want}) == want, mode
    assert [r[0] for r in want_merge["cooldowns"]] == ["a"] and len(want_merge["route_targets"]) == 2
    assert [r[0] for r in want_replace["deployments"]] == ["b", "new-cli"]


# ================================================================ 匯入的驗證與套用(T4 L2)

# 解析之後、套用階段才發現的錯誤(`configio.apply`);對檔案模型的驗證而言算「接受」
_APPLY_ERROR = re.compile(r"routes.*(?:\.targets\[\d+\]\[\d+\]\.deployment: 成員 .* 不存在|\.target\.group: 群組 .* 不存在)", re.S)
# Rust 版比 Python 版嚴的檔案模型項目,以 Rust 錯誤的原因辨認(各在 `import.rs` 註明「Rust 較嚴」;另兩項來自 D-2、D-3)
PLAN_STRICTER = (
    "不接受字串形式的數字",                     # budget.limit_amount: '5'
    "不支援 NaN、無限大或超出 64 位元的整數",     # params、capabilities
    "必須是至少 1024 的整數",                   # context_max_bytes 超出 64 位元
    "必須是 0–36500 的整數",                    # 同上(retention 的範圍內不會發生,保留以防萬一)
    "不可含空白或 /,也不可為 . 或 ..",          # D-2:成員 id 為 . 或 ..
    "必須是正整數",                             # D-2:capabilities.ctx 超出 64 位元
    "群組名稱不可含組合用字元",                  # D-3:決策記為「Rust 較嚴」
)

_RICH: dict[str, object] = {
    "settings": {"record_context_default": False, "context_retention_days": 30},
    "deployments": [
        {"id": "a", "model_name": "A", "kind": "api", "provider": "openai", "model": "x", "credential_ref": "env:A_KEY", "tags": ["u", "t"],
         "params": {"timeout": 30, "api_base": "http://h", "nested": {"k": [1, 2.5, None, True]}},
         "capabilities": {"ctx": 1000, "tools": True, "efforts": ["low"], "extra": {"x": 1}},
         "budget": {"type": "usd", "limit_amount": 10, "window": "weekly", "reset_anchor": 3}},
        {"id": "b", "model_name": "B", "kind": "api", "provider": "openai", "model": "y", "tags": ["t"], "enabled": False},
        {"id": "c", "model_name": "C", "kind": "cli", "provider": "claude-cli", "model": "z", "tags": ["u"], "params": {"cwd": "/tmp", "extra_args": ["--x"]}},
        {"id": "中文-l", "model_name": "L", "kind": "local", "provider": "litellm", "model": "w", "params": {"api_base": "http://127.0.0.1:1/v1"},
         "budget": {"type": "credit_pool", "limit_amount": 7.5}},
    ],
    "groups": {"g1": {"all": ["t"]}, "g2": {"any": ["u"], "none": ["x"]}},
    "routes": {
        "r1": {"target": {"group": "g1"}, "targets": [[{"deployment": "a"}, {"deployment": "b", "weight": "high", "effort": "max"}], [{"deployment": "c"}]]},
        "r2": {"target": {"tags": {"all": ["u"]}}, "mode": "task", "tags": ["z", "a", "z"], "record_context": False, "budget_precheck": True},
    },
}


def _yaml(doc: dict[str, object]) -> str:
    # JSON 也是合法的 YAML;ensure_ascii 讓控制字元以跳脫寫出
    return json.dumps({"version": 1, **doc})


def _plan_mutants(bases: list[dict[str, object]], count: int) -> list[str]:
    """固定種子:把欄位換成各種型別與邊界值、刪除欄位或加入欄位。不碰 `params.signals`(D-2 已知限制 3)。"""
    rng = random.Random(20261211)
    values: list[object] = [None, True, False, 0, 1, -1, 28, 29, 1023, 1024, 36500, 36501, 1.5, -0.5, 0.0, 10**20, 2**63, "", "x", "5", " 5", "1e3", "abc",
                            "a b", "a/b", "a:b", ".", "..", "all", "é", "é", "a\x1cb", "a​b", "x" * 201, [], ["a"], [""], [["a"]], [[]], {}, {"a": 1},
                            {"group": "g1"}, {"group": ""}, {"tags": {}}, {"tags": {"all": ["t"]}}, {"group": "g1", "tags": {}}, {"deployment": "a"},
                            [[{"deployment": "a"}], [{"deployment": "a"}]], "usd", "none", "monthly", "cli", "api", "local", "chat", "task", "high", "max",
                            "env:X", "env:", "keyring:s:a", "sk-test-abcdefghijklmnopqrstuv", {"api_key": "v"}, {"url": "http://x"}, ["low", "max"], ["huge"]]
    keys = ["id", "model_name", "kind", "provider", "model", "params", "credential_ref", "capabilities", "enabled", "tags", "budget", "type", "limit_amount",
            "window", "reset_anchor", "target", "mode", "record_context", "budget_precheck", "targets", "all", "any", "none", "group", "effort", "weight",
            "deployment", "settings", "record_context_default", "context_retention_days", "context_max_bytes", "ctx", "tools", "vision", "efforts", "name", "other"]

    def containers(node: object, out: list[object]) -> list[object]:
        if isinstance(node, (dict, list)):
            out.append(node)
            for child in (node.values() if isinstance(node, dict) else node):
                containers(child, out)
        return out

    out = []
    for _ in range(count):
        doc = json.loads(json.dumps(rng.choice(bases)))
        for _ in range(rng.choice([1, 1, 1, 2, 3])):
            node = rng.choice(containers(doc, []))
            action = rng.randrange(3)
            if isinstance(node, dict):
                if action == 0 and node:
                    node[rng.choice(list(node))] = json.loads(json.dumps(rng.choice(values)))
                elif action == 1 and node:
                    del node[rng.choice(list(node))]
                else:
                    node[rng.choice(keys + ["新名稱", "a b", "all"])] = json.loads(json.dumps(rng.choice(values)))
            elif isinstance(node, list) and node:
                i = rng.randrange(len(node))
                if action == 0:
                    node[i] = json.loads(json.dumps(rng.choice(values)))
                elif action == 1:
                    del node[i]
                else:
                    node.append(json.loads(json.dumps(node[i])))
        doc.pop("version", None)
        out.append(_yaml(doc))
    return out


def test_file_model_agrees_with_python(tmp_path: Path) -> None:
    """Python 的檔案模型拒絕時 Rust 必須拒絕;Python 接受時 Rust 接受,或原因在 `PLAN_STRICTER`。"""
    golden = (REPO / "tests" / "unit" / "data" / "config_golden.yaml").read_text(encoding="utf-8")
    import yaml  # 第三方套件,不是 spillway
    bases = [_RICH, {k: v for k, v in yaml.safe_load(golden).items() if k != "version"}, {"deployments": [_RICH["deployments"][0]]}]  # type: ignore[index]
    texts = [_yaml(b) for b in bases] + _plan_mutants(bases, 4000)
    docs = {f"d{i}": t for i, t in enumerate(texts)}
    src, rust_out = tmp_path / "docs.json", tmp_path / "rust.json"
    src.write_text(json.dumps(docs), encoding="utf-8")
    run_rust("cross_plan", docs=src, out=rust_out)
    rust = json.loads(rust_out.read_text(encoding="utf-8"))
    both = refused = stricter = 0
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s, s.http() as c:
        for name, text in docs.items():
            r = c.post("/api/config/import", params={"mode": "merge", "dry_run": "true"}, content=text.encode(), headers={"Content-Type": "application/yaml"})
            assert r.status_code in (200, 409, 422), (r.status_code, r.text)
            message = r.json()["error"]["message"] if r.status_code == 422 else ""
            accepted = r.status_code != 422 or bool(_APPLY_ERROR.fullmatch(message))
            got = rust[name]
            assert "syntax" not in got, f"Rust 語法錯誤 {got['syntax']}:{text}"
            if not accepted:
                assert "error" in got, f"Python 拒絕({message})、Rust 接受:{text}"
                refused += 1
            elif "error" in got:
                extra = [e for e in got["all"] if not any(reason in e for reason in PLAN_STRICTER)]
                assert not extra, f"Rust 多拒絕({extra}):{text}"
                stricter += 1
            else:
                both += 1
    print(f"都接受 {both}、都拒絕 {refused}、Rust 較嚴 {stricter}")
    assert both > 600 and refused > 1500, (both, refused, stricter)


_ALL_TABLES = {"deployments": "id", "deployment_tags": "deployment_id, tag", "budgets": "deployment_id", "cooldowns": "deployment_id", "groups": "name",
               "routes": "name", "route_targets": "route_name, slot, position", "settings": "key", "usage_ledger": "id"}
_RESULT_KEYS = ("mode", "dry_run", "created", "updated", "deleted", "privileged")


def _copy_db(src: Path, dst: Path) -> None:
    a, b = sqlite3.connect(src), sqlite3.connect(dst)
    a.backup(b)
    b.close()
    a.close()


def _step(s: Serve, tmp_path: Path, i: int, mode: str, doc: dict[str, object]) -> dict[str, object]:
    """同一資料庫、同一份檔案:Python 版經 API 匯入,Rust 對副本匯入;比對回應、備份內容與全部表。"""
    rust_db, text = tmp_path / f"step{i}.db", _yaml(doc)
    _copy_db(s.db_path, rust_db)
    dry = mode.startswith("dry-")
    r = s.request("POST", "/api/config/import", params={"mode": mode.removeprefix("dry-"), "dry_run": str(dry).lower()}, content=text.encode(),
                  headers={"Content-Type": "application/yaml"})
    (tmp_path / f"step{i}.yaml").write_text(text, encoding="utf-8")
    out = tmp_path / f"step{i}.json"
    run_rust("cross_import", db=rust_db, file=tmp_path / f"step{i}.yaml", mode=mode, backup=tmp_path / f"backup{i}", out=out)
    got = json.loads(out.read_text(encoding="utf-8"))
    if r.status_code == 200:
        want = r.json()
        assert {k: got.get(k) for k in _RESULT_KEYS} == {k: want[k] for k in _RESULT_KEYS}, f"步驟 {i}"
        assert (got["backup"] is None) == (want["backup"] is None), f"步驟 {i}"
        if want["backup"]:
            assert (tmp_path / f"backup{i}" / got["backup"]).read_bytes() == (s.home / "backups" / want["backup"]).read_bytes(), f"步驟 {i} 備份內容"
    else:
        message = r.json()["error"]["message"]
        assert got.get("status") == r.status_code, f"步驟 {i}:Python {r.status_code} {message};Rust {got}"
        assert message.startswith(f"{got['path']}: ") if got["path"] else True, f"步驟 {i}:{message} / {got['path']}"
    assert _rows_of(rust_db, _ALL_TABLES) == _rows_of(s.db_path, _ALL_TABLES), f"步驟 {i} 資料庫內容"
    return got


def test_import_matches_python_step_by_step(tmp_path: Path) -> None:
    cli = lambda i: {"id": i, "model_name": i, "kind": "cli", "provider": "claude-cli", "model": "z"}  # noqa: E731
    a = _RICH["deployments"][0]  # type: ignore[index]
    modify = {
        "settings": {"context_max_bytes": 4096},
        "deployments": [{**a, "provider": "litellm", "credential_ref": "env:B_KEY"},  # type: ignore[dict-item]
                        {"id": "b", "model_name": "B", "kind": "api", "provider": "openai", "model": "y", "params": {"base_url": "http://b"}}],
        "groups": {"g3": {}},
        "routes": {"r1": {"target": {"group": "g1"}}, "r2": {"target": {"group": "g2"}, "targets": [[{"deployment": "中文-l", "effort": "none"}]]}},
    }
    subset = {"deployments": [a, cli("c")], "groups": {"g1": {"all": ["t"]}}, "routes": {"r1": {"target": {"group": "g1"}, "targets": [[{"deployment": "a"}]]}}}
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s:
        _step(s, tmp_path, 1, "merge", _RICH)
        conn = sqlite3.connect(s.db_path)
        conn.executescript("INSERT INTO cooldowns VALUES ('a', '2099-01-01T00:00:00Z', 'rate_limited');"
                           "INSERT INTO usage_ledger (ts, deployment_id, status) VALUES ('2026-12-01T00:00:00Z', 'b', 'ok');"
                           "INSERT INTO settings (key, value) VALUES ('other_key', 'v');")
        conn.close()
        _step(s, tmp_path, 2, "merge", modify)
        _step(s, tmp_path, 3, "dry-replace", subset)
        _step(s, tmp_path, 4, "replace", subset)
        assert _step(s, tmp_path, 5, "merge", {"deployments": [cli("c2")]})["status"] == 409
        _step(s, tmp_path, 6, "dry-replace", {"deployments": [a, cli("c2")], "groups": {"g1": {}}, "routes": subset["routes"]})
        _step(s, tmp_path, 7, "replace", {"deployments": [a, cli("c2")], "groups": {"g1": {}}, "routes": subset["routes"]})
        assert _step(s, tmp_path, 8, "replace", {"deployments": [a], "routes": {"x": {"target": {"group": "g1"}}}})["status"] == 422
        assert _step(s, tmp_path, 9, "replace", {"deployments": [a], "routes": {"r1": {"target": {"tags": {}}, "targets": [[{"deployment": "c2"}]]}}})["status"] == 422
        assert _step(s, tmp_path, 10, "merge", {"routes": {"r9": {"target": {"tags": {}}, "targets": [[{"deployment": "nobody"}]]}}})["status"] == 422
        _step(s, tmp_path, 11, "merge", {"routes": {"r9": {"target": {"tags": {}}, "targets": [[{"deployment": "c2"}]]}}})
        # 匯入前的設定無法還原:舊列含疑似金鑰、群組名稱不合現行規則
        conn = sqlite3.connect(s.db_path)
        conn.execute("UPDATE deployments SET params = '{\"api_key\": \"v\"}' WHERE id = 'c2'")
        conn.commit()
        assert _step(s, tmp_path, 12, "replace", subset)["status"] == 422
        assert _step(s, tmp_path, 13, "dry-replace", subset)["status"] == 422
        conn.execute("UPDATE deployments SET params = '{}' WHERE id = 'c2'")
        conn.execute("INSERT INTO groups (name, selector) VALUES ('a b', '{\"all\": [], \"any\": [], \"none\": []}')")
        conn.commit()
        conn.close()
        assert _step(s, tmp_path, 14, "replace", subset)["status"] == 422
        _step(s, tmp_path, 15, "merge", subset)


def test_export_and_replace_round_trip_in_both_directions(tmp_path: Path) -> None:
    """Python 匯出 → Rust 對空資料庫 replace → Rust 匯出;Rust 匯出 → Python 對空資料庫 replace → Python 匯出;都逐位元組相同。"""
    with Serve(tmp_path / "py1", cmd=python_cmd(), control=False) as s:
        _import(s, _RICH)
        python_text = s.request("GET", "/api/config/export").content
    with Serve(tmp_path / "empty", cmd=python_cmd(), control=False) as s:
        _copy_db(s.db_path, tmp_path / "rust.db")
    (tmp_path / "in.yaml").write_bytes(python_text)
    run_rust("cross_import", db=tmp_path / "rust.db", file=tmp_path / "in.yaml", mode="replace", backup=tmp_path / "bk", out=tmp_path / "r.json")
    run_rust("cross_export", db=tmp_path / "rust.db", out=tmp_path / "rust.yaml")
    rust_text = (tmp_path / "rust.yaml").read_bytes()
    assert rust_text == python_text
    with Serve(tmp_path / "py2", cmd=python_cmd(), control=False) as s:
        r = s.request("POST", "/api/config/import", params={"mode": "replace"}, content=rust_text, headers={"Content-Type": "application/yaml"})
        assert r.status_code == 200, r.text
        assert s.request("GET", "/api/config/export").content == rust_text
