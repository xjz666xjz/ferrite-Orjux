//! 合并页“定位”：把 APRS（组 5）与 GPS（组 6）放进一屏，◀▶ 切页签。
//!
//! 只做呈现：行仍然由 `groups` 的表给出，改值、打开、MENU 编号全部走原来的路径。

use super::groups::{turn_path, Group};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;

/// The two pages: the group they show and the name on the tab.
const TABS: [(u8, &str); 2] = [(5, "APRS"), (6, "GPS")];

/// 定位：APRS 与 GPS 合在一屏，两个页签。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Locate {
    pub tab: u8,
    pub row: u8,
}

impl Locate {
    fn group(self) -> Group {
        Group { g: TABS[(self.tab as usize) % TABS.len()].0, sub: 0, row: self.row }
    }

    fn set(self, app: &mut App, tab: u8, row: u8) {
        let tab = tab % TABS.len() as u8;
        let n = super::groups::items(self.group().g, 0).len() as u8;
        app.screen = Screen::Locate(Locate { tab, row: row % n.max(1) });
    }
}

impl View for Locate {
    fn name(self) -> &'static str {
        "Locate"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set("定位".as_bytes());
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        match (e.key, e.press) {
            (Key::Up, Short | Repeat) => {
                let g = self.group();
                let n = g.items().len() as u8;
                self.set(app, self.tab, (self.row + n - 1) % n);
            }
            (Key::Down, Short | Repeat) => {
                let g = self.group();
                let n = g.items().len() as u8;
                self.set(app, self.tab, (self.row + 1) % n);
            }
            // ◀▶ 切页签（这里不是旋钮）。
            (Key::Left, Short | Repeat) => self.set(app, self.tab + 1, self.row),
            (Key::Right, Short | Repeat) => self.set(app, self.tab + 1, self.row),
            (Key::Digit(d), Short) => {
                let g = self.group();
                if d >= 1 && d <= g.items().len() as u8 {
                    self.set(app, self.tab, d - 1);
                    g.open_item(app, d - 1, false);
                }
            }
            (Key::Menu, Short) => self.group().open_item(app, self.row, false),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let g = self.group();
        let (p, pl) = g.path(self.row);
        turn_path(app, &p[..pl], g.items()[self.row as usize].name(), d);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.new_page(lcd, Mix::new().h(&self.tab).h(&self.row).get());
        let g = self.group();
        // The tabs, above the rows.
        for (i, (_, name)) in TABS.iter().enumerate() {
            let on = i as u8 == self.tab;
            let x = 10 + 54 * i as i32;
            lcd.text4(x, 36, name.as_bytes(), if on { &UI_12B } else { &UI_12 }, if on { BLUE } else { SUB }, BG);
            if on {
                lcd.fill_r(x, 38, 46, 2, 0, BLUE);
            }
        }
        lcd.fill_r(64, 20, 1, 16, 0, LINE);
        for i in 0..g.items().len() {
            let (name, v, dot, grey) = g.row(app, cx.dev, cx.store, i as u8);
            let r = Row {
                num: Some(i as u8 + 1),
                name: name.as_bytes(),
                value: v.as_bytes(),
                dot,
                selected: i as u8 == self.row,
                grey,
            };
            app.menu_row(lcd, i, 42 + 23 * i as i32, 23, &r);
        }
        let (path, help) = g.help(app);
        app.help_note(lcd, 252, 44, help, path.as_bytes());
    }

    fn hints(self, _: &App) -> Hints {
        Hints::new(&[(ARROWS_LR, "页签"), ("旋钮", "修改"), ("OK", "打开"), ("BACK", "返回")])
    }
}

