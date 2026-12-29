//! DTMF PTT-ID 码直接输入页（Orjux）：0-9、*、# 直接打，长按 1-4 出 A-D，最多 16 位；
//! OK 保存并把新的 ID 码交给 Radio 任务，BACK 删一位，空的时候退出。

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::Dtmf;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DtmfIdPad {
    pub digits: Dtmf,
}

impl DtmfIdPad {
    pub fn new(digits: Dtmf) -> Self {
        DtmfIdPad { digits }
    }

    fn submit(self, app: &mut App) {
        app.set.dtmf_id = self.digits;
        app.send_tx_tones();
        app.back();
        let mut b = Buf::<16>::new();
        if self.digits.len == 0 {
            b.set(b"---");
        } else {
            self.digits.text(&mut b);
        }
        app.show_toast(b"DTMF ID", b.as_bytes(), false);
    }
}

impl View for DtmfIdPad {
    fn name(self) -> &'static str {
        "DTMF ID"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(b"DTMF ID");
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        let mut s = self;
        match (e.key, e.press) {
            (Key::Digit(d), Press::Short) => {
                s.digits.push(d);
            }
            (Key::Digit(d @ 1..=4), Press::Long) => {
                s.digits.push(9 + d);
            }
            (Key::Star, Press::Short) => {
                s.digits.push(14);
            }
            (Key::Hash, Press::Short) => {
                s.digits.push(15);
            }
            (Key::Menu, Press::Short) => return s.submit(app),
            (Key::Exit, Press::Short) if s.digits.len > 0 => s.digits.pop(),
            (Key::Exit, Press::Short) => return app.back(),
            _ => return,
        }
        app.screen = Screen::DtmfId(s);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        let mut t = Buf::<16>::new();
        self.digits.text(&mut t);
        if app.dirty(R_TOP, Mix::new().h(&self.digits.len).get()) {
            let mut cnt = Buf::<8>::new();
            let _ = uwrite!(cnt, "{}/16", self.digits.len);
            w::field(lcd, 10, 220, 40, 66, 60, b"DTMF ID", const { &w::st(&UI_15B, TEXT, BG, Align::Center) });
            w::field(lcd, 10, 220, 70, 88, 84, cnt.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
        }
        if app.dirty(R_ROW, Mix::new().h(&t).get()) {
            ferrite_ui::canvas::banded(lcd, 8, 102, 224, 58, BG, |lcd| {
                lcd.frame_r(8, 102, 224, 58, 3, if t.is_empty() { LINE } else { BLUE });
                let s: &[u8] = if t.is_empty() { b"---" } else { t.as_bytes() };
                let (f, c) = if t.is_empty() { (&UI_12, DIM) } else { (&UI_15B, TEXT) };
                w::field(lcd, 12, 216, 112, 152, 138, s, &w::st(f, c, BG, Align::Center));
            });
        }
    }

    fn hints(self, _: &App) -> Hints {
        Hints::new(&[("0-9", "输入"), ("OK", "保存"), ("BACK", "删")])
    }
}