//! FT8 (FT8-min): one listening page, one settings page, and the worked-before records page.
//!
//! The engine is the upstream `ft8-min` wide-only implementation: no waterfall, no map and no extra QSO
//! sub-page. The screen keeps a compact header (frequency, band, state and the 15-second slot bar), a dense
//! message list, and long OK opens the five settings. Every PTT starts or stops CQ, as on the radio.

use super::lists::{mhz_text, Cursor};
use super::shared::*;
use super::text::TextFor;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::ft8::{self, Heard, Item, Ft8Live};
use crate::keys::{KeyEvent, Press};
use crate::settings::Text;
use crate::{App, Screen};
use ferrite_core::ft8qso::{TX_DELTA_MAX_HZ, TX_DELTA_MIN_HZ};
use ferrite_core::keys::Key;
use ferrite_core::msg::{Ft8Mode, LiveAll, RadioCmd};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The list and the screen's own scrolling both use this, so the two can never drift apart.
const ROWS: u16 = ft8::LIST_ROWS;
const ROW_H: i32 = 18;
const LIST_Y: i32 = 100;
const OPT_ROWS: usize = 5;
const OPT_H: i32 = 38;
const OPT_Y: i32 = 64;

const POWER_NAMES: [&str; 3] = ["低", "中", "高"];
const BG_TX: u16 = rgb565(0x3B, 0x30, 0x10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ft8 {
    pub(crate) band: u8,
    pub(crate) mode: Ft8Mode,
    pub(crate) lsb: bool,
    pub(crate) win: u8,
    /// The engine's slot tick uses these three; the screen only carries them.
    pub(crate) seq: u8,
    pub(crate) slot: u32,
    pub(crate) primed: bool,
    pub(crate) cur: Cursor,
    pub(crate) tx: bool,
    /// 0 listening, 1 settings.
    pub(crate) opt: u8,
}

impl Ft8 {
    pub const fn new() -> Self {
        Self {
            band: ft8::BAND_DEFAULT,
            mode: Ft8Mode::Wide,
            lsb: false,
            win: ft8::WIDE_DEFAULT,
            seq: 1,
            slot: 0,
            primed: false,
            cur: Cursor { sel: 0, top: 0 },
            tx: false,
            opt: 0,
        }
    }
}

fn ssb_missing() -> bool {
    // 只看 4 字节 magic：spirestore 里存的是 `ssb::STORE_MAGIC` 打头的头，没有它就一定调不出 SSB。
    let mut m = [0u8; 4];
    !(ferrite_core::part::read_raw(ferrite_core::layout::SSB_PATCH.start, &mut m) && m == ferrite_core::ssb::STORE_MAGIC)
}

pub fn open(app: &mut App) -> Screen {
    // PWR-24.4 + FT8: Low Power Mode keeps the radios quiet, and FT8's mode never starts there (`activity.rs`
    // skips it), so the page would sit on a dead receiver with no word why. Refuse it the way the scans are.
    if app.low_power() {
        app.lpm_refuse();
        return app.screen;
    }
    if app.radio.keyed.is_some() || app.radio.mode == super::activity::Mode::Xb {
        app.show_toast(b"FT8", if app.radio.keyed.is_some() { "发射中".as_bytes() } else { "先停中继".as_bytes() }, false);
        return app.screen;
    }
    stop_scans(app);
    // 0.9.14-beta14：18 MHz 以下要靠 SPI 里的 SSB 补丁，没装就是一台死接收机（一直显示「守听」）。开页时说明一次。
    if ssb_missing() {
        app.show_toast(b"FT8", "缺补丁".as_bytes(), false);
    }
    Screen::Ft8(Ft8::new())
}

fn stop_scans(app: &mut App) {
    for s in 0..crate::SLOTS as u8 {
        if app.scan_mask & 1 << s != 0 {
            app.out.push(RadioCmd::Scan { slot: s, on: false });
            app.scan_mask &= !(1 << s);
        }
    }
}

pub(crate) fn send_rx(app: &mut App) {
    if app.radio.mode != super::activity::Mode::Ft8 {
        return;
    }
    let Some(s) = ft8::view(app) else { return };
    let (freq, _) = ft8::band_for(s.mode, s.band);
    app.out.push(RadioCmd::Ft8Rx { freq, lsb: s.lsb });
    app.radio.lease_at = app.now;
}

fn put(app: &mut App, s: Ft8) {
    app.screen = Screen::Ft8(s);
}

fn toast(app: &mut App, body: &str) {
    let head = ft8::view(app).map_or(b"FT8".as_slice(), |s| s.mode.name().as_bytes());
    app.show_toast(head, body.as_bytes(), true);
}

/// Any PTT starts/stops CQ on this page. The engine handles the preconditions and the existing QSO state.
pub(crate) fn on_ptt(s: Ft8, app: &mut App, _ptt: u8, down: bool, data: &dyn crate::data::Data) {
    if !down || s.opt != 0 || app.qmenu.is_some() || app.remote_tx_refused() {
        return;
    }
    ft8::on_ptt_a(s, app, data);
}

fn stop_tx(app: &mut App, data: &dyn crate::data::Data) {
    if let Some(live) = data.ft8() {
        live.cancel_all();
    }
    app.out.push(RadioCmd::Ft8Tx { elapsed_ms: 0, audio_hz: 0, power: 0 });
    if let Some(s) = ft8::view(app) {
        put(app, Ft8 { tx: false, ..s });
    }
    ft8::bump_seq(app, data);
}

fn on_key(s: Ft8, app: &mut App, e: KeyEvent, st: &impl ChannelStore) {
    if s.opt != 0 {
        on_opt_key(s, app, e, st);
        return;
    }
    let data = st.data();
    if e.press == Press::Repeat {
        match e.key {
            Key::Up => {
                let n = data.ft8().map_or(0, |l| l.len());
                if n > 0 {
                    put(app, Ft8 { cur: s.cur.step(-1, n, ROWS, &|_| true), ..s });
                }
            }
            Key::Down => {
                let n = data.ft8().map_or(0, |l| l.len());
                if n > 0 {
                    put(app, Ft8 { cur: s.cur.step(1, n, ROWS, &|_| true), ..s });
                }
            }
            Key::Left | Key::Right => band_step(app, s, if e.key == Key::Left { -1 } else { 1 }, data),
            _ => {}
        }
        return;
    }
    let long = e.press == Press::Long;
    match e.key {
        Key::Up => {
            let n = data.ft8().map_or(0, |l| l.len());
            if n > 0 {
                put(app, Ft8 { cur: s.cur.step(-1, n, ROWS, &|_| true), ..s });
            }
        }
        Key::Down => {
            let n = data.ft8().map_or(0, |l| l.len());
            if n > 0 {
                put(app, Ft8 { cur: s.cur.step(1, n, ROWS, &|_| true), ..s });
            }
        }
        Key::Left | Key::Right => band_step(app, s, if e.key == Key::Left { -1 } else { 1 }, data),
        // Hold 0 switches FT8 / FT4; long # is the radio-wide keypad lock (KEY-13), so it cannot be used here.
        Key::Digit(0) if long => toggle_mode_key(app, data),
        Key::Digit(0) => {
            if let Some(live) = data.ft8() {
                live.clear();
                if !s.tx {
                    live.cancel_all();
                }
            }
            put(app, Ft8 { cur: Cursor::default(), ..s });
            ft8::bump_seq(app, data);
            ft8::retitle(app, data);
        }
        Key::Digit(d) if (1..=ROWS as u8).contains(&d) => {
            let n = data.ft8().map_or(0, |l| l.len());
            if n > 0 {
                let sel = (s.cur.top + u16::from(d - 1)).min(n - 1);
                let cur = Cursor { sel, top: s.cur.top }.shown(n, ROWS, &|_| true);
                put(app, Ft8 { cur, ..s });
            }
        }
        Key::Menu if e.press == Press::Short => {
            if !s.tx {
                ft8::on_click_row(s, app, data);
            }
        }
        Key::Star if !long => {
            let n = ft8::windows().len() as u8;
            put(app, Ft8 { win: (s.win + 1) % n, ..s });
            ft8::bump_seq(app, data);
        }
        Key::Star if long => {
            put(app, Ft8 { lsb: !s.lsb, ..s });
            ft8::bump_seq(app, data);
            send_rx(app);
        }
        Key::Hash => {
            // A short # clears the selection, not the list: the list is the band's live log.
            put(app, Ft8 { cur: Cursor::default(), ..s });
        }
        Key::Exit => {
            if s.tx || data.ft8().is_some_and(|l| l.has_pending_or_target()) {
                stop_tx(app, data);
                toast(app, "已停止");
            } else {
                app.back();
            }
        }
        _ => {}
    }
}

fn toggle_mode_key(app: &mut App, data: &dyn crate::data::Data) {
    ft8::toggle_mode(app, data);
    // The list was cleared, so put the cursor back on row 0 as well.
    if let Some(cur) = ft8::view(app) {
        put(app, Ft8 { cur: Cursor::default(), ..cur });
    }
}

fn band_step(app: &mut App, s: Ft8, d: i32, data: &dyn crate::data::Data) {
    let band = (s.band as i32 + d).rem_euclid(ft8::BANDS.len() as i32) as u8;
    put(app, Ft8 { band, lsb: false, win: ft8::WIDE_DEFAULT, tx: false, ..s });
    ft8::bump_seq(app, data);
    ft8::retitle(app, data);
    send_rx(app);
}

fn on_knob(s: Ft8, app: &mut App, d: i32, st: &impl ChannelStore) {
    let data = st.data();
    if s.opt != 0 {
        put(app, Ft8 { cur: s.cur.step(d, OPT_ROWS as u16, OPT_ROWS as u16, &|_| true), ..s });
        return;
    }
    let n = data.ft8().map_or(0, |l| l.len());
    if n > 0 {
        put(app, Ft8 { cur: s.cur.step(d, n, ROWS, &|_| true), ..s });
    }
}

fn on_opt_key(s: Ft8, app: &mut App, e: KeyEvent, st: &impl ChannelStore) {
    let data = st.data();
    let sel = s.cur.sel.min(OPT_ROWS as u16 - 1);
    if e.press == Press::Repeat {
        match e.key {
            Key::Up => put(app, Ft8 { cur: Cursor { sel: if sel == 0 { OPT_ROWS as u16 - 1 } else { sel - 1 }, top: 0 }, ..s }),
            Key::Down => put(app, Ft8 { cur: Cursor { sel: (sel + 1) % OPT_ROWS as u16, top: 0 }, ..s }),
            _ => {}
        }
        return;
    }
    let long = e.press == Press::Long;
    match e.key {
        Key::Up => put(app, Ft8 { cur: Cursor { sel: if sel == 0 { OPT_ROWS as u16 - 1 } else { sel - 1 }, top: 0 }, ..s }),
        Key::Down => put(app, Ft8 { cur: Cursor { sel: (sel + 1) % OPT_ROWS as u16, top: 0 }, ..s }),
        Key::Left | Key::Right if !long => {
            let d = if e.key == Key::Right { 1 } else { -1 };
            opt_step(s, app, d);
        }
        Key::Digit(d) if (1..=OPT_ROWS as u8).contains(&d) => {
            put(app, Ft8 { cur: Cursor { sel: u16::from(d - 1), top: 0 }, ..s });
        }
        Key::Menu if e.press == Press::Short => opt_edit(s, app, st),
        Key::Menu if e.press == Press::Long && sel == 0 => {
            let grid = ft8::current_grid4(app, data);
            match grid {
                Some(g) => {
                    let mut t = crate::settings::Text::EMPTY;
                    for &b in &g {
                        t.push(b);
                    }
                    app.set.ft8_grid = t;
                    toast(app, "已固定为当前坐标");
                }
                None => toast(app, "无 GPS 定位"),
            }
        }
        Key::Star if long => reset_row(s, app),
        Key::Hash => reset_row(s, app),
        Key::Exit => put(app, Ft8 { opt: 0, cur: Cursor::default(), ..s }),
        _ => {}
    }
    let _ = data;
}

fn opt_edit(s: Ft8, app: &mut App, st: &impl ChannelStore) {
    match s.cur.sel.min(OPT_ROWS as u16 - 1) {
        0 => open_grid(app),
        1 => opt_step(s, app, 1),
        2 => {
            app.set.ft8_hold_tx = !app.set.ft8_hold_tx;
            toast(app, if app.set.ft8_hold_tx { "跟随音 开" } else { "跟随音 关" });
        }
        3 => opt_step(s, app, 1),
        _ => {
            let next = super::opts::Of::Ft8.screen();
            app.open_screen(next);
        }
    }
    let _ = st;
}

fn opt_step(s: Ft8, app: &mut App, d: i32) {
    match s.cur.sel.min(OPT_ROWS as u16 - 1) {
        0 => open_grid(app),
        1 => {
            let v = (i32::from(app.set.ft8_tx_hz) + d * 50)
                .clamp(i32::from(TX_DELTA_MIN_HZ), i32::from(TX_DELTA_MAX_HZ));
            app.set.ft8_tx_hz = v as u16;
        }
        2 => app.set.ft8_hold_tx = !app.set.ft8_hold_tx,
        3 => {
            let p = (i32::from(app.set.ft8_power.min(2)) + d).rem_euclid(3);
            app.set.ft8_power = p as u8;
        }
        _ => {
            let next = super::opts::Of::Ft8.screen();
            app.open_screen(next);
        }
    }
}

fn reset_row(s: Ft8, app: &mut App) {
    match s.cur.sel.min(OPT_ROWS as u16 - 1) {
        0 => {
            app.set.ft8_grid = Text::EMPTY;
            toast(app, "格网 自动");
        }
        1 => {
            app.set.ft8_tx_hz = 1500;
            toast(app, "发音频 1500 Hz");
        }
        2 => {
            app.set.ft8_hold_tx = false;
            toast(app, "跟随音 关");
        }
        3 => {
            app.set.ft8_power = 0;
            toast(app, "功率 低");
        }
        _ => {}
    }
}

fn open_grid(app: &mut App) {
    app.text = Buf::from(app.set.ft8_grid.as_bytes());
    app.open_screen(Screen::Text(super::text::Text::new(TextFor::GridFt8)));
}

struct Head {
    state: &'static str,
    fg: u16,
    call: [u8; 12],
    call_len: u8,
    grid: [u8; 4],
}

fn head(live: Option<&Ft8Live>, tx: bool) -> Head {
    let mut h = Head { state: "守听", fg: SUB, call: [0; 12], call_len: 0, grid: [0; 4] };
    if tx {
        h.state = "发射中";
        h.fg = RED;
    }
    if let Some(q) = live.and_then(|l| l.qso_info()) {
        h.state = if q.logged { "完成" } else { "通联" };
        h.fg = if q.logged { GREEN } else { AMBER };
        let call = q.call.as_bytes();
        let n = call.len().min(11);
        h.call[..n].copy_from_slice(&call[..n]);
        h.call_len = n as u8;
        h.grid = q.grid;
        return h;
    }
    if live.map(|l| l.cq_left()).unwrap_or(0) > 0 {
        h.state = "CQ";
        h.fg = GREEN;
    }
    h
}

fn draw(s: Ft8, app: &mut App, lcd: &mut impl Panel, live_all: &LiveAll, data: &dyn crate::data::Data) {
    let live = data.ft8();
    let page_changed = app.page(lcd, s.opt);
    let n = live.map(|l| l.len()).unwrap_or(0);
    let ver = live.map(|l| l.version()).unwrap_or(0);
    let patch = ft8::patch_pct(live_all);
    let tx_on = ft8::tx_live(live_all) || s.tx;
    let clock = app.sat_now().is_some();
    let (freq, name) = ft8::band_for(s.mode, s.band);

    if s.opt == 0 {
        if page_changed {
            lcd.fill(0, w::SBAR_H, 240, w::HINT_Y - w::SBAR_H, BG);
        }
        let h = head(live, tx_on);
        if app.dirty(
            R_TOP,
            Mix::new()
                .h(&s.band)
                .n(s.mode as u32)
                .h(&s.lsb)
                .h(&s.win)
                .h(&patch)
                .h(&tx_on)
                .h(&n)
                .h(&h.state)
                .h(&h.fg)
                .h(&h.call_len)
                .h(&h.grid[..])
                .h(&clock)
                .get(),
        ) {
            draw_head(lcd, s, app, n, clock, patch, &h, freq, name);
        }
        draw_rows(lcd, s, app, live, n, ver, clock, ft8::effective_grid4(app, data));
        let (sec, ms) = ft8::utc_clock(app, data);
        draw_slot_bar(lcd, app, s, tx_on, clock, sec, ms);
        if app.dirty(R_LINE, Mix::new().h(&n).h(&s.cur.sel).h(&s.cur.top).h(&ver).get() | 1) {
            draw_scroll(lcd, s, n);
        }
    } else {
        let dirty = app.dirty(
            R_TOP,
            Mix::new()
                .h(&s.opt)
                .n(s.mode as u32)
                .h(&s.cur.sel)
                .h(&ver)
                .h(app.set.ft8_grid.as_bytes())
                .h(&app.set.ft8_tx_hz)
                .h(&app.set.ft8_hold_tx)
                .h(&app.set.ft8_power)
                .h(&data.ft8_qsos())
                .h(&clock)
                .get()
                | 1,
        );
        if page_changed || dirty {
            draw_settings(lcd, s, app, live, clock, data);
        }
    }
}

/// A tiny status lamp and the right-aligned state, so 守听 / CQ / 发射中 read at a glance.
fn paint_state(lcd: &mut impl Panel, right: i32, baseline: i32, state: &str, fg: u16, width: i32) {
    let x = right - width;
    let dot = match state {
        "守听" | "CQ" | "完成" => GREEN,
        "等授时" => AMBER,
        _ => fg,
    };
    lcd.fill_r(x - 10, baseline - 9, 6, 6, 3, dot);
    lcd.text4(x, baseline, state.as_bytes(), &UI_12, fg, BG);
}

fn draw_head(
    lcd: &mut impl Panel,
    s: Ft8,
    app: &App,
    n: u16,
    clock: bool,
    patch: Option<u8>,
    h: &Head,
    freq: u32,
    name: &str,
) {
    lcd.fill(0, 20, 240, 72, BG);
    if let Some(pct) = patch {
        let mut b = Buf::<24>::new();
        let _ = uwrite!(b, "Patch {}%", pct);
        lcd.text4(8, 58, b.as_bytes(), &UI_14, AMBER, BG);
    } else {
        let mut fb = Buf::<16>::new();
        mhz_text(freq, &mut fb);
        let text = fb.as_bytes();
        let split = text.iter().position(|&b| b == b'.').map_or(text.len(), |i| i + 1);
        let fw = lcd.text4_rows(8, 62, &text[..split], &DIG_28, TEXT, BG, 26, 84);
        let dw = if split < text.len() {
            lcd.text4(8 + fw + 2, 62, &text[split..], &DIG_17, SUB, BG)
        } else {
            0
        };
        let x = 8 + fw + 2 + dw + 5;
        if x < 138 {
            lcd.text4(x, 62, b"MHz", &UI_12, SUB, BG);
        }
    }

    let mut band = Buf::<8>::new();
    band.set(name.as_bytes());
    lcd.text4(144, 36, band.as_bytes(), &UI_14, BLUE, BG);
    let mut sb = Buf::<12>::new();
    let _ = uwrite!(sb, "{} {}", s.mode.name(), if s.lsb { "LSB" } else { "USB" });
    lcd.text4(144, 56, sb.as_bytes(), &UI_12, SUB, BG);
    let center = ft8::windows()[s.win as usize % ft8::windows().len()];
    let lo = center.saturating_sub(400);
    let hi = center.saturating_add(400);

    let sw = text4_width(h.state.as_bytes(), &UI_12);
    paint_state(lcd, 232, 36, h.state, h.fg, sw);

    if h.call_len > 0 {
        let call = &h.call[..h.call_len as usize];
        lcd.text4(144, 76, call, &UI_12, if h.fg == RED { AMBER } else { TEXT }, BG);
        let gx = 144 + text4_width(call, &UI_12) + 5;
        if h.grid != [0; 4] && gx + 24 < 232 {
            lcd.text4(gx, 76, &h.grid, &UI_12, SUB, BG);
        }
    } else {
        let mut st = Buf::<32>::new();
        if h.state == "发射中" {
            let _ = uwrite!(st, "TX {} Hz", app.set.ft8_tx_hz);
        } else if s.mode.is_ft4() {
            st.set("仅接收".as_bytes());
        } else if !clock && !app.set.ft8_hold_tx {
            st.set("等授时".as_bytes());
        } else {
            st.set("PTT 发 CQ".as_bytes());
        }
        lcd.text4(144, 76, st.as_bytes(), &UI_12, if h.fg == RED { RED } else { DIM }, BG);
    }

    let mut info = Buf::<16>::new();
    let _ = uwrite!(info, "{} 条", n);
    lcd.text4(8, 90, info.as_bytes(), &UI_12, SUB, BG);
    let mut win = Buf::<24>::new();
    let _ = uwrite!(win, "窗口 {}-{} Hz", lo, hi);
    let ww = text4_width(win.as_bytes(), &UI_12);
    lcd.text4(232 - ww, 90, win.as_bytes(), &UI_12, DIM, BG);
    lcd.fill(0, 94, 240, 1, LINE);
}

fn draw_rows(
    lcd: &mut impl Panel,
    s: Ft8,
    app: &mut App,
    live: Option<&Ft8Live>,
    n: u16,
    ver: u32,
    clock: bool,
    mine: Option<[u8; 4]>,
) {
    if n == 0 {
        if !app.dirty(R_ROW, Mix::new().h(&n).n(s.mode as u32).h(&clock).h(&app.set.ft8_hold_tx).get()) {
            return;
        }
        lcd.fill(0, LIST_Y, 240, ROW_H * ROWS as i32, BG);
        let t: &[u8] = if clock {
            "守听中 ...".as_bytes()
        } else {
            "等授时 ...".as_bytes()
        };
        let x = (240 - text4_width(t, &UI_12)) / 2;
        lcd.text4(x, LIST_Y + 84, t, &UI_12, SUB, BG);
        let t2: &[u8] = if s.mode.is_ft4() {
            "FT4 仅接收 · 长按 0 切回 FT8".as_bytes()
        } else if clock {
            "PTT 发 CQ · 长按 OK 设置".as_bytes()
        } else {
            "长按 OK 可先设呼号与格网".as_bytes()
        };
        let x2 = (240 - text4_width(t2, &UI_12)) / 2;
        lcd.text4(x2, LIST_Y + 106, t2, &UI_12, DIM, BG);
        return;
    }
    for row in 0..ROWS {
        let y = LIST_Y + row as i32 * ROW_H;
        let i = s.cur.top.saturating_add(row);
        if i >= n {
            lcd.fill(0, y, 240, ROW_H, BG);
            continue;
        }
        if !app.dirty(R_ROW + row as usize, Mix::new().h(&i).h(&ver).h(&s.cur.sel).h(&clock).h(&mine).n(s.mode as u32).get()) {
            continue;
        }
        match live.and_then(|l| l.at(i)) {
            Some(Item::Title(text, len)) => paint_title(lcd, y, &text[..len as usize], i == s.cur.sel),
            Some(Item::Heard(h)) => paint_row(lcd, y, &h, i == s.cur.sel, mine, s.mode),
            Some(Item::Tx { hz, text, len }) => paint_tx(lcd, y, hz, &text[..len as usize], i == s.cur.sel),
            None => lcd.fill(0, y, 240, ROW_H, BG),
        }
    }
}

fn paint_title(lcd: &mut impl Panel, y: i32, text: &[u8], sel: bool) {
    let bg = if sel { BLUE } else { BG };
    let fg = if sel { BLUE_FG } else { SUB };
    lcd.fill(0, y, 240, ROW_H - 1, bg);
    lcd.fill(0, y + ROW_H - 1, 240, 1, LINE);
    lcd.text4(8, y + 13, w::fit(text, &UI_12, 224), &UI_12, fg, bg);
}

fn paint_tx(lcd: &mut impl Panel, y: i32, hz: u16, text: &[u8], sel: bool) {
    let bg = if sel { BLUE } else { BG_TX };
    let fg = if sel { BLUE_FG } else { AMBER };
    lcd.fill(0, y, 240, ROW_H - 1, bg);
    lcd.fill(0, y + ROW_H - 1, 240, 1, LINE);
    if !sel {
        lcd.fill(0, y, 2, ROW_H - 1, AMBER);
    }
    let mut line = Buf::<48>::new();
    let _ = uwrite!(line, "TX {} ", hz);
    line.push(text);
    lcd.text4(8, y + 13, w::fit(line.as_bytes(), &UI_12, 224), &UI_12, fg, bg);
}

fn paint_row(lcd: &mut impl Panel, y: i32, h: &Heard, sel: bool, mine: Option<[u8; 4]>, mode: Ft8Mode) {
    let bg = if sel { BLUE } else { BG };
    let fg = if sel { BLUE_FG } else if h.to_me { WHITE } else { SUB };
    lcd.fill(0, y, 240, ROW_H - 1, bg);
    lcd.fill(0, y + ROW_H - 1, 240, 1, LINE);
    if !sel {
        let bar = if h.to_me {
            GREEN
        } else if h.is_cq() {
            BLUE
        } else {
            LINE
        };
        lcd.fill(0, y, 2, ROW_H - 1, bar);
    }
    let sn = h.snr.clamp(-99, 99);
    let mut snr = [b'+', b'0', b'0'];
    if sn < 0 {
        snr[0] = b'-';
    }
    let a = sn.unsigned_abs();
    snr[1] = b'0' + (a / 10) % 10;
    snr[2] = b'0' + a % 10;
    lcd.text4(4, y + 13, &snr, &UI_12, if sel { BLUE_FG } else { DIM }, bg);
    let text_fg = if sel { BLUE_FG } else if h.to_me { GREEN } else { TEXT };
    lcd.text4(27, y + 13, w::fit(h.text(), &UI_12, 126), &UI_12, text_fg, bg);
    // The distance sits just left of the slot time: both live on this row, the time keeps its place at the right.
    // A line whose station never sent a square has nothing to measure, so the column stays empty.
    if h.grid != [0; 4] {
        let mut d = Buf::<8>::new();
        match mine {
            Some(m) => {
                let km = ft8::grid_km(m, h.grid);
                if km < 10_000 {
                    let _ = uwrite!(d, "{}km", km);
                } else {
                    let _ = uwrite!(d, "{}.{}Mm", km / 1000, (km % 1000) / 100);
                }
            }
            None => d.set(b"--"),
        }
        let dw = text4_width(d.as_bytes(), &UI_12);
        lcd.text4(199 - dw, y + 13, d.as_bytes(), &UI_12, if sel { BLUE_FG } else { SUB }, bg);
    }
    let tm = slot_hhmm(h.slot_id, mode);
    lcd.text4(202, y + 13, &tm, &UI_12, if sel { BLUE_FG } else { DIM }, bg);
    let _ = fg;
}

fn draw_scroll(lcd: &mut impl Panel, s: Ft8, n: u16) {
    lcd.fill(238, LIST_Y, 2, ROW_H * ROWS as i32, BG);
    if n > ROWS {
        let track = ROW_H * ROWS as i32;
        let h = (track as u32 * ROWS as u32 / n as u32).max(12) as i32;
        let max = n - ROWS;
        let y = LIST_Y + (track - h) * s.cur.top.min(max) as i32 / max as i32;
        lcd.fill(238, y, 2, h, BLUE);
    }
}

fn draw_slot_bar(lcd: &mut impl Panel, app: &mut App, s: Ft8, tx_on: bool, clock: bool, sec: u32, ms: u16) {
    let (_, into) = s.mode.split(sec, ms);
    let mut key = Mix::new().h(&tx_on).h(&clock).h(&s.win).n(s.mode as u32).get();
    if clock {
        key = key.wrapping_add(into / 250 + 1);
    }
    if !app.dirty(R_NOTE, key | 1) {
        return;
    }
    lcd.fill(0, 96, 240, 3, LINE);
    if !clock {
        return;
    }
    let done = (240 * into / s.mode.slot_ms()) as i32;
    lcd.fill(0, 96, done, 3, if tx_on { RED } else { GREEN });
    for q in 1..4 {
        lcd.fill(q * 60, 96, 1, 3, BG);
    }
}

fn draw_settings(
    lcd: &mut impl Panel,
    s: Ft8,
    app: &App,
    live: Option<&Ft8Live>,
    clock: bool,
    data: &dyn crate::data::Data,
) {
    lcd.fill(0, 20, 240, 280, BG);
    let mut title = Buf::<16>::new();
    let _ = uwrite!(title, "{} 设置", s.mode.name());
    lcd.text4(8, 40, title.as_bytes(), &UI_14, TEXT, BG);
    let h = head(live, s.tx);
    let state = if !clock && !app.set.ft8_hold_tx && h.state == "守听" { "等授时" } else { h.state };
    let sw = text4_width(state.as_bytes(), &UI_12);
    paint_state(lcd, 232, 40, state, if state == "等授时" { DIM } else { h.fg }, sw);
    lcd.fill(0, 48, 240, 1, LINE);

    let auto = ft8::current_grid4(app, data);
    let mut vals: [Buf<16>; OPT_ROWS] = [Buf::new(); OPT_ROWS];
    if !app.set.ft8_grid.is_empty() {
        vals[0].set(app.set.ft8_grid.as_bytes());
    } else if let Some(g) = auto {
        vals[0].push(b"\xE8\x87\xAA\xE5\x8A\xA8 "); // 自动
        vals[0].push(&g);
    } else {
        vals[0].set(b"\xE6\x97\xA0"); // 无
    }
    let _ = uwrite!(vals[1], "{} Hz", app.set.ft8_tx_hz);
    vals[2].set(if app.set.ft8_hold_tx { b"\xE5\xBC\x80" } else { b"\xE5\x85\xB3" }); // 开 / 关
    vals[3].set(POWER_NAMES[app.set.ft8_power.min(2) as usize].as_bytes());
    vals[4].set(b"\xE8\xBF\x9B\xE5\x85\xA5"); // 进入

    for i in 0..OPT_ROWS {
        let y = OPT_Y + i as i32 * OPT_H;
        let sel = i == s.cur.sel.min(OPT_ROWS as u16 - 1) as usize;
        let bg = if sel { BLUE } else { BG };
        let fg = if sel { BLUE_FG } else { TEXT };
        lcd.fill(0, y - 4, 240, OPT_H - 6, bg);
        if sel {
            lcd.fill(0, y - 4, 3, OPT_H - 6, AMBER);
        }
        let mut num = Buf::<4>::new();
        let _ = uwrite!(num, "{}", i + 1);
        lcd.text4(10, y + 12, num.as_bytes(), &UI_12, if sel { BLUE_FG } else { DIM }, bg);
        lcd.text4(26, y + 13, OPT_LABELS[i], &UI_14, fg, bg);
        let vw = text4_width(vals[i].as_bytes(), &UI_12);
        lcd.text4(232 - vw, y + 13, vals[i].as_bytes(), &UI_12, if sel { BLUE_FG } else { SUB }, bg);
        if i + 1 < OPT_ROWS {
            lcd.fill(8, y + OPT_H - 4, 224, 1, LINE);
        }
    }

    lcd.fill(0, 254, 240, 1, LINE);
    let sel = s.cur.sel.min(OPT_ROWS as u16 - 1) as usize;
    lcd.text4(8, 278, w::fit(OPT_HELP[sel], &UI_12, 224), &UI_12, TEXT, BG);
}

const OPT_LABELS: [&[u8]; OPT_ROWS] = [b"\xE6\xA0\xBC\xE7\xBD\x91", b"\xE5\x8F\x91\xE9\x9F\xB3\xE9\xA2\x91", b"\xE8\xB7\x9F\xE9\x9A\x8F\xE9\x9F\xB3", b"\xE5\x8A\x9F\xE7\x8E\x87", b"\xE5\x8A\x9F\xE8\x83\xBD"];
const OPT_HELP: [&[u8]; OPT_ROWS] = [
    b"\xE7\x9F\xAD\xE6\x8C\x89\xE8\xBE\x93\xE5\x85\xA5\xEF\xBC\x8C\xE9\x95\xBF\xE6\x8C\x89\xE5\x9B\xBA\xE5\xAE\x9A\xE5\xBD\x93\xE5\x89\x8D\x47\x50\x53", // 短按输入，长按固定当前GPS
    b"1500 Hz\xEF\xBC\x8C\xE5\x8F\xAF\xE5\xB7\xA6\xE5\x8F\xB3\xE8\xB0\x83", // 1500 Hz，可左右调
    b"\xE8\xB7\x9F\xE9\x9A\x8F\xE9\x80\x89\xE4\xB8\xAD\xE5\x8F\xB0\xE7\x9A\x84\xE9\x9F\xB3\xE9\xA2\x91", // 跟随选中台的音频
    b"\xE4\xBD\x8E / \xE4\xB8\xAD / \xE9\xAB\x98", // 低 / 中 / 高
    b"\xE5\x9B\xBA\xE5\xAE\x9A\xE5\x9D\x90\xE6\xA0\x87\xE3\x80\x81GPS\xE3\x80\x81\xE5\x91\xBC\xE5\x8F\xB7\xE4\xB8\x8E\xE8\xAE\xB0\xE5\xBD\x95", // 固定坐标、GPS、呼号与记录
];

fn slot_hhmm(slot_id: u16, mode: Ft8Mode) -> [u8; 5] {
    if slot_id == 0 {
        return *b"--:--";
    }
    let secs = u32::from(slot_id) * mode.slot_ms() / 1000;
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    [b'0' + (h / 10) as u8, b'0' + (h % 10) as u8, b':', b'0' + (m / 10) as u8, b'0' + (m % 10) as u8]
}

impl View for Ft8 {
    fn name(self) -> &'static str {
        self.mode.name()
    }

    fn own_arrows(self) -> bool {
        true
    }

    /// On the settings page hold MENU is the grid row's "fix the current position"; on the list it still opens
    /// the settings page through [`View::options`].
    fn own_hold_menu(self) -> bool {
        self.opt != 0
    }

    fn options(self, app: &mut App) -> bool {
        if self.opt != 0 {
            return true;
        }
        if self.tx {
            toast(app, "发射中");
            return true;
        }
        put(app, Ft8 { opt: 1, cur: Cursor::default(), ..self });
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, st: &impl ChannelStore) {
        on_key(self, app, e, st);
    }

    fn knob(self, app: &mut App, d: i32, st: &impl ChannelStore) {
        on_knob(self, app, d, st);
    }

    fn ptt(self, _app: &mut App, _down: bool) {}

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        draw(self, app, lcd, cx.live, cx.store.data());
    }

    fn hints(self, _: &App) -> Hints {
        if self.opt != 0 {
            Hints::new(&[("OK", "修改"), ("#", "复位"), ("BACK", "关闭")])
        } else if self.mode.is_ft4() {
            Hints::new(&[(ARROWS_LR, "波段"), ("0长按", "FT8"), ("长按OK", "设置")])
        } else {
            Hints::new(&[(ARROWS_LR, "波段"), ("OK", "回复"), ("PTT", "呼叫")])
        }
    }
}
