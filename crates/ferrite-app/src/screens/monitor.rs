//! 监测解码（工具 → 监测解码）：铁路、海事、航空三个频段的入口与频道组。
//!
//! 首页选频段；频段页三行——开始/停止、频道组、记录。频道组可进列表编辑频率、切换 FM/AM、添加自定义频道、
//! 删除自定义频道（预置项可改频不可删）。开始监听把当前电台调到该频段的频道组首条频率。

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::keys::Key;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};
use ufmt::uwrite;

pub const BANDS: [&str; 3] = ["铁路", "海事", "航空"];
const STATUS: [&str; 2] = ["未开始", "监听中"];
const ROW_H: i32 = 30;
const ROW_Y: i32 = 64;
const MAX_GROUP: usize = 12;
const VIS_ROWS: usize = 5;

const AM_BIT: u32 = 1 << 31;
const PRESET_BIT: u32 = 1 << 30;
const FREQ_MASK: u32 = PRESET_BIT - 1;

/// 紧凑存储一条频道：低 30 位是 10 Hz 为单位的频率（1.3 GHz = 1.3e8），
/// bit31 = AM，bit30 = 预置（不可删除）。一条只占 4 字节。
#[derive(Clone, Copy)]
struct MCh(u32);

impl MCh {
    const fn new(freq: Freq10, am: bool, preset: bool) -> Self {
        MCh((freq & FREQ_MASK) | if am { AM_BIT } else { 0 } | if preset { PRESET_BIT } else { 0 })
    }
    const fn freq(self) -> Freq10 {
        self.0 & FREQ_MASK
    }
    const fn am(self) -> bool {
        self.0 & AM_BIT != 0
    }
    const fn preset(self) -> bool {
        self.0 & PRESET_BIT != 0
    }
    fn set(&mut self, freq: Freq10, am: bool) {
        let p = self.preset();
        self.0 = MCh::new(freq, am, p).0;
    }
}

struct Groups {
    list: [[MCh; MAX_GROUP]; 3],
    n: [u8; 3],
    init: bool,
}

static mut GROUPS: Groups = Groups {
    list: [[MCh::new(0, false, true); MAX_GROUP]; 3],
    n: [0; 3],
    init: false,
};

fn groups() -> &'static mut Groups {
    // SAFETY: 只有 UI 任务读写（单线程 thread executor，函数内无 await/中断访问）。
    unsafe { &mut *core::ptr::addr_of_mut!(GROUPS) }
}

fn default_freqs(band: u8) -> &'static [Freq10] {
    const RAIL: [Freq10; 6] = [mhz(450) + 45_000, mhz(450) + 50_000, mhz(450) + 55_000, mhz(450) + 60_000, mhz(450) + 65_000, mhz(450) + 70_000];
    const MARINE: [Freq10; 8] = [
        mhz(156) + 80_000,
        mhz(156) + 30_000,
        mhz(156) + 45_000,
        mhz(156) + 65_000,
        mhz(156) + 60_000,
        mhz(156) + 70_000,
        mhz(161) + 97_500,
        mhz(156) + 52_500,
    ];
    const AIR: [Freq10; 3] = [mhz(131) + 52_500, mhz(131) + 72_500, mhz(131) + 82_500];
    match band {
        0 => &RAIL,
        1 => &MARINE,
        _ => &AIR,
    }
}

fn ensure_init() {
    let g = groups();
    if g.init {
        return;
    }
    for b in 0..3u8 {
        let fs = default_freqs(b);
        let n = fs.len().min(MAX_GROUP);
        for i in 0..n {
            g.list[b as usize][i] = MCh::new(fs[i], b == 2, true);
        }
        g.n[b as usize] = n as u8;
    }
    g.init = true;
}

fn fmt_freq(f: Freq10) -> Buf<12> {
    let mut b = Buf::<12>::new();
    let _ = uwrite!(b, "{}", f / 100_000);
    let frac = (f % 100_000) / 100;
    let _ = uwrite!(b, ".{}", frac / 100);
    let _ = uwrite!(b, "{}", (frac / 10) % 10);
    let _ = uwrite!(b, "{}", frac % 10);
    b
}

/// 按输入框数字（兆赫，前三位整数）换算为 10 Hz 单位。
fn parse_typed(digits: &[u8], n: u8) -> Option<Freq10> {
    let n = n as usize;
    if !(4..=6).contains(&n) {
        return None;
    }
    let mut whole: u32 = 0;
    for i in 0..3 {
        whole = whole * 10 + digits[i] as u32;
    }
    let mut frac: u32 = 0;
    let k = n - 3;
    for i in 3..n {
        frac = frac * 10 + digits[i] as u32;
    }
    for _ in k..3 {
        frac *= 10;
    }
    let f = whole * 100_000 + frac * 100;
    if (mhz(1)..=mhz(1300)).contains(&f) && crate::chan::rx_ok(f) {
        Some(f)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Monitor {
    /// 0 铁路、1 海事、2 航空。
    pub band: u8,
    /// 0 频段列表，1 频段页，2 频道组列表，3 编辑频率。
    pub page: u8,
    pub sel: u8,
    /// 每一位一个频段：1 表示该频段已开始监听。
    pub running: u8,
    /// 编辑频率时输入的数字（0-9）。
    digits: [u8; 6],
    n: u8,
    /// 编辑的是新增条目（1）还是已有条目（0）。
    adding: u8,
    /// 编辑条目的 FM/AM（false FM，true AM）。
    am: bool,
}

impl Monitor {
    pub fn new() -> Self {
        ensure_init();
        Monitor { band: 0, page: 0, sel: 0, running: 0, digits: [0; 6], n: 0, adding: 0, am: false }
    }

    fn started(self) -> bool {
        self.running & (1 << self.band) != 0
    }

    fn status(self) -> &'static str {
        STATUS[self.started() as usize]
    }

    fn title(self) -> &'static str {
        match self.page {
            0 => "监测解码",
            1 => BANDS[(self.band as usize).min(2)],
            2 => "频道组",
            _ => "编辑频率",
        }
    }

    fn count(&self) -> u8 {
        ensure_init();
        groups().n[(self.band as usize).min(2)]
    }
}

impl View for Monitor {
    fn name(self) -> &'static str {
        "监测解码"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(self.title().as_bytes());
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        match self.page {
            0 => match (e.key, e.press) {
                (Key::Exit, Short) => app.back(),
                (Key::Up | Key::Down, Short | Repeat) => {
                    let step = if e.key == Key::Up { -1 } else { 1 };
                    let sel = (self.sel as i32 + step).rem_euclid(3) as u8;
                    app.screen = Screen::Monitor(Monitor { sel, ..self });
                }
                (Key::Menu, Short) => {
                    app.screen = Screen::Monitor(Monitor { band: self.sel, page: 1, sel: 0, ..self });
                }
                (Key::Digit(d @ 1..=3), Short) => {
                    app.screen = Screen::Monitor(Monitor { band: d - 1, page: 1, sel: 0, ..self });
                }
                _ => {}
            },
            1 => match (e.key, e.press) {
                (Key::Exit, Short) => app.screen = Screen::Monitor(Monitor { page: 0, sel: self.band, ..self }),
                (Key::Up | Key::Down, Short | Repeat) => {
                    let step = if e.key == Key::Up { -1 } else { 1 };
                    let sel = (self.sel as i32 + step).rem_euclid(3) as u8;
                    app.screen = Screen::Monitor(Monitor { sel, ..self });
                }
                (Key::Menu, Short) => self.activate(app),
                (Key::Digit(d @ 1..=3), Short) => {
                    let next = Monitor { sel: d - 1, ..self };
                    app.screen = Screen::Monitor(next);
                    next.activate(app);
                }
                _ => {}
            },
            2 => self.key_group(app, e),
            _ => self.key_edit(app, e),
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let max = match self.page {
            0 => 3,
            1 => 3,
            2 => self.count() as i32 + 1,
            _ => 1,
        };
        let sel = (self.sel as i32 + d).rem_euclid(max.max(1)) as u8;
        app.screen = Screen::Monitor(Monitor { sel, ..self });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        ensure_init();
        app.new_page(lcd, (self.page as u32) | ((self.band as u32) << 8) | ((self.sel as u32) << 16) | ((self.am as u32) << 24));
        let right_buf;
        let right: &[u8] = match self.page {
            0 => "铁路 · 海事 · 航空".as_bytes(),
            1 => self.status().as_bytes(),
            2 => {
                right_buf = fmt_freq(groups().list[self.band as usize][self.sel.min(self.count().saturating_sub(1)) as usize].freq());
                right_buf.as_bytes()
            }
            _ => {
                let mut ds = [0u8; 16];
                let mut k = 0;
                for i in 0..self.n as usize {
                    if i == 3 && self.n > 3 {
                        ds[k] = b'.';
                        k += 1;
                    }
                    ds[k] = b'0' + self.digits[i];
                    k += 1;
                }
                if self.n == 0 {
                    ds[0] = b'0';
                    k = 1;
                }
                right_buf = Buf::<12>::from(&ds[..k]);
                right_buf.as_bytes()
            }
        };
        app.list_head(lcd, self.title().as_bytes(), right);

        match self.page {
            0 => {
                for i in 0..3u8 {
                    let run = self.running & (1 << i) != 0;
                    let r = Row {
                        num: Some(i + 1),
                        name: BANDS[i as usize].as_bytes(),
                        value: STATUS[run as usize].as_bytes(),
                        dot: run,
                        selected: i == self.sel,
                        grey: false,
                    };
                    app.menu_row(lcd, i as usize, ROW_Y + ROW_H * i as i32, ROW_H - 2, &r);
                }
            }
            1 => {
                let n = self.count();
                let mut v1 = Buf::<12>::new();
                let _ = uwrite!(v1, "{} 条", n);
                let mut v3 = Buf::<12>::new();
                let _ = uwrite!(v3, "{} 条", n);
                for i in 0..3u8 {
                    let (name, value): (&[u8], &[u8]) = match i {
                        0 => {
                            if self.started() { ("停止监听".as_bytes(), "正在收听".as_bytes()) } else { ("开始监听".as_bytes(), "未开始".as_bytes()) }
                        }
                        1 => ("频道组".as_bytes(), v1.as_bytes()),
                        _ => ("记录".as_bytes(), v3.as_bytes()),
                    };
                    let r = Row {
                        num: Some(i + 1),
                        name: name,
                        value: value,
                        dot: i == 0 && self.started(),
                        selected: i == self.sel,
                        grey: false,
                    };
                    app.menu_row(lcd, i as usize, ROW_Y + ROW_H * i as i32, ROW_H - 2, &r);
                }
            }
            2 => {
                let n = self.count() as usize;
                let sel = self.sel as usize;
                let total = n + 1;
                let first = if sel >= VIS_ROWS { sel + 1 - VIS_ROWS } else { 0 };
                let g = groups();
                for vis in 0..VIS_ROWS.min(total.saturating_sub(first)) {
                    let idx = first + vis;
                    let mut fb = Buf::<12>::new();
                    let mut nb = Buf::<16>::new();
                    let (name, value, dot): (&[u8], &[u8], bool) = if idx < n {
                        let ch = g.list[self.band as usize][idx];
                        fb.set(fmt_freq(ch.freq()).as_bytes());
                        let mode: &[u8] = if ch.am() { b"AM" } else { b"FM" };
                        nb.set(mode);
                        (fb.as_bytes(), nb.as_bytes(), !ch.preset())
                    } else {
                        ("添加频道".as_bytes(), "".as_bytes(), false)
                    };
                    let r = Row {
                        num: Some((idx + 1) as u8),
                        name,
                        value,
                        dot,
                        selected: idx == sel,
                        grey: false,
                    };
                    app.menu_row(lcd, vis, ROW_Y + ROW_H * vis as i32, ROW_H - 2, &r);
                }
            }
            _ => {
                let mut line = Buf::<24>::new();
                let old = if self.adding != 0 { None } else { Some(groups().list[self.band as usize][self.sel.min(self.count().saturating_sub(1)) as usize].freq()) };
                if self.n == 0 {
                    line.set(if old.is_some() { "输入新频率（数字）" } else { "输入频率（数字）" }.as_bytes());
                } else {
                    // 最长 "131.400 MHz" 11 字节，留足余量；8 字节在输入第 4 位时越界 panic。
                    let mut ds = [0u8; 16];
                    let mut k = 0;
                    for i in 0..self.n as usize {
                        if i == 3 && self.n > 3 {
                            ds[k] = b'.';
                            k += 1;
                        }
                        ds[k] = b'0' + self.digits[i];
                        k += 1;
                    }
                    ds[k] = b' '; k += 1;
                    ds[k] = b'M'; k += 1;
                    ds[k] = b'H'; k += 1;
                    ds[k] = b'z'; k += 1;
                    line.set(&ds[..k]);
                }
                let mut note = Buf::<32>::new();
                if let Some(of) = old {
                    let _ = uwrite!(note, "原频率 {} kHz 输入新值", of / 100);
                } else {
                    note.set("输入 4-6 位数字，如 450650".as_bytes());
                }
                let r = Row { num: None, name: line.as_bytes(), value: if self.am { b"AM" } else { b"FM" }, dot: false, selected: true, grey: false };
                app.menu_row(lcd, 0, ROW_Y, ROW_H - 2, &r);
                if app.dirty(R_NOTE, Mix::new().h(&note).get()) {
                    w::field(lcd, 8, 224, 196, 213, 209, note.as_bytes(), const { &w::st(&UI_12, DIM, BG, Align::Center) });
                }
            }
        }

        if self.page < 2 {
            let mut note = Buf::<48>::new();
            if self.page == 0 {
                note.set("↑↓ 选频段，OK 进入".as_bytes());
            } else {
                let _ = uwrite!(note, "频道组 {} 条；OK 进频道组编辑", self.count());
            }
            if app.dirty(R_NOTE, Mix::new().h(&note).get()) {
                w::field(lcd, 8, 224, 196, 213, 209, note.as_bytes(), const { &w::st(&UI_12, DIM, BG, Align::Center) });
            }
        }
    }

    fn hints(self, _: &App) -> Hints {
        match self.page {
            0 => Hints::new(&[("OK", "进入"), ("1-3", "选频段"), ("BACK", "返回")]),
            1 => Hints::new(&[("OK", "开始/停止"), ("1-3", "选择"), ("BACK", "返回")]),
            2 => Hints::new(&[("OK", "编辑"), ("*", "删除"), ("BACK", "返回")]),
            _ => Hints::new(&[("OK", "保存"), (ARROWS_LR, "FM/AM"), ("BACK", "删除")]),
        }
    }
}

impl Monitor {
    /// OK 或数字：频段页进入，频段页里执行当前行。
    fn activate(self, app: &mut App) {
        match self.sel {
            0 => {
                let bit = 1u8 << self.band;
                let on = self.running & bit == 0;
                if on {
                    let g = groups();
                    let n = g.n[(self.band as usize).min(2)] as usize;
                    if n > 0 {
                        let f = g.list[self.band as usize][0].freq();
                        crate::screens::entry::tune_vfo(app, app.active(), f);
                    }
                }
                let running = if on { self.running | bit } else { self.running & !bit };
                app.screen = Screen::Monitor(Monitor { running, ..self });
                app.show_toast(
                    BANDS[(self.band as usize).min(2)].as_bytes(),
                    if on { "已开始监听".as_bytes() } else { "已停止".as_bytes() },
                    false,
                );
            }
            1 => app.screen = Screen::Monitor(Monitor { page: 2, sel: 0, ..self }),
            _ => app.show_toast("记录".as_bytes(), "暂无记录".as_bytes(), false),
        }
    }

    fn key_group(self, app: &mut App, e: KeyEvent) {
        let n = self.count();
        match (e.key, e.press) {
            (Key::Exit, Press::Short) => app.screen = Screen::Monitor(Monitor { page: 1, sel: 1, ..self }),
            (Key::Up | Key::Down, Press::Short | Press::Repeat) => {
                let step = if e.key == Key::Up { -1 } else { 1 };
                let total = n as i32 + 1;
                let sel = (self.sel as i32 + step).rem_euclid(total) as u8;
                app.screen = Screen::Monitor(Monitor { sel, ..self });
            }
            (Key::Menu, Press::Short) => {
                if self.sel as usize >= n as usize {
                    let am = self.band == 2;
                    app.screen = Screen::Monitor(Monitor { page: 3, adding: 1, digits: [0; 6], n: 0, am, ..self });
                } else {
                    let ch = groups().list[self.band as usize][self.sel as usize];
                    app.screen = Screen::Monitor(Monitor { page: 3, adding: 0, digits: [0; 6], n: 0, am: ch.am(), ..self });
                }
            }
            (Key::Star, Press::Short) => {
                if self.sel as usize >= n as usize {
                    return;
                }
                let g = groups();
                let idx = self.sel as usize;
                if g.list[self.band as usize][idx].preset() {
                    app.show_toast("频道组".as_bytes(), "预置频道不可删除".as_bytes(), false);
                    return;
                }
                let cnt = g.n[self.band as usize] as usize;
                for i in idx..cnt.saturating_sub(1) {
                    g.list[self.band as usize][i] = g.list[self.band as usize][i + 1];
                }
                g.n[self.band as usize] -= 1;
                app.show_toast("频道组".as_bytes(), "已删除".as_bytes(), false);
                let sel = self.sel.min(g.n[self.band as usize]);
                app.screen = Screen::Monitor(Monitor { sel, ..self });
            }
            _ => {}
        }
    }

    fn key_edit(self, app: &mut App, e: KeyEvent) {
        match (e.key, e.press) {
            (Key::Exit, Press::Short) => {
                if self.n > 0 {
                    let mut m = self;
                    m.n -= 1;
                    m.digits[m.n as usize] = 0;
                    app.screen = Screen::Monitor(m);
                } else {
                    app.screen = Screen::Monitor(Monitor { page: 2, digits: [0; 6], n: 0, ..self });
                }
            }
            (Key::Digit(d), Press::Short) => {
                if self.n < 6 && d <= 9 {
                    let mut m = self;
                    m.digits[m.n as usize] = d;
                    m.n += 1;
                    app.screen = Screen::Monitor(m);
                }
            }
            (Key::Left | Key::Right, Press::Short) => {
                app.screen = Screen::Monitor(Monitor { am: !self.am, ..self });
            }
            (Key::Menu, Press::Short) => {
                let Some(f) = parse_typed(&self.digits, self.n) else {
                    app.show_toast("频率无效".as_bytes(), "请输入 4-6 位兆赫数字".as_bytes(), false);
                    return;
                };
                let g = groups();
                let b = self.band as usize;
                if self.adding != 0 {
                    let cnt = g.n[b] as usize;
                    if cnt >= MAX_GROUP {
                        app.show_toast("频道组已满".as_bytes(), "请先删除自定义频道".as_bytes(), false);
                        return;
                    }
                    g.list[b][cnt] = MCh::new(f, self.am, false);
                    g.n[b] += 1;
                    app.show_toast("频道组".as_bytes(), "已添加".as_bytes(), false);
                    app.screen = Screen::Monitor(Monitor { page: 2, sel: cnt as u8, digits: [0; 6], n: 0, ..self });
                } else {
                    let idx = self.sel.min(g.n[b].saturating_sub(1)) as usize;
                    g.list[b][idx].set(f, self.am);
                    app.show_toast("频道组".as_bytes(), "已保存".as_bytes(), false);
                    app.screen = Screen::Monitor(Monitor { page: 2, digits: [0; 6], n: 0, ..self });
                }
            }
            _ => {}
        }
    }
}
