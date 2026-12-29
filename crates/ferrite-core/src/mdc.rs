//! MDC1200, Motorola's 1200 baud FFSK unit-ID signalling (standard single packet: PTT-ID pre and post).
//!
//! The frame is the canonical 26 bytes: three preamble bytes, the five-byte sync `07 09 2A 44 6F`, a 14-byte
//! interleaved payload and four post-preamble bytes, differentially encoded. The payload is a seven-byte
//! information block (`op, arg, id high, id low, crc low, crc high, status`) with a K=7 rate-1/2 convolutional
//! code and a 16 x 7 bit interleaver, exactly as Motorola's 1980s specification and the public mdc1200.c
//! implementation describe. Only PTT-ID is emitted here; the codec is receive-complete for any single packet.

/// PTT-ID at the start of a transmission.
pub const OP_PTT_PRE: u8 = 0x01;
/// PTT-ID at the end of a transmission.
pub const OP_PTT_POST: u8 = 0x00;
/// The PTT-ID argument.
pub const ARG_PTT: u8 = 0x80;
/// The on-air (differentially encoded) sync, the first four bytes of which the BK4829 matches.
pub const SYNC_ONAIR: [u8; 5] = [0x04, 0x8D, 0xBF, 0x66, 0x58];
/// The sync before differential encoding.
pub const SYNC_RAW: [u8; 5] = [0x07, 0x09, 0x2A, 0x44, 0x6F];

/// CRC-16/CCITT, reflected polynomial `0x8408`, init 0, final XOR `0xFFFF` (the four bytes op..id low).
pub fn crc(data: &[u8]) -> u16 {
    let mut c: u16 = 0;
    for &b in data {
        c ^= b as u16;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0x8408 } else { c >> 1 };
        }
    }
    c ^ 0xFFFF
}

/// The seven information bytes for a PTT-ID packet (status 0).
pub fn info(op: u8, arg: u8, id: u16) -> [u8; 7] {
    let mut i = [0u8; 7];
    i[0] = op;
    i[1] = arg;
    i[2] = (id >> 8) as u8;
    i[3] = id as u8;
    let c = crc(&i[..4]);
    i[4] = c as u8;
    i[5] = (c >> 8) as u8;
    i[6] = 0;
    i
}

/// K=7 rate-1/2 convolutional parity for the seven information bytes (LSB-first, shift register carried across
/// all bytes), appended as seven bytes (also LSB-first).
pub fn fec(info: &[u8; 7]) -> [u8; 14] {
    let mut out = [0u8; 14];
    out[..7].copy_from_slice(info);
    let mut sr: u8 = 0;
    let mut n = 0;
    for &b in info {
        for bit in 0..8 {
            let input = (b >> bit) & 1;
            sr = (sr << 1) | input;
            let p = ((sr >> 6) ^ (sr >> 5) ^ (sr >> 2) ^ sr) & 1;
            if p != 0 {
                out[7 + n / 8] |= 1 << (n % 8);
            }
            n += 1;
        }
    }
    out
}

/// The 16 x 7 interleaver: source bits LSB-first, distance-16 walk, output packed MSB-first.
pub fn interleave(fec: &[u8; 14]) -> [u8; 14] {
    let mut out = [0u8; 14];
    let mut k = 0usize;
    for &b in fec {
        for bit in 0..8 {
            let v = (b >> bit) & 1;
            let byte = k / 8;
            let pos = 7 - (k % 8);
            out[byte] |= v << pos;
            k += 16;
            if k >= 112 {
                k -= 111;
            }
        }
    }
    out
}

/// The inverse interleaver: the same walk, reading the on-air bits back into their FEC positions.
pub fn deinterleave(payload: &[u8; 14]) -> [u8; 14] {
    let mut out = [0u8; 14];
    let mut k = 0usize;
    for i in 0..14 {
        for bit in 0..8 {
            let v = (payload[k / 8] >> (7 - (k % 8))) & 1;
            out[i] |= v << bit;
            k += 16;
            if k >= 112 {
                k -= 111;
            }
        }
    }
    out
}

/// Differential encoding over a whole frame: each bit is "did the input change", previous bit starting at 0.
/// The canonical on-air sync `04 8D BF 66 58` comes out of this.
pub fn diff_encode(input: &[u8], out: &mut [u8]) {
    let mut prev = 0u8;
    for (i, &b) in input.iter().enumerate() {
        let mut o = 0u8;
        for bit in (0..8).rev() {
            let now = (b >> bit) & 1;
            o |= (now ^ prev) << bit;
            prev = now;
        }
        out[i] = o;
    }
}

/// The inverse: `input = on_air ^ previous input`, previous starting at 0. `invert` flips a polarity-reversed
/// on-air frame first.
pub fn diff_decode(input: &[u8], out: &mut [u8], invert: bool) {
    let mut prev = 0u8;
    for (i, &b) in input.iter().enumerate() {
        let b = if invert { !b } else { b };
        let mut o = 0u8;
        for bit in (0..8).rev() {
            let now = (b >> bit) & 1;
            let input = now ^ prev;
            o |= input << bit;
            prev = input;
        }
        out[i] = o;
    }
}

/// The 14-byte on-air payload for one PTT-ID information block.
pub fn payload(op: u8, arg: u8, id: u16) -> [u8; 14] {
    interleave(&fec(&info(op, arg, id)))
}

/// The 19 on-air bytes after the BK4829's four sync bytes: the fifth sync byte, the 14 payload bytes and the
/// four post-preamble bytes, already differentially encoded. (The chip sends the three preamble bytes and the
/// first four sync bytes itself; its FFSK modem does no differential encoding, so this must do it.)
pub fn tx_data(op: u8, arg: u8, id: u16) -> [u8; 19] {
    let f = frame(op, arg, id);
    let mut d = [0u8; 19];
    d.copy_from_slice(&f[7..26]);
    d
}

/// Orjux 0.9.12-beta18 (Dec 12 2026): the preamble's raw bytes. Differential encoding turns 0xCC (`11001100`)
/// into an on-air `10101010` — the alternation a receiver's clock recovery needs, and the one Motorola's senders
/// put out; the old zero preamble went out as a flat 1200 Hz tone for 20 ms, which locks nothing. The last raw bit
/// is 0, so the sync's on-air bytes are the same as they were.
pub const PREAMBLE_RAW: [u8; 3] = [0xCC, 0xCC, 0xCC];

/// The full 26-byte on-air frame, for a software modulator and the tests.
pub fn frame(op: u8, arg: u8, id: u16) -> [u8; 26] {
    let mut raw = [0u8; 26];
    raw[..3].copy_from_slice(&PREAMBLE_RAW);
    raw[3..8].copy_from_slice(&SYNC_RAW);
    raw[8..22].copy_from_slice(&payload(op, arg, id));
    let mut out = [0u8; 26];
    diff_encode(&raw, &mut out);
    out
}

/// Orjux (Dec 13 2026): the menu's MDC ID is typed as four decimal digits but goes on air as those same four
/// hexadecimal digits. A Motorola or Hytera shows the unit ID in hex, so "800" set here reads "0800" there
/// instead of "0320" (800 decimal). Values are kept 0–9999, four digits.
pub fn id_from_digits(v: u16) -> u16 {
    let mut n = v.min(9999);
    let mut out = 0u16;
    for i in 0..4 {
        out |= (n % 10) << (4 * i);
        n /= 10;
    }
    out
}

/// The digits [`id_from_digits`] typed, for a decoded `id` whose four nibbles are all 0–9; otherwise `None`
/// (an ID with A–F can only be shown in hex).
pub fn digits_from_id(id: u16) -> Option<u16> {
    let mut out = 0u16;
    for i in (0..4).rev() {
        let d = (id >> (4 * i)) & 0xF;
        if d > 9 {
            return None;
        }
        out = out * 10 + d;
    }
    Some(out)
}

/// The parity-guided corrector, ported from the public `mdc1200.c` (`error_correction`): the seven parity bytes
/// are the running K=7 check of the seven information bytes, so a wrong information bit leaves a run of wrong
/// parity bits. A 7-bit syndrome window that holds three of its four taps flips the information bit seven places
/// back, then the window is cleared. Runs on the de-interleaved 14 bytes, information first, LSB-first.
///
/// Orjux (Dec 13 2026): the decoder used to hand the payload straight to the CRC, so a single bit of fading lost
/// the whole burst — the "some radios decode, some don't" report. Returns how many bits it flipped.
pub fn correct_errors(f: &mut [u8; 14]) -> usize {
    let mut shift: u8 = 0;
    let mut syn: u8 = 0;
    let mut fixed = 0usize;
    for i in 0..7usize {
        for bit in 0..8u8 {
            shift = (shift << 1) | ((f[i] >> bit) & 1);
            let want = ((shift >> 6) ^ (shift >> 5) ^ (shift >> 2) ^ shift) & 1;
            let got = (f[7 + i] >> bit) & 1;
            syn = (syn << 1) | (want ^ got);
            let k = u8::from(syn & 0x80 != 0)
                + u8::from(syn & 0x20 != 0)
                + u8::from(syn & 0x04 != 0)
                + u8::from(syn & 0x02 != 0);
            if k >= 3 {
                // seven parity bits sit between this position and the information bit that caused them
                let mut at = i as isize;
                let mut b = bit as isize - 7;
                if b < 0 {
                    b += 8;
                    at -= 1;
                }
                if at >= 0 {
                    f[at as usize] ^= 1 << b as u8;
                    fixed += 1;
                }
                syn ^= 0xA6; // 1010 0110: the four taps of the flipped bit
            }
        }
    }
    fixed
}

/// A decoded single packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet {
    pub op: u8,
    pub arg: u8,
    pub id: u16,
}

/// Decode the 19 FIFO bytes after a matched four-byte sync. Returns the packet whose CRC passes; tries both
/// on-air polarities (a receiver may hear the frame inverted).
///
/// Orjux (Dec 13 2026): the frame is XOR-precoded, so one channel bit error inverts *every* coded bit after it —
/// the decoder used to lose the whole burst over a single flip ("some radios decode, some don't"). A tail that
/// starts at one bit is therefore also tried: flipping the coded bits from position k on restores exactly the
/// frame a single lost bit broke, and the CRC says whether it did.
pub fn decode_rx(sync4: &[u8; 4], data: &[u8]) -> Option<Packet> {
    if data.len() < 19 {
        return None;
    }
    let mut air = [0u8; 23];
    air[..4].copy_from_slice(sync4);
    air[4..].copy_from_slice(&data[..19]);
    for invert in [false, true] {
        let mut raw = [0u8; 23];
        diff_decode(&air, &mut raw, invert);
        // The first four sync bytes, with room for the bit errors a fading channel leaves (the fifth is the chip's
        // match tail, no information in it).
        // One big-endian word compared with the constant: an anonymous byte table read from interrupt context
        // lands in .slow_rodata (tools/slowcheck.py).
        let got = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let want = u32::from_be_bytes([SYNC_RAW[0], SYNC_RAW[1], SYNC_RAW[2], SYNC_RAW[3]]);
        if (got ^ want).count_ones() > 2 {
            continue;
        }
        let mut payload = [0u8; 14];
        payload.copy_from_slice(&raw[5..19]);
        if let Some(p) = decode_payload(&payload, true) {
            return Some(p);
        }
        for from in 0..112 {
            if let Some(p) = decode_payload(&flip_tail(&payload, from), false) {
                return Some(p);
            }
        }
    }
    None
}

/// The 14 coded bytes back to a packet: interleave off, CRC (the parity corrector first when the CRC says a
/// couple of bits are still wrong).
fn decode_payload(payload: &[u8; 14], fix: bool) -> Option<Packet> {
    let mut f = deinterleave(payload);
    if crc(&f[..4]) != (f[4] as u16 | (f[5] as u16) << 8) {
        if !fix {
            return None;
        }
        let mut g = f;
        if correct_errors(&mut g) == 0 || crc(&g[..4]) != (g[4] as u16 | (g[5] as u16) << 8) {
            return None;
        }
        f = g;
    }
    Some(Packet { op: f[0], arg: f[1], id: (f[2] as u16) << 8 | f[3] as u16 })
}

/// The coded bytes with every bit from on-air position `from` on flipped.
fn flip_tail(p: &[u8; 14], from: usize) -> [u8; 14] {
    let mut q = *p;
    for i in from..112 {
        q[i / 8] ^= 1 << (7 - i % 8);
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_crc_and_fec_vectors() {
        assert_eq!(crc(&[0x01, 0x80, 0x12, 0x34]), 0x3E2E);
        let f = fec(&[0x01, 0x80, 0x12, 0x34, 0x2E, 0x3E, 0x00]);
        assert_eq!(&f[7..], &[0x65, 0x80, 0xA8, 0x62, 0xDD, 0x88, 0x08]);
    }

    #[test]
    fn sync_is_canonical_on_air() {
        let f = frame(OP_PTT_PRE, ARG_PTT, 0x1234);
        assert_eq!(&f[3..8], &SYNC_ONAIR);
        assert_eq!(&f[..3], &[0xAA, 0xAA, 0xAA]); // the preamble on air: the alternation
        assert_eq!(&f[22..], &[0, 0, 0, 0]);
    }

    #[test]
    fn interleave_round_trips() {
        let f = fec(&info(OP_PTT_PRE, ARG_PTT, 0x1234));
        assert_eq!(deinterleave(&interleave(&f)), f);
    }

    #[test]
    fn tx_data_is_the_on_air_tail() {
        let f = frame(OP_PTT_PRE, ARG_PTT, 0x1234);
        assert_eq!(tx_data(OP_PTT_PRE, ARG_PTT, 0x1234), f[7..26]);
        // The first four bytes the chip matches are the on-air sync; the fifth follows in tx_data.
        assert_eq!(tx_data(OP_PTT_PRE, ARG_PTT, 0x1234)[0], SYNC_ONAIR[4]);
    }

    #[test]
    fn own_frame_decodes() {
        let f = frame(OP_PTT_POST, ARG_PTT, 0xBEEF);
        let sync = [f[3], f[4], f[5], f[6]];
        let p = decode_rx(&sync, &f[7..26]).unwrap();
        assert_eq!(p, Packet { op: OP_PTT_POST, arg: ARG_PTT, id: 0xBEEF });
    }

    #[test]
    fn a_single_information_bit_is_corrected() {
        let clean = fec(&info(OP_PTT_PRE, ARG_PTT, 0x0800));
        let mut same = clean;
        assert_eq!(correct_errors(&mut same), 0, "a clean frame is left alone");
        assert_eq!(same, clean);
        for byte in 0..7 {
            for bit in 0..8 {
                let mut f = clean;
                f[byte] ^= 1 << bit;
                correct_errors(&mut f);
                let crc_ok = crc(&f[..4]) == (f[4] as u16 | (f[5] as u16) << 8);
                assert!(crc_ok, "byte {byte} bit {bit} comes back");
                assert_eq!((f[0], f[1], f[2], f[3]), (OP_PTT_PRE, ARG_PTT, 0x08, 0x00));
            }
        }
    }

    #[test]
    fn one_on_air_payload_bit_is_repaired() {
        let f = frame(OP_PTT_PRE, ARG_PTT, 0x0800);
        for byte in 8..22 {
            for bit in 0..8 {
                let mut bad = f;
                bad[byte] ^= 1 << bit;
                let sync = [bad[3], bad[4], bad[5], bad[6]];
                let p = decode_rx(&sync, &bad[7..26]).unwrap_or_else(|| panic!("byte {byte} bit {bit}"));
                assert_eq!((p.op, p.arg, p.id), (OP_PTT_PRE, ARG_PTT, 0x0800), "byte {byte} bit {bit}");
            }
        }
    }

    #[test]
    fn a_bad_fifth_sync_byte_is_ignored() {
        let f = frame(OP_PTT_PRE, ARG_PTT, 0x1234);
        let mut bad = f;
        bad[7] ^= 0x40; // the fifth sync byte is no information, only the chip's match tail
        let sync = [bad[3], bad[4], bad[5], bad[6]];
        assert_eq!(decode_rx(&sync, &bad[7..26]).map(|p| p.id), Some(0x1234));
    }

    #[test]
    fn menu_digits_are_the_on_air_hex_digits() {
        // The reported mismatch: 800 decimal used to go out as 0x0320 and a Hytera read "0320".
        assert_eq!(id_from_digits(800), 0x0800);
        assert_eq!(id_from_digits(1234), 0x1234);
        assert_eq!(id_from_digits(1), 0x0001);
        assert_eq!(id_from_digits(9999), 0x9999);
        assert_eq!(id_from_digits(0), 0);
        // 0x0800 reads back as 800; 0xBEEF has no decimal-digit spelling.
        assert_eq!(digits_from_id(0x0800), Some(800));
        assert_eq!(digits_from_id(0x1234), Some(1234));
        assert_eq!(digits_from_id(0xBEEF), None);
    }
}
