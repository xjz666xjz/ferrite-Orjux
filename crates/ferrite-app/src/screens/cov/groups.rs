//! The settings groups (chapter 11 and appendix A): rows that show their state (the power-on text, the pager's
//! frequency, the log's new count), OK on the power-on text, the calibration's names, Dry TX from the link.

use super::*;
use crate::screens::groups::{self, Group};
use ferrite_core::msg::CalState;
use ferrite_ui::text::Buf;

fn row(t: &T, path: &[u8]) -> String {
    let mut b = Buf::<24>::new();
    groups::wired(&t.app, &t.dev, path, &mut b);
    String::from_utf8_lossy(b.as_bytes()).into_owned()
}

/// BOOT-9: the power-on message row shows its text when Text is chosen; OK on it edits the text.
#[test]
fn power_on_text() {
    let mut t = T::new();
    t.app.set.pon = 2;
    t.app.set.pon_text = crate::settings::Text::EMPTY;
    for &c in b"HELLO" {
        t.app.set.pon_text.push(c);
    }
    assert_eq!(row(&t, &[7, 3, 2]), "HELLO");
    t.open(Dest::Sub(7, 3));
    t.tap(Key::Digit(2));
    t.tap(Key::Menu);
    assert!(matches!(t.screen(), Screen::Text(x) if x.to == crate::screens::text::TextFor::PowerOn), "{}", t.name());
    assert_eq!(t.app.text.as_bytes(), b"HELLO");
}

/// DISP-26, Orjux (Dec 8, 2026): "发射时息屏" is off by default (the screen stays lit through a transmission), and
/// one knob step turns blanking on. The stored bit stays `tx_light`, so the menu shows its inverse.
#[test]
fn tx_blanking_is_off_by_default() {
    let mut t = T::new();
    let e = groups::entry_of(&[7, 4, 3]).expect("0 7 4 3 is a menu row");
    assert_eq!(e.name(), "发射时息屏");
    assert_eq!(e.value(), "关", "the menu's own default text");
    assert!(t.app.set.tx_light, "Settings::DEFAULT keeps the screen lit");
    groups::change(&mut t.app, &[7, 4, 3], 1);
    assert!(!t.app.set.tx_light, "blanking on");
    groups::change(&mut t.app, &[7, 4, 3], 1);
    assert!(t.app.set.tx_light, "and off again");
}

/// MDC-3 (Orjux, Dec 8 2026): the 最近 MDC row shows nothing heard, then the last unit ID and the side it came on.
#[test]
fn mdc_last_row() {
    use ferrite_core::mdc::{Packet, ARG_PTT, OP_PTT_POST, OP_PTT_PRE};
    let mut t = T::new();
    assert_eq!(row(&t, &[8, 10, 6]), "无");
    t.app.mdc_last = Some(Packet { op: OP_PTT_PRE, arg: ARG_PTT, id: 0x1234 });
    assert_eq!(row(&t, &[8, 10, 6]), "1234 前");
    // Orjux (Dec 13 2026): the same four digits the menu takes — a 0800 on air reads 0800, not 800.
    t.app.mdc_last = Some(Packet { op: OP_PTT_PRE, arg: ARG_PTT, id: 0x0800 });
    assert_eq!(row(&t, &[8, 10, 6]), "0800 前");
    t.app.mdc_last = Some(Packet { op: OP_PTT_POST, arg: ARG_PTT, id: 0x1234 });
    assert_eq!(row(&t, &[8, 10, 6]), "1234 后");
}

/// Orjux（12-18）：MDC ID 存的就是发出去的四位十六进制，A-F 也显示得出来；旋钮 ±1，OK 进直接输入页。
#[test]
fn mdc_id_is_four_hex_digits() {
    let mut t = T::new();
    t.app.set.mdc_id = 0x0800;
    assert_eq!(row(&t, &[8, 10, 5]), "0800");
    groups::change(&mut t.app, &[8, 10, 5], 1);
    assert_eq!(t.app.set.mdc_id, 0x0801);
    assert!(
        t.app.out.iter().any(|c| matches!(c, ferrite_core::msg::RadioCmd::Mdc { id: 0x0801, .. })),
        "0x0801 goes out as itself"
    );
    t.app.set.mdc_id = 0xA1B2;
    assert_eq!(row(&t, &[8, 10, 5]), "A1B2");
}

/// DEC-4, DEC-18, INBOX-6: the pager row shows its frequency while decoding; the log's row its new count.
#[test]
fn rows_with_state() {
    let mut t = T::new();
    t.app.set.pocsag_on = true;
    t.app.set.pocsag_freq = ferrite_core::freq::mhz(439) + 98_750;
    assert_eq!(row(&t, &[4, 2]), "439.987");
    t.app.log_unread = 3;
    t.open(Dest::Group(4));
    t.shows("3 new");
    assert_eq!(t.screen().mockup(), Some("MenuGroup.png"));
    assert_eq!(Screen::Group(Group { g: 4, sub: 2, row: 0 }).mockup(), None, "a third-level list has none");
}

/// CAL-5, CAL-6: the calibration state's names.
#[test]
fn calibration_names() {
    for (c, want) in [
        (CalState::Unknown, "Not checked"),
        (CalState::Ok, "正常"),
        (CalState::Blank, "Blank: TX locked"),
        (CalState::Invalid, "Invalid: TX locked"),
        (CalState::CrcMismatch, "Changed: TX locked"),
    ] {
        assert_eq!(groups::cal_text(c), want);
    }
}

/// TX-48: Dry TX changes from the radio's own keys only, never the link's remote keys.
#[test]
fn dry_tx_not_from_the_link() {
    let mut t = T::ready();
    t.app.remote_in = true;
    assert!(!groups::change(&mut t.app, &[8, 10, 4], 1));
    assert!(!t.app.dry_tx());
    t.app.remote_in = false;
    assert!(groups::change(&mut t.app, &[8, 10, 4], 1));
    assert!(t.app.dry_tx());
}

/// MENU-14, TX-48: 8 10 4's two greyed reasons fit: on the help line with the row picked, in the toast a turn
/// shows, and as its value with another row picked.
#[test]
fn dry_tx_reasons_fit() {
    for (built, remote, why) in [(false, false, "not in this build"), (true, true, "on the radio only")] {
        let mut t = T::ready();
        t.dev.tx_built = built; // the app's copy follows the device's each tick
        t.app.radio.tx_built = built;
        t.app.remote_in = remote;
        t.app.screen = Screen::Group(Group { g: 8, sub: 8, row: 4 });
        t.draw();
        t.shows(why);
        t.knob(1);
        assert!(t.toast().ends_with(why), "{}", t.toast());
        t.draw();
        t.app.screen = Screen::Group(Group { g: 8, sub: 8, row: 0 }); // another row picked: the reason as 5's value
        t.draw();
        t.shows(why);
    }
}

/// SND-15.1: 0 8 8 6 and 0 8 8 7, the transmit filters, are greyed in a receive-only build (UI-RULES 2: shown, not
/// hidden): the reason on the help line, a turn only toasts it and leaves them on; the receive ones still turn.
#[test]
fn snd_15_transmit_filters_greyed_without_transmit() {
    let mut t = T::ready();
    t.dev.tx_built = false; // the app's copy follows the device's each tick
    t.app.radio.tx_built = false;
    for row in [5, 6] {
        t.app.screen = Screen::Group(Group { g: 8, sub: 8, row });
        t.draw();
        t.shows("receive only");
        t.knob(1);
        assert!(t.toast().ends_with("receive only"), "{}", t.toast());
        t.app.screen = Screen::Group(Group { g: 8, sub: 8, row: 0 }); // another row picked: the reason as the value
        t.draw();
        t.shows("receive only");
    }
    assert!(t.app.set.tx_hpf && t.app.set.preemph, "still on");
    for row in [7, 8] {
        t.app.screen = Screen::Group(Group { g: 8, sub: 8, row });
        t.knob(1);
    }
    assert!(!t.app.set.rx_hpf && !t.app.set.deemph, "the receive filters turn");
}

/// DISP-15.9: 0 7 4 7 is greyed while Dim (0 7 4 6) is off, and turns once it is on.
#[test]
fn disp_15_9_dark_after_greyed_without_dim() {
    let mut t = T::ready();
    t.app.screen = Screen::Group(Group { g: 7, sub: 4, row: 6 });
    t.draw();
    t.shows("Dim is off");
    t.knob(1);
    assert_eq!(t.app.set.dim_off, 0, "greyed: Never kept");
    t.app.set.dim = true;
    t.knob(1);
    assert_eq!(t.app.set.dim_off, 1, "1 min");
}
