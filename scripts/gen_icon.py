"""產生 `rust/crates/spillway-desktop/res/spillway.ico`(CHG-20261201-02 T14;決策 15)。只用標準庫。

圖樣:藍色圓角方塊,中間一道白色「溢流」橫線(與系統匣圖示相同)。尺寸 16、24、32、48、256,每個尺寸以 PNG 存入 ICO
(Windows Vista 起支援)。重新產生:`python scripts/gen_icon.py`,輸出固定(同一程式碼產生同樣位元組)。
"""
from __future__ import annotations

import struct
import zlib
from pathlib import Path

OUT = Path(__file__).resolve().parents[1] / "rust" / "crates" / "spillway-desktop" / "res" / "spillway.ico"
SIZES = (16, 24, 32, 48, 256)
BLUE = (0x00, 0x5F, 0xB8, 0xFF)
WHITE = (0xFF, 0xFF, 0xFF, 0xFF)
CLEAR = (0, 0, 0, 0)


def pixel(x: int, y: int, n: int) -> tuple[int, int, int, int]:
    r = max(1, n // 6)                       # 圓角半徑
    inside = True
    for cx, cy in ((r, r), (n - 1 - r, r), (r, n - 1 - r), (n - 1 - r, n - 1 - r)):
        if (x < r and y < r and (cx, cy) == (r, r)) or (x > n - 1 - r and y < r and (cx, cy) == (n - 1 - r, r)) \
                or (x < r and y > n - 1 - r and (cx, cy) == (r, n - 1 - r)) \
                or (x > n - 1 - r and y > n - 1 - r and (cx, cy) == (n - 1 - r, n - 1 - r)):
            inside = (x - cx) ** 2 + (y - cy) ** 2 <= r * r
    if not inside:
        return CLEAR
    band = max(1, n // 8)
    top = n // 2 - band // 2 - (1 if band % 2 == 0 else 0)
    if top <= y < top + band and n // 5 <= x < n - n // 5:
        return WHITE
    return BLUE


def png(n: int) -> bytes:
    rows = b"".join(b"\x00" + bytes(c for x in range(n) for c in pixel(x, y, n)) for y in range(n))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def ico() -> bytes:
    images = [png(n) for n in SIZES]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries = b""
    for n, data in zip(SIZES, images):
        dim = 0 if n >= 256 else n
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return header + entries + b"".join(images)


def main() -> None:
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(ico())
    print(f"{OUT}: {OUT.stat().st_size} bytes")


if __name__ == "__main__":
    main()
