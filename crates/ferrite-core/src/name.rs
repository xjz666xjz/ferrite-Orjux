//! The characters a channel name may hold (CHAN-31, decision 221): letters, digits, space and a few symbols. The
//! two name fonts (`NAME_26`, `NAME_22`) are cut to this set, so every way a name gets in maps to it.

/// The symbols a channel name may hold, besides letters, digits and space (CHAN-31).
pub const NAME_SYMBOLS: &[u8] = b"-./_#+&()'!";

/// What a character outside the set becomes (CHAN-31).
pub const NAME_STAND_IN: u8 = b'-';

/// A byte a channel name may hold (CHAN-31): A-Z, a-z, 0-9, space and [`NAME_SYMBOLS`].
pub fn name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b' ' || NAME_SYMBOLS.contains(&c)
}

/// One byte of a name into the set: itself, or [`NAME_STAND_IN`] (CHAN-31; a 2-byte UTF-8 letter gives two).
/// Chinese names (the Orjux branch): a UTF-8 byte past ASCII (0x80 and up) is kept, so a name can hold up to
/// five 汉字 in its 16 bytes; [`trim_utf8`] makes sure a cut never splits one.
pub fn map_name(c: u8) -> u8 {
    if name_char(c) || c >= 0x80 { c } else { NAME_STAND_IN }
}

/// Drop a partial UTF-8 sequence at the end of a name (a 16-byte cut through a 汉字 would draw as '?').
pub fn trim_utf8(b: &mut [u8]) {
    let mut n = b.len();
    while n > 0 && b[n - 1] >= 0x80 {
        n -= 1;
        if b[n] & 0xC0 == 0xC0 {
            // a starter byte: keep the sequence only if all its bytes are here
            let want = if b[n] & 0xF8 == 0xF0 { 4 } else if b[n] & 0xF0 == 0xE0 { 3 } else if b[n] & 0xE0 == 0xC0 { 2 } else { 1 };
            if b.len() - n < want {
                b[n..].fill(0);
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CHAN-31: the set is A-Z, a-z, 0-9, space and - . / _ # + & ( ) ' !; anything else maps to '-'.
    #[test]
    fn chan_31_name_set() {
        let set: std::vec::Vec<u8> = (0..=255u8).filter(|&c| name_char(c)).collect();
        assert_eq!(set.len(), 26 * 2 + 10 + 1 + 11);
        for c in b"AZaz09 -./_#+&()'!" {
            assert!(name_char(*c) && map_name(*c) == *c);
        }
        for c in b"?*@=:;%\"<>[]$^~|{}\\`,\x00\x7f" {
            assert_eq!(map_name(*c), b'-', "{:?}", *c as char);
        }
        // Chinese names (the Orjux branch): UTF-8 bytes pass through, and a cut through one is trimmed.
        assert_eq!(map_name(0xC3), 0xC3);
        let mut cut = [0u8; 16];
        cut[14..].copy_from_slice(&[0xE8, 0xB5]); // two bytes of a 3-byte 汉字, cut by the 16-byte field
        trim_utf8(&mut cut);
        assert_eq!(&cut[14..], &[0, 0]);
    }
}
