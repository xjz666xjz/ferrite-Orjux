//! MDC-1200 发射波形（报告 2b）：设置页的 MDC ID 以前只存不发，固件里只有接收解码，对端永远解不到。
//!
//! 1200 波特 2-FSK，逻辑 1 是 1800 Hz、逻辑 0 是 1200 Hz；一帧就是 [`crate::mdc::frame`] 的 26 字节。
//! 相位跨位连续（跳变会溅到邻近信道），表和采样函数与 POCSAG 调制器同一套。

use crate::mdc;

/// 1200 波特。
pub const BAUD: u32 = 1200;
/// 逻辑 1 的音。
pub const HZ_ONE: i64 = 1_800;
/// 逻辑 0 的音。
pub const HZ_ZERO: i64 = 1_200;

/// 幅度：`AFSK_AMP` 是台面上量过的 3 kHz 频偏点（数据音频链路），MDC 用同一个点，
/// 比昨天的芯片 FFSK 发生器好估——那一路的 `tone_gain` 是猜的。
pub const AMP: i16 = crate::audio::AFSK_AMP;

/// 前导补几个 0xAA 字节：`mdc::frame` 自带三字节（二十毫秒）前导，对 K6 这样的软解够，
/// 但摩托罗拉是硬件 FFSK，得等 PA 爬升、ALC 稳住再见到同步字；二十毫秒正好卡在爬升沿上，
/// 台面实测就是“K6 能解、摩托罗拉解不了”。补到九字节（六十毫秒）再进同步字。
/// 补的是空中字节 0xAA（交替音），每个字节最后一位都是 0，补够整字节不会动到同步字的差分起点。
pub const PRE_EXTRA: usize = 6;

/// 一帧的采样：26 字节（加补的前导），高位先出。
pub struct Tx {
    bits: [u8; (26 + PRE_EXTRA) * 8],
    n: usize,
    per: u32,
    at: u32,
    phase: u32,
    rate: u32,
    amp: i16,
    /// 反极性（只为测试）。
    swap: bool,
}

impl Tx {
    pub fn new(op: u8, arg: u8, id: u16, rate: u32) -> Self {
        Self::with_amp(op, arg, id, rate, AMP)
    }

    pub fn with_amp(op: u8, arg: u8, id: u16, rate: u32, amp: i16) -> Self {
        let f = mdc::frame(op, arg, id);
        let mut bits = [0u8; (26 + PRE_EXTRA) * 8];
        for i in 0..PRE_EXTRA {
            for k in 0..8 {
                bits[i * 8 + k] = 0xAAu8 >> (7 - k) & 1;
            }
        }
        for (i, b) in f.iter().enumerate() {
            for k in 0..8 {
                bits[PRE_EXTRA * 8 + i * 8 + k] = (b >> (7 - k)) & 1;
            }
        }
        Tx { bits, n: bits.len(), per: (rate / BAUD).max(1), at: 0, phase: 0, rate, amp, swap: false }
    }

    /// 反极性：逻辑 1 走 1200 Hz、0 走 1800 Hz，只为台面上的回环测试（现实里同一条链不会反）。
    pub fn swapped(mut self) -> Self {
        self.swap = true;
        self
    }

    /// 一位多少采样。
    pub fn per_bit(&self) -> u32 {
        self.per
    }

    /// 整帧多少采样。
    pub fn total(&self) -> u32 {
        self.n as u32 * self.per
    }

    /// 下一个采样；`None` 表示这一帧完了。
    pub fn next(&mut self) -> Option<i16> {
        if self.at >= self.total() {
            return None;
        }
        let bit = self.bits[(self.at / self.per) as usize];
        let one = bit == 1;
        let f = if one != self.swap { HZ_ONE } else { HZ_ZERO };
        self.phase = self.phase.wrapping_add((f * (1i64 << 32) / self.rate as i64) as u32);
        self.at += 1;
        Some(((sample(self.phase) as i32 * self.amp as i32) / 12_000) as i16)
    }
}

/// 正弦取样。相位是 32 位整圈；走 `udsp::trig` 的 Q15 表（具名 static，留在快区），
/// 不在中断里逐采样读 `.slow_rodata`：那张 128 B 的常量表会被 `tools/slowcheck.py` 拦下。
/// 早先这里把象限和格号取错（>>26 当格号、>>24 当象限），出来的波形是错的，
/// 屏上看着“有发射”、示波器上也有音，但频率是歪的，谁也解不出来。
fn sample(phase: u32) -> i16 {
    (udsp::trig::cos_sin_phase(phase).1 as i32 * 12_000 / 32_768) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_twenty_six_bytes_of_samples() {
        let mut t = Tx::new(mdc::OP_PTT_PRE, mdc::ARG_PTT, 771, 48_000);
        assert_eq!(t.per_bit(), 40, "1200 baud at 48 kHz is forty samples a bit");
        assert_eq!(t.total(), (26 + PRE_EXTRA) as u32 * 8 * 40);
        let mut n = 0u32;
        let mut lo = 0;
        let mut hi = 0;
        while let Some(s) = t.next() {
            n += 1;
            if s > 1_500 { hi += 1; }
            if s < -1_500 { lo += 1; }
        }
        assert_eq!(n, t.total());
        assert!(hi > 1000 && lo > 1000, "both tones are present: {hi} {lo}");
    }
}
