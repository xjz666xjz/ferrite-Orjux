#!/usr/bin/env python3
"""Pinyin table for the radio's Chinese keyboard -> assets/pinyin/pinyin.bin.

Font: the glyphs in crates/ferrite-ui/src/assets.rs (CJK_12_CODES, Unicode, 6,892). Only characters the font
has can be typed, so every character here is one of them.

Readings: pypinyin, tone-less, ü written v (lv, nv); one reading a character (the most common one), so a
name never lands on a rare reading like 年 ning. A syllable keeps every character the font has, best first by
wordfreq's Chinese frequency (so 你 comes before 尼). The keyboard pages through them ten at a time.

Body (the SPI part's body, ferrite_core::part::header in front of it):
    u16 n                              syllables
    u16 chars_at                       where the characters start
    per syllable: u8 len, u8 digits[len] (2 abc ... 9 wxyz), u8 py_len, u8 py[py_len],
                  u16 char_off, u8 count
    u16 chars[...]                     Unicode
The digits are what the keypad types (64 for ni, 426 for hao); lookup takes any syllable the typed digits start.
"""

import re
import struct
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "crates/ferrite-ui/src/assets.rs"
OUT = ROOT / "assets/pinyin/pinyin.bin"

T9 = {}
for d, letters in enumerate(["", "", "abc", "def", "ghi", "jkl", "mno", "pqrs", "tuv", "wxyz"]):
    for c in letters:
        T9[c] = str(d)


def font_chars():
    text = ASSETS.read_text(encoding="utf-8")
    m = re.search(r"static CJK_12_CODES: \[u16; \d+\] = \[(.*?)\];", text, re.S)
    if not m:
        raise SystemExit("CJK_12_CODES not found")
    return [int(x, 0) for x in re.findall(r"0x[0-9A-Fa-f]+|\d+", m.group(1))]


def readings(ch):
    from pypinyin import pinyin, Style
    got = pinyin(ch, style=Style.NORMAL, heteronym=False)
    return [p.lower().replace("ü", "v") for p in (got[0] if got else [])]


def main():
    syllables = {}
    for cp in font_chars():
        for py in readings(chr(cp)):
            if not re.fullmatch(r"[a-z]{1,6}", py) or any(c not in T9 for c in py):
                continue
            syllables.setdefault(py, set()).add(cp)
    from wordfreq import zipf_frequency
    for k, v in syllables.items():
        syllables[k] = sorted(v, key=lambda cp: -zipf_frequency(chr(cp), "zh"))

    from wordfreq import zipf_frequency
    entries = sorted(((py, "".join(T9[c] for c in py)) for py in syllables),
                     key=lambda e: (-zipf_frequency(chr(syllables[e[0]][0]), "zh"), e[1], e[0]))
    chars_at = 4 + sum(len(code) + len(py) + 5 for py, code in entries)
    body = bytearray(struct.pack("<H", len(entries)) + struct.pack("<H", chars_at))
    pool = []
    for py, code in entries:
        body += struct.pack("<B", len(code)) + code.encode()
        body += struct.pack("<B", len(py)) + py.encode()
        body += struct.pack("<H", len(pool))
        body += struct.pack("<B", len(syllables[py]))
        pool.extend(syllables[py])
    for cp in pool:
        body += struct.pack("<H", cp)

    # 3,424-byte keypad-prefix index tail (ferrite-app/src/pinyin.rs INDEX_OFF): one[11] u16, two[101] u16,
    # one_at[400] u32, two_at[400] u32. Keeps the index off the MCU flash (1+4 MB build needs the room).
    n = len(entries)
    one = [0] * 11
    c1 = [0] * 10
    for py, code in entries:
        c1[int(code[0])] += 1
    for d in range(10):
        one[d + 1] = one[d] + c1[d]
    two = [0] * 101
    c2 = [0] * 100
    for py, code in entries:
        if len(code) >= 2:
            c2[int(code[0]) * 10 + int(code[1])] += 1
    for d in range(100):
        two[d + 1] = two[d] + c2[d]
    one_at = [0] * 400
    two_at = [0] * 400
    cur1 = one[:10]
    cur2 = two[:100]
    at = 4
    for i, (py, code) in enumerate(entries):
        packed = at | (i << 16)
        d1 = int(code[0])
        one_at[cur1[d1]] = packed
        cur1[d1] += 1
        if len(code) >= 2:
            b = d1 * 10 + int(code[1])
            two_at[cur2[b]] = packed
            cur2[b] += 1
        at += 1 + len(code) + 1 + len(py) + 3
    body += struct.pack("<11H", *one) + struct.pack("<101H", *two)
    body += struct.pack("<400I", *one_at) + struct.pack("<400I", *two_at)

    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(bytes(body))
    print(f"{OUT.relative_to(ROOT)}: {len(entries)} syllables, {len(pool)} characters, {len(body)} bytes")


if __name__ == "__main__":
    main()
