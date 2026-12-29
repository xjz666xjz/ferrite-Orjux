//! 离线地图包（Orjux 0.9.13-beta3）：写频器把高德栅格瓦片缩成 2 bit/像素，按块写进外挂的后段
//! （16 MB 外挂用 [`crate::layout::MAP`]，4 MB 外挂用 [`crate::layout::MAP4`]，由固件在挂载后 [`set_base`]）；
//! 手台从那里直接读一行行像素，画到屏幕上，不占 RAM、不建文件系统。
//!
//! 包 = 64 B 头 + 行优先的瓦片。瓦片 256×256，每像素 4 级灰度（0 纸色、1 浅灰、2 中灰、3 深灰），
//! 一行 64 B，一块 16 KB。头里记 zoom 与瓦片网格的左上角，屏幕按经纬度换算到包里的像素。
//! 基准：高德瓦片是 GCJ-02，屏幕定位点是 WGS84；[`gcj`] 把 WGS84 纠到 GCJ-02（县城量级，误差几十米内）。

use crate::layout;
use core::sync::atomic::{AtomicU32, Ordering};

/// 瓦片的边长（像素）。
pub const TILE: i32 = 256;
/// 瓦片一行多少字节（2 bit × 256）。
pub const ROW: usize = 64;
/// 一块瓦片的字节数。
pub const TILE_BYTES: u32 = (TILE as u32) * (ROW as u32);
/// 头的长度。
pub const HEADER: usize = 64;
/// 地图区的起点（0 = 还没定：`header()` 返回 None，读不到就只显示怎么装）。固件挂载后按外挂容量设置。
static BASE: AtomicU32 = AtomicU32::new(0);

/// 设定地图区（[`layout::MAP`] 或 [`layout::MAP4`] 的起点）。
pub fn set_base(addr: u32) {
    BASE.store(addr, Ordering::Relaxed);
}

/// 地图区的起点；0 表示还没定。
pub fn base() -> u32 {
    BASE.load(Ordering::Relaxed)
}

/// 地图区的终点（起点是 MAP 就按 MAP，否则按 MAP4）。
pub fn end() -> u32 {
    if base() == layout::MAP.start {
        layout::MAP.end
    } else {
        layout::MAP4.end
    }
}

/// 包的本体最多多少字节（地图区去掉头）。
pub fn body_max() -> u32 {
    if base() == 0 {
        return 0;
    }
    end() - base() - HEADER as u32
}
/// 头部格式。2 = 颜色分级（0 水、1 植被、2 墨、3 纸；纸是擦除值 0xFF，写包时大片空白不用下发）。
/// 1 = 旧的亮度四级灰，只读兼容。
pub const VERSION: u16 = 2;
/// 头里名字的最长字节数。
pub const NAME_MAX: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hdr {
    /// 头部版本（1 旧灰阶，2 颜色分级）。
    pub ver: u16,
    pub zoom: u8,
    /// 网格左上角瓦片的编号（Web Mercator）。
    pub x0: i32,
    pub y0: i32,
    pub cols: u16,
    pub rows: u16,
    pub body_len: u32,
    pub crc: u32,
    pub gcj: bool,
    pub name_len: u8,
}

impl Hdr {
    pub fn tiles(&self) -> u32 {
        self.cols as u32 * self.rows as u32
    }
    /// 包里用掉的字节（含头）。
    pub fn bytes(&self) -> u32 {
        HEADER as u32 + self.body_len
    }
    pub fn name(&self) -> [u8; NAME_MAX] {
        let mut out = [0u8; NAME_MAX];
        let mut h = [0u8; HEADER];
        if !crate::part::read_raw(base(), &mut h) {
            return out;
        }
        let n = (self.name_len as usize).min(NAME_MAX);
        out[..n].copy_from_slice(&h[32..32 + n]);
        out
    }
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

/// 读地图包的头；没有包、格式不对、超出地图区都返回 None。
pub fn header() -> Option<Hdr> {
    let mut h = [0u8; HEADER];
    if base() == 0 || !crate::part::read_raw(base(), &mut h) || h[0..4] != *b"FMAP" {
        return None;
    }
    let ver = le16(&h[4..6]);
    if !(1..=VERSION).contains(&ver) {
        return None;
    }
    let hdr = Hdr {
        ver,
        zoom: h[7],
        x0: le32(&h[8..12]) as i32,
        y0: le32(&h[12..16]) as i32,
        cols: le16(&h[16..18]),
        rows: le16(&h[18..20]),
        body_len: le32(&h[20..24]),
        crc: le32(&h[24..28]),
        gcj: h[28] & 1 != 0,
        name_len: h[30],
    };
    let world = 1i64 << hdr.zoom;
    let fits = hdr.zoom >= 1 && hdr.zoom <= 19
        && hdr.cols > 0
        && hdr.rows > 0
        && hdr.cols as u32 * hdr.rows as u32 <= body_max() / TILE_BYTES
        && hdr.body_len == hdr.cols as u32 * hdr.rows as u32 * TILE_BYTES
        && (hdr.x0 as i64) >= 0
        && (hdr.y0 as i64) >= 0
        && (hdr.x0 as i64) + hdr.cols as i64 <= world
        && (hdr.y0 as i64) + hdr.rows as i64 <= world
        && hdr.name_len as usize <= NAME_MAX;
    if fits { Some(hdr) } else { None }
}

/// 包里第 (tx, ty) 块的第 `row` 行（64 B，2 bit/px，字节内高位在前）。
pub fn tile_row(h: &Hdr, tx: i32, ty: i32, row: usize, out: &mut [u8; ROW]) -> bool {
    if tx < h.x0 || ty < h.y0 || tx >= h.x0 + h.cols as i32 || ty >= h.y0 + h.rows as i32 || row >= TILE as usize {
        return false;
    }
    let idx = (ty - h.y0) as u32 * h.cols as u32 + (tx - h.x0) as u32;
    let addr = base() + HEADER as u32 + idx * TILE_BYTES + row as u32 * ROW as u32;
    crate::part::read_raw(addr, out)
}

fn ln(mut x: f32) -> f32 {
    // 只用于墨卡托的纬度：先拆指数，再在 [1,2) 上用 atanh 级数（误差 ~1e-7）。
    if x <= 0.0 || !x.is_finite() {
        return 0.0;
    }
    let e = (x.to_bits() >> 23) as i32 - 127;
    x = f32::from_bits((x.to_bits() & 0x007F_FFFF) | 0x3F80_0000);
    let s = (x - 1.0) / (x + 1.0);
    let s2 = s * s;
    let l = 2.0 * s * (1.0 + s2 * (1.0 / 3.0 + s2 * (1.0 / 5.0 + s2 * (1.0 / 7.0 + s2 * (1.0 / 9.0)))));
    l + e as f32 * core::f32::consts::LN_2
}

/// 经纬度（度 × 1e7）到 `zoom` 下的世界像素（Web Mercator，高德/OSM 的网格）。
pub fn world(lat: i32, lon: i32, zoom: u8) -> (i32, i32) {
    let world = (256u32 << zoom.min(19)) as f32;
    let phi = (lat as f32 * 1e-7).clamp(-85.0, 85.0) * core::f32::consts::PI / 180.0;
    let (sin, cos) = crate::sat::fmath::sin_cos(phi);
    let merc = ln((1.0 + sin) / cos);
    let x = ((lon as f32 * 1e-7) + 180.0) / 360.0 * world;
    let y = (1.0 - merc / core::f32::consts::PI) * 0.5 * world;
    (x as i32, y as i32)
}

/// WGS84 → GCJ-02（中国境内的高德瓦片基准）。县城范围误差几十米；境外原样返回。
pub fn gcj(lat: i32, lon: i32) -> (i32, i32) {
    use crate::sat::fmath::{cos, sin, sqrt};
    let (la, lo) = (lat as f32 * 1e-7, lon as f32 * 1e-7);
    if !(73.0..=135.0).contains(&lo) || !(3.0..=54.0).contains(&la) {
        return (lat, lon);
    }
    let pi = core::f32::consts::PI;
    let a = 6378245.0f32;
    let ee = 0.006693421622965943f32;
    let tf = |x: f32, y: f32| {
        let mut r = -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * sqrt(x.abs());
        r += (20.0 * sin(6.0 * x * pi) + 20.0 * sin(2.0 * x * pi)) * 2.0 / 3.0;
        r += (20.0 * y * pi + 40.0 * y * pi) * 2.0 / 3.0;
        r += (160.0 * sin(y * pi) + 320.0 * sin(y * pi / 3.0)) * 2.0 / 3.0;
        r
    };
    let tl = |x: f32, y: f32| {
        let mut r = 300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * sqrt(x.abs());
        r += (20.0 * sin(6.0 * x * pi) + 20.0 * sin(2.0 * x * pi)) * 2.0 / 3.0;
        r += (20.0 * x * pi + 40.0 * x * pi) * 2.0 / 3.0;
        r += (150.0 * sin(x * pi) + 300.0 * sin(x * pi / 3.0)) * 2.0 / 3.0;
        r
    };
    let mut dlat = tf(lo - 105.0, la - 35.0);
    let mut dlon = tl(lo - 105.0, la - 35.0);
    let rad = la * pi / 180.0;
    let magic = sqrt(1.0 - ee * sin(rad) * sin(rad));
    dlat = dlat * 180.0 / ((a * (1.0 - ee)) / (magic * magic) * pi);
    dlon = dlon * 180.0 / (a / magic * cos(rad) * pi);
    let out_lat = la + dlat;
    let out_lon = lo + dlon;
    ((out_lat * 1e7) as i32, (out_lon * 1e7) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mercator_round_trip_ish() {
        // z12 信丰县附近：县城 (114.93, 25.39) 应落在知道的那块瓦片里
        let (x, y) = world(255_000_000, 1_149_300_000, 12);
        assert_eq!((x / 256, y / 256), (3355, 1747), "x={} y={}", x, y);
    }

    #[test]
    fn gcj_shifts_in_china_only() {
        let (a, b) = gcj(255_000_000, 1_149_300_000);
        assert!((a - 255_000_000).abs() > 100 && (a - 255_000_000).abs() < 200_000, "gcj lat {} {}", a, a - 255_000_000);
        assert!((b - 1_149_300_000).abs() > 100 && (b - 1_149_300_000).abs() < 200_000, "gcj lon {} {}", b, b - 1_149_300_000);
        assert_eq!(gcj(400_000_000, -1_000_000_000), (400_000_000, -1_000_000_000));
    }
}
