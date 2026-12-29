//! MDC1200 接收：软件 FFSK 解调（Orjux 0.9.12；beta24 重写）。
//!
//! 为什么不再用 BK4829 的 FFSK 捕获：芯片的调制解调器只有一个 REG_70，DTMF 检测（0 4 3，默认开）占着它，
//! MDC 在 owner 表里优先级最低，`Owners::claim` 永远 Refused——开了 DTMF 就一个 PTT-ID 也听不到；把优先级
//! 抬过 DTMF 又要在每个静噪沿重配调制器（beta11 的开机重启）。判别器音频本来就在 DSP 任务里，直接在这里解。
//!
//! 台面反馈“自己发的 K6 能解、摩托罗拉解不了；别人发的这台全解不出”之后，beta24 把解调整条换掉：
//!
//! - **搬基带**：1500 Hz 正交本振把 1200/1800 两个音搬到 ±300 Hz，六级一阶低通 1.6 kHz 把负频镜像
//!   （-2.7 kHz 附近）压掉三十多 dB。早先那版只两级、压不到 10 dB，镜像把鉴频的相位拽得乱转。
//! - **鉴频**：`Im(z[n]·conj(z[n−1]))` 就是一个采样点的瞬时频偏，1800 Hz 为正、1200 Hz 为负。早先那版用
//!   “两个音各一组一比特正交相关器比能量”，一位只有半个频差周期，两路能量差不到一成，实机上加噪声、
//!   加频偏就一半对一半错，同步字永远撞不上。
//! - **输出不是 sin，是角度**：`cross/(|cross|+|dot|)`（atan2 的有理近似）对相位差是线性的。直接用 sin 时，
//!   对端偏 200 Hz，靠近 1500 Hz 的那一路被压到接近零，那一半的位全瞎；换成角度以后 ±600 Hz 都还平。
//! - **门限跟着两电平走**：两个音过同一个低通幅度差一截，再叠上对端频偏，鉴频输出的“0”“1”两电平相对
//!   零点不对称（台面实测偏 15-20%）。用上下两个包络追出两电平、判决门限取中点；长连码（后导是 32 个 0）
//!   时只有被刷到的那一侧更新，另一侧原地不动，门限不会被拖走——这是早先几版尾巴全错的根因。
//! - **位同步不追边沿，直接用相位库**：一比特分四个相位，四个 32 位移位器各自按自己的节拍收比特，谁先撞上
//!   空中同步字 `04 8D BF 66`（或其反相）就用谁收这一帧。1200 波特两边都硬，一帧 173 ms 内不会漂出眼图，
//!   比“过零重锚 + 半比特后判决”那套稳得多（那套实际是把采样点压在位的边沿上，频偏一来就崩）。
//! - 19 字节收齐交 [`crate::mdc::decode_rx`]：差分、交织、卷积码、CRC。
//!
//! 参数是拿同一份算法在台面上扫出来的：24/48 kHz、±250 Hz 频偏、σ≈1500 的噪声，整帧一位不错；
//! 24 kHz 下 ±600 Hz 也还稳（0.9.12 的 DSP 就是 24 kHz）。

use crate::mdc;
use udsp::trig::{cos_sin, phase_step};

/// 逻辑 1 的音，Hz。
pub const HZ_ONE: u32 = 1_800;
/// 逻辑 0 的音，Hz。
pub const HZ_ZERO: u32 = 1_200;
/// 基带的中心（两音的中点），Hz。
pub const HZ_MID: u32 = (HZ_ZERO + HZ_ONE) / 2;
/// 1200 波特。
pub const BAUD: u32 = 1_200;

/// 一比特的采样数上限（48 kHz 下 40 点）。
const MAX_PER: usize = 40;
/// 半比特窗的上限（噪声平均用）。
const MAX_HALF: usize = MAX_PER / 2;
/// 相位库的相位个数：一比特分四份。
const PHASES: usize = 4;
/// 一帧的比特数（26 字节）。
const FRAME_BITS: usize = 26 * 8;
/// 正交本振之后的低通级数，一阶一级。
const POLES: usize = 6;

/// 空中同步字容错：四字节 32 位里允许错几位（台面：有人的帧就是差一两位，摩托罗拉/建伍自带的解码器
/// 能容忍五个错，我们此前一位不容忍，于是“有的人能解、有的人解不了”）。
const SYNC_TOL: u32 = 2;

/// 空中的同步字，前四字节；反相时用它的补。
const SYNC_AIR: u32 = u32::from_be_bytes([mdc::SYNC_ONAIR[0], mdc::SYNC_ONAIR[1], mdc::SYNC_ONAIR[2], mdc::SYNC_ONAIR[3]]);
const SYNC_AIR_INV: u32 = !SYNC_AIR;

/// 解调器加帧收集器。
pub struct Rx {
    /// 基带本振（1500 Hz）的相位和步进。
    o: u32,
    st: u32,
    /// 六级一阶低通的系数（Q15）和状态。
    k: i32,
    li: [i32; POLES],
    lq: [i32; POLES],
    /// 上一采样的基带 I/Q：鉴频要上一拍。
    pi: i32,
    pq: i32,
    /// 半比特滑动窗里的鉴频输出，及其和。
    ring: [i32; MAX_HALF],
    pos: u16,
    sum: i32,
    half: u16,
    /// 两电平包络和判决门限（窗和直方）。
    hi: i32,
    lo: i32,
    thr: i32,
    /// 门限起步了没有。
    init: bool,
    /// 一比特多少采样、一个相位多少采样、走到第几个采样。
    per: u16,
    step: u16,
    n: u16,
    /// 四个相位各自的 32 位移位器。
    reg: [u32; PHASES],
    /// 已撞上同步的相位（[`PHASES`] 表示还在找）。
    cand: u8,
    /// 这一帧已收的比特数（收不完就丢，回到找同步）。
    got: u16,
    /// 当前字节。
    byte: u8,
    bits: u8,
    inverted: bool,
    bytes: [u8; 19],
    read: u8,
}

impl Rx {
    pub fn new(rate_hz: u32) -> Self {
        let per = (rate_hz / BAUD).max(4).min(MAX_PER as u32) as u16;
        // 六级一阶低通 1.6 kHz：K = 32768·2π·1600/rate，整数除法省掉浮点。
        let k = (329_452_800u32 / rate_hz.max(1)).max(800) as i32;
        Rx {
            o: 0,
            st: phase_step(HZ_MID as u64 * 1_000, rate_hz as u64 * 1_000),
            k,
            li: [0; POLES],
            lq: [0; POLES],
            pi: 0,
            pq: 0,
            ring: [0; MAX_HALF],
            pos: 0,
            sum: 0,
            half: (per / 2).max(2),
            hi: 400,
            lo: -400,
            thr: 0,
            init: false,
            per,
            step: (per / PHASES as u16).max(1),
            n: 0,
            reg: [0; PHASES],
            cand: PHASES as u8,
            got: 0,
            byte: 0,
            bits: 0,
            inverted: false,
            bytes: [0; 19],
            read: 0,
        }
    }

    /// 一段采样。解出一帧就叫一次 `out`（CRC 不过的不会叫）。
    pub fn push(&mut self, x: &[i16], out: impl FnMut(mdc::Packet)) {
        let mut out = out;
        let half = self.half as usize;
        for &s in x {
            let s = s as i32;
            // 正交本振：搬到 1500 Hz 的基带上（cos_sin 是 Q15）。
            let (c, sn) = cos_sin((self.o >> 20) as usize);
            self.o = self.o.wrapping_add(self.st);
            let mut u = (s * c) >> 15;
            let mut v = -((s * sn) >> 15);
            // 六级一阶低通 1.6 kHz：削掉负频镜像（-2.7 kHz），两音本身在 ±300 Hz 要平。
            for i in 0..POLES {
                let (pu, pv) = (self.li[i], self.lq[i]);
                u = pu + (((u - pu) * self.k) >> 15);
                v = pv + (((v - pv) * self.k) >> 15);
                self.li[i] = u;
                self.lq[i] = v;
            }
            // 鉴频：Im + Re(z[n]·conj(z[n−1]))，正=1800 Hz，负=1200 Hz。
            // 输出走 cross/(|cross|+|dot|)：频率对相位差是**线性**的（相当于 atan2 的有理近似），
            // 早先直接用 sin 那一版，对端偏 200 Hz 时低音那头就被压成零，那一侧的眼全没了。
            let dot = u * self.pi + v * self.pq;
            let cross = v * self.pi - u * self.pq;
            (self.pi, self.pq) = (u, v);
            let den = cross.abs() + dot.abs();
            let y = if den == 0 { 0 } else { (cross as i64 * 32_767 / den as i64) as i32 };

            // 半比特滑动窗（噪声平均；窗比一比特短，邻位不进眼图）。
            let p = self.pos as usize;
            self.sum += y - self.ring[p];
            self.ring[p] = y;
            self.pos = if p + 1 == half { 0 } else { (p + 1) as u16 };

            self.n = if self.n + 1 == self.per { 0 } else { self.n + 1 };
            if self.n % self.step != 0 {
                continue;
            }
            let ph = ((self.n / self.step) as usize) % PHASES;
            let bit = self.sum > self.thr;
            if !self.init && self.sum != 0 {
                // 头一个满幅的窗把两电平的量级先定下来，省掉五六十位的爬坡
                // （早先固定从 ±400 起步，信号一大，前几个字节的判决全是错的）。
                self.hi = self.sum.abs();
                self.lo = -self.hi;
                self.thr = 0;
                self.init = true;
            }
            if ph == 0 {
                if bit {
                    self.hi += (self.sum - self.hi) / 4;
                } else {
                    self.lo += (self.sum - self.lo) / 4;
                }
                self.thr = (self.hi + self.lo) / 2;
            }
            if self.cand == PHASES as u8 {
                let r = self.reg[ph] << 1 | bit as u32;
                self.reg[ph] = r;
                let near = (r ^ SYNC_AIR).count_ones();
                let near_inv = (r ^ SYNC_AIR_INV).count_ones();
                if near <= SYNC_TOL || near_inv <= SYNC_TOL {
                    self.cand = ph as u8;
                    self.inverted = near_inv < near;
                    self.got = 0;
                    (self.byte, self.bits, self.read) = (0, 0, 0);
                    self.bytes = [0; 19];
                }
            } else if self.cand as usize == ph {
                self.got += 1;
                if self.got > FRAME_BITS as u16 {
                    self.cand = PHASES as u8; // 这个相位没收到一帧：回去找同步
                    continue;
                }
                self.byte = self.byte << 1 | bit as u8;
                self.bits += 1;
                if self.bits == 8 {
                    if (self.read as usize) < self.bytes.len() {
                        self.bytes[self.read as usize] = self.byte;
                    }
                    self.read += 1;
                    (self.byte, self.bits) = (0, 0);
                    if self.read as usize >= self.bytes.len() {
                        self.frame(&mut out);
                        self.cand = PHASES as u8;
                    }
                }
            }
        }
    }

    /// 19 字节收齐：解码，交给 `out`。
    fn frame(&mut self, out: &mut impl FnMut(mdc::Packet)) {
        let mut d = self.bytes;
        if self.inverted {
            // 反相撞上来的：翻回去，让 decode_rx 只走它自己正极性那一路
            for b in d.iter_mut() {
                *b = !*b;
            }
        }
        let sync = [mdc::SYNC_ONAIR[0], mdc::SYNC_ONAIR[1], mdc::SYNC_ONAIR[2], mdc::SYNC_ONAIR[3]];
        if let Some(p) = mdc::decode_rx(&sync, &d) {
            out(p);
        }
        (self.byte, self.bits, self.read) = (0, 0, 0);
        self.bytes = [0; 19];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mdctx;

    /// 帧后还有几比特静音：真实链路里音频不会正好在一帧的末位断掉。
    fn flush(rx: &mut Rx, got: &mut Option<mdc::Packet>) {
        for _ in 0..200 {
            rx.push(&[0], |p| *got = Some(p));
        }
    }

    fn round_trip(rate: u32, op: u8, id: u16) -> mdc::Packet {
        let mut t = mdctx::Tx::new(op, mdc::ARG_PTT, id, rate);
        let mut rx = Rx::new(rate);
        let mut got = None;
        while let Some(s) = t.next() {
            rx.push(&[s], |p| got = Some(p));
        }
        flush(&mut rx, &mut got);
        got.expect("a frame the transmitter made must decode")
    }

    #[test]
    fn a_ptt_id_comes_back() {
        for rate in [24_000, 48_000] {
            let p = round_trip(rate, mdc::OP_PTT_PRE, 0x1234);
            assert_eq!((p.op, p.arg, p.id), (mdc::OP_PTT_PRE, mdc::ARG_PTT, 0x1234), "rate {rate}");
            let q = round_trip(rate, mdc::OP_PTT_POST, 0xBEEF);
            assert_eq!((q.op, q.arg, q.id), (mdc::OP_PTT_POST, mdc::ARG_PTT, 0xBEEF), "rate {rate}");
        }
    }

    #[test]
    fn a_reversed_polarity_still_decodes() {
        let mut t = mdctx::Tx::new(mdc::OP_PTT_PRE, mdc::ARG_PTT, 0x00FF, 24_000).swapped();
        let mut rx = Rx::new(24_000);
        let mut got = None;
        while let Some(s) = t.next() {
            rx.push(&[s], |p| got = Some(p));
        }
        flush(&mut rx, &mut got);
        let p = got.expect("reversed polarity is still a valid frame");
        assert_eq!(p.id, 255);
    }

    /// 台面实况：对端频偏、加噪声，都要解得出。
    fn real_world(rate: u32, detune: i64, noise: i32, seed: u32, id: u16) -> Option<mdc::Packet> {
        let f = mdc::frame(mdc::OP_PTT_PRE, mdc::ARG_PTT, id);
        let per = rate / BAUD;
        let mut rx = Rx::new(rate);
        let mut got = None;
        let mut phase = 0u32;
        let mut lcg = seed | 1;
        for b in f {
            for k in 0..8 {
                let bit = (b >> (7 - k)) & 1 == 1;
                let hz = if bit { HZ_ONE as i64 + detune } else { HZ_ZERO as i64 + detune };
                for _ in 0..per {
                    phase = phase.wrapping_add((hz * (1i64 << 32) / rate as i64) as u32);
                    let s = (udsp::trig::cos_sin_phase(phase).1 as i32 * 9_000 / 32_768) as i32;
                    lcg = lcg.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    let n = (((lcg >> 8) as i32 & 0x7FF) - 0x400) * noise / 512;
                    rx.push(&[(s + n).clamp(-32_000, 32_000) as i16], |p| got = Some(p));
                }
            }
        }
        flush(&mut rx, &mut got);
        got
    }

    /// Orjux (Dec 13 2026): a burst that lost bits on the air is still the same unit ID — two bits in the sync
    /// and one in the payload, through the real demodulator.
    #[test]
    fn a_lost_bit_or_two_still_decodes() {
        let mut f = mdc::frame(mdc::OP_PTT_PRE, mdc::ARG_PTT, 0x0800);
        f[3] ^= 0x20;
        f[4] ^= 0x04;
        f[12] ^= 0x10;
        let mut rx = Rx::new(24_000);
        let mut got = None;
        let mut phase = 0u32;
        for &b in f.iter() {
            for k in 0..8 {
                let one = (b >> (7 - k)) & 1 == 1;
                let hz = if one { HZ_ONE } else { HZ_ZERO } as i64;
                for _ in 0..20 {
                    phase = phase.wrapping_add(((hz * (1i64 << 32)) / 24_000) as u32);
                    let s = (udsp::trig::cos_sin_phase(phase).1 as i32 * 9_000 / 32_768) as i16;
                    rx.push(&[s], |p| got = Some(p));
                }
            }
        }
        flush(&mut rx, &mut got);
        assert_eq!(got.map(|p| p.id), Some(0x0800), "0800 comes back with three air errors");
    }

    #[test]
    fn detune_and_noise_still_decode() {
        for detune in [150i64, -150, 250, -250] {
            for rate in [24_000, 48_000] {
                let p = real_world(rate, detune, 400, 0x1234_5678, 0x0A0B).expect("detune, still a frame");
                assert_eq!(p.id, 0x0A0B, "detune {detune} rate {rate}");
            }
        }
    }

    #[test]
    fn a_noisy_channel_still_decodes() {
        for rate in [24_000, 48_000] {
            let p = real_world(rate, 0, 1_500, 0x0BAD_F00D, 0x0055).expect("noise at a quiet channel");
            assert_eq!(p.id, 0x0055, "rate {rate}");
        }
    }
}
