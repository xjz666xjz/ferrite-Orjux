//! Transmit (the `tx` build).

use super::*;

/// The `tx` build's transmit side (manual chapter 15).
#[cfg(feature = "tx")]
impl Radio {
    /// TX-42: every PTT input (PTT A PE3, PTT B PE2, the connector's PE6; low when pressed) has read released
    /// since boot.
    /// SAFE-14: one held from boot for over 1 s is reported stuck (`TxLive::ptt_stuck`, the UI's notice; a cable
    /// log line with its name when that changes) until let go.
    pub(super) fn ptt_seen_released(&mut self) -> bool {
        use ferrite_radio::ptt;
        let was = self.tx.ptt.open();
        let ok = self.tx.ptt.look(ptt_pressed());
        if ok && !was {
            log(b"ptt released since boot", 0);
        }
        let stuck = self.tx.ptt.stuck(now_ms() as u32);
        // The high nibble keeps what was stuck since boot, so the UI names it even when released before it looked.
        let was = self.live.tx.ptt_stuck;
        self.live.tx.ptt_stuck = ferrite_core::stuck::latch(was, stuck);
        if stuck != was & ferrite_core::stuck::NOW {
            // "ptt stuck: PTT A + side PTT 5" (the bits last), "ptt stuck: let go 0" (no formatter: this task stays
            // in the fast flash).
            let mut t = [0u8; 36];
            t[..11].copy_from_slice(b"ptt stuck: ");
            let k = if stuck == 0 {
                t[11..18].copy_from_slice(b"let go ");
                18
            } else {
                let k = (11 + ptt::names(stuck, &mut t[11..35])).min(35);
                t[k] = b' ';
                k + 1
            };
            log(&t[..k], stuck as u32);
        }
        ok
    }

    /// SND-12.7 (decision 430): the mic for this key-up from the PTT pressed (`ferrite_radio::ptt::mic_src`), the
    /// route (PE1) set to it; put back at the unkey ([`Radio::unkeyed`]).
    pub(super) fn mic_route(&mut self) -> u8 {
        let src = ferrite_radio::ptt::mic_src(acc_plugged(), ptt_pressed());
        crate::board::ACC_ROUTE.write(src == ferrite_core::msg::MIC_SRC_SPK);
        // SND-12.7: the radio's mic is silenced while PB8 is on; a speaker mic holds it on, so let it go.
        let radio = src == ferrite_core::msg::MIC_SRC_RADIO;
        super::RADIO_MIC.store(radio, core::sync::atomic::Ordering::Relaxed);
        if radio {
            crate::board::AMP_EN[0].write(false);
        }
        src
    }

    /// The battery for transmit (PWR-20): the PA1 reading against the calibration's gauge.
    pub(super) fn battery_ok(&mut self) -> bool {
        use crate::hal::adc;
        if !self.tx.adc {
            adc::init();
            self.tx.adc = true;
        }
        self.tx.gauge.tx_ok(adc::read(adc::CH_PA1))
    }

    /// `Act::ChipTx`: the chip already holds the TX frequency and tone; key it with the microphone and read back
    /// REG_30, the frequency, REG_3B and REG_36 before the PA (TX-7, decision 97), with stock's REG_36 for the level
    /// ({0x7F, 0x57, 0x57}[level], `analysis/calibration.md`).
    pub(super) fn key_chip(&mut self, n: u8) -> bool {
        if !self.has(n) {
            return false;
        }
        if let Some(tune) = self.ft8_tx_expect(n) {
            return match radio_chip::key_carrier(&mut self.chip(n), false, tune) {
                Ok(()) => true,
                Err(r) => {
                    log(b"ft8 tx read-back wrong, reg ", r as u32);
                    crate::diag::log(crate::diag::kind::RADIO_ERR, 1, r as u16);
                    false
                }
            };
        }
        // The frequency both key-up paths wrote just before the plan ran (`transmit`, `xb_key`).
        let Some((_, freq)) = self.tuned[n as usize] else {
            return false;
        };
        let high = self.tx.data.unwrap_or(self.tx.power[self.live.tx.slot as usize % 4]) == 2;
        // CAL-12, CAL-13: the chip holds the trimmed word (`tx_chip_setup`).
        let freq = self.tx.cal.map_or(freq, |c| c.tx_word(freq));
        let want = radio_chip::TxExpect { freq, reg3b: self.tx.reg3b[n as usize], narrow: self.tx.narrow };
        match radio_chip::key_mic(&mut self.chip(n), high, &want) {
            Ok(()) => true,
            Err(r) => {
                log(b"tx read-back wrong, register ", r as u32);
                crate::diag::log(crate::diag::kind::RADIO_ERR, 2, r as u16);
                false
            }
        }
    }

    /// TONE-21.1, TONE-21.2: keyed with the microphone off (`Act::MicOff`, before the PA ramp): the sequence on the
    /// speaker, the speaker off, the guard, then the microphone on with its read-back. PTT let go during it: a cut
    /// (no end tone, CW ID or carrier hold), the microphone never opened.
    async fn permit_key_up(&mut self, n: u8) {
        if !self.permit_play(true, || ptt_pressed() == 0).await {
            self.transmit_cut().await;
            self.tx.permit_cut = true;
            return;
        }
        // Orjux: AM's chip modulator stays off for the whole over; the microphone returns only on the next FM
        // key-up (the envelope is on the PA).
        if self.tx.am {
            return;
        }
        let (_, mic_ok) = radio_chip::keyed_tone(&mut self.chip(n), None, None, false); // REG_30 straight to the mic (TX-46)
        if !mic_ok {
            log(b"tx mic read-back failed, chip ", n as u32);
        crate::diag::log(crate::diag::kind::RADIO_ERR, 3, n as u16);
        }
    }

    /// TX-30.6/TX-38.1: local warning beep while still keyed (timeout pre-alert or duty limit near): the microphone
    /// is quiet for it (~0.2 s on air), the beep goes from DAC1 to the speaker only.
    async fn tx_warn(&mut self) {
        let Some(n) = self.tx.chip.filter(|&n| self.has(n)) else { return };
        if self.tx.data.is_some() || self.tx.dial.is_some() || self.tx.dialled {
            return;
        }
        radio_chip::keyed_quiet(&mut self.chip(n));
        speaker(true);
        crate::hal::tone::start(txseq::WARN_HZ as u32, self.beep_level);
        Timer::after_millis(txseq::WARN_MS as u64).await;
        crate::hal::tone::stop();
        speaker(false);
        Timer::after_millis(ferrite_core::permit::GUARD_MS as u64).await;
        let (_, mic_ok) = radio_chip::keyed_tone(&mut self.chip(n), None, None, false);
        if !mic_ok {
            log(b"tx mic read-back failed, chip ", n as u32);
        }
        log(b"tx warning beep, chip ", n as u32);
    }

    /// LINK-20, TX-47: unkey as a cut (a remote key-up whose keepalive or session was lost): no end tone, CW ID or
    /// carrier hold, as the timeout's.
    pub(super) async fn transmit_cut(&mut self) {
        let now = now_ms() as u32;
        let mut st = Steps::default();
        self.test_audio_off();
        let cfg = self.tx_cfg();
        self.tx.seq.cut(&cfg, &mut self.path, now, &mut st);
        self.run(&st).await;
        self.unkeyed();
    }

    /// Key up or unkey a slot (3 = HF mode's frequency); `data`: a data key-up at that power level (APRS).
    pub(super) async fn transmit(&mut self, slot: u8, on: bool, data: Option<u8>, sound: bool) {
        let now = now_ms() as u32;
        let mut st = Steps::default();
        // TONE-21.2: PTT let go during a talk permit unkeyed it as a cut already: the UI's release is done.
        if core::mem::take(&mut self.tx.permit_cut) && !on && self.path.keyed().is_none() {
            return;
        }
        if !on {
            self.pager_tx_stop(); // Orjux beta21: a page still in the modem stops before the unkey steps
            self.test_audio_off(); // TERM-33: the test signal ends at the release, before the unkey's steps
            // MDC-1: the PTT-ID after the voice, while the carrier is still up.
            if self.tx.mdc.0 & 2 != 0 && self.tx.data.is_none() && !self.tx.dialled {
                if let Some(n) = self.tx.chip {
                    self.mdc_send(n, ferrite_core::mdc::OP_PTT_POST).await;
                }
            }
            // Orjux: the DTMF PTT-ID after the voice, while the carrier is still up.
            if self.tx.dtmf_id_mode & 2 != 0 && self.tx.data.is_none() && !self.tx.dialled && self.tx.dtmf_id_len > 0 {
                self.dtmf_id_send().await;
            }
            let cfg = self.tx_cfg();
            self.tx.seq.release(&cfg, &mut self.path, now, &mut st);
            self.run(&st).await;
            if self.tx.data.is_some() && self.aprs_slots & 1 << slot != 0 {
                self.watcher.after_tx(now_ms() as u32); // APRS-21.4: listen for its digipeat or ack
            }
            // TONE-8.1: its end tone plays on the speaker after the next tick has the receivers back (the main loop)
            self.tx.end_heard.ptt_unkeyed();
            self.unkeyed();
            return;
        }
        self.tx.end_heard.key_up(); // TONE-8.1: nothing from an earlier transmission plays after this one
        // Orjux (Dec 12 2026): the page decoder gives its chip up before the key-up, or a page could not be sent at
        // all (the key-up came back as one already under way, "slot C taken").
        self.pager_yield();
        if let Some(c) = crate::chan::TX_CAL.try_take() {
            (self.tx.cal, self.tx.gauge) = c;
        }
        let Some((f, region, extend, confirmed)) = self.tx.plan.take() else {
            return self.refuse(slot, Refusal::Locked);
        };
        if !self.ptt_seen_released() {
            return self.refuse(slot, Refusal::PttAtBoot);
        }
        let s = slot as usize % 4;
        let home = slot < SLOTS as u8;
        let rx = if home { self.slots[s].freq } else { f };
        // TERM-33: a PTT key-up with a test armed goes out as a data key-up (REG_7D 0x34, the audio stage after the
        // PA ramp, no end tone or ID) at the slot's power, still a person's (the emergency prompt holds); the
        // arming is used up only once the key-up is made.
        #[cfg(feature = "bench")]
        let test = if data.is_none() { self.tx.test } else { None };
        // TERM-43: `fsk tx`'s frames armed, Dry TX still on: a data key-up as a test's.
        #[cfg(feature = "bench")]
        let fsk = data.is_none() && test.is_none() && self.fsk_tx_armed();
        #[cfg(feature = "bench")]
        let testing = test.is_some() || fsk;
        #[cfg(not(feature = "bench"))]
        let testing = false; // TERM-38: `txtest` is a bench build's
        // TX audit F11: the UI's refusals made again here from the Radio task's own state. HF mode: AM on chip 1
        // is receive only; the SI4732's frequencies and modes (HF-24) and HF mode already left refuse.
        let hf = if home { None } else { Some(self.hf) };
        let am = if home { self.slots[s].am } else { self.hf.is_some_and(|h| h.mode == 2) };
        let req = Req {
            tx: f,
            rx,
            kind: if data.is_some() || testing { TxKind::Data } else { TxKind::Voice },
            person: data.is_none(),
            confirmed, // only the emergency prompt's second PTT (TX-3, TX-35)
            am,
            rx_only: home && self.slots[s].rx_only,
            busy: home && self.slots[s].busy && self.live.slots[s].carrier, // SQL-13.1: a carrier, not level 0 or monitor
            hf_si: hf.is_some_and(|h| h.is_none_or(|h| h.si)),
            si_on: self.si.mode().is_some() && self.hf.is_none(),
            region,
            extend,
            cal_ok: self.tx.cal.is_some(),
            cal_window: self.tx.cal.is_some_and(|c| c.in_window(f)),
            batt_ok: self.battery_ok(),
            // Orjux: an AM carrier is continuous, not a spoken burst, so its average PA current is the worst case.
            // At High the PA browned the radio out on 2 m (the 144 MHz AM key-up that restarted it) and on 10 m;
            // an AM over keys at Low whatever the slot says. Everything below 64 MHz (10 m, 6 m, CB — chip 1's
            // HF work mode) is Low too: the PA's match there is poor, and a page's one-second continuous FSK at
            // High restarted a radio on 29.6 just as the AM carrier did.
            power: if am || f < ferrite_core::freq::mhz(64) { 0 } else { data.unwrap_or(self.tx.power[s]).min(2) },
        };
        if let Err(r) = self.tx.seq.check(&req, &self.path, now) {
            return self.refuse(slot, r);
        }
        // SSTV-5.6: only a key-up that passed the checks is this one's: a PTT refused during an SSTV picture had made the
        // picture's unkey a voice one (end tone, CW ID)
        self.tx.data = data;
        // TX-11 (TX audit F16): the PA lookup refuses outside its rows, before anything is touched.
        // CAL-6.1: a band whose curves failed a check is locked (the rest of the radio transmits).
        let pa = match self.tx.cal.map(|c| c.pa(f, req.power)) {
            Some(Ok(pa)) => pa,
            Some(Err(why)) => return self.refuse(slot, why),
            None => return self.refuse(slot, Refusal::NotCalibrated),
        };
        // The chip for the TX frequency: tuned there with the slot's tone, before the plan keys it.
        let n = Sel::tx(f).chip();
        if !self.has(n) {
            return self.refuse(slot, Refusal::Locked);
        }
        // TX-43 (TX audit F9): the cable stops before the key-up, not after it; the snapshot after this command
        // sets RF_STATE as it turned out. GPS-22 (F15): PB10 low now, as stock's PTT press (0x0801C6D4).
        crate::chan::RF_STATE.fetch_or(crate::chan::RF_BUSY_KEYED, core::sync::atomic::Ordering::Relaxed);
        crate::tasks::gps::pb10_low_now();
        // Orjux：数据发射监听喇叭改到所有发射检查通过、真正准备 keyed 之后再开（见下），避免被拒绝的 key-up
        // 把功放留在打开状态；unkeyed() 里对数据发射统一关掉。
        // PWR-4: no Battery Save sleep from here on; decision 111: the other chip sleeps while keyed, unless a kept
        // slot (APRS mode's C) has it. The receive tick wakes what it needs after the unkey.
        let a = self.save.activity(now_ms());
        self.apply(a).await;
        let kept = self.kept();
        if !self.tuned[n as usize ^ 1].is_some_and(|(s, _)| (s as usize) < SLOTS && kept & 1 << s != 0) {
            self.tune_chip(n ^ 1, None).await;
        }
        self.tuned[n as usize] = Some((slot, f)); // not the receive frequency: retuned after the unkey
        self.ldo_on(n);
        let tone = self.tx.tone[s];
        // The keyed slot's bandwidth (HF mode's NFM is its mode 1).
        let narrow = if slot < SLOTS as u8 { self.slots[s].narrow } else { self.hf.is_some_and(|h| h.mode == 1) };
        self.tx_take(n);
        let setup = self.tx_chip_setup(f, narrow, tone, data.is_some() || testing);
        radio_chip::tx_setup(&mut self.chip(n), &setup);
        self.tx.pre_raised = (setup.pre != ferrite_core::vox::PRE_STOCK).then_some(n); // VOX-15.3: put back at the unkey
        self.rx_set[n as usize] = None; // SQL-18.10: the next receive tune is the full one
        // APRS-14 (decision 135): an APRS burst (a data key-up) goes out with the `data` TX audio set-up, as
        // `txtest`'s `data`; a test with `flat` or `data` its own; both put back at the unkey. `afsk-bk` and `voice`
        // leave the chip's voice settings.
        #[cfg(feature = "bench")]
        let filters = ferrite_core::txtest::key_up_filters(data.is_some(), test);
        #[cfg(not(feature = "bench"))]
        let filters = ferrite_core::txfilters::aprs_filters(data.is_some());
        if let Some(f) = filters {
            self.tx.test_regs = Some((n, radio_chip::tx_test_filters(&mut self.chip(n), f)));
        }
        // TERM-33.15, TERM-33.16: a test's `bypass` (REG_47<0>, the soft limiter off) and its equaliser's gain
        // stages (REG_7D, REG_40), over the set-up just made; put back at the unkey before it.
        #[cfg(feature = "bench")]
        if let Some(t) = test.filter(|t| filters.is_some() && (t.bypass || t.eq != ferrite_core::txeq::Eq::Off)) {
            let dev = (t.eq != ferrite_core::txeq::Eq::Off).then(|| t.eq.deviation());
            self.tx.test_extra = Some((n, radio_chip::tx_test_extra(&mut self.chip(n), t.bypass, t.eq.mic_steps(), dev)));
        }
        // TERM-42.3: the bench's held registers over the transmit set-up too, last, so a transmit-side register can
        // be pinned for a whole key-up (the mic boost search, Nov 23, 2026); the unkey's retune writes them again.
        #[cfg(feature = "bench")]
        {
            let holds = self.holds;
            for (r, v) in holds.into_iter().filter(|h| h.0 != 0) {
                self.chip(n).write(r, v);
            }
        }
        self.tx.pa = pa;
        self.tx.am = req.am; // AM over: the PA ramp starts the envelope on DAC2 (hal::am)
        self.tx.fault = false;
        let mic_src = self.mic_route(); // SND-12.7: the PTT pressed picks the mic
        self.live.tx = TxLive { keyed: false, slot, mic: 0, refused: None, refusals: self.live.tx.refusals, dtmf_sent: self.live.tx.dtmf_sent, voice: self.live.tx.voice, ptt_stuck: self.live.tx.ptt_stuck, mic_src };
        (self.tx.slot, self.tx.dialled) = (slot, false);
        // TONE-21.3: a talk permit for a voice key-up with a PTT held (not VOX or a remote key-up, which hold none),
        // a sequence set and no bench test on DAC1; the sequencer gates the microphone for a person's voice only.
        let permit = !testing && data.is_none() && ptt_pressed() != 0 && !req.am && ferrite_core::permit::any(&self.permit);
        let r = self.tx.seq.key_gated(&req, permit, &mut self.path, now, &mut st);
        if let Err(r) = r {
            self.unkeyed();
            return self.refuse(slot, r);
        }
        log(b"tx key khz ", f / 100);
        // Orjux：检查都过了再开监听功放（APRS 等数据发射），并确保 unkeyed() 一定会关。
        speaker(sound && self.user_mute & 1 << 2 == 0);
        crate::diag::log(crate::diag::kind::TX_KEY, (f / 100_000).min(0xFFFF) as u16,
            (slot as u16 & 0xF) | ((data.is_some() as u16) << 4) | ((sound as u16) << 5) | ((req.am as u16) << 6) | ((pa as u16) << 8));
        // Orjux: show TX from the key-up itself, not after the path's chip read-back and PA ramp. A refusal or a
        // fault below puts it back in `unkeyed`.
        self.live.tx.keyed = true;
        self.run(&st).await;
        if self.tx.fault {
            let mut st = Steps::default();
            self.tx.seq.safe(&mut self.path, now_ms() as u32, &mut st);
            self.run(&st).await;
            self.unkeyed();
            return self.refuse(slot, Refusal::Locked);
        }
        // MDC-1: the PTT-ID before the voice, on the keyed chip; the mic follows once the burst is over.
        if self.tx.mdc.0 & 1 != 0 && self.tx.data.is_none() {
            self.mdc_send(n, ferrite_core::mdc::OP_PTT_PRE).await;
        }
        // Orjux: the DTMF PTT-ID before the voice, on the keyed chip; the mic follows once it is out.
        if self.tx.dtmf_id_mode & 1 != 0 && self.tx.data.is_none() && self.tx.dtmf_id_len > 0 {
            self.dtmf_id_send().await;
        }
        self.tx.chip = Some(n);
        // TONE-21: no bench test runs with it (`testing` is false), so nothing below follows a cut.
        if permit {
            self.permit_key_up(n).await;
        }
        // TERM-33: DAC1 plays the test from here to the release (PC12 high meanwhile, PB8 already on); `afsk-bk`
        // is the keyed chip's tone generator instead, timed by TMR5 (`afskbk`), DAC1 and PC12 untouched.
        // TERM-34: the suite runs step by step from here (`suite`), DAC1 and TMR5 as its steps ask.
        #[cfg(feature = "bench")]
        if let Some(t) = test {
            self.tx.test = None;
            if t.signal == ferrite_core::txtest::Signal::Suite {
                self.suite_start(n, &setup);
            } else if let Some(g) = ferrite_core::txtest::Gen::from_arm(&t) {
                self.tx.test_playing = true;
                crate::tasks::dsp::TXTEST.signal(Some((g, t.eq)));
            } else {
                self.afsk_bk_start(n, t.level);
            }
            log(b"txtest playing ", t.signal as u32 + 1);
        }
        #[cfg(feature = "bench")]
        if fsk {
            self.fsk_key_up(n);
        }
    }

    /// MDC-1: one Motorola MDC1200 PTT-ID packet on the keyed radio, 1200 baud FFSK (1200 Hz = 0, 1800 Hz = 1).
    /// beta18: software modulation — the DSP task plays the whole 26-byte frame out of DAC1 (preamble, five sync
    /// bytes, the CRC-checked payload), the TX audio on the data chain's flat filters while it plays.
    #[cfg(feature = "tx")]
    async fn mdc_send(&mut self, n: u8, op: u8) {
        // beta18：不再用芯片的 FFSK 调制器——REG_70 和 DTMF 检测抢同一个寄存器，tone_word 也是猜的。26 字节
        // 1200 波特 FFSK 由 DSP 任务按 DAC1 直接播（与寻呼/图片同一条路），播的时候把 TX 音频换成数据链的平直
        // 滤波：语音那套预加重会把 1800/1200 抬成两副样子，对端能量判决就歪了。
        let id = self.tx.mdc.1;
        // beta22：MDC 走完整的数据音频链（平直滤波、关 MIC AGC/ALC、数据 MIC_DATA、PRE_STOCK），与 APRS/尾音
        // 完全一致；只换滤波而用语音键的 MIC 增益时，弱麦克风档位发出去频偏不够、强档位又过冲，对方解不出。
        let was = if self.tx.am {
            None
        } else {
            let mut c = self.chip(n);
            let r2c = c.read(0x2C);
            let w = radio_chip::tx_test_filters(&mut c, ferrite_core::txfilters::Filters::Data);
            let r7d = c.read(bk4829::reg::MIC);
            c.write(bk4829::reg::MIC, (r7d & !0x3F) | ferrite_core::vox::MIC_DATA as u16);
            c.write(0x2C, (r2c & !0x3F) | ferrite_core::vox::PRE_STOCK as u16);
            Some((w, r2c))
        };
        // beta22：先清掉可能残留的完成标志（自定义尾音/SSTV 的旧广播），否则这里立刻返回、不等 DAC 播完。
        let _ = crate::tasks::dsp::MDC_DONE.try_take();
        crate::tasks::dsp::SSTV_TX.signal(ferrite_core::pocsagtx::Job::Mdc { op, id });
        let t0 = embassy_time::Instant::now();
        loop {
            if crate::tasks::dsp::MDC_DONE.try_take().is_some() {
                break;
            }
            if t0.elapsed().as_millis() >= 400 {
                break; // 一帧 213 ms（含补的前导）；超时就不再等，宁可少一个 ID 也别卡住发射时序
            }
            embassy_time::Timer::after_millis(5).await;
        }
        if let Some((w, r2c)) = was {
            let mut c = self.chip(n);
            radio_chip::tx_test_restore(&mut c, &w);
            let cur2c = c.read(0x2C);
            c.write(0x2C, (cur2c & !0x3F) | (r2c & 0x3F));
        }
        log(b"mdc ptt-id op ", op as u32);
    }

    /// TERM-33: the test signal stopped (the DSP task puts DAC1 to mid-scale and PC12 low; `afsk-bk`'s timer
    /// stops and the tones go off); TERM-34: the suite ended and the registers it changed put back.
    /// Nothing in a user build (TERM-38).
    fn test_audio_off(&mut self) {
        #[cfg(feature = "bench")]
        {
            self.suite_stop();
            if core::mem::take(&mut self.tx.test_playing) {
                crate::tasks::dsp::TXTEST.signal(None);
            }
            self.afsk_bk_stop();
            self.fsk_tx_stop(); // TERM-43
        }
    }

    /// The chip set-up for a key-up (TX-23; TX audit F1, F2, F7, F14): the calibration's sub-tone deviation at the
    /// Subtone level (TONE-1, TONE-16), the mic gain (VOX-15) or V0.29's fixed 0x34 for a data burst (VOX-6). Notes
    /// the bandwidth for the keying steps (F3). The calibration is there: `TxSeq::check` refused before this if not.
    pub(super) fn tx_chip_setup(&mut self, freq: Freq10, narrow: bool, tone: u16, data: bool) -> radio_chip::TxSetup {
        self.tx.narrow = narrow;
        let tone_dev = self.tx.cal.map_or(0, |c| c.tone_dev(tone, self.tone_level));
        // VOX-15.2: a key-up on the speaker mic (its PTT, or VOX/the link with one plugged in, SND-12.7) one step up
        let spk = ferrite_radio::ptt::mic_src(acc_plugged(), ptt_pressed()) == ferrite_core::msg::MIC_SRC_SPK;
        // VOX-15.3: Mic gain 10 to 12 go on through the pre-emphasis gain; a data key-up keeps stock's
        let (mic, pre) = if data {
            (ferrite_core::vox::MIC_DATA, ferrite_core::vox::PRE_STOCK)
        } else {
            ferrite_core::vox::mic_regs(ferrite_core::vox::key_up_gain(self.tx.mic, self.tx.spk_mic, spk))
        };
        self.tx.meter_gain = (mic, pre); // TX-12.5
        let freq = self.tx.cal.map_or(freq, |c| c.tx_word(freq)); // CAL-12: the factory crystal trim
        // SND-15.1: 0 8 8 6 and 0 8 8 7 on the mic's voice (the chip keeps the high-pass in with a sub-tone,
        // `radio_chip::tx_setup`); a data key-up keeps stock's filters
        radio_chip::TxSetup { freq, narrow, tone, tone_dev, mic, pre, voice_off: if data { 0 } else { self.tx_af_off } }
    }

    /// While keyed: the sequencer's own unkeys (timeout backstop, duty limit, battery under load).
    pub(super) async fn tx_tick(&mut self, now: u32) {
        self.pager_tx_poll(); // Orjux beta21: the modem sends a page, and tells the UI when done
        #[cfg(feature = "bench")]
        self.fsk_tx_poll(); // TERM-43: the next frame at each transmit-done flag
        let batt = self.battery_ok();
        // TX-12's mic meter: the keyed chip's voice amplitude (REG_64), whichever mic is in use (decision 430; PA0,
        // decision 76's tap, never hears the speaker mic).
        if let Some(n) = self.tx.chip.filter(|&n| self.has(n)) {
            // TX-12.5 (ferrite#180): with the gain applied, as REG_64 reads before it
            let (mic, pre) = self.tx.meter_gain;
            self.live.tx.mic = tonegen::mic_meter(self.chip(n).read(tonegen::REG_VOICE_AMP), mic, pre);
        }
        let mut st = Steps::default();
        let cfg = self.tx_cfg();
        if let Some(e) = self.tx.seq.tick(&cfg, batt, &mut self.path, now, &mut st) {
            self.run(&st).await;
            if matches!(e, txseq::Event::PreAlert | txseq::Event::HotSoon) {
                self.tx_warn().await;
            } else {
                log(b"tx unkeyed by the sequencer ", e as u32);
                crate::diag::log(crate::diag::kind::TX_SEQ_UNKEY, e as u16, 0);
                self.unkeyed();
                self.live.tx.refusals = self.live.tx.refusals.wrapping_add(1); // TX-50
                self.live.tx.refused = Some(match e {
                    txseq::Event::Hot => Refusal::Hot,
                    txseq::Event::Battery => Refusal::Battery,
                    _ => Refusal::ReleasePtt,
                });
            }
        }
    }

    /// The sequencer's settings from what the UI has sent: the keyed slot's end tone and tail, CW ID with a
    /// callsign (VOX-10); none of the end tone or ID after a dialled sequence (TONE-11).
    pub(super) fn tx_cfg(&self) -> txseq::Cfg {
        let s = self.tx.slot as usize % 4;
        // TONE-11: a data key-up (APRS beacon, KISS frame, etc.) is never a voice over: no end tone, CW ID or
        // tail elimination after it, whichever slot's tones happen to be set. (beta20 let a stale end tone run
        // the custom tail while still keyed on data unkey, doubling the carrier and blocking UI flash reads.)
        let voice = !self.tx.dialled && self.tx.data.is_none();
        let clean = self.ft8_tx.is_some();
        txseq::Cfg {
            end_tone: !clean && voice && self.tx.end[s] != 0,
            cw_id: !clean && voice && self.tx.cw != 0 && self.tx.cw_len != 0,
            cw_each: !clean && self.tx.cw == 2,
            tail: !clean && self.tx.data.is_none() && self.tx.tail[s],
            hold: false, // Orjux: no 400 ms carrier after a PTT release; the end tone is all that is held
            timeout_s: self.tx.timeout_s + TX_BACKSTOP_S,
            prealert_s: txseq::prealert_s(self.tx.timeout_s, self.tx.timeout_s + TX_BACKSTOP_S),
            ..TX_CFG
        }
    }

    /// TONE-5: the tail at unkey, still keyed, for stock's 400 ms: the 55 Hz tone with no sub-tone, the phase
    /// shift (0 8 8 3) on CTCSS, the 134.4 Hz turn-off code on DCS. The 55 Hz tone at the calibration's CTCSS byte
    /// (0xF210 byte 1), as stock (TX audit F7).
    pub(super) async fn tail_elim(&mut self) {
        let Some(n) = self.tx.chip.filter(|&n| self.has(n)) else { return };
        // Orjux: AM's chip modulator is off, so the tail goes out through DAC1 into the envelope (the 55 Hz tone
        // is below the audio band, but the feature and its timing stay the same as FM's).
        if self.tx.am {
            crate::hal::audio::MIC_INJECT.write(true);
            crate::hal::tone::start(55, self.beep_level.max(1));
            Timer::after_millis(tonegen::TAIL_MS as u64).await;
            crate::hal::tone::stop();
            crate::hal::audio::MIC_INJECT.write(false);
            log(b"tx tail am", 0);
            return;
        }
        let dev = self.tx.cal.map_or(0, |c| c.tail_dev());
        let kind = radio_chip::tail(self.tx.tone[self.tx.slot as usize % 4], self.tx.phase, dev);
        self.chip(n).tail_tx(Some(kind));
        Timer::after_millis(tonegen::TAIL_MS as u64).await;
        self.chip(n).tail_tx(None);
        log(b"tx tail", 0);
    }

    /// Orjux: DTMF PTT-ID on the keyed radio, at the configured on/off speed; ends with the microphone back.
    #[cfg(feature = "tx")]
    async fn dtmf_id_send(&mut self) {
        if self.tx.am {
            return;
        }
        let Some(n) = self.path.keyed().map(|s| s.chip()).filter(|&n| self.has(n)) else { return };
        let ms = self.tx.dtmf.0 as u64;
        let len = self.tx.dtmf_id_len.min(16) as usize;
        for k in 0..len {
            if let Some(c) = tonegen::dtmf_symbol(self.tx.dtmf_id[k]) {
                self.keyed_tone(None, Some(c));
                Timer::after_millis(ms).await;
                self.chip(n).tone_tx(0);
                Timer::after_millis(ms).await;
            }
        }
        self.keyed_tone(None, None);
        log(b"tx dtmf id ", len as u32);
    }

    /// DTMF-1, DTMF-3: the dialled sequence on the transmission just keyed: the first digit delay, then each
    /// symbol on and off for the speed; then the UI is told and unkeys. Started here and stepped by the tick
    /// ([`Radio::dial_step`], at most 1 s + 16 x 400 ms), so an unkey or power off meanwhile is taken at once
    /// (MODE-7); it ends with the transmission.
    pub(super) fn dial(&mut self, len: u8) {
        if self.path.keyed().is_none() {
            return;
        }
        self.tx.dialled = true;
        let at = (now_ms() as u32).wrapping_add(self.tx.dtmf.1 as u32 * 10);
        self.tx.dial = Some(Dial { k: 0, len: len.min(16), on: false, at });
    }

    /// When the dial's next step is due (the main loop's wait), while one runs.
    pub(super) fn dial_due(&self) -> Option<u32> {
        self.tx.dial.map(|d| d.at)
    }

    /// The dial's next step, when due: a symbol on, its off time, or the end.
    pub(super) fn dial_step(&mut self) {
        let Some(mut d) = self.tx.dial else { return };
        let now = now_ms() as u32;
        if now.wrapping_sub(d.at) > u32::MAX / 2 {
            return; // not due
        }
        if self.path.keyed().is_none() {
            self.tx.dial = None; // cut off (unkey, timeout, battery)
            return;
        }
        let ms = self.tx.dtmf.0 as u32;
        let sym = (d.k < d.len).then(|| tonegen::dtmf_symbol(self.tx.digits[d.k as usize]));
        match (d.on, sym) {
            (false, Some(Some(c))) => {
                self.keyed_tone(None, Some(c));
                d.on = true;
            }
            (_, Some(_)) => {
                if let Some(n) = self.path.keyed().map(|s| s.chip()).filter(|&n| self.has(n)) {
                    self.chip(n).tone_tx(0);
                }
                (d.on, d.k) = (false, d.k + 1);
            }
            (_, None) => {
                self.tx.dial = None;
                self.keyed_tone(None, None);
                self.live.tx.dtmf_sent = self.live.tx.dtmf_sent.wrapping_add(1);
                log(b"tx dtmf sent ", d.len as u32);
                return;
            }
        }
        d.at = now.wrapping_add(ms);
        self.tx.dial = Some(d);
    }

    /// TX-49, TX-49.1, TX-49.2 (decision 492): before any key-up of chip `n` (PTT, a beacon, a crossband pass, a
    /// satellite uplink) transmit takes the chip on the owner table from whoever had it, turning that set-up off:
    /// DTMF detection (DEC-6), left on, went out as 1000 and 3300 Hz tones under every key-up (bench, Oct 27); the
    /// pager's and SAME's modems as a steady tone (Nov 28). The transmit set-up turns REG_70 and the modem off too.
    /// The owner sets up again on its tick after the unkey's retune ([`Radio::tx_release`]).
    pub(super) fn tx_take(&mut self, n: u8) {
        if let Some(off) = self.own.take_tx(n) {
            radio_chip::own_off(&mut self.chip(n), off);
        }
    }

    /// TX-49.2: any unkey (release, cut, a refusal after the set-up, a pass's end): transmit lets go of its chip,
    /// its tones off there (a cut in the middle of a burst, a DTMF digit or the end tone left the generator on).
    pub(super) fn tx_release(&mut self) {
        if let Some((n, off)) = self.own.release_tx().filter(|&(n, _)| self.has(n)) {
            radio_chip::own_off(&mut self.chip(n), off);
        }
    }

    /// While keyed (TONE-13, DTMF-7, DTMF-11): the tone burst or a DTMF symbol on the keyed chip, as stock sends any
    /// internal tone: the generator set, REG_30 to tone transmit (mode 4, 0xC3FA: the microphone off) and the
    /// sidetone heard (DTMF-8, for DTMF as 0 8 5 4 says); both None goes back to
    /// the microphone (0xC1FE).
    pub(super) fn keyed_tone(&mut self, hz: Option<u16>, dtmf: Option<char>) {
        // Orjux: AM's chip modulator stays off; a DTMF or 1750 Hz burst here would put the microphone back and
        // FM-modulate the AM carrier. Its DAC1 route is not wired yet, so it is silent in AM rather than wrong.
        if self.tx.am {
            return;
        }
        let Some(sel) = self.path.keyed() else { return };
        let n = sel.chip();
        if !self.has(n) {
            return;
        }
        let heard = dtmf.is_none() || self.tx.sidetone; // DTMF-8's setting; the burst is always heard
        let (sending, mic_ok) = radio_chip::keyed_tone(&mut self.chip(n), hz, dtmf, heard);
        if !mic_ok {
            log(b"tx mic read-back failed, chip ", n as u32);
        crate::diag::log(crate::diag::kind::RADIO_ERR, 3, n as u16);
        }
        speaker(sending && heard);
    }

    /// A tone sequence on the keyed chip, still keyed (TONE-8: end tone, CW ID): tone transmit with the microphone
    /// off and the tones' REG_40 (TONE-19), silent for [`tonegen::TONE_LEAD_MS`] while the generator settles
    /// (TONE-10), then each step's tone (0 = silence) for its time; REG_40 back after.
    /// `gain` is the BK4829 generator gain; `local_level` is the DAC1 copy's ceiling (the end tone is kept below
    /// the key beep's level so max volume does not brown out the radio).
    pub(super) async fn play_keyed(&mut self, steps: impl Iterator<Item = tonegen::Step>, heard: bool, gain: u8, local_level: u8) {
        let Some(n) = self.tx.chip.filter(|&n| self.has(n)) else { return };

        // Orjux: AM keeps every FM feature, but the chip's modulator is off. The same notes play through DAC1
        // (PC12 high, into the microphone line), so the AM envelope carries them; no chip tone generator.
        if self.tx.am {
            let level = local_level.max(1);
            crate::hal::audio::MIC_INJECT.write(true);
            if heard {
                speaker(true);
            }
            for (hz, ms) in steps {
                crate::hal::tone::start(hz as u32, level);
                Timer::after_millis(ms as u64).await;
            }
            crate::hal::tone::stop();
            crate::hal::audio::MIC_INJECT.write(false);
            if heard {
                Timer::after_millis(20).await;
                speaker(false);
            }
            return;
        }

        radio_chip::tones_begin(&mut self.chip(n));

        Timer::after_millis(tonegen::TONE_LEAD_MS as u64).await;
        // Orjux: the same notes through DAC1 into the speaker while the carrier is still up, so the end tone is
        // heard here as the other radios hear it, with no wait for the unkey and the receive path.
        if heard {
            speaker(true);
        }
        for (hz, ms) in steps {
            self.chip(n).tone_tx_gain(hz as u32, gain);
            if heard {
                crate::hal::tone::start(hz as u32, local_level);
            }
            Timer::after_millis(ms as u64).await;
        }
        if heard {
            crate::hal::tone::stop();
            // Let the DAC settle before the amp goes: stopping both on the same tick made a click at high volume.
            Timer::after_millis(20).await;
            speaker(false);
        }
        radio_chip::tones_end(&mut self.chip(n));
    }

    /// Orjux 0.9.16-beta18: the owner's custom end tone (`tail.bin` in [`ferrite_core::layout::TAIL_TONE`]): G.711
    /// μ-law bytes at 16 kHz mono, each held for 3 samples of the 48 kHz DAC. The DAC playback itself runs in the
    /// DSP task (`Job::Tail`, 0.9.16-beta20) on the data audio chain (flat filters, data mic gain), so the Radio
    /// task's own scheduling never misses a 2.7 ms half; here the keyed chip's registers, local speaker and the
    /// Flash-read fence are managed around it. Nothing uploaded: silent, no wait.
    pub(super) async fn play_custom_tail(&mut self, heard: bool) {
        let len = ferrite_core::part::tail_len();
        let Some(n) = self.tx.chip.filter(|&n| self.has(n)) else { return };
        if len == 0 {
            log(b"tx tail custom none", 0);
            return;
        }
        crate::store::set_tail_playing(true);
        // 等上一条擦写结束（最多约 0.6 s）：之后普通部件读取被闸门挡下，尾音走专用 part_read_tail。
        let mut waited = 0u32;
        while !crate::store::tail_ready() && waited < 600 {
            Timer::after_millis(2).await;
            waited += 2;
        }
        // 数据音频链：平直滤波、关 MIC AGC / ALC、清 TX mute；REG_7D[5:0] 用数据键的 MIC_DATA，REG_2C[5:0] 回 PRE_STOCK。
        // AM 模式芯片调制器是关的（DAC1 的话筒线直通 AM 包络），不动芯片寄存器。
        let was = if self.tx.am {
            None
        } else {
            let mut c = self.chip(n);
            let r2c = c.read(0x2C);
            let w = radio_chip::tx_test_filters(&mut c, ferrite_core::txfilters::Filters::Data);
            let r7d = c.read(bk4829::reg::MIC);
            c.write(bk4829::reg::MIC, (r7d & !0x3F) | ferrite_core::vox::MIC_DATA as u16);
            c.write(0x2C, (r2c & !0x3F) | ferrite_core::vox::PRE_STOCK as u16);
            Some((w, r2c))
        };
        if heard {
            speaker(true);
        }
        // DSP 任务（高优先级）按半块喂 DAC1 并播完；Radio 只等结束（尾音时长 + 0.5 s 超时，避免卡死发射时序）。
        let _ = crate::tasks::dsp::TAIL_DONE.try_take();
        crate::tasks::dsp::SSTV_TX.signal(ferrite_core::pocsagtx::Job::Tail);
        let t0 = embassy_time::Instant::now();
        let budget = len / 16 + 500;
        loop {
            if crate::tasks::dsp::TAIL_DONE.try_take().is_some() {
                break;
            }
            if t0.elapsed().as_millis() as u32 >= budget {
                break;
            }
            Timer::after_millis(5).await;
        }
        if let Some((w, r2c)) = was {
            let mut c = self.chip(n);
            radio_chip::tx_test_restore(&mut c, &w);
            let cur2c = c.read(0x2C);
            c.write(0x2C, (cur2c & !0x3F) | (r2c & 0x3F));
        }
        if heard {
            // 等 DAC 停稳再关功放，和 play_keyed 一样，避免高音量下的咔哒声。
            Timer::after_millis(20).await;
            speaker(false);
        }
        crate::store::set_tail_playing(false);
        log(b"tx tail custom ", len);
    }

    /// After any unkey: the chips back to their slots on the next tick, the UI told.
    pub(super) fn unkeyed(&mut self) {
        self.tx.am = false;
        self.pager_tx_stop(); // Orjux beta21: a page's modem off before the chip is released
        // TERM-33: a test's audio off and the `flat` or `data` registers back (an APRS burst's too), on the chip
        // that was keyed.
        self.test_audio_off();
        self.ft8_on_unkey();
        #[cfg(feature = "bench")]
        if let Some((n, r)) = self.tx.test_extra.take().filter(|(n, _)| self.has(*n)) {
            radio_chip::tx_test_extra_restore(&mut self.chip(n), &r);
        }
        if let Some((n, r)) = self.tx.test_regs.take().filter(|(n, _)| self.has(*n)) {
            radio_chip::tx_test_restore(&mut self.chip(n), &r);
        }
        self.tx_release();
        self.tx.end_heard.unkeyed(); // TONE-8.1: a transmit_cut's or a satellite uplink's end tone isn't played
        self.tuned = [None; 2];
        self.hf_resume = self.hf.is_some(); // HF-23.1: HF's receive back on the next tick
        self.sq_key = [None; 2]; // SQL-18.6: receive after the unkey starts closed, not as before the key-up
        self.tx.chip = None;
        self.tx.dial = None;
        self.live.tx.keyed = false;
        // SND-12.7: the speaker mic's route back to stock's (PE1 follows the detect).
        crate::board::ACC_ROUTE.write(acc_plugged());
        // SND-12.7: after a key-up on the radio's mic, PB8 held for the speaker mic again (its audio, SND-12).
        if super::RADIO_MIC.swap(false, core::sync::atomic::Ordering::Relaxed) {
            super::pb8(false);
        }
        self.live.tx.mic_src = 0;
        // Orjux：数据发射的监听功放随 unkey 关闭（包括发射中途 fault/被时序器切断的路径，避免功放常开）。
        if self.tx.data.is_some() {
            speaker(false);
        }
        log(b"tx unkey", 0);
        crate::diag::log(crate::diag::kind::TX_UNKEY, 0, 0);
    }

    pub(super) fn refuse(&mut self, slot: u8, why: Refusal) {
        crate::diag::log(crate::diag::kind::TX_REFUSED, why as u16, slot as u16);
        let refusals = self.live.tx.refusals.wrapping_add(1); // TX-50
        // TX-24.2: refused because a transmission is under way: that one carries on, still keyed (reporting it
        // unkeyed stopped an SSTV picture when an APRS frame or a PTT came due during it)
        if why == Refusal::InProgress {
            (self.live.tx.refused, self.live.tx.refusals) = (Some(why), refusals);
            log(b"tx refused ", why as u32);
            return;
        }
        self.live.tx = TxLive { keyed: false, slot, mic: 0, refused: Some(why), refusals, dtmf_sent: self.live.tx.dtmf_sent, voice: self.live.tx.voice, ptt_stuck: self.live.tx.ptt_stuck, mic_src: 0 };
        log(b"tx refused ", why as u32);
    }
}

/// The PTT inputs pressed now (low when pressed): `ferrite_radio::ptt`'s PTT A (PE3), PTT B (PE2), the connector's
/// (PE6).
#[cfg(feature = "tx")]
fn ptt_pressed() -> u8 {
    use crate::board::{KEY_PTT, KEY_SIDE1, KEY_SIDE2};
    use ferrite_radio::ptt;
    (if KEY_PTT.read() { 0 } else { ptt::PTT_A }) | (if KEY_SIDE1.read() { 0 } else { ptt::PTT_B }) | (if KEY_SIDE2.read() { 0 } else { ptt::PTT_EXT })
}

/// SND-12: a speaker mic plugged in (the input task's debounced detect).
#[cfg(feature = "tx")]
fn acc_plugged() -> bool {
    crate::chan::ACCESSORY.load(core::sync::atomic::Ordering::Relaxed) & ferrite_core::acc::ON != 0
}
