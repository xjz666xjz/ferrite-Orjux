//! The boot logo's artwork as an SPI part (decision 335, UPD-23): its 112 px masks (the orange fruit, the green leaf,
//! and the grey outline/stem, run-length encoded as `tools/mkassets.py` writes them) live on the SPI flash
//! ([`ferrite_core::part::LOGO`]), not in the MCU's. Without the part (missing, another build's, damaged) the boot
//! screen shows the wordmark alone. The reader and restorer have no parts: `static-logo` builds the masks in.
//!
//! Body: ring length u16, windings length u16, the ring's bytes, the windings' bytes, then the edge's bytes (an older
//! body ends after the windings; its edge rows read empty and the mark has no outline).
//!
//! The masks are streamed a row at a time through a 256-byte window ([`Rows`]): no RAM kept, about 2.5 KB read per
//! drawing. Only the boot screen draws them (its animation, then the still logo).
//!
//! Orjux 0.9.16-beta13: the owner's own picture can also be the full screen, 240 x 320 in 256 colours (header format
//! [`part::FORMAT_SCREEN`]; [`screen`] tells, [`draw_screen`] draws it). The 112 px mark's format still reads.

use crate::font4::rle_row;
use crate::panel::{Panel, W};
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use ferrite_core::part;

/// Whether the boot screen asks for the owner's own picture ([`part::CUSTOM`]) rather than the release's fruit.
/// Set by the boot task from the setting; when the custom part is missing, every reader falls back to the logo.
static CUSTOM: AtomicBool = AtomicBool::new(false);

/// The boot screen picks the owner's picture (`on`) or the release's fruit (`off`). Call before drawing.
pub fn set_custom(on: bool) {
    CUSTOM.store(on, Relaxed);
}

/// The part the next drawing reads: the owner's picture when it is picked and mounted, the release's logo otherwise.
fn source() -> &'static part::Kind {
    if CUSTOM.load(Relaxed) && part::custom_ok() { &part::CUSTOM } else { &part::LOGO }
}

/// The source part's body length (0: none).
fn source_len(kind: &part::Kind) -> u32 {
    if kind.magic == part::CUSTOM.magic { part::custom_len() } else { part::len(kind) }
}

/// Reads the source part's body bytes: the custom picture's own reader or a [`part::KINDS`] one.
fn source_read(kind: &part::Kind, off: u32, buf: &mut [u8]) -> bool {
    if kind.magic == part::CUSTOM.magic { part::read_custom_body(off, buf) } else { part::read_body(kind, off, buf) }
}

/// The masks' size, px.
pub const SIZE: usize = 112;
/// Which mask: the fruit, the leaf, the outline/stem.
pub const RING: usize = 0;
pub const WIND: usize = 1;
pub const EDGE: usize = 2;

/// The masks as built in (the packer, tests, the simulators without parts, and the reader/restorer's static logo).
#[cfg(any(not(target_os = "none"), feature = "static-logo"))]
fn builtin() -> [&'static [u8]; 3] {
    [crate::assets::LOGO112_RING.bits, crate::assets::LOGO112_WIND.bits, crate::assets::LOGO112_EDGE.bits]
}

/// The part's body (host builds: the packer writes it).
#[cfg(feature = "std")]
pub fn body() -> std::vec::Vec<u8> {
    let [r, w, e] = builtin();
    let mut v = std::vec::Vec::new();
    v.extend_from_slice(&(r.len() as u16).to_le_bytes());
    v.extend_from_slice(&(w.len() as u16).to_le_bytes());
    v.extend_from_slice(r);
    v.extend_from_slice(w);
    v.extend_from_slice(e);
    v
}

/// Whether there is a logo to draw (a host with no reader set: the built-in masks). A picked custom picture that
/// isn't there (never uploaded, damaged) leaves the release's logo, which is always in an update.
pub fn present() -> bool {
    if cfg!(feature = "static-logo") || (cfg!(not(target_os = "none")) && !part::has_reader()) {
        return true;
    }
    match source() {
        k if k.magic == part::CUSTOM.magic => part::custom_ok(),
        k => part::ok(k),
    }
}

/// The full-screen picture's palette bytes at the start of the body (256 RGB565, little-endian); the pixels follow.
const SCREEN_PAL: u32 = 512;

/// Whether the boot screen shows the owner's full-screen picture (mounted: [`part::SCREEN`], format 2), 240 x 320.
pub fn screen() -> bool {
    CUSTOM.load(Relaxed) && part::screen_ok()
}

/// Draws rows `y0..y1` of the full-screen picture at the top of the screen, a row at a time: each palette index into
/// the part's 256 colours (RGB565). Called by the boot screen ([`crate::boot`]).
#[inline(never)]
pub fn draw_screen(lcd: &mut dyn Panel, y0: i32, y1: i32) {
    let (mut pal, mut raw) = ([0u16; 256], [0u8; 512]);
    if !part::read_screen_body(0, &mut raw) {
        return;
    }
    for (i, c) in pal.iter_mut().enumerate() {
        *c = u16::from_le_bytes([raw[2 * i], raw[2 * i + 1]]);
    }
    let (mut idx, mut row) = ([0u8; W as usize], [0u16; W as usize]);
    lcd.window(0, y0, W - 1, y1 - 1);
    for y in y0..y1 {
        if !part::read_screen_body(SCREEN_PAL + (y as u32) * W as u32, &mut idx) {
            break;
        }
        for (o, &i) in row.iter_mut().zip(idx.iter()) {
            *o = pal[i as usize];
        }
        lcd.push_buf(&row);
    }
}

/// A mask's rows in turn, from the part (or the built-in masks).
pub struct Rows {
    /// The mask's bytes in the body: start and end.
    start: u32,
    end: u32,
    /// The next row's byte, relative to `start`.
    pos: u32,
    /// The window: `n` bytes from `at` (relative to `start`).
    win: [u8; 256],
    at: u32,
    n: usize,
    #[cfg(any(not(target_os = "none"), feature = "static-logo"))]
    host: Option<&'static [u8]>,
}

impl Rows {
    /// Mask `which` ([`RING`] or [`WIND`]); with no part, rows read empty.
    pub fn new(which: usize) -> Rows {
        let mut r = Rows {
            start: 0,
            end: 0,
            pos: 0,
            win: [0; 256],
            at: 0,
            n: 0,
            #[cfg(any(not(target_os = "none"), feature = "static-logo"))]
            host: None,
        };
        #[cfg(any(not(target_os = "none"), feature = "static-logo"))]
        if !part::has_reader() {
            r.host = Some(builtin()[which.min(EDGE)]);
            return r;
        }
        let kind = source();
        let mut h = [0u8; 4];
        if source_read(kind, 0, &mut h) {
            let (lr, lw) = (u16::from_le_bytes([h[0], h[1]]) as u32, u16::from_le_bytes([h[2], h[3]]) as u32);
            (r.start, r.end) = match which {
                RING => (4, 4 + lr),
                WIND => (4 + lr, 4 + lr + lw),
                _ => (4 + lr + lw, source_len(kind).max(4 + lr + lw)),
            };
        }
        r
    }

    /// The next row's pixels (0-15) into out[..SIZE].
    pub fn next_row(&mut self, out: &mut [u8]) {
        let w = SIZE.min(out.len());
        #[cfg(any(not(target_os = "none"), feature = "static-logo"))]
        if let Some(b) = self.host {
            let mut p = self.pos as usize;
            rle_row(b, &mut p, w, out);
            self.pos = p as u32;
            return;
        }
        let len = self.end - self.start;
        // A row is at most about 120 bytes: refill while less than 128 are left in the window.
        if self.at + (self.n as u32) < len.min(self.pos + 128) || self.pos < self.at {
            let n = (len - self.pos).min(self.win.len() as u32) as usize;
            let ok = source_read(source(), self.start + self.pos, &mut self.win[..n]);
            (self.at, self.n) = (self.pos, if ok { n } else { 0 });
        }
        let mut p = (self.pos - self.at) as usize;
        rle_row(&self.win[..self.n], &mut p, w, out);
        self.pos = self.at + p as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{LOGO112_EDGE, LOGO112_RING, LOGO112_WIND};
    use crate::font4::MaskRows;

    /// UPD-23: the streamed rows (here the built-in masks) are the masks' own rows.
    #[test]
    fn rows_are_the_masks() {
        for (which, m) in [(RING, &LOGO112_RING), (WIND, &LOGO112_WIND), (EDGE, &LOGO112_EDGE)] {
            let (mut a, mut b) = (Rows::new(which), MaskRows::new(m));
            for _ in 0..SIZE {
                let (mut x, mut y) = ([0u8; SIZE], [0u8; SIZE]);
                a.next_row(&mut x);
                b.next_row(&mut y);
                assert_eq!(x, y);
            }
        }
    }
}
