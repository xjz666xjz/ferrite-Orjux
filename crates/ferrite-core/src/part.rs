//! SPI parts (decision 335, UPD-20 – UPD-23): data the firmware keeps on the SPI flash instead of its own, installed
//! from the `.ffw` update file with every update (the text pack, the terminal's page templates, the boot logo, predictive text's words, the fonts, the pager's Chinese table).
//!
//! Each part starts with a 32-byte header (little-endian):
//!
//! ```text
//! magic [4] | format u16 (1) | reserved u16 | build [16] (the build ID, SELF-5, NUL-padded) | len u32 (the body's
//! bytes) | crc u32 (CRC-32 of the body, zlib's)
//! ```
//!
//! then its body. The firmware uses a part only when the header is its kind's, the build ID is its own
//! ([`crate::BUILD`]) and the CRC holds ([`mount`], once at power-on); otherwise every user of it falls back (a
//! short built-in message, the plain command line, the wordmark without its logo).
//!
//! Who reads the chip: the firmware sets [`set_reader`] once its store is made (reads straight from the W25Q, a
//! program or erase suspended meanwhile); the simulator sets one over the part files it was given. With no reader,
//! a host build (tests, the simulators by default) uses the parts built into it, so goldens keep the full text.

use core::ops::Range;
use core::sync::atomic::{AtomicU32, AtomicU8, AtomicUsize, Ordering::Relaxed};

/// The header's size.
pub const HEADER: usize = 32;
/// The header format this firmware reads and the packer writes.
pub const FORMAT: u16 = 1;
/// The owner's full-screen boot picture's header format (0.9.16-beta13, Console writes it): body is 240 x 320, 256
/// RGB565 colours (little-endian u16, 512 bytes) then one palette index a pixel, row by row (76,800 bytes).
pub const FORMAT_SCREEN: u16 = 2;
/// The owner's custom end tone's header format (0.9.16-beta18, Console writes it): body is G.711 μ-law 8-bit mono
/// samples at 16 kHz, at most [`crate::tonegen::TAIL_MAX`] (4.0 s).
pub const FORMAT_TAIL: u16 = 3;

/// A kind of part: its magic, its file in the `.ffw` (`spi/NAME`) and the SPI flash it may take (its start is where
/// it goes; the slot's end is its maximum size).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kind {
    pub magic: [u8; 4],
    pub file: &'static str,
    pub slot: Range<u32>,
}

/// The English text pack: layout 3's text region (64 KB at 0x090000).
pub const TEXT: Kind = Kind { magic: *b"FTXT", file: "text-en.bin", slot: crate::layout::TEXT_PACK };
/// 实时界面翻译表（Orjux 0.9.16-beta15）：英文键->中文的 ZH_BLOB，放词典区后半（words-en.bin 只占头几 KB）。
/// 只在 F403A 的 1+4 MB 构建里从 SPI 读（省 10 KB MCU 闪存装回卫星过境预测）；F437 构建仍未改，内嵌整张表。
/// 不在 [`KINDS`] 里：不参与开机计数（F437 不写它，也不能报缺件）。头部格式与其它部件相同（Console 通用校验）。
pub const ZHLIVE: Kind = Kind { magic: *b"FZHL", file: "zhlive.bin", slot: crate::layout::DICTIONARY.start + 0x8000..crate::layout::DICTIONARY.end };

/// The boot logo's two masks: the first 32 KB of layout 3's boot screens region.
pub const LOGO: Kind = Kind { magic: *b"FLGO", file: "logo.bin", slot: crate::layout::SCREENS.start..crate::layout::SCREENS.start + 0x8000 };
/// The terminal's page templates (TERM-47): the next 24 KB of the boot screens region.
pub const TERM: Kind = Kind { magic: *b"FVTP", file: "term-vt.bin", slot: crate::layout::SCREENS.start + 0x8000..crate::layout::SCREENS.start + 0xE000 };

/// Predictive text's words (decision 345): layout 3's dictionary region (64 KB at 0x0B0000).
pub const DICT: Kind = Kind { magic: *b"FDIC", file: "words-en.bin", slot: crate::layout::DICTIONARY };

/// The Chinese keyboard's pinyin table (省内存版): the first 64 KB of the fonts region.
pub const PINYIN: Kind = Kind { magic: *b"FPYN", file: "pinyin.bin", slot: crate::layout::FONTS.start..crate::layout::FONTS.start + 0x1_0000 };

/// The UI's font data (省内存版, decision 501): the Chinese bitmap and every font's code/glyph index, in the rest of
/// the fonts region. Read on demand; the drawing code never copies a whole font into RAM.
pub const FONT: Kind = Kind { magic: *b"FFNT", file: "fonts.bin", slot: crate::layout::FONTS.start + 0x1_0000..crate::layout::FONTS.end };

/// 寻呼中文的区位码表（Orjux 0.9.12-beta10）：GB2312 16–87 区到 Unicode，每字 2 字节（`tools/mkgbzh.py`）。
/// MCU 闪存里原先只有一级字的 7.5 KB，二级字 6 KB 装不下；整张表放这里，两级都带全。
pub const GBZH: Kind = Kind { magic: *b"FGBZ", file: "gb.bin", slot: crate::layout::GBZH };

/// 一级 12 宫格菜单图标（Orjux 0.9.19-beta15）：24×24 2-bit 字形遮罩 + 12 色 RGB565，外置 SPI Flash。
pub const HUBICON: Kind = Kind { magic: *b"FHUB", file: "hub-icons.bin", slot: crate::layout::HUBICON };

/// Every kind, in the order [`mount`]'s bits and the `.ffw`'s parts list them.
pub const KINDS: [Kind; 8] = [TEXT, LOGO, TERM, DICT, PINYIN, FONT, GBZH, HUBICON];

/// The owner's own boot picture (0.9.11-beta3): not one of [`KINDS`], because it is written by Console alone and
/// must outlive every firmware update. Its header keeps the build of whoever wrote it, but [`mount_custom`] reads
/// it whatever that build says: the picture does not depend on the firmware's code. The older 112 px mark, header
/// format [`FORMAT`].
pub const CUSTOM: Kind = Kind { magic: *b"FIMG", file: "bootimg.bin", slot: crate::layout::BOOT_IMAGE };

/// The owner's full-screen boot picture (0.9.16-beta13): 240 x 320 in 256 colours, header format [`FORMAT_SCREEN`],
/// a part of its own (`bootscr.bin`) in the tail of [`crate::layout::SCREENS`]; read whatever build it names.
pub const SCREEN: Kind = Kind { magic: *b"FIMG", file: "bootscr.bin", slot: crate::layout::BOOT_SCREEN };

/// The owner's custom end tone (0.9.16-beta18): μ-law samples in [`crate::layout::TAIL_TONE`] (the screens region's
/// last 64 KB), header format [`FORMAT_TAIL`]; a part of its own (`tail.bin`), read whatever build it names.
pub const TAIL: Kind = Kind { magic: *b"FIMG", file: "tail.bin", slot: crate::layout::TAIL_TONE };

/// The custom picture's body length once [`mount_custom`] found it good (0: none).
static CUSTOM_LEN: AtomicU32 = AtomicU32::new(0);
/// The full-screen picture's body length once [`mount_screen`] found it good (0: none).
static SCREEN_LEN: AtomicU32 = AtomicU32::new(0);
/// The custom end tone's body length once [`mount_tail`] found it good (0: none).
static TAIL_LEN: AtomicU32 = AtomicU32::new(0);

/// Mounts the owner's boot picture: magic, format, length inside its slot and CRC must hold; the build ID may be
/// any (an update must not throw the picture away). Called by [`mount`].
pub fn mount_custom() -> u32 {
    CUSTOM_LEN.store(mount_one(&CUSTOM, FORMAT), Relaxed);
    CUSTOM_LEN.load(Relaxed)
}

/// Mounts the owner's full-screen boot picture (magic, [`FORMAT_SCREEN`], its slot, CRC): the build ID may be any.
pub fn mount_screen() -> u32 {
    SCREEN_LEN.store(mount_one(&SCREEN, FORMAT_SCREEN), Relaxed);
    SCREEN_LEN.load(Relaxed)
}

/// Mounts the owner's custom end tone (magic, [`FORMAT_TAIL`], its slot, CRC): the build ID may be any.
pub fn mount_tail() -> u32 {
    TAIL_LEN.store(mount_one(&TAIL, FORMAT_TAIL), Relaxed);
    TAIL_LEN.load(Relaxed)
}

/// One of the owner's parts (`kind`: its magic and slot) with header `format`: its body length when magic, format,
/// fit and CRC hold, else 0.
fn mount_one(kind: &Kind, format: u16) -> u32 {
    let slot = &kind.slot;
    let mut h = [0u8; HEADER];
    if !read(slot.start, &mut h) {
        return 0;
    }
    let le32 = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    let len = le32(24);
    let fits = (len as u64) + HEADER as u64 <= slot.len() as u64;
    if h[0..4] != kind.magic || u16::from_le_bytes([h[4], h[5]]) != format || !fits || len == 0 {
        return 0;
    }
    let want = le32(28);
    let (mut c, mut at, mut buf) = (0u32, 0u32, [0u8; 256]);
    while at < len {
        let n = ((len - at) as usize).min(buf.len());
        if !read(slot.start + HEADER as u32 + at, &mut buf[..n]) {
            return 0;
        }
        c = crc32(c, &buf[..n]);
        at += n as u32;
    }
    if c == want { len } else { 0 }
}

/// Whether [`mount_custom`] found the owner's picture good.
pub fn custom_ok() -> bool {
    CUSTOM_LEN.load(Relaxed) != 0
}

/// Whether [`mount_screen`] found the owner's full-screen picture good.
pub fn screen_ok() -> bool {
    SCREEN_LEN.load(Relaxed) != 0
}

/// The owner's picture's body length (0: none).
pub fn custom_len() -> u32 {
    CUSTOM_LEN.load(Relaxed)
}

/// Reads the owner's picture's body bytes at `off`: false when there is none or the bytes lie past its end.
pub fn read_custom_body(off: u32, buf: &mut [u8]) -> bool {
    read_body_at(&CUSTOM.slot, CUSTOM_LEN.load(Relaxed), off, buf)
}

/// Reads the full-screen picture's body bytes at `off`: false when there is none or the bytes lie past its end.
pub fn read_screen_body(off: u32, buf: &mut [u8]) -> bool {
    read_body_at(&SCREEN.slot, SCREEN_LEN.load(Relaxed), off, buf)
}

/// The owner's custom end tone's body length in bytes (0: none uploaded).
pub fn tail_len() -> u32 {
    TAIL_LEN.load(Relaxed)
}

/// Reads the custom end tone's body bytes at `off`: false when there is none or the bytes lie past its end.
pub fn read_tail_body(off: u32, buf: &mut [u8]) -> bool {
    let end = off as u64 + buf.len() as u64;
    let len = TAIL_LEN.load(Relaxed);
    if len == 0 || end > len as u64 {
        return false;
    }
    let addr = TAIL.slot.start + HEADER as u32 + off;
    let f = TAIL_READER.load(Relaxed);
    if f == 0 {
        return read(addr, buf);
    }
    // SAFETY: only `set_tail_reader` stores here, and it stores a `ReadFn`.
    let f: ReadFn = unsafe { core::mem::transmute::<usize, ReadFn>(f) };
    f(addr, buf)
}

/// 自定义尾音播放专用的读取器（0.9.16-beta20）：尾音播放时普通 `part_read` 会被闸门挡住（避免 UI 读字库
/// 与 DAC 半块抢 SPI），尾音本身走这里继续读 TAIL 槽。
static TAIL_READER: AtomicUsize = AtomicUsize::new(0);

/// 设置自定义尾音的专用读取器（firmware: store 的 `part_read_tail`）。
pub fn set_tail_reader(f: ReadFn) {
    TAIL_READER.store(f as usize, Relaxed);
}

/// Reads bytes `off..` of a mounted owner's picture of length `len` in `slot`.
fn read_body_at(slot: &Range<u32>, len: u32, off: u32, buf: &mut [u8]) -> bool {
    let end = off as u64 + buf.len() as u64;
    len != 0 && end <= len as u64 && read(slot.start + HEADER as u32 + off, buf)
}

/// A part's header for `body`, as the packer writes it (`build`: the firmware's build ID, at most 16 bytes).
pub fn header(kind: &Kind, build: &str, body: &[u8]) -> [u8; HEADER] {
    header_format(kind, FORMAT, build, body)
}

/// [`header`] with another header format: Console's full-screen boot picture carries [`FORMAT_SCREEN`].
pub fn header_format(kind: &Kind, format: u16, build: &str, body: &[u8]) -> [u8; HEADER] {
    let mut h = [0u8; HEADER];
    h[0..4].copy_from_slice(&kind.magic);
    h[4..6].copy_from_slice(&format.to_le_bytes());
    let b = build.as_bytes();
    let n = b.len().min(16);
    h[8..8 + n].copy_from_slice(&b[..n]);
    h[24..28].copy_from_slice(&(body.len() as u32).to_le_bytes());
    h[28..32].copy_from_slice(&crc32(0, body).to_le_bytes());
    h
}

/// The header's body length and CRC when it is `kind`'s, in this format, for `build`, and its body fits the slot.
pub fn check_header(kind: &Kind, h: &[u8; HEADER], build: &str) -> Option<(u32, u32)> {
    let le32 = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    let b = build.as_bytes();
    let n = b.len().min(16);
    let id_ok = h[8..8 + n] == b[..n] && h[8 + n..24].iter().all(|&c| c == 0);
    let len = le32(24);
    let fits = (len as u64) + HEADER as u64 <= kind.slot.len() as u64;
    (h[0..4] == kind.magic && u16::from_le_bytes([h[4], h[5]]) == FORMAT && id_ok && fits && len > 0).then_some((len, le32(28)))
}

/// zlib's CRC-32, continued from `crc` (start at 0), a bit at a time: no 1 KB table in the image for a check made
/// once at power-on (30 KB, a few ms).
pub fn crc32(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// Reads `buf.len()` bytes of the SPI flash at an address: false when it can't.
pub type ReadFn = fn(u32, &mut [u8]) -> bool;

/// The reader, as a `ReadFn`'s address (0: none set).
static READER: AtomicUsize = AtomicUsize::new(0);
/// Which kinds [`mount`] found good (bit i: `KINDS[i]`), and their body lengths.
static OK: AtomicU8 = AtomicU8::new(0);
static LEN: [AtomicU32; KINDS.len()] = [const { AtomicU32::new(0) }; KINDS.len()];

/// Sets the reader (the firmware: its store's raw read; the simulator: its part files). Call [`mount`] after.
pub fn set_reader(f: ReadFn) {
    READER.store(f as usize, Relaxed);
}

/// Whether a reader was set (a host build without one uses its built-in parts).
pub fn has_reader() -> bool {
    READER.load(Relaxed) != 0
}

/// 读任意 SPI 地址（地图包等不带头部的数据直接用它）。
pub fn read_raw(addr: u32, buf: &mut [u8]) -> bool {
    read(addr, buf)
}

fn read(addr: u32, buf: &mut [u8]) -> bool {
    let f = READER.load(Relaxed);
    if f == 0 {
        return false;
    }
    // SAFETY: only `set_reader` stores here, and it stores a `ReadFn`.
    let f: ReadFn = unsafe { core::mem::transmute::<usize, ReadFn>(f) };
    f(addr, buf)
}

/// Checks one part through `read`: its body length when the header is good for `build` and the body's CRC holds.
/// Reads the body in 256-byte pieces (a stack buffer: no RAM kept).
#[inline(never)]
pub fn check(kind: &Kind, build: &str, read: &mut dyn FnMut(u32, &mut [u8]) -> bool) -> Option<u32> {
    let mut h = [0u8; HEADER];
    if !read(kind.slot.start, &mut h) {
        return None;
    }
    let (len, crc) = check_header(kind, &h, build)?;
    let (mut c, mut at, mut buf) = (0u32, 0u32, [0u8; 256]);
    while at < len {
        let n = (len - at).min(buf.len() as u32) as usize;
        if !read(kind.slot.start + HEADER as u32 + at, &mut buf[..n]) {
            return None;
        }
        c = crc32(c, &buf[..n]);
        at += n as u32;
    }
    (c == crc).then_some(len)
}

/// Checks every part through the reader (at power-on, once the store is made; about 20 ms for 30 KB): which are
/// good, as bits of [`KINDS`]. A part not good is never read.
pub fn mount() -> u8 {
    let mut ok = 0;
    for (i, k) in KINDS.iter().enumerate() {
        let len = check(k, crate::BUILD, &mut read).unwrap_or(0);
        LEN[i].store(len, Relaxed);
        ok |= ((len != 0) as u8) << i;
    }
    OK.store(ok, Relaxed);
    mount_custom();
    mount_screen();
    mount_tail();
    ok
}

fn index(kind: &Kind) -> usize {
    KINDS.iter().position(|k| k.magic == kind.magic).unwrap_or(0)
}

/// How many parts are good, of how many: a host build with no reader set has its own, all of them.
pub fn count() -> (u32, u32) {
    let all = KINDS.len() as u32;
    if cfg!(not(target_os = "none")) && !has_reader() {
        return (all, all);
    }
    (OK.load(Relaxed).count_ones(), all)
}

/// Whether [`mount`] found the part good.
pub fn ok(kind: &Kind) -> bool {
    OK.load(Relaxed) & (1 << index(kind)) != 0
}

/// A good part's body length (0: not good).
pub fn len(kind: &Kind) -> u32 {
    if ok(kind) { LEN[index(kind)].load(Relaxed) } else { 0 }
}

/// Reads a good part's body bytes at `off`: false when the part isn't good or the bytes lie past its end.
pub fn read_body(kind: &Kind, off: u32, buf: &mut [u8]) -> bool {
    let end = off as u64 + buf.len() as u64;
    ok(kind) && end <= len(kind) as u64 && read(kind.slot.start + HEADER as u32 + off, buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    fn image(kind: &Kind, build: &str, body: &[u8]) -> Vec<u8> {
        let mut v = header(kind, build, body).to_vec();
        v.extend_from_slice(body);
        v
    }

    /// UPD-21: a part is used only when its kind, format, build ID and CRC all hold.
    #[test]
    fn a_part_is_good_only_for_its_build_and_crc() {
        let body = b"hello, parts".repeat(40);
        let img = image(&TEXT, "abc1234", &body);
        let mut rd = |a: u32, b: &mut [u8]| {
            let o = (a - TEXT.slot.start) as usize;
            img.get(o..o + b.len()).map(|s| b.copy_from_slice(s)).is_some()
        };
        assert_eq!(check(&TEXT, "abc1234", &mut rd), Some(body.len() as u32));
        assert_eq!(check(&TEXT, "abc1234+", &mut rd), None, "another build");
        assert_eq!(check(&TEXT, "abc123", &mut rd), None, "a prefix of the ID isn't the ID");
        assert_eq!(check(&LOGO, "abc1234", &mut rd), None, "another kind's magic");
        let mut bad = img.clone();
        bad[HEADER + 5] ^= 1;
        let mut rd2 = |a: u32, b: &mut [u8]| {
            let o = (a - TEXT.slot.start) as usize;
            bad.get(o..o + b.len()).map(|s| b.copy_from_slice(s)).is_some()
        };
        assert_eq!(check(&TEXT, "abc1234", &mut rd2), None, "a flipped bit");
        let blank = [0xFFu8; 64];
        let mut rd3 = |_a: u32, b: &mut [u8]| {
            b.copy_from_slice(&blank[..b.len()]);
            true
        };
        assert_eq!(check(&TEXT, "abc1234", &mut rd3), None, "an erased slot");
        let mut big = header(&TERM, "x", &[0; 4]);
        big[24..28].copy_from_slice(&(TERM.slot.len() as u32).to_le_bytes());
        assert_eq!(check_header(&TERM, &big, "x"), None, "a body past the slot");
    }

    #[test]
    fn crc_is_zlibs() {
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(crc32(0, b"1234"), b"56789"), crate::reader::crc32(0, b"123456789"));
    }

    /// The slots: each inside the region it belongs to, on sector boundaries, writable, apart.
    #[test]
    fn slots_are_writable_and_apart() {
        for k in &KINDS {
            assert!(crate::layout::writable(k.slot.start, k.slot.len() as u32), "{}", k.file);
            assert!(k.slot.start % 4096 == 0 && k.slot.end % 4096 == 0);
        }
        assert!(TEXT.slot == crate::layout::TEXT_PACK);
        const { assert!(LOGO.slot.end <= TERM.slot.start && TERM.slot.end <= SCREEN.slot.start && SCREEN.slot.end <= TAIL.slot.start && TAIL.slot.end <= crate::layout::SCREENS.end) };
        assert!(crate::layout::writable(SCREEN.slot.start, SCREEN.slot.len() as u32), "the full-screen picture goes where parts may write");
        assert!(crate::layout::writable(TAIL.slot.start, TAIL.slot.len() as u32), "the custom end tone goes where parts may write");
    }
}
