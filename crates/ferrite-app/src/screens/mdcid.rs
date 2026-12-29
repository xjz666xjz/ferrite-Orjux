//! MDC ID 直接输入页（Orjux，12-18；群友反馈“一个一个 ± 太麻烦”）。
//!
//! 设置 8 10 5 那行的 OK 打开这一页：四位十六进制，数字一下一位，2 和 3 连按出 A-F（2：2 A B C，3：3 D E F，
//! 跟信道名、呼号的多点输入一个路子）。OK 存下并把新编号交给 Radio 任务，BACK 取消。不足四位按前导 0 补
//! （打 800 就是 0800），一位不打不算。

use super::shared::*;
use super::text::TAP_MS;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::RadioCmd;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// 四位十六进制。
const LEN: usize = 4;

/// 每个键能打的字符：数字先，2 和 3 后面跟着 A-F，连按换下一个。
const KEYS: [&[u8]; 10] = [b"0", b"1", b"2ABC", b"3DEF", b"4", b"5", b"6", b"7", b"8", b"9"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MdcId {
    chars: [u8; LEN],
    n: u8,
    /// 上一次按的键（`d + 1`，0 是没有）和它的时刻：同一个键在 [`TAP_MS`] 内再按，是换字母。
    last: u8,
    at: u32,
}

impl MdcId {
    pub fn new() -> Self {
        MdcId { chars: [0; LEN], n: 0, last: 0, at: 0 }
    }

    fn hex(c: u8) -> u16 {
        match c {
            b'0'..=b'9' => (c - b'0') as u16,
            _ => (c - b'A' + 10) as u16,
        }
    }

    /// 打进去的四位（不足四位按前导 0）；一位没打是 None。
    fn value(self) -> Option<u16> {
        (self.n > 0).then(|| self.chars[..self.n as usize].iter().fold(0u16, |v, &c| v << 4 | Self::hex(c)))
    }

    fn put(self, app: &mut App) {
        app.screen = Screen::MdcId(self);
    }

    /// OK：存下，并把新编号交给 Radio 任务（跟旋钮改一个样）。
    fn submit(self, app: &mut App) {
        let Some(v) = self.value() else {
            return app.show_toast("MDC ID".as_bytes(), "先打 1-4 位".as_bytes(), false);
        };
        app.set.mdc_id = v;
        app.out.push(RadioCmd::Mdc { mode: app.set.mdc_mode, id: v });
        app.back();
        let mut head = Buf::<12>::new();
        let _ = uwrite!(head, "{:04X}", v);
        app.show_toast("MDC ID".as_bytes(), head.as_bytes(), false);
    }
}

impl View for MdcId {
    fn name(self) -> &'static str {
        "MDC ID"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(b"MDC ID");
    }

    /// ◀ 退一位（跟 PIN 页一样）。
    fn own_arrows(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        if e.press != Press::Short {
            return;
        }
        let mut s = self;
        match e.key {
            Key::Digit(d) => {
                let keys = KEYS[d as usize % 10];
                let again = s.last == d + 1 && s.n > 0 && app.now.wrapping_sub(s.at) < TAP_MS && keys.len() > 1;
                if again {
                    let i = keys.iter().position(|&c| c == s.chars[s.n as usize - 1]).map_or(0, |i| (i + 1) % keys.len());
                    s.chars[s.n as usize - 1] = keys[i];
                } else if (s.n as usize) < LEN {
                    s.chars[s.n as usize] = keys[0];
                    s.n += 1;
                }
                (s.last, s.at) = (d + 1, app.now);
            }
            Key::Left => (s.n, s.last) = (s.n.saturating_sub(1), 0),
            Key::Menu => return s.submit(app),
            Key::Exit => return app.back(),
            _ => {}
        }
        s.put(app);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        if app.dirty(R_TOP, Mix::new().h(&self.n).get()) {
            w::field(lcd, 10, 220, 40, 66, 60, b"MDC ID", const { &w::st(&UI_15B, TEXT, BG, Align::Center) });
            w::field(lcd, 10, 220, 70, 88, 84, "四位 16 进制，发射时带着".as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
        }
        if app.dirty(R_ROW, Mix::new().h(&self.chars).h(&self.n).get()) {
            for i in 0..LEN as i32 {
                let bx = 60 + 30 * i;
                let filled = (i as usize) < self.n as usize;
                let ch = self.chars[i as usize];
                ferrite_ui::canvas::banded(lcd, bx, 110, 24, 32, BG, |lcd| {
                    lcd.frame_r(bx, 110, 24, 32, 2, if i as u8 == self.n { BLUE } else { LINE });
                    if filled {
                        lcd.text4_aligned(bx + 12, 132, Align::Center, &[ch], &UI_15B, TEXT, BG);
                    } else {
                        lcd.text4_aligned(bx + 12, 132, Align::Center, b"-", &UI_15B, LINE, BG);
                    }
                });
            }
        }
        // 已经会发出去的编号（不足四位补前导 0），打的时候就看得见。
        let mut line = Buf::<24>::new();
        match self.value() {
            Some(v) => {
                let _ = uwrite!(line, "发出去 {:04X}", v);
            }
            None => line.set("2/3 连按出 A-F".as_bytes()),
        }
        if app.dirty(R_NOTE, Mix::new().h(&line).get()) {
            w::field(lcd, 10, 220, 156, 174, 170, line.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
        }
    }

    fn hints(self, _: &App) -> Hints {
        Hints::new(&[("0-9", "Type"), ("OK", "保存"), ("BACK", "取消")])
    }
}
