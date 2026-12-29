//! The font part read through `ferrite_core::part` matches the built-in tables byte for byte.
//! A separate test process: `part`'s reader and mounted lengths are process-wide.

use ferrite_core::part;
use ferrite_ui::assets::{self, FONT_BODY};
use ferrite_ui::font4::Table;
use std::sync::OnceLock;

static FILE: OnceLock<Vec<u8>> = OnceLock::new();

fn read(addr: u32, buf: &mut [u8]) -> bool {
    let f = FILE.get().unwrap();
    let start = part::FONT.slot.start as u64;
    for (i, d) in buf.iter_mut().enumerate() {
        let a = addr as u64 + i as u64;
        *d = if a >= start && a < start + f.len() as u64 { f[(a - start) as usize] } else { 0xFF };
    }
    true
}

#[test]
fn font_part_matches_the_built_in_tables() {
    let mut f = part::header(&part::FONT, ferrite_core::BUILD, FONT_BODY).to_vec();
    f.extend_from_slice(FONT_BODY);
    let _ = FILE.set(f);
    part::set_reader(read);
    let i = part::KINDS.iter().position(|k| k.magic == part::FONT.magic).unwrap();
    assert_ne!(part::mount() & (1 << i), 0, "font part not mounted");

    let codes = Table::<u16>::part(ferrite_ui::fontpack::OFF_CJK_12_CODES, ferrite_ui::fontpack::N_CJK_12_CODES);
    assert_eq!(codes.len(), assets::CJK_12.codes.len());
    for i in [0, 1, 123, 6891] {
        assert_eq!(codes.get(i), assets::CJK_12.codes.get(i), "code {i}");
    }
    let bits = Table::<u8>::part(ferrite_ui::fontpack::OFF_CJK_12_BITS, ferrite_ui::fontpack::N_CJK_12_BITS);
    let mut a = [0u8; 512];
    let mut b = [0u8; 512];
    assert!(bits.read(17 * 100, &mut a[..17]));
    assert!(assets::CJK_12.bits.read(17 * 100, &mut b[..17]));
    assert_eq!(&a[..17], &b[..17]);

    let ui = Table::<u8>::part(ferrite_ui::fontpack::OFF_UI_12_BITS, ferrite_ui::fontpack::N_UI_12_BITS);
    let mut a = [0u8; 512];
    let mut b = [0u8; 512];
    assert!(ui.read(0, &mut a[..100]));
    assert!(assets::UI_12.bits.read(0, &mut b[..100]));
    assert_eq!(&a[..100], &b[..100]);
}
