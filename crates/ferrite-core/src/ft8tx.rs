//! FT8 / FT4 transmit frame packing and slot truncation math.
//!
//! An FT8 frame is 79 tones (`0..7`), nominal start `+0.500 s` into a 15 s UTC slot, `160 ms` (`160_000 µs`) per
//! symbol, ending at `+13.140 s`. FT4 is 105 tones (`0..3`, including the two ramp symbols), `48 ms` per symbol,
//! ending at `+5.540 s` into its 7.5 s slot. A key-up inside the start window either waits for `+0.500 s` or skips
//! already-elapsed symbols so the remaining tail still ends at the nominal end.

use crate::msg::Ft8Mode;

/// Symbols in one FT8 transmission.
pub const FT8_TONES: usize = 79;
/// Symbols in one FT4 transmission (103 data + 2 ramp symbols).
pub const FT4_TONES: usize = 105;
/// Largest tone buffer either mode uses.
pub const MAX_TONES: usize = FT4_TONES;
/// Chunk capacity of the packed tone buffer (FT4 uses 8 chunks, FT8 6; 9 leaves a byte of read-ahead padding).
pub const MAX_CHUNKS: usize = 9;
/// Packed tone buffer bytes the radio task holds.
pub const PACKED_BYTES: usize = MAX_CHUNKS * 5;
/// Bytes needed to pack 79 FT8 three-bit tones (kept for tests/tools that size FT8 frames).
pub const FT8_PACKED_BYTES: usize = 30;
/// FT8 chunks (`6 × 5` bytes).
pub const FT8_CHUNKS: usize = 6;
/// Nominal TX start after the slot boundary, milliseconds (`0.500 s`).
pub const FT8_NOM_START_MS: u16 = 500;
/// Nominal TX start after the slot boundary, microseconds (`0.500 s`).
pub const NOM_START_US: u64 = 500_000;
/// Alias of [`NOM_START_US`].
pub const FT8_NOM_START_US: u64 = NOM_START_US;
/// Latest elapsed slot time at which a truncated FT8 transmission may still begin (`5.000 s`).
pub const FT8_MAX_START_MS: u16 = 5_000;
/// Latest elapsed slot time in microseconds.
pub const FT8_MAX_START_US: u64 = 5_000_000;
/// One FT8 symbol period in microseconds (`160.000 ms`).
pub const FT8_SYM_US: u64 = 160_000;
/// One FT4 symbol period in microseconds (`48.000 ms`).
pub const FT4_SYM_US: u64 = 48_000;
/// Nominal end of symbol 78 from the 15 s UTC slot boundary, milliseconds (`13.140 s`).
pub const FT8_END_MS: u16 = 13_140;
/// Nominal end of symbol 104 from the 7.5 s UTC slot boundary, milliseconds (`5.540 s`).
pub const FT4_END_MS: u16 = 5_540;
/// Nominal end of an FT8 frame in microseconds.
pub const FT8_END_US: u64 = NOM_START_US + (FT8_TONES as u64) * FT8_SYM_US;
/// Nominal end of an FT4 frame in microseconds.
pub const FT4_END_US: u64 = NOM_START_US + (FT4_TONES as u64) * FT4_SYM_US;
/// Tone spacing in millihertz for FT8 (`6.250 Hz`).
pub const FT8_STEP_MHZ: u64 = 6_250;
/// Fixed audio offset for the minimal TX PoC, Hz.
pub const FT8_AUDIO_HZ: u16 = 1_500;
/// Fixed message for the minimal TX PoC.
pub const FT8_POC_TEXT: &str = "CQ BG7NZL OL63";

/// Frequency offset of one FTX tone in millihertz (FT8 6.250 Hz spacing, FT4 41.667 Hz spacing).
#[inline(never)]
pub const fn tone_mhz(mode: Ft8Mode, tone: u8) -> u64 {
    if mode.is_ft4() {
        (tone as u64 & 3) * 41_667
    } else {
        (tone as u64 & 7) * FT8_STEP_MHZ
    }
}

/// Number of five-byte chunks a frame of `mode` uses (`6` FT8, `8` FT4).
pub const fn tx_chunks(mode: Ft8Mode) -> usize {
    if mode.is_ft4() { 8 } else { 6 }
}

/// Pack 3-bit tones (FT8 79 or FT4 105) LSB-first into five-byte [`crate::msg::RadioCmd::Ft8Tones`] chunks.
pub fn pack_tones(tones: &[u8], out: &mut [[u8; 5]; MAX_CHUNKS]) {
    if tones.len() > MAX_TONES {
        return;
    }
    let p = out.as_mut_ptr() as *mut u8;
    let mut acc = 0u32;
    let mut nbits = 0u32;
    let mut n = 0usize;
    let mut i = 0usize;
    while i < tones.len() {
        acc |= ((tones[i] & 7) as u32) << nbits;
        nbits += 3;
        if nbits >= 8 {
            // SAFETY: at most 105 tones → 40 bytes, inside the 45-byte chunk array.
            unsafe { *p.add(n) = acc as u8 };
            n += 1;
            acc >>= 8;
            nbits -= 8;
        }
        i += 1;
    }
    if nbits > 0 {
        // SAFETY: last partial byte, still inside the 40-byte maximum.
        unsafe { *p.add(n) = acc as u8 };
        n += 1;
    }
    let _ = n;
}

/// Store one 5-byte chunk into the Radio task's packed tone buffer.
pub fn set_chunk(buf: &mut [u8; PACKED_BYTES], chunk: u8, packed: &[u8; 5]) {
    let c = chunk as usize;
    if c < MAX_CHUNKS {
        let at = c * 5;
        buf[at..at + 5].copy_from_slice(packed);
    }
}

/// Read tone `sym` (`0..104`) from the packed buffer (`0` if out of range).
pub const fn unpack_tone(buf: &[u8; PACKED_BYTES], sym: usize) -> u8 {
    if sym >= MAX_TONES {
        return 0;
    }
    let bit = sym * 3;
    let byte = bit >> 3;
    let shift = bit & 7;
    let w = (buf[byte] as u16) | ((buf[byte + 1] as u16) << 8);
    ((w >> shift) & 7) as u8
}

/// Initial symbol `(k0, next_edge_us)` for a transmission starting `elapsed_us` into its UTC slot.
///
/// `next_edge_us` is relative to `slot_t0_us`: symbol `k0 + 1` starts at `slot_t0_us + next_edge_us`, keeping the
/// last symbol's end pinned to the mode's nominal end (`13.140 s` FT8, `5.540 s` FT4). Returns `None` past the
/// start window (`5.0 s` FT8, `2.5 s` FT4).
pub const fn start_symbol(mode: Ft8Mode, elapsed_us: u64) -> Option<(u8, u64)> {
    if mode.is_ft4() {
        if elapsed_us >= 2_500_000 {
            return None;
        }
        let k0 = if elapsed_us <= NOM_START_US {
            0usize
        } else {
            ((elapsed_us - NOM_START_US) / FT4_SYM_US) as usize
        };
        if k0 >= FT4_TONES {
            return None;
        }
        let next_edge_us = NOM_START_US + (k0 as u64 + 1) * FT4_SYM_US;
        Some((k0 as u8, next_edge_us))
    } else {
        if elapsed_us >= 5_000_000 {
            return None;
        }
        let k0 = if elapsed_us <= NOM_START_US {
            0usize
        } else {
            ((elapsed_us - NOM_START_US) / FT8_SYM_US) as usize
        };
        if k0 >= FT8_TONES {
            return None;
        }
        let next_edge_us = NOM_START_US + (k0 as u64 + 1) * FT8_SYM_US;
        Some((k0 as u8, next_edge_us))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_and_unpack_roundtrip_modes() {
        for (mode, n) in [(Ft8Mode::Wide, FT8_TONES), (Ft8Mode::Ft4, FT4_TONES)] {
            let mut tones = [0u8; MAX_TONES];
            let top = if mode.is_ft4() { 4 } else { 8 };
            for (i, t) in tones[..n].iter_mut().enumerate() {
                *t = ((i * 5 + 3) % top) as u8;
            }
            let mut chunks = [[0u8; 5]; MAX_CHUNKS];
            pack_tones(&tones[..n], &mut chunks);
            let count = tx_chunks(mode);
            assert_eq!(count, if mode.is_ft4() { 8 } else { 6 });
            let mut buf = [0u8; PACKED_BYTES];
            for (i, c) in chunks[..count].iter().enumerate() {
                set_chunk(&mut buf, i as u8, c);
            }
            for (i, &want) in tones[..n].iter().enumerate() {
                assert_eq!(unpack_tone(&buf, i), want, "mode {mode:?} sym {i}");
            }
            assert_eq!(unpack_tone(&buf, n), 0);
        }
    }

    #[test]
    fn truncation_aligns_tail_to_end() {
        assert_eq!(start_symbol(Ft8Mode::Wide, 0), Some((0, 660_000)));
        assert_eq!(start_symbol(Ft8Mode::Wide, 500_000), Some((0, 660_000)));
        assert_eq!(start_symbol(Ft8Mode::Wide, 659_999), Some((0, 660_000)));
        assert_eq!(start_symbol(Ft8Mode::Wide, 660_000), Some((1, 820_000)));
        let (k0, next_us) = start_symbol(Ft8Mode::Wide, 2_150_000).unwrap();
        assert_eq!((k0, next_us), (10, 2_260_000));
        assert_eq!(next_us + (FT8_TONES - 1 - k0 as usize) as u64 * FT8_SYM_US, 13_140_000);
        assert_eq!(start_symbol(Ft8Mode::Wide, 5_000_000), None);

        assert_eq!(start_symbol(Ft8Mode::Ft4, 0), Some((0, 548_000)));
        assert_eq!(start_symbol(Ft8Mode::Ft4, 500_000), Some((0, 548_000)));
        assert_eq!(start_symbol(Ft8Mode::Ft4, 547_999), Some((0, 548_000)));
        assert_eq!(start_symbol(Ft8Mode::Ft4, 548_000), Some((1, 596_000)));
        let (k0, next_us) = start_symbol(Ft8Mode::Ft4, 2_499_000).unwrap();
        assert_eq!(k0, 41);
        assert_eq!(next_us + (FT4_TONES - 1 - k0 as usize) as u64 * FT4_SYM_US, 5_540_000);
        assert_eq!(start_symbol(Ft8Mode::Ft4, 2_500_000), None);
    }

    #[test]
    fn ft4_tone_offsets() {
        assert_eq!(tone_mhz(Ft8Mode::Wide, 3), 18_750);
        assert_eq!(tone_mhz(Ft8Mode::Ft4, 0), 0);
        assert_eq!(tone_mhz(Ft8Mode::Ft4, 3), 125_001);
    }
}
