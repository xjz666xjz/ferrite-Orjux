//! 4-bit fonts and masks (`tools/mkassets.py` generates them into `assets.rs`).
//!
//! A font holds only the characters it is generated with (English: printable ASCII plus the few symbols the UI
//! draws), as a sorted list of code points beside the glyphs. Lookup is direct for the dense run at the start
//! (ASCII) and a binary search after it; a character the font lacks draws as '?'.

use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicUsize, Ordering};

/// A small direct-mapped cache of Chinese glyph bytes.  Drawing reads a glyph once a row from the SPI font
/// part; without this a screenful of Chinese re-read the same 18 bytes eleven times, which is what made the
/// keyboard and menus feel like they had to load after every key.  The cache is keyed by the Font4 that
/// asked (fonts share the CJK table but the reader has its own copy) and the glyph index.  Static atomics,
/// because the UI crate is no_std and the drawing path must not borrow a store.
/// 96 slots (128 until 0.9.9-beta4): a screenful of Chinese is 50-60 distinct characters, so 96 holds a screen
/// plus what a popup or the status bar adds, and the 640 bytes the slots gave back go to the stacks.
const GLYPH_CACHE_SLOTS: usize = 24; // Orjux 0.9.16-beta18: 48 -> 36 frees 324 B; 0.9.19-beta4 修复 F403A 黑屏: 36 -> 24 再让 324 B 给启动栈
const GLYPH_CACHE_WORDS: usize = 5; // 20 bytes: the biggest cell (12 x 12) is 18
static GLYPH_CACHE_BITS: [AtomicU32; GLYPH_CACHE_SLOTS * GLYPH_CACHE_WORDS] =
    [const { AtomicU32::new(0) }; GLYPH_CACHE_SLOTS * GLYPH_CACHE_WORDS];
static GLYPH_CACHE_FONT: [AtomicUsize; GLYPH_CACHE_SLOTS] = [const { AtomicUsize::new(0) }; GLYPH_CACHE_SLOTS];
static GLYPH_CACHE_INDEX: [AtomicU16; GLYPH_CACHE_SLOTS] = [const { AtomicU16::new(0) }; GLYPH_CACHE_SLOTS];
static GLYPH_CACHE_VALID: [AtomicBool; GLYPH_CACHE_SLOTS] = [const { AtomicBool::new(false) }; GLYPH_CACHE_SLOTS];

/// Reads a Chinese glyph through the cache: `table` tells the copies apart (a Font4's address),
/// `i` is the glyph's index in the CJK table, `n` its byte length (at most 20).
fn cached_glyph_bytes(c: &Cjk4, table: usize, i: usize, buf: &mut [u8], n: usize) -> bool {
    if n > GLYPH_CACHE_WORDS * 4 || buf.len() < n || i > u16::MAX as usize {
        return c.bits.read((i * n) as u32, &mut buf[..n]);
    }
    let slot = (i.wrapping_mul(31) ^ (table >> 4)) % GLYPH_CACHE_SLOTS;
    if GLYPH_CACHE_VALID[slot].load(Ordering::Acquire)
        && GLYPH_CACHE_FONT[slot].load(Ordering::Relaxed) == table
        && GLYPH_CACHE_INDEX[slot].load(Ordering::Relaxed) as usize == i
    {
        for w in 0..GLYPH_CACHE_WORDS {
            let word = GLYPH_CACHE_BITS[slot * GLYPH_CACHE_WORDS + w].load(Ordering::Relaxed);
            for b in 0..4 {
                let k = w * 4 + b;
                if k < n {
                    buf[k] = (word >> (8 * b)) as u8;
                }
            }
        }
        return true;
    }
    let mut tmp = [0u8; GLYPH_CACHE_WORDS * 4];
    if !c.bits.read((i * n) as u32, &mut tmp[..n]) {
        return false;
    }
    GLYPH_CACHE_VALID[slot].store(false, Ordering::Release);
    for w in 0..GLYPH_CACHE_WORDS {
        let mut word = 0u32;
        for b in 0..4 {
            let k = w * 4 + b;
            if k < n {
                word |= (tmp[k] as u32) << (8 * b);
            }
        }
        GLYPH_CACHE_BITS[slot * GLYPH_CACHE_WORDS + w].store(word, Ordering::Relaxed);
    }
    GLYPH_CACHE_FONT[slot].store(table, Ordering::Relaxed);
    GLYPH_CACHE_INDEX[slot].store(i as u16, Ordering::Relaxed);
    GLYPH_CACHE_VALID[slot].store(true, Ordering::Release);
    buf[..n].copy_from_slice(&tmp[..n]);
    true
}

/// A small cache of the plain (non-run-length) fonts' Latin glyph bytes.  Those glyphs are read from the
/// SPIfont part once per row too (a 12 px cell is 72 bytes, a 15 px one 113), so a keyboard row of ASCII re-read
/// every character eleven times.  Chinese has the cache above; this covers the rest of the interface.
/// 24, not 32 (beta7, Dec 2, 2026): eight slots' 1 KB of bits go back to the stack, which the SSTV decoder's
/// return to its slot (beta5) left only 22.1 KB of — less than the 22.5 KB the boot path is known to need.
const PLAIN_CACHE_SLOTS: usize = 1;
const PLAIN_CACHE_BYTES: usize = 128; // the biggest plain glyph: 15 x 15, 113 bytes
const PLAIN_CACHE_WORDS: usize = PLAIN_CACHE_BYTES / 4;
static PLAIN_CACHE_BITS: [AtomicU32; PLAIN_CACHE_SLOTS * PLAIN_CACHE_WORDS] =
    [const { AtomicU32::new(0) }; PLAIN_CACHE_SLOTS * PLAIN_CACHE_WORDS];
static PLAIN_CACHE_FONT: [AtomicUsize; PLAIN_CACHE_SLOTS] = [const { AtomicUsize::new(0) }; PLAIN_CACHE_SLOTS];
static PLAIN_CACHE_OFF: [AtomicU32; PLAIN_CACHE_SLOTS] = [const { AtomicU32::new(0) }; PLAIN_CACHE_SLOTS];
static PLAIN_CACHE_LEN: [AtomicU16; PLAIN_CACHE_SLOTS] = [const { AtomicU16::new(0) }; PLAIN_CACHE_SLOTS];
static PLAIN_CACHE_VALID: [AtomicBool; PLAIN_CACHE_SLOTS] = [const { AtomicBool::new(false) }; PLAIN_CACHE_SLOTS];

fn cached_plain_bytes(f: &Font4, off: u32, n: usize, buf: &mut [u8]) -> bool {
    if n > PLAIN_CACHE_BYTES || buf.len() < n {
        return f.bits.read(off, &mut buf[..n]);
    }
    let table = f as *const Font4 as usize;
    let slot = ((off as usize).wrapping_mul(31) ^ (table >> 4)) % PLAIN_CACHE_SLOTS;
    if PLAIN_CACHE_VALID[slot].load(Ordering::Acquire)
        && PLAIN_CACHE_FONT[slot].load(Ordering::Relaxed) == table
        && PLAIN_CACHE_OFF[slot].load(Ordering::Relaxed) == off
        && PLAIN_CACHE_LEN[slot].load(Ordering::Relaxed) as usize == n
    {
        for w in 0..PLAIN_CACHE_WORDS {
            let word = PLAIN_CACHE_BITS[slot * PLAIN_CACHE_WORDS + w].load(Ordering::Relaxed);
            for b in 0..4 {
                let k = w * 4 + b;
                if k < n {
                    buf[k] = (word >> (8 * b)) as u8;
                }
            }
        }
        return true;
    }
    let mut tmp = [0u8; PLAIN_CACHE_BYTES];
    if !f.bits.read(off, &mut tmp[..n]) {
        return false;
    }
    PLAIN_CACHE_VALID[slot].store(false, Ordering::Release);
    for w in 0..PLAIN_CACHE_WORDS {
        let mut word = 0u32;
        for b in 0..4 {
            let k = w * 4 + b;
            if k < n {
                word |= (tmp[k] as u32) << (8 * b);
            }
        }
        PLAIN_CACHE_BITS[slot * PLAIN_CACHE_WORDS + w].store(word, Ordering::Relaxed);
    }
    PLAIN_CACHE_FONT[slot].store(table, Ordering::Relaxed);
    PLAIN_CACHE_OFF[slot].store(off, Ordering::Relaxed);
    PLAIN_CACHE_LEN[slot].store(n as u16, Ordering::Relaxed);
    PLAIN_CACHE_VALID[slot].store(true, Ordering::Release);
    buf[..n].copy_from_slice(&tmp[..n]);
    true
}

/// A direct-mapped cache of glyph *lookups* (font + code point → the glyph record).  The record's bytes are
/// cached below, but the lookup itself is what cost the most on the radio: the code tables live on the SPI
/// font part, so `Font4::glyph` binary-searched the part (a dozen 2-byte reads) once per character per row
/// drawn, and a Chinese screen redrew thousands of rows.  With the answer in RAM a row costs no bus time at
/// all, which is what made the menus and the quick settings feel like they loaded after every key.
/// 128 slots: a screenful of text is 100-150 distinct characters.
const LOOKUP_SLOTS: usize = 32; // Orjux 0.9.19-beta4: 64 -> 32；原 48 配合 & (N-1) 实际只用到 32 槽，改 32 后容量不变、直读全部槽位
/// The slot's key: the font that asked (`Font4` address >> 4) and the code point.
static LOOKUP_FONT: [AtomicU32; LOOKUP_SLOTS] = [const { AtomicU32::new(0) }; LOOKUP_SLOTS];
static LOOKUP_CODE: [AtomicU32; LOOKUP_SLOTS] = [const { AtomicU32::new(0) }; LOOKUP_SLOTS];
/// The record, in three words: offset; w, h, x, y; advance and the `cjk` flag.
static LOOKUP_A: [AtomicU32; LOOKUP_SLOTS] = [const { AtomicU32::new(0) }; LOOKUP_SLOTS];
static LOOKUP_B: [AtomicU32; LOOKUP_SLOTS] = [const { AtomicU32::new(0) }; LOOKUP_SLOTS];
static LOOKUP_C: [AtomicU32; LOOKUP_SLOTS] = [const { AtomicU32::new(0) }; LOOKUP_SLOTS];
static LOOKUP_VALID: [AtomicBool; LOOKUP_SLOTS] = [const { AtomicBool::new(false) }; LOOKUP_SLOTS];

fn lookup_slot(f: &Font4, c: u32) -> usize {
    ((c as usize).wrapping_mul(31) ^ ((f as *const Font4 as usize) >> 4)) & (LOOKUP_SLOTS - 1)
}

/// The cached record for `c` in `f`, if this slot holds exactly that.
fn lookup_get(f: &Font4, c: u32) -> Option<Glyph4> {
    let i = lookup_slot(f, c);
    if !LOOKUP_VALID[i].load(Ordering::Acquire) {
        return None;
    }
    let font = (f as *const Font4 as usize >> 4) as u32;
    if LOOKUP_CODE[i].load(Ordering::Relaxed) != c || LOOKUP_FONT[i].load(Ordering::Relaxed) != font {
        return None;
    }
    let b = LOOKUP_B[i].load(Ordering::Relaxed);
    let c3 = LOOKUP_C[i].load(Ordering::Relaxed);
    Some(Glyph4 {
        off: LOOKUP_A[i].load(Ordering::Relaxed),
        w: b as u8,
        h: (b >> 8) as u8,
        x: (b >> 16) as u8 as i8,
        y: (b >> 24) as u8 as i8,
        adv: c3 as u8,
        cjk: c3 & 0x100 != 0,
    })
}

fn lookup_put(f: &Font4, c: u32, g: Glyph4) {
    let i = lookup_slot(f, c);
    LOOKUP_VALID[i].store(false, Ordering::Release);
    LOOKUP_FONT[i].store((f as *const Font4 as usize >> 4) as u32, Ordering::Relaxed);
    LOOKUP_CODE[i].store(c, Ordering::Relaxed);
    LOOKUP_A[i].store(g.off, Ordering::Relaxed);
    LOOKUP_B[i].store(g.w as u32 | (g.h as u32) << 8 | (g.x as u8 as u32) << 16 | (g.y as u8 as u32) << 24, Ordering::Relaxed);
    LOOKUP_C[i].store(g.adv as u32 | (g.cjk as u32) << 8, Ordering::Relaxed);
    LOOKUP_VALID[i].store(true, Ordering::Release);
}

#[derive(Clone, Copy)]
pub struct Glyph4 {
    /// Offset of the glyph's pixels in `bits` (two pixels per byte, or one bit for the Chinese table).
    pub off: u32,
    pub w: u8,
    pub h: u8,
    pub x: i8,
    pub y: i8,
    pub adv: u8,
    /// Its pixels are in the [`Font4`]'s Chinese table (`cjk`), not the font's own `bits`.
    pub cjk: bool,
}

/// A table of font data: in the MCU's flash on a host build, or on the SPI flash in the radio (省内存版).
/// The part is read one element at a time; nothing is copied into RAM.
pub enum Table<T: 'static> {
    Mem(&'static [T]),
    Part { off: u32, n: u32 },
}

/// An element that [`Table`] can read from the font part.
pub trait Packed: Copy {
    const SIZE: usize;
    fn unpack(b: &[u8]) -> Self;
}

impl Packed for u8 {
    const SIZE: usize = 1;
    fn unpack(b: &[u8]) -> Self { b[0] }
}

impl Packed for u16 {
    const SIZE: usize = 2;
    fn unpack(b: &[u8]) -> Self { u16::from_le_bytes([b[0], b[1]]) }
}

impl Packed for Glyph4 {
    const SIZE: usize = 10;
    fn unpack(b: &[u8]) -> Self {
        Glyph4 {
            off: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            w: b[4],
            h: b[5],
            x: b[6] as i8,
            y: b[7] as i8,
            adv: b[8],
            cjk: b[9] != 0,
        }
    }
}

impl<T: Packed> Table<T> {
    pub const fn mem(s: &'static [T]) -> Self { Table::Mem(s) }
    pub const fn part(off: u32, n: u32) -> Self { Table::Part { off, n } }

    pub fn len(&self) -> usize {
        match self {
            Table::Mem(s) => s.len(),
            Table::Part { n, .. } => *n as usize,
        }
    }

    pub fn get(&self, i: usize) -> Option<T> {
        match self {
            Table::Mem(s) => s.get(i).copied(),
            Table::Part { off, n } => {
                if i >= *n as usize { return None; }
                let mut b = [0u8; 11];
                let size = T::SIZE;
                let at = off + (i * size) as u32;
                if ferrite_core::part::read_body(&ferrite_core::part::FONT, at, &mut b[..size]) {
                    Some(T::unpack(&b[..size]))
                } else { None }
            }
        }
    }

}

impl Table<u8> {
    /// Reads `buf.len()` bytes at byte `at`.
    pub fn read(&self, at: u32, buf: &mut [u8]) -> bool {
        match self {
            Table::Mem(s) => match s.get(at as usize..at as usize + buf.len()) {
                Some(v) => { buf.copy_from_slice(v); true }
                None => false,
            },
            Table::Part { off, n } => {
                if at as u64 + buf.len() as u64 > *n as u64 { return false; }
                ferrite_core::part::read_body(&ferrite_core::part::FONT, off + at, buf)
            }
        }
    }
}

impl Table<u16> {
    pub fn binary_search(&self, key: u16) -> Result<usize, usize> {
        let (mut lo, mut hi) = (0usize, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.get(mid) {
                Some(v) if v < key => lo = mid + 1,
                Some(v) if v > key => hi = mid,
                Some(_) => return Ok(mid),
                None => return Err(lo),
            }
        }
        Err(lo)
    }
}

pub struct Font4 {
    pub line_h: u8,
    pub ascent: u8,
    /// Each glyph's pixels run-length encoded as a [`Mask4`]'s (the big fonts), not two pixels per byte.
    pub rle: bool,
    /// The characters, sorted; `glyphs[i]` draws `codes[i]`.
    pub codes: Table<u16>,
    pub glyphs: Table<Glyph4>,
    pub bits: Table<u8>,
    /// The Chinese glyphs (the zh build, tools/mkassets.py): one table shared by the UI's fonts, looked up when
    /// the font's own characters don't have the code point.
    pub cjk: Option<&'static Cjk4>,
    /// How many pixels one Chinese glyph pixel covers (2 for the name fonts: 12 px glyphs at 24 px, a name
    /// at 16 bytes can be five characters, and a small glyph would waste the card).
    pub cjk_scale: u8,
    /// Draw the Chinese glyphs a pixel wider (the bold UI fonts; the one table serves both weights).
    pub cjk_bold: bool,
}

/// The Chinese glyphs, 12 px, shared: a font of its own so four fonts don't carry four copies of it.
pub struct Cjk4 {
    pub codes: Table<u16>,
    pub bits: Table<u8>,
    /// The 12 px pixel font is one bit a pixel (ink or no ink), the cell's w*h pixels as one run of bits,
    /// most significant bit first: a quarter the flash of two pixels a byte, and it loses nothing, the pixels
    /// being black or white already. Every glyph is the same cell (tools/mkassets.py), so a glyph's byte offset
    /// is its index times ceil(w*h/8).
    pub one_bit: bool,
    /// Every glyph is the same cell: `cols` wide, `rows` tall, ink top `y`, pen at `x`, advance `adv` — so the
    /// table needs no per-glyph record (省内存版: 3761 of 3793 glyphs were that cell already).
    pub cols: u8,
    pub rows: u8,
    pub x: i8,
    pub y: i8,
    pub adv: u8,
}

impl Cjk4 {
    /// Bytes a glyph takes: the cell's pixels packed as one run of bits.
    pub fn stride(&self) -> usize {
        (self.cols as usize * self.rows as usize + 7) / 8
    }

    /// The glyph's bytes (the cell's bits), read into `buf`: the caller's stack, no font copy in RAM.
    pub fn glyph_bytes(&self, i: usize, buf: &mut [u8]) -> usize {
        let n = self.stride();
        if n <= buf.len() && cached_glyph_bytes(self, self as *const Cjk4 as usize, i, buf, n) { n } else { 0 }
    }

    /// The `i`th code's glyph, computed from the shared cell.
    pub fn at(&self, i: usize) -> Glyph4 {
        Glyph4 { off: (i * self.stride()) as u32, w: self.cols, h: self.rows, x: self.x, y: self.y, adv: self.adv, cjk: true }
    }
}

/// A pixel of a Chinese glyph: the cell's pixels are one run of bits from `off` (its byte in the table), so
/// the pixel at (x, y) is bit `off * 8 + y * w + x`.
pub fn cjk_bit(bits: &[u8], off: u32, w: usize, x: usize, y: usize) -> u8 {
    let k = off as usize * 8 + y * w + x;
    match bits.get(k / 8) {
        Some(b) if (b >> (7 - k % 8)) & 1 != 0 => 15,
        _ => 0,
    }
}

impl Font4 {
    /// The glyph for a code point, if the font has it: the RAM cache first, the SPI tables only on a miss.
    pub fn glyph(&self, c: u32) -> Option<Glyph4> {
        if let Some(g) = lookup_get(self, c) {
            return Some(g);
        }
        let g = self.glyph_slow(c)?;
        lookup_put(self, c, g);
        Some(g)
    }

    /// The lookup itself: a dense run's index, else a binary search of the font's codes, else the Chinese table.
    fn glyph_slow(&self, c: u32) -> Option<Glyph4> {
        let first = self.codes.get(0)? as u32;
        // the dense run: index = c - first
        if let Some(code) = self.codes.get(c.wrapping_sub(first) as usize) {
            if code as u32 == c {
                return self.glyphs.get((c - first) as usize);
            }
        }
        let c = u16::try_from(c).ok()?;
        if let Ok(i) = self.codes.binary_search(c) {
            return self.glyphs.get(i);
        }
        let f = self.cjk?;
        let i = f.codes.binary_search(c).ok()?;
        Some(f.at(i)).filter(|g| g.adv != 0)
    }

    /// The glyph's pixels, read into `buf`: the font's own bytes, or the Chinese table's.
    /// The Chinese font is 18 bytes a glyph. The others are read whole (a run-length glyph needs its whole
    /// run to be decoded row by row); 512 bytes is more than any of them.
    pub fn glyph_bytes(&self, g: &Glyph4, buf: &mut [u8; 512]) -> usize {
        if g.cjk {
            let Some(c) = self.cjk else { return 0 };
            let n = c.stride();
            if n > buf.len() { return 0; }
            let i = g.off as usize / n;
            if cached_glyph_bytes(c, self as *const Font4 as usize, i, buf, n) { n } else { 0 }
        } else {
            if g.off as usize >= self.bits.len() { return 0; }
            let left = self.bits.len() - g.off as usize;
            let n = if self.rle {
                left.min(buf.len())
            } else {
                ((g.w as usize * g.h as usize + 1) / 2).min(left).min(buf.len())
            };
            if n == 0 { return 0; }
            let ok = if self.rle {
                self.bits.read(g.off, &mut buf[..n])
            } else {
                cached_plain_bytes(self, g.off, n, &mut buf[..n])
            };
            if ok { n } else { 0 }
        }
    }

    pub fn has(&self, c: char) -> bool {
        self.glyph(c as u32).is_some()
    }
}

/// A 4-bit mask: rows top to bottom, either two pixels per byte or run-length encoded (`rle`, the format
/// `tools/mkassets.py` documents: per row, runs of 0, runs of 15 and literal pixels).
pub struct Mask4 {
    pub w: u8,
    pub h: u8,
    pub rle: bool,
    pub bits: &'static [u8],
}

/// A mask's rows, one at a time, top to bottom: no frame buffer, nothing on the heap. Damaged data reads as
/// empty pixels rather than panicking.
pub struct MaskRows<'a> {
    m: &'a Mask4,
    /// Byte position (RLE) or pixel index (plain).
    pos: usize,
}

impl<'a> MaskRows<'a> {
    pub fn new(m: &'a Mask4) -> Self {
        MaskRows { m, pos: 0 }
    }

    /// The next row's pixels (0-15) into out[..w].
    pub fn next_row(&mut self, out: &mut [u8]) {
        let w = (self.m.w as usize).min(out.len());
        let bits = self.m.bits;
        let nib = |k: usize| bits.get(k >> 1).map_or(0, |&b| if k & 1 == 0 { b >> 4 } else { b & 15 });
        if !self.m.rle {
            for (i, px) in out[..w].iter_mut().enumerate() {
                *px = nib(self.pos + i);
            }
            self.pos += self.m.w as usize;
            return;
        }
        rle_row(bits, &mut self.pos, w, out);
    }
}

/// One run-length encoded row (the format [`Mask4`] names) from `bits` at byte `pos` into out[..w], `pos` moved
/// to the next row. Damaged data reads as empty pixels.
pub fn rle_row(bits: &[u8], pos: &mut usize, w: usize, out: &mut [u8]) {
    let nib = |k: usize| bits.get(k >> 1).map_or(0, |&b| if k & 1 == 0 { b >> 4 } else { b & 15 });
    let mut x = 0;
    while x < w {
        let Some(&t) = bits.get(*pos) else {
            out[x..w].fill(0);
            return;
        };
        *pos += 1;
        match t >> 6 {
            0 | 1 => {
                let n = ((t & 63) as usize + 1).min(w - x);
                out[x..x + n].fill(if t & 0x40 != 0 { 15 } else { 0 });
                x += n;
            }
            _ => {
                let n = (t & 127) as usize + 1;
                for i in 0..n.min(w - x) {
                    out[x + i] = nib(*pos * 2 + i);
                }
                *pos += n.div_ceil(2);
                x += n.min(w - x);
            }
        }
    }
}

