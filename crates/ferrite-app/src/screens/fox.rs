//! 寻狐测向（MENU 0 4 9）：当前活动信道的实时信号强度、峰值、近 4 秒条和历史曲线。
//! ▲▼ 切换历史长度 5–60 秒，1 清空曲线与峰值，2 清除峰值，BACK 返回。
//! 页面打开期间保持亮屏并阻止省电休眠。

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::screens::nav::Dest;
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, RadioCmd};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

pub const SPANS: [u8; 5] = [5, 10, 20, 30, 60];
const LABELS: [&[u8]; 5] = [b"5s", b"10s", b"20s", b"30s", b"60s"];
static COLS: [u16; 5] = [col_ms(5) as u16, col_ms(10) as u16, col_ms(20) as u16, col_ms(30) as u16, col_ms(60) as u16];
pub const GW: usize = 224;
const GROUP: usize = 32;
const PAD: i32 = 2;
const MIN_SPAN: i32 = 20;
const WIN_MS: u32 = 4000;
const BAR_PAD: i32 = 1;
const BAR_MIN: i32 = 6;
const BAR_H: i32 = 12;
const AWAKE_MS: u32 = 4000;
const TOP: i32 = 142;
const BASE: i32 = 272; // 底部读数在 276..296，给 300 起的状态提示条留出整行（原 286/292..312 压到提示条上）
const GH: i32 = BASE - TOP;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fox {
    pub span: u8,
}

#[derive(Clone, Debug)]
pub struct FoxState {
    buf: [u8; GW],
    head: u8,
    n: u8,
    acc: u8,
    at: u32,
    pub peak: u8,
    pub cur: u8,
    awake_at: u32,
}

impl Default for FoxState {
    fn default() -> Self {
        FoxState { buf: [0; GW], head: 0, n: 0, acc: 0, at: 0, peak: 0, cur: 0, awake_at: 0 }
    }
}

pub const fn col_ms(span_s: u8) -> u32 {
    span_s as u32 * 1000 / GW as u32
}

impl FoxState {
    pub fn reset(&mut self, now: u32) {
        (self.head, self.n, self.acc, self.at, self.peak) = (0, 0, 0, now, 0);
    }
    fn push(&mut self, v: u8) {
        self.buf[self.head as usize] = v;
        self.head = ((self.head as usize + 1) % GW) as u8;
        self.n = (self.n as usize + 1).min(GW) as u8;
    }
    pub fn sample(&self, age: usize) -> u8 {
        if age >= self.n as usize {
            return 0;
        }
        let i = self.head as usize + GW - 1 - age;
        self.buf[if i >= GW { i - GW } else { i }]
    }
    pub fn feed(&mut self, now: u32, v: u8, col_ms: u32) {
        self.cur = v;
        self.peak = self.peak.max(v);
        self.acc = self.acc.max(v);
        let k = now.wrapping_sub(self.at) / col_ms;
        if k == 0 {
            return;
        }
        let acc = core::mem::take(&mut self.acc);
        self.push(acc);
        for _ in 1..(k as usize).min(GW) {
            self.push(v);
        }
        self.at = if k as usize >= GW { now } else { self.at.wrapping_add(k * col_ms) };
    }
    fn scale_of(&self, cols: usize, pad: i32, min: i32) -> Option<(u8, u8)> {
        let (mut lo, mut hi) = (255u8, self.acc);
        if hi != 0 {
            lo = hi;
        }
        for v in (0..cols.min(self.n as usize)).map(|a| self.sample(a)).filter(|&v| v != 0) {
            (lo, hi) = (lo.min(v), hi.max(v));
        }
        (hi != 0).then(|| scale_around(lo, hi, pad, min))
    }
    pub fn scale(&self) -> Option<(u8, u8)> {
        self.scale_of(GW, PAD, MIN_SPAN)
    }
    pub fn bar_scale(&self, col_ms: u32) -> Option<(u8, u8)> {
        self.scale_of((WIN_MS / col_ms) as usize, BAR_PAD, BAR_MIN)
    }
}

fn scale_around(lo: u8, hi: u8, pad: i32, min: i32) -> (u8, u8) {
    let (mut l, mut h) = (lo as i32 - pad, hi as i32 + pad);
    if h - l < min {
        let mid = (l + h) / 2;
        (l, h) = (mid - min / 2, mid + min - min / 2);
    }
    if l < 1 {
        (l, h) = (1, h + 1 - l);
    }
    if h > 255 {
        (l, h) = (l - (h - 255), 255);
    }
    (l as u8, h as u8)
}

fn on_scale(v: u8, (lo, hi): (u8, u8), len: i32) -> i32 {
    if v == 0 { 0 } else { (v.saturating_sub(lo) as i32 * len / (hi as i32 - lo as i32).max(1)).clamp(1, len) }
}

fn dbm(v: u8) -> Buf<12> {
    let mut b = Buf::<12>::new();
    if v == 0 {
        b.push(b"-");
    } else {
        let _ = uwrite!(b, "{}", v as i16 - 160);
    }
    b
}

fn range(s: Option<(u8, u8)>) -> Buf<24> {
    let mut b = Buf::<24>::new();
    if let Some((lo, hi)) = s {
        b.push(dbm(lo).as_bytes());
        b.push(b" ~ ");
        b.push(dbm(hi).as_bytes());
    }
    b
}

fn level(live: &LiveAll, active: u8) -> u8 {
    let s = &live.slots[active as usize % 4];
    if s.rssi_raw <= -120 && !s.carrier {
        0
    } else {
        (s.rssi_raw + 160).clamp(1, 255) as u8
    }
}

pub fn open(app: &mut App) -> Screen {
    let now = app.now;
    app.fox.reset(now);
    app.fox.cur = 0;
    Screen::Fox(Fox { span: 1 })
}

impl Fox {
    fn i(self) -> usize {
        (self.span as usize).min(SPANS.len() - 1)
    }
    fn col_ms(self) -> u32 {
        COLS[self.i()] as u32
    }
}

impl View for Fox {
    fn name(self) -> &'static str {
        "Fox hunt"
    }
    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set("寻狐测向".as_bytes());
    }
    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        let now = app.now;
        if !matches!(e.press, Press::Short | Press::Repeat) {
            return;
        }
        match e.key {
            Key::Up | Key::Down => {
                let span = if e.key == Key::Up { (self.span + 1).min(SPANS.len() as u8 - 1) } else { self.span.saturating_sub(1) };
                if span != self.span {
                    let pk = app.fox.peak;
                    app.fox.reset(now);
                    app.fox.peak = pk;
                }
                app.screen = Screen::Fox(Fox { span });
            }
            Key::Digit(1) => app.fox.reset(now),
            Key::Digit(2) => app.fox.peak = 0,
            Key::Exit => app.back(),
            _ => {}
        }
    }
    fn tick(self, app: &mut App, live: &LiveAll) {
        let (now, v) = (app.now, level(live, app.active));
        app.fox.feed(now, v, self.col_ms());
        app.seen = now;
        if now.wrapping_sub(app.fox.awake_at) >= AWAKE_MS {
            app.fox.awake_at = now;
            app.out.push(RadioCmd::Activity);
        }
    }
    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.page(lcd, false);
        let a = app.active;
        let f = app.slot(a).freq();
        let open = cx.live.slots[a as usize].squelch_open;
        let (v, pk) = (app.fox.cur, app.fox.peak);
        if app.dirty(1, Mix::new().h(&a).h(&f).h(&pk).get()) {
            let mut h = Buf::<32>::new();
            let _ = uwrite!(h, "信道 {} ", a + 1);
            h.push(w::freq3(f).as_bytes());
            w::field(lcd, 8, 140, 26, 46, 42, h.as_bytes(), &w::st(&UI_12B, TEXT, BG, Align::Left));
            let mut p = Buf::<16>::new();
            p.push("峰值 ".as_bytes());
            p.push(dbm(pk).as_bytes());
            w::field(lcd, 140, 92, 26, 46, 42, p.as_bytes(), &w::st(&UI_12B, AMBER, BG, Align::Right));
            lcd.fill(8, 47, 224, 1, LINE);
        }
        if app.dirty(2, Mix::new().h(&v).h(&open).get()) {
            let num = if v == 0 { Buf::<12>::from(&b"---"[..]) } else { dbm(v) };
            let nw = text4_width(num.as_bytes(), &DIG_46);
            let x = (W - nw - text4_width(b" dBm", &UI_12B)) / 2 + nw;
            let base = 58 + (46 + w::digit_h(&DIG_46)) / 2;
            let st = if open { w::st(&DIG_46, GREEN, BG, Align::Right) } else { w::st(&DIG_46, TEXT, BG, Align::Right) };
            w::field(lcd, 8, x - 8, 58, 106, base, num.as_bytes(), &st);
            w::field(lcd, x, W - x - 8, 58, 106, base, b" dBm", &w::st(&UI_12B, SUB, BG, Align::Left));
        }
        let fill = app.fox.bar_scale(self.col_ms()).map_or(0, |s| on_scale(v, s, 100));
        if app.dirty(3, fill as u32) {
            w::progress(lcd, 8, 114, W - 16, BAR_H, fill as u8, BLUE);
        }
        let sc = app.fox.scale();
        for g in 0..GW / GROUP {
            if lcd.input_pending() {
                return;
            }
            let part: [u8; GROUP] = core::array::from_fn(|k| app.fox.sample(GW - 1 - g * GROUP - k));
            if !app.dirty(4 + g, Mix::new().h(&part).h(&sc).get()) {
                continue;
            }
            let gx = 8 + (g * GROUP) as i32;
            for (k, &cv) in part.iter().enumerate() {
                let h = sc.map_or(0, |sc| on_scale(cv, sc, GH));
                lcd.fill(gx + k as i32, TOP, 1, GH - h, BG);
                lcd.fill(gx + k as i32, BASE - h, 1, h, BLUE);
            }
            lcd.fill(gx, BASE, GROUP as i32, 1, LINE);
        }
        let mut t = range(sc);
        if sc.is_none() {
            t.push("等待读数".as_bytes());
        } else {
            t.push(b" dBm");
        }
        let s = LABELS[self.i()];
        let sw = 44;
        if app.dirty(4 + GW / GROUP, Mix::new().h(&t).h(&self.span).get()) {
            w::field(lcd, 8, W - 16 - sw, 276, 296, 291, t.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Left));
            w::field(lcd, W - 8 - sw, sw, 276, 296, 291, s, &w::st(&UI_12B, TEXT, BG, Align::Right));
        }
    }
    fn hints(self, _: &App) -> Hints {
        Hints::new(&[("上下", "时长"), ("1", "清空"), ("2", "清峰值")])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feed_and_sample() {
        let mut s = FoxState::default();
        s.reset(1000);
        s.feed(1040, 50, 100);
        s.feed(1080, 55, 100);
        assert_eq!(s.n, 0);
        s.feed(1100, 52, 100);
        assert_eq!((s.n, s.sample(0)), (1, 55));
        s.feed(1400, 70, 100);
        assert_eq!((s.n, s.sample(0), s.sample(2), s.sample(3)), (4, 70, 70, 55));
        assert_eq!((s.peak, s.cur), (70, 70));
        s.feed(1400 + 100_000, 40, 100);
        assert_eq!(s.n as usize, GW);
        assert_eq!(s.sample(GW), 0);
    }
}
