//! The reader image's screens (BACKUP-9.4, decision 264): while Ferrite Console backs a radio up, the radio says so,
//! with the read's progress, instead of a blank or a diagnostics page. hwtest's reader screen, in Ferrite's fonts.
//!
//! ```text
//!        Ferrite Console
//!          Backing up
//!          your radio
//!   [==========----------]
//!          Reading 42%
//!      Keep the cable in.
//!      Don't turn it off.
//! ```
#[cfg(feature = "reader-static-font")]
use crate::reader_font::{NAME_26, UI_15B};
#[cfg(not(feature = "reader-static-font"))]
use crate::assets::{NAME_26, UI_15B};
use crate::gfx::{rgb565, Align, Gfx, AMBER, BG, BLUE, GREEN, LINE, SUB, TEXT};
use crate::panel::W;

/// 备份器未连接画面的橙色标识。
const ORANGE: u16 = rgb565(0xFF, 0x8A, 0x2B);

pub const BAR_X: i32 = 24;
pub const LOGO_Y: i32 = 2;
pub const TITLE_Y: i32 = 128;
pub const BAR_Y: i32 = 214;
pub const BAR_W: i32 = W - 2 * BAR_X;
pub const BAR_H: i32 = 8;
const STATUS_Y: i32 = BAR_Y + 32;

pub const TITLE: &[u8] = b"Ferrite Console";
pub const BIG: [&[u8]; 2] = ["正在备份".as_bytes(), "你的电台".as_bytes()];
pub const SMALL: [&[u8]; 2] = ["请保持连接。".as_bytes(), "请勿关机。".as_bytes()];
/// Before Console asks for the backup screen (the reader just started).
pub const WAIT_BIG: [&[u8]; 2] = ["备份器".as_bytes(), "等待连接".as_bytes()];
pub const WAIT_SMALL: [&[u8]; 2] = ["等待".as_bytes(), "Ferrite Console。".as_bytes()];
pub const DONE: &[u8] = "读取并校验完成".as_bytes();

/// What the bar shows: the read (`fdump`), then the radio's own CRC of the chip (`flashcrc`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Reading,
    Checking,
}

fn page(lcd: &mut impl Gfx, big: [&[u8]; 2], small: [&[u8]; 2], accent: u16) {
    lcd.fill(0, 0, W, crate::panel::H, BG);
    // The Orjux mark, the same fruit/leaf/outline as the firmware's boot screen (static-logo).
    crate::boot::logo_mark(lcd, 64, LOGO_Y);
    lcd.text4_aligned(W / 2, TITLE_Y, Align::Center, TITLE, &UI_15B, SUB, BG);
    for (i, s) in big.iter().enumerate() {
        lcd.text4_aligned(W / 2, 150 + 36 * i as i32, Align::Center, s, &NAME_26, TEXT, BG);
    }
    for (i, s) in small.iter().enumerate() {
        lcd.text4_aligned(W / 2, 274 + 22 * i as i32, Align::Center, s, &UI_15B, TEXT, BG);
    }
    // Orjux 分支标识：读取时黄色，等待连接时橙色。
    lcd.text4_aligned(W / 2, 312, Align::Center, b"FOR ORJUX", &UI_15B, accent, BG);
}

/// The reader just started: waiting for Console.
pub fn waiting(lcd: &mut impl Gfx) {
    page(lcd, WAIT_BIG, WAIT_SMALL, ORANGE);
}

/// The backup screen, the bar empty.
pub fn draw(lcd: &mut impl Gfx) {
    page(lcd, BIG, SMALL, AMBER);
    lcd.fill(BAR_X, BAR_Y, BAR_W, BAR_H, LINE);
}

/// The bar and its line: "Reading 42%", "Checking 80%", then "Read and checked" (green) when the check ends.
pub fn progress(lcd: &mut impl Gfx, phase: Phase, done: u32, total: u32) {
    if total == 0 {
        return;
    }
    let pct = ferrite_core::reader::percent(done, total);
    let w = BAR_W * pct as i32 / 100;
    let end = pct == 100 && phase == Phase::Checking;
    lcd.fill(BAR_X, BAR_Y, w, BAR_H, if end { GREEN } else { BLUE });
    lcd.fill(BAR_X + w, BAR_Y, BAR_W - w, BAR_H, LINE);
    let mut t = crate::text::Buf::<24>::new();
    if end {
        t.push(DONE);
    } else {
        t.push(if phase == Phase::Reading { "读取中 ".as_bytes() } else { "校验中 ".as_bytes() });
        let _ = ufmt::uwrite!(t, "{}%", pct);
    }
    lcd.fill(0, BAR_Y + 14, W, 24, BG);
    lcd.text4_aligned(W / 2, STATUS_Y, Align::Center, t.as_bytes(), &UI_15B, SUB, BG);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fb::FrameBuffer;

    /// BACKUP-9.4: every character on the reader's screens is in its font (none draws as '?').
    #[test]
    fn every_glyph_is_in_its_font() {
        let ui: [&[u8]; 9] = [TITLE, SMALL[0], SMALL[1], WAIT_SMALL[0], WAIT_SMALL[1], DONE, b"Reading 0123456789%", b"Checking", b" "];
        for s in ui {
            for c in std::str::from_utf8(s).unwrap().chars() {
                assert!(UI_15B.glyph(c as u32).is_some_and(|g| g.adv != 0), "UI_15B lacks {c:?}");
            }
        }
        for s in BIG.iter().chain(WAIT_BIG.iter()) {
            for c in std::str::from_utf8(s).unwrap().chars() {
                assert!(NAME_26.glyph(c as u32).is_some_and(|g| g.adv != 0), "NAME_26 lacks {c:?}");
            }
        }
    }

    /// BACKUP-9.4: the bar fills with the read, blue, and turns green with "Read and checked" when the check ends.
    #[test]
    fn bar_follows_the_read_and_the_check() {
        let mut fb = FrameBuffer::new();
        draw(&mut fb);
        let at = |fb: &FrameBuffer, pct: i32| fb.at(BAR_X + BAR_W * pct / 100, BAR_Y + 4);
        assert_eq!(at(&fb, 10), crate::theme::map(LINE));
        progress(&mut fb, Phase::Reading, 1 << 21, 4 << 20);
        assert_eq!(at(&fb, 10), crate::theme::map(BLUE));
        assert_eq!(at(&fb, 60), crate::theme::map(LINE));
        progress(&mut fb, Phase::Checking, 4 << 20, 4 << 20);
        assert_eq!(at(&fb, 60), crate::theme::map(GREEN));
        // The status line has ink; the big text is above the bar, the warnings below.
        assert!((STATUS_Y - 14..STATUS_Y).any(|y| (0..W).any(|x| fb.at(x, y) != crate::theme::map(BG))));
        assert!((140..150).any(|y| (0..W).any(|x| fb.at(x, y) != crate::theme::map(BG))));
        assert!((258..274).any(|y| (0..W).any(|x| fb.at(x, y) != crate::theme::map(BG))));
    }

    /// BACKUP-9.4: the waiting screen has no bar; the check at less than all stays blue with its percentage; a
    /// total of 0 (nothing to read yet) leaves the screen as it is.
    #[test]
    fn waiting_then_checking() {
        let mut fb = FrameBuffer::new();
        waiting(&mut fb);
        assert_eq!(fb.at(BAR_X + 10, BAR_Y + 4), crate::theme::map(BG), "no bar while waiting");
        assert_eq!(fb.at(64 + 56, LOGO_Y + 70), crate::theme::map(crate::gfx::LOGO_ORANGE), "the orange mark");
        draw(&mut fb);
        let before = fb.px.clone();
        progress(&mut fb, Phase::Checking, 5, 0);
        assert!(fb.px == before, "nothing to show yet");
        progress(&mut fb, Phase::Checking, 3, 4);
        assert_eq!(fb.at(BAR_X + BAR_W / 2, BAR_Y + 4), crate::theme::map(BLUE));
        assert_eq!(fb.at(BAR_X + BAR_W - 1, BAR_Y + 4), crate::theme::map(LINE));
    }
}
