"""The update screen's own font, compiled into the MCU's flash (bootfont.rs).

The UI's fonts live on the SPI flash's font part (省内存版, decision 501), and Console rewrites that part with
every update: while `fonts.bin` is being written the part's data is garbage, so every string on the screen comes
out blank -- the update screen showed a moving bar and nothing else (0.9.9, Dec 1 2026). This font is small (ASCII
plus the handful of Chinese characters the update screens use) and lives in the image, so the screen can say what
it is doing while the flash it would normally read from is being rewritten.

    python3 tools/mkbootfont.py

Writes crates/ferrite-ui/src/bootfont.rs. Change BOOT_ZH here and the strings in
crates/ferrite-app/src/screens/info.rs together; the app's own test checks that every character of the update
strings is in this font.
"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
from fontgen import Font  # noqa: E402

REG = os.path.join(ROOT, "fonts", "JetBrainsMono-Regular.ttf")
CJK_TTF = os.path.join(ROOT, "fonts", "FusionPixel12-zh_hans.ttf")
OUT = os.path.join(ROOT, "crates", "ferrite-ui", "src", "bootfont.rs")

ASCII = "".join(chr(c) for c in range(0x20, 0x7F))
# Every non-ASCII character the update screens draw (info.rs's FinishUpdate messages and the part counter).
BOOT_ZH = "更新中第部分共写入检查请保持频线连接完毕后会自动重启正在把的完成电台…，。："


def cjk_cell(f, chars):
    """The pixel font in one 12 x 12 cell on the 12 px baseline, as tools/mkassets.py's add_cjk: no per-glyph
    record, so a glyph's bytes are its index times the stride."""
    cols, rows, cx, cy, adv = 12, 12, 0, -11, 12
    glyphs = {}
    for ch in chars:
        g = f.glyphs.get(ch)
        if g is None:
            continue
        _adv, x, y, a, w, h = g
        cell = bytearray(cols * rows)
        for gy in range(h):
            cyi = y - cy + gy
            if not 0 <= cyi < rows:
                continue
            for gx in range(w):
                cxi = x - cx + gx
                if 0 <= cxi < cols and a[gy * w + gx]:
                    cell[cyi * cols + cxi] = a[gy * w + gx]
        glyphs[ch] = (adv, cx, cy, bytes(cell), cols, rows)
    return glyphs, (cols, rows, cx, cy, adv)


def bytes_rs(name, data, width=16):
    rows = [", ".join(f"0x{b:02X}" for b in data[i:i + width]) + "," for i in range(0, len(data), width)]
    return [f"static {name}: [u8; {len(data)}] = [", *("    " + r for r in rows), "];"]


def main():
    latin = Font(REG, 12, ASCII)
    out = []
    out.append("//! The update screen's font, in the MCU's flash (tools/mkbootfont.py).")
    out.append("//!")
    out.append("//! Console rewrites the SPI font part with every update, so while `fonts.bin` is written the UI's own")
    out.append("//! fonts read garbage and every string comes out blank.  This font is in the image: ASCII plus the")
    out.append("//! characters of the update screens' Chinese, enough to say what the radio is doing meanwhile.")
    out.append("")
    out.append("use crate::font4::{Cjk4, Font4, Glyph4, Table};")
    out.append("")
    latin_src = (latin.rust_source("BOOT_LATIN", cjk=None)
                 .replace("pub static BOOT_LATIN: Font4", "static BOOT_LATIN_FONT: Font4")
                 .replace("codes: &BOOT_LATIN_CODES", "codes: Table::mem(&BOOT_LATIN_CODES)")
                 .replace("glyphs: &BOOT_LATIN_GLYPHS", "glyphs: Table::mem(&BOOT_LATIN_GLYPHS)")
                 .replace("bits: &BOOT_LATIN_BITS", "bits: Table::mem(&BOOT_LATIN_BITS)"))
    out.append(latin_src)
    cjk_font = Font(CJK_TTF, 12, BOOT_ZH)
    glyphs, (cols, rows, cx, cy, adv) = cjk_cell(cjk_font, BOOT_ZH)
    codes = sorted(glyphs, key=ord)
    bits = bytearray()
    for ch in codes:
        _a, _x, _y, cell, _w, _h = glyphs[ch]
        for k in range(0, cols * rows, 8):
            byte = 0
            for b in range(8):
                i = k + b
                if i < cols * rows and cell[i]:
                    byte |= 0x80 >> b
            bits.append(byte)
    out.append(f"// BOOT_CJK: FusionPixel 12 px, {len(codes)} characters, one cell {cols}x{rows} at ({cx},{cy}), "
               f"advance {adv}, {cols * rows // 8} bytes a glyph (a bit a pixel)")
    out += bytes_rs("BOOT_CJK_BITS", bits)
    cp = [", ".join(f"0x{ord(c):04X}" for c in codes[i:i + 16]) + "," for i in range(0, len(codes), 16)]
    out += [f"static BOOT_CJK_CODES: [u16; {len(codes)}] = [", *("    " + r for r in cp), "];"]
    out.append("pub static BOOT_CJK: Cjk4 = Cjk4 { codes: Table::mem(&BOOT_CJK_CODES), bits: Table::mem(&BOOT_CJK_BITS), "
               f"one_bit: true, cols: {cols}, rows: {rows}, x: {cx}, y: {cy}, adv: {adv} }};")
    out.append("")
    out.append("/// The update screens' font: [`BOOT_LATIN`]'s faces with [`BOOT_CJK`] behind them, every table in the image.")
    out.append("pub static BOOT_UI_12: Font4 = Font4 {")
    out.append("    line_h: BOOT_LATIN_FONT.line_h,")
    out.append("    ascent: BOOT_LATIN_FONT.ascent,")
    out.append("    rle: false,")
    out.append("    codes: Table::mem(&BOOT_LATIN_CODES),")
    out.append("    glyphs: Table::mem(&BOOT_LATIN_GLYPHS),")
    out.append("    bits: Table::mem(&BOOT_LATIN_BITS),")
    out.append("    cjk: Some(&BOOT_CJK),")
    out.append("    cjk_scale: 1,")
    out.append("    cjk_bold: false,")
    out.append("};")
    out.append("")
    out.append("/// The characters this font carries (the update screens' own test checks their strings against it).")
    out.append(f'pub const BOOT_CHARS: &str = "{BOOT_ZH}";')
    out.append("")
    with open(OUT, "w", encoding="utf-8") as f:
        f.write("\n".join(out))
    total = len(bits) + len(latin.glyphs) * 10 + len(codes) * 2 + len(latin.glyphs) * 2
    print(f"bootfont.rs: {len(latin.glyphs)} latin glyphs, {len(codes)} Chinese, about {total // 1024} KB")


if __name__ == "__main__":
    main()
