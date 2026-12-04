"""`tests/parity/skeleton` 的 behave 環境(CHG-20261201-02 T10)。不 import spillway。

每個情境結束時停掉該情境啟動的 serve(先 SIGTERM,失敗再 kill)並刪除暫存目錄。
"""
from __future__ import annotations

import shutil


def before_scenario(context, scenario):
    context.serves = []
    context.tmp = None


def after_scenario(context, scenario):
    for s in reversed(context.serves):
        if s.returncode is None:
            try:
                s.stop()
            except Exception:   # noqa: BLE001 — 清理階段:停不掉就強制結束,不讓清理蓋過情境結果
                s.kill()
    if context.tmp is not None:
        shutil.rmtree(context.tmp, ignore_errors=True)
