#!/usr/bin/env python3
"""寻呼中文的区位码表（SPI 部件 `gb.bin`, FGBZ）：GB2312 的 16–87 区（一级常用字 + 二级字），每字 2 字节
（Unicode，小端），共 72 × 94 × 2 = 13,536 字节。0 表示该区位没有字。

    python3 tools/mkgbzh.py            # 写 assets/pagerzh/gb.bin

固件里 `ferrite_core::pagerzh::unicode(区, 位)` 按下标 `(区 - 16) * 94 + (位 - 1)` 读这 2 个字节；表在 SPI
flash 上，不占 MCU 闪存（Orjux 0.9.12-beta10：原先 7.5 KB 的一级字表在 MCU 里，二级字 6 KB 装不下）。"""
import pathlib
import sys

root = pathlib.Path(__file__).resolve().parent.parent
out = root / "assets" / "pagerzh" / "gb.bin"
body = bytearray()
for zone in range(16, 88):
    for pos in range(1, 95):
        try:
            ch = bytes([zone + 0xA0, pos + 0xA0]).decode("gb2312")
            cp = ord(ch) if len(ch) == 1 else 0
        except UnicodeDecodeError:
            cp = 0
        body += cp.to_bytes(2, "little")
assert len(body) == 72 * 94 * 2, len(body)
out.write_bytes(body)
print(f"{out.relative_to(root)}: {len(body)} bytes, {sum(1 for i in range(0, len(body), 2) if body[i] | body[i+1])} characters")
sys.exit(0)
