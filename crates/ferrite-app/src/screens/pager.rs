//! BB 机实验页（工具 → BB 机实验）：POCSAG 寻呼的收发实验台。
//!
//! 一页看全：频率、速率、capcode 过滤、解码开关，以及最近听到的传呼（最新在上）。
//! OK 开/关解码，1 改频率，2 切速率，3 改 capcode，4 在寻呼频率上发一条测试寻呼，5 改它的正文，6 切相位，
//! 7 切编组（A/B/C/D，对应 POCSAG 两个功能位/子地址）；▲▼/旋钮翻列表，BACK 返回。
//! 真正的解码仍在现有的 POCSAG 链路（slot C，0 4 2），本页不新增 DSP。

use super::lists::{self, Cursor, Row2, ROW2C_H};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::Src;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// 一页六条传呼（25 px 紧凑两行）；下面是提示栏。
const ROWS: u16 = 6;
const LIST_Y: i32 = 118;
const BAND_Y: i32 = 42;
const BAND_H: i32 = 68;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pager {
    pub cur: Cursor,
    /// 本页替用户开了解码：BACK 时恢复原来的 APRS 模式。
    pub auto: bool,
}

impl Pager {
    pub fn new() -> Self {
        Pager { cur: Cursor::default(), auto: false }
    }

    /// 打开 BB 机实验：若 POCSAG 本来是关的，进页即开（BACK 时自动还原），打开就能看传呼。
    pub fn open(app: &mut App) -> Screen {
        let auto = !app.set.pocsag_on;
        if auto {
            app.set_pager(true);
        }
        Screen::Pager(Pager { cur: Cursor::default(), auto })
    }

    /// 只留 POCSAG 的传呼。
    fn keep(store: &impl ChannelStore) -> impl Fn(u16) -> bool + '_ {
        move |i| store.data().event(i).is_some_and(|e| e.src == Src::Pocsag)
    }

    fn refresh(self, app: &mut App, store: &impl ChannelStore) -> Cursor {
        let n = store.data().events();
        let k = Self::keep(store);
        let mut cur = self.cur;
        if !k(cur.sel) {
            cur = Cursor::first(n, &k);
        }
        cur = cur.shown(n, ROWS, &k);
        if cur != self.cur {
            app.screen = Screen::Pager(Pager { cur, ..self });
        }
        cur
    }
}

impl View for Pager {
    fn name(self) -> &'static str {
        "BB 机实验"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set("BB 机".as_bytes());
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let n = store.data().events();
        let k = Self::keep(store);
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => {
                let cur = self.cur.step(if e.key == Key::Up { -1 } else { 1 }, n, ROWS, &k);
                app.screen = Screen::Pager(Pager { cur, ..self });
            }
            // OK：开/关 POCSAG 解码（切 C 槽；关掉时恢复原来的 APRS 模式）
            (Key::Menu, Short) => {
                app.set_pager(!app.set.pocsag_on);
            }
            // 1：频率；2：速率；3：capcode
            (Key::Digit(1), Short) => super::entry::open_setting(app, super::entry::FreqSet::Pager),
            (Key::Digit(2), Short) => {
                app.set.pocsag_fast = (app.set.pocsag_fast + 1) % crate::settings::PAGER_SPEEDS.len() as u8;
                app.pager_retune();
                let mut b = Buf::<16>::new();
                let _ = uwrite!(b, "{} baud", app.pager_baud());
                app.show_toast("BB 机速率".as_bytes(), b.as_bytes(), false);
            }
            (Key::Digit(3), Short) => {
                // Orjux (Dec 12 2026): 从空开始 —— 按几下就是几位，不再把现值填满 7 位后按键写不进去
                app.text = Buf::new();
                app.open(crate::screens::nav::Dest::Text(super::text::TextFor::Capcode));
            }
            // 4：发一条测试寻呼（报告 2b）：地址码取本页的 capcode；默认正文用 7 位纯数字，数字机也能响，
            // 字符机同样收数字页（原来默认的 ORJUX TEST 是字母，只收数字的寻呼机会直接忽略，beta21 改掉）。
            (Key::Digit(4), Short) => {
                let text = if app.pager.n == 0 {
                    let mut t = [0u8; 40];
                    t[..7].copy_from_slice(b"1234567");
                    t
                } else {
                    app.pager.text
                };
                let n = (if app.pager.n == 0 { 7 } else { app.pager.n }).min(40);
                // Orjux (beta9): the 21-bit capcode is what a pager address is; a stored one over it (the cable
                // writes a plain number) must not fault the radio on a key press — clamp, and say so.
                let address = if app.set.pocsag_cap != 0 { (app.set.pocsag_cap as u32).min(0x1F_FFFF) } else { 1000000 };
                if app.set.pocsag_cap != 0 && app.set.pocsag_cap as u32 > 0x1F_FFFF {
                    app.show_toast("BB 机".as_bytes(), "地址超 2097151".as_bytes(), false);
                }
                // Orjux (beta19): 正文纯数字就按数字页，含字母按字符页；beta22: 编组 自动 时数字页用 A（功能码 0）、
                // 字符页用 D（功能码 3，字母机惯例）；手选 A/B/C/D 时功能码固定为 0/1/2/3，正文编码仍随正文。
                // beta7: 正文在这里（UI 任务）先编成空中符号：ASCII 加 SI 0x0F，汉字按 GB2312 区位码成对，
                // 结尾 EOT；不能在中断里查 gb.bin，所以不在 page_words 里转。
                let (body, bn, numeric) = ferrite_core::pocsagtx::encode_body(&text[..n as usize]);
                let function = match app.pager.group {
                    1 => 0, // A / sub-RIC A = 00
                    2 => 1, // B / sub-RIC B = 01
                    3 => 2, // C / sub-RIC C = 10
                    4 => 3, // D / sub-RIC D = 11
                    _ => if numeric { 0 } else { 3 },
                };
                app.pager.send = Some(ferrite_core::pocsagtx::Job::Page {
                    address,
                    function,
                    baud: app.pager_baud(),
                    text: body,
                    n: bn,
                    numeric,
                    invert: app.pager.phase,
                });
                // Orjux (Dec 12 2026): 先按发射计划判一次，发不出去就当场说清楚，不进发射流程（也就不会黑屏/重启）
                let slot = app.page_slot();
                let why = if ferrite_core::txplan::emergency(crate::screens::transmit::tx_freq(app, slot)) {
                    Some("应急频点")
                } else if app.set.callsign.as_bytes().is_empty() {
                    Some("未设置呼号")
                } else {
                    crate::screens::transmit::tx_block(app, slot).map(crate::screens::transmit::short)
                };
                if let Some(w) = why {
                    app.pager.send = None; // 排好了也撤掉：这条寻呼根本不发
                    app.show_toast("BB 机未发射".as_bytes(), w.as_bytes(), false);
                } else {
                    app.show_toast("BB 机".as_bytes(), "正在发射".as_bytes(), false);
                }
            }
            // 5：改正文（报告 2b）
            // Orjux (Dec 13 2026): text::open loads the body being edited; app.open opened the page on whatever the
            // last screen had left in the buffer.
            (Key::Digit(5), Short) => super::text::open(app, super::text::TextFor::PagerText, store),
            // 6 (beta21): the pager's 相位 (正/反 = 数据正反转); 反 sends the complement of standard POCSAG.
            (Key::Digit(6), Short) => {
                app.pager.phase = !app.pager.phase;
                app.show_toast("BB 机相位".as_bytes(), if app.pager.phase { "反".as_bytes() } else { "正".as_bytes() }, false);
            }
            // 7 (beta22): the pager's 编组 (POCSAG's 2 function bits = sub-RIC A/B/C/D). 自动 keeps the numeric=A /
            // alpha=D convention; A-D pin the function code 0-3 for a pager programmed to that group.
            (Key::Digit(7), Short) => {
                app.pager.group = (app.pager.group + 1) % 5;
                app.show_toast("BB 机编组".as_bytes(), app.pager.group_name().as_bytes(), false);
            }
            // #：完整的 POCSAG 设置页（频率、速率、地址码、只收有名地址）
            (Key::Hash, Short) => app.open(crate::screens::nav::Dest::Sub(4, 2)),
            (Key::Exit, Short) => {
                if self.auto && app.set.pocsag_on {
                    app.set_pager(false);
                }
                app.back();
            }
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let n = store.data().events();
        let k = Self::keep(store);
        let cur = self.cur.step(d, n, ROWS, &k);
        app.screen = Screen::Pager(Pager { cur, ..self });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.page(lcd, false);
        let data = cx.store.data();
        let n = data.events();
        let k = Self::keep(cx.store);
        let cur = self.refresh(app, cx.store);
        if !app.gate((self, cur, data.version(), cx.dev.clock_min, app.set.pocsag_on, app.set.pocsag_freq, app.set.pocsag_fast, app.set.pocsag_cap, app.pager.phase, app.pager.group)) {
            return;
        }

        // 标题：总数 + 只收
        let shown = (0..n).filter(|&i| k(i)).count();
        let mut left = Buf::<24>::new();
        let _ = uwrite!(left, "{} 条传呼", shown);
        app.list_head(lcd, left.as_bytes(), "POCSAG · 收发".as_bytes());

        // 频率 / 速率 / capcode / 解码
        let mut f = Buf::<16>::new();
        lists::mhz_text(app.set.pocsag_freq, &mut f);
        let mut cap = Buf::<12>::new();
        if app.set.pocsag_cap == 0 {
            cap.set("全部".as_bytes());
        } else {
            let _ = uwrite!(cap, "{}", app.set.pocsag_cap);
        }
        let mut l1 = Buf::<40>::new();
        // Orjux (Dec 12 2026): each line starts with the key that changes it (4 sends a page, 5 its text).
        let _ = uwrite!(l1, "1 频率 ");
        l1.push(f.as_bytes());
        let _ = uwrite!(l1, "  2 速率 {}", app.pager_baud());
        let mut l2 = Buf::<40>::new();
        let _ = uwrite!(l2, "3 地址 ");
        l2.push(cap.as_bytes());
        let _ = uwrite!(l2, "  OK 解码 {}", if app.set.pocsag_on { "开" } else { "关" });
        let mut l3 = Buf::<40>::new();
        let _ = uwrite!(l3, "4发 5正文 6相位{} 7编组{}", if app.pager.phase { "反" } else { "正" }, app.pager.group_name());
        if app.dirty(R_LINE, Mix::new().h(&l1).h(&l2).h(&l3).get()) {
            lcd.fill_r(8, BAND_Y, 224, BAND_H, 0, SURFACE);
            lcd.fill_r(8, BAND_Y + BAND_H - 1, 224, 1, 0, LINE);
            lcd.text4(12, BAND_Y + 17, l1.as_bytes(), &UI_12, TEXT, SURFACE);
            lcd.text4(12, BAND_Y + 37, l2.as_bytes(), &UI_12, TEXT, SURFACE);
            lcd.text4(12, BAND_Y + 57, l3.as_bytes(), &UI_12, TEXT, SURFACE);
        }

        // 最近传呼：最新在上，紧凑两行
        let rows = cur.rows(n, ROWS, &k, |row, i| {
            let Some(mut e) = data.event(i) else { return };
            crate::pager::page_named(data, &mut e);
            let mut title = Buf::<24>::new();
            if e.name.is_empty() {
                let _ = uwrite!(title, "{}", e.id);
            } else {
                title.set(e.name.as_bytes());
            }
            let mut time = Buf::<12>::new();
            lists::clock_text(cx.dev.clock_min, e.ago_s, &mut time);
            let mut baud = Buf::<8>::new();
            let _ = uwrite!(baud, "{}", e.x);
            let r = Row2 {
                tag: b"BB".as_slice(),
                title: title.as_bytes(),
                right: time.as_bytes(),
                sub: e.text.as_bytes(),
                sub_right: baud.as_bytes(),
                tag_w: 30,
                dot: e.unread,
                selected: i == cur.sel,
                compact: true,
                ..Row2::default()
            };
            if app.dirty(R_ROW + row, Mix::new().any(&r).get()) {
                let cue = app.cue();
                lists::row2(lcd, LIST_Y + row as i32 * ROW2C_H, &r, cue);
            }
        });
        let more = cur.more(n, ROWS, rows, &k);
        app.scroll_cue(lcd, (0, ROWS as usize), LIST_Y, ROWS as i32 * ROW2C_H, more, cur.top as u32, ROWS as u32, n as u32);
        if rows == 0 {
            app.empty(lcd, "还没有传呼".as_bytes(), "收不到就按 2 切 512 试，1 改频率".as_bytes());
        } else {
            app.drawn.hash[R_NOTE] = 0;
        }
    }

    fn hints(self, _app: &App) -> Hints {
        Hints::new(&[("4", "发射"), ("5", "正文"), ("BACK", "返回")])
    }
}
