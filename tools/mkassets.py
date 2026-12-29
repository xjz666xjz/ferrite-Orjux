"""The firmware's fonts and masks as 4-bit Rust data: crates/ferrite-ui/src/assets.rs.

    python3 tools/mkassets.py          (needs Pillow with FreeType; output is committed)

Sources: fonts/*.ttf (OFL, licences beside them) and the shapes in tools/art.py (the logo is the same toroid as
assets/logo). Carried over from the rt950pro workspace's fw/tools/mkassets.py, Rust output only.
"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import art  # noqa: E402
from fontgen import Font  # noqa: E402

FONTS = os.path.join(HERE, "..", "fonts")
OUT = os.path.join(HERE, "..", "crates", "ferrite-ui", "src", "assets.rs")
REG, BOLD = "JetBrainsMono-Regular.ttf", "JetBrainsMono-Bold.ttf"
NUM = "FerriteMonoTight-Bold.ttf"  # JetBrains Mono Bold, white space squeezed (tools/tighten.py)
WORD = "BarlowSemiCondensed-SemiBold.ttf"

# Character sets: English only, and only what the UI draws. A string with a character outside its font's set
# fails ferrite-ui's and ferrite-app's tests (they check every string literal), so add it here and regenerate.
ASCII = "".join(chr(c) for c in range(0x20, 0x7F))
TEXT = ASCII + "\u00b7\u00b0\u00b1"  # the middle dot separates values ("VFO · VHF"), the degree sign bearings ("NE 48°"), plus-minus GPS accuracy ("±5 m"); arrows and marks are drawn shapes
# Channel names (CHAN-31, decision 221): letters, digits, space and a few symbols; every way a name gets in maps
# to it (ferrite_core::name). The name fonts are cut to it: name_22 also draws the GPS screen's coordinates
# (GPS-15), so it keeps the degree sign and the seconds' double quote.
NAME = "".join(sorted(set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 -./_#+&()'!")))
NAME_GPS = NAME + '"\u00b0'
DIG = " -.0123456789"  # frequencies
WORDMARK = " EFIRT"

# Characters the font files lack, drawn from tools/art.py at the font's cap height, centred in its advance; only
# in the fonts named (they cost flash in every font they are in). ★ marks a zone's priority channel (decision 157).
DRAWN = {"\u2605": art.star}
DRAWN_IN = ("ui_12", "ui_12b", "ui_14")


def add_drawn(f):
    """The DRAWN characters into font f: a square mask the height of its capitals, sitting on the baseline."""
    cap = -f.glyphs["H"][2]
    adv = f.glyphs["M"][0]
    for ch, shape in DRAWN.items():
        f.glyphs[ch] = (adv, (adv - cap) // 2, -cap, art.mask(cap, shape), cap, cap)


# Font and logo data goes to its own section, which the firmware's linker script places after all code and
# other constants (firmware/memory.x): code stays in the fast first 256 KB as the image grows.
SLOW = ".slow_rodata"

# The Chinese glyphs (the zh.tsv build): Fusion Pixel 12 px (OFL, fonts/OFL-FusionPixel-12px.txt) at its own
# 12 px, only the characters the UI's Chinese texts use, in two tables the UI's fonts point at (Font4.cjk):
# cjk_12 is plain, cjk_12b smeared a pixel to the right for ui_12b and ui_15b, whose English faces are bold.
# Report 8 (Dec 10 2026): the square pixel face read as hard-edged; Z Labs RoundPix 12px is a rounded 12 px
# Chinese pixel face (OFL-1.1, fonts/OFL-ZLabs-RoundPix-12px.txt), the same 12 x 12 cell and the same
# 18 bytes a glyph, so the flash figure does not move.
CJK_TTF = os.path.join(FONTS, "ZLabsRoundPix_12px_M_CN.ttf")
CJK_PX = 12
CJK_ZH = os.path.join(HERE, "..", "crates", "ferrite-app", "zh.tsv")
# The labels the screens carry in English, drawn through the live table (crates/ferrite-ui/zh-live.tsv).
CJK_LIVE = os.path.join(HERE, "..", "crates", "ferrite-ui", "zh-live.tsv")
CJK_FONTS = {"ui_12": "cjk_12", "ui_12b": "cjk_12b", "ui_14": "cjk_12", "ui_15b": "cjk_12b",
              "name_22": "cjk_12", "name_26": "cjk_12"}


def cjk_chars():
    """Every non-ASCII character the Chinese UI can draw: the right column of zh.tsv, and the Chinese in the app's
    own sources (labels, values, hints the sources carry in Chinese)."""
    chars = set()
    if os.path.exists(CJK_ZH):
        for line in open(CJK_ZH, encoding="utf-8"):
            if line.startswith("#") and "\t" not in line:
                continue
            parts = line.rstrip("\n").split("\t", 1)
            if len(parts) == 2:
                chars |= {c for c in parts[1] if ord(c) > 0x7F}
    if os.path.exists(CJK_LIVE):
        for line in open(CJK_LIVE, encoding="utf-8"):
            if line.startswith("#"):
                continue
            parts = line.rstrip("\n").split("\t", 1)
            if len(parts) == 2:
                chars |= {c for c in parts[1] if ord(c) > 0x7F}
    src = os.path.join(HERE, "..", "crates", "ferrite-app", "src")
    for dp, _, fs in os.walk(src):
        if "tests" in dp.split(os.sep):
            continue
        for f in fs:
            if f.endswith(".rs"):
                for ch in open(os.path.join(dp, f), encoding="utf-8", errors="ignore").read():
                    if ord(ch) > 0x7F:
                        chars.add(ch)
    # 省内存版: 现代汉语常用字表 常用 2500 (tools/cjk-common-2500.txt) + 次常用 1000 (tools/cjk-sub1000.txt),
    # plus GB2312 level 1 so coverage never drops below the stock firmware, plus place-name characters that sit in
    # GB2312 level 2 (深圳 漯河 濮阳 衢州 亳州) and the province short names used in channel/zone names.
    for name in ("cjk-common-2500.txt", "cjk-sub1000.txt"):
        path = os.path.join(HERE, name)
        if os.path.exists(path):
            chars |= {c for c in open(path, encoding="utf-8").read() if ord(c) > 0x7F}
    for b1 in range(0xA1, 0xF8):
        for b2 in range(0xA1, 0xFF):
            try:
                ch = bytes([b1, b2]).decode("gb2312")
            except UnicodeDecodeError:
                continue
            if ord(ch) >= 0x4E00:  # 汉字；GB2312 的符号、假名行不是字库要的
                chars.add(ch)
    chars |= set("赣皖闽粤湘鄂豫冀晋陇蜀滇黔桂琼辽吉黑蒙疆藏沪津渝港澳鑫淼焱垚犇亳圳漯濮衢")
    return "".join(sorted(chars))


def add_cjk(f, bold):
    """The Chinese glyphs into f, all in the same 12 x 12 cell on the 12 px font's baseline: ink composited where
    the pixel font put it, advance 12 px. One cell means Cjk4 needs no per-glyph record (fontgen.rust_cjk_source),
    which is 40 KB of flash the tight per-glyph boxes used to take."""
    chars = cjk_chars()
    if not chars:
        return
    # 12 x 12, ink top at -10: the font's real ink runs from -10 to +1 relative to the baseline
    # (12 px cells, every glyph), so 11 rows cut the bottom two rows off.  12 rows at -10 hold
    # the whole glyph and keep the side bearing at the top.
    # RoundPix's ink runs from -10 to +1 (11 rows below the baseline's top row): 12 rows at -10 hold all of it,
    # 12 rows at -11 cut the last row, the bottom stroke (report 8, Dec 10 2026).
    # Report 9 (Dec 10 2026, 实机照片「中文少半截」): the radio clipped the cell's last row or two — a line box or
    # panel band one row short takes a Chinese line's bottom stroke and leaves Latin (which stops at the baseline)
    # whole. The cell now sits one row higher (ink -11..0), so the whole glyph is above the baseline, inside any
    # box that holds Latin; the drawing code also keeps two spare rows below a Chinese line (gfx::text4).
    cols, rows, cx, cy, adv = 12, 12, 0, -11, 12
    for ch, (g_adv, x, y, a, w, h) in Font(CJK_TTF, CJK_PX, chars).glyphs.items():
        cell = bytearray(cols * rows)
        for gy in range(h):
            cyi = y - cy + gy
            if not 0 <= cyi < rows:
                continue
            for gx in range(w):
                cxi = x - cx + gx
                if 0 <= cxi < cols and a[gy * w + gx]:
                    cell[cyi * cols + cxi] = a[gy * w + gx]
        f.glyphs[ch] = (adv, cx, cy, bytes(cell), cols, rows)


FONT_LIST = [  # name, file, px, chars, tabular, use
    ("ui_12", REG, 12, TEXT, False, "status bar, hints, labels, lists, values"),
    ("ui_12b", BOLD, 12, TEXT, False, "emphasis: clock, keys in hints, tags"),
    ("ui_15b", BOLD, 15, TEXT, False, "headings: setup pages, alerts; the callsign on the boot screen"),
    ("ui_14", REG, 14, TEXT, False, "the menus' rows (MENU 0): names and values"),
    ("name_26", BOLD, 26, NAME, False, "channel names on the large home card when they fit (13 characters); the callsign on the owner card; the GPS screen's grid square"),
    ("name_22", BOLD, 22, NAME_GPS, False, "channel names on the home cards (16 characters fit the large card); the GPS screen's position"),
    ("dig_46", NUM, 46, DIG, True, "active slot frequency"),
    ("dig_28", NUM, 28, DIG, True, "active slot last digits"),
    ("dig_26", NUM, 26, DIG, True, "watched slot frequency"),
    ("dig_17", NUM, 17, DIG, True, "watched slot last digits"),
    ("word_40", WORD, 40, WORDMARK, False, "FERRITE wordmark, boot screen"),
]
# The big fonts, run-length encoded (as the logo; font4.rs decodes a glyph's rows in turn): 6.2 KB smaller. The 12
# and 15 px fonts stay plain: their glyphs are mostly literal pixels and would grow (size review, Oct 20, 2026).
RLE_FONTS = ("name_26", "name_22", "dig_46", "dig_28", "word_40")
LOGO_RING, LOGO_WIND, LOGO_EDGE = art.logo_masks(112)
MASK_LIST = [  # name, size, shape (a draw function or its 4-bit bytes), run-length encoded
    ("logo112_ring", 112, LOGO_RING, True), ("logo112_wind", 112, LOGO_WIND, True),
    ("logo112_edge", 112, LOGO_EDGE, True),
    ("icon_lock", 14, art.lock, False), ("icon_gps", 12, art.gps, False), ("icon_bt", 11, art.bt, False),
]


def rle(a, w, h):
    """4-bit mask rows as runs (font4.rs decodes it). Each row's runs end at the row's edge, so a row decodes on
    its own, top to bottom, straight into the panel. Tokens:
        00nnnnnn  n+1 pixels of 0 (1-64)          01nnnnnn  n+1 pixels of 15 (1-64)
        1nnnnnnn  n+1 literal pixels (1-128) follow, two per byte, high nibble first
    The shortest of a few thresholds for "worth a run" wins; the decoder doesn't need to know which."""
    def enc(zmin, fmin):
        out = bytearray()
        for y in range(h):
            row, i, lit = a[y * w:(y + 1) * w], 0, []

            def flush():
                while lit:
                    n = min(len(lit), 128)
                    chunk = lit[:n]
                    del lit[:n]
                    out.append(0x80 | (n - 1))
                    out.extend(chunk[j] << 4 | (chunk[j + 1] if j + 1 < n else 0) for j in range(0, n, 2))
            while i < w:
                v, j = row[i], i
                while j < w and row[j] == v:
                    j += 1
                if (v == 0 and j - i >= zmin) or (v == 15 and j - i >= fmin):
                    flush()
                    run = j - i
                    while run:
                        n = min(run, 64)
                        out.append((0x40 if v else 0) | (n - 1))
                        run -= n
                    i = j
                else:
                    lit.append(v)
                    i += 1
            flush()
        return bytes(out)
    return min((enc(z, f) for z in range(1, 6) for f in range(1, 8)), key=len)


def rust_bytes(name, data, attrs, vis=""):
    rows = [", ".join(f"0x{b:02X}" for b in data[i:i + 16]) + "," for i in range(0, len(data), 16)]
    return [*attrs, f"{vis}static {name}: [u8; {len(data)}] = [", *("    " + r for r in rows), "];"]


def main():
    rs = ["// Generated by tools/mkassets.py. Do not edit.", "use crate::font4::{Cjk4, Font4, Glyph4, Mask4, Table};", "",
      '#[cfg(not(target_os = "none"))]',
      'macro_rules! tbl { ($a:ident, $off:expr, $n:expr) => { Table::mem(&$a) }; }',
      '#[cfg(target_os = "none")]',
      'macro_rules! tbl { ($a:ident, $off:expr, $n:expr) => { Table::part($off, $n) }; }',
      "",
      '/// The font part\'s body as built with this crate (host builds, the packer, the simulator).',
      '#[cfg(not(target_os = "none"))]',
      'pub static FONT_BODY: &[u8] = include_bytes!("../../../assets/fonts/fontpack.bin");',
      ""]
    total = 0
    # The Chinese glyphs, one table per weight, before the fonts that point at them.
    cjk = {}
    if cjk_chars():
        cf = Font(CJK_TTF, CJK_PX, "\u0020")
        cf.glyphs.clear()
        add_cjk(cf, False)
        rs.append(cf.rust_cjk_source("cjk_12", SLOW, one_bit=True))
        total += cf.size_bytes()
        cjk = {"cjk_12": "CJK_12", "cjk_12b": "CJK_12"}
    for name, ttf, px, chars, tab, use in FONT_LIST:
        f = Font(os.path.join(FONTS, ttf), px, chars, tab)
        if name in DRAWN_IN:
            add_drawn(f)
        tb = cjk.get(CJK_FONTS.get(name))
        rs.append(f.rust_source(name, SLOW, rle if name in RLE_FONTS else None, tb,
                                cjk_scale=2 if tb and name.startswith("name_") else 1,
                                cjk_bold=tb and name.endswith("b")))
        total += f.size_bytes(rle if name in RLE_FONTS else None)
    for name, size, shape, packed_rle in MASK_LIST:
        a = shape if isinstance(shape, (bytes, bytearray)) else art.mask(size, shape)
        up = name.upper()
        raw = bytes(a[i] << 4 | (a[i + 1] if i + 1 < len(a) else 0) for i in range(0, len(a), 2))
        data = rle(a, size, size) if packed_rle else raw
        # The logo's masks are an SPI part on the radio (decision 335; ferrite-ui logo.rs): host builds only here.
        host = ['#[cfg(any(not(target_os = "none"), feature = "static-logo"))]'] if name.startswith("logo") else []
        rs += rust_bytes(f"{up}_BITS", data, host or [f'#[cfg_attr(target_os = "none", link_section = "{SLOW}")]'])
        rs += host
        rs.append(f"pub static {up}: Mask4 = Mask4 {{ w: {size}, h: {size}, rle: {str(packed_rle).lower()}, "
                  f"bits: &{up}_BITS }};")
        if packed_rle:
            # the uncompressed mask, for the test that checks the decoder (not in the firmware)
            rs += rust_bytes(f"{up}_RAW", raw, ["#[cfg(test)]"], "pub ")
        rs.append("")
        total += len(data)
    open(OUT, "w").write("\n".join(rs))
    print(f"{os.path.relpath(OUT)}: {len(FONT_LIST)} fonts, {len(MASK_LIST)} masks, about {total / 1024:.1f} KB of data")


if __name__ == "__main__":
    main()
