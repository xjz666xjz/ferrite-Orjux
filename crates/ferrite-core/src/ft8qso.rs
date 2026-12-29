//! FT8 QSO records, the link encodings for the log and settings, and the small text
//! helpers shared by the app, the store and the protocol layer.

use crate::freq::Freq10;

/// Clamped SNR report range (matches `ft8d` `SNR_REPORT_MIN..=SNR_REPORT_MAX`).
pub const SNR_REPORT_MIN: i8 = -30;
pub const SNR_REPORT_MAX: i8 = 30;
/// Legal TX audio offset range, inclusive (matches `ft8d` `FT8D_TX_DELTA_MIN_HZ..=MAX_HZ`).
pub const TX_DELTA_MIN_HZ: u16 = 100;
pub const TX_DELTA_MAX_HZ: u16 = 2600;
/// Sentinel for an absent RST value in [`Ft8Qso`].
pub const NO_RST: i8 = i8::MIN;

pub const CALL_CAP: usize = 12;
pub const MSG_CAP: usize = 28;

/// Fixed-capacity ASCII string (zero-padded).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StrBuf<const N: usize> {
    pub b: [u8; N],
    pub len: u8,
}

impl<const N: usize> StrBuf<N> {
    pub const EMPTY: Self = Self { b: [0; N], len: 0 };

    pub fn from_bytes(s: &[u8]) -> Self {
        let mut out = Self::EMPTY;
        let n = s.len().min(N);
        out.b[..n].copy_from_slice(&s[..n]);
        out.len = n as u8;
        out
    }

    pub fn from_upper(s: &[u8]) -> Self {
        let mut out = Self::EMPTY;
        let n = s.len().min(N);
        for (dst, &src) in out.b[..n].iter_mut().zip(&s[..n]) {
            *dst = src.to_ascii_uppercase();
        }
        out.len = n as u8;
        out
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.b[..self.len as usize]
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn push_byte(&mut self, c: u8) {
        if (self.len as usize) < N {
            self.b[self.len as usize] = c;
            self.len += 1;
        }
    }

    pub fn push_bytes(&mut self, s: &[u8]) {
        for &c in s {
            self.push_byte(c);
        }
    }

    pub fn push_snr(&mut self, snr: i8) {
        let s = clamp_snr(snr);
        self.push_byte(if s < 0 { b'-' } else { b'+' });
        let a = s.unsigned_abs();
        self.push_byte(b'0' + a / 10);
        self.push_byte(b'0' + a % 10);
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }
}

impl<const N: usize> Default for StrBuf<N> {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Persistent QSO record (64 B in SPI flash, mirrors `ftx_qso_record_t` + `stage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ft8Qso {
    pub start_time: u32,
    pub end_time: u32,
    pub my_call: StrBuf<CALL_CAP>,
    pub peer_call: StrBuf<CALL_CAP>,
    /// Last Tx1..Tx6 stage reached (`1..=6`).
    pub stage: u8,
    /// `true` = `unfinished_qso` mirror (reports exchanged, no final RR73/73 yet);
    /// `false` = confirmed/completed QSO (counts as `worked`).
    pub doubtful: bool,
    pub rst_sent: i8,
    pub rst_rcvd: i8,
    pub my_grid: [u8; 4],
    pub peer_grid: [u8; 4],
    pub freq: Freq10,
    pub tx_hz: u16,
    pub rx_hz: u16,
}

impl Ft8Qso {
    pub const EMPTY: Self = Self {
        start_time: 0,
        end_time: 0,
        my_call: StrBuf::EMPTY,
        peer_call: StrBuf::EMPTY,
        stage: 0,
        doubtful: true,
        rst_sent: NO_RST,
        rst_rcvd: NO_RST,
        my_grid: [0; 4],
        peer_grid: [0; 4],
        freq: 0,
        tx_hz: 0,
        rx_hz: 0,
    };
}

/// Build `"CQ <CALL> <GRID4>"` or `"CQ <CALL>"` when no grid is available.
pub fn build_cq_msg(local_call: &[u8], grid4: Option<[u8; 4]>) -> StrBuf<MSG_CAP> {
    let mut out = StrBuf::EMPTY;
    if local_call.is_empty() {
        return out;
    }
    let me = StrBuf::<CALL_CAP>::from_upper(local_call);
    out.push_bytes(b"CQ ");
    out.push_bytes(me.as_bytes());
    if let Some(g) = grid4 {
        out.push_byte(b' ');
        out.push_bytes(&g);
    }
    out
}

/// Compute the target UTC 15 s slot number (mirrors `ft8d::next_tx_slot_number`).
/// If the current slot already has parity `tx_odd` and `elapsed_ms < max_start_ms`, returns `cur_slot`;
/// otherwise advances to the next slot with parity `tx_odd`.
pub const fn next_tx_slot(tx_odd: bool, cur_slot: u32, elapsed_ms: u32, max_start_ms: u32) -> u32 {
    if ((cur_slot & 1) != 0) == tx_odd && elapsed_ms < max_start_ms {
        return cur_slot;
    }
    let next = cur_slot.wrapping_add(1);
    if ((next & 1) != 0) == tx_odd { next } else { next.wrapping_add(1) }
}

/// Extract base callsign for worked-tuple matching (mirrors `util_canonize_callsign(call, true)`).
pub fn canonize_call(call: &[u8]) -> StrBuf<CALL_CAP> {
    let bare = strip_angles(call);
    let mut start = 0usize;
    while start < bare.len() {
        let rest = &bare[start..];
        let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
        let seg = &rest[..end];
        if seg.len() >= 4 {
            let lim = seg.len().min(3);
            if seg[..lim].iter().any(|b| b.is_ascii_digit()) {
                return StrBuf::from_upper(seg);
            }
        }
        start += end + 1;
    }
    StrBuf::from_upper(bare)
}

/// Band bucket for 6-tuple worked matching. One bucket per amateur band in `ft8::BANDS`, so a second
/// dial on the same band (7.041 and 7.074, 144.174 and 144.460) counts as one worked band.
pub const fn band_id(freq: Freq10) -> u8 {
    match freq {
        180_000..=200_000 => 160,
        350_000..=400_000 => 80,
        530_000..=540_000 => 60,
        700_000..=730_000 => 40,
        900_000..=1_100_000 => 30,
        1_300_000..=1_600_000 => 20,
        1_750_000..=1_900_000 => 17,
        2_050_000..=2_200_000 => 15,
        2_400_000..=2_600_000 => 12,
        2_700_000..=3_000_000 => 10,
        4_900_000..=5_500_000 => 6,
        14_000_000..=15_000_000 => 2,
        21_900_000..=22_500_000 => 125,
        40_000_000..=45_000_000 => 70,
        _ => 0,
    }
}

/// Whether `rec` is a confirmed QSO with `peer_call` on `band` under `my_call`, ignoring grids.
pub fn worked_call(rec: &Ft8Qso, my_call: &[u8], band: u8, peer_call: &[u8]) -> bool {
    !rec.doubtful
        && !my_call.is_empty()
        && !peer_call.is_empty()
        && band_id(rec.freq) == band
        && ieq(rec.my_call.as_bytes(), my_call)
        && ieq(canonize_call(rec.peer_call.as_bytes()).as_bytes(), canonize_call(peer_call).as_bytes())
}

pub const fn clamp_snr(snr: i8) -> i8 {
    if snr < SNR_REPORT_MIN {
        SNR_REPORT_MIN
    } else if snr > SNR_REPORT_MAX {
        SNR_REPORT_MAX
    } else {
        snr
    }
}

pub fn ieq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| x.eq_ignore_ascii_case(&y))
}

pub fn is_cq_modifier(tok: &[u8]) -> bool {
    if tok.len() == 3 && tok.iter().all(|b| b.is_ascii_digit()) {
        return true;
    }
    (1..=4).contains(&tok.len()) && tok.iter().all(|b| b.is_ascii_alphabetic())
}

/// Validates a 4-char or 6-char Maidenhead locator and returns its uppercased first 4 bytes.
/// Explicitly rejects `RR73` (matches `ft8d` / WSJT-X).
pub fn parse_grid4(tok: &[u8]) -> Option<[u8; 4]> {
    if tok.len() != 4 && tok.len() != 6 {
        return None;
    }
    if ieq(tok, b"RR73") {
        return None;
    }
    let a = tok[0].to_ascii_uppercase();
    let b = tok[1].to_ascii_uppercase();
    if !(b'A'..=b'R').contains(&a) || !(b'A'..=b'R').contains(&b) {
        return None;
    }
    if !tok[2].is_ascii_digit() || !tok[3].is_ascii_digit() {
        return None;
    }
    if tok.len() == 6 {
        let e = tok[4].to_ascii_uppercase();
        let f = tok[5].to_ascii_uppercase();
        if !(b'A'..=b'X').contains(&e) || !(b'A'..=b'X').contains(&f) {
            return None;
        }
    }
    Some([a, b, tok[2], tok[3]])
}

fn strip_angles(s: &[u8]) -> &[u8] {
    if s.len() >= 2 && s[0] == b'<' && s[s.len() - 1] == b'>' {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freq::mhz;

    #[test]
    fn next_tx_slot_handles_before_and_after_5s() {
        // Even slot 100, want even: <5s stays 100, >=5s jumps to 102.
        assert_eq!(next_tx_slot(false, 100, 4_999, 5_000), 100);
        assert_eq!(next_tx_slot(false, 100, 5_000, 5_000), 102);
        // Even slot 100, want odd: always 101.
        assert_eq!(next_tx_slot(true, 100, 1_000, 5_000), 101);
        assert_eq!(next_tx_slot(true, 100, 9_000, 5_000), 101);
    }

    #[test]
    fn worked_call_only_needs_band_and_call() {
        let mut rec = Ft8Qso::EMPTY;
        rec.my_call = StrBuf::from_bytes(b"BG7NZL");
        rec.peer_call = StrBuf::from_bytes(b"K1ABC/P");
        rec.my_grid = *b"OL63";
        rec.peer_grid = *b"FN42";
        rec.freq = mhz(28) + 7_400;
        rec.doubtful = false;
        assert!(worked_call(&rec, b"BG7NZL", 10, b"K1ABC"), "same band and call");
        assert!(!worked_call(&rec, b"BG7NZL", 10, b"W2XYZ"));
        assert!(!worked_call(&rec, b"BG7NZL", 20, b"K1ABC"), "other band");
        rec.doubtful = true;
        assert!(!worked_call(&rec, b"BG7NZL", 10, b"K1ABC"), "unfinished does not count");
    }
}
