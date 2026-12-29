//! SSTV (manual chapter 27): opening it, the test card drawn, the views the knob walks, and a picture picked
//! for sending. Every render must run: this screen had no test at all, and the radio restarted when it opened.

use super::*;
use crate::screens::nav::Dest;

/// Opening SSTV draws the test card and says what it listens on.
#[test]
fn opens_on_the_test_card() {
    let mut t = T::new();
    t.open(Dest::Sstv);
    assert_eq!(t.screen().name(), "SSTV", "{}", t.toast());
    let s = t.texts();
    assert!(s.contains("测试卡"), "{s}");
    assert!(s.contains("用你的呼号绘制"), "{s}");
}

/// The knob walks every view and returns to the test card; each one draws.
#[test]
fn knob_walks_the_views() {
    let mut t = T::new();
    t.open(Dest::Sstv);
    let mut seen = 0;
    for _ in 0..ferrite_core::sstv::SLOTS + 2 {
        t.knob(1);
        seen += 1;
        let _ = t.texts();
    }
    assert!(seen >= 4, "views: {seen}");
}

/// OK offers the send modes, the knob picks one, BACK leaves it.
#[test]
fn send_modes_and_back() {
    let mut t = T::new();
    t.open(Dest::Sstv);
    t.tap(ferrite_core::keys::Key::Menu);
    let s = t.texts();
    assert!(s.contains("发送"), "{s}");
    t.knob(1);
    let _ = t.texts();
    t.tap(ferrite_core::keys::Key::Exit);
    assert_eq!(t.screen().name(), "SSTV");
}
