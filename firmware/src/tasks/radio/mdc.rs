//! MDC1200 PTT-ID listening (MDC-3, Orjux Dec 8 2026): the active slot's chip modem, the pass the transmit side's
//! FFSK burst needs at the other end. The codec (`ferrite_core::mdc::decode_rx`) is receive-complete; what this
//! adds is the modem set-up, the 19 bytes after the four-byte sync, and the packet to the UI task.
//!
//! Passive: the modem's owner table gives it the chip only while no other decoder (DTMF, the pager, SAME) and no
//! key-up wants it (`Use::Mdc`'s rank is the lowest), so a radio that listens for pages or SAME keeps them.

use super::*;
use ferrite_core::mdc;

/// A burst read in progress: the 19 bytes after the sync (the fifth sync byte, 14 payload, 4 post-preamble), and
/// when the sync came, for the fallback timing read.
pub(super) struct MdcState {
    chip: Option<u8>,
    at: Option<(u8, Freq10)>,
    /// Bytes still to read and bytes read into `buf`.
    left: u8,
    read: u8,
    words: u8,
    at_sync: u32,
    buf: [u8; 19],
    /// The last FIFO clear, so an idle noisy channel doesn't leave it full (ms).
    cleared: u32,
    /// The squelch's edges per chip, for the sharing with DTMF ([`Radio::mdc_listen`]).
    open: [bool; 2],
    open_at: [u32; 2],
    shut_at: [u32; 2],
}

impl MdcState {
    pub(super) const fn new() -> Self {
        MdcState {
            chip: None,
            at: None,
            left: 0,
            read: 0,
            words: 0,
            at_sync: 0,
            buf: [0; 19],
            cleared: 0,
            open: [false; 2],
            open_at: [0; 2],
            shut_at: [0; 2],
        }
    }
}

/// No sync this long after a burst: the transmission ended (a frame is 127 ms at 1200 baud).
const GAP_MS: u32 = 400;
/// The FIFO's clear between bursts: a noisy idle channel fills it, and a burst starting on a full FIFO is lost.
const CLEAR_MS: u32 = 200;
/// Orjux (Dec 11 2026, the "MDC 并未解码" report): while DTMF detection (0 4 3, on by default) holds the modem, MDC
/// listens in the first 300 ms of a carrier (the PTT-ID that opens a transmission) and the 300 ms after it drops
/// (a post-ID still in the squelch tail); DTMF has the rest of the call. Before this, DTMF's higher rank took the
/// modem on every chip and MDC never armed at all, so a Motorola's ID was never seen while DTMF was on.
const HEAD_MS: u32 = 300;
const TAIL_MS: u32 = 300;

impl Radio {
    /// beta18：芯片 MODEM 那一路退役了（REG_70 与 DTMF 检测共用一个寄存器，DTMF 默认开就永远轮不到 MDC）。
    /// 接收改成 DSP 任务里的软件解调（`ferrite_core::mdcrx`），不再占芯片、也不再看静噪沿。这两个口子留给
    /// tick 里的调用点，空转。
    pub(super) fn mdc_listen(&self, _n: u8, _now: u32) -> bool {
        false
    }

    pub(super) fn mdc_tick(&mut self, _now: u32, _sq: &[bool; 2]) {}

    #[allow(dead_code)]
    /// MDC-3: each tick, the modem listening on the active slot's chip while it receives (not while that slot
    /// scans: every step would re-arm it), then its flags: a sync starts the 19-byte read, the FIFO's words fill it,
    /// and a packet whose CRC passes goes to the UI task. Set up again after each burst, and after a retune or wake.
    /// Whether MDC may hold a chip now: always with DTMF detection off (it has the modem to itself), else in the
    /// carrier's head and tail ([`HEAD_MS`], [`TAIL_MS`]) — the windows a PTT-ID is sent in.
    #[allow(dead_code)]
    fn mdc_listen_chip(&self, n: u8, now: u32) -> bool {
        if !self.dtmf_on {
            // Orjux 0.9.12-beta13 (Dec 12 2026): beta11 held the modem for MDC the whole call whenever 0 8 8 6 was
            // set, and such a radio restarted in a loop from power-on (the Radio task re-arming the modem on each
            // squelch edge, starving the task that feeds the watchdog). The windows below are beta10's again. A
            // post-ID that ends a call needs an answer of its own later: not the shared modem.
            return true;
        }
        let n = n as usize & 1;
        if self.mdc.open[n] {
            now.wrapping_sub(self.mdc.open_at[n]) <= HEAD_MS
        } else {
            now.wrapping_sub(self.mdc.shut_at[n]) <= TAIL_MS
        }
    }

    #[allow(dead_code)]
    fn mdc_tick_chip(&mut self, now: u32, sq: &[bool; 2]) {
        // The squelch's edges, for the windows above (this tick's `sq`, read before anything claims the chip).
        for n in 0..2usize {
            let o = sq[n];
            if o && !self.mdc.open[n] {
                self.mdc.open_at[n] = now;
            } else if !o && self.mdc.open[n] {
                self.mdc.shut_at[n] = now;
            }
            self.mdc.open[n] = o;
        }
        #[cfg(feature = "bench")]
        if self.fsk.is_some() {
            return; // TERM-43: the bench's modem test has the modem meanwhile
        }
        // An exclusive mode (HF, satellites, ACARS, FT8, the scope, the counter, tone search, the crossband
        // repeater) has the chips: its own tick runs, and the listener stays off (its park released it once).
        #[cfg(feature = "tx")]
        let busy = self.xb.is_some();
        #[cfg(not(feature = "tx"))]
        let busy = false;
        let busy = busy
            || self.hf.is_some()
            || self.sat.is_some()
            || self.acars.is_some()
            || self.ft8.is_some()
            || self.scope.is_some()
            || self.counter.is_some()
            || self.tsearch.is_some();
        let active = self.active;
        let scanning = busy || self.scans.get(active as usize).is_some_and(|s| s.running());
        let chip = if scanning {
            None
        } else {
            (0..2u8).find(|&n| self.has(n) && self.tuned[n as usize].is_some_and(|(s, f)| s == active && f != 0))
        };
        let at = chip.and_then(|n| self.tuned[n as usize]);
        if chip != self.mdc.chip || at != self.mdc.at {
            if let Some(n) = chip {
                self.own.again(n, Use::Mdc); // a new chip or frequency: the modem set up again
            }
            (self.mdc.chip, self.mdc.at) = (chip, at);
            (self.mdc.left, self.mdc.read, self.mdc.words) = (0, 0, 0);
        }
        let acts = self.own_step(Use::Mdc, [
            chip == Some(0) && self.mdc_listen(0, now),
            chip == Some(1) && self.mdc_listen(1, now),
        ]);
        let Some(n) = chip else { return };
        match acts[n as usize] {
            Act::SetUp(_) => {
                (self.mdc.left, self.mdc.read, self.mdc.words) = (0, 0, 0);
                self.mdc.cleared = now;
                return radio_chip::mdc_arm(&mut self.chip(n));
            }
            Act::Keep => {}
            _ => return, // another decoder, transmit or a parked chip
        }
        let flags = self.chip(n).interrupts();
        if flags & int::FSK_SYNC != 0 {
            (self.mdc.left, self.mdc.read, self.mdc.words, self.mdc.at_sync) = (19, 0, 0, now);
        }
        // Words come two bytes each; the FIFO holds 8. A word is read once its time is up (the flags can lag a
        // slow tick), and everything left at the modem's done. The last word's second byte is padding.
        let due = if self.mdc.left > 0 { (now.wrapping_sub(self.mdc.at_sync) * 1200 / 16_000).saturating_sub(1) as u8 } else { 0 };
        let mut want = due.saturating_sub(self.mdc.words);
        if flags & int::FSK_RX_DONE != 0 {
            want = 8;
        }
        for _ in 0..want.min(8).min(((self.mdc.left as u16 + 1) / 2) as u8) {
            let w = self.chip(n).fsk_read();
            self.mdc_word(w);
            self.mdc.words = self.mdc.words.saturating_add(1);
        }
        if self.mdc.left == 0 && self.mdc.read >= 19 {
            if let Some(p) = self.mdc_decode() {
                let _ = crate::tasks::dsp::MDC.try_send(p);
            }
            (self.mdc.left, self.mdc.read, self.mdc.words) = (0, 0, 0);
            radio_chip::mdc_rearm(&mut self.chip(n));
        } else if self.mdc.left > 0 && now.wrapping_sub(self.mdc.at_sync) > GAP_MS {
            // Truncated (the carrier went away inside the burst): back to listening.
            (self.mdc.left, self.mdc.read, self.mdc.words) = (0, 0, 0);
            radio_chip::mdc_rearm(&mut self.chip(n));
        } else if self.mdc.left == 0 && now.wrapping_sub(self.mdc.cleared) > CLEAR_MS {
            // Idle: keep the FIFO empty for the next burst's sync.
            radio_chip::mdc_clear(&mut self.chip(n));
            self.mdc.cleared = now;
        }
    }

    /// The burst decoded. The transmit side packs words MSB first (`u16::from_be_bytes`); the chip's FIFO order is
    /// its own, so the other order and the bits within each byte are tried too — a wrong guess fails the CRC, it
    /// never shows a wrong ID (a random 19-byte frame passes 1 in 65536, four guesses 1 in 16384 of a sync).
    fn mdc_decode(&self) -> Option<mdc::Packet> {
        let sync = [mdc::SYNC_ONAIR[0], mdc::SYNC_ONAIR[1], mdc::SYNC_ONAIR[2], mdc::SYNC_ONAIR[3]];
        for swapped in [false, true] {
            let mut a = self.mdc.buf;
            if swapped {
                for i in (0..18).step_by(2) {
                    a.swap(i, i + 1);
                }
            }
            for reversed in [false, true] {
                let mut d = a;
                if reversed {
                    for b in d.iter_mut() {
                        *b = b.reverse_bits();
                    }
                }
                if let Some(p) = mdc::decode_rx(&sync, &d) {
                    return Some(p);
                }
            }
        }
        None
    }

    /// One FIFO word into the burst, MSB first (the transmit side packs `u16::from_be_bytes`), stopping at 19.
    fn mdc_word(&mut self, w: u16) {
        for b in [(w >> 8) as u8, w as u8] {
            if self.mdc.left == 0 {
                break;
            }
            if (self.mdc.read as usize) < self.mdc.buf.len() {
                self.mdc.buf[self.mdc.read as usize] = b;
                self.mdc.read += 1;
            }
            self.mdc.left -= 1;
        }
    }

    /// MDC-3: an exclusive mode has the chips: the listener lets go of its chip (its modem off), as the pager does.
    pub(super) fn mdc_park(&mut self) {
        if let Some(n) = self.own.chip_of(Use::Mdc) {
            let awake = self.tuned[n as usize].is_some();
            if let Some(off) = self.own.release(n, Use::Mdc, awake).filter(|_| self.has(n)) {
                radio_chip::own_off(&mut self.chip(n), off);
            }
        }
        self.mdc.chip = None;
        self.mdc.at = None;
        (self.mdc.left, self.mdc.read) = (0, 0);
    }
}
