"""Route、群組與順序:Python 版與 Rust `spillway_core::store::routes` 的雙向交叉測試(CHG-20261207-02 T3)。不 import spillway。

同一份操作清單(`OPS`)在兩個暫存資料目錄各做一次:一邊經 Python 版管理 API,一邊由 Rust store 直接寫資料庫(Python 版同時在跑,
與桌面程式的實際情況相同)。之後比對:三張表的資料列逐位元組相同、Python 版對兩邊的 GET 回應相同、Rust 讀出的內容與
`effective-order` 和 Python 版相同。另逐一比對名稱可用的字元。桌面分頁不經 HTTP,黑箱閘蓋不到,以此驗證語意一致。

Rust 側是 `rust/crates/spillway-core/tests/store_routes.rs` 的 `cross_*`(`#[ignore]`,環境變數驅動)。未設 `SPILLWAY_PARITY_CMD_B`
時 skip,設了卻找不到 cargo 判失敗,與 `test_cross_catalog.py` 相同。
"""
from __future__ import annotations

import json
import os
import shutil
import sqlite3
import subprocess
import unicodedata
from collections.abc import Iterator
from datetime import timedelta
from pathlib import Path
from typing import Any

import pytest

from tests.blackbox.harness import Serve, python_cmd
from tests.parity.runner import second_impl_cmd

REPO = Path(__file__).resolve().parents[2]
CAPS = {"ctx": 32768, "tools": False, "vision": False, "efforts": []}
TABLES = {"groups": "name", "routes": "name", "route_targets": "route_name, slot, position, deployment_id"}


def _sel(all_: list[str] = [], any_: list[str] = [], none: list[str] = []) -> dict[str, list[str]]:  # noqa: B006
    return {"all": all_, "any": any_, "none": none}


def _e(dep: str, weight: str = "medium", effort: str | None = None) -> dict[str, Any]:
    return {"deployment": dep, "effort": effort, "weight": weight}


def _route(op: str, name: str, **kw: Any) -> dict[str, Any]:
    return {"op": op, "name": name, "mode": "chat", "tags": [], "record_context": None, "budget_precheck": False, **kw}


# (id, kind, tags, enabled);f1–f3 對應 m2_routing.feature 三種「target 只含所列成員」的 route
MEMBERS = [
    ("api-a", "api", ["code", "f1", "f2", "f3"], True), ("api-b", "api", ["code", "中文", "f1", "f2"], False),
    ("api-c", "api", ["f1", "f3"], True), ("cli-a", "cli", ["code"], True),
    ("local-b", "local", ["code", "中文"], True), ("local-a", "local", ["code"], True), ("bare", "local", [], True),
]
ODD = 'q"uo\\te\n\t\x01\x7f中文🙂'
OPS: list[dict[str, Any]] = [
    {"op": "create_group", "name": "程式", "selector": _sel(["code"], [], ["no"])},
    {"op": "create_group", "name": "any", "selector": _sel([], ["中文", "f3"], [ODD])},
    {"op": "create_group", "name": "empty", "selector": _sel()},
    {"op": "create_group", "name": "gone", "selector": _sel(["x"])},
    {"op": "delete_group", "name": "gone"},
    # m2_routing.feature 的順序
    _route("create_route", "f1", target={"tags": _sel(["f1"])}),
    _route("save_route", "f1", order=[[_e("api-a", "high"), _e("api-b", "low")], [_e("api-c")]]),
    _route("create_route", "f2", target={"tags": _sel(["f2"])}),
    _route("save_route", "f2", order=[[_e("api-a", "high"), _e("api-b", "low")]]),
    _route("create_route", "f3", target={"tags": _sel(["f3"])}),
    _route("save_route", "f3", order=[[_e("api-a", "high")], [_e("api-c")]]),
    # 預設層級:task 含 cli、chat 不含、沒有 cli 的目標
    _route("create_route", "default-task", target={"group": "程式"}, mode="task", tags=["b", "a", "b", ODD]),
    _route("create_route", "default-chat", target={"group": "程式"}, record_context=True, budget_precheck=True),
    _route("create_route", "everyone", target={"tags": _sel()}, mode="task", record_context=False),
    # 手動順序後接未排序成員;之後群組變更使 api-a 不再屬於目標
    _route("create_route", "partial", target={"group": "any"}, mode="task"),
    _route("save_route", "partial", mode="task", tags=["t"], record_context=True,
           order=[[_e("api-a", effort="max")], [_e("local-b", "low", "none"), _e("api-b", "high", "low")]]),
    {"op": "update_group", "name": "any", "selector": _sel([], ["中文"], ["zz", "aa"])},
    _route("create_route", "manual-cli", target={"group": "程式"}, mode="task"),
    _route("save_route", "manual-cli", mode="chat", order=[[_e("cli-a")], [_e("local-a")]]),
    # 只改設定、還原預設、刪除
    _route("save_route", "f3", tags=["kept"], order=None),
    _route("create_route", "reset", target={"tags": _sel(["code"])}),
    _route("save_route", "reset", order=[[_e("api-a")]]),
    _route("save_route", "reset", order=[]),
    _route("create_route", "dropped", target={"tags": _sel(["code"])}),
    _route("save_route", "dropped", order=[[_e("api-a")]]),
    {"op": "delete_route", "name": "dropped"},
]


def _rust(test: str, **env: Path | str) -> None:
    found = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")
    if not Path(found).exists():
        pytest.fail("找不到 cargo:雙實作閘必須能建置 Rust 側(DIR-5 規則 5 (c))")
    r = subprocess.run([found, "test", "-p", "spillway-core", "--test", "store_routes", "--offline", "--locked", "--",
                        "--ignored", "--exact", test],
                       cwd=REPO / "rust", env={**os.environ, "RUSTUP_AUTO_INSTALL": "0", **{k: str(v) for k, v in env.items()}},
                       capture_output=True, text=True, timeout=1200)
    assert r.returncode == 0 and "1 passed" in r.stdout, r.stdout[-3000:] + r.stderr[-3000:]


def _call(s: Serve, method: str, path: str, body: Any = None) -> Any:
    r = s.request(method, path, json=body) if body is not None else s.request(method, path)
    assert r.status_code in (200, 201, 204), f"{method} {path} → {r.status_code} {r.text}"
    return r.json() if r.content else None


def _add_members(s: Serve) -> None:
    for dep_id, kind, tags, enabled in MEMBERS:
        body: dict[str, Any] = {"id": dep_id, "model_name": f"m-{dep_id}", "kind": kind, "tags": tags, "enabled": enabled,
                                "capabilities": CAPS, "model": "x", **{
            "cli": {"provider": "claude-cli"},
            "api": {"provider": "openai", "credential_ref": "env:SPILLWAY_CROSS_UNUSED"},
            "local": {"provider": "hosted_vllm", "params": {"api_base": "http://127.0.0.1:9/v1"}}}[kind]}
        _call(s, "POST", "/api/deployments", body)


def _via_api(s: Serve, op: dict[str, Any]) -> None:
    body = {k: v for k, v in op.items() if k not in ("op", "order")}
    name = op["name"]
    match op["op"]:
        case "create_group":
            _call(s, "POST", "/api/groups", body)
        case "update_group":
            _call(s, "PUT", f"/api/groups/{name}", {"selector": op["selector"]})
        case "create_route":
            _call(s, "POST", "/api/routes", body)
        case "save_route":
            target = _call(s, "GET", f"/api/routes/{name}")["target"]
            _call(s, "PUT", f"/api/routes/{name}", {**body, "target": target})
            if op["order"] is not None:
                _call(s, "PUT", f"/api/routes/{name}/order", {"slots": op["order"]})
        case "delete_group":
            _call(s, "DELETE", f"/api/groups/{name}")
        case "delete_route":
            _call(s, "DELETE", f"/api/routes/{name}")
        case other:
            raise AssertionError(other)


def _view(s: Serve) -> dict[str, Any]:
    groups = _call(s, "GET", "/api/groups")["groups"]
    routes = _call(s, "GET", "/api/routes")["routes"]
    return {"groups": [{**g, "members": [m["id"] for m in g["members"]]} for g in groups], "routes": routes,
            "effective": [_call(s, "GET", f"/api/routes/{r['name']}/effective-order") for r in routes]}


def _rows(home: Path) -> dict[str, list[tuple[Any, ...]]]:
    conn = sqlite3.connect(home / "spillway.db")
    try:
        return {t: conn.execute(f"SELECT * FROM {t} ORDER BY {order}").fetchall() for t, order in TABLES.items()}
    finally:
        conn.close()


@pytest.fixture(scope="module")
def sides(tmp_path_factory: pytest.TempPathFactory) -> Iterator[dict[str, dict[str, Any]]]:
    """`{"python": {...}, "rust": {...}}`:各自的資料列、Python 版 GET 的內容、Rust 讀出的內容。"""
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    tmp = tmp_path_factory.mktemp("routes")
    ops = tmp / "ops.json"
    ops.write_text(json.dumps(OPS), encoding="utf-8")
    out: dict[str, dict[str, Any]] = {}
    for side in ("python", "rust"):
        home, dump = tmp / side, tmp / f"{side}.json"
        db = home / "spillway.db"
        with Serve(home, cmd=python_cmd(), control=False) as s:
            _add_members(s)
            if side == "python":
                for op in OPS:
                    _via_api(s, op)
            else:
                _rust("cross_apply", SPILLWAY_CROSS_DB=db, SPILLWAY_CROSS_OPS=ops)
            _rust("cross_dump", SPILLWAY_CROSS_DB=db, SPILLWAY_CROSS_OUT=dump)
            out[side] = {"api": _view(s), "rows": _rows(home), "dump": json.loads(dump.read_text(encoding="utf-8"))}
    yield out


def test_rust_reads_what_python_wrote(sides: dict[str, dict[str, Any]]) -> None:
    py = sides["python"]
    assert len(py["api"]["routes"]) == 9 and len(py["api"]["groups"]) == 3
    assert py["dump"] == py["api"]


def test_python_reads_what_rust_wrote(sides: dict[str, dict[str, Any]]) -> None:
    assert sides["rust"]["api"] == sides["python"]["api"]


def test_rows_are_byte_identical(sides: dict[str, dict[str, Any]]) -> None:
    assert sides["rust"]["rows"] == sides["python"]["rows"]


def test_feature_orders(sides: dict[str, dict[str, Any]]) -> None:
    """m2_routing.feature 的順序情境:兩邊都得到所寫的 slot(AC-3、AC-4)。"""
    want = {"f1": [["api-a", "api-b"], ["api-c"]], "f2": [["api-a", "api-b"]], "f3": [["api-a"], ["api-c"]]}
    for view in (sides["python"]["api"], sides["rust"]["dump"]):
        got = {e["route"]: [[x["deployment"] for x in s["entries"]] for s in e["slots"]] for e in view["effective"]}
        assert {k: got[k] for k in want} == want


DRY_NOW = "2026-12-08T10:00:00Z"
SAMPLE = {"messages": [{"role": "user", "content": "這是一則 dry-run 範例訊息。"}]}


def test_dry_run(tmp_path: Path) -> None:
    """排除原因、各 slot 的成員與輸出 P50/P90 和 Python 版 `/dry-run` 相同;兩邊都不改資料庫。Rust 沒有檢查的條件(模組、同時執行數、
    健康、預估花費)以不會觸發的資料設定。`f1` 的 api-a 有 50 筆以上 ok 列(AC-18)。"""
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    home, out = tmp_path / "home", tmp_path / "dry.json"
    db = home / "spillway.db"
    want: dict[str, Any] = {}
    with Serve(home, cmd=python_cmd(), control=True, start_time=DRY_NOW) as s:
        _add_members(s)
        for op in OPS:
            _via_api(s, op)
        base = {"model_name": "m", "kind": "api", "provider": "openai", "model": "x", "tags": ["code"],
                "credential_ref": "env:SPILLWAY_CROSS_UNUSED"}
        for dep_id, caps, budget in [
            ("tiny", {"ctx": 4}, None), ("fits", {"ctx": 5}, None), ("cool", {}, None),
            ("spent", {}, {"type": "usd", "limit_amount": 1.0, "window": "monthly"}),
            ("left", {}, {"type": "usd", "limit_amount": 10.0, "window": "daily"}),
        ]:
            _call(s, "POST", "/api/deployments", {**base, "id": dep_id, "capabilities": {**CAPS, **caps}, "budget": budget})
        t = s.control.now()
        rows = [{"ts": t, "route_name": "f1", "deployment_id": "api-a", "status": "ok", "tokens_out": (n * 37) % 1009}
                for n in range(60)]
        rows += [{"ts": t, "route_name": "f1", "deployment_id": "api-c", "status": "ok", "tokens_out": n} for n in range(4)]
        rows += [{"ts": t, "route_name": "x", "deployment_id": d, "status": "ok", "cost_usd": 1.0} for d in ("spent", "left")]
        s.control.ledger(rows)
        s.control.cooldown("cool", t + timedelta(minutes=5), "rate_limited")
        s.control.cooldown("fits", t, "rate_limited")      # 剛好到期
        before = _all_rows(db)
        for r in _call(s, "GET", "/api/routes")["routes"]:
            plan = _call(s, "POST", f"/api/routes/{r['name']}/dry-run", SAMPLE)
            want[r["name"]] = {
                "slots": [[x["number"], sorted([e["deployment"], e["unsorted"], e["estimate"]["out_p50"], e["estimate"]["out_p90"]]
                                               for e in x["entries"])] for x in plan["slots"]],
                "excluded": [[e["deployment"], e["reason"]] for e in plan["excluded"]]}
        _rust("cross_dry_run", SPILLWAY_CROSS_DB=db, SPILLWAY_CROSS_OUT=out, SPILLWAY_CROSS_NOW=DRY_NOW)
        assert s.control.now() == t, "時間必須凍結"
        assert _all_rows(db) == before
    reasons = {e[1] for v in want.values() for e in v["excluded"]}
    assert reasons == {"disabled", "mode_chat_excludes_cli", "ctx_exceeded", "cooling", "quota_exhausted"}
    assert json.loads(out.read_text(encoding="utf-8")) == want


def _all_rows(db: Path) -> list[str]:
    conn = sqlite3.connect(db)
    try:
        return list(conn.iterdump())
    finally:
        conn.close()


_CHARS = [c for c in range(0x110000) if not 0xD800 <= c < 0xE000]
_BAD_CATEGORIES = {"Cc", "Cf", "Cs", "Co", "Cn", "Zl", "Zp", "Zs"}


def _spec_group_char(c: int) -> bool:
    """spec 9.2.5 允許接在 `a` 後面的單一字元(以執行測試的 Python 的 Unicode 版本判定,與受測的 Python 版相同)。"""
    ch = chr(c)
    return ch != "/" and unicodedata.category(ch) not in _BAD_CATEGORIES and unicodedata.is_normalized("NFC", "a" + ch)


def _edges(chars: set[int]) -> list[int]:
    """每段連續碼位的頭與尾。"""
    return sorted(c for c in chars if c - 1 not in chars or c + 1 not in chars)


def test_name_characters(tmp_path: Path) -> None:
    """route 名稱的可用字元相同;群組名稱的可用字元是 Python 版的子集,多拒絕的只有會影響 NFC 的字元與附加符號。

    Python 側只經管理 API:Rust 接受的字元全部送出(每個名稱裝 199 個,回 201 表示其中每個字元都被接受)。拒絕的字元每個要一次請求:
    route 全送;群組約 95 萬個,只送每段連續範圍的頭與尾。"""
    if second_impl_cmd() is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作")
    out = tmp_path / "chars.json"
    _rust("cross_accepted_chars", SPILLWAY_CROSS_OUT=out)
    rust = {k: set(v) for k, v in json.loads(out.read_text(encoding="utf-8")).items()}

    # 只有 Rust 接受的:這個 Python 的 Unicode 版本還沒有指派的字元(Rust 標準庫的版本較新)
    spec = {c for c in _CHARS if _spec_group_char(c)}
    assert [hex(c) for c in sorted(rust["group"] - spec) if unicodedata.category(chr(c)) != "Cn"] == []
    # 會與前一字元合成的字元(正規分解的第二個字元,不含合成排除;諺文 V/T 字母)
    second = set(range(0x1161, 0x1176)) | set(range(0x11A8, 0x11C3))
    for c in _CHARS:
        d = unicodedata.decomposition(chr(c))
        if d and not d.startswith("<") and len(d.split()) == 2 and unicodedata.is_normalized("NFC", chr(c)):
            second.add(int(d.split()[1], 16))
    assert rust["group"] & second == set(), "任兩個可用字元相連都不會合成"
    assert [hex(c) for c in sorted(rust["group"]) if unicodedata.combining(chr(c))] == []
    # 只有 Python 接受的:限上述影響 NFC 的字元,以及非字母的附加符號(變體選擇符等;字母類的由 store_routes.rs 的案例涵蓋)
    extra = {c for c in spec - rust["group"] if c not in second and not unicodedata.category(chr(c)).startswith("M")}
    assert [hex(c) for c in sorted(extra)] == []

    cases = [("/api/groups", {"selector": {}}, rust["group"] & spec, _edges(set(_CHARS) - spec)),
             ("/api/routes", {"target": {"tags": _sel()}}, rust["route"], sorted(set(_CHARS) - rust["route"]))]
    wrong: list[str] = []
    with Serve(tmp_path / "home", cmd=python_cmd(), control=False) as s, s.http() as http:
        for path, body, accepted, rejected in cases:
            assert len(accepted) > 100_000 and len(rejected) > 20, path
            chars = sorted(accepted)
            names = [(201, "a" + "".join(map(chr, chars[i:i + 199]))) for i in range(0, len(chars), 199)]
            for want, name in names + [(422, "a" + chr(c)) for c in rejected]:
                got = http.post(path, json={"name": name, **body}).status_code
                if got != want:
                    wrong.append(f"{path} {ord(name[1]):#x}–{ord(name[-1]):#x}: {got},應為 {want}")
    assert wrong == []
