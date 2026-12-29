//! POCSAG through the BK4829's own FSK modem (DEC-23, decision 453): on the chip that has slot C in Pager mode.

use super::*;
use ferrite_core::pagerrx::PagerRx;

/// The pager receiver: the speed asked (0: off), the chip and what it is tuned to (a change ends the frame), the frame
/// being read. Whether the modem is set up is the owner table's (TX-49.2).
pub(super) struct PagerState {
    pub(super) baud: u16,
    pub(super) chip: Option<u8>,
    at: Option<(u8, Freq10)>,
    /// Words of this frame still to read, and when the last came (ms).
    left: u16,
    last: u32,
    /// When the frame's sync was seen (ms) and the words read since: the words are read as they fall due (16 bits
    /// each at the speed), not on the FIFO's almost-full flag, which the modem doesn't always raise (bench, Nov 24,
    /// 2026).
    at_sync: u32,
    read: u16,
    rx: PagerRx,
}

impl PagerState {
    pub(super) const fn new() -> Self {
        PagerState { baud: 0, chip: None, at: None, left: 0, last: 0, at_sync: 0, read: 0, rx: PagerRx::new(1200) }
    }
}

impl Radio {
    /// DEC-23: each tick, the modem set up on slot C's chip when the owner table gives it the chip (TX-49.2: after any
    /// retune or wake, a key-up, the bench's test, an exclusive mode), then its flags: a sync starts a frame (POCSAG's batches, each behind its own sync, read on in one frame), its words read as they fall due,
    /// and the modem set up again where the transmission ended. Pages go to the UI task as the DSP task's did
    /// ([`crate::tasks::dsp::PAGES`]).
    pub(super) fn pager_tick(&mut self, now: u32) {
        #[cfg(feature = "bench")]
        if self.fsk.is_some() {
            return; // TERM-43: the bench's modem test has the modem meanwhile
        }
        let baud = self.pager.baud;
        // C, held as the APRS slot is (AprsSlot: Pager mode holds C the same way, DEC-20)
        let (tuned, c) = (self.tuned, self.aprs_slots);
        let chip = if baud != 0 { (0..2u8).find(|&n| tuned[n as usize].is_some_and(|(s, f)| c & 1 << s != 0 && f != 0)) } else { None };
        let at = chip.and_then(|n| tuned[n as usize]);
        if chip != self.pager.chip || at != self.pager.at || baud != self.pager.rx.baud() && chip.is_some() {
            // the frame in progress ends; at a new speed the modem is set up again (a new chip or frequency is
            // set up again anyway: the claim, or the retune)
            if let Some(n) = chip {
                self.own.again(n, Use::Pager);
            }
            self.pager_end();
            (self.pager.chip, self.pager.at, self.pager.left) = (chip, at, 0);
            self.pager.rx = PagerRx::new(if baud == 0 { 1200 } else { baud });
        }
        // TX-49.2: the chip let go of (its modem off) or claimed
        let acts = self.own_step(Use::Pager, [chip == Some(0), chip == Some(1)]);
        let Some(n) = chip else { return };
        match acts[n as usize] {
            Act::SetUp(_) => {
                self.pager.left = 0;
                return radio_chip::pager_arm(&mut self.chip(n), baud);
            }
            Act::Keep => {}
            _ => return, // someone else has it: set up when it comes free
        }
        let flags = self.chip(n).interrupts();
        if flags & int::FSK_SYNC != 0 {
            // polarity: from the batch's idle codewords (PagerRx), not REG_0B (bench, Nov 24, 2026)
            self.pager.rx.sync(|p| {
                let _ = crate::tasks::dsp::PAGES.try_send(p);
            });
            (self.pager.left, self.pager.last, self.pager.at_sync, self.pager.read) = (ferrite_core::pagerrx::FRAME_BYTES / 2, now, now, 0);
        }
        // the words due by now: a word is 16 bits; one more word's time in hand, so a word is whole in the FIFO
        let due = if self.pager.left > 0 { (now.wrapping_sub(self.pager.at_sync) * baud as u32 / 16_000).saturating_sub(1) as u16 } else { 0 };
        for _ in 0..due.saturating_sub(self.pager.read).min(8).min(self.pager.left) {
            self.pager.read += 1;
            self.pager.left -= 1;
            self.pager.last = now;
            let w = self.chip(n).fsk_read();
            self.pager.rx.word(w, |p| {
                let _ = crate::tasks::dsp::PAGES.try_send(p);
            });
        }
        if self.pager.left > 0 && self.pager.rx.over() {
            // the transmission ended inside the frame (no sync where the next batch's belongs): receive off and on
            // doesn't end a frame (bench, Nov 24, 2026), the modem off and set up again does
            self.pager.left = 0;
            let mut bk = self.chip(n);
            bk.fsk_off();
            radio_chip::pager_arm(&mut bk, baud);
        } else if flags & int::FSK_RX_DONE != 0 && self.pager.left == 0 {
            radio_chip::pager_rearm(&mut self.chip(n), baud);
        } else if self.pager.left == 0 {
            // no frame: keep the FIFO empty for the next one's sync
            radio_chip::pager_clear(&mut self.chip(n), baud);
            if now.wrapping_sub(self.pager.last) > ferrite_core::pagerrx::gap_ms(self.pager.rx.baud()) {
                self.pager_end();
                self.pager.last = now;
            }
        }
    }

    /// TERM-43's `fsk` run ended (`fsk_stop`): its set-up and its `fsk off` left the modem as the pager didn't, so
    /// the pager sets it up again next tick (without this it stayed deaf until slot C retuned).
    #[cfg(feature = "bench")]
    pub(super) fn pager_after_fsk(&mut self) {
        self.pager.left = 0;
        if let Some(n) = self.pager.chip {
            self.own.again(n, Use::Pager);
        }
    }

    /// DEC-23.1: an exclusive mode (HF, satellites, ACARS, the crossband repeater, the scope, the counter, tone
    /// search) has the chips, and its tick runs instead of [`Self::pager_tick`]: the pager lets go of its chip (its
    /// modem off; a chip asleep keeps it, not set up, until it wakes: this runs every tick of the mode), so the mode
    /// doesn't receive through a chip armed for pages, and the decoders set up again once home is back
    /// (`Owners::park`).
    pub(super) fn pager_park(&mut self) {
        if let Some(n) = self.own.chip_of(Use::Pager) {
            let awake = self.tuned[n as usize].is_some();
            if let Some(off) = self.own.release(n, Use::Pager, awake).filter(|_| self.has(n)) {
                radio_chip::own_off(&mut self.chip(n), off);
            }
        }
        self.own.park();
        if self.pager.chip.take().is_none() {
            return;
        }
        self.pager_end();
        (self.pager.at, self.pager.left) = (None, 0);
    }

    /// Orjux (Dec 12 2026): a key-up on the chip the page decoder holds. The decoder lets go first — its modem off,
    /// the frame in progress dropped — so the transmission isn't refused as one already under way (the owner table
    /// gave the chip to `Use::Pager`, not to `Use::Tx`, and the key-up came back `Blocked::Keyed`); the next
    /// [`Self::pager_tick`] sets it up again, as `pager_baud` is still the one asked.
    pub(super) fn pager_yield(&mut self) {
        if let Some(n) = self.own.chip_of(Use::Pager) {
            let awake = self.tuned[n as usize].is_some();
            if let Some(off) = self.own.release(n, Use::Pager, awake).filter(|_| self.has(n)) {
                radio_chip::own_off(&mut self.chip(n), off);
            }
        }
        if self.pager.chip.take().is_none() {
            return;
        }
        self.pager_end();
        (self.pager.at, self.pager.left) = (None, 0);
    }

    /// The transmission ended: the page in progress to the UI task.
    fn pager_end(&mut self) {
        self.pager.rx.end(|p| {
            let _ = crate::tasks::dsp::PAGES.try_send(p);
        });
    }
}

/// Orjux 0.9.16-beta21: a page transmitted by the BK4829's own FSK modem (see `pocsagtx`'s module comment for
/// why the DAC path could not reach a real pager). Holds the modem settings for `pager_tx_end` and, at high
/// speeds, the page that follows the extra preamble frames (Orjux Dec 22 2026).
#[cfg(feature = "tx")]
pub(super) struct PagerTx {
    chip: u8,
    fsk: bk4829::Fsk,
    page_fsk: bk4829::Fsk,
    regs: radio_chip::PagerTxRegs,
    fill: u8,
    /// Preamble-only frames still to start before the page frame (0: the page is on the air now).
    pre_left: u8,
    address: u32,
    function: u8,
    text: [u8; ferrite_core::pocsagtx::BODY_MAX],
    n: u8,
    numeric: bool,
    invert: bool,
    done: bool,
}

#[cfg(feature = "tx")]
impl Radio {
    /// Each keyed tick: take a page the UI left in `chan::PAGE_TX` (only on a data key-up), load it into the
    /// modem FIFO, then wait for `int::FSK_TX_DONE` and tell the UI through `chan::PAGE_DONE`. At 1600/2400 baud
    /// it sends two full alternating preamble frames before the page so a high-speed pager's battery-saving
    /// cycle catches the preamble.
    pub(super) fn pager_tx_poll(&mut self) {
        use ferrite_core::pocsagtx;
        if self.pager_tx.is_none() {
            if self.path.keyed().is_none() || self.tx.data.is_none() {
                return;
            }
            let Some(pocsagtx::Job::Page { address, function, baud, text, n, numeric, invert }) =
                crate::chan::PAGE_TX.try_take()
            else {
                return;
            };
            let Some(chip) = self.tx.chip else { return };
            let n = (n as usize).min(pocsagtx::BODY_MAX);
            let text_slice = &text[..n];
            let fill = pocsagtx::hw_fill(invert);
            let len = (pocsagtx::page_hw_words(address, function, text_slice, numeric) * 2) as u16;
            let page_fsk = radio_chip::pager_tx_fsk(baud, len, fill);
            let pre = pocsagtx::hw_preamble_frames(baud);
            log(b"page fsk, 100 baud ", baud as u32 / 100);
            log(b"page fsk bytes ", len as u32);
            let (fsk, regs) = if pre > 0 {
                let pre_fsk = radio_chip::pager_tx_fsk(baud, (pocsagtx::HW_PREAMBLE_FRAME_WORDS * 2) as u16, fill);
                let regs = radio_chip::pager_tx_preamble(&mut self.chip(chip), &pre_fsk, fill);
                log(b"page preamble frames ", pre as u32);
                (pre_fsk, regs)
            } else {
                let regs = radio_chip::pager_tx_page(&mut self.chip(chip), &page_fsk, address, function, text_slice, numeric, invert);
                (page_fsk, regs)
            };
            let mut body = [0u8; pocsagtx::BODY_MAX];
            body[..n].copy_from_slice(text_slice);
            self.pager_tx = Some(PagerTx { chip, fsk, page_fsk, regs, fill, pre_left: pre, address, function, text: body, n: n as u8, numeric, invert, done: false });
            return;
        }
        let Some(p) = self.pager_tx.as_ref() else { return };
        if p.done || !self.has(p.chip) {
            return;
        }
        let (chip, fsk, regs, pre_left, fill) = (p.chip, p.fsk, p.regs, p.pre_left, p.fill);
        let page_fsk = p.page_fsk;
        let (address, function, text, n) = (p.address, p.function, p.text, p.n as usize);
        let (numeric, invert) = (p.numeric, p.invert);
        if self.chip(chip).interrupts() & int::FSK_TX_DONE == 0 {
            return;
        }
        if pre_left > 0 {
            // The frame that just finished was a preamble-only one: next another, or the page itself.
            let left = pre_left - 1;
            if left > 0 {
                radio_chip::pager_tx_preamble_frame(&mut self.chip(chip), &fsk, fill);
            } else {
                radio_chip::pager_tx_page_frame(&mut self.chip(chip), &page_fsk, address, function, &text[..n], numeric, invert);
                if let Some(p) = self.pager_tx.as_mut() {
                    p.fsk = page_fsk;
                    p.pre_left = 0;
                }
                return;
            }
            if let Some(p) = self.pager_tx.as_mut() {
                p.pre_left = left;
            }
            return;
        }
        radio_chip::pager_tx_end(&mut self.chip(chip), &fsk, regs);
        if let Some(p) = self.pager_tx.as_mut() {
            p.done = true;
        }
        crate::chan::PAGE_DONE.signal(true);
        log(b"page fsk done", 0);
    }

    /// The key-up ended (normally after `PAGE_DONE`, or cut short): stop the modem if still sending.
    pub(super) fn pager_tx_stop(&mut self) {
        if let Some(p) = self.pager_tx.take() {
            if !p.done && self.has(p.chip) {
                radio_chip::pager_tx_end(&mut self.chip(p.chip), &p.fsk, p.regs);
                log(b"page fsk cut", 0);
            }
        }
    }
}
