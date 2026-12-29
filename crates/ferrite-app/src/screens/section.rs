//! 切片页：一格里某组的连续若干行（行号保持组内原编号，MENU 路径不变）。
//!
//! 只做呈现与转发：改值走 [`super::groups::turn_path`]，打开走 [`super::groups::Group::open_item`]。

use super::groups::{items, turn_path, Group};
use super::hub::{Area, TILES};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_ui::panel::Panel;
use ferrite_ui::widgets::Row;
use ferrite_ui::text::Buf;

/// 一格的内容：第 `tile` 格，光标的行是组内的第 `row` 行（0 起算，和 `groups` 的行一样）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Section {
    pub tile: u8,
    pub row: u8,
}

impl Section {
    fn area(self) -> (u8, u8, u8) {
        match TILES[(self.tile as usize) % TILES.len()].2 {
            Area::Rows(g, s, n) => (g, s, n),
            Area::Go(_) => (1, 1, 6),
        }
    }

    fn group(self, abs: u8) -> Group {
        Group { g: self.area().0, sub: 0, row: abs }
    }

    /// 本格的 0 起算行范围：起点与终点（含）。
    fn bounds(self) -> (u8, u8) {
        let (_, s, n) = self.area();
        (s.saturating_sub(1), s - 1 + n - 1)
    }

    fn set(self, app: &mut App, abs: u8) {
        let (lo, hi) = self.bounds();
        let i = abs.clamp(lo, hi);
        app.screen = Screen::Section(Section { row: i, ..self });
    }
}

impl View for Section {
    fn name(self) -> &'static str {
        "Section"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(TILES[(self.tile as usize) % TILES.len()].0.as_bytes());
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        let (lo, hi) = self.bounds();
        let (_, _s, n) = self.area();
        match (e.key, e.press) {
            (Key::Up, Short | Repeat) => self.set(app, if self.row <= lo { hi } else { self.row - 1 }),
            (Key::Down, Short | Repeat) => self.set(app, if self.row >= hi { lo } else { self.row + 1 }),
            (Key::Menu, Short) => self.group(self.row).open_item(app, self.row, false),
            (Key::Digit(d), Short) if d >= 1 && d <= n => {
                let abs = lo + d - 1;
                self.set(app, abs);
                self.group(abs).open_item(app, abs, false);
            }
            (Key::Hash, Short) => app.show_toast(b"Reset", b"", false),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let (g, _, _) = self.area();
        let (p, pl) = self.group(self.row).path(self.row);
        turn_path(app, &p[..pl], items(g, 0)[self.row as usize].name(), d);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.new_page(lcd, Mix::new().h(&self.tile).h(&self.row).get());
        let (_, s, n) = self.area();
        for k in 0..n {
            let abs = s - 1 + k;
            let (name, v, dot, grey) = self.group(abs).row(app, cx.dev, cx.store, abs);
            let r = Row {
                num: Some(abs + 1),
                name: name.as_bytes(),
                value: v.as_bytes(),
                dot,
                selected: abs == self.row,
                grey,
            };
            app.menu_row(lcd, k as usize, 23 + 25 * k as i32, 25, &r);
        }
        let (path, help) = self.group(self.row).help(app);
        app.help_note(lcd, 252, 44, help, path.as_bytes());
    }

    fn hints(self, app: &App) -> Hints {
        if app.set_undo.is_some() || app.undo.is_some() {
            Hints::new(&[("旋钮", "修改"), ("*", "撤销"), ("BACK", "返回")])
        } else {
            Hints::new(&[("旋钮", "修改"), ("OK", "打开"), ("BACK", "返回")])
        }
    }
}
