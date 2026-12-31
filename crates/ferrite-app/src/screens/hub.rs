//! 一级图形菜单：一页 12 格（3 列 × 4 行，对应话机键盘 1-9 / * / 0 / #），每格一个双色扁平徽章图标。
//!
//! 结构（Orjux 12 宫格）：
//! - 第 1 格「频道」收拢原来的 1 级菜单（快捷设置 9 行 + 0 更多），其余原九宫格顺延一格。
//! - 第 11 格「高级」由系统组（MENU 0 9 9）提出来，第 12 格「关于」由系统组（MENU 0 9 8）提出来。
//! - 短按 1-9、*、0、# 直接打开对应格；OK 打开当前选中格；长按该键运行格子的「技能」。
//! - 老的数字菜单路径（MENU 0 n …）仍由 groups 保持可用，长按 OK 仍可进旧的 9 行「更多」列表。
//! - 顶部状态栏沿用橘子系统统一规则（StatusBar::draw），本页只画 20..299 的内容区。

#[path = "hub_icons.rs"]
mod hub_icons;

use super::nav::Dest;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_core::part;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use hub_icons::{COLORS_BYTES, GLYPH_SIZE, MASK_BYTES};
#[cfg(not(target_os = "none"))]
use hub_icons::{HUB_COLORS, HUB_MASKS};

/// 一格打开什么。
#[derive(Clone, Copy)]
pub(crate) enum Area {
    /// 组 `g` 的第 `start` 行起 `n` 行（行号 1 起算；切片页还在，一级菜单不再用）。
    Rows(u8, u8, u8),
    /// 现成的屏。
    Go(Dest),
}

/// 长按一格运行的技能：复用长按数字快捷、或直接打开一个屏。
#[derive(Clone, Copy)]
pub(crate) enum Skill {
    None,
    /// 运行 `nav::shortcut` 的 0-9 快捷键。
    Shortcut(u8),
    /// 直接打开目的屏。
    Open(Dest),
}

/// 12 格：标签、短说明、打开什么。第 1 格「频道」，第 11 格「高级」，第 12 格「关于」。
pub(crate) const TILES: [(&str, &str, Area); 12] = [
    ("频道", "快捷设置", Area::Go(Dest::Quick)),
    ("扫描", "监视恢复", Area::Go(Dest::Group(1))),
    ("信道", "区域广播", Area::Go(Dest::Group(2))),
    ("工具", "频谱卫星", Area::Go(Dest::Group(3))),
    ("APRS", "台站信标", Area::Go(Dest::Group(5))),
    ("GPS", "位置时区", Area::Go(Dest::Group(6))),
    ("显示", "主题背光", Area::Go(Dest::Group(7))),
    ("发射", "超时呼号", Area::Go(Dest::Group(8))),
    ("系统", "按键链接", Area::Go(Dest::Group(9))),
    ("FT8", "数字通联", Area::Go(Dest::Ft8)),
    ("高级", "静噪校准", Area::Go(Dest::Sub(9, 9))),
    ("关于", "版本自检", Area::Go(Dest::About)),
];

/// 12 格对应的话机键盘键帽：3×4 正好是 1-9 / * / 0 / #。
pub(crate) const KEYS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#"];

/// 每格的长按技能（可自行增删；None 表示长按不做事）。
pub(crate) const SKILLS: [Skill; 12] = [
    Skill::Shortcut(0),        // 1 频道：回主页信道
    Skill::Open(Dest::Scan),   // 2 扫描：直接开扫描
    Skill::Open(Dest::Browse), // 3 信道：信道浏览
    Skill::Open(Dest::BandScope), // 4 工具：频谱
    Skill::Open(Dest::AprsMessages), // 5 APRS：报文
    Skill::Open(Dest::GpsPosition),  // 6 GPS：位置
    Skill::Open(Dest::Status),       // 7 显示：状态页
    Skill::Shortcut(2),              // 8 发射：循环功率
    Skill::Open(Dest::Status),       // 9 系统：状态页
    Skill::Open(Dest::Monitor),      // * FT8：监测解码
    Skill::Open(Dest::AdvSquelch),   // 0 高级：高级静噪
    Skill::Open(Dest::BatteryCal),   // # 关于：电池校准
];

const X0: i32 = 5;
const Y0: i32 = 22;
const TILE_W: i32 = 74;
const TILE_H: i32 = 64;
const GAP_X: i32 = 4;
const GAP_Y: i32 = 4;
const COLS: i32 = 3;
const CELLS: u8 = 12;
/// 每格图标徽章边长；24×24 字形居中，留 2 px 圆角边。
const BADGE_SIZE: i32 = 28;

/// 一级菜单：一页 12 格（`page` 留作键位状态，恒为 0）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hub {
    pub page: u8,
    pub cell: u8,
}

impl Hub {
    fn go(self, app: &mut App, cell: u8) {
        app.screen = Screen::Hub(Hub { page: 0, cell: cell % CELLS });
    }

    /// The chosen tile's index in [`TILES`].
    pub(crate) fn tile(self) -> u8 {
        self.cell % CELLS
    }

    fn open(app: &mut App, tile: u8) {
        match TILES[(tile as usize) % TILES.len()].2 {
            Area::Rows(..) => app.open(Dest::Section(tile)),
            Area::Go(d) => app.open(d),
        }
    }

    /// 长按格子：运行它的技能（默认调用 `nav::shortcut`，长按 * 的快捷菜单仍在 Home 上）。
    fn skill(app: &mut App, tile: u8, store: &impl ChannelStore) {
        match SKILLS[(tile as usize) % SKILLS.len()] {
            Skill::None => {}
            Skill::Shortcut(d) => super::nav::shortcut(app, d, store),
            Skill::Open(d) => app.open(d),
        }
    }

    fn corner(cell: u8) -> (i32, i32) {
        let (col, row) = (cell as i32 % COLS, cell as i32 / COLS);
        (X0 + col * (TILE_W + GAP_X), Y0 + row * (TILE_H + GAP_Y))
    }

    /// 28×28 Phosphor duotone 彩色徽章：底色用圆角块绘制，24×24 白色字形用 2bit 覆盖度混合。
    /// 图标数据放外置 SPI Flash 部件 `part::HUBICON`（12 色 RGB565 + 12×144 B 遮罩），不占 MCU 闪存。
    #[inline(never)]
    fn icon(lcd: &mut impl Panel, idx: usize, ox: i32, oy: i32) {
        let idx = idx % 12;
        #[cfg(not(target_os = "none"))]
        if !part::has_reader() {
            Self::draw_badge(lcd, HUB_COLORS[idx], &HUB_MASKS[idx], ox, oy);
            return;
        }
        let mut color = [0u8; 2];
        let mut mask = [0u8; 144];
        let good = part::ok(&part::HUBICON)
            && part::read_body(&part::HUBICON, (idx as u32) * 2, &mut color)
            && part::read_body(&part::HUBICON, COLORS_BYTES + (idx as u32) * MASK_BYTES, &mut mask);
        if good {
            Self::draw_badge(lcd, u16::from_le_bytes(color), &mask, ox, oy);
        } else {
            // 外置部件缺失（例如只刷了 btf 没装配套部件）时画占位圆角块，菜单仍可用。
            lcd.fill_r(ox, oy, BADGE_SIZE, BADGE_SIZE, 7, LINE);
        }
    }

    #[inline(never)]
    fn draw_badge(lcd: &mut impl Panel, color: u16, mask: &[u8; 144], ox: i32, oy: i32) {
        let badge = ferrite_ui::theme::map(color);
        let white = ferrite_ui::theme::map(0xFFFF);
        lcd.fill_r(ox, oy, BADGE_SIZE, BADGE_SIZE, 7, color);
        let off = (BADGE_SIZE - GLYPH_SIZE as i32) / 2;
        for row in 0..GLYPH_SIZE {
            let mut line = [white; GLYPH_SIZE];
            for (col, px) in line.iter_mut().enumerate() {
                let q = (mask[row * 6 + col / 4] >> ((col % 4) * 2)) & 3;
                *px = match q {
                    0 => badge,
                    3 => white,
                    _ => blend(badge, white, q * 0x55),
                };
            }
            let y = oy + off + row as i32;
            lcd.window(ox + off, y, ox + off + GLYPH_SIZE as i32 - 1, y);
            lcd.push_buf(&line);
        }
    }
}

/// 主机侧（模拟器/打包器）：生成外置 SPI 部件 `hub-icons.bin` 的 body。
#[cfg(not(target_os = "none"))]
pub fn icons_body() -> alloc::vec::Vec<u8> {
    hub_icons::body()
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

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let (col, row) = (self.cell % COLS as u8, self.cell / COLS as u8);
        match (e.key, e.press) {
            // 一页 12 格：上下在本列 4 格里绕，左右在同行 3 格里绕。
            (Key::Up, Short | Repeat) => self.go(app, ((row + 3) % 4) * COLS as u8 + col),
            (Key::Down, Short | Repeat) => self.go(app, ((row + 1) % 4) * COLS as u8 + col),
            (Key::Left, Short | Repeat) => self.go(app, row * COLS as u8 + (col + 2) % 3),
            (Key::Right, Short | Repeat) => self.go(app, row * COLS as u8 + (col + 1) % 3),
            // 话机键盘映射：1-9 → 1-9 格，* → 10 格，0 → 11 格，# → 12 格。
            (Key::Digit(d @ 1..=9), Short) => {
                app.screen = Screen::Hub(Hub { page: 0, cell: d - 1 });
                Self::open(app, d - 1);
            }
            (Key::Star, Short) => {
                app.screen = Screen::Hub(Hub { page: 0, cell: 9 });
                Self::open(app, 9);
            }
            (Key::Digit(0), Short) => {
                app.screen = Screen::Hub(Hub { page: 0, cell: 10 });
                Self::open(app, 10);
            }
            (Key::Hash, Short) => {
                app.screen = Screen::Hub(Hub { page: 0, cell: 11 });
                Self::open(app, 11);
            }
            // 长按同一键运行该格绑定的技能。
            (Key::Digit(d @ 1..=9), Long) => Self::skill(app, d - 1, store),
            (Key::Star, Long) => Self::skill(app, 9, store),
            (Key::Digit(0), Long) => Self::skill(app, 10, store),
            (Key::Hash, Long) => Self::skill(app, 11, store),
            (Key::Menu, Short) => Self::open(app, self.tile()),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let t = ((self.tile() as i32 + CELLS as i32 + d % CELLS as i32) % CELLS as i32) as u8;
        self.go(app, t);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
        // 页面只认「一级菜单」这一张，光标移动不重铺整页（否则每按一下都闪）。
        app.new_page(lcd, 0x4d45_4e55);
        let theme = app.set.theme;
        for i in 0..CELLS {
            let (x, y) = Self::corner(i);
            let on = i == self.cell;
            // 只重画变了的格：整页每秒都会被重画一次（时钟、电平都在动），12 格全铺就是一路白闪。
            // 每格占一个脏区（R_ROW 1-12；换屏时 App::page 会把它们清掉，所以进来第一帧一定全画）。
            if !app.dirty(R_ROW + i as usize, Mix::new().h(&on).h(&x).h(&y).h(&theme).get() | 2) {
                continue;
            }
            let (label, sub, _) = TILES[i as usize];
            let (bg, border, hi) = if on { (LINE, BLUE, BLUE) } else { (BG, LINE, TEXT) };
            lcd.frame_r(x, y, TILE_W, TILE_H, 4, border);
            lcd.fill_r(x + 3, y + 3, TILE_W - 6, TILE_H - 6, 2, bg);
            Self::icon(lcd, i as usize, x + (TILE_W - BADGE_SIZE) / 2, y + 3);
            // 键帽角标：1-9 / * / 0 / #
            lcd.text4(x + TILE_W - 12, y + 12, KEYS[i as usize].as_bytes(), &UI_12B, if on { BLUE } else { SUB }, bg);
            let lw = text4_width(label.as_bytes(), &UI_15B);
            let sw = text4_width(sub.as_bytes(), &UI_12);
            // 只画文字行框内，避免行框底色盖住图标底边和卡片下边框（实机/预览底部缺一块）。
            lcd.text4_rows(x + (TILE_W - lw) / 2, y + 48, label.as_bytes(), &UI_15B, hi, bg, y + 32, y + 50);
            lcd.text4_rows(x + (TILE_W - sw) / 2, y + 61, sub.as_bytes(), &UI_12, SUB, bg, y + 48, y + 62);
        }
    }

    fn hints(self, _: &App) -> Hints {
        Hints::new(&[(ARROWS_4, "选择"), ("1-9/*0#", "打开"), ("BACK", "返回")])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 12 宫格：3 列 × 4 行都落在 240×320 的内容区里，行标签与副标题放得下。
    #[cfg(not(target_os = "none"))]
    #[test]
    fn icon_part_layout_matches_builtin() {
        let b = icons_body();
        assert_eq!(b.len(), COLORS_BYTES as usize + 12 * MASK_BYTES as usize);
        assert_eq!(u16::from_le_bytes([b[0], b[1]]), HUB_COLORS[0]);
        assert_eq!(&b[COLORS_BYTES as usize..COLORS_BYTES as usize + MASK_BYTES as usize], &HUB_MASKS[0][..]);
    }

    #[test]
    fn tiles_fit_the_screen() {
        assert_eq!(TILES.len(), 12);
        assert_eq!(KEYS.len(), 12);
        assert_eq!(SKILLS.len(), 12);
        assert_eq!(HUB_COLORS.len(), 12);
        assert_eq!(HUB_MASKS.len(), 12);
        assert_eq!(HUB_MASKS[0].len(), GLYPH_SIZE * 6);
        assert_eq!(TILES[0].0, "频道");
        assert_eq!(TILES[10].0, "高级");
        assert_eq!(TILES[11].0, "关于");
        assert_eq!(KEYS[9], "*");
        assert_eq!(KEYS[10], "0");
        assert_eq!(KEYS[11], "#");
        let (x, y) = Hub::corner(11);
        assert!(X0 >= 4 && x + TILE_W <= 240 - 4, "columns fit the screen");
        assert!(Y0 >= 20 && y + TILE_H <= 294, "rows fit above the hint bar with breathing room");
        for (label, sub, _) in TILES.iter() {
            assert!(text4_width(label.as_bytes(), &UI_15B) <= TILE_W - 8, "{label}");
            assert!(text4_width(sub.as_bytes(), &UI_12) <= TILE_W - 8, "{sub}");
        }
    }
}
