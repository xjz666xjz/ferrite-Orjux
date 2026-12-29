//! The clock alarm (Orjux, Dec 14 2026): 0 7 10 rings the bell at its minute, wakes a dark screen, and does not
//! ring again in the same minute; the next day's minute rings again.
//!
//! Run with `--test-threads=1`: the two tests share the simulator's screen statics.
use ferrite_core::keys::Key;
use ferrite_core::msg::RadioCmd;

mod common;
use common::Radio;

/// Only the bell's beeps: the keys' clicks are beeps too, at their own pitch.
fn beeps(r: &Radio) -> usize {
    r.sim.cmds.iter().filter(|c| matches!(c, RadioCmd::Beep { hz: 1_200, ms: 100 })).count()
}

/// The alarm's local minute at a UTC base, as the App reads it.
fn local_min(utc: u64) -> u16 {
    ferrite_app::gpsdata::local_clock(utc as u32, ferrite_app::settings::TZ_DEFAULT).0
}

#[test]
fn the_alarm_rings_at_its_minute_only() {
    let mut r = Radio::new();
    let t0 = 1_793_541_600u64;
    r.sim.set_clock(t0);
    r.home();
    let at = (local_min(t0) + 1) % 1440;
    r.sim.app_mut().settings_mut().set_alarm_min(at);
    r.wait(200);
    assert_eq!(beeps(&r), 0, "nothing rings before its minute");
    // A minute away from it: still nothing.
    r.sim.set_clock(t0 + 120);
    r.wait(3000);
    assert_eq!(beeps(&r), 0, "no ring at another minute");
    // Its own minute.
    r.sim.set_clock(t0 + 60);
    r.wait(8000); // the whole bell (18 beeps over ~7 s)
    let n = beeps(&r);
    assert!(n > 0, "the alarm rang at its minute");
    assert!(n >= 16, "the whole bell, {n} beeps");
    // The same minute again: no second bell.
    r.wait(3000);
    assert_eq!(beeps(&r), n, "once a minute, not a loop");
    // Off: no ring at all.
    r.sim.app_mut().settings_mut().set_alarm_min((at + 300) % 1440);
    r.sim.set_clock(t0 + 180);
    r.wait(2000);
    assert_eq!(beeps(&r), n, "another minute's alarm is a different time");
}

#[test]
fn the_alarm_lights_a_dark_screen() {
    let mut r = Radio::new();
    let t0 = 1_793_541_600u64;
    r.sim.set_clock(t0);
    r.home();
    let at = (local_min(t0) + 1) % 1440;
    r.sim.app_mut().settings_mut().set_alarm_min(at);
    // The screen goes dark first (5 s backlight, no wake on carrier): then the alarm lights it.
    {
        let s = r.sim.app_mut().settings_mut();
        s.backlight = 1;
        s.dim = false;
        s.wake_on = 0;
    }
    r.wait(6000);
    assert!(r.sim.app().dark(), "the screen was dark before the alarm");
    r.sim.set_clock(t0 + 60);
    r.wait(1500);
    assert!(beeps(&r) > 0, "the alarm rang");
    assert!(!r.sim.app().dark(), "and lit the screen");
    let _ = Key::Menu;
}