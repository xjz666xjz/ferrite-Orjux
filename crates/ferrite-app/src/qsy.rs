//! QSY (APRS-60, APRS-61): a message that says "QSY 145.500MHz T079 +060" asks the other station to move to that
//! frequency, with a tone and an offset. Sending: the compose menu puts the slot's, a channel's or a typed
//! frequency in the text; receiving: any APRS packet's text is scanned for one and, when it is a strict hit, the
//! radio offers to move there.
//!
//! Strict (offers the switch): `145.500MHz`, `145.50 MHz`, then an optional tone (`T079`, `C079`, `D023`), shift
//! (`+060`, `-000` simplex) and range (`R12m`, `R5k`), in that order, spaces between, missing fields skipped.
//! Falls back to a hint only: a bare `145.500`, `QSY 145.500` without MHz, `QSY:145.500MHz`, `145.500 T88.5`.

use crate::slot::{CTCSS, DCS_FLAG, DCS_INV};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_ui::text::{Buf, Zero};
use ufmt::uwrite;

/// How long a tag can be: "QSY 1300.000MHz D777I +999".
pub const LEN: usize = 32;

/// What a QSY tag says: the frequency, the tone (0 none; CTCSS in tenths of a hertz, or [`DCS_FLAG`] and the code)
/// and the shift in hertz (0 none).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Qsy {
    pub freq: Freq10,
    pub tone: u16,
    pub offset: i32,
}

/// A scan result: the QSY, and whether it is a strict hit (the radio may offer the switch) or only a hint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub q: Qsy,
    pub strict: bool,
}

/// The lowest and highest frequencies a QSY may name (MHz), as the spec says.
pub const LOW_MHZ: u32 = 18;
pub const HIGH_MHZ: u32 = 1300;

/// "QSY 145.500MHz T079 +060": the frequency in MHz, three to five decimals (10 Hz), the decimals' trailing zeros
/// cut back to three; `MHz`; then the tone and the offset when there are any.
pub fn text(q: Qsy) -> Buf<LEN> {
    let f = q.freq;
    let (m, mut r) = (f / 100_000, f % 100_000);
    let mut n = 5;
    while n > 3 && r % 10 == 0 {
        (r, n) = (r / 10, n - 1);
    }
    let mut b = Buf::<LEN>::new();
    b.push(b"QSY ");
    let _ = uwrite!(b, "{}.{}MHz", m, Zero(r, n));
    if q.tone != 0 {
        b.push(b" ");
        tone_text(q.tone, &mut b);
    }
    if q.offset != 0 {
        b.push(if q.offset < 0 { b" -" } else { b" +" });
        pad(&mut b, q.offset.unsigned_abs() / 10_000, 3);
    }
    b
}

/// The tag as a page shows it: "145.500 T88.5 +060" (no QSY, no MHz).
pub fn short(q: &Qsy, b: &mut Buf<24>) {
    b.clear();
    let _ = uwrite!(b, "{}.", q.freq / 100_000);
    pad(b, q.freq / 100 % 1000, 3);
    if q.tone != 0 {
        b.push(b" ");
        tone_short(q.tone, b);
    }
    if q.offset != 0 {
        b.push(if q.offset < 0 { b" -" } else { b" +" });
        pad(b, q.offset.unsigned_abs() / 10_000, 3);
    }
}

/// The tone as a page shows it: "T88.5" (tenths kept), "D023I".
fn tone_short<const N: usize>(t: u16, b: &mut Buf<N>) {
    if t & DCS_FLAG == 0 {
        b.push(b"T");
        pad(b, (t / 10) as u32, 2);
        b.push(b".");
        b.push(&[b'0' + (t % 10) as u8]);
    } else {
        let c = t & 0x1FF;
        b.push(b"D");
        pad(b, c as u32, 3);
        if t & DCS_INV != 0 {
            b.push(b"I");
        }
    }
}

/// The tone as the tag writes it: "T079" (CTCSS, tenths dropped), "D023" or "D023I".
fn tone_text<const N: usize>(t: u16, b: &mut Buf<N>) {
    if t & DCS_FLAG == 0 {
        b.push(b"T");
        pad(b, (t / 10) as u32, 3);
    } else {
        b.push(b"D");
        pad8(b, (t & 0x1FF) as u32);
        if t & DCS_INV != 0 {
            b.push(b"I");
        }
    }
}

/// Three octal digits (`023`).
fn pad8<const N: usize>(b: &mut Buf<N>, v: u32) {
    b.push(&[b'0' + ((v >> 6) & 7) as u8, b'0' + ((v >> 3) & 7) as u8, b'0' + (v & 7) as u8]);
}

/// Zero-padded digits (`060`).
fn pad<const N: usize>(b: &mut Buf<N>, v: u32, w: usize) {
    let mut d = [b'0'; 4];
    let (mut n, mut v) = (0, v);
    while v > 0 && n < 4 {
        d[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    for _ in n..w {
        b.push(b"0");
    }
    for i in (0..n).rev() {
        b.push(&[d[i]]);
    }
}

/// The frequency may not be glued to a digit, N, E, ° or a colon (coordinates, times, serial numbers).
fn boundary(text: &[u8], i: usize) -> bool {
    match i.checked_sub(1).and_then(|k| text.get(k)) {
        None => true,
        Some(&c) => {
            !(c.is_ascii_digit()
                || c == b':'
                || c == 0xB0 // ° is C2 B0: the second byte is what sits right before the digits
                || matches!(c.to_ascii_uppercase(), b'N' | b'E'))
        }
    }
}

/// A frequency at `i`: `ddd.ddd` (1-4 digits, a dot, 1-5 decimals), in 10 Hz units, and where it ends.
fn freq_at(text: &[u8], i: usize) -> Option<(Freq10, usize)> {
    let mut j = i;
    let (mut m, mut nd) = (0u32, 0);
    while j < text.len() && text[j].is_ascii_digit() && nd < 4 {
        m = m * 10 + (text[j] - b'0') as u32;
        j += 1;
        nd += 1;
    }
    if nd == 0 || text.get(j) != Some(&b'.') {
        return None;
    }
    j += 1;
    let (mut frac, mut scale, mut fd) = (0u32, 1u32, 0);
    while j < text.len() && text[j].is_ascii_digit() && fd < 5 {
        frac = frac * 10 + (text[j] - b'0') as u32;
        scale *= 10;
        j += 1;
        fd += 1;
    }
    if fd == 0 {
        return None;
    }
    let f = m * 100_000 + frac * 100_000 / scale;
    let mh = f / 100_000; // MHz
    if !(LOW_MHZ..=HIGH_MHZ).contains(&mh) {
        return None;
    }
    Some((f, j))
}

/// Whether `MHz` follows (a space allowed before it only when the frequency has two decimals).
fn mhz_at(text: &[u8], mut j: usize) -> Option<usize> {
    if text.get(j..j + 3).is_some_and(|w| w.eq_ignore_ascii_case(b"MHz")) {
        return Some(j + 3);
    }
    if text.get(j) == Some(&b' ') {
        j += 1;
        if text.get(j..j + 3).is_some_and(|w| w.eq_ignore_ascii_case(b"MHz")) {
            return Some(j + 3);
        }
    }
    None
}

/// A tone token (`T079`, `t079`, `C079`, `D023`, `D023I`, `tOFF`), and where it ends.
fn tone_at(text: &[u8], at: usize) -> Option<(u16, usize)> {
    let mut j = at;
    while j < text.len() && text[j] == b' ' {
        j += 1;
    }
    let c = *text.get(j)?;
    let up = c.to_ascii_uppercase();
    let n = text.len();
    if up == b'T' && text.get(j + 1..j + 4).is_some_and(|w| w.eq_ignore_ascii_case(b"OFF")) {
        return Some((0, j + 4));
    }
    if up == b'D' {
        let mut k = j + 1;
        let (mut code, mut digits) = (0u32, 0);
        while k < n && digits < 3 && (b'0'..=b'7').contains(&text[k]) {
            code = code * 8 + (text[k] - b'0') as u32;
            k += 1;
            digits += 1;
        }
        if digits == 0 {
            return None;
        }
        let mut t = DCS_FLAG | code as u16;
        if k < n && text[k].to_ascii_uppercase() == b'I' {
            t |= DCS_INV;
            k += 1;
        } else if k < n && text[k].to_ascii_uppercase() == b'N' {
            k += 1;
        }
        return Some((t, k));
    }
    if up == b'T' || up == b'C' {
        let mut k = j + 1;
        let (mut whole, mut tenth) = (0u32, None);
        while k < n && whole < 1000 && text[k].is_ascii_digit() {
            whole = whole * 10 + (text[k] - b'0') as u32;
            k += 1;
        }
        if k < n && text[k] == b'.' {
            let mut d = 0u32;
            let mut w = 1;
            k += 1;
            while k < n && w < 10 && text[k].is_ascii_digit() {
                d = d * 10 + (text[k] - b'0') as u32;
                w *= 10;
                k += 1;
            }
            tenth = Some((whole * 10 + d) as u16); // T88.5 as typed
        }
        if whole == 0 && tenth.is_none() {
            return None;
        }
        let t = tenth.unwrap_or_else(|| {
            // The standard drops the tenths: T079 is 79.7 Hz. Take the list's tone with that whole part.
            let w = whole as u16;
            CTCSS.iter().copied().find(|&c| c / 10 == w).unwrap_or(w * 10)
        });
        if !(CTCSS[0]..=CTCSS[CTCSS.len() - 1]).contains(&t) {
            return None;
        }
        return Some((t, k));
    }
    None
}

/// A shift token (`+060`, `-500`, `-000` simplex, `±`), and where it ends.
fn offset_at(text: &[u8], at: usize) -> Option<(i32, usize)> {
    let mut j = at;
    while j < text.len() && text[j] == b' ' {
        j += 1;
    }
    let c = *text.get(j)?;
    if c == 0xC2 && text.get(j + 1) == Some(&0xB1) {
        return Some((0, j + 2)); // ±: simplex, said out loud
    }
    if c != b'+' && c != b'-' {
        return None;
    }
    let mut k = j + 1;
    let (mut n, mut digits) = (0u32, 0);
    while k < text.len() && digits < 3 && text[k].is_ascii_digit() {
        n = n * 10 + (text[k] - b'0') as u32;
        k += 1;
        digits += 1;
    }
    let o = n as i32 * 10_000;
    Some((if c == b'-' { -o } else { o }, k))
}

/// Whether what follows a frequency makes it a coordinate: a latitude's N, a longitude's E, a degree sign.
fn coord_like(text: &[u8], at: usize) -> bool {
    matches!(text.get(at), Some(b'N' | b'E' | b'n' | b'e' | 0xB0))
}

/// A range token (`R12m`, `R5k`), and where it ends. It says how far the other station is; nothing here uses it.
fn range_at(text: &[u8], at: usize) -> Option<usize> {
    let mut j = at;
    while j < text.len() && text[j] == b' ' {
        j += 1;
    }
    if !text.get(j).is_some_and(|c| c.eq_ignore_ascii_case(&b'R')) {
        return None;
    }
    let mut k = j + 1;
    let mut n = 0;
    while k < text.len() && text[k].is_ascii_digit() && n < 3 {
        k += 1;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    if text.get(k).is_some_and(|c| c.eq_ignore_ascii_case(&b'm') || c.eq_ignore_ascii_case(&b'k')) {
        return Some(k + 1);
    }
    None
}

/// What follows a QSY tag: tone, shift and range, in order, each optional.
fn tail(text: &[u8], at: usize) -> (u16, i32, usize) {
    let mut end = at;
    let mut tone = 0;
    let mut offset = 0;
    if let Some((t, k)) = tone_at(text, end) {
        if t != 0 || text.get(end..).is_some_and(|r| r.iter().take_while(|c| **c == b' ').count() > 0) {
            tone = t;
            end = k;
        }
    }
    if let Some((o, k)) = offset_at(text, end) {
        offset = o;
        end = k;
    }
    if let Some(k) = range_at(text, end) {
        end = k;
    }
    (tone, offset, end)
}

/// The QSY in a text, strict or a hint: the first strict one wins, else the first hint.
pub fn scan(text: &[u8]) -> Option<Hit> {
    let mut hint: Option<Hit> = None;
    let mut i = 0;
    while i < text.len() {
        // A QSY tag: "QSY 145.500MHz", "QSY: 433.500", "QSY 145.500"
        if i + 3 <= text.len()
            && text[i].eq_ignore_ascii_case(&b'Q')
            && text[i + 1].eq_ignore_ascii_case(&b'S')
            && text[i + 2].eq_ignore_ascii_case(&b'Y')
            && boundary(text, i)
        {
            let mut j = i + 3;
            let mut colon = false;
            while j < text.len() && (text[j] == b' ' || text[j] == b':') {
                colon |= text[j] == b':';
                j += 1;
            }
            if let Some((f, k)) = freq_at(text, j) {
                if coord_like(text, k) {
                    i += 1;
                    continue;
                }
                let mh = mhz_at(text, k);
                let mut end = mh.unwrap_or(k);
                let (tone, offset, e) = tail(text, end);
                end = e;
                let q = Qsy { freq: f, tone, offset };
                let strict = mh.is_some() && !colon;
                if strict {
                    return Some(Hit { q, strict: true });
                }
                hint.get_or_insert(Hit { q, strict: false });
                i = end.max(i + 3);
                continue;
            }
        }
        // A bare frequency: strict only with MHz, otherwise a hint.
        if boundary(text, i) && text[i].is_ascii_digit() {
            if let Some((f, k)) = freq_at(text, i) {
                if coord_like(text, k) {
                    i += 1;
                    continue;
                }
                let mh = mhz_at(text, k);
                let mut end = mh.unwrap_or(k);
                let (tone, offset, e) = tail(text, end);
                end = e;
                let q = Qsy { freq: f, tone, offset };
                if mh.is_some() {
                    return Some(Hit { q, strict: true });
                }
                hint.get_or_insert(Hit { q, strict: false });
                i = end.max(i + 1);
                continue;
            }
        }
        i += 1;
    }
    hint
}

/// The QSY in an APRS object's name and comment: a name of seven characters `ddd.ddd` is a frequency; a second
/// frequency in the comment is the cross-band receive frequency, and wins.
pub fn scan_object(name: &[u8], comment: &[u8]) -> Option<Hit> {
    let n = name.get(..7)?;
    if !(n[0..3].iter().all(u8::is_ascii_digit) && n[3] == b'.' && n[4..7].iter().all(u8::is_ascii_digit)) {
        return scan(comment);
    }
    let f = n[0..3].iter().fold(0u32, |a, &c| a * 10 + (c - b'0') as u32) * 100_000
        + n[4..7].iter().fold(0u32, |a, &c| a * 10 + (c - b'0') as u32) * 100;
    let mut q = Qsy { freq: f, ..Qsy::default() };
    let (tone, offset, _) = tail(comment, 0);
    (q.tone, q.offset) = (tone, offset);
    if let Some(h) = scan(comment) {
        if h.q.freq != f {
            return Some(Hit { q: h.q, strict: true }); // the cross-band receive frequency
        }
    }
    Some(Hit { q, strict: true })
}

/// Where the text's QSY tag is, from its Q to its last digit (or tone/offset): for replacing one in place.
pub fn span(text: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i + 3 <= text.len() {
        if text[i].eq_ignore_ascii_case(&b'Q')
            && text[i + 1].eq_ignore_ascii_case(&b'S')
            && text[i + 2].eq_ignore_ascii_case(&b'Y')
            && boundary(text, i)
        {
            let mut j = i + 3;
            while j < text.len() && (text[j] == b' ' || text[j] == b':') {
                j += 1;
            }
            if let Some((_, k)) = freq_at(text, j) {
                if coord_like(text, k) {
                    i += 1;
                    continue;
                }
                let end = mhz_at(text, k).unwrap_or(k);
                let (_, _, e) = tail(text, end);
                return Some((i, e));
            }
        }
        i += 1;
    }
    None
}

/// What a message asks the radio to move to, if its text has a QSY the radio can receive (APRS-61).
pub fn of(text: &[u8]) -> Option<Qsy> {
    scan(text).map(|h| h.q)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(f: Freq10, tone: u16, offset: i32) -> Qsy {
        Qsy { freq: f, tone, offset }
    }

    #[test]
    fn writes_the_standard_tag() {
        assert_eq!(text(q(mhz(145) + 50_000, 0, 0)).as_bytes(), b"QSY 145.500MHz");
        assert_eq!(text(q(mhz(446) + 625, 0, 0)).as_bytes(), b"QSY 446.00625MHz");
        assert_eq!(text(q(mhz(145) + 50_000, 797, 600_000)).as_bytes(), b"QSY 145.500MHz T079 +060");
        assert_eq!(text(q(mhz(439) + 98_750, DCS_FLAG | 0o23, -5_000_000)).as_bytes(), b"QSY 439.9875MHz D023 -500");
    }

    #[test]
    fn strict_forms_are_taken() {
        let f = mhz(145) + 50_000;
        let h = scan(b"QSY 145.500MHz T079 +060").unwrap();
        assert!(h.strict);
        assert_eq!(h.q, q(f, 797, 600_000));
        let h = scan(b"145.50 MHz").unwrap();
        assert!(h.strict);
        assert_eq!(h.q.freq, f);
        let h = scan(b"Move to 145.500MHz R12m").unwrap();
        assert!(h.strict && h.q.freq == f);
        let h = scan(b"QSY 145.500MHz -000").unwrap();
        assert!(h.strict && h.q.offset == 0);
    }

    #[test]
    fn fallbacks_only_hint() {
        for t in [
            &b"145.500"[..],
            b"QSY 145.500",
            b"QSY:145.500MHz",
            b"145.500 T88.5",
            b"QSY 145.500?",
        ] {
            let h = scan(t).unwrap();
            assert!(!h.strict, "{:?}", core::str::from_utf8(t));
        }
    }

    #[test]
    fn coordinates_and_times_are_not_frequencies() {
        assert_eq!(scan(b"25.123N 121.456E"), None);
        assert_eq!(scan(b"12:34:56"), None);
        assert_eq!(scan(b"#1234 145.500"), Some(Hit { q: q(mhz(145) + 50_000, 0, 0), strict: false }));
    }

    #[test]
    fn out_of_range_is_dropped() {
        assert_eq!(scan(b"1450.000MHz"), None);
        assert_eq!(scan(b"2.000MHz"), None);
        assert_eq!(scan(b"1300.000MHz").map(|h| h.strict), Some(true));
    }

    #[test]
    fn object_names_carry_the_frequency() {
        let h = scan_object(b"145.500", b"").unwrap();
        assert!(h.strict);
        assert_eq!(h.q.freq, mhz(145) + 50_000);
        let h = scan_object(b"145.500A", b"cross 433.500MHz").unwrap();
        assert_eq!(h.q.freq, mhz(433) + 50_000);
    }

    #[test]
    fn span_covers_the_tag() {
        let t = b"lunch QSY 145.500MHz T079 +060 then";
        let (a, b) = span(t).unwrap();
        assert_eq!(&t[a..b], b"QSY 145.500MHz T079 +060");
    }

    #[test]
    fn reads_what_it_writes() {
        for x in [
            q(mhz(145) + 50_000, 0, 0),
            q(mhz(446) + 625, 885, 600_000),
            q(mhz(146) + 52_000, 1_000, -600_000),
            q(mhz(1300), 0, 0),
        ] {
            assert_eq!(of(text(x).as_bytes()), Some(x), "{:?}", text(x));
        }
    }

    #[test]
    fn shows_short() {
        let mut b = Buf::<24>::new();
        short(&q(mhz(145) + 50_000, 885, 600_000), &mut b);
        assert_eq!(b.as_bytes(), b"145.500 T88.5 +060".as_slice());
    }
}
