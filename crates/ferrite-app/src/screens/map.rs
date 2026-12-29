//! 离线地图（Orjux 0.9.13-beta3）：GPS → 地图。写频器把高德瓦片压成 2 bit/像素的包，写进外挂的后段
//! （16 MB 外挂 [`ferrite_core::layout::MAP`]，4 MB 外挂 [`ferrite_core::layout::MAP4`]，开机时按芯片容量
//! [`set_base`]）；这里按经纬度换算到包里的像素，一行行从 SPI 读出来直接推屏，再叠上开机以来的轨迹。
//! 没有包时只显示怎么装。◀▶▲▼ 平移（长按连发），＊缩小、＃放大，OK 回到自己，BACK 返回。
//!
//! 0.9.14-beta13 修了两处：地图区起点从来没定过（`set_base` 一处都没调），所以地图页永远停在「还没有离线
//! 地图」，方向键自然也移不动；以及没有 GPS 定位时（室内）中心是 `i32::MIN`，方向键减完还是 `i32::MIN`，
//! 一按就回到包中心——现在没定位就从包中心起平移。

use super::lists::{age_text, arrow, compass_name, cos10, dist_bearing, dist_text, isqrt, mhz_text, ring};
use super::shared::*;
use super::zones::NearList;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::Pos;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::map;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const R_MAP: usize = 8;
const MAP_TOP: i32 = w::SBAR_H;
const MAP_H: i32 = w::HINT_Y - MAP_TOP;
/// 一次方向键平移的屏幕像素（48 像 18% 屏宽，太细看不出动）。
const STEP: i32 = 64;
/// 缩放的上下限：-1（半像素抽样，视野两倍）到 +2（一个地图像素铺 4×4）。
const ZMIN: i8 = -1;
const ZMAX: i8 = 2;
/// 版本 1 的旧包：亮度四级灰的老配色（纸 → 浅苔 → 灰蓝 → 墨蓝）。
const LEVELS_V1: [u16; 4] = [0xFBBD, 0xDF1A, 0x9536, 0x3209];
/// 版本 2（0.9.14-beta22）：写频器按颜色分级，水是水蓝、草是浅绿、路和字是墨、其余是纸——不再是整幅一层苔绿。
/// 纸排第 3，因为擦除值 0xFF 就是它：大片空白不必下发，写包快好几倍。
const LEVELS_V2: [u16; 4] = [
    rgb565(0xA7, 0xCB, 0xEC),
    rgb565(0xC4, 0xDB, 0xA5),
    rgb565(0x3A, 0x40, 0x46),
    rgb565(0xF3, 0xEE, 0xDE),
];
const DOT: u16 = 0xF980; // 橙
const TRACK: u16 = 0xFD20;
/// 0.9.14-beta9：听到的 APRS 台站（青），和本机的橙点分得开。
const APR: u16 = 0x2D3F;

// ---- APRS 雷达地图（上游 pr418/main 的页面，按 Orjux 版式重画）----
const R_CX: i32 = 120;
const R_CY: i32 = 149;
const R_RAD: i32 = 97;
const R_TOP: i32 = 42;
const R_RIGHT: i32 = 232;
const R_MARKS: usize = 72;
/// 三档半径（0.1 单位）与一单位对应的 1e-7 度：km、mi、nmi。
const R_SPACING: [u16; 9] = [5, 10, 20, 30, 50, 100, 200, 300, 500];
const R_TENTH: [i64; 3] = [8993, 14473, 16655];
const R_UNITS: [&str; 3] = ["km", "mi", "nmi"];
const R_SHOW_BOTH: u8 = 0;
const R_SHOW_APRS: u8 = 1;
const R_SHOW_CHAN: u8 = 2;
const R_M_CHAN: u8 = 2;
const R_CHAN: u32 = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Map {
    /// 屏幕左上角的世界像素（包 zoom 下的 Web Mercator）；`i32::MIN` 表示还没定过，第一帧跟随定位。
    pub wx: i32,
    pub wy: i32,
    pub follow: bool,
    /// 缩放档（0 一像素对一像素，+1 放大一倍，-1 缩小一半）。
    pub zoom: i8,
    /// 0 我的离线地图（Orjux），1 上游 APRS 雷达地图；`0` 键在两页间切换。
    pub page: u8,
    /// APRS 页半径档：0 自动，1..=9 为 [`R_SPACING`] 的 0..=8 档。
    pub rzoom: u8,
    /// APRS 页显示：两者 / 仅 APRS / 仅信道。
    pub show: u8,
    /// APRS 页选中的对象：0 无；低 16 位呼号键或信道号 + 1，bit 16 是信道。
    pub sel: u32,
}

pub fn new() -> Screen {
    Screen::Map(Map { wx: i32::MIN, wy: i32::MIN, follow: true, zoom: 0, page: 0, rzoom: 0, show: R_SHOW_BOTH, sel: 0 })
}

/// 屏幕像素 → 包像素的倍率：`(mul, div)`，一个屏幕像素走 mul/div 个包像素。
fn scale(z: i8) -> (i32, i32) {
    if z >= 0 {
        (1, 1 << z as u32)
    } else {
        (1 << (-z) as u32, 1)
    }
}

/// 屏幕上从左上角数第 `d` 个像素（横或竖），对应包里从 `w` 起的第几个像素。
fn walk(w: i32, d: i32, (mul, div): (i32, i32)) -> i32 {
    w + d * mul / div
}

/// 视野在包像素里的宽、高。
fn span((mul, div): (i32, i32)) -> (i32, i32) {
    (walk(0, 240, (mul, div)), walk(0, MAP_H, (mul, div)))
}

/// 把左上角夹进包的网格里；包比视野还小时居中，免得满屏空白。
fn clamp(wx: i32, wy: i32, h: &map::Hdr, (mul, div): (i32, i32)) -> (i32, i32) {
    let (vw, vh) = span((mul, div));
    let (x0, y0) = (h.x0 * map::TILE, h.y0 * map::TILE);
    let (x1, y1) = (x0 + h.cols as i32 * map::TILE, y0 + h.rows as i32 * map::TILE);
    let cx = if x1 - x0 <= vw { (x0 + x1 - vw) / 2 } else { wx.clamp(x0, x1 - vw) };
    let cy = if y1 - y0 <= vh { (y0 + y1 - vh) / 2 } else { wy.clamp(y0, y1 - vh) };
    (cx, cy)
}

/// 包的中心（包像素）：没有定位时的落脚点。
fn pack_center(h: &map::Hdr) -> (i32, i32) {
    (h.x0 * map::TILE + h.cols as i32 * map::TILE / 2, h.y0 * map::TILE + h.rows as i32 * map::TILE / 2)
}

/// 当前位置（WGS84 纠到包的 GCJ 基准）在包 zoom 下的世界像素。
fn here(store: &impl ChannelStore, h: &map::Hdr) -> Option<(i32, i32)> {
    let f = store.data().fix()?;
    let (lat, lon) = if h.gcj { map::gcj(f.pos.lat, f.pos.lon) } else { (f.pos.lat, f.pos.lon) };
    Some(map::world(lat, lon, h.zoom))
}

/// 屏幕左上角的世界像素：跟随时以自己居中，否则用存的；没定位过就落到包中心。
fn top_left(m: Map, store: &impl ChannelStore, h: &map::Hdr) -> (i32, i32) {
    let sc = scale(m.zoom);
    let center = if m.follow { here(store, h) } else { None };
    let (cx, cy) = center.unwrap_or_else(|| {
        if m.wx == i32::MIN {
            pack_center(h)
        } else {
            (walk(m.wx, 120, sc), walk(m.wy, MAP_H / 2, sc))
        }
    });
    let (wx, wy) = (walk(cx, -120, sc), walk(cy, -(MAP_H / 2), sc));
    clamp(wx, wy, h, sc)
}

impl View for Map {
    fn name(self) -> &'static str {
        "地图"
    }

    fn title(self, _: &App, b: &mut Buf<16>) {
        b.set(if self.page == 1 { "APRS 地图".as_bytes() } else { "我的地图".as_bytes() });
    }

    fn timeout(self) -> Option<u32> {
        None
    }

    /// ◀▶ 是平移，不是旋钮（KEY-19）。
    fn own_arrows(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        if e.key == Key::Digit(0) && e.press == Press::Short {
            app.screen = Screen::Map(Map { page: self.page ^ 1, ..self });
            return;
        }
        if self.page == 1 {
            self.radar_key(app, e, store);
            return;
        }
        // 没有包时方向键无处可移：交给 BACK/OK，其余什么也不做，免得把状态写成怪值。
        let Some(h) = map::header() else {
            if e.key == Key::Exit && e.press == Press::Short {
                app.back();
            }
            return;
        };
        let (mut wx, mut wy) = top_left(self, store, &h);
        let (mut follow, mut zoom) = (self.follow, self.zoom);
        let mut moved = false;
        // 平移一步 = STEP 个屏幕像素，换成包像素随缩放走。
        let sc = scale(zoom);
        let step = |d: i32| walk(0, d, sc);
        match (e.key, e.press) {
            (Key::Exit, Press::Short) => {
                // BACK leaves: without the return the screen's state is written back below and the map stays up.
                app.back();
                return;
            }
            (Key::Left, Press::Short | Press::Repeat) => {
                wx = wx.saturating_sub(step(STEP));
                follow = false;
                moved = true;
            }
            (Key::Right, Press::Short | Press::Repeat) => {
                wx = wx.saturating_add(step(STEP));
                follow = false;
                moved = true;
            }
            (Key::Up, Press::Short | Press::Repeat) => {
                wy = wy.saturating_sub(step(STEP));
                follow = false;
                moved = true;
            }
            (Key::Down, Press::Short | Press::Repeat) => {
                wy = wy.saturating_add(step(STEP));
                follow = false;
                moved = true;
            }
            (Key::Menu, Press::Short) => follow = true,
            // ＊缩小、＃放大：以屏幕中心为锚，缩完还在同一条街。
            (Key::Star, Press::Short) if zoom > ZMIN => {
                zoom -= 1;
                moved = true;
            }
            (Key::Hash, Press::Short) if zoom < ZMAX => {
                zoom += 1;
                moved = true;
            }
            _ => {}
        }
        if moved {
            // 换了倍率就回到自己（或包中心），免得缩完站到地图外面。
            if zoom != self.zoom {
                follow = true;
            }
            (wx, wy) = clamp(wx, wy, &h, scale(zoom));
        }
        app.screen = Screen::Map(Map { wx, wy, follow, zoom, ..self });
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        if self.page == 1 {
            if d != 0 {
                self.radar_zoom(app, d > 0);
            }
            return;
        }
        app.screen = Screen::Map(Map { wy: self.wy.saturating_add(d * 24), follow: false, ..self });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        if self.page == 1 {
            let hidden = app.set.show_hidden;
            let near = app.near_list.fresh_km(cx.store, hidden);
            let at = super::zones::here(cx.store);
            let d = cx.store.data();
            let key = Mix::new().h(&1u8).h(&self.show).h(&self.rzoom).h(&self.sel).h(&app.set.units).h(&hidden).h(&d.version()).h(&d.stations()).h(&at.map(|p| (p.lat, p.lon))).h(&near.key).get();
            if app.dirty(R_MAP, key) {
                draw_radar(self, app, lcd, cx.store, &near, at);
            }
            return;
        }
        let Some(h) = map::header() else {
            self.draw_empty(lcd);
            return;
        };
        let (wx, wy) = top_left(self, cx.store, &h);
        let sc = scale(self.zoom);
        let dots = cx.store.data().track_len();
        let sn = cx.store.data().stations();
        let key = Mix::new().h(&0u8).h(&wx).h(&wy).h(&self.zoom).h(&h.crc).h(&h.cols).h(&h.rows).h(&dots).h(&sn).get();
        if app.dirty(R_MAP, key) {
            let levels = if h.ver >= 2 { &LEVELS_V2 } else { &LEVELS_V1 };
            let mut row = [0u16; 240];
            lcd.window(0, MAP_TOP, 239, w::HINT_Y - 1);
            // 包里的一行源像素读进来，按倍率铺到屏幕上：放大是同一像素铺 2×2，缩小是隔点抽样。
            let (mul, div) = sc;
            for y in 0..MAP_H {
                let gy = wy + y * mul / div;
                let ty = gy >> 8;
                let r = (gy & 255) as usize;
                let mut tile = [0u8; map::ROW];
                let mut loaded = false;
                let mut tx = i32::MIN;
                for xat in 0..240 {
                    let gx = wx + xat * mul / div;
                    if !loaded || gx >> 8 != tx {
                        tx = gx >> 8;
                        loaded = map::tile_row(&h, tx, ty, r, &mut tile);
                    }
                    let b = tile[((gx & 255) >> 2) as usize];
                    let lv = (b >> ((3 - (gx & 3)) * 2)) & 3;
                    row[xat as usize] = levels[lv as usize];
                }
                lcd.push_buf(&row);
            }
            // 0.9.14-beta9：地图上叠 APRS——听到过的台站各一个青点，没坐标的跳过。地图单独看没意义，
            // 和信标放一起才知道谁在哪。
            for i in 0..sn.min(16) {
                let Some(st) = cx.store.data().station_ram(i) else { continue };
                let Some(p) = st.pos else { continue };
                let (la, lo) = if h.gcj { map::gcj(p.lat, p.lon) } else { (p.lat, p.lon) };
                let (x, y) = map::world(la, lo, h.zoom);
                let (sx, sy) = (walk(x - wx, 0, sc), walk(y - wy, 0, sc) + MAP_TOP);
                if !(-3..=242).contains(&sx) || !(MAP_TOP..w::HINT_Y).contains(&sy) {
                    continue;
                }
                lcd.fill_r(sx - 2, sy - 2, 5, 5, 2, APR);
            }
        }
        // 轨迹（WGS84 → 包的基准 → 屏幕）
        let mut last: Option<(i32, i32)> = None;
        for i in 0..dots {
            let Some(p) = cx.store.data().track_at(i) else { continue };
            let (la, lo) = if h.gcj { map::gcj(p.lat, p.lon) } else { (p.lat, p.lon) };
            let (x, y) = map::world(la, lo, h.zoom);
            let (sx, sy) = (walk(x - wx, 0, sc), walk(y - wy, 0, sc) + MAP_TOP);
            if let Some((px, py)) = last {
                lcd.line(px, py, sx, sy, TRACK);
            }
            last = Some((sx, sy));
        }
        if let Some((x, y)) = here(cx.store, &h) {
            let (sx, sy) = (walk(x - wx, 0, sc), walk(y - wy, 0, sc) + MAP_TOP);
            lcd.fill_r(sx - 3, sy - 3, 7, 7, 3, DOT);
        }
        // 顶部信息条：名字、z、块数、轨迹点数
        ferrite_ui::canvas::banded(lcd, 0, MAP_TOP, 240, 18, BG, |l| {
            l.fill(0, MAP_TOP, 240, 1, RULE);
            let name = h.name();
            let n = h.name_len as usize;
            let eff = h.zoom as i16 + self.zoom as i16;
            let mut b = Buf::<40>::new();
            let cap = (map::body_max() + map::HEADER as u32) / 1024;
            let _ = uwrite!(b, "{} z{} {}台 {}/{}K", core::str::from_utf8(&name[..n]).unwrap_or("地图"), eff, sn.min(16), h.bytes() / 1024, cap);
            l.text4(6, MAP_TOP + 14, b.as_bytes(), &UI_12, TEXT, BG);
        });
    }

    fn hints(self, _: &App) -> Hints {
        if self.page == 1 {
            let what = match self.show {
                R_SHOW_APRS => "仅信道",
                R_SHOW_CHAN => "两者",
                _ => "仅APRS",
            };
            Hints::new(&[("0", "我的地图"), ("#", what), ("OK", "打开")])
        } else if map::header().is_none() {
            Hints::new(&[("0", "APRS 地图")])
        } else {
            Hints::new(&[("0", "APRS 地图"), ("*#", "缩放"), ("OK", "定位")])
        }
    }
}


#[derive(Clone, Copy)]
struct Spot {
    pos: Pos,
    dx: i64,
    dy: i64,
    d2: u64,
    pick: u32,
    idx: u16,
}

fn pick_of(s: &Spot) -> bool {
    s.pick & R_CHAN != 0
}

fn rdelta(a: Pos, b: Pos) -> (i64, i64) {
    let mid = ((a.lat as i64 + b.lat as i64) / 2 / 1_000_000) as i32;
    let dy = (b.lat as i64 - a.lat as i64).clamp(-2_000_000_000, 2_000_000_000);
    let dx = ((b.lon as i64 - a.lon as i64) * cos10(mid) as i64 / 4096).clamp(-2_000_000_000, 2_000_000_000);
    (dx, dy)
}

fn spot_at(at: Pos, pos: Pos, pick: u32, idx: u16) -> Spot {
    let (dx, dy) = rdelta(at, pos);
    Spot { pos, dx, dy, d2: (dx * dx + dy * dy) as u64, pick, idx }
}

struct Survey {
    sel: Option<Spot>,
}

fn count(sv: &mut Survey, s: Spot, cur: u32, first: &mut Option<Spot>) {
    if s.pick == cur {
        sv.sel = Some(s);
    }
    if first.is_none_or(|f| (s.d2, s.pick) < (f.d2, f.pick)) {
        *first = Some(s);
    }
}

fn survey(store: &impl ChannelStore, show: u8, near: &NearList, at: Pos, cur: u32) -> Survey {
    let mut sv = Survey { sel: None };
    let mut first: Option<Spot> = None;
    if show != R_SHOW_CHAN {
        let d = store.data();
        for i in 0..d.stations() {
            let Some(st) = d.station_ram(i) else { continue };
            let Some(pos) = st.pos else { continue };
            let s = spot_at(at, pos, super::aprs::call_key(st.call.as_bytes()) as u32, i);
            count(&mut sv, s, cur, &mut first);
        }
    }
    if show != R_SHOW_APRS {
        for &num in &near.nums[..near.n as usize] {
            let Some((_, pos)) = store.located(num) else { continue };
            let s = spot_at(at, pos, R_CHAN | (num as u32 + 1), num);
            count(&mut sv, s, cur, &mut first);
        }
    }
    if sv.sel.is_none() {
        sv.sel = first;
    }
    sv
}

fn cycle_pick(store: &impl ChannelStore, show: u8, near: &NearList, cur: u32, right: bool) -> u32 {
    let (mut first, mut last, mut prev, mut next, mut passed) = (0u32, 0u32, 0u32, 0u32, false);
    let mut visit = |p: u32| {
        if first == 0 { first = p; }
        last = p;
        if p == cur {
            passed = true;
        } else if passed {
            if next == 0 { next = p; }
        } else {
            prev = p;
        }
    };
    if show != R_SHOW_CHAN {
        let d = store.data();
        for i in 0..d.stations() {
            let Some(st) = d.station_ram(i) else { continue };
            if st.pos.is_some() { visit(super::aprs::call_key(st.call.as_bytes()) as u32); }
        }
    }
    if show != R_SHOW_APRS {
        for &num in &near.nums[..near.n as usize] {
            if store.located(num).is_some() { visit(R_CHAN | (num as u32 + 1)); }
        }
    }
    if !passed { return first; }
    if right { if next != 0 { next } else { first } } else if prev != 0 { prev } else { last }
}

fn r_range(scale: usize, units: u8) -> i64 {
    R_SPACING[scale] as i64 * 3 * R_TENTH[(units as usize) % 3]
}

fn rpx(v: i64, of: i64) -> i8 {
    ((v * R_RAD as i64 * 2 + of * v.signum()) / (of * 2)).clamp(-127, 127) as i8
}

struct Page {
    marks: [(i8, i8, u8); R_MARKS],
    n: u8,
    gps: bool,
    sel: Option<(i8, i8, u8, Option<u16>)>,
    name: Buf<32>,
    dist: Buf<12>,
}

impl Page {
    const fn new() -> Page {
        Page {
            marks: [(0, 0, 0); R_MARKS],
            n: 0,
            gps: false,
            sel: None,
            name: Buf::new(),
            dist: Buf::new(),
        }
    }

    fn mark<P: Panel>(&self, l: &mut P, x: i32, y: i32, kind: u8) {
        let fg = if kind & 0x80 != 0 { BLUE_FG } else { TEXT };
        if kind & 0x7F == 2 {
            l.fill(x - 3, y - 3, 7, 7, BG);
            l.frame(x - 3, y - 3, 7, 7, fg);
        } else {
            l.fill(x - 1, y - 2, 3, 5, fg);
            l.fill(x - 2, y - 1, 5, 3, fg);
        }
    }

    fn paint<P: Panel>(&self, l: &mut P) {
        l.fill(0, 40, 240, 1, LINE);
        l.fill(0, 261, 240, 1, LINE);
        if !self.gps {
            l.text4(24, 140, "没有定位".as_bytes(), &UI_15B, TEXT, BG);
            return;
        }
        for k in 1..=3 {
            ring(l, R_CX, R_CY, R_RAD * k / 3, 1, LINE);
        }
        for &(x, y, k) in &self.marks[..self.n as usize] {
            self.mark(l, R_CX + x as i32, R_CY - y as i32, k);
        }
        if let Some((x, y, kind, arrow_deg)) = self.sel {
            let (sx, sy) = (R_CX + x as i32, R_CY - y as i32);
            if let Some(deg) = arrow_deg {
                arrow(l, sx, sy, 8, deg as i32, BLUE, BG);
            } else {
                l.fill_r(sx - 7, sy - 7, 15, 15, 3, BLUE);
                self.mark(l, sx, sy, kind);
            }
        }
        if self.sel.is_some() {
            l.text4(8, 277, self.name.as_bytes(), &UI_12B, TEXT, BG);
            let dw = text4_width(self.dist.as_bytes(), &UI_12B);
            l.text4(232 - dw, 277, self.dist.as_bytes(), &UI_12B, BLUE, BG);
        }
    }
}

fn kind_of(s: &Spot) -> u8 {
    if pick_of(s) { 2 } else { 0 }
}

fn mark_one(p: &mut Page, s: Spot, picked: u32, at: Pos, r: i64, r2: u64) {
    if s.pick == picked {
        let beyond = s.d2 > r2;
        let of = if beyond { isqrt(s.d2) as i64 } else { r };
        let ar = if beyond { Some(dist_bearing(at, s.pos).1) } else { None };
        p.sel = Some((rpx(s.dx, of), rpx(s.dy, of), kind_of(&s) | 0x80, ar));
    } else if s.d2 <= r2 && (p.n as usize) < R_MARKS {
        p.marks[p.n as usize] = (rpx(s.dx, r), rpx(s.dy, r), kind_of(&s));
        p.n += 1;
    }
}

fn build_page(m: Map, units: u8, store: &impl ChannelStore, near: &NearList, at: Option<Pos>) -> Page {
    let mut p = Page::new();
    let Some(at) = at else { return p };
    p.gps = true;
    let sv = survey(store, m.show, near, at, m.sel);
    let scale = match m.rzoom {
        0 => 4,
        z => (z as usize - 1).min(R_SPACING.len() - 1) as u8,
    };
    let r = r_range(scale as usize, units);
    let r2 = (r * r) as u64;
    let picked = sv.sel.map_or(0, |s| s.pick);
    if let Some(s) = sv.sel {
        dist_text(dist_bearing(at, s.pos).0, units, &mut p.dist);
        if pick_of(&s) {
            if let Some(c) = store.get(s.idx) {
                p.name.set(c.name());
                if p.name.is_empty() {
                    let mut f = Buf::<16>::new();
                    mhz_text(c.rx, &mut f);
                    p.name.set(f.as_bytes());
                }
            }
        } else if let Some(st) = store.data().station_ram(s.idx) {
            p.name.set(st.call.as_bytes());
        }
    }
    if m.show != R_SHOW_CHAN {
        let d = store.data();
        for i in 0..d.stations() {
            let Some(st) = d.station_ram(i) else { continue };
            let Some(pos) = st.pos else { continue };
            let s = spot_at(at, pos, super::aprs::call_key(st.call.as_bytes()) as u32, i);
            mark_one(&mut p, s, picked, at, r, r2);
        }
    }
    if m.show != R_SHOW_APRS {
        for &num in &near.nums[..near.n as usize] {
            let Some((_, pos)) = store.located(num) else { continue };
            let s = spot_at(at, pos, R_CHAN | (num as u32 + 1), num);
            mark_one(&mut p, s, picked, at, r, r2);
        }
    }
    p
}

fn draw_radar(m: Map, app: &mut App, lcd: &mut impl Panel, store: &impl ChannelStore, near: &NearList, at: Option<Pos>) {
    let p = build_page(m, app.set.units, store, near, at);
    ferrite_ui::canvas::banded(lcd, 0, MAP_TOP, 240, MAP_H, BG, |l| p.paint(l));
}

impl Map {
    fn radar_key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        match (e.key, e.press) {
            (Key::Exit, Press::Short) => app.back(),
            (Key::Up | Key::Down, Press::Short | Press::Repeat) => self.radar_zoom(app, e.key == Key::Up),
            (Key::Left | Key::Right, Press::Short | Press::Repeat) => {
                let Some(at) = super::zones::here(store) else { return };
                let hidden = app.set.show_hidden;
                let near = app.near_list.fresh_km(store, hidden);
                let sv = survey(store, self.show, &near, at, self.sel);
                if let Some(c) = sv.sel {
                    let pick = cycle_pick(store, self.show, &near, c.pick, e.key == Key::Right);
                    if pick != 0 {
                        app.screen = Screen::Map(Map { sel: pick, ..self });
                    }
                }
            }
            (Key::Hash, Press::Short) => {
                app.screen = Screen::Map(Map { show: (self.show + 1) % 3, ..self });
            }
            (Key::Menu, Press::Short) => self.radar_open(app, store),
            _ => {}
        }
    }

    fn radar_zoom(self, app: &mut App, up: bool) {
        let now = if self.rzoom == 0 { 4 } else { (self.rzoom as usize - 1).min(R_SPACING.len() - 1) };
        let z = if up { now.saturating_sub(1) } else { (now + 1).min(R_SPACING.len() - 1) };
        app.screen = Screen::Map(Map { rzoom: z as u8 + 1, ..self });
    }

    fn radar_open(self, app: &mut App, store: &impl ChannelStore) {
        let Some(at) = super::zones::here(store) else { return };
        let hidden = app.set.show_hidden;
        let near = app.near_list.fresh_km(store, hidden);
        let sv = survey(store, self.show, &near, at, self.sel);
        let Some(s) = sv.sel else { return };
        if s.pick & R_CHAN != 0 {
            let Some(c) = store.get(s.idx) else { return };
            if app.aprs_slot(app.active) {
                app.show_toast(b"APRS", "请选 A/B 槽".as_bytes(), false);
                return;
            }
            super::browse::copy_to_slot(app, store, &c);
            if c.hf_mode_only() {
                return;
            }
            let mut h = Buf::<20>::new();
            h.push("槽 ".as_bytes());
            h.push(&[w::LETTERS[app.active as usize % 3]]);
            app.go_home();
            app.show_toast(h.as_bytes(), c.name(), false);
        } else {
            let Some(st) = store.data().station_ram(s.idx) else { return };
            app.open_screen(Screen::Aprs(super::aprs::Aprs::station_at(s.idx, st.call.as_bytes())));
        }
    }
}

impl Map {
    fn draw_empty(self, lcd: &mut impl Panel) {
        lcd.fill(0, MAP_TOP, 240, MAP_H, BG);
        lcd.text4(24, MAP_TOP + 90, "还没有离线地图".as_bytes(), &UI_15B, TEXT, BG);
        lcd.text4(24, MAP_TOP + 118, "地图页".as_bytes(), &UI_12, SUB, BG);
        // 三档都能装：16 MB 外挂 11 MB，4 MB 外挂 384 KB（低精度一个县）。
        let mut b = Buf::<40>::new();
        let _ = uwrite!(b, "可用 {} KB", (map::body_max()) / 1024);
        lcd.text4(24, MAP_TOP + 176, b.as_bytes(), &UI_12, AMBER, BG);
    }
}

