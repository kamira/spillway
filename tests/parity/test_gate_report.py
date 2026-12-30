"""本機閘結果彙整(CHG-20261108-01 T4;AM-11):pytest 結果 plugin、`artifacts/gate/<sha>.json` 的內容、`results.py` 的 rust 子目錄。"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path
from types import SimpleNamespace
from typing import NamedTuple

import pytest

from tests.acceptance import machine_load, results
from tests.parity import gate_report
from tests.parity.corpus import CORPUS_KEYS

REPO = Path(__file__).resolve().parents[2]
SHA = "a" * 40

INNER = """
import pytest

@pytest.fixture
def broken_setup():
    raise RuntimeError("setup")

@pytest.fixture
def broken_teardown():
    yield
    raise RuntimeError("teardown")

def test_pass(): pass
def test_fail(): assert False
def test_skip(): pytest.skip("x")
@pytest.mark.xfail
def test_xfail(): assert False
@pytest.mark.xfail
def test_xpass(): pass
def test_setup_error(broken_setup): pass
def test_teardown_error(broken_teardown): pass
@pytest.mark.parametrize("v", [1])
def test_param(v): pass
"""


def _inner_outcomes(tmp_path: Path, files: dict[str, str]) -> dict:
    root = tmp_path / "inner"
    root.mkdir()
    for name, text in files.items():
        (root / name).write_text(text, encoding="utf-8")
    out = tmp_path / "results.json"
    env = {k: v for k, v in os.environ.items() if k not in ("SPILLWAY_IMPL", "SPILLWAY_CMD", "SPILLWAY_BLACKBOX_GUARD")}
    env["PYTHONPATH"] = str(REPO)
    proc = subprocess.run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", "--rootdir", str(root), "-p", "tests.parity.gate_report",
                           f"--gate-results={out}", str(root)], cwd=root, env=env, capture_output=True, timeout=120)
    assert proc.returncode in (1, 2), proc.stdout[-1000:]      # 有失敗 1、收集錯誤 2
    return json.loads(out.read_text(encoding="utf-8"))["outcomes"]


def test_plugin_records_every_status_by_node_id(tmp_path):
    assert _inner_outcomes(tmp_path, {"test_a.py": INNER}) == {
        "test_a.py::test_pass": "passed",
        "test_a.py::test_fail": "failed",
        "test_a.py::test_skip": "skipped",
        "test_a.py::test_xfail": "xfailed",
        "test_a.py::test_xpass": "xpassed",
        "test_a.py::test_setup_error": "error",
        "test_a.py::test_teardown_error": "error",
        "test_a.py::test_param[1]": "passed",
    }


def test_plugin_records_collection_errors(tmp_path):
    assert _inner_outcomes(tmp_path, {"test_bad.py": "raise RuntimeError('x')\n"}) == {"test_bad.py": "error"}


def _pytest_part(tmp_path: Path, name: str, outcomes: dict[str, str], code: int = 0,
                 p95: dict[str, object] | None = None, load: object = None) -> gate_report.Part:
    path = tmp_path / f"{name}.json"
    path.write_text(json.dumps({"outcomes": outcomes} | ({} if p95 is None else {"p95_ms": p95})
                               | ({} if load is None else {"machine_load": load})), encoding="utf-8")
    return gate_report.Part(name, "pytest", code, 3, path)


def _behave_part(tmp_path: Path, name: str, statuses: dict[str, str], code: int = 0) -> gate_report.Part:
    path = tmp_path / f"{name}.json"
    path.write_text(json.dumps([{"location": "tests/features/a.feature:1", "status": "passed",
                                 "elements": [{"type": "scenario", "name": n, "status": s, "steps": []} for n, s in statuses.items()]}]),
                    encoding="utf-8")
    return gate_report.Part(name, "behave", code, 2, path)


def _green_parts(tmp_path: Path) -> list[gate_report.Part]:
    return [_pytest_part(tmp_path, "pytest_full", {"t.py::a": "passed", "t.py::b": "skipped"}),
            _behave_part(tmp_path, "behave_features", {"s1": "passed", "s2": "skipped"}),
            gate_report.Part("compare", "plain", 0, 1, None)]


def test_report_has_required_fields(tmp_path):
    report = gate_report.build_report(_green_parts(tmp_path), SHA, dirty=False, gap_count=0)
    assert report["git_sha"] == SHA and report["git_dirty"] is False
    assert report["result"] == "pass"
    assert report["gap_count"] == 0
    assert report["test_ids"]["first"] == {"pytest": ["t.py::a", "t.py::b"],
                                           "behave": ["tests/features/a.feature::s1", "tests/features/a.feature::s2"]}
    parts = {p["name"]: p for p in report["parts"]}
    assert parts["pytest_full"]["counts"] == {"passed": 1, "skipped": 1}
    assert parts["pytest_full"]["skipped"] == ["t.py::b"]
    assert parts["behave_features"]["skipped"] == ["tests/features/a.feature::s2"]
    assert parts["compare"]["passed"] is True


def test_report_states_no_rust_side(tmp_path):
    report = gate_report.build_report(_green_parts(tmp_path), SHA, dirty=False, gap_count=0)
    assert report["rust_side"]["exists"] is False
    assert report["implementations"]["first"]["label"] == "python"
    second = report["implementations"]["second"]
    assert "rust" not in second["label"].lower() and "mutant_wrapper" in second["label"]
    assert report["test_ids"]["second"] is None
    assert report["id_differences"]["compared"] is False


@pytest.mark.parametrize("index", [0, 1, 2])
def test_any_failing_part_fails_the_report(tmp_path, index):
    parts = _green_parts(tmp_path)
    parts[index] = parts[index]._replace(exit_code=1)
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0)
    assert report["result"] == "fail" and not report["parts"][index]["passed"]
    assert sum(p["passed"] for p in report["parts"]) == 2


@pytest.mark.parametrize("kind", ["pytest", "behave"])
def test_green_exit_without_results_is_a_failure(tmp_path, kind):
    report = gate_report.build_report([gate_report.Part("x", kind, 0, 1, tmp_path / "missing.json")], SHA, dirty=False, gap_count=0)
    assert report["result"] == "fail" and report["parts"][0]["results_present"] is False


def test_failed_ids_are_listed_without_messages(tmp_path):
    part = _pytest_part(tmp_path, "pytest_full", {"t.py::a": "failed", "t.py::b": "error", "t.py::c": "passed"}, code=1)
    report = gate_report.build_report([part], SHA, dirty=False, gap_count=0)
    assert report["parts"][0]["failed"] == ["t.py::a", "t.py::b"]


def test_registered_differences_pass_and_unregistered_fail(tmp_path):
    parts = [_pytest_part(tmp_path, "pytest_full", {"t.py::a": "passed", "t.py::only_python[1]": "passed"})]
    second = {"pytest": {"t.py::a", "t.py::only_rust"}, "behave": set()}
    registered = ["t.py::only_python", "t.py::only_rust"]
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=2, second_ids=second, registered=registered)
    assert report["id_differences"]["compared"] is True and report["id_differences"]["unregistered"] == []
    assert report["result"] == "pass"
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=2, second_ids=second, registered=["t.py::only_python"])
    assert report["id_differences"]["unregistered"] == ["t.py::only_rust"]
    assert report["result"] == "fail"


def _cli(tmp_path: Path, parts: list[gate_report.Part]) -> tuple[int, Path]:
    table = tmp_path / "parts.tsv"
    table.write_text("".join(f"{p.name}\t{p.kind}\t{p.exit_code}\t{p.seconds}\t{p.results or ''}\n" for p in parts), encoding="utf-8")
    out = tmp_path / "gate" / f"{SHA}.json"
    return gate_report.main(["--sha", SHA, "--dirty", "0", "--parts", str(table), "--out", str(out)]), out


def test_cli_writes_report_and_exit_code(tmp_path, capsys):
    from tests.parity.gaps import RUST_GAPS_FILE, load_gaps

    parts = _all_parts(tmp_path)
    parts[0] = _pytest_part(tmp_path, "pytest_full", {"t.py::a": "passed", "t.py::b": "skipped"})
    code, out = _cli(tmp_path, parts)
    assert code == 0
    report = json.loads(out.read_text(encoding="utf-8"))
    assert report["gap_count"] == len(load_gaps(RUST_GAPS_FILE))
    assert report["rust_side"]["exists"] is True
    assert "skipped:t.py::b" in capsys.readouterr().out


def test_cli_requires_every_part(tmp_path, capsys):
    """命令列一律要求 REQUIRED_PARTS(CHG-20261201-02 T10 ⑥):只有 Python 段時判失敗並列出缺段。"""
    code, out = _cli(tmp_path, _green_parts(tmp_path))
    assert code == 1 and json.loads(out.read_text(encoding="utf-8"))["result"] == "fail"
    assert "missing_part:rust_smoke" in capsys.readouterr().out


def test_cli_exit_one_when_a_part_failed(tmp_path):
    parts = _all_parts(tmp_path)
    parts[2] = parts[2]._replace(exit_code=1)
    code, out = _cli(tmp_path, parts)
    assert code == 1 and json.loads(out.read_text(encoding="utf-8"))["result"] == "fail"


def test_cli_refuses_to_write_sentinels(tmp_path):
    parts = [_pytest_part(tmp_path, "pytest_full", {f"t.py::a[{CORPUS_KEYS[0]}]": "passed"})]
    code, out = _cli(tmp_path, parts)
    assert code == 2 and not out.exists()


@pytest.mark.parametrize("impl,expected", [("python", "artifacts/m2/acceptance-results.json"),
                                           ("rust", "artifacts/m2/rust/acceptance-results.json")])
def test_acceptance_results_use_separate_directory_for_rust(tmp_path, monkeypatch, impl, expected):
    monkeypatch.setattr(results, "REPO_ROOT", tmp_path)
    monkeypatch.setenv("SPILLWAY_IMPL", impl)
    monkeypatch.setenv("SPILLWAY_CMD", "/nonexistent/spillway-impl") if impl == "rust" else monkeypatch.delenv("SPILLWAY_CMD", raising=False)
    results.record_result("k", 1)
    assert json.loads((tmp_path / expected).read_text(encoding="utf-8")) == {"k": 1}
    assert [p.relative_to(tmp_path).as_posix() for p in tmp_path.rglob("*.json")] == [expected]


# ---------------------------------------------------------------- scripts/local_gate.sh 的腳本層故障注入(不啟動 spillway)

FAKE_PYTHON = r"""#!/bin/sh
# 假的 .venv/bin/python:依模組名稱分流,行為由測試以 FAKE_* 環境變數指定
if [ "$1" = "-m" ]; then module=$2; else module=$1; fi
case "$module" in
  pytest)
    for arg in "$@"; do
      case "$arg" in --gate-results=*) out=${arg#--gate-results=} ;; esac
    done
    case "$(basename "$out" .json)" in
      pytest_full) p95=${FAKE_P95_FULL:-} ;;
      p95_retest_1) p95=${FAKE_P95_RETEST_1:-} ;;
      p95_retest_2) p95=${FAKE_P95_RETEST_2:-} ;;
      *) p95= ;;
    esac
    basename "$out" .json >>"$FAKE_LOG.order"
    ids=${FAKE_P95_IDS:-}
    case "$out" in *p95_retest_*)   # 重測只回報命令列上真的收到的 id;環境另外記下
      ids=
      for arg in "$@"; do case "$arg" in *" "*|*"
"*) ;; tests/*::*) ids="$ids $arg" ;; esac; done
      printf 'cmd=%s impl=%s ids=%s\n' "${SPILLWAY_CMD:-}" "${SPILLWAY_IMPL:-}" "$ids" >>"$FAKE_LOG.retest" ;;
    esac
    if [ -n "$p95" ]; then
      outcomes= values= loads= sep=
      for id in $ids; do
        outcomes="$outcomes$sep\"$id\": \"failed\"" values="$values$sep\"$id\": $p95" loads="$loads$sep\"$id\": {\"cpu_busy_pct\": $p95}" sep=", "
      done
      printf '{"outcomes": {%s}, "p95_ms": {%s}, "machine_load": {%s}}' "$outcomes" "$values" "$loads" >"$out"
      exit 1
    fi
    printf '{"outcomes": {"t.py::a": "passed"}}' >"$out"
    printf '%s%s\n' "${PYTEST_ADDOPTS:-}" "${PYTEST_PLUGINS:-}" >>"$FAKE_LOG"
    if [ -n "${FAKE_CHANGE:-}" ] && [ ! -e "$FAKE_LOG.changed" ]; then
      : >"$FAKE_LOG.changed"
      echo changed >>tracked.txt
    fi
    exit "${FAKE_PYTEST_EXIT:-0}"
    ;;
  behave)
    while [ $# -gt 0 ]; do
      if [ "$1" = "-o" ] && [ -z "${out:-}" ]; then out=$2; fi   # 第一個 -o 是 json(第二個是 plain 輸出)
      shift
    done
    basename "$out" .json >>"$FAKE_LOG.order"
    printf '[{"location": "tests/features/a.feature:1", "status": "passed", "elements": [{"type": "scenario", "name": "s1", "status": "passed", "steps": []}]}]' >"$out"
    ;;
  tests.parity.gate_report)
    if [ -n "${FAKE_REPORT_EXIT:-}" ]; then exit "$FAKE_REPORT_EXIT"; fi
    PYTHONPATH="$FAKE_REPO" exec "$FAKE_REAL_PYTHON" "$@"
    ;;
esac
exit 0
"""


class _GateRepo(NamedTuple):
    root: Path
    log: Path
    sha: str

    @property
    def report(self) -> Path:
        return self.root / "artifacts" / "gate" / f"{self.sha}.json"


def _git(root: Path, *args: str) -> str:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    return subprocess.run(["git", "-c", "user.name=gate", "-c", "user.email=gate@example.invalid", "-c", "commit.gpgsign=false", *args],
                          cwd=root, env=env, capture_output=True, text=True, check=True, timeout=30).stdout.strip()


@pytest.fixture
def gate_repo(tmp_path) -> _GateRepo:
    root = tmp_path / "repo"
    (root / "scripts").mkdir(parents=True)
    (root / "tests" / "blackbox").mkdir(parents=True)
    (root / ".gitignore").write_text("artifacts/\n.venv/\n", encoding="utf-8")
    (root / "tracked.txt").write_text("original\n", encoding="utf-8")
    shutil.copy2(REPO / "scripts" / "local_gate.sh", root / "scripts" / "local_gate.sh")
    shutil.copy2(REPO / "tests" / "blackbox" / "converted_roots.txt", root / "tests" / "blackbox" / "converted_roots.txt")
    _git(root, "init", "-q")
    _git(root, "add", "-A")
    _git(root, "commit", "-q", "--no-verify", "-m", "init")
    fake = root / ".venv" / "bin" / "python"
    fake.parent.mkdir(parents=True)
    fake.write_text(FAKE_PYTHON, encoding="utf-8")
    fake.chmod(0o755)
    return _GateRepo(root, tmp_path / "pytest-env.log", _git(root, "rev-parse", "HEAD"))


def _run_gate(repo: _GateRepo, **extra: str) -> subprocess.CompletedProcess:
    env = {k: v for k, v in os.environ.items() if not k.startswith(("SPILLWAY_", "PYTEST_", "GIT_", "FAKE_"))}
    env.update(FAKE_LOG=str(repo.log), FAKE_REPO=str(REPO), FAKE_REAL_PYTHON=sys.executable, SPILLWAY_PARITY_CMD_B="/bin/true")
    env.update(extra)
    return subprocess.run([str(repo.root / "scripts" / "local_gate.sh")], cwd=repo.root, env=env, capture_output=True, text=True, timeout=120)


def _gate_report(repo: _GateRepo) -> dict:
    return json.loads(repo.report.read_text(encoding="utf-8"))


def test_local_gate_green(gate_repo):
    proc = _run_gate(gate_repo, PYTEST_ADDOPTS="--ignore=x", PYTEST_PLUGINS="y")
    assert proc.returncode == 0, proc.stdout + proc.stderr
    report = _gate_report(gate_repo)
    assert report["result"] == "pass"
    assert report["git_dirty"] is False
    # 五段 pytest(full、guard、parity、cross、rust)都跑了,且都看不到呼叫端的值
    assert gate_repo.log.read_text(encoding="utf-8") == "\n" * 5
    assert report["rust_side"]["exists"] is True and report["id_differences"]["compared"] is True
    assert report["missing_parts"] == []


def test_local_gate_part_failure(gate_repo):
    proc = _run_gate(gate_repo, FAKE_PYTEST_EXIT="1")
    assert proc.returncode != 0
    assert _gate_report(gate_repo)["result"] == "fail"


def test_local_gate_removes_stale_report(gate_repo):
    gate_repo.report.parent.mkdir(parents=True)
    gate_repo.report.write_text(json.dumps({"git_sha": gate_repo.sha, "result": "pass"}), encoding="utf-8")
    proc = _run_gate(gate_repo, FAKE_REPORT_EXIT="2")
    assert proc.returncode == 2
    assert not gate_repo.report.exists()


def test_local_gate_detects_change_during_run(gate_repo):
    proc = _run_gate(gate_repo, FAKE_CHANGE="1")
    assert _gate_report(gate_repo)["git_dirty"] is True, proc.stdout + proc.stderr
    assert "dirty=true" in proc.stdout


@pytest.mark.parametrize("value", ["", "/nonexistent/spillway-rs"])
def test_local_gate_fails_without_second_implementation(gate_repo, value):
    """DIR-5 規則 5 (c):未設或找不到第二實作判失敗,不得略過(CHG-20261201-02 T10)。"""
    proc = _run_gate(gate_repo, SPILLWAY_PARITY_CMD_B=value)
    assert proc.returncode == 1, proc.stdout + proc.stderr
    assert "SPILLWAY_PARITY_CMD_B" in proc.stderr
    assert not gate_repo.report.exists()


# ---------------------------------------------------------------- CHG-20261201-02 T10:第二側與判定規則(①、⑥)


def _all_parts(tmp_path: Path, *, rust_behave: dict[str, str] | None = None,
               rust_pytest: dict[str, str] | None = None) -> list[gate_report.Part]:
    py = {"tests/blackbox/test_a.py::t": "passed", "tests/blackbox/test_harness.py::h": "passed",
          "tests/parity/test_x.py::p": "passed"}
    parts = []
    for name in gate_report.REQUIRED_PARTS:
        if name in ("compare", "rust_smoke"):
            parts.append(gate_report.Part(name, "plain", 0, 1, None))
        elif name.startswith("behave"):
            statuses = rust_behave if (rust_behave is not None and name in gate_report.RUST_PARTS) else {"s1": "passed"}
            parts.append(_behave_part(tmp_path, name, statuses))
        elif name == "pytest_rust":
            parts.append(_pytest_part(tmp_path, name, rust_pytest or {"tests/blackbox/test_a.py::t": "xfailed",
                                                                        "tests/parity/test_rust_compare.py::c": "xfailed"}))
        else:
            parts.append(_pytest_part(tmp_path, name, py))
    return parts


def test_rust_side_pairs_shared_roots_only(tmp_path):
    report = gate_report.build_report(_all_parts(tmp_path), SHA, dirty=False, gap_count=1,
                                      required=gate_report.REQUIRED_PARTS)
    assert report["result"] == "pass", report
    assert report["rust_side"]["exists"] is True
    assert report["implementations"]["second"]["label"] == "rust"
    diff = report["id_differences"]
    assert diff["compared"] is True and diff["only_first"] == [] and diff["only_second"] == []
    assert report["test_ids"]["second"]["pytest"] == ["tests/blackbox/test_a.py::t"]   # 共用根目錄外與 test_harness.py 不比


def test_unregistered_id_difference_fails(tmp_path):
    parts = _all_parts(tmp_path, rust_pytest={"tests/blackbox/test_b.py::other": "passed"})
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, required=gate_report.REQUIRED_PARTS)
    assert report["result"] == "fail"
    assert report["id_differences"]["unregistered"] == ["tests/blackbox/test_a.py::t", "tests/blackbox/test_b.py::other"]
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, required=gate_report.REQUIRED_PARTS,
                                      registered=["tests/blackbox/test_a.py", "tests/blackbox/test_b.py::other"])
    assert report["id_differences"]["unregistered"] == []


def test_expected_behave_gap_failures_do_not_fail_rust_part(tmp_path):
    parts = _all_parts(tmp_path, rust_behave={"s1": "failed"})
    sid = "tests/features/a.feature::s1"
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=1, required=gate_report.REQUIRED_PARTS,
                                      expected_behave=[sid])
    assert report["result"] == "pass", report
    rust = {p["name"]: p for p in report["parts"]}["behave_rust"]
    assert rust["failed"] == [] and rust["expected_failures"] == [sid]
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, required=gate_report.REQUIRED_PARTS)
    assert report["result"] == "fail", "不在差距清單的失敗必須判失敗"


def test_missing_required_part_fails(tmp_path):
    parts = [p for p in _all_parts(tmp_path) if p.name != "behave_skeleton_rust"]
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, required=gate_report.REQUIRED_PARTS)
    assert report["result"] == "fail" and report["missing_parts"] == ["behave_skeleton_rust"]


def test_failed_list_fails_part_even_with_exit_zero(tmp_path):
    part = _pytest_part(tmp_path, "pytest_full", {"t.py::a": "passed", "t.py::b": "failed"}, code=0)
    report = gate_report.build_report([part], SHA, dirty=False, gap_count=0)
    assert report["parts"][0]["passed"] is False and report["result"] == "fail"


def test_all_skipped_pytest_part_fails(tmp_path):
    part = _pytest_part(tmp_path, "pytest_cross", {"t.py::a": "skipped", "t.py::b": "skipped"})
    report = gate_report.build_report([part], SHA, dirty=False, gap_count=0)
    entry = report["parts"][0]
    assert entry["all_skipped"] is True and entry["passed"] is False
    assert entry["skipped"] == ["t.py::a", "t.py::b"]


def test_plugin_records_module_level_skip(tmp_path):
    outcomes = _inner_outcomes(tmp_path, {
        "test_mod.py": "import pytest\npytest.skip('m', allow_module_level=True)\ndef test_x(): pass\n",
        "test_other.py": "def test_y(): assert False\n",
    })
    assert outcomes == {"test_mod.py": "skipped", "test_other.py::test_y": "failed"}


def test_rust_behave_part_drops_not_applicable_scenarios(tmp_path):
    """Rust 下不適用的情境已由 behave_gate 移除,報告也不列為失敗(CHG-20261201-02 T10)。"""
    parts = _all_parts(tmp_path, rust_behave={"s1": "failed"})
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, required=gate_report.REQUIRED_PARTS,
                                      deselected_behave=["tests/features/a.feature::s1"],
                                      registered=["tests/features/a.feature::s1"])
    rust = {p["name"]: p for p in report["parts"]}["behave_rust"]
    assert rust["failed"] == [] and rust["total"] == 0


# ---------------------------------------------------------------- 環境限制(CHG-20261202-01 決策 3 選項 A)

P95_IDS = ("tests/acceptance/test_nfr1_dry_run_p95.py::test_nfr1_routing_decision_p95_under_20ms",
           "tests/acceptance/test_nfr1_dry_run_p95.py::test_nfr1_task_route_with_cli_members_p95_under_20ms",
           "tests/acceptance/test_ac07_dry_run_p95.py::test_ac07_dry_run_p95_under_20ms")


CAP = 35.0
CAPS = {i: CAP for i in P95_IDS}


def _limit_parts(tmp_path: Path, extra: dict[str, str] | None = None, statuses: str = "failed",
                 p95: dict[str, object] | None = None) -> list[gate_report.Part]:
    outcomes = {i: statuses for i in P95_IDS} | {"t.py::a": "passed"} | (extra or {})
    return [_pytest_part(tmp_path, "pytest_full", outcomes, code=1, p95={i: 24.0 for i in P95_IDS} if p95 is None else p95)]


def test_env_limited_failures_do_not_fail_python_part(tmp_path):
    report = gate_report.build_report(_limit_parts(tmp_path), SHA, dirty=False, gap_count=0, env_limited=CAPS)
    assert report["result"] == "pass", report
    part = report["parts"][0]
    assert part["passed"] is True and part["failed"] == []
    assert part["env_limited_failures"] == sorted(P95_IDS)


def test_env_limits_not_applied_off_wsl(tmp_path):
    """未偵測到 WSL 時清單是空的:同樣的失敗照常判失敗。"""
    report = gate_report.build_report(_limit_parts(tmp_path), SHA, dirty=False, gap_count=0)
    assert report["result"] == "fail" and report["parts"][0]["failed"] == sorted(P95_IDS)


def test_env_limits_do_not_hide_other_failures(tmp_path):
    parts = _limit_parts(tmp_path, {"t.py::other": "failed"})
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)
    assert report["result"] == "fail" and report["parts"][0]["failed"] == ["t.py::other"]


def test_env_limits_cover_only_failed_not_error(tmp_path):
    """setup/teardown 的 error 不是量測未達標(例如 serve 起不來),不算環境限制。"""
    report = gate_report.build_report(_limit_parts(tmp_path, statuses="error"), SHA, dirty=False, gap_count=0,
                                      env_limited=CAPS)
    assert report["result"] == "fail" and report["parts"][0]["failed"] == sorted(P95_IDS)


@pytest.mark.parametrize("code", [2, 3, 4, 5])
def test_env_limits_accept_only_pytest_exit_one(tmp_path, code):
    parts = [_limit_parts(tmp_path)[0]._replace(exit_code=code)]
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)
    assert report["result"] == "fail"


def test_env_limits_do_not_apply_to_rust_side(tmp_path):
    rust = {i: "failed" for i in P95_IDS}
    parts = _all_parts(tmp_path, rust_pytest=rust)
    # 附上未超過上限的 P95,確保是因為 Rust 側不適用才判失敗,不是因為沒有量測值(CHG-20261229-01)
    parts = [_pytest_part(tmp_path, p.name, rust, p95={i: 24.0 for i in P95_IDS}) if p.name == "pytest_rust" else p
             for p in parts]
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, required=gate_report.REQUIRED_PARTS,
                                      env_limited=CAPS, registered=list(P95_IDS) + ["tests/blackbox/test_a.py::t"])
    entry = {p["name"]: p for p in report["parts"]}["pytest_rust"]
    assert entry["failed"] == sorted(P95_IDS) and entry["env_limited_failures"] == []


def test_env_limit_passing_test_is_just_passed(tmp_path):
    """門檻不變:在 WSL 上若達標就是一般的 passed,不需要任何處理。"""
    report = gate_report.build_report(_limit_parts(tmp_path, statuses="passed")[:1], SHA, dirty=False, gap_count=0,
                                      env_limited=CAPS)
    assert report["parts"][0]["env_limited_failures"] == []


def test_env_limits_file_lists_exactly_the_three_p95_tests():
    limits = gate_report.load_env_limits(gate_report.ENV_LIMITS_FILE)
    assert sorted(x.id for x in limits) == sorted(P95_IDS)
    assert {x.platform for x in limits} == {"wsl"}
    for x in limits:
        file, name = x.id.split("::")
        assert f"def {name}(" in (REPO / file).read_text(encoding="utf-8"), x.id
    assert {x.max_p95_ms for x in limits} == {35}, "上限由擁有者決定(CHG-20261229-01 決策 1)"


@pytest.mark.parametrize("body", [
    '[[limit]]\nid = "t.py::a"\nplatform = "macos"\nreason = "r"\nsince = "CHG-1"\nresult_key = "k"\nmax_p95_ms = 35\n',
    '[[limit]]\nid = "t.py"\nplatform = "wsl"\nreason = "r"\nsince = "CHG-1"\nresult_key = "k"\nmax_p95_ms = 35\n',
    '[[limit]]\nid = "t.py::a*"\nplatform = "wsl"\nreason = "r"\nsince = "CHG-1"\nresult_key = "k"\nmax_p95_ms = 35\n',
    '[[limit]]\nid = "t.py::a"\nplatform = "wsl"\nreason = ""\nsince = "CHG-1"\nresult_key = "k"\nmax_p95_ms = 35\n',
    '[[limit]]\nid = "t.py::a"\nplatform = "wsl"\nreason = "r"\nsince = "CHG-1"\nresult_key = "k"\nmax_p95_ms = 35\nextra = 1\n',
    '[[limit]]\nid = "t.py::a"\nplatform = "wsl"\nreason = "r"\nsince = "CHG-1"\nresult_key = "k"\nmax_p95_ms = 35\n' * 2,
])
def test_env_limits_file_rejects_bad_entries(tmp_path, body):
    path = tmp_path / "env_limits.toml"
    path.write_text(body, encoding="utf-8")
    with pytest.raises(ValueError):
        gate_report.load_env_limits(path)


@pytest.mark.parametrize("text,expected", [("6.18.54.1-microsoft-standard-WSL2\n", "wsl"),
                                           ("6.8.0-49-generic\n", "linux"), (None, "other")])
def test_detect_platform(tmp_path, text, expected):
    path = tmp_path / "osrelease"
    if text is not None:
        path.write_text(text, encoding="utf-8")
    assert gate_report.detect_platform(path) == expected


def test_cli_applies_env_limits_on_wsl_and_reports_p95(tmp_path, monkeypatch, capsys):
    results_file = tmp_path / "acceptance-results.json"
    results_file.write_text(json.dumps({"nfr1_ac07_dry_run": {"http": {"p95_ms": 25.4, "p50_ms": 21.0}, "candidates": 98},
                                        "nfr1_task_route_dry_run": {"http": {"p95_ms": 28.1}}}), encoding="utf-8")
    monkeypatch.setattr(gate_report, "ACCEPTANCE_RESULTS", results_file)
    parts = _all_parts(tmp_path)
    parts[0] = _limit_parts(tmp_path)[0]
    monkeypatch.setattr(gate_report, "detect_platform", lambda path=None: "wsl")
    code, out = _cli(tmp_path, parts)
    report = json.loads(out.read_text(encoding="utf-8"))
    assert code == 0, report
    env = report["environment"]
    assert env["platform"] == "wsl" and sorted(env["env_limits_applied"]) == sorted(P95_IDS)
    assert env["measurements"] == {"nfr1_ac07_dry_run": {"p95_ms": 25.4, "p50_ms": 21.0},
                                   "nfr1_task_route_dry_run": {"p95_ms": 28.1}}
    printed = capsys.readouterr().out
    assert f"env_limited:{P95_IDS[0]}" in printed and "p95_ms=25.4" in printed
    monkeypatch.setattr(gate_report, "detect_platform", lambda path=None: "linux")
    code, out = _cli(tmp_path, parts)
    assert code == 1 and json.loads(out.read_text(encoding="utf-8"))["environment"]["env_limits_applied"] == []


# ---------------------------------------------------------------- P95 上限與重測(CHG-20261229-01)

TASK_ID = P95_IDS[1]


def _over(tmp_path: Path, *retests: object, first: float = 59.5) -> dict:
    """pytest_full 段的 task route 為 `first`,其餘未超過;`retests` 為各次重測的 P95(或結果字串)。"""
    parts = _limit_parts(tmp_path, p95={i: 24.0 for i in P95_IDS} | {TASK_ID: first})
    for n, value in enumerate(retests, 1):
        name = f"p95_retest_{n}"
        if isinstance(value, str):
            parts.append(_pytest_part(tmp_path, name, {TASK_ID: value}, code=0 if value == "passed" else 1))
        else:
            parts.append(_pytest_part(tmp_path, name, {TASK_ID: "failed"}, code=1, p95={TASK_ID: value}))
    return gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)


def test_p95_over_limit_without_retest_fails(tmp_path):
    report = _over(tmp_path)
    assert report["result"] == "fail"
    assert report["parts"][0]["failed"] == [TASK_ID]


def test_p95_equal_to_limit_is_accepted(tmp_path):
    report = _over(tmp_path, first=CAP)
    assert report["result"] == "pass" and report["environment"]["p95_over_limit"] == []


@pytest.mark.parametrize("retests", [(24.1,), (CAP,), (41.0, 24.1), ("passed",)])
def test_p95_back_under_limit_passes_with_warning(tmp_path, retests):
    report = _over(tmp_path, *retests)
    assert report["result"] == "pass", report
    first = report["environment"]["p95_over_limit"][0]
    assert first == {"part": "pytest_full", "id": TASK_ID, "p95_ms": 59.5, "max_p95_ms": CAP, "cleared_by_retest": True}
    assert report["environment"]["p95_by_part"]["pytest_full"][TASK_ID] == 59.5


def test_p95_over_limit_in_every_retest_fails(tmp_path):
    report = _over(tmp_path, 41.0, 35.1)
    assert report["result"] == "fail"
    assert [x["p95_ms"] for x in report["environment"]["p95_over_limit"]] == [59.5, 41.0, 35.1]
    assert not any(x["cleared_by_retest"] for x in report["environment"]["p95_over_limit"])


def test_p95_retest_of_another_test_does_not_clear(tmp_path):
    parts = _limit_parts(tmp_path, p95={i: 24.0 for i in P95_IDS} | {TASK_ID: 59.5})
    parts.append(_pytest_part(tmp_path, "p95_retest_1", {P95_IDS[0]: "failed"}, code=1, p95={P95_IDS[0]: 24.0}))
    assert gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)["result"] == "fail"


def test_p95_other_part_within_limit_does_not_clear(tmp_path):
    """只有重測能解除:另一段正常不代表超過的那段是短暫負載。"""
    parts = _limit_parts(tmp_path, p95={i: 24.0 for i in P95_IDS} | {TASK_ID: 59.5})
    parts.append(_pytest_part(tmp_path, "pytest_guard", {TASK_ID: "failed"}, code=1, p95={TASK_ID: 24.0}))
    assert gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)["result"] == "fail"


@pytest.mark.parametrize("status", ["failed", "error", "skipped"])
def test_p95_retest_without_measurement_does_not_clear(tmp_path, status):
    report = _over(tmp_path, status)
    assert report["result"] == "fail"
    assert [x["cleared_by_retest"] for x in report["environment"]["p95_over_limit"]] == [False]


def test_p95_retest_clears_each_test_separately(tmp_path):
    """同一次重測中一項正常、一項 skipped:重測段本身不算失敗,但 skipped 的那項沒有解除。"""
    parts = _limit_parts(tmp_path, p95={P95_IDS[0]: 59.5, P95_IDS[1]: 59.5, P95_IDS[2]: 24.0})
    parts.append(_pytest_part(tmp_path, "p95_retest_1", {P95_IDS[0]: "failed", P95_IDS[1]: "skipped"}, code=1,
                              p95={P95_IDS[0]: 24.0}))
    assert gate_report.retest_ids(parts, CAPS) == [P95_IDS[1]]
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)
    assert report["result"] == "fail" and report["parts"][0]["failed"] == [P95_IDS[1]]


def test_p95_failure_is_attributed_to_the_part_that_exceeded(tmp_path):
    parts = _limit_parts(tmp_path)
    parts.append(_pytest_part(tmp_path, "pytest_guard", {TASK_ID: "failed"}, code=1, p95={TASK_ID: 59.5}))
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)
    assert report["result"] == "fail"
    assert {p["name"]: p["failed"] for p in report["parts"]} == {"pytest_full": [], "pytest_guard": [TASK_ID]}


def test_report_lists_max_p95_even_when_nothing_exceeds(tmp_path):
    report = gate_report.build_report(_limit_parts(tmp_path), SHA, dirty=False, gap_count=0, env_limited=CAPS)
    assert report["environment"]["max_p95_ms"] == CAPS


def test_p95_retest_failing_for_another_reason_fails_even_if_next_is_fine(tmp_path):
    report = _over(tmp_path, "failed", 24.0)
    assert report["result"] == "fail"
    assert {p["name"]: p["failed"] for p in report["parts"]}["p95_retest_1"] == [TASK_ID]


@pytest.mark.parametrize("p95", [{}, {TASK_ID: None}, {TASK_ID: "24"}, {TASK_ID: True}, {TASK_ID: float("nan")}])
def test_env_limited_failure_without_measurement_fails(tmp_path, p95):
    """沒有量到 P95 就失敗(例如 HTTP 500)不是環境限制(決策 3)。"""
    parts = _limit_parts(tmp_path, p95={i: 24.0 for i in P95_IDS if i != TASK_ID} | p95)
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)
    assert report["result"] == "fail" and report["parts"][0]["failed"] == [TASK_ID]
    assert gate_report.retest_ids(parts, CAPS) == []


def test_retest_ids_lists_only_uncleared_over_limit(tmp_path):
    parts = _limit_parts(tmp_path, p95={P95_IDS[0]: 24.0, P95_IDS[1]: 59.5, P95_IDS[2]: 36.0})
    assert gate_report.retest_ids(parts, CAPS) == sorted(P95_IDS[1:])
    parts.append(_pytest_part(tmp_path, "p95_retest_1", {i: "failed" for i in P95_IDS[1:]}, code=1,
                              p95={P95_IDS[1]: 24.0, P95_IDS[2]: 36.0}))
    assert gate_report.retest_ids(parts, CAPS) == [P95_IDS[2]]


def test_retest_ids_ignores_rust_side(tmp_path):
    parts = [_pytest_part(tmp_path, "pytest_rust", {TASK_ID: "failed"}, code=1, p95={TASK_ID: 99.0})]
    assert gate_report.retest_ids(parts, CAPS) == []


@pytest.mark.parametrize("platform,expected", [("wsl", f"{TASK_ID}\n"), ("linux", "")])
def test_cli_lists_retests(tmp_path, monkeypatch, capsys, platform, expected):
    monkeypatch.setattr(gate_report, "detect_platform", lambda path=None: platform)
    part = _limit_parts(tmp_path, p95={i: 24.0 for i in P95_IDS} | {TASK_ID: 59.5})[0]
    table = tmp_path / "parts.tsv"
    table.write_text(f"{part.name}\t{part.kind}\t{part.exit_code}\t{part.seconds}\t{part.results}\n", encoding="utf-8")
    assert gate_report.main(["--list-retests", "--parts", str(table)]) == 0
    assert capsys.readouterr().out == expected


def test_summary_prints_p95_of_each_part_and_warning(tmp_path, capsys):
    gate_report._print_summary(_over(tmp_path, 24.1))
    printed = capsys.readouterr().out
    assert f"p95:pytest_full p95_ms=59.5 {TASK_ID}" in printed
    assert f"p95:p95_retest_1 p95_ms=24.1 {TASK_ID}" in printed
    assert f"warning:p95_over_limit part=pytest_full p95_ms=59.5 max_p95_ms=35.0 cleared_by_retest=true {TASK_ID}" in printed


@pytest.mark.parametrize("value", ["0", "-1", '"35"', "true", "nan", "inf", None])
def test_env_limits_file_rejects_bad_max_p95(tmp_path, value):
    path = tmp_path / "env_limits.toml"
    path.write_text('[[limit]]\nid = "t.py::a"\nplatform = "wsl"\nreason = "r"\nsince = "CHG-1"\nresult_key = "k"\n'
                    + ("" if value is None else f"max_p95_ms = {value}\n"), encoding="utf-8")
    with pytest.raises(ValueError):
        gate_report.load_env_limits(path)


def test_plugin_records_p95_property(tmp_path):
    (tmp_path / "test_p.py").write_text(
        "def test_measured(record_property):\n    record_property('p95_ms', 24.5)\n    assert False\n"
        "def test_plain(record_property):\n    record_property('other', 1)\n", encoding="utf-8")
    out = tmp_path / "out.json"
    subprocess.run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", "-p", "tests.parity.gate_report",
                    f"--gate-results={out}", "--rootdir", str(tmp_path), str(tmp_path / "test_p.py")],
                   cwd=REPO, capture_output=True, text=True, timeout=120)
    data = json.loads(out.read_text(encoding="utf-8"))
    assert {k.split("::")[1]: v for k, v in data["p95_ms"].items()} == {"test_measured": 24.5}


@pytest.mark.parametrize("test_id", P95_IDS)
def test_p95_tests_attach_measurement_right_before_threshold(test_id):
    """附上量測值的下一行就是門檻比對:其他斷言失敗時沒有量測值,不會被當成環境限制。"""
    file, name = test_id.split("::")
    body = (REPO / file).read_text(encoding="utf-8").split(f"def {name}(")[1].split("\ndef ")[0].rstrip().splitlines()
    assert body[-2].strip() == 'record_property("p95_ms", m["http"]["p95_ms"])'
    assert body[-1].strip() == 'assert m["http"]["p95_ms"] < DRY_RUN_P95_LIMIT_MS, m'


needs_wsl = pytest.mark.skipif(gate_report.detect_platform() != "wsl", reason="環境限制只在 WSL 套用")


def _lines(repo: _GateRepo, suffix: str) -> list[str]:
    path = Path(f"{repo.log}.{suffix}")
    return path.read_text(encoding="utf-8").splitlines() if path.exists() else []


@needs_wsl
@pytest.mark.parametrize("values,code,runs", [
    (("24.0", "", ""), 0, []),
    (("59.5", "24.0", ""), 0, ["p95_retest_1"]),
    (("59.5", "41.0", "24.0"), 0, ["p95_retest_1", "p95_retest_2"]),
    (("59.5", "41.0", "36.0"), 1, ["p95_retest_1", "p95_retest_2"]),
])
def test_local_gate_retests_p95_over_limit(gate_repo, values, code, runs):
    """AC-7 與 NFR-1 共用量測,超過時一定同時有兩個 id。重測在全部段落之後、不帶 Rust 側的環境。"""
    ids = sorted([P95_IDS[0], P95_IDS[2]])
    proc = _run_gate(gate_repo, FAKE_P95_IDS=" ".join(ids), FAKE_P95_FULL=values[0], FAKE_P95_RETEST_1=values[1],
                     FAKE_P95_RETEST_2=values[2])
    assert proc.returncode == code, proc.stdout + proc.stderr
    order = _lines(gate_repo, "order")
    assert order[-1 - len(runs)] == "behave_skeleton_rust" and order[len(order) - len(runs):] == runs
    assert _lines(gate_repo, "retest") == [f"cmd= impl= ids= {ids[0]} {ids[1]}"] * len(runs)
    assert _gate_report(gate_repo)["result"] == ("pass" if code == 0 else "fail")


# ---------------------------------------------------------------- 量測 P95 時的機器負載(CHG-20261230-01)

def _proc(root: Path, name: str, **files: str | None) -> Path:
    """假的 `/proc`;值為 None 的檔案不建立。"""
    contents = {"uptime": "1000.50 9000.00\n", "loadavg": "1.50 0.75 0.25 2/700 1234\n",
                "stat": "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 100 0 50 800 50 0 0 0 0 0\nprocs_running 1\n",
                "meminfo": "MemTotal:       14311300 kB\nMemAvailable:   10485760 kB\n",
                "cpu": "some avg10=0.00 avg60=0.00 avg300=0.00 total=5000\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=9\n",
                "io": "some avg10=0.00 avg60=0.00 avg300=0.00 total=1000\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=9\n",
                "memory": "some avg10=0.00 avg60=0.00 avg300=0.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"} | files
    proc = root / name
    (proc / "pressure").mkdir(parents=True)
    for key, text in contents.items():
        if text is not None:
            (proc / "pressure" / key if key in ("cpu", "io", "memory") else proc / key).write_text(text, encoding="utf-8")
    return proc


def _measured(tmp_path: Path, before: dict[str, str | None], after: dict[str, str | None]) -> dict:
    return machine_load.between(machine_load.snapshot(_proc(tmp_path, "before", **before)),
                                machine_load.snapshot(_proc(tmp_path, "after", **after)))


def test_machine_load_computes_numbers_from_proc(tmp_path, monkeypatch):
    """累計值(CPU 時間、停頓時間)取前後的差,其餘取量測開始時的值。"""
    unix, monotonic = iter([1_800_000_000.25, 1_800_000_020.25]), iter([50.0, 70.5])
    # 只換這個模組看到的 `time`:改全域的時鐘會讓同一行程裡常駐的假上游執行緒中止
    monkeypatch.setattr(machine_load, "time", SimpleNamespace(time=lambda: next(unix), monotonic=lambda: next(monotonic)))
    time.monotonic()   # 若又改到全域時鐘,這裡會多取走一個值,下面的 elapsed_s 就不對
    load = _measured(tmp_path, {}, {
        "loadavg": "2.25 1.00 0.30 2/700 1234\n", "uptime": "1020.50 9300.00\n",
        "stat": "cpu  220 10 80 1040 90 0 0 10 70 0\n", "meminfo": "MemAvailable: 1024 kB\n",
        "cpu": "some avg10=0.00 avg60=0.00 avg300=0.00 total=255000\n",
        "io": "some avg10=0.00 avg60=0.00 avg300=0.00 total=3500\n"})
    assert load.pop("cpu_count") == os.cpu_count()
    # CPU 差:user 120、nice 10、system 30、idle 240、iowait 40、steal 10,共 450;guest 70 已含在 user 內,不重複計
    assert load == {"started_unix_s": 1_800_000_000.25, "elapsed_s": 20.5, "uptime_s": 1000.5, "load1_before": 1.5, "load5_before": 0.75, "load1_after": 2.25,
                    "cpu_busy_pct": 37.8, "cpu_iowait_pct": 8.9, "mem_available_mb": 10240.0,
                    "stall_cpu_ms": 250.0, "stall_io_ms": 2.5, "stall_memory_ms": 0.0}


def test_machine_load_fields_are_all_produced(tmp_path):
    """報告只收 `FIELDS`:兩邊不一致時,會有數字悄悄消失。"""
    assert set(_measured(tmp_path, {}, {"stat": "cpu  200 0 50 900 50 0 0 0 0 0\n"})) == set(machine_load.FIELDS)


@pytest.mark.parametrize("broken,missing", [
    ({"cpu": None, "io": None, "memory": None}, {"stall_cpu_ms", "stall_io_ms", "stall_memory_ms"}),
    ({"loadavg": ""}, {"load1_before", "load5_before", "load1_after"}),
    ({"uptime": "x y\n"}, {"uptime_s"}),
    ({"stat": "intr 5\n"}, {"cpu_busy_pct", "cpu_iowait_pct"}),
    ({"stat": "cpu  1 2\n"}, {"cpu_busy_pct", "cpu_iowait_pct"}),
    ({"meminfo": "MemTotal: 5 kB\n"}, {"mem_available_mb"}),
    ({"io": "full total=9\n"}, {"stall_io_ms"}),
    ({"io": f"some total={'9' * 400}\n"}, {"stall_io_ms"}),
])
def test_machine_load_omits_unreadable_values(tmp_path, broken, missing):
    """讀不到或格式不對時只少那些欄位,不丟例外:負載紀錄不得使 P95 測試失敗。"""
    good = {"stat": "cpu  200 0 50 900 50 0 0 0 0 0\n"}
    assert set(machine_load.FIELDS) - set(_measured(tmp_path, broken, good | broken)) == missing


def test_machine_load_omits_values_missing_only_after(tmp_path):
    lost = {"stat": None, "cpu": None, "io": None, "memory": None}
    assert set(machine_load.FIELDS) - set(_measured(tmp_path, {}, lost)) == {
        "cpu_busy_pct", "cpu_iowait_pct", "stall_cpu_ms", "stall_io_ms", "stall_memory_ms"}


def test_machine_load_without_elapsed_cpu_ticks(tmp_path):
    """前後的 CPU 時間相同時沒有百分比可算,不得除以 0。"""
    assert set(machine_load.FIELDS) - set(_measured(tmp_path, {}, {})) == {"cpu_busy_pct", "cpu_iowait_pct"}


def test_machine_load_without_proc(tmp_path):
    none = machine_load.snapshot(tmp_path / "nonexistent")
    assert set(machine_load.between(none, none)) == {"started_unix_s", "elapsed_s", "cpu_count"}


@pytest.mark.parametrize("file", ["tests/acceptance/perf.py", "tests/acceptance/test_nfr1_dry_run_p95.py"])
def test_machine_load_is_read_right_around_the_timed_loop(file):
    """緊貼計時迴圈的前後,迴圈內不讀:不影響計時,數字也不含種子資料與暖機。"""
    lines = (REPO / file).read_text(encoding="utf-8").splitlines()
    start = next(i for i, x in enumerate(lines) if x.strip() == "for _ in range(DRY_RUN_COUNT):")
    indent = len(lines[start]) - len(lines[start].lstrip())
    end = next(i for i in range(start + 1, len(lines)) if len(lines[i]) - len(lines[i].lstrip()) <= indent)
    assert lines[start - 1].strip() == "before = machine_load.snapshot()"
    assert lines[end].strip() == "load = machine_load.between(before, machine_load.snapshot())"
    assert "machine_load" not in "".join(lines[start:end])
    assert sum('{"http": summary(http), "load": load, ' in x for x in lines) == 1   # 量到的負載真的交給測試


@pytest.mark.parametrize("test_id", P95_IDS)
def test_p95_tests_attach_machine_load(test_id):
    file, name = test_id.split("::")
    body = (REPO / file).read_text(encoding="utf-8").split(f"def {name}(")[1].split("\ndef ")[0].rstrip().splitlines()
    assert body[-3].strip() == 'record_property("machine_load", m["load"])'


def test_plugin_records_machine_load_property(tmp_path):
    (tmp_path / "test_p.py").write_text(
        "def test_measured(record_property):\n    record_property('machine_load', {'load1_before': 1.5})\n    assert False\n"
        "def test_plain(): pass\n", encoding="utf-8")
    out = tmp_path / "out.json"
    subprocess.run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", "-p", "tests.parity.gate_report",
                    f"--gate-results={out}", "--rootdir", str(tmp_path), str(tmp_path / "test_p.py")],
                   cwd=REPO, capture_output=True, text=True, timeout=120)
    data = json.loads(out.read_text(encoding="utf-8"))
    assert {k.split("::")[1]: v for k, v in data["machine_load"].items()} == {"test_measured": {"load1_before": 1.5}}


def test_report_lists_load_of_each_part_including_retest(tmp_path, capsys):
    parts = [_pytest_part(tmp_path, "pytest_full", {TASK_ID: "failed"}, code=1, p95={TASK_ID: 59.5},
                          load={TASK_ID: {"load1_before": 9.5, "cpu_busy_pct": 80.0}}),
             _pytest_part(tmp_path, "pytest_guard", {TASK_ID: "failed"}, code=1, p95={TASK_ID: 24.0},
                          load={TASK_ID: {"load1_before": 2.5}}),
             _pytest_part(tmp_path, "pytest_rust", {TASK_ID: "xfailed"}, load={TASK_ID: {"load1_before": 3.5}}),
             _pytest_part(tmp_path, "p95_retest_1", {TASK_ID: "failed"}, code=1, p95={TASK_ID: 24.0},
                          load={TASK_ID: {"load1_before": 0.5}})]
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)
    assert report["environment"]["load_by_part"] == {
        "pytest_full": {TASK_ID: {"load1_before": 9.5, "cpu_busy_pct": 80.0}}, "pytest_guard": {TASK_ID: {"load1_before": 2.5}},
        "pytest_rust": {TASK_ID: {"load1_before": 3.5}}, "p95_retest_1": {TASK_ID: {"load1_before": 0.5}}}
    gate_report._print_summary(report)
    printed = capsys.readouterr().out.splitlines()
    assert f"load:pytest_full cpu_busy_pct=80.0 load1_before=9.5 {TASK_ID}" in printed
    assert f"load:p95_retest_1 load1_before=0.5 {TASK_ID}" in printed


def test_report_keeps_only_known_numeric_load_fields(tmp_path):
    """報告只有數字(15.10.4):不認得的欄位、字串與非有限數字一律丟棄。"""
    load = {TASK_ID: {"load1_before": 1.5, "hostname": 7, "load5_before": "secret", "load1_after": float("nan"), "uptime_s": True,
                      "elapsed_s": 10 ** 400},
            "t.py::text": "secret", "t.py::empty": {"other": 1}}
    report = gate_report.build_report([_pytest_part(tmp_path, "pytest_full", {"t.py::a": "passed"}, load=load)],
                                      SHA, dirty=False, gap_count=0)
    assert report["environment"]["load_by_part"] == {"pytest_full": {TASK_ID: {"load1_before": 1.5}}}


@pytest.mark.parametrize("load", [None, {}, [], "x", {TASK_ID: {"load1_before": 999.0, "cpu_busy_pct": 100.0}}])
@pytest.mark.parametrize("p95,result", [(24.0, "pass"), (59.5, "fail")])
def test_load_never_changes_the_verdict(tmp_path, load, p95, result):
    parts = [_pytest_part(tmp_path, "pytest_full", {TASK_ID: "failed"}, code=1, p95={TASK_ID: p95}, load=load)]
    report = gate_report.build_report(parts, SHA, dirty=False, gap_count=0, env_limited=CAPS)
    assert report["result"] == result and "load_by_part" in report["environment"]
    assert gate_report.retest_ids(parts, CAPS) == ([TASK_ID] if result == "fail" else [])


@needs_wsl
def test_local_gate_reports_load_of_retest(gate_repo):
    proc = _run_gate(gate_repo, FAKE_P95_IDS=TASK_ID, FAKE_P95_FULL="59.5", FAKE_P95_RETEST_1="24.0")
    assert proc.returncode == 0, proc.stdout + proc.stderr
    assert _gate_report(gate_repo)["environment"]["load_by_part"] == {
        "pytest_full": {TASK_ID: {"cpu_busy_pct": 59.5}}, "p95_retest_1": {TASK_ID: {"cpu_busy_pct": 24.0}}}
