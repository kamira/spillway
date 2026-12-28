"""runner 的啟動失敗訊息與埠一致(CHG-20261228-01;spec 15.10.4)。"""
from __future__ import annotations

import socket
import sys
import traceback

import pytest

from tests.blackbox import harness
from tests.parity.corpus import CORPUS_KEYS, SCENARIOS
from tests.parity.normalize import compare_captures
from tests.parity.runner import RunnerError, run_scenario

SCENARIO = next(s for s in SCENARIOS if s.name == "json_body")


def _failing(tmp_path, message: str, code: int) -> list[str]:
    """印出 `message`、語料金鑰與形似 token 的字串後結束的假 serve。"""
    script = tmp_path / "failing.py"
    script.write_text(f"import sys\nsys.stderr.write({message + ' ' + ' '.join(CORPUS_KEYS)!r} + '\\n')\nsys.exit({code})\n",
                      encoding="utf-8")
    return [sys.executable, str(script)]


@pytest.mark.parametrize("message, code, expected", [
    ("boom", 3, "提前結束(結束碼 3)"),
    ("spillway: 無法綁定 127.0.0.1:1(Address already in use)", 1, "提前結束(結束碼 1;埠被占用)"),
], ids=["other", "port-in-use"])
def test_early_exit_keeps_kind_and_code_without_secrets(tmp_path, message, code, expected):
    with pytest.raises(RunnerError) as e:
        run_scenario(SCENARIO, _failing(tmp_path, message, code))
    assert str(e.value) == f"json_body: serve 無法啟動:{expected}"
    shown = "".join(traceback.format_exception(e.value))
    assert not any(k in shown for k in CORPUS_KEYS)


@pytest.mark.parametrize("exc, expected", [
    (lambda: harness.ServeStartError("x " + CORPUS_KEYS[0], kind="timeout", timeout=60.0), "逾時(60 秒內未就緒)"),
    (lambda: OSError("x " + CORPUS_KEYS[0]), "OSError"),
], ids=["timeout", "other-exception"])
def test_timeout_and_other_exceptions(monkeypatch, exc, expected):
    def fail(self, **kw):
        raise exc()

    monkeypatch.setattr(harness.Serve, "start", fail)
    with pytest.raises(RunnerError) as e:
        run_scenario(SCENARIO)
    assert str(e.value) == f"json_body: serve 無法啟動:{expected}"
    assert not any(k in "".join(traceback.format_exception(e.value)) for k in CORPUS_KEYS)


def test_capture_port_follows_the_replaced_port(monkeypatch):
    """`Capture.port` 是正規化的依據:換埠後仍要等於 serve 實際的埠,與另一側比對才會一致。"""
    real = harness.reserve_port
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as busy:
        busy.bind(("127.0.0.1", 0))
        busy.listen()
        taken = busy.getsockname()[1]
        first = [(taken, None)]
        monkeypatch.setattr(harness, "reserve_port", lambda: first.pop() if first else real())
        scenario = next(s for s in SCENARIOS if any(getattr(x, "path", "") == "/api/settings" for x in s.steps))
        a = run_scenario(scenario)
    assert not first and a.port != taken
    report = compare_captures(a, run_scenario(scenario))
    assert report.ok, report.text()
