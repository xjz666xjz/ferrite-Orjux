//! FT4/FT8 on `esftx` (bg7nzl, 0.1.2): the streaming receiver, the candidates it queues, and the text side
//! (payload <-> line, tones for the transmitter) that `uft8` used to provide.
//!
//! `esftx` filters, FFTs and scores the audio band inside [`WaterfallReceiver::push_24k`], so the DSP task pays
//! the search and only the LDPC belongs to the UI task: [`WaterfallReceiver::decode_step`] takes one queued
//! candidate per call, which is the 8 ms slice `firmware/src/tasks/ft8.rs` asks for. `start_ms` and
//! `freq_hz_tenths` are milliseconds from the capture's first sample and audio Hz x 10.
//!
//! `esftx` is `no_std`, has no unsafe and no third-party dependencies; its receiver is `13 KB` of `f32`-free
//! integer state, which the pool zeroes and then [`WaterfallReceiver::init_in_place`]s in place (ferrite#73).

use core::mem::ManuallyDrop;

use esftx::{Candidate, Config, Decoder, Mode, Payload, SampleRate};

use crate::decoders::RATE_HZ;
use crate::msg::Ft8Mode;

/// One hop: the feeding-count unit for handoff timing (not an `esftx` FT4 row, which is 12 ms).
pub const HOP_MS: i64 = 80;
/// Samples per hop at 24 kHz.
pub const HOP_SAMPLES: u32 = RATE_HZ / 1000 * HOP_MS as u32;
/// Hops in a full FT8 capture (14.24 s): the DSP task hands the receiver to the UI task here.
pub const WF_HOPS: u16 = 178;
/// Hops in a full FT4 capture (7.04 s), leaving the UI task time before the 7.5 s slot boundary.
pub const WF_HOPS_FT4: u16 = 88;
/// Minimum capture for the late-slot partial handoff: 100 hops (8 s) for FT8, 70 hops (5.6 s) for FT4.
pub const PARTIAL_HOPS: u16 = 100;
pub const PARTIAL_HOPS_FT4: u16 = 70;
/// Candidates waiting for the UI task. One hop can emit one per track found, and the DSP task keeps finding
/// while the UI decodes in 8 ms slices: eight is a burst's worth at the pool's RAM.
pub const QUEUE: usize = 8;
/// LDPC iterations per candidate (`esftx`'s own example takes 25 on FT8).
const ITERATIONS: u8 = 25;
/// Longest line `decode_message` keeps: `<11-char> <11-char> R-15`.
const LINE_MAX: usize = 40;

/// One decode, in the units the pool's callers read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaterfallHit {
    pub payload: [u8; 10],
    pub freq_hz_tenths: u16,
    /// Candidate frame start in milliseconds from the capture's first sample (`esftx` already compensates
    /// its FIR group delay).
    pub start_ms: i16,
    pub snr_db: i8,
}

/// A decoded line, `esftx`'s own text, bounded so it fits a stack slot.
pub struct Text {
    b: [u8; LINE_MAX],
    n: u8,
}

impl Text {
    pub fn as_bytes(&self) -> &[u8] {
        &self.b[..usize::from(self.n)]
    }

    pub fn as_str(&self) -> &str {
        // SAFETY: `esftx`'s message text is `&str` and this copies its bytes verbatim.
        unsafe { core::str::from_utf8_unchecked(self.as_bytes()) }
    }

    pub fn len(&self) -> usize {
        usize::from(self.n)
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }
}

/// The Wide FT8 receiver: `esftx`'s search plus the queue its candidates wait in.
pub struct WaterfallReceiver {
    /// Settings the receiver was last reset with (rate, tone order). `capture` stays 0: it only tags candidates.
    cfg: Config,
    /// Oldest queued candidate sits at `head`; `count` are live.
    queue: [Candidate; QUEUE],
    head: u8,
    count: u8,
    /// Samples fed since the last reset: `hops()` is this over [`HOP_SAMPLES`].
    samples: u32,
    rx: ManuallyDrop<esftx::Receiver>,
    dec: ManuallyDrop<Decoder>,
}

const _: () = assert!(!core::mem::needs_drop::<WaterfallReceiver>());

impl WaterfallReceiver {
    /// 24 kHz FT8 (the default on init/reset); [`Self::set_mode`] switches the stream to FT4.
    const CFG: Config = Config::new(Mode::Ft8, SampleRate::Hz24000);

    /// Initialise over bytes the pool has zeroed, with no 13 KB stack temporary (ferrite#73).
    pub fn init_in_place(&mut self) {
        self.cfg = Self::CFG;
        self.clear();
    }

    /// Restart the capture: hop 0 is the next sample fed.
    pub fn reset_in_place(&mut self) {
        self.clear();
    }

    fn clear(&mut self) {
        self.samples = 0;
        self.head = 0;
        self.count = 0;
        // Zeroed bytes plus `reset` is `new`: every field either resets here or reads 0 as empty.
        let Self { rx, .. } = self;
        rx.reset(self.cfg);
    }

    /// Switch between FT8 and FT4; a real change restarts the capture under the new stream config.
    pub fn set_mode(&mut self, mode: Ft8Mode) {
        let m = if mode.is_ft4() { Mode::Ft4 } else { Mode::Ft8 };
        if self.cfg.mode != m {
            self.cfg.mode = m;
            self.clear();
        }
    }

    /// Hops after which a full capture is handed to the UI task (FT8 178, FT4 88).
    pub fn handoff_hops(&self) -> u16 {
        if self.cfg.mode == Mode::Ft4 { WF_HOPS_FT4 } else { WF_HOPS }
    }

    /// Minimum hops for the late-slot partial handoff.
    pub fn partial_hops(&self) -> u16 {
        if self.cfg.mode == Mode::Ft4 { PARTIAL_HOPS_FT4 } else { PARTIAL_HOPS }
    }

    /// Reverse the tone order for radios whose audio spectrum is mirrored.
    pub fn set_invert_tones(&mut self, invert: bool) {
        if self.cfg.inverted != invert {
            self.cfg.inverted = invert;
            self.clear();
        }
    }

    /// `esftx` searches 200-2900 Hz on every hop: the Wide windows' centre does not tune it, so this is nothing.
    pub fn set_center_hz(&mut self, _hz: u16) {}

    /// Completed 80 ms rows since the capture started.
    pub fn hops(&self) -> u16 {
        (self.samples / HOP_SAMPLES).min(u32::from(u16::MAX)) as u16
    }

    /// Feed the DSP task's block: the search runs here, the candidates wait for [`Self::decode_step`].
    pub fn push_24k(&mut self, pcm: &[i16]) {
        self.samples = self.samples.saturating_add(pcm.len() as u32);
        let Self { rx, queue, head, count, .. } = self;
        rx.push(pcm, |c| {
            if *count as usize >= QUEUE {
                return;
            }
            let i = (*head as usize + *count as usize) % QUEUE;
            queue[i] = c;
            *count += 1;
        });
    }

    /// The UI task is about to drain the queue: `esftx` filled it while pushing, so there is nothing to start.
    pub fn start_decode(&mut self) {}

    /// Decode one queued candidate; `true` while more wait.
    pub fn decode_step(&mut self, mut emit: impl FnMut(WaterfallHit)) -> bool {
        let Some(c) = self.pop() else { return false };
        self.drain(&c, &mut emit);
        self.count != 0
    }

    /// Decode everything queued, `uft8`'s one-shot form for the simulator and the tests.
    pub fn decode(&mut self, mut emit: impl FnMut(WaterfallHit)) {
        while let Some(c) = self.pop() {
            self.drain(&c, &mut emit);
        }
    }

    fn pop(&mut self) -> Option<Candidate> {
        if self.count == 0 {
            return None;
        }
        let c = self.queue[usize::from(self.head)];
        self.head = (self.head + 1) % QUEUE as u8;
        self.count -= 1;
        Some(c)
    }

    fn drain(&mut self, c: &Candidate, emit: &mut impl FnMut(WaterfallHit)) {
        let Some(payload) = self.dec.decode(c, ITERATIONS) else { return };
        emit(WaterfallHit {
            payload: payload.to_bytes(),
            freq_hz_tenths: (c.hz * 10.0).clamp(0.0, f32::from(u16::MAX)) as u16,
            start_ms: c.start_ms.clamp(0, i64::from(i16::MAX)) as i16,
            snr_db: c.snr_db,
        });
    }
}

/// Unpack `payload` into one line, type 1 (standard) and the free-text and hashed forms `esftx` renders.
pub fn decode_message(payload: &[u8; 10]) -> Option<Text> {
    let message = Payload::from_bytes(*payload)?.message()?;
    let src = message.as_str().as_bytes();
    let n = src.len().min(LINE_MAX);
    let mut b = [0u8; LINE_MAX];
    b[..n].copy_from_slice(&src[..n]);
    Some(Text { b, n: n as u8 })
}

/// Pack a standard (type 1) line: `call_to` `call_de` `extra`, the shapes the QSO engine sends.
pub fn encode_std(call_to: &str, call_de: &str, extra: &str) -> Option<[u8; 10]> {
    let mut line = Line::new();
    line.push(call_to)?;
    line.push(" ")?;
    line.push(call_de)?;
    if !extra.is_empty() {
        line.push(" ")?;
        line.push(extra)?;
    }
    encode_message(line.as_str()?)
}

/// Pack an uppercase structured line as written ("CQ BG7NZL OL34", "BG7NZL K1ABC -10").
pub fn encode_message(text: &str) -> Option<[u8; 10]> {
    Payload::pack(text).ok().map(|p| p.to_bytes())
}

/// The 79 FT8 tones, including both ramp symbols.
pub fn encode_tones(payload: &[u8; 10], tones: &mut [u8; 79]) {
    let Some(payload) = Payload::from_bytes(*payload) else {
        tones.fill(0);
        return;
    };
    *tones = payload.ft8_tones();
}

/// The 105 FT4 tones, including both ramp symbols.
pub fn encode_tones_ft4(payload: &[u8; 10], tones: &mut [u8; 105]) {
    let Some(payload) = Payload::from_bytes(*payload) else {
        tones.fill(0);
        return;
    };
    *tones = payload.ft4_tones();
}

/// Encode the selected mode's tones into the 105-byte TX buffer (FT8 fills the first 79 bytes, FT4 all 105).
pub fn encode_tones_mode(mode: Ft8Mode, payload: &[u8; 10], tones: &mut [u8; 105]) {
    let Some(payload) = Payload::from_bytes(*payload) else {
        tones.fill(0);
        return;
    };
    if mode.is_ft4() {
        *tones = payload.ft4_tones();
    } else {
        tones[..79].copy_from_slice(&payload.ft8_tones());
    }
}

/// Line buffer for [`encode_std`]: FT8's longest standard sentence is 34 characters.
struct Line {
    b: [u8; LINE_MAX],
    n: usize,
}

impl Line {
    const fn new() -> Self {
        Self { b: [0; LINE_MAX], n: 0 }
    }

    fn push(&mut self, s: &str) -> Option<()> {
        let end = self.n + s.len();
        self.b.get_mut(self.n..end)?.copy_from_slice(s.as_bytes());
        self.n = end;
        Some(())
    }

    fn as_str(&self) -> Option<&str> {
        core::str::from_utf8(&self.b[..self.n]).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_lines_round_trip() {
        for line in ["CQ BG7NZL OL34", "BG7NZL K1ABC -10", "BG7NZL K1ABC R-10", "BG7NZL K1ABC RR73", "CQ BG7NZL"] {
            let payload = encode_message(line).unwrap_or_else(|| panic!("pack {line}"));
            let text = decode_message(&payload).unwrap_or_else(|| panic!("unpack {line}"));
            assert_eq!(text.as_str(), line, "{line}");
        }
    }

    #[test]
    fn encode_std_matches_the_engine_shapes() {
        let cq = encode_std("CQ", "BG7NZL", "OL34").expect("CQ");
        assert_eq!(decode_message(&cq).unwrap().as_str(), "CQ BG7NZL OL34");
        let report = encode_std("K1ABC", "BG7NZL", "-10").expect("report");
        assert_eq!(decode_message(&report).unwrap().as_str(), "K1ABC BG7NZL -10");
        assert!(encode_std("K1ABC", "BG7NZL", "").is_some());
        assert!(encode_std("K1ABC", "not a call", "").is_none());
    }

    #[test]
    fn tones_are_the_standard_frame() {
        let payload = encode_message("CQ BG7NZL OL34").expect("pack");
        let mut tones = [9u8; 79];
        encode_tones(&payload, &mut tones);
        assert_eq!(&tones[..7], &[3, 1, 4, 0, 6, 5, 2], "the first Costas block");
        assert!(tones.iter().all(|&t| t < 8));
    }

    #[test]
    fn the_receiver_starts_at_hop_zero() {
        // The pool's own path: zeroed bytes, then `init_in_place` (ferrite#73).
        let mut rx: WaterfallReceiver = unsafe { core::mem::zeroed() };
        rx.init_in_place();
        assert_eq!(rx.hops(), 0);
        rx.push_24k(&[0; HOP_SAMPLES as usize]);
        assert_eq!(rx.hops(), 1);
        assert!(!rx.decode_step(|_| panic!("silence decodes")));
        rx.reset_in_place();
        assert_eq!(rx.hops(), 0);
    }

    #[test]
    fn the_receiver_fits_the_pool() {
        let bytes = core::mem::size_of::<WaterfallReceiver>();
        std::println!("esftx slot: {bytes} B (receiver {} B)", core::mem::size_of::<esftx::Receiver>());
        assert!(bytes <= crate::decoders::BUDGET, "{bytes} B");
    }

    #[test]
    fn ft4_stream_decodes_a_slot_at_24k() {
        extern crate std;
        use std::vec::Vec;
        let payload = encode_message("CQ BG7NZL OL63").expect("pack");
        let tones = Payload::from_bytes(payload).expect("payload").ft4_tones();
        let t0 = HOP_SAMPLES as usize * 0 + 12_000; // 500 ms nominal FT4 start
        let sym = 24_000 * 48 / 1000;
        let total = 24_000 * 75 / 10;
        let mut pcm = Vec::new();
        pcm.resize(total, 0i16);
        let mut phase = 0.0f64;
        let step = core::f64::consts::TAU / 24_000.0;
        let mut at = t0;
        for &tone in tones.iter() {
            let f = 1_500.0 + f64::from(tone) * (1_000.0 / 48.0);
            for _ in 0..sym {
                if at < pcm.len() {
                    pcm[at] = (phase.sin() * 9_000.0) as i16;
                }
                phase += step * f;
                at += 1;
            }
        }
        let mut rx: WaterfallReceiver = unsafe { core::mem::zeroed() };
        rx.init_in_place();
        rx.set_mode(Ft8Mode::Ft4);
        assert_eq!(rx.handoff_hops(), WF_HOPS_FT4);
        for chunk in pcm.chunks(192) {
            rx.push_24k(chunk);
            if rx.hops() >= rx.partial_hops() {
                break;
            }
        }
        let mut hits = Vec::new();
        rx.decode(|h| hits.push(h));
        assert!(hits.iter().any(|h| h.payload == payload), "no FT4 decode; hits={}", hits.len());
        let hit = hits.iter().find(|h| h.payload == payload).unwrap();
        assert!((i32::from(hit.start_ms) - 500).abs() <= 30, "start_ms={}", hit.start_ms);
        std::println!("ft4 hit: start_ms={} hz={} snr={}", hit.start_ms, hit.freq_hz_tenths, hit.snr_db);
    }
}
