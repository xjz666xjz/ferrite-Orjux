//! POCSAG transmit (report 2b, Dec 10 2026): a pager message as the samples DAC1 plays, so the radio pages a
//! pager instead of only reading one. The codewords are `upocsag::encode`'s, the same the receiver checks against;
//! here they go out as baseband NRZ 2-FSK, at the decoder's speeds and POCSAG's ±4.5 kHz deviation, which is what
//! a pager's discriminator expects on a narrow FM channel.
//!
//! Orjux 0.9.16-beta19: the DAC path puts the NRZ baseband level itself (not a phase-flipped audio tone), [`LEVEL`]
//! calibrated to about ±4.5 kHz in the `data` TX audio set-up (bench: 5500 -> 4.2 kHz, linear); the DAC-to-air chain
//! inverts, so bit 1 is the lower frequency.
//!
//! Orjux 0.9.16-beta21/beta5: pages go through the BK4829's own FSK modem instead of the DAC-to-microphone chain.
//! Two beta5 mistakes broke the modem path after the byte order was fixed: REG_47<0> is AF_TX_BYPASS on the BK4829
//! (it mutes all TX audio, the FSK Tone2 output included), and REG_40 = 0x19FC was about 30x too much deviation
//! (stock's 0x50A with tone gain 0x43 is the ±4.5 kHz the on-air path was calibrated for). The ordinary key-up
//! already leaves the right filters and stock deviation; the FSK modem's Tone2 output bypasses the voice filter
//! chain, so no pager-specific filter bypass or deviation override is needed. A FIFO word's low byte goes on air
//! first, so each 16-bit FIFO word is packed little-endian (first on-air byte in the low half); the hardware frame
//! carries 16 preamble bytes + 4 sync bytes (set to the same alternating byte), and the FIFO begins with enough
//! alternating bytes to make a 1056-bit preamble (well past POCSAG's 576-bit minimum for battery-saving pagers)
//! before the codewords. [`HW_TX_INVERT`] maps the chip's FSK polarity to POCSAG's (0 = high frequency, 1 = low).

use upocsag::encode::{encode, Content, PREAMBLE_BITS};

/// The speeds, as [`ferrite_core::pagerrx::BAUDS`] lists them (DEC-23.2): 1200 and 2400 are the common ones, 512 a
/// legacy speed some pagers still use; 1600 appended for Orjux pager experiments (48 kHz / 1600 = 30 samples a bit).
pub const BAUDS: [u16; 4] = [1200, 2400, 512, 1600];

/// The deviation: ±4.5 kHz is the usual POCSAG shift on a 12.5 kHz channel.
pub const SHIFT_HZ: i32 = 4_500;
/// The DAC sample for one NRZ level: 5500 made 4.2 kHz deviation in the `data` audio set-up (linear), so
/// 5500 * 4500 / 4200 ≈ 5_900 makes ±4.5 kHz. Positive goes out as negative deviation (the chain inverts),
/// which is POCSAG's 1.
pub const LEVEL: i16 = 5_900;

/// What the transmit channel carries: a picture (SSTV) or a page (POCSAG). One channel, so the DSP task's select
/// keeps its four branches.
#[derive(Clone, Copy)]
pub enum Job {
    Picture(crate::sstv::Send),
    /// `text` is already in on-air form: raw digits when `numeric`, else 7-bit symbols from [`encode_body`]
    /// (SI/SO mode switches, GB2312 byte pairs, EOT).
    Page { address: u32, function: u8, baud: u16, text: [u8; BODY_MAX], n: u8, numeric: bool, invert: bool },
    /// MDC1200 的 PTT-ID（beta18）：26 字节 1200 波特 FFSK，软件调制，走 DAC1。
    Mdc { op: u8, id: u16 },
    /// 自定义尾音（0.9.16-beta20）：SPI 尾音槽的 μ-law 样本由 DSP 任务按 DAC1 半块直接播。
    Tail,
}

/// Most 7-bit symbols a page body can hold: 40 ASCII bytes + SI + EOT with three spare.
pub const BODY_MAX: usize = 48;

/// A message's bits: 576 of preamble, then the codewords, most significant bit first, as `upocsag` sends them.
/// Orjux (beta9): room for two more batches than a 40-byte page needs. The 40-byte page with `address & 7 == 7`
/// (14 start words) was exactly this size, and its last codeword's last bit fell off the end.
pub const MAX_BITS: usize = 576 + 34 * 32;

#[derive(Clone)]
pub struct Bits {
    b: [u8; MAX_BITS / 8],
    n: usize,
}

impl Bits {
    /// The bits of one transmission: the preamble, then `encode`'s codewords. The address is the pager's capcode
    /// (21 bits) and the function its 2-bit function code (3 alpha, 0 numeric, 1 tone). A stored capcode can be
    /// outside 21 bits (the cable writes it as a plain u32): clamped here rather than left to `encode`'s assert,
    /// which faults and restarts the radio on a key press.
    pub fn new(address: u32, function: u8, content: Content<'_>) -> Bits {
        let address = address & 0x1F_FFFF;
        let function = function & 3;
        let mut b = Bits { b: [0; MAX_BITS / 8], n: 0 };
        b.push(false); // the preamble's first 0, then the alternation below
        while b.n < PREAMBLE_BITS {
            b.push(b.n % 2 == 1);
        }
        encode(address, function, content, |w| {
            for i in (0..32).rev() {
                b.push(w >> i & 1 != 0);
            }
        });
        b
    }

    /// A page's bits from raw UTF-8 text (tests and the DAC path convenience): [`encode_body`] first, then
    /// [`Bits::body`]. The 2-bit function code is the pager's sub-address (编组 A/B/C/D = 0/1/2/3), independent
    /// of the encoding. Empty text is a tone-only page.
    pub fn page(address: u32, function: u8, text: &[u8]) -> Bits {
        let (body, n, numeric) = encode_body(text);
        Bits::body(address, function, &body[..n as usize], numeric)
    }

    /// A page from a body already encoded by [`encode_body`]: numeric BCD when `numeric`, otherwise the 7-bit
    /// symbol stream as-is (the caller included SI/SO switches and the trailing EOT).
    pub fn body(address: u32, function: u8, text: &[u8], numeric: bool) -> Bits {
        with_page(address, function, text, numeric, |address, function, content| Bits::new(address, function, content))
    }

    fn push(&mut self, one: bool) {
        if self.n < MAX_BITS {
            if one {
                self.b[self.n / 8] |= 0x80 >> (self.n % 8);
            }
            self.n += 1;
        }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    pub fn bit(&self, i: usize) -> bool {
        i < self.n && self.b[i / 8] >> (7 - i % 8) & 1 != 0
    }
}

/// Whether `text` is a numeric page: all characters are in the numeric alphabet (digits, space, `U`, `-`, `.`,
/// `]`, `[`, `*`, `(`), so function 0 sends it as digits rather than alphanumeric garbage.
pub fn numeric_text(text: &[u8]) -> bool {
    !text.is_empty() && text.iter().all(|c| b"0123456789.U -][*()".contains(c))
}

/// The BK4829's FSK polarity against POCSAG: beta6 had `true` (chip bit = complement of the page bit) and a
/// Motorola Advisor 汉字机 whose code plug says "相位 正" only rang with the radio's phase 反. Beta7 flipped this
/// to `false`, but Orjux 0.9.16 field feedback (Dec 22 2026) showed both a low-speed and a high-speed pager coded
/// "相位 正" still only decode when the radio's phase is 反: the chip's FIFO words really are the complement of
/// POCSAG's logical bits, so back to `true`: the default 正 sends the complement (0x55 fill) and 反 inverts it again.
pub const HW_TX_INVERT: bool = true;

/// Whether the chip's bits are the complement of the POCSAG logical bits for the selected pager phase.
pub fn hw_flip(invert: bool) -> bool {
    invert ^ HW_TX_INVERT
}

/// The byte the chip's generated preamble and our 4 sync bytes carry: 0xAA makes its preamble 0xAA, 0x55 makes
/// it 0x55 (REG_59's preamble type follows sync byte 0's top bit).
pub fn hw_fill(invert: bool) -> u8 {
    if hw_flip(invert) { 0x55 } else { 0xAA }
}

/// Encode a page's UTF-8 text into its on-air body, returning `(body, length, numeric)`.
///
/// Numeric text (digits and the few numeric symbols, per [`numeric_text`]) stays raw digits and is sent as 4-bit
/// numeric. Everything else becomes the 7-bit symbol stream Chinese POCSAG pagers (Motorola I-type 汉字机) expect:
/// SI 0x0F switches to ASCII, SO 0x0E switches to GB2312, where each Chinese character is its GB2312 code with the
/// high bits removed (区+0x20, 位+0x20) as two 7-bit symbols; the stream ends with EOT 0x04. The state starts
/// unknown, so the first ASCII or Chinese run always emits its SI/SO — a pure ASCII page gets `SI` first, which is
/// why beta6's bare `ABC` was decoded as one wrong 汉字 (`AB` → 0xC1C2) on the Advisor. Fullwidth ASCII forms map
/// to ASCII; characters outside GB2312 16–87 区 become `?`.
pub fn encode_body(text: &[u8]) -> ([u8; BODY_MAX], u8, bool) {
    let mut out = [0u8; BODY_MAX];
    let mut n = 0usize;
    // Up to 120 UTF-8 bytes (40 Chinese characters): the on-air limit is BODY_MAX 7-bit symbols, checked as the
    // body is built. The old 40-byte cap cut Chinese text after 13 characters, which matters for Console's
    // `PAGER_SEND` (it sends UTF-8); keypad text stays within 40 bytes anyway.
    let raw = &text[..text.len().min(120)];
    if raw.is_empty() {
        return (out, 0, false);
    }
    if numeric_text(raw) {
        // BODY_MAX holds the page's 4-bit digits; a longer Console body is cut at the on-air limit instead of
        // indexing past `out` (PAGER_SEND allows up to 120 UTF-8 bytes).
        let m = raw.len().min(BODY_MAX);
        out[..m].copy_from_slice(&raw[..m]);
        return (out, m as u8, true);
    }
    let mut cn: Option<bool> = None; // None unknown, Some(true) GB2312, Some(false) ASCII
    let mut i = 0usize;
    while i < raw.len() && n < BODY_MAX - 1 {
        let c = raw[i];
        let (mut cp, w) = if c < 0x80 {
            (c as u32, 1)
        } else if c & 0xE0 == 0xC0 && i + 1 < raw.len() {
            (((c & 0x1F) as u32) << 6 | (raw[i + 1] & 0x3F) as u32, 2)
        } else if c & 0xF0 == 0xE0 && i + 2 < raw.len() {
            (((c & 0x0F) as u32) << 12 | ((raw[i + 1] & 0x3F) as u32) << 6 | (raw[i + 2] & 0x3F) as u32, 3)
        } else if c & 0xF8 == 0xF0 && i + 3 < raw.len() {
            (((c & 0x07) as u32) << 18 | ((raw[i + 1] & 0x3F) as u32) << 12 | ((raw[i + 2] & 0x3F) as u32) << 6 | (raw[i + 3] & 0x3F) as u32, 4)
        } else {
            (b'?' as u32, 1)
        };
        i += w;
        if (0xFF01..=0xFF5E).contains(&cp) {
            cp -= 0xFEE0; // fullwidth ASCII → ASCII
        } else if cp == 0x3000 {
            cp = 0x20;
        } else if cp == 0x3002 {
            cp = b'.' as u32;
        } else if cp == 0x3001 {
            cp = b',' as u32;
        }
        if cp < 0x80 {
            let c = if (0x20..0x7F).contains(&cp) { cp as u8 } else { b' ' };
            if cn != Some(false) {
                if n + 2 >= BODY_MAX { break; }
                out[n] = 0x0F;
                n += 1;
                cn = Some(false);
            } else if n + 1 >= BODY_MAX {
                break;
            }
            out[n] = c;
            n += 1;
        } else if cp <= 0xFFFF {
            if let Some((zone, pos)) = crate::pagerzh::encode(cp as u16) {
                if cn != Some(true) {
                    if n + 3 >= BODY_MAX { break; }
                    out[n] = 0x0E;
                    n += 1;
                    cn = Some(true);
                } else if n + 2 >= BODY_MAX {
                    break;
                }
                out[n] = zone + 0x20;
                out[n + 1] = pos + 0x20;
                n += 2;
            } else if cn != Some(false) {
                if n + 2 >= BODY_MAX { break; }
                out[n] = 0x0F;
                n += 1;
                cn = Some(false);
                out[n] = b'?';
                n += 1;
            } else if n + 1 >= BODY_MAX {
                break;
            } else {
                out[n] = b'?';
                n += 1;
            }
        }
    }
    out[n] = 0x04; // EOT: stops the pager instead of showing zero padding
    n += 1;
    (out, n as u8, false)
}

/// One page's content, borrowing the caller's body for `f`. Shared by the DAC bits and the hardware FSK words.
/// The function bits (sub-RIC A/B/C/D = 0/1/2/3) pass through unchanged; the encoding follows the body flag.
fn with_page<R>(address: u32, function: u8, text: &[u8], numeric: bool, f: impl FnOnce(u32, u8, Content<'_>) -> R) -> R {
    let address = address & 0x1F_FFFF;
    let function = function & 3;
    let n = text.len().min(BODY_MAX);
    if n == 0 {
        f(address, function, Content::Tone)
    } else if numeric {
        f(address, function, Content::Numeric(&text[..n]))
    } else {
        f(address, function, Content::Alpha(&text[..n]))
    }
}

/// A page body's character width (4 bits numeric, 7 bits alpha, 4 for an empty tone page) and symbol count.
/// An alpha body already holds its SI/SO switches and EOT, so no character is added here.
fn page_text_shape(text: &[u8], numeric: bool) -> (usize, usize) {
    let n = text.len().min(BODY_MAX);
    if n == 0 {
        (4, 0)
    } else if numeric {
        (4, n)
    } else {
        (7, n)
    }
}

/// Alternating preamble words loaded into the BK4829's FSK FIFO ahead of the codewords. 56 words = 112 bytes;
/// with the modem's own 16 preamble bytes + 4 sync bytes (also driven with the alternating fill) that is 132
/// bytes = 1056 alternating bits: well past POCSAG's 576-bit minimum, so a pager on a battery-saving cycle has an
/// easier time catching the preamble, while even a full 2-batch page stays inside the 128-word TX FIFO.
pub const HW_FILL_WORDS: usize = 56;

/// Orjux (Dec 22 2026): whole 128-word alternating frames sent before the page at high speeds. One frame is
/// 128 words + the modem's 20 bytes = 2208 bits: only 0.92 s at 2400 baud and 1.38 s at 1600, short of a high-speed
/// battery-saving pager's wake-up cycle (a full page at 2400 has just 0.44 s of preamble, which is why low-speed
/// pagers decoded and high-speed ones did not). Two frames plus the page frame give about 2.3 s at 2400; 512 and
/// 1200 baud already carry 2.06 s and 0.88 s in the page frame alone (bench-tested with real pagers).
pub fn hw_preamble_frames(baud: u16) -> u8 {
    if baud >= 1600 { 2 } else { 0 }
}

/// A full FIFO of alternating preamble words (the modem adds its own 16 preamble + 4 sync bytes): 128 words.
pub const HW_PREAMBLE_FRAME_WORDS: usize = 128;

/// The number of 16-bit words a page loads into the BK4829's FSK FIFO: [`HW_FILL_WORDS`] of alternating preamble
/// after the modem's own 20 preamble/sync bytes, then two words per codeword.
pub fn page_hw_words(address: u32, _function: u8, text: &[u8], numeric: bool) -> usize {
    let (width, chars) = page_text_shape(text, numeric);
    let chunks = (chars * width).div_ceil(20);
    let words = ((address & 7) as usize) * 2 + 1 + chunks;
    let batches = (words + 1).div_ceil(16);
    HW_FILL_WORDS + batches * 17 * 2
}

/// The same page as [`page_hw_words`] in 16-bit FIFO words: the alternating preamble, then each 32-bit codeword,
/// most significant bit first, with the phase/hardware inversion applied. The BK4829 puts the LOW byte of each
/// FIFO word on the air first (as its receive FIFO hands a received codeword's first byte over in the low half),
/// so each pair of on-air bytes is packed little-endian: word = first_byte | second_byte << 8.
pub fn page_words(address: u32, function: u8, text: &[u8], numeric: bool, invert: bool, mut out: impl FnMut(u16)) -> usize {
    let flip = hw_flip(invert);
    let fill = if flip { 0x5555 } else { 0xAAAA };
    let mut count = 0;
    for _ in 0..HW_FILL_WORDS {
        out(fill);
        count += 1;
    }
    with_page(address, function, text, numeric, |address, function, content| {
        encode(address, function, content, |w| {
            let w = if flip { !w } else { w };
            // On air, MSB first: bytes w[31:24], w[23:16], w[15:8], w[7:0]. The FIFO sends the low byte of
            // each word first, so the first two bytes go in one word as low=w[31:24], high=w[23:16].
            out(((w >> 16) as u16).swap_bytes());
            out((w as u16).swap_bytes());
            count += 2;
        });
    });
    count
}

/// One transmission's samples at `rate` Hz: `baud` bits a second, [`LEVEL`] either way, as many samples a bit as
/// the rate divides into. The sample is the baseband NRZ level itself (not a tone): the BK4829 FM-modulates the
/// carrier by it, so the pager's discriminator sees the NRZ bits, as it does on the air.
pub struct Tx {
    bits: Bits,
    baud: u16,
    rate: u32,
    invert: bool,
    i: usize,
}

impl Tx {
    pub fn new(bits: Bits, baud: u16, rate: u32) -> Tx {
        Tx::with_phase(bits, baud, rate, false)
    }

    /// `invert` is the pager's "相位 反": the page's logical levels are complemented.
    pub fn with_phase(bits: Bits, baud: u16, rate: u32, invert: bool) -> Tx {
        Tx { bits, baud, rate, invert, i: 0 }
    }

    /// The whole transmission's length in samples.
    pub fn samples(&self) -> usize {
        self.bits.len() * (self.rate as usize / self.baud as usize)
    }

    /// The next sample, or `None` once the message is out. Bit 1 is the lower frequency on the air; the DAC-to-air
    /// chain inverts, so bit 1 is the positive sample.
    pub fn next(&mut self) -> Option<i16> {
        let per = (self.rate as usize / self.baud as usize).max(1);
        let total = self.samples();
        if self.i >= total {
            return None;
        }
        let bit = self.i / per;
        let bit = self.bits.bit(bit) ^ self.invert;
        self.i += 1;
        Some(if bit { LEVEL } else { -LEVEL })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preamble_alternates_and_the_codewords_follow() {
        let b = Bits::new(1_234_567, 3, Content::Alpha(b"TEST"));
        assert_eq!(b.len() % 32, 0, "whole codewords");
        assert!(b.len() >= PREAMBLE_BITS + 32);
        for i in 1..PREAMBLE_BITS {
            assert_ne!(b.bit(i), b.bit(i - 1), "the preamble at {i}");
        }
    }

    #[test]
    fn the_samples_cover_the_bits_and_swing_both_ways() {
        let b = Bits::new(123_456, 0, Content::Numeric(b"5551234"));
        let mut tx = Tx::new(b.clone(), 1200, 48_000);
        let n = tx.samples();
        assert_eq!(n, b.len() * 40, "40 samples a bit at 48 kHz");
        let (mut lo, mut hi) = (0i16, 0i16);
        let mut got = 0;
        let mut samples = [0i16; 80];
        while let Some(s) = tx.next() {
            if got < samples.len() {
                samples[got] = s;
            }
            lo = lo.min(s);
            hi = hi.max(s);
            got += 1;
        }
        assert_eq!(got, n);
        assert_eq!((lo, hi), (-LEVEL, LEVEL), "two NRZ levels");
        // Baseband NRZ, not a tone: 40 samples of one level, then the next bit's level (the preamble alternates).
        assert_eq!(samples[..40], [samples[0]; 40], "one level per bit");
        assert_eq!(samples[40..80], [-samples[0]; 40], "the preamble's next bit");
        assert!(tx.next().is_none(), "and it ends");
    }

    #[test]
    fn function_3_is_alpha_with_si_and_eot_and_function_0_is_numeric() {
        let a = Bits::page(1_234_567, 3, b"TEST");
        let n = Bits::new(1_234_567, 3, Content::Alpha(b"\x0fTEST\x04"));
        assert_eq!(a.len(), n.len());
        for i in 0..a.len() {
            assert_eq!(a.bit(i), n.bit(i), "bit {i}");
        }
        let num = Bits::page(1_234_567, 0, b"12345");
        let nn = Bits::new(1_234_567, 0, Content::Numeric(b"12345"));
        assert_eq!(num.len(), nn.len());
        for i in 0..num.len() {
            assert_eq!(num.bit(i), nn.bit(i), "bit {i}");
        }
    }

    #[test]
    fn groups_b_and_c_carry_text_with_the_text_s_own_encoding() {
        // Sub-RIC B (function 1) and C (function 2) are group addresses too: a numeric page still goes out as
        // BCD and an alpha page as 7-bit text (SI first) + EOT, not as a tone-only page with no message.
        let b = Bits::page(1_234_567, 1, b"12345");
        let bn = Bits::new(1_234_567, 1, Content::Numeric(b"12345"));
        let c = Bits::page(1_234_567, 2, b"HELLO");
        let cn = Bits::new(1_234_567, 2, Content::Alpha(b"\x0fHELLO\x04"));
        for (got, want) in [(b, bn), (c, cn)] {
            assert_eq!(got.len(), want.len());
            for i in 0..got.len() {
                assert_eq!(got.bit(i), want.bit(i), "bit {i}");
            }
        }
        // A tone page (no text) is still just the address, whichever group it calls.
        let tone = Bits::page(1_234_567, 2, b"");
        let tn = Bits::new(1_234_567, 2, Content::Tone);
        assert_eq!(tone.len(), tn.len());
    }

    #[test]
    fn long_numeric_body_is_cut_at_body_max() {
        let (body, n, numeric) = encode_body(&[b'1'; 120]);
        assert!(numeric);
        assert_eq!(n as usize, BODY_MAX);
        assert!(body[..BODY_MAX].iter().all(|&b| b == b'1'));
    }

    #[test]
    fn high_speed_pages_get_extra_preamble_frames() {
        assert_eq!(hw_preamble_frames(512), 0);
        assert_eq!(hw_preamble_frames(1200), 0);
        assert_eq!(hw_preamble_frames(1600), 2);
        assert_eq!(hw_preamble_frames(2400), 2);
        assert_eq!(HW_PREAMBLE_FRAME_WORDS, 128);
        // Default phase "正": the chip's FIFO words are complemented (see HW_TX_INVERT); "反" sends them back.
        assert_eq!(hw_fill(false), 0x55);
        assert_eq!(hw_fill(true), 0xAA);
    }

    #[test]
    fn hw_words_finish_the_preamble_and_match_the_codewords_in_both_phases() {
        for &invert in &[false, true] {
            for &(function, raw) in &[(3u8, &b"TEST"[..]), (0, &b"12345"[..]), (1, &b""[..])] {
                let (body, bn, numeric) = encode_body(raw);
                let text = &body[..bn as usize];
                let mut ws = [0u16; 128];
                let mut n = 0;
                let count = page_words(1_234_567, function, text, numeric, invert, |w| {
                    ws[n] = w;
                    n += 1;
                });
                assert_eq!(count, page_hw_words(1_234_567, function, text, numeric));
                assert_eq!(n, count);
                assert!(count <= 128, "fits the modem's FIFO: {count} words");
                let fill = u16::from_be_bytes([hw_fill(invert); 2]);
                for &w in &ws[..HW_FILL_WORDS] {
                    assert_eq!(w, fill, "the alternating preamble words after the modem's own 20 bytes");
                }
                let bits = Bits::body(1_234_567, function, text, numeric);
                assert_eq!(bits.len(), PREAMBLE_BITS + (count - HW_FILL_WORDS) * 16);
                for (i, &w) in ws[HW_FILL_WORDS..count].iter().enumerate() {
                    // The chip sends each FIFO word's low byte first, then the high byte, MSB first in each.
                    for (b, byte) in [w as u8, (w >> 8) as u8].into_iter().enumerate() {
                        for j in 0..8 {
                            let chip = byte >> (7 - j) & 1 != 0;
                            let air = chip ^ HW_TX_INVERT;
                            assert_eq!(air, bits.bit(PREAMBLE_BITS + i * 16 + b * 8 + j) ^ invert, "word {i} byte {b} bit {j}");
                        }
                    }
                }
            }
        }
        let full = [b'A'; 40];
        let (body, bn, numeric) = encode_body(&full);
        let body = &body[..bn as usize];
        assert_eq!(page_hw_words(0x1F_FFFF, 3, body, numeric), HW_FILL_WORDS + 68, "longest page still fits the 128-word FIFO");
        assert!(page_hw_words(0x1F_FFFF, 3, body, numeric) <= 128 && page_hw_words(0x1F_FFFF, 3, body, numeric) % 2 == 0);
    }

    #[test]
    fn chinese_body_uses_so_gb2312_pairs_and_eot() {
        // 测 = B2E2 (区 18, 位 66 → 0x32, 0x62), 试 = CAD4 (区 42, 位 52 → 0x4A, 0x54)
        let (body, n, numeric) = encode_body("测试".as_bytes());
        assert!(!numeric);
        assert_eq!(&body[..n as usize], &[0x0E, 0x32, 0x62, 0x4A, 0x54, 0x04]);
        // ASCII after Chinese switches back with SI; fullwidth punctuation falls back to ASCII.
        let (body, n, _) = encode_body("测A，".as_bytes());
        assert_eq!(&body[..n as usize], &[0x0E, 0x32, 0x62, 0x0F, b'A', b',', 0x04]);
    }
}
