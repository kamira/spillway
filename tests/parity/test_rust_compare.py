"""Python 對第二實作的語料比對(CHG-20261201-02 T10;DIR-5 規則 5;spec 15)。不 import spillway。

第一側固定是 Python 版(harness 的 `python_cmd()`),第二側取 `SPILLWAY_PARITY_CMD_B`;未設時 skip(本機閘一律設定,未設由閘判失敗)。
本機閘在 `SPILLWAY_IMPL=rust` 的段落執行本檔,差距清單(`rust_gaps.toml`)以 strict xfail 套用:清單內的情境必須不一致,
清單外的情境必須一致。差異報告已遮罩,不含金鑰或 token 值(15.10.4)。
"""
from __future__ import annotations

import pytest

from tests.blackbox.harness import python_cmd
from tests.parity.corpus import SCENARIOS
from tests.parity.runner import run_pair, second_impl_cmd

PYTHON_CMD = python_cmd()


@pytest.mark.parametrize("scenario", SCENARIOS, ids=lambda s: s.name)
def test_corpus_matches_second_implementation(scenario):
    cmd_b = second_impl_cmd()
    if cmd_b is None:
        pytest.skip("未設 SPILLWAY_PARITY_CMD_B:沒有第二實作可比")
    result = run_pair(scenario, cmd_a=PYTHON_CMD, cmd_b=cmd_b)
    assert not result.empty_a, result.empty_a
    assert result.report.ok, result.report.text()
