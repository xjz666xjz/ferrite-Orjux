//! AM transmit (Orjux, Dec 13 2026): the PA's APC on DAC2 (PA5) is written at the audio rate from ADC1 channel 2
//! (PA2, the microphone), while the keyed BK4829 holds an unmodulated carrier (`radio_chip::mic_off`: its own
//! modulator gets no audio, so the envelope is the only modulation). The chip's FM modulator is never used.
//!
//! The sample timer is TMR5, not TMR6: TMR6 is DAC1's trigger, and AM keeps every transmit feature, so the end
//! tone, CW ID, tail and MDC all play through DAC1 into the microphone line while TMR5 samples the envelope. (A
//! bench build keeps TMR6, where `afsk-bk` owns TMR5.) [`stop`] puts DAC2 back to 0 V before the path machine's
//! unkey wait.

use core::sync::atomic::{AtomicBool, AtomicU16, Ordering};

use super::gpio::{pin, Mode, GPIOA};
use super::regs::*;
use super::{modify, wr};
use crate::hal::{adc, audio, clock, irq};

/// The modulation's sample rate: 8 kHz, the doc's `AUDIO_RATE` (4 kHz of audio, enough for communication AM).
pub const AM_HZ: u32 = 8_000;
/// The sample timer and its update interrupt: TMR5 in a user build (`afsk-bk`'s only in a bench one), TMR6 there.
#[cfg(not(feature = "bench"))]
const AM_TMR: u32 = TMR5;
#[cfg(not(feature = "bench"))]
const IRQ_AM: u16 = 50;
#[cfg(not(feature = "bench"))]
const CRM_APB1_AM: u32 = CRM_APB1_TMR5;
#[cfg(feature = "bench")]
const AM_TMR: u32 = TMR6;
#[cfg(feature = "bench")]
const IRQ_AM: u16 = 54;
#[cfg(feature = "bench")]
const CRM_APB1_AM: u32 = CRM_APB1_TMR6;
/// Above the Radio, DSP and input executors: a late sample is a step in the envelope.
const PRIO: u8 = 1;
/// TMR_CTRL1's counter enable (as `super::audio`'s).
const TMR_CTRL1_CNTEN: u32 = 1 << 0;

/// The carrier code of the over being run ([`ferrite_core::amt::carrier`]).
static BASE: AtomicU16 = AtomicU16::new(0);
/// The microphone line's DC, tracked slowly: a flat line at any level holds the carrier instead of driving it to
/// a rail (the sample's audio is taken around this, re-centred on [`ferrite_core::amt::IDLE`]).
static DC: AtomicU16 = AtomicU16::new(ferrite_core::amt::IDLE);
/// An AM over is running: [`stop`] has work to do (it is called at every unkey and safe state).
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// The PA drive for AM: DAC2 to the carrier, then TMR6 sampling the microphone into it. `pa` is the calibrated
/// 8-bit drive the FM path would use, in Dry TX 0 (nothing is driven, as [`super::pa::set`]).
pub fn start(pa: u8) {
    let dry = crate::chan::DRY_TX.load(Ordering::SeqCst);
    let base = if dry { 0 } else { ferrite_core::amt::carrier(pa, ferrite_core::amt::INDEX) };
    if base == 0 {
        return super::pa::zero();
    }
    // `Act::PaRamp` calls this once per step (4 ms of ramp). Once an over runs, a step only moves the carrier:
    // the first version re-set up the ADC, the timer and the DAC on every step, and the DAC's reset mid-envelope
    // slammed the PA's APC every millisecond — the 144 MHz AM key-up that restarted the radio.
    if ACTIVE.load(Ordering::Relaxed) {
        BASE.store(base, Ordering::Relaxed);
        wr(DAC_DHR12R2, base as u32);
        return;
    }
    BASE.store(base, Ordering::Relaxed);
    DC.store(ferrite_core::amt::IDLE, Ordering::Relaxed);
    ACTIVE.store(true, Ordering::Relaxed);
    super::modify_shared(CRM_APB1EN, 0, CRM_APB1_DAC);
    modify(CRM_APB1RST, CRM_APB1_DAC, 0);
    wr(DAC_DHR12R2, base as u32);
    modify(DAC_CTRL, 0, DAC_CTRL_EN2);
    pin(GPIOA, 5).config(Mode::Analog);
    // DAC1 at its silent midpoint and not routed into the chip's microphone line: no parasitic FM.
    wr(DAC_DHR12R1, ferrite_core::amt::IDLE as u32);
    audio::MIC_INJECT.write(false);
    // ADC1 channel 2, short sample time (the capture's 28.5 cycles): a conversion fits the 125 us period.
    adc::init();
    modify(ADC_SPT2, 7 << 6, 3 << 6);
    // The sample timer at the audio rate, its update interrupt on.
    super::modify_shared(CRM_APB1EN, 0, CRM_APB1_AM);
    wr(AM_TMR + TMR_CTRL1, 0);
    wr(AM_TMR + TMR_DIV, 0);
    wr(AM_TMR + TMR_PR, clock::tree().reload(AM_HZ) - 1);
    wr(AM_TMR + TMR_SWEVT, 1);
    wr(AM_TMR + TMR_ISTS, 0);
    modify(AM_TMR + TMR_IDEN, 0, 1); // OVF interrupt
    irq::enable(IRQ_AM, PRIO);
    wr(AM_TMR + TMR_CTRL1, TMR_CTRL1_CNTEN);
}

/// The over is over: the timer and its interrupt off, DAC2 at 0 V. The chip and the path are the path machine's.
pub fn stop() {
    if !ACTIVE.swap(false, Ordering::Relaxed) {
        return;
    }
    wr(AM_TMR + TMR_CTRL1, 0);
    modify(AM_TMR + TMR_IDEN, 1, 0);
    irq::disable(IRQ_AM);
    wr(NVIC_ICPR + 4 * (IRQ_AM as u32 / 32), 1 << (IRQ_AM % 32)); // nothing left pending for the next over
    wr(DAC_DHR12R2, 0);
    BASE.store(0, Ordering::Relaxed);
}

/// The sample timer's update: one microphone sample into the envelope.
pub fn isr() {
    wr(AM_TMR + TMR_ISTS, 0);
    // A missed sample holds the last code: this runs every 125 us, so it must never wait on the ADC.
    let Some(raw) = audio::read_preempted_isr(2) else { return };
    let raw = raw as i32;
    // A ~8 ms DC tracker: removes the line's bias (and a flat line's rail) without touching speech.
    let dc = DC.load(Ordering::Relaxed) as i32;
    let dc = (dc + ((raw - dc) >> 6)).clamp(0, 4095);
    DC.store(dc as u16, Ordering::Relaxed);
    let s = (raw - dc + ferrite_core::amt::IDLE as i32).clamp(0, 4095) as u16;
    let base = BASE.load(Ordering::Relaxed);
    if base != 0 {
        let v = ferrite_core::amt::code(s, base, ferrite_core::amt::RANGE, ferrite_core::amt::INDEX);
        wr(DAC_DHR12R2, v as u32);
    }
}
