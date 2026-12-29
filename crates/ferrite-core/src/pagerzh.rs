//! 寻呼中文：GB2312 汉字（16–87 区，一级常用字 + 二级字）区位码到 Unicode，为 POCSAG 中文寻呼解出可显示的汉字。
//!
//! Orjux 0.9.12-beta10：表是一张 SPI 部件（`gb.bin`，[`crate::part::GBZH`]，`tools/mkgbzh.py` 生成，13,536 字节），
//! 不占 MCU 闪存。原先表编在固件里：一级字 7.5 KB，二级字 6 KB 给卫星过境预测让了路（二级区的字一律解不出）。
//! 主机构建（测试、不带部件的模拟器）读编进来的一份；电台上按字去 SPI flash 读 2 个字节，最近读过的字留在
//! 一张 16 格的小缓存里（一句话里"的、我、你"反复出现）。

/// 16–87 区，每区 94 位：`(zone - 16) * 94 + (pos - 1)`。
#[cfg(not(target_os = "none"))]
pub static TABLE: [u8; 72 * 94 * 2] = *include_bytes!("../../../assets/pagerzh/gb.bin");

#[cfg(target_os = "none")]
mod spi {
    use crate::part;
    use core::sync::atomic::{AtomicU16, AtomicU8, Ordering::Relaxed};

    const N: usize = 16;
    /// 每格的下标（0xFFFF：空）和它的字（0xFFFE：这个区位没有字，读过一次）。
    static KEY: [AtomicU16; N] = [const { AtomicU16::new(0xFFFF) }; N];
    static VAL: [AtomicU16; N] = [const { AtomicU16::new(0) }; N];
    static NEXT: AtomicU8 = AtomicU8::new(0);

    /// 表里第 `i` 个字的 Unicode；读不到 SPI flash（存储任务正占着芯片）时 None。
    pub fn at(i: usize) -> Option<u16> {
        let k = i as u16;
        for j in 0..N {
            if KEY[j].load(Relaxed) == k {
                return hit(VAL[j].load(Relaxed));
            }
        }
        let mut b = [0u8; 2];
        if !part::read_body(&part::GBZH, (i * 2) as u32, &mut b) {
            return None;
        }
        let v = u16::from_le_bytes(b);
        let j = NEXT.fetch_add(1, Relaxed) as usize % N;
        KEY[j].store(0xFFFF, Relaxed);
        VAL[j].store(if v == 0 { 0xFFFE } else { v }, Relaxed);
        KEY[j].store(k, Relaxed);
        hit(v)
    }

    fn hit(v: u16) -> Option<u16> {
        (v != 0 && v != 0xFFFE).then_some(v)
    }
}

/// 区位码（1–94）到 Unicode。Orjux：只带一级字（16–55 区，3,755 个常用字），二级字（56–87 区）为省
/// 6 KB 闪存让给卫星过境预测而不带，落在二级区的一律 None。
pub fn unicode(zone: u8, pos: u8) -> Option<u16> {
    if !(16..=87).contains(&zone) || !(1..=94).contains(&pos) {
        return None;
    }
    let i = (zone as usize - 16) * 94 + pos as usize - 1;
    #[cfg(not(target_os = "none"))]
    let cp = u16::from_le_bytes([TABLE[i * 2], TABLE[i * 2 + 1]]);
    #[cfg(target_os = "none")]
    let cp = spi::at(i)?;
    (cp != 0).then_some(cp)
}

/// Unicode → GB2312 区位码 (区, 位), the reverse of [`unicode`]. Scans the same table (host: the built-in copy;
/// radio: 64-byte reads of the SPI part). Called from the UI task when a page is prepared, not from interrupt
/// context. None for a character outside GB2312 16–87 区 (or when the SPI chip is busy).
pub fn encode(cp: u16) -> Option<(u8, u8)> {
    #[cfg(not(target_os = "none"))]
    {
        let mut i = 0;
        while i < TABLE.len() / 2 {
            if u16::from_le_bytes([TABLE[i * 2], TABLE[i * 2 + 1]]) == cp {
                return Some(((i / 94 + 16) as u8, (i % 94 + 1) as u8));
            }
            i += 1;
        }
        None
    }
    #[cfg(target_os = "none")]
    {
        const TOTAL: usize = 72 * 94;
        let mut buf = [0u8; 64];
        let mut i = 0;
        while i < TOTAL {
            let n = (TOTAL - i).min(buf.len() / 2);
            if !crate::part::read_body(&crate::part::GBZH, (i * 2) as u32, &mut buf[..n * 2]) {
                return None;
            }
            let mut j = 0;
            while j < n {
                if u16::from_le_bytes([buf[j * 2], buf[j * 2 + 1]]) == cp {
                    let k = i + j;
                    return Some(((k / 94 + 16) as u8, (k % 94 + 1) as u8));
                }
                j += 1;
            }
            i += n;
        }
        None
    }
}
