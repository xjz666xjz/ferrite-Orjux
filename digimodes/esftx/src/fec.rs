// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use crate::{
    tables::{EDGES, PARITY},
    Candidate, Mode, Payload,
};

fn crc(bits: u128) -> u16 {
    // Keep the CRC-14 left justified in a 16-bit register. Ten bytes
    // supply 77 data bits and three of the five required padding bits.
    const fn step(r: u16) -> u16 {
        (r << 1) ^ if r & 0x8000 != 0 { 0x2757 << 2 } else { 0 }
    }
    const NIBBLE: [u16; 16] = {
        let mut table = [0; 16];
        let mut i = 0;
        while i < 16 {
            table[i] = step(step(step(step((i as u16) << 12))));
            i += 1;
        }
        table
    };
    let mut r = 0u16;
    for byte in Payload(bits).to_bytes() {
        r ^= u16::from(byte) << 8;
        for _ in 0..2 {
            r = (r << 4) ^ NIBBLE[(r >> 12) as usize];
        }
    }
    step(step(r)) >> 2
}

impl Payload {
    /// Systematic LDPC codeword in transmission order, one bit per byte.
    pub fn codeword(self, _mode: Mode) -> [u8; 174] {
        let data = self.bits();
        let word = (data << 14) | u128::from(crc(data));
        let lo = word as u32;
        let mid = (word >> 32) as u32;
        let hi = (word >> 64) as u32;
        let mut bits = [0; 174];
        // Work backwards from the low bit: two full words and 27 bits.
        for (chunk, mut value) in bits[..91].rchunks_mut(32).zip([lo, mid, hi]) {
            for bit in chunk.iter_mut().rev() {
                *bit = (value & 1) as u8;
                value >>= 1;
            }
        }
        for (bit, &[a, b, c]) in bits[91..].iter_mut().zip(&PARITY) {
            *bit = (((a & lo) ^ (b & mid) ^ (c & hi)).count_ones() & 1) as u8;
        }
        bits
    }

    /// Logical tones, including all three synchronization blocks.
    pub fn ft8_tones(self) -> [u8; 79] {
        let mut tones = [0; 79];
        self.fill_tones(Mode::Ft8, &mut tones);
        tones
    }

    fn fill_tones(self, mode: Mode, mut dst: &mut [u8]) {
        let mut tone = [0; 8];
        for (i, &label) in mode.labels().iter().enumerate() {
            tone[label as usize] = i as u8;
        }
        let n = mode.bits_per_symbol();
        let bits = self.codeword(mode);
        let groups = bits.chunks_exact(29 * n);
        let tail = mode.sync(groups.len());
        for (i, group) in groups.enumerate() {
            let sync = mode.sync(i);
            dst[..sync.len()].copy_from_slice(sync);
            let (out, rest) = dst[sync.len()..].split_at_mut(29);
            for (symbol, chunk) in out.iter_mut().zip(group.chunks_exact(n)) {
                let label = chunk.iter().fold(0, |v, &bit| 2 * v + bit as usize);
                *symbol = tone[label];
            }
            dst = rest;
        }
        dst.copy_from_slice(tail);
    }
}

/// Reusable layered normalized min-sum decoder. One instance per worker.
pub struct Decoder {
    belief: [i16; 174],
    feedback: [i8; 522],
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub const fn new() -> Self {
        Self {
            belief: [0; 174],
            feedback: [0; 522],
        }
    }

    /// Accept only a nonzero codeword satisfying all checks and the CRC.
    /// `iterations` is per attempt. Only failed FT4 candidates with a
    /// significant fallback displacement can get a second attempt.
    /// Zero checks the original hard decisions once, without correction.
    pub fn decode(&mut self, c: &Candidate, iterations: u8) -> Option<Payload> {
        self.decode_once(c, iterations)
    }

    /// One attempt with a strict iteration budget and unmodified soft bits.
    pub fn decode_once(&mut self, c: &Candidate, iterations: u8) -> Option<Payload> {
        self.load(c);
        self.attempt(c.mode, iterations)
    }

    fn load(&mut self, c: &Candidate) {
        for (value, &sample) in self.belief.iter_mut().zip(&c.soft) {
            *value = sample as i16;
        }
        self.feedback.fill(0);
    }

    fn attempt(&mut self, _mode: Mode, iterations: u8) -> Option<Payload> {
        for pass in 0..=iterations {
            if self.valid() {
                let mut word = 0u128;
                for chunk in self.belief[..91].rchunks(32).rev() {
                    let part = chunk.iter().fold(0u32, |w, &b| (w << 1) | u32::from(b < 0));
                    word = (word << 32) | u128::from(part);
                }
                let data = word >> 14;
                if word == 0 || crc(data) != (word & 0x3fff) as u16 {
                    return None;
                }
                return Some(Payload(data));
            }
            if pass != iterations {
                self.sweep();
            }
        }
        None
    }

    fn valid(&self) -> bool {
        rows().all(|row| {
            row.iter()
                .fold(0i16, |p, &col| p ^ self.belief[col as usize])
                >= 0
        })
    }

    fn sweep(&mut self) {
        let mut offset = 0;
        for row in rows() {
            let messages = &mut self.feedback[offset..offset + row.len()];
            offset += row.len();
            let (mut low, mut next) = (i16::MAX, i16::MAX);
            let mut sign = 0;
            // Remove the previous check contribution to get extrinsic inputs.
            for (&col, &old) in row.iter().zip(messages.iter()) {
                let v = &mut self.belief[col as usize];
                *v -= i16::from(old);
                sign ^= *v;
                let a = v.abs();
                next = next.min(low.max(a));
                low = low.min(a);
            }
            // Only two possible magnitudes per check. Normalize once per
            // minimum, outside the edge loop; both inputs are nonnegative.
            let normalize = |x: i16| ((3 * x + 2) >> 2).min(127);
            let common = normalize(low);
            let alternate = normalize(next);
            for (&col, msg) in row.iter().zip(messages) {
                let v = &mut self.belief[col as usize];
                let strength = if v.abs() == low { alternate } else { common };
                let update = if sign ^ *v < 0 { -strength } else { strength };
                *msg = update as i8;
                *v += update;
            }
        }
    }
}

fn rows() -> impl Iterator<Item = &'static [u8]> {
    let (short, long) = EDGES.split_at(59 * 6);
    short
        .as_chunks::<6>()
        .0
        .iter()
        .map(|r| r.as_slice())
        .chain(long.as_chunks::<7>().0.iter().map(|r| r.as_slice()))
}

