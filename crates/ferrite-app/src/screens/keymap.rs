//! 按键功能（MENU 0 9 1 4）：移植原厂“可自定义按键”的做法，十二行：长按 1~0、SIDE1/SIDE2 短按。
//!
//! 每行左边是键，右边是它现在的功能；▲▼ 选行，`OK` 打开竖排功能表（编号 01…25，▲▼ 或输数字跳转，OK 选定），
//! 旋钮或 ◀▶ 仍可逐项换，`#` 把这一行恢复默认，长按 `#` 全部恢复默认。
//! 改了就存（[`Settings::keymap`](crate::settings::Settings)，0 = 出厂默认）。
//!
//! 只能在侧键上选“发射”：它是按住即发，由 [`App::key_down`] 直接驱动；数字键的短按要输频率，侧键的长按是
//! 监听与频率计，都不让映射。

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keymap::ACTIONS;
use crate::keys::{KeyEvent, Press};
use crate::App;
use ferrite_core::keys::Key;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Keymap {
    pub row: u8,
    /// 功能选择列表：0 关闭，1…25 光标所在编号（01 默认，02…25 见 [`ACTIONS`]）。
    pub pick: u8,
    /// 正在输入的第一位数字（0 没有），两位编号的第二位一到就跳。
    pub num: u8,
    /// 上一位数字按下的时刻（毫秒的低 16 位）：800 ms 内没有第二位，就按一位数跳。
    pub at: u16,
}

/// 功能表的一行：01 是默认，02… 是 [`ACTIONS`]。
const PICK_ROWS: u8 = 1 + crate::keymap::ACTIONS.len() as u8;
/// 一位数输入等第二位的时间。
const NUM_WAIT_MS: u32 = 800;

/// 十二行：0..=9 长按数字（名字用 `1..0`，和机身上的丝印一致），10/11 两个侧键。
const ROWS: u8 = 14;
const PICK_VISIBLE: u8 = 14;

impl Keymap {
    /// 功能选择列表的键：▲▼/旋钮移动，数字输两位编号（800 ms 内只有一位就按一位数），OK 选定，BACK 返回。
    fn pick_key(self, app: &mut App, e: KeyEvent) {
        use Press::*;
        let mut cur = self.pick.min(PICK_ROWS).max(1);
        match (e.key, e.press) {
            (Key::Exit, Short) => {
                app.screen = crate::Screen::Keymap(Keymap { pick: 0, num: 0, at: 0, ..self });
                return;
            }
            (Key::Up, Short | Repeat) => cur = if cur == 1 { PICK_ROWS } else { cur - 1 },
            (Key::Down, Short | Repeat) => cur = if cur == PICK_ROWS { 1 } else { cur + 1 },
            (Key::Left, Short | Repeat) => cur = cur.saturating_sub(10).max(1),
            (Key::Right, Short | Repeat) => cur = (cur + 10).min(PICK_ROWS),
            (Key::Digit(d), Short) => {
                let mut n = d;
                if self.num != 0 {
                    let v = self.num * 10 + d;
                    if v >= 1 && v <= PICK_ROWS {
                        n = 0;
                        cur = v;
                    }
                }
                app.screen = crate::Screen::Keymap(Keymap { pick: cur, num: n, at: app.now as u16, ..self });
                return;
            }
            (Key::Menu, Short) => {
                let id = cur - 1;
                if crate::keymap::is_ptt(id) && self.row < 10 {
                    app.show_toast("数字键".as_bytes(), "不能选发射".as_bytes(), false);
                    return;
                }
                Self::assign(app, self.row, id);
                app.show_toast(Self::label(app, self.row).as_bytes(), if id == 0 { "默认".as_bytes() } else { crate::keymap::name(id).as_bytes() }, false);
                let row = if Self::side1_ptt(app) && matches!(self.row, 10 | 12) { 10 } else { self.row };
                app.screen = crate::Screen::Keymap(Keymap { row, pick: 0, num: 0, at: 0, ..self });
                return;
            }
            _ => return,
        }
        app.screen = crate::Screen::Keymap(Keymap { pick: cur, num: 0, at: 0, ..self });
    }

    /// 功能表：一屏十四行，选中项在列表里滚动，最后一页也铺满；编号 01…25。
    fn render_pick(self, app: &mut App, lcd: &mut impl Panel) {
        let cur = self.pick.min(PICK_ROWS).max(1);
        let top = Self::pick_top(cur);
        // 只有翻过一屏才清一次整页；移动光标只重画变化的两行，避免整页闪烁。
        if app.dirty(R_PICK, Mix::new().h(&0x72u8).h(&top).get()) {
            lcd.fill(0, 21, 240, 300 - 21, BG);
            app.forget(R_ROW, ROWS as usize);
            app.drawn.hash[R_ROW14] = 0;
        }
        let mut head = Buf::<24>::new();
        if self.num != 0 {
            let _ = uwrite!(head, "输入 {}…", self.num);
        } else {
            let _ = uwrite!(head, "选择功能 {}/{}", cur, PICK_ROWS);
        }
        if app.dirty(R_TOP, Mix::new().h(&0x71u8).h(&head).h(&cur).h(&self.num).get()) {
            w::field(lcd, 8, 224, 22, 40, 36, head.as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
            lcd.fill(0, 41, 240, 1, LINE);
        }
        for k in 0..PICK_VISIBLE {
            let n = top + k + 1;
            if n > PICK_ROWS {
                break;
            }
            let mut label = Buf::<20>::new();
            let _ = uwrite!(label, "{}{} ", n / 10, n % 10);
            let id = n - 1;
            label.push(if id == 0 { "默认".as_bytes() } else { crate::keymap::name(id).as_bytes() });
            let r = Row { num: None, name: label.as_bytes(), value: b"", dot: false, selected: n == cur, grey: false };
            Self::list_row(app, lcd, k as usize, 40 + 18 * k as i32, 18, &r);
        }
    }

    fn pick_top(cur: u8) -> u8 {
        PICK_ROWS.saturating_sub(PICK_VISIBLE).min(cur.saturating_sub(PICK_VISIBLE / 2))
    }

    /// 侧键一现在是不是 PTT 模式：短按或长按任一格选了「发射」。
    fn side1_ptt(app: &App) -> bool {
        crate::keymap::is_ptt(app.set.keymap[10]) || crate::keymap::is_ptt(app.set.keymap[12])
    }

    /// 页面上的行。侧键一 PTT 时只显示它一行，并把原「侧键一长按」隐藏；没有单独的 PTT 模式开关。
    fn rows(app: &App) -> [u8; ROWS as usize] {
        let mut r = [0u8; ROWS as usize];
        for (i, slot) in r.iter_mut().enumerate().take(10) {
            *slot = i as u8;
        }
        if Self::side1_ptt(app) {
            r[10] = 10;
            r[11] = 11;
            r[12] = 13;
            r[13] = u8::MAX;
        } else {
            r[10] = 10;
            r[11] = 11;
            r[12] = 12;
            r[13] = 13;
        }
        r
    }

    /// How many rows the page has: 13 with side 1 on PTT (the old side-1 long press is merged into its PTT row).
    fn count(app: &App) -> usize {
        if Self::side1_ptt(app) { 13 } else { ROWS as usize }
    }

    fn move_row(app: &App, row: u8, d: i32) -> u8 {
        let rows = Self::rows(app);
        let n = Self::count(app);
        let at = rows[..n].iter().position(|&r| r == row).unwrap_or(0) as i32;
        rows[(at + d).rem_euclid(n as i32) as usize]
    }

    fn assign(app: &mut App, row: u8, id: u8) {
        if row == 10 || row == 12 {
            if crate::keymap::is_ptt(id) {
                app.set.keymap[10] = id;
                app.set.keymap[12] = id;
            } else {
                app.set.keymap[Self::slot(row)] = id;
                let other = if row == 10 { 12 } else { 10 };
                if crate::keymap::is_ptt(app.set.keymap[other]) {
                    app.set.keymap[other] = 0;
                }
            }
        } else if let Some(k) = app.set.keymap.get_mut(Self::slot(row)) {
            *k = id;
        }
    }

    /// 行 → `keymap` 下标。0..=9 是机身上的丝印：第 1 行是长按 `1`，第 10 行是长按 `0`，中间依次；
    /// 11/12 是侧键二，13 是侧键二长按。
    pub(crate) fn slot(row: u8) -> usize {
        match row {
            0..=9 => ((row as usize) + 1) % 10,
            10..=13 => row as usize,
            _ => 10,
        }
    }

    fn label(app: &App, row: u8) -> Buf<20> {
        let mut b = Buf::<20>::new();
        match row {
            10 if Self::side1_ptt(app) => b.push("侧键一 PTT".as_bytes()),
            10 => b.push("侧键一 短按".as_bytes()),
            11 => b.push("侧键二 短按".as_bytes()),
            12 => b.push("侧键一 长按".as_bytes()),
            13 => b.push("侧键二 长按".as_bytes()),
            r => {
                b.push("长按 ".as_bytes());
                b.push(&[b'0' + (r + 1) % 10]);
            }
        }
        b
    }

    fn value(app: &App, row: u8) -> Buf<12> {
        let mut b = Buf::<12>::new();
        if row == 10 && Self::side1_ptt(app) {
            b.push("按住发射".as_bytes());
        } else {
            let id = app.set.keymap.get(Self::slot(row)).copied().unwrap_or(0);
            b.push(if id == 0 { "默认".as_bytes() } else { crate::keymap::name(id).as_bytes() });
        }
        b
    }

    /// 换这一行的功能：下一个（跳过数字键不能选的“发射”）。
    fn step(app: &mut App, row: u8, d: i32) {
        if row == 10 && Self::side1_ptt(app) {
            app.show_toast("侧键一".as_bytes(), "PTT 按住发射".as_bytes(), false);
            return;
        }
        let n = ACTIONS.len() as i32 + 1;
        let cur = app.set.keymap.get(Self::slot(row)).copied().unwrap_or(0) as i32;
        let mut id = (cur + d).rem_euclid(n);
        for _ in 0..n {
            if !(crate::keymap::is_ptt(id as u8) && row < 10) {
                break;
            }
            id = (id + d.signum()).rem_euclid(n);
        }
        Self::assign(app, row, id as u8);
        let row = if Self::side1_ptt(app) && matches!(row, 10 | 12) { 10 } else { row };
        app.screen = crate::Screen::Keymap(Keymap { row, pick: 0, num: 0, at: 0 });
        app.show_toast(Self::label(app, row).as_bytes(), Self::value(app, row).as_bytes(), false);
    }

    /// 第十四行用独立脏区：R_ROW + 13 会撞上 R_TOP，之前会造成表头反复重画和闪屏。
    fn list_row(app: &mut App, lcd: &mut impl Panel, i: usize, y: i32, h: i32, r: &Row) {
        let hash = Mix::new().h(&r.num).h(&r.name).h(&r.value).h(&r.dot).h(&r.selected).h(&r.grey).get();
        let region = if i >= 13 { R_ROW14 } else { R_ROW + i };
        if app.dirty(region, hash) {
            w::list_row(lcd, y, h, r, app.cue(), true);
        }
    }
}
impl View for Keymap {
    fn name(self) -> &'static str {
        "Keymap"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set("快捷键".as_bytes());
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        if self.pick != 0 {
            self.pick_key(app, e);
            return;
        }
        match (e.key, e.press) {
            (Key::Exit, Press::Short) => app.back(),
            // OK 打开功能选择；侧键一的 PTT 行也走这里，选别的功能就离开 PTT。
            (Key::Menu, Press::Short) => {
                let id = app.set.keymap.get(Self::slot(self.row)).copied().unwrap_or(0);
                app.screen = crate::Screen::Keymap(Keymap { pick: id as u8 + 1, num: 0, at: 0, ..self });
            }
            // 全部恢复默认挪到长按 #（长按 OK 要留给功能选择）。
            (Key::Hash, Press::Long) => {
                let row = if (self.row == 10 || self.row == 12) && Self::side1_ptt(app) { 10 } else { self.row };
                app.set.keymap = [0; 14];
                app.screen = crate::Screen::Keymap(Keymap { row, pick: 0, num: 0, at: 0 });
                app.show_toast("按键功能".as_bytes(), "全部恢复默认".as_bytes(), false);
            }
            (Key::Up | Key::Down, Press::Short | Press::Repeat) => {
                let d = if e.key == Key::Up { -1 } else { 1 };
                let row = Self::move_row(app, self.row, d);
                app.screen = crate::Screen::Keymap(Keymap { row, pick: 0, num: 0, at: 0 });
            }
            (Key::Left | Key::Right, Press::Short | Press::Repeat) => {
                Self::step(app, self.row, if e.key == Key::Right { 1 } else { -1 })
            }
            (Key::Hash, Press::Short) => {
                // The PTT row stands for both side-1 cells (short and long): a reset clears both, then shows
                // the short-press row again.
                if (self.row == 10 || self.row == 12) && Self::side1_ptt(app) {
                    app.set.keymap[10] = 0;
                    app.set.keymap[12] = 0;
                    app.screen = crate::Screen::Keymap(Keymap { row: 10, pick: 0, num: 0, at: 0 });
                    app.show_toast("侧键一".as_bytes(), "默认".as_bytes(), false);
                    return;
                }
                if let Some(k) = app.set.keymap.get_mut(Self::slot(self.row)) {
                    *k = 0;
                }
                app.show_toast(Self::label(app, self.row).as_bytes(), "默认".as_bytes(), false);
            }
            _ => {}
        }
        let _ = store;
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        Self::step(app, self.row, d);
    }

    fn tick(self, app: &mut App, _: &ferrite_core::msg::LiveAll) {
        if self.pick != 0 && self.num != 0 && ((app.now as u16).wrapping_sub(self.at) as u32) >= NUM_WAIT_MS {
            let n = self.num.min(PICK_ROWS);
            app.screen = crate::Screen::Keymap(Keymap { pick: n, num: 0, at: 0, ..self });
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        if self.pick != 0 {
            return self.render_pick(app, lcd);
        }
        if app.dirty(R_TOP, Mix::new().h(&0x70u8).h(&Self::side1_ptt(app)).get()) {
            w::field(lcd, 8, 224, 22, 40, 36, "数字长按 · 侧键功能".as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
            lcd.fill(0, 41, 240, 1, LINE);
        }
        let rows = Self::rows(app);
        let n = Self::count(app);
        for (i, &r) in rows[..n].iter().enumerate() {
            let label = Self::label(app, r);
            let value = Self::value(app, r);
            let row = Row { num: None, name: label.as_bytes(), value: value.as_bytes(), dot: false, selected: r == self.row, grey: false };
            Self::list_row(app, lcd, i, 40 + 18 * i as i32, 18, &row);
        }
        // The old PTT-mode row is gone: clear the last band when the list is one row shorter.
        if n < ROWS as usize {
            let row = Row { num: None, name: b"", value: b"", dot: false, selected: false, grey: false };
            Self::list_row(app, lcd, n, 40 + 18 * n as i32, 18, &row);
        }
    }

    fn hints(self, _: &App) -> Hints {
        if self.pick != 0 {
            Hints::new(&[("0-9", "编号"), ("OK", "选定"), ("BACK", "返回")])
        } else {
            Hints::new(&[(ARROWS_UD, "选择"), ("OK", "换功能"), ("BACK", "返回")])
        }
    }
}
