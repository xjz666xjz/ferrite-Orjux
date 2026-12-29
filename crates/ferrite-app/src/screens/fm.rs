//! FM broadcast's shared pieces (chapter 20). Decision 352 (Nov 3, 2026) retired the FM screen (then MENU 0 3 1): a
//! slot tuned into the broadcast band is the receiver (BCR-21 to BCR-29); 0 2 6 (Channels, decision 354) is its
//! settings, which quick settings on a broadcast slot shows too (BCR-28).

use crate::App;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// The options (BCR-3): label, help and the setting's menu path (0 2 6 1-4, kept for the terminal and muscle
/// memory). Quick settings shows the same rows on a broadcast slot (BCR-28). The last row is the spectrum entry.
pub(crate) const OPTIONS: [(&str, crate::text::Txt, &[u8]); 4] = [
    ("步进", txt!("Tuning step: 50, 100 or 200 kHz."), &[2, 6, 1]),
    ("AGC", txt!("Automatic gain, or a fixed gain."), &[2, 6, 2]),
    ("Radio monitor", txt!("Slots keep watching; one opening interrupts."), &[2, 6, 3]),
    ("Sleep timer", txt!("End the broadcast after a time."), &[2, 6, 4]),
];
/// The row after the four settings: the automatic station scan.
pub(crate) const SCAN: u8 = OPTIONS.len() as u8;
/// The row after the scan: open the existing band scope around this broadcast frequency.
pub(crate) const SPECTRUM: u8 = SCAN + 1;

/// An option's value text, and whether it differs from its default.
pub(crate) fn option_text(app: &App, cx_dev: &ferrite_core::msg::Device, row: u8, b: &mut Buf<24>) -> bool {
    if row == SCAN || row == SPECTRUM {
        b.set("打开".as_bytes());
        return false;
    }
    super::groups::wired(app, cx_dev, OPTIONS[row as usize % OPTIONS.len()].2, b).unwrap_or(false)
}

/// An option changed by the knob or ◀▶.
pub(crate) fn option_change(app: &mut App, row: u8, d: i32) {
    if row < OPTIONS.len() as u8 {
        super::groups::change(app, OPTIONS[row as usize % OPTIONS.len()].2, d);
    }
}

/// "100.5", "100.55" (10 kHz units).
pub(crate) fn fm_mhz<const N: usize>(f: u16, t: &mut Buf<N>) {
    let _ = uwrite!(t, "{}.{}", f / 100, f % 100 / 10);
    if !f.is_multiple_of(10) {
        let _ = uwrite!(t, "{}", f % 10);
    }
}

// ---- 独立的 FM 广播页（原来的 0 3 1 屏，决定 352 退休后按用户要求重做回来） ----

use super::entry::{Entry, EntryFor};
use super::nav::Dest;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::bcast::rds_text;
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::settings::FM_STEPS;
use crate::Screen;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::widgets as w;

/// FM 广播页：64-108 MHz，RDS、场强与信噪比、立体声、电台监听。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fm {
    /// 选项页开着，和它选中的行。
    pub menu: bool,
    pub row: u8,
    /// 广播开始的时间，给休眠定时用。
    pub since: u32,
}

const ROWS: u8 = SPECTRUM + 1;

/// 打开 FM 广播页。
pub fn open(app: &mut App) -> Screen {
    Screen::Fm(Fm { since: app.now, ..Fm::new() })
}

impl Fm {
    pub fn new() -> Self {
        Fm { menu: false, row: 0, since: 0 }
    }

    /// 一步：按步进在 64-108 MHz 里转（这一页是独立 WFM 页，不走 region 的 76-95 限制）。
    fn tune(app: &mut App, d: i32) {
        let step = FM_STEPS[app.set.fm_step as usize % 3].0 as i32;
        let (lo, hi) = crate::bcast::FM_PAGE_RANGE;
        let span = (hi - lo) as i32 + step;
        let f = (app.fm_freq() as i32 - lo as i32 + d * step).rem_euclid(span) + lo as i32;
        app.fm_set((f as u16).clamp(lo, hi));
    }

    /// BCR-29: the broadcast page's spectrum entry opens the existing band scope around the broadcast frequency,
    /// on the slot that holds the broadcast. The broadcast audio pauses while the scope owns the receiver, as it
    /// does for any slot look; leaving the scope returns to the page.
    fn open_scope(app: &mut App) {
        if let Some(s) = app.bcast_slot() {
            app.active = s;
        }
        app.set.scope_mode = 0; // FM, the broadcast's own modulation
        let f = app.fm_freq() as ferrite_core::freq::Freq10 * 1000;
        let screen = super::scope::open_at(app, f);
        app.open_screen(screen);
    }
}

impl View for Fm {
    fn own_arrows(self) -> bool {
        true
    }

    fn options(self, app: &mut App) -> bool {
        app.screen = Screen::Fm(Fm { menu: true, row: 0, ..self });
        true
    }

    fn name(self) -> &'static str {
        "FM广播"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(b"FM");
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        if self.menu {
            match (e.key, e.press) {
                (Key::Up, Short | Repeat) => app.screen = Screen::Fm(Fm { row: (self.row + ROWS) % (ROWS + 1), ..self }),
                (Key::Down, Short | Repeat) => app.screen = Screen::Fm(Fm { row: (self.row + 1) % (ROWS + 1), ..self }),
                (Key::Left | Key::Right, Short | Repeat) if (self.row as usize) < OPTIONS.len() => option_change(app, self.row, if e.key == Key::Right { 1 } else { -1 }),
                (Key::Digit(d @ 1..=6), Short) => app.screen = Screen::Fm(Fm { row: d - 1, ..self }),
                (Key::Digit(0), Short) => app.open(Dest::Advanced),
                (Key::Menu, Short) if self.row == ROWS => app.open(Dest::Advanced),
                (Key::Menu, Short) if self.row == SCAN => {
                    let screen = super::fm_scan::open(app);
                    app.open_screen(screen);
                }
                (Key::Menu, Short) if self.row == SPECTRUM => Fm::open_scope(app),
                (Key::Menu, Short) => option_change(app, self.row, 1),
                (Key::Exit, Short) => app.screen = Screen::Fm(Fm { menu: false, ..self }),
                _ => {}
            }
            return;
        }
        // A seek is cancelable: BACK stays on FM and puts the dial back; any other key ends it before doing its
        // own job (◀▶ themselves start a new seek in the other direction).
        if app.radio.fm_seek_at.is_some() {
            match (e.key, e.press) {
                (Key::Left | Key::Right, Short) => {}
                (Key::Exit, Short) => {
                    app.fm_seek_stop();
                    return;
                }
                _ => app.fm_seek_stop(),
            }
        }
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => Fm::tune(app, if e.key == Key::Up { 1 } else { -1 }),
            (Key::Left | Key::Right, Short) => app.fm_seek(e.key == Key::Right),
            // OK：已存电台（频道浏览的广播视图）
            (Key::Menu, Short) => app.open_screen(Screen::Browse(super::browse::broadcast_view(store, app.set.show_hidden))),
            (Key::Digit(5), Short) => {
                let screen = super::fm_scan::open(app);
                app.open_screen(screen);
            }
            (Key::Digit(6), Short) => Fm::open_scope(app),
            (Key::Digit(d), Short) => app.open_screen(Screen::Entry(Entry::new(EntryFor::FmFreq, Some(d)))),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        if self.menu {
            if self.row == ROWS {
                app.screen = Screen::Fm(Fm { row: ((self.row as i32 + d).rem_euclid(ROWS as i32 + 1)) as u8, ..self });
            } else {
                option_change(app, self.row, d);
            }
        } else {
            Fm::tune(app, d);
        }
    }

    fn tick(self, app: &mut App, _: &LiveAll) {
        // 休眠定时：时间到就关广播回家。
        let min = crate::settings::SLEEP_TIMES[app.set.fm_sleep as usize % crate::settings::SLEEP_TIMES.len()] as u32;
        if min != 0 && app.now.wrapping_sub(self.since) >= min * 60_000 {
            app.go_home();
            app.show_toast("休眠定时".as_bytes(), "广播已关".as_bytes(), false);
        }
    }

    fn ptt(self, app: &mut App, down: bool) {
        if down {
            super::nav::transmit(app); // 发射前先停广播
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.new_page(lcd, Mix::new().h(&self.menu).get());
        if self.menu {
            let mut vals = [Buf::<24>::new(); OPTIONS.len() + 2];
            for (i, v) in vals.iter_mut().take(OPTIONS.len()).enumerate() {
                option_text(app, cx.dev, i as u8, v);
            }
            vals[SCAN as usize].set("打开".as_bytes());
            vals[SPECTRUM as usize].set("打开".as_bytes());
            let sel = (self.row as usize) % (ROWS as usize + 1);
            let rows = OPTIONS
                .iter()
                .enumerate()
                .map(|(i, (name, ..))| (name.as_bytes(), vals[i].as_bytes()))
                .chain(core::iter::once(("扫台".as_bytes(), vals[SCAN as usize].as_bytes())))
                .chain(core::iter::once(("频谱".as_bytes(), vals[SPECTRUM as usize].as_bytes())));
            super::opts::options_page(app, lcd, rows, sel as u8);
            // 帮助条固定在屏底：它原先按行数往下排，会压住“完整菜单”那一行
            let (help, path) = if sel == ROWS as usize {
                (txt!("Open the complete settings menu."), "完整菜单".as_bytes())
            } else if sel == SCAN as usize {
                (txt!("Scan the broadcast band and list every station found."), "扫台".as_bytes())
            } else if sel == SPECTRUM as usize {
                (txt!("Sweep around this broadcast frequency with the band scope."), "频谱".as_bytes())
            } else {
                (OPTIONS[sel].1, &b"FM MENU"[..])
            };
            app.help_txt(lcd, w::HINT_Y - 46 - 4, 46, help, path);
            return;
        }
        let (ps, rt, rssi, snr, stereo) = match cx.live.mode {
            ModeLive::Fm { ps, rt, rssi, snr, stereo, .. } if app.radio.fm_on => (ps, rt, rssi, snr, stereo),
            _ => ([b' '; 8], [0; 64], 0, 0, false),
        };
        let f = app.fm_freq();
        let title = title_text(app);
        if app.dirty(R_FREQ, Mix::new().h(&f).h(&stereo).h(&title).get()) {
            w::field(lcd, 10, 150, 24, 42, 38, title.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            ferrite_ui::canvas::banded(lcd, 160, 24, 72, 18, BG, |lcd| {
                if stereo {
                    w::tag(lcd, 230, 25, "立体声".as_bytes(), SUB, BG);
                }
            });
            let mut t = Buf::<8>::new();
            fm_mhz(f, &mut t);
            let tw = text4_width(t.as_bytes(), &DIG_46) + 6 + text4_width(b"MHz", &UI_12B);
            let x = 120 - tw / 2;
            ferrite_ui::canvas::banded(lcd, 0, 48, 240, 52, BG, |lcd| {
                let x2 = x + lcd.text4_rows(x, 96, t.as_bytes(), &DIG_46, TEXT, BG, 48, 100);
                lcd.text4(x2 + 6, 96, b"MHz", &UI_12B, SUB, BG);
            });
        }
        // RDS：电台文字优先，没有就显示台名。
        let text = rds_text(&ps, &rt);
        let is_rt = !crate::bcast::trim(&rt).is_empty();
        if app.dirty(R_INFO, Mix::new().h(&text).get()) {
            ferrite_ui::canvas::banded(lcd, 0, 108, 240, 80, BG, |lcd| {
                if text.is_empty() {
                    w::field(lcd, 16, 208, 138, 156, 152, "无 RDS".as_bytes(), const { &w::st(&UI_12, DIM, BG, Align::Center) });
                } else {
                    lcd.fill_r(8, 110, 224, 74, 2, SURFACE);
                    if is_rt {
                        w::wrap(lcd, 16, 208, 113, 166, 126, 15, text, &UI_12, TEXT, SURFACE);
                    } else {
                        w::field(lcd, 16, 208, 114, 136, 132, text, const { &w::st(&UI_15B, TEXT, SURFACE, Align::Left) });
                    }
                }
            });
        }
        let lit = (rssi as u32 * w::METER_SEGS as u32 / 70).min(w::METER_SEGS as u32) as u8;
        if app.dirty(R_SUB, Mix::new().h(&rssi).h(&snr).get()) {
            w::field(lcd, 14, 120, 194, 210, 206, "信号".as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            let mut t = Buf::<24>::new();
            let _ = ufmt::uwrite!(t, "{} dBuV · 信噪比 {} dB", rssi, snr);
            w::field(lcd, 90, 142, 194, 210, 206, t.as_bytes(), const { &w::st(&UI_12, TEXT, BG, Align::Right) });
            w::meter(lcd, 20, 216, None, lit, GREEN, BG);
        }
        let (m, c) = if let Some(t) = app.radio.fm_seek_at {
            let mut m = Buf::<40>::new();
            m.set(if app.radio.fm_seek_up { "搜台中 ▶".as_bytes() } else { "搜台中 ◀".as_bytes() });
            for _ in 0..(app.now.wrapping_sub(t) / 250 % 4) {
                m.push(b".");
            }
            (m, AMBER)
        } else {
            let (m, paused) = monitor_text(app);
            (m, if paused { AMBER } else { SUB })
        };
        if app.dirty(R_NOTE, Mix::new().h(&m).h(&c).get()) {
            w::field(lcd, 10, 220, 238, 256, 252, m.as_bytes(), &w::st(&UI_12, c, BG, Align::Center));
        }
    }

    fn hints(self, app: &App) -> Hints {
        if self.menu {
            if self.row == ROWS {
                Hints::new(&[("OK", "打开"), ("0", "完整菜单"), ("BACK", "返回")])
            } else if self.row == SCAN || self.row == SPECTRUM {
                Hints::new(&[("OK", "打开"), ("0", "完整菜单"), ("BACK", "返回")])
            } else {
                Hints::new(&[("旋钮", "修改"), ("0", "完整菜单"), ("BACK", "返回")])
            }
        } else if app.radio.fm_seek_at.is_some() {
            Hints::new(&[(ARROWS_LR, "换向"), ("BACK", "停止")])
        } else {
            Hints::new(&[(ARROWS_LR, "搜台"), ("5", "扫台"), ("6", "频谱")])
        }
    }
}

/// 标题行：FM广播，正在播的槽也写上。
fn title_text(app: &App) -> Buf<24> {
    let mut title = Buf::<24>::new();
    title.set("FM广播".as_bytes());
    if let Some(s) = app.bcast_slot() {
        let _ = ufmt::uwrite!(title, " · 槽 {}", w::LETTERS[s as usize % 3] as char);
    }
    title
}

/// 电台监听那行，和是否被槽的接收打断。
fn monitor_text(app: &App) -> (Buf<40>, bool) {
    let heard = app.rx_mask & (app.watch_mask() | 1 << app.active);
    let mut m = Buf::<40>::new();
    if !app.set.fm_monitor {
        m.set("监听关：槽不接收".as_bytes());
    } else if heard != 0 {
        let s = heard.trailing_zeros() as usize;
        let _ = ufmt::uwrite!(m, "槽 {} 收到：广播暂停", w::LETTERS[s % 3] as char);
        return (m, true);
    } else {
        m.set("监听：槽继续接收".as_bytes());
    }
    (m, false)
}

/// 屏上显示的内容，给界面回读用。
pub(crate) struct Shown {
    pub title: Buf<24>,
    pub freq: Buf<8>,
    pub stereo: bool,
    pub dbuv: u8,
    pub snr: u8,
    pub rds: Buf<64>,
    pub monitor: Buf<40>,
}

impl Fm {
    pub(crate) fn shown(app: &App, live: &LiveAll) -> Shown {
        let (ps, rt, rssi, snr, stereo) = match live.mode {
            ModeLive::Fm { ps, rt, rssi, snr, stereo, .. } if app.radio.fm_on => (ps, rt, rssi, snr, stereo),
            _ => ([b' '; 8], [0; 64], 0, 0, false),
        };
        let f = app.fm_freq();
        let mut freq = Buf::<8>::new();
        fm_mhz(f, &mut freq);
        Shown {
            title: title_text(app),
            freq,
            stereo,
            dbuv: rssi,
            snr,
            rds: Buf::from(rds_text(&ps, &rt)),
            monitor: monitor_text(app).0,
        }
    }
}
