"""本機埠與位址的小工具(CHG-20261107-03 T2;決策 8 ⑦;AM-15)。

由 `tests/acceptance/procs.py` 與 `tests/helpers/__init__.py` 的同名函式複製(原檔不動,留給 unit 與
integration 使用);本模組不 import spillway。

- `reserve_port()`:取一個空埠並持有(綁定但不監聽),回傳 `(埠, socket)`,由呼叫端關閉;一律不回 serve 的預設埠
  `DEFAULT_SERVE_PORT`(8787,擁有者自己的 serve 可能在用;作業系統剛好配到時重抽,施工審議 T4 F6)。持有期間別的程式的
  隨機綁定與對外連線拿不到它,設了 `SO_REUSEADDR` 的伺服器(兩個實作都是)仍可綁定並監聽。只有 Linux 允許這種共用,
  其他系統回傳 `(埠, None)`(CHG-20261228-01)。
- `free_port()`:同 `reserve_port()`,但只回傳埠,並持有到本行程結束(每次呼叫占用一個檔案描述符);給自行指定埠的
  呼叫端用(CHG-20261229-02)。沒有人監聽,所以連線會被拒。
- `dead_base()`:一個當下沒有服務在聽的 127.0.0.1 埠的 `api_base`(`.../v1`)。
- `lan_ip()`:本機的非 loopback IPv4(不送出封包:UDP connect 只做路由選擇);沒有時回 None。
"""
from __future__ import annotations

import socket
import sys

__all__ = ["dead_base", "free_port", "lan_ip", "reserve_port"]

HOST = "127.0.0.1"
DEFAULT_SERVE_PORT = 8787


_HELD: list[socket.socket] = []   # free_port() 持有的埠,到行程結束才放開


def _os_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind((HOST, 0))
        return s.getsockname()[1]


def reserve_port() -> tuple[int, socket.socket | None]:
    if sys.platform != "linux":
        while (port := _os_free_port()) == DEFAULT_SERVE_PORT:
            pass
        return port, None
    while True:
        s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind((HOST, 0))
        port = s.getsockname()[1]
        if port != DEFAULT_SERVE_PORT:
            return port, s
        s.close()


def free_port() -> int:
    port, hold = reserve_port()
    if hold is not None:
        _HELD.append(hold)
    return port


def dead_base() -> str:
    return f"http://{HOST}:{free_port()}/v1"


def lan_ip() -> str | None:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        try:
            s.connect(("10.255.255.255", 1))
            ip = s.getsockname()[0]
        except OSError:
            return None
    return None if ip.startswith("127.") or ip == "0.0.0.0" else ip
