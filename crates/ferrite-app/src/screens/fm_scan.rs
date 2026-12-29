//! FM automatic station scan (BCR-34): start at the low edge of the broadcast band, seek up through it,
//! and keep every station the receiver lands on in a list. The scan runs a step at a time in the UI task, so
//! audio and the rest of the radio keep running between seeks.
//!
//! The list lives on the App ([`App::fm_found`]) rather than in the screen state: a screen is copied five
//! times (the App and the BACK stack), and 32 stations would be too much for that. The screen state is just
//! the selection, its top row, the scan phase and the frequency to come back to.

use super::fm::fm_mhz;
use super::lists::{Cursor, Row2, ROW2C_H};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::{ChanWrite, Channel, ChannelStore, MAX_CHANNELS};
use crate::data::Op;
use crate::slot::{band_near, mode_narrow, BANDS, DEFAULT_CFG, SQ_GLOBAL, SlotCfg};
use crate::keys::{KeyEvent, Press};
use crate::App;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// At most this many stations are kept. A dense city band can hold more; the list is a convenience, not a
/// database, and 32 keeps the App's RAM small.
pub const MAX: usize = 32;
/// Rows on the page (compact two-line rows, 25 px each, under the 41 px list origin).
const VIS: u16 = 8;

/// The stations found: frequency (10 kHz), signal and SNR as the receiver reported them when the seek landed.
/// A flat value on the App; `n` is how many entries are used.
#[derive(Clone, Copy)]
pub struct Found {
    pub freq: [u16; MAX],
    pub rssi: [u8; MAX],
    pub snr: [u8; MAX],
    /// RDS Program Service name, padded as the receiver reports it.
    pub ps: [[u8; 8]; MAX],
    pub n: u8,
}

/// The RDS name without the padding the receiver puts around it (NULs and spaces at either end).
fn ps_name(ps: &[u8; 8]) -> &[u8] {
    let t = crate::bcast::trim(ps);
    let n = t.iter().position(|&c| c != b' ').unwrap_or(t.len());
    &t[n..]
}

impl Found {
    pub const NONE: Self = Found { freq: [0; MAX], rssi: [0; MAX], snr: [0; MAX], ps: [[b' '; 8]; MAX], n: 0 };

    pub fn clear(&mut self) {
        self.n = 0;
    }

    /// Adds a station, unless it is the last one already (a seek that didn't move) or the list is full.
    /// Returns false when nothing was added.
    pub fn push(&mut self, f: u16, rssi: u8, snr: u8) -> bool {
        if self.n as usize >= MAX || (self.n > 0 && self.freq[self.n as usize - 1] == f) {
            return false;
        }
        let i = self.n as usize;
        self.freq[i] = f;
        self.rssi[i] = rssi;
        self.snr[i] = snr;
        self.ps[i] = [b' '; 8];
        self.n += 1;
        true
    }

    /// Keeps an RDS name the receiver decoded while the scan dwelled on `f`. An empty name (no RDS yet)
    /// leaves the padded spaces in place.
    pub fn set_ps(&mut self, f: u16, ps: &[u8; 8]) {
        if ps_name(ps).is_empty() {
            return;
        }
        if let Some(i) = (0..self.n as usize).find(|&i| self.freq[i] == f) {
            self.ps[i] = *ps;
        }
    }

    pub fn at(&self, i: u8) -> Option<(u16, u8, u8)> {
        let i = i as usize;
        (i < self.n as usize).then_some((self.freq[i], self.rssi[i], self.snr[i]))
    }
}

/// The scan's phases: ready (start on the next tick), seeking through the band, done.
const READY: u8 = 0;
const SEEKING: u8 = 1;
const DONE: u8 = 2;
/// The receiver landed; wait for its RDS name before moving on.
const DWELL: u8 = 3;
/// 1.2 s: about six RDS reports at the receiver's five a second, enough for a Program Service name.
const RDS_MS: u32 = 1_200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FmScan {
    pub sel: u8,
    pub top: u8,
    pub state: u8,
    /// The station a BACK returns to.
    pub origin: u16,
    /// The station the last seek started from; a landing equal to it means the band ended.
    pub last: u16,
    /// When the RDS dwell began (ms).
    pub at: u32,
}

/// Opening the scan from the FM page: clear the old list and start on the next tick, when the receiver has
/// had a tick to enter FM.
pub fn open(app: &mut App) -> crate::Screen {
    app.fm_found.clear();
    app.send_si_opts_wide(true); // 问卷 1（超级烤猪）：扫台要扫 64-108 全段，不止区域广播段
    crate::Screen::FmScan(FmScan { sel: 0, top: 0, state: READY, origin: app.fm_freq(), last: 0, at: 0 })
}


impl FmScan {
    fn with(self, app: &mut App, sel: u8, top: u8, state: u8, last: u16, at: u32) {
        app.screen = crate::Screen::FmScan(FmScan { sel, top, state, last, at, ..self });
    }

    /// The selected station, if any.
    fn selected(self, app: &App) -> Option<u16> {
        app.fm_found.at(self.sel).map(|(f, ..)| f)
    }

    /// Stop the seek and put the dial back at the station the scan began on.
    fn stop(self, app: &mut App) {
        if app.radio.fm_seek_at.is_some() {
            app.fm_seek_stop();
        }
        app.fm_set(self.origin);
    }

    /// 反馈 4: the found stations as channels in a zone of their own ("FM扫描"), so the list outlives the power
    /// cycle and a station is reached by number from the browser afterwards. The zone is made now; its channels
    /// go through the store's queue.
    fn save_list(self, app: &mut App, store: &impl ChannelStore) {
        let n = app.fm_found.n;
        if n == 0 {
            return app.show_toast(b"FM", "没有可保存的台".as_bytes(), false);
        }
        let d = store.data();
        if !d.request(Op::NewZone) {
            return app.show_toast(b"FM", "区域已满，存不下".as_bytes(), false);
        }
        let z = store.zones().saturating_sub(1);
        let mut zn = crate::chan::Name::new();
        zn.set("FM扫描".as_bytes());
        d.request(Op::RenameZone(z, zn));
        let mut num = store.free_num(0).unwrap_or(MAX_CHANNELS);
        let mut saved = 0u16;
        let mut full = false;
        for i in 0..n as usize {
            while num < MAX_CHANNELS && store.get(num).is_some() {
                num += 1;
            }
            if num >= MAX_CHANNELS {
                full = true;
                break;
            }
            let f10k = app.fm_found.freq[i];
            let f = f10k as u32 * 100; // 10 kHz units to the 10 Hz ones channels keep
            let b = &BANDS[band_near(f)];
            let cfg = SlotCfg { mode: b.mode, narrow: mode_narrow(b.mode), step: b.step, busy: app.set.busy_default as u8, squelch: SQ_GLOBAL, ..DEFAULT_CFG };
            let mut ch = Channel { num, zone: z, rx: f, name: [0; 16], cfg, flags: 0, tones: 0 };
            let mut nm = Buf::<24>::new();
            let ps = app.fm_found.ps[i];
            let name = ps_name(&ps);
            if name.is_empty() {
                nm.push(b"FM ");
                fm_mhz(f10k, &mut nm);
            } else {
                nm.set(name);
            }
            ch.set_name(nm.as_bytes());
            if !store.queue_write(ChanWrite::Put { ch, from: None }) {
                full = true;
                break;
            }
            saved += 1;
            num += 1;
        }
        if saved == 0 {
            return app.show_toast(b"FM", "没有存下：区域或编号已满".as_bytes(), false);
        }
        let mut l = Buf::<32>::new();
        let _ = uwrite!(l, "已存 {} 个台到「FM扫描」", saved);
        app.show_toast(b"FM", l.as_bytes(), false);
        if full {
            app.show_toast(b"FM", "编号或区域已满，只存了前面这些".as_bytes(), false);
        }
    }

    /// OK: stop a running scan and tune the selected station, or tune it on the completed list.
    fn play(self, app: &mut App) {
        if self.state == SEEKING || self.state == DWELL {
            self.stop(app);
        }
        let Some(f) = self.selected(app) else { return };
        app.fm_set(f);
        let mut t = Buf::<8>::new();
        fm_mhz(f, &mut t);
        app.screen = super::fm::open(app);
        app.show_toast(b"FM", t.as_bytes(), false);
    }

    /// One step of the scan state machine. A seek is started only after the previous one has landed; the
    /// receiver's report is read on the same tick, so no station is missed between steps.
    fn scan_tick(self, app: &mut App, live: &LiveAll) {
        match self.state {
            READY => {
                let (lo, hi) = crate::bcast::FM_PAGE_RANGE;
                if lo >= hi {
                    return self.with(app, 0, 0, DONE, lo, 0);
                }
                app.fm_found.clear();
                app.fm_set(lo);
                app.fm_retune(); // put the receiver on the band edge before the seek starts from it
                app.fm_seek(true);
                self.with(app, 0, 0, SEEKING, lo, 0);
            }
            SEEKING => {
                if app.radio.fm_seek_at.is_some() {
                    return;
                }
                let (lo, hi) = crate::bcast::FM_PAGE_RANGE;
                let f = app.fm_freq();
                // The receiver stayed where the seek began: it found nothing before the band edge (or the
                // seek timed out). Either way the automatic pass is over.
                if f <= self.last || !(lo..=hi).contains(&f) {
                    app.fm_set(self.last.min(hi).max(lo));
                    return self.with(app, self.sel, self.top, DONE, self.last, 0);
                }
                let (rssi, snr) = match live.mode {
                    ModeLive::Fm { rssi, snr, .. } if app.radio.fm_on => (rssi, snr),
                    _ => (0, 0),
                };
                if !app.fm_found.push(f, rssi, snr) {
                    return self.with(app, self.sel, self.top, DONE, self.last, 0);
                }
                let n = app.fm_found.n;
                let sel = n.saturating_sub(1);
                // Stay here for the RDS name; the next seek starts when the dwell ends.
                self.with(app, sel, self.top, DWELL, f, app.now);
            }
            DWELL => {
                if let ModeLive::Fm { freq, ps, .. } = live.mode {
                    if app.radio.fm_on && freq == self.last {
                        app.fm_found.set_ps(freq, &ps);
                    }
                }
                if app.now.wrapping_sub(self.at) < RDS_MS {
                    return;
                }
                let (_, hi) = crate::bcast::FM_PAGE_RANGE;
                if self.last >= hi || app.fm_found.n as usize >= MAX {
                    return self.with(app, self.sel, self.top, DONE, self.last, 0);
                }
                app.fm_seek(true);
                self.with(app, self.sel, self.top, SEEKING, self.last, 0);
            }
            _ => {}
        }
    }

    fn move_sel(self, app: &mut App, d: i32) {
        let n = app.fm_found.n as u16;
        if n == 0 {
            return;
        }
        let cur = Cursor { sel: self.sel as u16, top: self.top as u16 }.step(d, n, VIS, &|_| true);
        self.with(app, cur.sel as u8, cur.top as u8, self.state, self.last, self.at);
    }
}

impl View for FmScan {
    fn name(self) -> &'static str {
        "FM扫台"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set("FM扫台".as_bytes());
    }

    fn timeout(self) -> Option<u32> {
        // Scanning is a deliberate, short operation; do not send the user home while it runs.
        None
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => self.move_sel(app, if e.key == Key::Up { -1 } else { 1 }),
            (Key::Menu, Short) => self.play(app),
            // 反馈 4: the whole list saved as channels in a zone of its own.
            (Key::Star, Short) => self.save_list(app, store),
            (Key::Exit, Short) => {
                if self.state == SEEKING || self.state == DWELL {
                    self.stop(app);
                }
                app.send_si_opts_wide(false); // 退出扫台，把寻台波段还给区域广播段
                app.back();
            }
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        self.move_sel(app, d);
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        self.scan_tick(app, live);
    }

    fn ptt(self, app: &mut App, down: bool) {
        if down {
            if self.state == SEEKING || self.state == DWELL {
                self.stop(app);
            }
            super::nav::transmit(app);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let n = app.fm_found.n;
        app.new_page(lcd, Mix::new().h(&self.state).get());
        let mut right = Buf::<16>::new();
        match self.state {
            SEEKING | DWELL => right.set(b"scan"),
            _ => {
                let _ = uwrite!(right, "{}", n);
                right.push(" 个".as_bytes());
            }
        }
        app.list_head(lcd, "自动扫台".as_bytes(), right.as_bytes());

        let cur = Cursor { sel: self.sel as u16, top: self.top as u16 };
        let rows = cur.rows(n as u16, VIS, &|_| true, |row, i| {
            let Some((f, rssi, snr)) = app.fm_found.at(i as u8) else { return };
            let mut freq = Buf::<12>::new();
            fm_mhz(f, &mut freq);
            freq.push(b" MHz");
            let mut sig = Buf::<8>::new();
            let _ = uwrite!(sig, "{}", rssi);
            let ps = app.fm_found.ps[i as usize];
            let name = ps_name(&ps);
            let mut sub = Buf::<32>::new();
            if name.is_empty() {
                if self.state == DWELL {
                    sub.set("RDS 读取中".as_bytes());
                } else {
                    sub.set("RDS —".as_bytes());
                }
                let _ = uwrite!(sub, " · 信噪比 {} dB", snr);
            } else {
                sub.set(name);
                let _ = uwrite!(sub, " · 信噪比 {} dB", snr);
            }
            let r = Row2 {
                title: freq.as_bytes(),
                right: sig.as_bytes(),
                sub: sub.as_bytes(),
                selected: i as u8 == self.sel,
                compact: true,
                ..Row2::default()
            };
            app.row2(lcd, row, &r);
        });
        app.rows_end(lcd, rows, VIS, ROW2C_H);
        app.list_cue(lcd, cur, n as u16, VIS, ROW2C_H, rows, &|_| true);

        if n == 0 && self.state == DONE {
            app.empty(lcd, "没有找到电台".as_bytes(), "换个位置或接天线再试".as_bytes());
            return;
        }
        let mut status = Buf::<48>::new();
        match self.state {
            SEEKING => {
                let (lo, hi) = crate::bcast::FM_PAGE_RANGE;
                let mut a = Buf::<8>::new();
                let mut b = Buf::<8>::new();
                fm_mhz(lo, &mut a);
                fm_mhz(hi, &mut b);
                status.set("扫描 ".as_bytes());
                status.push(a.as_bytes());
                status.push("–".as_bytes());
                status.push(b.as_bytes());
                status.push(" · 当前 ".as_bytes());
                let mut f = Buf::<8>::new();
                fm_mhz(app.fm_freq(), &mut f);
                status.push(f.as_bytes());
            }
            DWELL => {
                status.set("读取 RDS 台名 · 已找到 ".as_bytes());
                let _ = uwrite!(status, "{}", n);
                status.push(" 个".as_bytes());
            }
            _ => {
                let (lo, hi) = crate::bcast::FM_PAGE_RANGE;
                let mut a = Buf::<8>::new();
                let mut b = Buf::<8>::new();
                fm_mhz(lo, &mut a);
                fm_mhz(hi, &mut b);
                status.set("完成 ".as_bytes());
                status.push(a.as_bytes());
                status.push("–".as_bytes());
                status.push(b.as_bytes());
                status.push(" · ".as_bytes());
                let _ = uwrite!(status, "{}", n);
                status.push(" 个".as_bytes());
            }
        }
        if app.dirty(R_NOTE, Mix::new().h(status.as_bytes()).get()) {
            w::field(lcd, 8, 232, 242, 258, 254, status.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
        }
        let _ = cx;
    }

    fn hints(self, app: &App) -> Hints {
        if app.fm_found.n == 0 {
            Hints::new(&[("BACK", "返回")])
        } else if self.state == SEEKING || self.state == DWELL {
            Hints::new(&[("OK", "收听"), ("BACK", "停止")])
        } else {
            Hints::new(&[(ARROWS_UD, "选择"), ("OK", "收听"), ("*", "存台")])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Sample;
    use crate::Screen;

    /// 反馈 4: `*` on the found list makes one zone named ＂FM扫描＂ and puts every found station in it, with its
    /// RDS name (or "FM 100.5") and the band's mode.
    #[test]
    fn star_saves_the_found_stations_as_a_zone() {
        let mut app = crate::App::new(crate::tests::set(), crate::tests::alert());
        let Screen::FmScan(f) = open(&mut app) else { panic!("not the scan screen") };
        // open() clears the list, as a new scan does; the stations arrive after it.
        app.fm_found.push(10_050, 40, 12); // 100.5 MHz
        app.fm_found.push(8_790, 30, 8); // 87.9 MHz
        let mut ps = [b' '; 8];
        ps[..3].copy_from_slice(b"CBC");
        app.fm_found.set_ps(10_050, &ps);
        let store = Sample::new();
        let before = store.zones();
        f.save_list(&mut app, &store);
        assert_eq!(store.zones(), before + 1, "one new zone");
        assert_eq!(store.zone_name(before).unwrap().as_bytes(), "FM扫描".as_bytes());
        let saved: std::vec::Vec<_> = (0..crate::chan::MAX_CHANNELS).filter_map(|n| store.get(n)).filter(|c| c.zone == before).collect();
        assert_eq!(saved.len(), 2, "both stations saved");
        assert!(saved.iter().any(|c| c.name() == b"CBC"), "the RDS name kept");
        assert!(saved.iter().any(|c| c.rx == 10_050 * 100), "100.5 MHz in 10 Hz units");
        assert!(app.toast_up(), "the toast says how many were saved");
    }
}
