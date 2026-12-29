//! The satellite alarm's bell (Orjux, Dec 14 2026): a pass alarm rings two rounds of nine beeps over ~7 s, at the
//! radio, and stops by itself; OK on its box stops it early.
use ferrite_core::keys::Key;
use ferrite_core::msg::RadioCmd;

mod common;
use common::Radio;

/// Only the bell's beeps: the keys' clicks are beeps too, at their own pitch.
fn beeps(r: &Radio) -> usize {
    r.sim.cmds.iter().filter(|c| matches!(c, RadioCmd::Beep { hz: 1_200, ms: 100 })).count()
}

/// Arm the alarm on the first pass (the picker's default lead), then step the clock on until it fires.
#[test]
fn the_alarm_rings_two_rounds_of_nine() {
    let mut r = Radio::new();
    r.sim.set_clock(ferrite_app::sat::SIM_T0 as u64);
    r.home();
    r.menu("0 3 6"); // MENU 0 3 6: satellites
    r.wait(4000); // predicted
    r.press(Key::Hash); // SAT-12: the alarm picker
    r.press(Key::Menu); // OK: set, on the last lead (5 min by default)
    r.press(Key::Exit);
    r.press(Key::Exit);
    assert_eq!(beeps(&r), 0, "nothing rings before the alarm");
    // The alarm's own clock: on until a jump lands inside its lead window (and before the rise).
    let mut t = ferrite_app::sat::SIM_T0 as u64;
    let mut fired = false;
    for _ in 0..3000 {
        t += 120;
        r.sim.set_clock(t);
        r.wait(100);
        if beeps(&r) > 0 {
            fired = true;
            break;
        }
    }
    assert!(fired, "the alarm rang at its lead");
    // The bell: 18 beeps of 100 ms at 1.2 kHz, over about 7 s, then silence.

    let mut at = Vec::new();
    let mut n = beeps(&r);
    for step in 1..=120 {
        r.wait(100);
        if beeps(&r) != n {
            at.push(step * 100);
            n = beeps(&r);
        }
    }
    assert_eq!(n, 18, "two rounds of nine beeps");
    assert!(at.len() >= 16, "the beeps come one at a time, not in one burst");
    assert!(at.last().unwrap() - at.first().unwrap() >= 6_000, "the bell runs about 7 s");
    let mut after = n;
    r.wait(3_000);
    after = beeps(&r);
    assert_eq!(after, n, "then it stops by itself");
}

/// OK on the alarm's box stops the bell where it is.
#[test]
fn ok_stops_the_bell() {
    let mut r = Radio::new();
    r.sim.set_clock(ferrite_app::sat::SIM_T0 as u64);
    r.home();
    r.menu("0 3 6");
    r.wait(4000);
    r.press(Key::Hash);
    r.press(Key::Menu);
    r.press(Key::Exit);
    r.press(Key::Exit);
    let mut t = ferrite_app::sat::SIM_T0 as u64;
    let mut fired = false;
    for _ in 0..3000 {
        t += 120;
        r.sim.set_clock(t);
        r.wait(100);
        if beeps(&r) > 0 {
            fired = true;
            break;
        }
    }
    assert!(fired);
    r.wait(300); // into the first round
    r.press(Key::Menu); // OK on the toast: the pass page, and silence
    let n = beeps(&r);
    r.wait(3_000);
    assert_eq!(beeps(&r), n, "no beep after OK");
}

/// The screen dark on its timer (0 7 4 1 = 5 s): the alarm still rings, and lights it.
#[test]
fn the_alarm_lights_a_dark_screen() {
    let mut r = Radio::new();
    r.sim.set_clock(ferrite_app::sat::SIM_T0 as u64);
    r.sim.app_mut().settings_mut().backlight = 1; // 5 s
    r.sim.app_mut().settings_mut().dim = false; // dark, not dimmed (0 7 4 6)
    r.sim.app_mut().settings_mut().wake_on = 0; // receiving doesn't hold the screen lit (0 7 4 4)
    r.home();
    r.menu("0 3 6");
    r.wait(4000);
    r.press(Key::Hash);
    r.press(Key::Menu);
    r.press(Key::Exit);
    r.press(Key::Exit);
    let mut guard = 0;
    while !r.sim.app().dark() && guard < 120 {
        r.wait(500);
        guard += 1;
    }
    assert!(r.sim.app().dark(), "the screen went dark on its own timer");
    let mut t = ferrite_app::sat::SIM_T0 as u64;
    let mut fired = false;
    for _ in 0..3000 {
        t += 120;
        r.sim.set_clock(t);
        r.wait(100);
        if beeps(&r) > 0 {
            fired = true;
            break;
        }
    }
    assert!(fired, "the bell rang with the screen dark");
    assert!(!r.sim.app().dark(), "and the screen came back on");
}
