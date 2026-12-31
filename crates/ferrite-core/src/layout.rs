//! The SPI flash map, layout version 3 (decision 333; `docs/firmware-design.md`, "SPI flash layout"; the
//! developer page `docs/dev/spi-flash.html`). The addresses are constants: no region table at runtime. A layout
//! or record-format change is migrated by Ferrite Console during an update (LINK-59 – LINK-62): it reads the old
//! layout's data over the link, keeps it on the PC, translates it, writes the new layout and stamps its version
//! in the layout header last. A firmware that finds another layout's header leaves the data alone (UPD-16).
//!
//! Ferrite writes only inside [`WRITABLE`]: the data range less factory calibration, the bootloader's fonts and its
//! update area, so none of them can be written by any bug above the flash driver (uradio `w25q`), which refuses everything
//! else. The one exception is a Console calibration write: [`set_calibration_open`] opens [`CALIBRATION`] for that
//! session only, and the driver still checks the address. The first 64 KB block holds calibration, so it is only ever
//! erased a 4 KB sector at a time (INST-7: the driver has no block erase at all).

use core::ops::Range;
use core::sync::atomic::{AtomicBool, Ordering};

/// The layout this firmware stores (decision 333). 2 was the fixed map of Oct 4, 2026 (its header at
/// [`V2_HEADER`]); 1 was never released.
pub const LAYOUT_VERSION: u16 = 3;

/// The layout header: magic, layout version, the installer's bytes, CRC (ferrite-store `store`).
pub const LAYOUT_HEADER: Range<u32> = 0x00_0000..0x00_1000;
/// Settings and slots, copies A and B.
pub const SETTINGS: Range<u32> = 0x00_1000..0x00_3000;
/// User trims (CAL-17): two alternating copies.
pub const TRIMS: Range<u32> = 0x00_3000..0x00_4000;
/// 16 range presets × 224 B, then the DTMF memories and their names, in one sector.
pub const PRESETS: Range<u32> = 0x00_4000..0x00_5000;
/// HF mode's state (planned).
pub const HF_STATE: Range<u32> = 0x00_5000..0x00_6000;
/// Satellites (SAT-2, chapter 28a; ferrite-store `sats`): 32 records of 192 B, the info and the per-satellite
/// choices in logs after them, 16 records a sector.
pub const SATELLITES: Range<u32> = 0x00_6000..0x00_8000;
/// The SI4732 SSB patch (15,832 B with its 64-byte header): imported from the owner's stock firmware, never shipped.
pub const SSB_PATCH: Range<u32> = 0x00_8000..0x00_C000;
/// The pager names (DEC-24, decision 514): 16 records of 32 B (ferrite-store `records`), from what was free
/// (erased on every radio seen: stock left it blank).
pub const PAGER_NAMES: Range<u32> = 0x00_C000..0x00_D000;
/// Free: room for the settings and records above to grow.
pub const CONFIG_FREE: Range<u32> = 0x00_D000..0x00_E000;
/// The migration mark (decision 339, LINK-62): while Console moves the chip's data raw, a mark here says the move
/// isn't finished, so a restart at any point waits for Console (UPD-16) and never formats; the stamp clears it.
/// Records of 16 bytes (ferrite-store `store`), a new one in the next erased place each move.
pub const MIGRATE_MARK: Range<u32> = 0x00_E000..0x00_F000;
/// Factory calibration: read only, never erased or written; it stays at stock's address (going back to stock needs
/// it there).
pub const CALIBRATION: Range<u32> = 0x00_F000..0x01_0000;

/// Orjux: the calibration door. Console's `DATA_WRITE` `CALIB` opens it for the 4 KB block; every restart starts
/// shut. The flash driver still refuses every write outside [`WRITABLE`] unless this is open and the request lies
/// wholly inside [`CALIBRATION`], so a stray store or UI write can never reach the factory block.
static CALIBRATION_OPEN: AtomicBool = AtomicBool::new(false);

pub fn calibration_open() -> bool {
    CALIBRATION_OPEN.load(Ordering::Relaxed)
}

pub fn set_calibration_open(open: bool) {
    CALIBRATION_OPEN.store(open, Ordering::Relaxed);
}

/// Whether `len` bytes at `addr` lie wholly inside the calibration sector.
pub fn in_calibration(addr: u32, len: u32) -> bool {
    len != 0
        && addr.checked_add(len)
            .is_some_and(|end| addr >= CALIBRATION.start && end <= CALIBRATION.end)
}
/// 64 sectors of 63 channels × 64 B (4,032 slots, 4,000 used); each sector's last 64 bytes stay free.
pub const CHANNELS: Range<u32> = 0x01_0000..0x05_0000;
/// 5 sectors of 127 zones × 32 B (635 slots, 512 used); each sector's last 32 bytes stay free.
pub const ZONES: Range<u32> = 0x05_0000..0x05_5000;
/// The APRS settings and quick messages, copies A and B, and a sector to grow into.
pub const APRS: Range<u32> = 0x05_5000..0x05_8000;
/// APRS contacts (APRS-37): 1,016 in callsign order, 127 a sector.
pub const CONTACTS: Range<u32> = 0x05_8000..0x06_0000;
/// The APRS heard list kept across restarts (APRS-4, decision 282): a ring of 496 station rows of 128 B, 31 a
/// sector.
pub const HEARD: Range<u32> = 0x06_0000..0x07_0000;
/// The APRS message ring: 496 messages of 128 B, 31 a sector.
pub const MESSAGES: Range<u32> = 0x07_0000..0x08_0000;
/// GPS waypoints (GPS-10): 2,032, 127 a sector.
pub const WAYPOINTS: Range<u32> = 0x08_0000..0x09_0000;
/// The text pack (English): long text kept off the MCU's flash, an SPI part in every update file (`text-en.bin`).
pub const TEXT_PACK: Range<u32> = 0x09_0000..0x0A_0000;
/// Held for the packet mailbox (chapter 38).
pub const MAILBOX: Range<u32> = 0x0A_0000..0x0B_0000;
/// Predictive text's words (decision 345): an SPI part, with room for a bigger dictionary.
pub const DICTIONARY: Range<u32> = 0x0B_0000..0x0C_0000;
/// The airline table (ACARS-6, decision 495): IATA code to ICAO code and name ([`crate::airlines`]), an SPI part in
/// every update file (`airlines.bin`), refreshed by Console from data.ferritefw.dev. The first 32 KB of what was free.
pub const AIRLINES: Range<u32> = 0x0C_0000..0x0C_8000;
/// FT8 QSO log: 4 sectors of 63 records × 64 B (252 records); each sector's last 64 bytes stay free for scratch.
pub const FT8_QSO: Range<u32> = 0x0C_8000..0x0C_C000;
/// The owner's own boot picture (0.9.11-beta3): the 112 px mark Console writes, a part of its own in the first
/// 8 KB of what was free. Kept apart from [`SCREENS`]' logo so the release's fruit stays: the boot screen shows
/// this one only when the setting picks it, and the fruit when nothing was uploaded. The free 72 KB after it hold
/// the diagnostic log (`diag`), so the full-screen picture ([`BOOT_SCREEN`]) lives elsewhere.
pub const BOOT_IMAGE: Range<u32> = 0x0C_C000..0x0C_E000;
/// Free (what goes here is for a later decision).
pub const FREE: Range<u32> = 0x0C_E000..0x0E_0000;
/// The stock bootloader's fonts (decision 404): its update screen draws "UPDATE" and its messages with the GB2312
/// glyphs from 0x0E0000 (75 bytes each, to 0x15BED0) and the ASCII ones at 0x15C000 (39 bytes each), read from here
/// at every update (rt950pro_bootloader.bin 0x08002212, 0x08002232). Never written: not in [`WRITABLE`]. SSTV's
/// first layout put pictures here and black's update screen lost its text (Nov 16, 2026).
pub const BOOT_FONTS: Range<u32> = 0x0E_0000..0x15_D000;
/// SSTV pictures (SSTV-4, decisions 403 and 404): three slots of 41 sectors ([`crate::sstv`]) — Orjux 0.9.14-beta3
/// took the fourth for the 4 MB radios' map pack.
pub const SSTV: Range<u32> = 0x15_D000..0x1D_8000;
/// Orjux (0.9.14-beta3): the map pack on a radio whose extra chip is the stock 4 MB one (1+4). 384 KB of tiles fits
/// a county at z12–z13; the 16 MB radios keep the big one ([`MAP`]). Sits between the pictures and the language
/// packs, inside what the bootloader's fonts region's tail and the language packs' front used to hold.
pub const MAP4: Range<u32> = 0x1D_8000..0x23_C000;
/// Language packs: English plus one other at a time (planned). Orjux 0.9.14-beta3 shrank it to the pager's table's
/// 16 KB (the packs themselves were never written).
pub const LANGUAGES: Range<u32> = 0x23_C000..0x24_0000;
/// The boot animation and custom screens (planned).
pub const SCREENS: Range<u32> = 0x24_0000..0x28_0000;
/// 一级 12 宫格菜单图标（Orjux 0.9.19-beta15）：`SCREENS` 里 TERM 之后、BOOT_SCREEN 之前的 8 KB
/// （0x24E000-0x250000），外置 SPI Flash 部件 `hub-icons.bin`（[`crate::part::HUBICON`]）。
pub const HUBICON: Range<u32> = SCREENS.start + 0xE000..SCREENS.start + 0x1_0000;
/// Orjux 0.9.16-beta13：机主自己的全屏开机图片（`bootscr.bin`，240 x 320 256 色，FIMG 头 format 2）。放在
/// [`SCREENS`] 里 logo（前 32 KB）和终端模板（再 32 KB）之后的空段：不动 8 KB 的旧 112 px 槽，也不动紧接
/// 着它的 72 KB 诊断日志区。75.5 KB 实际用到。
/// Orjux 0.9.16-beta18：缩为 128 KB（`0x25_0000..0x27_0000`，仍容得下 77 KB 的开机图），原 192 KB 的最后
/// 64 KB 划给机主自定义尾音（[`TAIL_TONE`]）。两段都在 [`SCREENS`] 之内（和 BOOT_SCREEN 一样不单列进 REGIONS）。
pub const BOOT_SCREEN: Range<u32> = 0x25_0000..0x27_0000;
/// Orjux 0.9.16-beta18：机主自定义尾音（`tail.bin`，FIMG 头 format 3 + G.711 μ-law 8 位 16 kHz 单声道样本，
/// 最多 4.0 s = 64,000 字节，[`crate::part::TAIL`]）。取 [`SCREENS`] 段后 64 KB；Console 上传/删除，手台
/// 「尾音」选「自定义」时在松开 PTT 的收尾阶段经 DAC1 播出去。
pub const TAIL_TONE: Range<u32> = 0x27_0000..0x28_0000;
/// Fonts at the bigger sizes (planned).
pub const FONTS: Range<u32> = 0x28_0000..0x2C_0000;
/// The event log (INBOX-6): a ring of 992 records of 128 B, 31 a sector.
/// 寻呼中文的区位码表（Orjux 0.9.12-beta10）：GB2312 16–87 区到 Unicode 的表，SPI 部件 `gb.bin`
/// （[`crate::part::GBZH`]），13,536 字节。0.9.14-beta3 起就是整个语言包区（它缩到 16 KB）。
pub const GBZH: Range<u32> = LANGUAGES.start..LANGUAGES.end;
pub const EVENT_LOG: Range<u32> = 0x2C_0000..0x2E_0000;
/// The scratch ring (decision 227): 32 sectors taking turns at holding a data sector's new content while it is
/// rewritten, with a footer saying where it goes (ferrite-store `scratch`), so no one sector takes every rewrite's
/// erase. The free last bytes of every data sector make room for that footer.
pub const SCRATCH_RING: Range<u32> = 0x2E_0000..0x30_0000;
/// The bootloader reflashes the MCU from here if it finds its header: never written.
pub const UPDATE_AREA: Range<u32> = 0x30_0000..0x40_0000;
/// A 16 MB SPI NOR's size (W25Q128 and alike). The map above is 4 MB, as every stock radio's chip: the extra
/// 12 MB is reserved, never addressed by this build's layout. It is left erased, so fitting a 16 MB chip changes
/// nothing above [`UPDATE_AREA`]; `layout 4` would be needed to use it.
pub const CHIP_16M: u32 = 16 << 20;
/// The part of a 16 MB chip this 4 MB layout does not use.
pub const EXTRA_16M: Range<u32> = UPDATE_AREA.end..CHIP_16M;

/// Orjux (0.9.13-beta3)：离线地图包。只用 4+16 MB 机（外挂 16 MB）的后段：11 MB 给地图包（64 B 头 + 256 px
/// 瓦片，2 bit/px，16 KB 一块），最后 1 MB 给以后落盘的轨迹。4 MB 单芯片的机子这段根本不存在（驱动按芯片容量
/// 拒绝写入），固件照旧。地址从 0x400000 起，不碰布局 3 的任何既有区。
pub const MAP: Range<u32> = 0x40_0000..0xF0_0000;
/// 轨迹落盘（预留；本轮先放 RAM）。
pub const TRACK: Range<u32> = 0xF0_0000..CHIP_16M;

/// Where layout 2 kept its header (in stock's old codeplug space): a valid one there, with no layout 3 header,
/// means a radio updated from a layout 2 firmware, whose data waits for Console to move it (UPD-16).
pub const V2_HEADER: Range<u32> = 0x02_C000..0x02_D000;

/// The layout `HELLO` and `INFO` say the chip's data is in (LINK-62) while it is half moved: a raw write was made
/// this power-on (LINK-61), or a move was cut before its stamp, or the chip holds Ferrite's records with no header
/// (UPD-16). Only Console's copy of the old data can finish it; the chip itself is never read as a backup.
pub const LAYOUT_MOVING: u16 = 255;

/// Everything Ferrite may erase or program: the data range (the layout header to the end of the scratch ring)
/// less calibration and the bootloader's fonts. The update area is past its end. The link's raw data writes
/// (`DATA_WRITE`, LINK-60) and the way back to stock (`STOCK_RESTORE`) are held to the same ranges.
pub static WRITABLE: [Range<u32>; 4] =
    [LAYOUT_HEADER.start..CALIBRATION.start, CALIBRATION.end..BOOT_FONTS.start, BOOT_FONTS.end..UPDATE_AREA.start,
     MAP.start..TRACK.end];

/// The data range the link's raw data reads and writes stay inside (LINK-59): the chip below the update area.
/// Calibration lies inside it, but `link::data::allowed` refuses it to both.
pub const DATA: Range<u32> = 0..UPDATE_AREA.start;

/// Every region in address order, with its name as the developer page and the build report show it.
/// `GBZH` (the pager's Chinese table, Orjux) is the last 16 KB of `LANGUAGES`, not a region of its own: listing it
/// here would overlap the language packs.
pub const REGIONS: [(&str, Range<u32>); 34] = [
    ("Layout header", LAYOUT_HEADER),
    ("Settings and slots", SETTINGS),
    ("User trims", TRIMS),
    ("Range presets and DTMF memories", PRESETS),
    ("HF state (planned)", HF_STATE),
    ("Satellites", SATELLITES),
    ("SSB patch", SSB_PATCH),
    ("Pager names", PAGER_NAMES),
    ("Free: config growth", CONFIG_FREE),
    ("Migration mark", MIGRATE_MARK),
    ("Factory calibration", CALIBRATION),
    ("Channels", CHANNELS),
    ("Zones", ZONES),
    ("APRS settings and quick messages", APRS),
    ("APRS contacts", CONTACTS),
    ("APRS heard list", HEARD),
    ("APRS messages", MESSAGES),
    ("GPS waypoints", WAYPOINTS),
    ("Text pack", TEXT_PACK),
    ("Packet mailbox (held)", MAILBOX),
    ("Dictionary", DICTIONARY),
    ("Airline table (ACARS)", AIRLINES),
    ("FT8 QSO log", FT8_QSO),
    ("Boot image", BOOT_IMAGE),
    ("Free", FREE),
    ("Stock bootloader's fonts (kept)", BOOT_FONTS),
    ("SSTV pictures", SSTV),
    ("Map pack (4 MB)", MAP4),
    ("Language packs", LANGUAGES),
    ("Boot animation and screens", SCREENS),
    ("Fonts", FONTS),
    ("Event log", EVENT_LOG),
    ("Scratch ring", SCRATCH_RING),
    ("Update area", UPDATE_AREA),
];

/// SSTV-4.5: `len` bytes at `addr` lie wholly inside the picture slots: a link write there is a picture's, not an
/// update's (it doesn't stop the store, LINK-61).
pub fn in_pictures(addr: u32, len: u32) -> bool {
    let end = addr as u64 + len as u64;
    addr >= SSTV.start && end <= SSTV.end as u64
}

/// Orjux：`len` 字节在离线地图包里（或轨迹区）：链接写入按“非更新写”处理，不触发 UPD-16 的迁移标记。
/// 16 MB 外挂（1+16 / 4+16）是 [`MAP`]，4 MB 外挂（1+4）是 [`MAP4`]，两段都算。
pub fn in_map(addr: u32, len: u32) -> bool {
    let end = addr as u64 + len as u64;
    (addr >= MAP.start && end <= TRACK.end as u64) || (addr >= MAP4.start && end <= MAP4.end as u64)
}

/// Whether `len` bytes at `addr` lie wholly inside one of the writable ranges (the link's raw writes, LINK-60).
pub fn writable(addr: u32, len: u32) -> bool {
    let end = addr as u64 + len as u64;
    WRITABLE.iter().any(|r| addr >= r.start && end <= r.end as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlaps(a: &Range<u32>, b: &Range<u32>) -> bool {
        a.start < b.end && b.start < a.end
    }

    /// SAFE-5, UPD-7, decision 333: calibration and the update area are never writable; nothing else below the
    /// update area is out of reach.
    #[test]
    fn protected_ranges_are_not_writable() {
        for w in &WRITABLE {
            for p in [CALIBRATION, BOOT_FONTS, UPDATE_AREA] {
                assert!(!overlaps(w, &p), "{w:x?} overlaps {p:x?}");
            }
        }
        assert!(writable(0, 0x1000) && writable(0xE000, 0x1000) && writable(0x2F_F000, 0x1000));
        assert!(!writable(0xE000, 0x1001) && !writable(0xF000, 1) && !writable(0xFFFF, 2) && !writable(0x30_0000, 1));
        assert!(!writable(0x2F_FFFF, 2) && !writable(u32::MAX, 2), "no wrap");
        // decision 404: the bootloader's fonts, its ASCII glyphs ("UPDATE") at 0x15C000 above all
        assert!(!writable(0x0E_0000, 1) && !writable(0x15_C000, 0x1000) && !writable(0x0D_F000, 0x2000));
        assert!(writable(0x0D_F000, 0x1000) && writable(0x15_D000, 0x1000));
    }

    /// Decision 333's table: the regions tile the chip from 0 to 4 MB in order, each on a sector boundary; the
    /// big ones on 64 KB boundaries; the counts each holds.
    #[test]
    fn regions_tile_the_chip() {        for p in REGIONS.windows(2) {
            assert_eq!(p[0].1.end, p[1].1.start, "{} then {}", p[0].0, p[1].0);
        }
        assert_eq!((REGIONS[0].1.start, REGIONS[REGIONS.len() - 1].1.end), (0, 4 << 20));
        for (n, r) in &REGIONS {
            assert!(r.start % 4096 == 0 && r.end % 4096 == 0, "{n}: sector aligned");
        }
        for r in [CHANNELS, HEARD, MESSAGES, WAYPOINTS, TEXT_PACK, MAILBOX, DICTIONARY, SCREENS, FONTS, EVENT_LOG, SCRATCH_RING, UPDATE_AREA] {
            assert_eq!(r.start % 0x1_0000, 0, "{r:x?}: on a 64 KB boundary");
        }
        assert_eq!(CALIBRATION, 0xF000..0x1_0000, "calibration stays at stock's address");
        assert_eq!(UPDATE_AREA, 0x30_0000..0x40_0000);
        assert_eq!(CHIP_16M, 16 << 20);
        assert_eq!(EXTRA_16M, 0x40_0000..0x100_0000);
        let sectors = |r: &Range<u32>| r.len() as u32 / 4096;
        assert!(sectors(&CHANNELS) * 63 >= 4000, "4,000 channels at 63 a sector");
        assert!(sectors(&ZONES) * 127 >= 512, "512 zones at 127 a sector");
        assert_eq!((sectors(&CONTACTS) * 127, sectors(&WAYPOINTS) * 127), (1016, 2032));
        assert_eq!((sectors(&HEARD) * 31, sectors(&MESSAGES) * 31, sectors(&EVENT_LOG) * 31), (496, 496, 992));
        assert_eq!(sectors(&SCRATCH_RING), 32);
        assert_eq!((SSB_PATCH.len(), LANGUAGES.len(), FT8_QSO.len(), BOOT_IMAGE.len(), FREE.len()), (16 << 10, 16 << 10, 16 << 10, 8 << 10, 72 << 10));
        assert_eq!((BOOT_SCREEN.start, BOOT_SCREEN.end), (SCREENS.start + 0x1_0000, TAIL_TONE.start), "full-screen boot picture before the custom end tone");
        assert_eq!((TAIL_TONE.start, TAIL_TONE.end), (0x27_0000, SCREENS.end), "custom end tone: the screens region's last 64 KB");
        assert_eq!(TAIL_TONE.start & 0xFFF, 0, "sector aligned");
        assert!(BOOT_SCREEN.len() >= 0x12E20, "room for the 240 x 320 picture");
        assert_eq!(TAIL_TONE.len(), 64 << 10);
        assert!(!overlaps(&BOOT_SCREEN, &TAIL_TONE) && SCREENS.start <= BOOT_SCREEN.start && TAIL_TONE.end <= SCREENS.end);
        assert_eq!((AIRLINES.start, AIRLINES.len()), (0x0C_0000, 32 << 10), "ACARS-6: 32 KB at the start of what was free");
        assert!(sectors(&SSTV) >= 3 * 41, "SSTV-4: three pictures of 41 sectors");
        assert!(!overlaps(&V2_HEADER, &LAYOUT_HEADER) && CHANNELS.contains(&V2_HEADER.start), "layout 2's header sits where channels go now");
        assert_eq!(DATA.end, UPDATE_AREA.start);
    }

    /// Orjux: only the 4 KB calibration block can be opened, and a range that crosses either edge is not inside it.
    #[test]
    fn calibration_block_bounds() {
        const S: u32 = 0x1000;
        assert!(in_calibration(CALIBRATION.start, S));
        assert!(in_calibration(CALIBRATION.start + 0x100, 0x40));
        assert!(!in_calibration(CALIBRATION.start - 1, 1));
        assert!(!in_calibration(CALIBRATION.start, 0));
        assert!(!in_calibration(CALIBRATION.end - 1, 2));
        assert!(!in_calibration(CALIBRATION.start, S + 1));
    }

    /// Orjux: to-map writes on both chips skip the migration mark — 16 MB (MAP) and the 4 MB one (MAP4).
    #[test]
    fn map_writes_are_not_data_writes() {
        const S: u32 = 0x1000;
        for (base, end) in [(MAP.start, TRACK.end), (MAP4.start, MAP4.end)] {
            assert!(in_map(base, S) && in_map(end - S, S) && in_map(base + 0x80, 64));
            assert!(!in_map(base - S, S) && !in_map(end - S + 1, S) && !in_map(base, 0));
        }
        assert!(!in_map(SSTV.start, S) && !in_map(LANGUAGES.start, S));
    }
}
