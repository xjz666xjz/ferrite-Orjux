//! The PA drive (APC) on DAC channel 2, PA5: only in the `tx` build, only from the Radio task's path plans
//! (`Act::PaRamp`, `Act::PaZero`). `init` turns DAC channel 2 on at 0 V during boot, matching stock's DAC2 on
//! from boot to power-off: PA5 is analog and held at 0 V from init, never re-configured during a key-up (a first
//! key-up that released/reset the DAC and switched PA5 to analog was the remaining PA-drive glitch).
use super::gpio::{pin, Mode, GPIOA};
use super::regs::*;
use super::{modify, wr};

/// The PA drive to `v` (0-255 = 0 V to Vref). Channel 1 (the audio tone) is left as it is. Dry TX on (TX-48,
/// [`crate::chan::DRY_TX`]) holds it at 0 whatever `v` is: the one choke point, as no other code writes DHR8R2 or
/// makes PA5 analog.
/// Orjux 0.9.16-beta38: bring DAC2 up once at boot at 0 V, before any key-up, as stock keeps it. This closes
/// the first-key-up hole left by beta4: the first ramp no longer releases the DAC reset or switches PA5 from a
/// GPIO to analog while the PA is about to be driven. Safe state still resets the DAC and drives PA5 low.
pub fn init() {
    super::modify_shared(CRM_APB1EN, 0, CRM_APB1_DAC);
    modify(CRM_APB1RST, CRM_APB1_DAC, 0);
    wr(DAC_DHR8R2, 0);
    modify(DAC_CTRL, 0, DAC_CTRL_EN2);
    pin(GPIOA, 5).config(Mode::Analog);
}

pub fn set(v: u8) {
    let dry = crate::chan::DRY_TX.load(core::sync::atomic::Ordering::SeqCst);
    let v = ferrite_core::txseq::pa_drive(v, dry);
    if v == 0 {
        return zero();
    }
    // Orjux 0.9.16-beta38: `init` keeps channel 2 on from boot, so key-up only moves the drive level. Kept as a
    // fallback for a build path that skipped init: bring it up at 0 V under the same order, never in the ramp.
    if super::rd(DAC_CTRL) & DAC_CTRL_EN2 == 0 {
        init();
    }
    wr(DAC_DHR8R2, v as u32);
}

/// PA drive 0 V (TX-26.1): the data 0 and nothing else, as stock's unkey (V0.30: one DAC2 = 0 write, then the
/// 100 ms wait; channel 2 is on from boot to power-off). Channel 2, once on, stays on and holds PA5 at 0 V through
/// the DAC's output. Switching PA5 to a GPIO driven low here, as before, cut the PA's current in one step at the
/// unkey, and some radios switched off on UHF High (ferrite#354). Before the first key-up PA5 is still the safe
/// state's GPIO low; the safe state itself (`board::safe_state`, SAFE-7) still resets the DAC and drives it low.
pub fn zero() {
    wr(DAC_DHR8R2, 0);
}
