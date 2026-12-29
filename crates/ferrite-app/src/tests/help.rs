//! Help inside About (MENU 0 9 8; chapter 36, HELP-1 to HELP-5): the pages ◀▶ reach, the manual's QR code, and the
//! key card's rows fitting one line each.

use super::T;
use crate::screens::help::{digit_rows, side_rows, Help, ACTION_W, ACTION_X, HOLD_KEYS, HOME_KEYS, LEDS, MENU_NOS};
use crate::screens::info::{Info, Page};
use crate::screens::nav::Dest;
use crate::screens::shortcut::SHORTCUTS;
use crate::Screen;
use ferrite_core::keys::Key;
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::gfx::{text4_width, BG, TEXT};
use ferrite_ui::theme::map;
use ferrite_ui::qr::{MANUAL_QR, MANUAL_URL, QR_SIZE};
use ferrite_ui::widgets::{hint_width, key_label};

fn page(t: &T) -> Page {
    match t.app.screen() {
        Screen::Info(Info { page }) => page,
        s => panic!("not on About: {s:?}"),
    }
}

/// HELP-1, SELF-9: ▶ from About goes through System and the Help pages to the self-test and round to About; ◀ goes back.
#[test]
fn about_pages_go_round() {
    let mut t = T::new();
    t.open(Dest::About);
    let order = [
        Page::System,
        Page::Help(Help::Manual),
        Page::Help(Help::HomeKeys),
        Page::Help(Help::SideKeys),
        Page::Help(Help::Digits),
        Page::Help(Help::MenuNos),
        Page::Help(Help::Leds),
        Page::Checks,
        Page::About,
    ];
    for p in order {
        // the hint bar names the page ▶ goes to (its status bar name or its title)
        let h = t.app.screen().hints(&t.app);
        let (key, label) = h.as_slice()[0];
        t.tap(Key::Right);
        assert_eq!(page(&t), p);
        let name = t.app.screen().name();
        // the help pages' hint names #'s next page instead (HOME-10)
        assert!(key == "#" || label == name || label == crate::screens::short_title(name), "{p:?}: the hint said {label:?}, the page is {name:?}");
    }
    t.tap(Key::Left);
    assert_eq!(page(&t), Page::Checks, "◀ goes back");
    t.tap(Key::Exit);
    assert!(!matches!(t.app.screen(), Screen::Info(_)), "BACK leaves");
}

/// HELP-1: every page draws, and its hint bar (naming the next page) fits.
#[test]
fn help_pages_draw_and_hints_fit() {
    let mut t = T::new();
    let mut fb = FrameBuffer::new();
    t.open(Dest::About);
    for _ in 0..9 {
        t.tap(Key::Right);
        t.render(&mut fb);
        let lit = (21..300).flat_map(|y| (0..240).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x, y) != ferrite_ui::gfx::BG).count();
        assert!(lit > 1000, "{:?} drew its content", page(&t));
        let name = t.app.screen().name();
        assert!(crate::screens::short_title(name).len() <= 8, "{name}: status bar name over 8 characters (SBAR-5)");
        let h = t.app.screen().hints(&t.app);
        assert!(hint_width(&mut fb, h.as_slice()) <= 224, "{:?}: hint bar overflows", page(&t));
    }
}

/// HELP-2: the QR code is drawn in the theme's text colour on its background with its quiet zone, and the address shows as
/// text; the matrix is the generated one (finder patterns in three corners).
#[test]
fn manual_qr_is_scannable() {
    let n = QR_SIZE as usize;
    let dark = |x: usize, y: usize| MANUAL_QR[y] >> (n - 1 - x) & 1 != 0;
    for (cx, cy) in [(0, 0), (n - 7, 0), (0, n - 7)] {
        for i in 0..7 {
            assert!(dark(cx + i, cy) && dark(cx + i, cy + 6) && dark(cx, cy + i) && dark(cx + 6, cy + i), "finder at {cx},{cy}");
        }
        assert!(dark(cx + 3, cy + 3), "finder centre");
        assert!(!dark(cx + 1, cy + 1), "finder ring");
    }
    assert!(MANUAL_URL.starts_with("https://"));
    // 地址两行画（github.com 后面断开），每行都要放得下 224 px
    let split = MANUAL_URL.find("github.com/").map_or(MANUAL_URL.len(), |i| i + 11);
    let (l1, l2) = MANUAL_URL.split_at(split);
    assert!(text4_width(l1.as_bytes(), &UI_12) <= 224 && text4_width(l2.as_bytes(), &UI_12) <= 224, "the address fits two lines under the code");
    for theme in 0..3 {
        let mut t = T::new();
        t.app.settings_mut().theme = theme;
        let mut fb = FrameBuffer::new();
        t.open(Dest::About);
        t.tap(Key::Right); // System (SELF-9)
        t.tap(Key::Right);
        t.render(&mut fb);
        let side = (QR_SIZE + 8) * 5;
        let (x0, y0) = ((240 - side) / 2, 30);
        for i in 0..side {
            for (x, y) in [(x0 + i, y0), (x0 + i, y0 + side - 1), (x0, y0 + i), (x0 + side - 1, y0 + i)] {
                assert_eq!(fb.at(x, y), map(BG), "quiet zone is the background at {x},{y} (theme {theme})");
            }
        }
        // The top-left finder's corner module, 4 modules in from the quiet zone's edge.
        assert_eq!(fb.at(x0 + 20 + 2, y0 + 20 + 2), map(TEXT), "dark module in the text colour (theme {theme})");
        assert_ne!(map(TEXT), map(BG));
    }
}

/// HELP-3, HELP-5, HELP-6: every key card and LED row fits its columns on one line at 240 px (texts shortened, never wrapped).
#[test]
fn key_rows_fit_one_line() {
    let mut fb = FrameBuffer::new();
    let t = T::new();
    let (side, n) = side_rows(&t.app);
    for (key, action) in HOME_KEYS.iter().chain(side[..n].iter()).chain(MENU_NOS.iter()).chain(LEDS.iter()) {
        if key.is_empty() {
            assert!(text4_width(action.as_bytes(), &UI_12B) <= 224, "heading {action}");
            continue;
        }
        assert!(key_label(&mut fb, 0, 0, key, "", 0, false) <= ACTION_X - 8 - 4, "key {key:?} reaches the action column");
        assert!(text4_width(action.as_bytes(), &UI_12) <= ACTION_W, "{key:?}: {action} is too long");
    }
}

/// HELP-1, HELP-4: the Holds page lists the hold digits from the shortcut list's own table (MENU 0 9 1 3, KEY-21),
/// then hold * and hold #, one row each; its name fits the status bar unshortened.
#[test]
fn help_digits_are_the_shortcut_table() {
    let mut t = T::new();
    let mut fb = FrameBuffer::new();
    t.open(Dest::About);
    for _ in 0..5 {
        t.tap(Key::Right); // System (SELF-9), then the Help pages
    }
    assert_eq!(page(&t), Page::Help(Help::Digits));
    t.render(&mut fb);
    for s in SHORTCUTS {
        assert!(text4_width(s.as_bytes(), &UI_12) <= ACTION_W, "{s} fits");
    }
    assert_eq!(SHORTCUTS.len(), 10);
    assert_eq!(HOLD_KEYS.map(|r| r.0), ["ABC", "V/M", "MENU", "BACK", "*", "#"], "the key holds (decision 376)");
    for (_, a) in HOLD_KEYS {
        assert!(text4_width(a.as_bytes(), &UI_12) <= ACTION_W, "{a} fits");
    }
    assert_eq!(crate::screens::short_title("Holds"), "Holds");
}


/// HOME-10 (decision 376): # on home opens the quick help on the holds; # goes on through the help pages and
/// round (holds, home keys, side keys, menu numbers, the LEDs, the manual), the hint bar naming the next; BACK goes home.
/// While a watched slot receives, # still pauses watch (WATCH-6). HOME-10.1: home's hint bar starts with Hold ABC
/// Edit (the SLOT key, as marked).
#[test]
fn hash_is_the_quick_help() {
    let mut t = T::new();
    assert_eq!(t.app.screen().hints(&t.app).as_slice()[0], ("Hold ABC", "Edit"));
    t.tap(Key::Hash);
    assert_eq!(page(&t), Page::Help(Help::Digits), "the holds first");
    for p in [Help::HomeKeys, Help::SideKeys, Help::MenuNos, Help::Leds, Help::Manual, Help::Digits] {
        let h = t.app.screen().hints(&t.app);
        assert_eq!(h.as_slice()[0].0, "#");
        t.tap(Key::Hash);
        assert_eq!(page(&t), Page::Help(p));
    }
    t.tap(Key::Exit);
    assert_eq!(t.app.screen(), crate::Screen::Home, "BACK: home");
}

/// beta9: 提示条画的时候过实时表；数据层仍是原文（测试与英文界面不受影响）。
#[test]
fn toast_texts_are_chinese_on_screen() {
    use ferrite_ui::zhlive;
    assert_eq!(zhlive::map(b"Watch off"), "停止守听".as_bytes());
    assert_eq!(zhlive::map(b"HF needs the relay"), "需要中继转发".as_bytes());
    assert_eq!(zhlive::map(b"VE3KPW-9"), b"VE3KPW-9", "用户数据原样");
}

/// beta9: 帮助页的长按列表读映射表，不是出厂那十条的死文本。
#[test]
fn help_digits_follow_the_keymap() {
    let mut t = T::new();
    assert_eq!(crate::screens::shortcut::name(&t.app, 0), SHORTCUTS[0], "默认");
    t.app.keymap_set(0, 1); // 长按 1 -> 频谱
    assert_eq!(crate::screens::shortcut::name(&t.app, 0), "频谱", "跟着映射走");
}

/// 帮助页的十行是丝印顺序 1..9,0，但动作必须按真实键值查：
/// 长按 1 是 `d=1`（频谱），长按 0 才是 `d=0`（主页信道）。此前把行下标直接当 `d`，整张表错一位。
#[test]
fn help_digits_use_the_key_value_not_the_row() {
    let t = T::new();
    let rows = digit_rows(&t.app);
    assert_eq!(rows[0], ("1", "频谱"));
    assert_eq!(rows[1], ("2", "发射功率"));
    assert_eq!(rows[2], ("3", "静噪"));
    assert_eq!(rows[9], ("0", "主页信道"));
}

/// 侧键页读的是当前 `keymap`：S1 改成 PTT 后不再显示“短按监听/长按监听”，改别的功能也立即换名。
#[test]
fn side_help_reads_the_current_keymap() {
    let mut t = T::new();
    let (rows, n) = side_rows(&t.app);
    assert_eq!(rows[1], ("短按", "监听开或关"));
    assert!(n >= 12);

    t.app.keymap_set(10, 17); // S1 short -> PTT
    t.app.keymap_set(12, 17); // S1 long -> PTT
    let (rows, _n) = side_rows(&t.app);
    assert_eq!(rows[1], ("按住", "发射（PTT）"), "S1 PTT merges the short/long rows");
    assert!(!rows[..3].iter().any(|(k, _)| *k == "长按"), "no stale long-press row under PTT");

    t.app.keymap_set(10, 1); // S1 short -> spectrum
    t.app.keymap_set(12, 0);
    let (rows, _) = side_rows(&t.app);
    assert_eq!(rows[1], ("短按", "频谱"));
    assert_eq!(rows[2], ("长按", "按住时监听"), "the untouched long press keeps its default");
}

/// beta10: 设置页第 1 行写的是长按 1（下标 1），第 10 行是长按 0（下标 0）——
/// 和运行时 `Key::Digit(d)` 查 `keymap[d]` 是同一套下标。此前行号直接当下标，错开一位，
/// 改「长按 1」写进 `keymap[0]`，长按 1 读 `keymap[1]`，看起来就是「改了还是默认」。
#[test]
fn keymap_row_matches_the_digit() {
    use crate::screens::keymap::Keymap;
    assert_eq!(Keymap::slot(0), 1, "第 1 行是长按 1");
    assert_eq!(Keymap::slot(8), 9, "第 9 行是长按 9");
    assert_eq!(Keymap::slot(9), 0, "第 10 行是长按 0");
    assert_eq!(Keymap::slot(10), 10, "S1 短按");
    assert_eq!(Keymap::slot(13), 13, "S2 长按");
}
