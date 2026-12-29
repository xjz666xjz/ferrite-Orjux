//! The last-heard orange dot (Orjux, Dec 12 2026): one 5x5 square right of the slot's letter, in all three home
//! layouts, on the slot that was heard last — receiving it, or transmitting on it.
use ferrite_core::keys::{Key, PTT_A};
use ferrite_sim::simcore::Event;

mod common;
use common::Radio;

/// The dot's colour in the frame buffer (LOGO_ORANGE, 5:6:5 expanded back to 8:8:8).
fn orange(c: u32) -> bool {
    let (r, g, b) = ((c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF);
    r >= 0xE0 && (0x80..=0xB0).contains(&g) && b <= 0x70
}

/// `(count, left, top)` of the orange pixels: the dot is 5x5, so exactly one, at one place.
fn dots(r: &Radio) -> (usize, i32, i32) {
    let px = r.sim.screen_rgb();
    let (mut n, mut x0, mut y0) = (0, 999, 999);
    for y in 0..320 {
        for x in 0..240 {
            if orange(px[(y * 240 + x) as usize]) {
                n += 1;
                x0 = x0.min(x);
                y0 = y0.min(y);
            }
        }
    }
    (n, x0, y0)
}

/// B's fake carrier heard, then a transmission: the dot lands right of that slot's letter, in every layout (the
/// cards' compact card, single's B line, activity's B card). One test, not two: the simulator's screens share
/// statics, so two tests in parallel threads race on them.
#[test]
fn the_dot_follows_the_last_heard_slot() {
    for l in 0..3u8 {
        let mut r = Radio::new();
        for _ in 0..l {
            r.event(Event::Layout);
        }
        r.home();
        while !r.sim.radio().live.slots[1].squelch_open {
            r.wait(20);
        }
        r.wait(600);
        let (n, x, y) = dots(&r);
        assert_eq!(n, 25, "layout {l}: one 5x5 dot on B");
        assert!((22..=30).contains(&x), "layout {l}: the dot sits in B's header gutter (x {x})");
        // B is the second slot: the cards' second card, single's first line, activity's second card.
        let (top, bottom) = match l {
            0 => (107, 190),
            1 => (252, 280),
            _ => (107, 186),
        };
        assert!(y >= top && y + 5 <= bottom, "layout {l}: the dot is on B (y {y})");
    }
    // A transmission moves it to the slot that transmitted.
    for l in 0..3u8 {
        let mut r = Radio::new();
        for _ in 0..l {
            r.event(Event::Layout);
        }
        r.home();
        r.sim.radio_mut().live.slots[2].scanning = false; // C's scan hits would steal the marker
        r.down(Key::Ptt(PTT_A)).wait(300).up(Key::Ptt(PTT_A)).wait(120);
        let (n, x, y) = dots(&r);
        assert_eq!(n, 25, "layout {l}: one dot, on A");
        assert!((23..=30).contains(&x), "layout {l}: the dot sits in A's header gutter (x {x})");
        assert!((25..=45).contains(&y), "layout {l}: the dot is on A's header (y {y})");
    }
}
