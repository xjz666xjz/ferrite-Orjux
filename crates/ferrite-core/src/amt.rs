//! AM transmission by power modulation (Orjux, Dec 13 2026): the BK4829 has no AM modulator, but the PA's APC
//! input (DAC2 on the RT-950 Pro) sets the output power, and the MCU can write it at the audio rate while the
//! chip holds an unmodulated carrier. A(t) = A0 (1 + m x(t)), so the envelope is the microphone and the carrier
//! stays on frequency: true AM, not the RT-880's over-deviated FM trick.
//!
//! This module is the arithmetic only (the HAL's `am` owns the timer, ADC and DAC): 12-bit codes in and out, so
//! it runs on the host too. The DAC-to-power curve is not linear, and the doc's first cut writes the code
//! linearly around the carrier (`am_tx_range` 256, 80 % depth). A calibration table can replace [`code`] later
//! without touching the rest.

/// The microphone window, in 12-bit ADC units around the midpoint (the doc's `AM_TX_RANGE`, its default): a
/// smaller window is a louder modulation. x = (s - 2048) / RANGE, clamped to ±1.
pub const RANGE: u16 = 256;
/// The modulation index in percent (the doc's default 80): A = A0 (1 + INDEX/100 · x).
pub const INDEX: u8 = 80;
/// The ADC's midpoint, the silent microphone.
pub const IDLE: u16 = 2048;
/// The DAC's full scale.
pub const FULL: u16 = 4095;

/// The carrier code for a calibrated 8-bit PA drive: the drive in the 12-bit scale, capped so the upward swing
/// (A0 (1 + m)) still fits the DAC. At full power the cap is what gives AM its headroom — the carrier sits lower
/// than FM's and the envelope has room above it.
pub fn carrier(pa: u8, index: u8) -> u16 {
    let base = (pa as u16) << 4; // the 8-bit drive's top bits, as DHR8R2 wrote it
    let cap = (FULL as u32 * 100 / (100 + index as u32)) as u16;
    base.min(cap)
}

/// One 12-bit DAC code for a microphone sample: the carrier moved by the sample's share of the window times the
/// index, clamped to the DAC. `base` is [`carrier`]'s; the caller keeps the same base for the whole over.
pub fn code(sample: u16, base: u16, range: u16, index: u8) -> u16 {
    let x = ((sample as i32 - IDLE as i32) * IDLE as i32) / range.max(1) as i32;
    let x = x.clamp(-(IDLE as i32), IDLE as i32 - 1);
    // base ± base · index/100 · x/2048, in one integer step (no float, no division by zero).
    let swing = (x * index as i32) / 100;
    let v = base as i32 + (base as i32 * swing) / IDLE as i32;
    v.clamp(0, FULL as i32) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_microphone_holds_the_carrier() {
        assert_eq!(code(2048, 2000, 256, 80), 2000);
    }

    #[test]
    fn full_swing_reaches_the_index_and_clamps() {
        // A sample one window above the midpoint: +80 % of the carrier, inside full scale for a capped base.
        let base = carrier(255, 80);
        assert!(base <= (4095u32 * 100 / 180) as u16);
        assert_eq!(code(2048 + 256, base, 256, 80), base + (base as i32 * 1637 / 2048) as u16);
        // Beyond the window it is clamped: no wrap-around, never past 0 or 4095.
        assert_eq!(code(0, 4095, 256, 100), 0);
        assert_eq!(code(4095, 4095, 256, 100), 4095);
    }

    #[test]
    fn carrier_leaves_headroom_at_full_power() {
        assert_eq!(carrier(0, 80), 0);
        assert_eq!(carrier(128, 80), 2048); // half drive is under the cap
        assert_eq!(carrier(255, 80), (4095u32 * 100 / 180) as u16); // full drive is capped
        assert_eq!(carrier(255, 0), 4080); // no modulation: no cap needed
    }

    #[test]
    fn a_hot_microphone_clips_instead_of_folding() {
        let base = carrier(200, 80);
        for s in [0u16, 100, 2047, 4095] {
            let v = code(s, base, 256, 80);
            assert!(v <= FULL);
        }
    }
}
