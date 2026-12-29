//! 一级菜单：一页 9 格（3 行 × 3 列），每格就是一组（MENU 0 1 … 0 9 的整组，行号从 1 起、不再切片）。
//!
//! 九组收成九格：`解码与警报`（0 4）并进「工具」组的第 9 行（`0 3 9`），其余一组一格；FT8 单独一格放在
//! 右下，不再藏在「解码与警报」的第六行里。行号的 MENU 路径不变，老路径、存盘、快捷全部继承。
//! 每组页的行号就是组内编号，不会出现「从 3 开始」。

use super::nav::Dest;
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

/// 一格打开什么。
#[derive(Clone, Copy)]
pub(crate) enum Area {
    /// 组 `g` 的第 `start` 行起 `n` 行（行号 1 起算；切片页还在，一级菜单不再用）。
    Rows(u8, u8, u8),
    /// 现成的屏。
    Go(Dest),
}

/// 一格：大标签、下方的短说明、打开什么。九格就是八个整组加 FT8（不再藏在解码与警报里）。
pub(crate) const TILES: [(&str, &str, Area); 9] = [
    ("扫描", "监视恢复", Area::Go(Dest::Group(1))),
    ("信道", "区域广播", Area::Go(Dest::Group(2))),
    ("工具", "频谱卫星", Area::Go(Dest::Group(3))),
    ("APRS", "台站信标", Area::Go(Dest::Group(5))),
    ("GPS", "位置时区", Area::Go(Dest::Group(6))),
    ("显示", "主题背光", Area::Go(Dest::Group(7))),
    ("发射", "超时呼号", Area::Go(Dest::Group(8))),
    ("系统", "按键关于", Area::Go(Dest::Group(9))),
    // 右下角：FT8 直接进，不再走 MENU 0 3 9 6。
    ("FT8", "数字通联", Area::Go(Dest::Ft8)),
];

/// 每格的图标（[`Hub::icon`] 的种类）：扫描、信道、工具、APRS、GPS、显示、发射、系统、FT8 的频谱。
const ICON: [u8; 9] = [0, 1, 8, 4, 5, 10, 9, 14, 7];

const X0: i32 = 5;
const Y0: i32 = 22;
const TILE_W: i32 = 74;
const TILE_H: i32 = 84;
const GAP_X: i32 = 4;
const GAP_Y: i32 = 4;

/// 一级菜单：一页 9 格（`page` 留作键位状态，恒为 0）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hub {
    pub page: u8,
    pub cell: u8,
}

impl Hub {
    fn go(self, app: &mut App, cell: u8) {
        app.screen = Screen::Hub(Hub { page: 0, cell: cell % 9 });
    }

    /// The chosen tile's index in [`TILES`].
    pub(crate) fn tile(self) -> u8 {
        self.cell % 9
    }

    fn open(app: &mut App, tile: u8) {
        match TILES[(tile as usize) % TILES.len()].2 {
            Area::Rows(..) => app.open(Dest::Section(tile)),
            Area::Go(d) => app.open(d),
        }
    }

    fn corner(cell: u8) -> (i32, i32) {
        let (col, row) = (cell as i32 % 3, cell as i32 / 3);
        (X0 + col * (TILE_W + GAP_X), Y0 + row * (TILE_H + GAP_Y))
    }

    /// 20×20 像素图标：和 12px 点阵字同一手感，方块拼出来。
    fn icon(lcd: &mut impl Panel, kind: u8, ox: i32, oy: i32, c: u16) {
        match kind {
            // 扫描：三道升高的竖条。
            0 => {
                for i in 0..3 {
                    let h = 6 + 4 * i;
                    lcd.fill_r(ox + 3 + 5 * i, oy + 18 - h, 3, h, 0, c);
                }
            }
            // 信道：列表，第一行选中。
            1 => {
                lcd.fill_r(ox + 2, oy + 3, 16, 3, 1, c);
                for i in 0..2 {
                    lcd.fill_r(ox + 2, oy + 9 + 6 * i, 3, 3, 0, c);
                    lcd.fill_r(ox + 7, oy + 9 + 6 * i, 10 - 3 * i, 2, 0, c);
                }
            }
            // 区域：田字格。
            2 => {
                lcd.frame_r(ox + 1, oy + 1, 18, 18, 2, c);
                lcd.fill_r(ox + 9, oy + 1, 1, 18, 0, c);
                lcd.fill_r(ox + 1, oy + 9, 18, 1, 0, c);
            }
            // 哑音：两条声波。
            3 => {
                for i in 0..2 {
                    let y = oy + 6 + 7 * i;
                    lcd.fill_r(ox + 1, y + 2, 2, 2, 0, c);
                    lcd.fill_r(ox + 5, y, 2, 6, 0, c);
                    lcd.fill_r(ox + 9, y + 1, 2, 4, 0, c);
                    lcd.fill_r(ox + 13, y + 2, 2, 2, 0, c);
                }
            }
            // APRS：三个点连成一条航线。
            4 => {
                lcd.line(ox + 4, oy + 15, ox + 10, oy + 4, c);
                lcd.line(ox + 10, oy + 4, ox + 16, oy + 15, c);
                for (x, y) in [(2, 13), (8, 2), (14, 13)] {
                    lcd.fill_r(ox + x, oy + y, 4, 4, 2, c);
                }
            }
            // GPS：准星与四个角点。
            5 => {
                lcd.fill_r(ox + 9, oy + 2, 2, 16, 0, c);
                lcd.fill_r(ox + 2, oy + 9, 16, 2, 0, c);
                for (x, y) in [(1, 1), (15, 1), (1, 15), (15, 15)] {
                    lcd.fill_r(ox + x, oy + y, 4, 3, 0, c);
                }
            }
            // 解码：铃铛。
            6 => {
                for i in 0..4 {
                    lcd.fill_r(ox + 7 - i, oy + 3 + 3 * i, 6 + 2 * i, 2, 0, c);
                }
                lcd.fill_r(ox + 2, oy + 15, 16, 2, 0, c);
                lcd.fill_r(ox + 9, oy + 18, 3, 2, 0, c);
            }
            // 频谱：五根高低柱。
            7 => {
                let h = [5, 9, 13, 7, 11];
                for i in 0..5 {
                    lcd.fill_r(ox + 2 + 4 * i, oy + 18 - h[i as usize], 3, h[i as usize], 0, c);
                }
            }
            // 工具：一把斜扳手。
            8 => {
                lcd.line(ox + 4, oy + 16, ox + 14, oy + 4, c);
                lcd.fill_r(ox + 2, oy + 15, 5, 5, 2, c);
                lcd.fill_r(ox + 13, oy + 1, 6, 6, 2, c);
            }
            // 发射：天线加两侧短波。
            9 => {
                lcd.fill_r(ox + 9, oy + 3, 2, 15, 0, c);
                lcd.line(ox + 9, oy + 18, ox + 4, oy + 20, c);
                lcd.line(ox + 10, oy + 18, ox + 16, oy + 20, c);
                for i in 0..3 {
                    let d = 4 + 3 * i;
                    lcd.fill_r(ox + 10 - d, oy + 5 + i, 1, 6 - 2 * i, 0, c);
                    lcd.fill_r(ox + 10 + d, oy + 5 + i, 1, 6 - 2 * i, 0, c);
                }
            }
            // 显示：一台显示器。
            10 => {
                lcd.frame_r(ox + 1, oy + 2, 18, 14, 2, c);
                lcd.fill_r(ox + 4, oy + 5, 8, 2, 0, c);
                lcd.fill_r(ox + 4, oy + 9, 12, 2, 0, c);
                lcd.fill_r(ox + 4, oy + 18, 12, 1, 0, c);
            }
            // 声音：喇叭锥加两道声波。
            11 => {
                lcd.fill_r(ox + 1, oy + 7, 4, 6, 0, c);
                lcd.fill_r(ox + 5, oy + 5, 5, 10, 0, c);
                lcd.fill_r(ox + 5, oy + 3, 2, 2, 0, c);
                lcd.fill_r(ox + 5, oy + 15, 2, 2, 0, c);
                lcd.fill_r(ox + 13, oy + 6, 1, 8, 0, c);
                lcd.fill_r(ox + 16, oy + 4, 1, 12, 0, c);
            }
            // 按键：键盘格子。
            12 => {
                for r in 0..3 {
                    for k in 0..3 {
                        lcd.fill_r(ox + 2 + 6 * k, oy + 3 + 6 * r, 4, 4, 1, c);
                    }
                }
            }
            // 射频：方波加一根天线。
            13 => {
                lcd.fill_r(ox + 1, oy + 4, 4, 11, 0, c);
                lcd.fill_r(ox + 5, oy + 4, 4, 3, 0, c);
                lcd.fill_r(ox + 5, oy + 12, 4, 3, 0, c);
                lcd.fill_r(ox + 9, oy + 4, 4, 11, 0, c);
                lcd.fill_r(ox + 16, oy + 5, 1, 12, 0, c);
            }
            // 系统：齿轮。
            14 => {
                lcd.frame_r(ox + 4, oy + 4, 12, 12, 6, c);
                lcd.fill_r(ox + 8, oy, 4, 4, 0, c);
                lcd.fill_r(ox + 8, oy + 16, 4, 4, 0, c);
                lcd.fill_r(ox, oy + 8, 4, 4, 0, c);
                lcd.fill_r(ox + 16, oy + 8, 4, 4, 0, c);
            }
            // 时钟：表盘加指针。
            _ => {
                lcd.frame_r(ox + 2, oy + 2, 16, 16, 7, c);
                lcd.fill_r(ox + 9, oy + 8, 2, 2, 0, c);
                lcd.fill_r(ox + 9, oy + 5, 2, 4, 0, c);
                lcd.fill_r(ox + 10, oy + 9, 5, 2, 0, c);
            }
        }
    }
}

impl View for Hub {
    fn name(self) -> &'static str {
        "Menu"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set("菜单".as_bytes());
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        let (col, row) = (self.cell % 3, self.cell / 3);
        match (e.key, e.press) {
            // 一页九格：上下在本列三格里绕，左右在同行三格里绕。
            (Key::Up, Short | Repeat) => self.go(app, ((row + 2) % 3) * 3 + col),
            (Key::Down, Short | Repeat) => self.go(app, ((row + 1) % 3) * 3 + col),
            (Key::Left, Short | Repeat) => self.go(app, row * 3 + (col + 2) % 3),
            (Key::Right, Short | Repeat) => self.go(app, row * 3 + (col + 1) % 3),
            // 数字 1-9：选这一格并进去。
            (Key::Digit(d), Short) if d >= 1 && d <= 9 => {
                app.screen = Screen::Hub(Hub { page: 0, cell: d - 1 });
                Self::open(app, d - 1);
            }
            (Key::Menu, Short) => Self::open(app, self.tile()),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let t = ((self.tile() as i32 + 9 + d % 9) % 9) as u8;
        self.go(app, t);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
        // 页面只认「一级菜单」这一张，光标移动不重铺整页（否则每按一下都闪）。
        app.new_page(lcd, 0x4d45_4e55);
        for i in 0..9u8 {
            let (x, y) = Self::corner(i);
            let on = i == self.cell;
            // 只重画变了的格：整页每秒都会被重画一次（时钟、电平都在动），九格全铺就是一路白闪。
            // 每格占一个脏区（R_ROW 1-9；换屏时 App::page 会把它们清掉，所以进来第一帧一定全画）。
            if !app.dirty(R_ROW + i as usize, Mix::new().h(&on).h(&x).h(&y).get() | 2) {
                continue;
            }
            let (label, sub, _) = TILES[i as usize];
            if on {
                lcd.frame_r(x, y, TILE_W, TILE_H, 4, BLUE);
                lcd.fill_r(x + 3, y + 3, TILE_W - 6, TILE_H - 6, 2, LINE);
            } else {
                lcd.frame_r(x, y, TILE_W, TILE_H, 4, LINE);
                // 未选中：把上一帧的高亮底擦成背景（整页不再重铺，只能自己擦）。
                lcd.fill_r(x + 3, y + 3, TILE_W - 6, TILE_H - 6, 2, BG);
            }
            Self::icon(lcd, ICON[i as usize], x + 8, y + 8, if on { TEXT } else { SUB });
            let bg = if on { LINE } else { BG };
            lcd.text4(x + 7, y + 38, label.as_bytes(), &UI_15B, if on { BLUE } else { TEXT }, bg);
            lcd.text4(x + 7, y + 60, sub.as_bytes(), &UI_12, SUB, bg);
        }
    }

    fn hints(self, _: &App) -> Hints {
        Hints::new(&[(ARROWS_4, "选择"), ("1-9/OK", "打开"), ("BACK", "返回")])
    }
}
