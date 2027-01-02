//! The battery percentage (PWR-22): this radio's calibrated gauge (0xF200, [`Gauge`], PWR-20) as the
//! knots of a 2S Li-ion curve, read through a few seconds' average that holds while keyed and briefly after (the
//! pack sags under the PA) and rises only on a sustained increase (charging), so the number never jumps about.
//!
//! The six thresholds (t0 the transmit cut-off .. t5 stock's full icon) keep the percentages a 2S Li-ion pack has
//! at stock's default voltages (6.2, 6.5, 6.8, 7.1, 7.3, 7.7 V), and 8.1 V is 100 % (a full pack at rest under the
//! receiver's load: the charger stops at 8.4 V, but the pack settles to about 8.14 V within minutes); between knots
//! the percentage is linear. So a radio whose calibration moved its thresholds moves its curve with them, about
//! 7.4 V reads half, and the icon's steps (stock's bars, [`bars`]) fall exactly on the thresholds.

use crate::txcal::Gauge;

/// The percentage at t0..t5, then at [`FULL_MV`].
pub const KNOT_PCT: [u8; 7] = [0, 5, 15, 30, 45, 65, 100];
/// A full 2S Li-ion pack at rest under the receiver's load, mV (Alex measured 8.14 V on a full charge, Oct 16, 2026;
/// decision 199). The charger's 8.4 V cut-off isn't where a full pack sits, so it would never read 100.
pub const FULL_MV: u32 = 8100;
/// The reading for [`FULL_MV`] on the 12-bit PA1 scale (48.2 mV per step of the reading >> 4).
const FULL_RAW: u32 = FULL_MV * 160 / 482;
/// PWR-22.2: the 65 % knot (t5) sits at least this far below full: some calibrations (both our radios' factory
/// template, 0xAA: 8.19 V) put stock's full-icon threshold above where a full pack rests, which never read full.
/// Orjux beta31: 350 mV, not 150: with the 150 mV cap the 65-100 % stretch was only three 8-bit steps, so one
/// noisy step moved the number 10 % and it jumped about. 350 mV is the same stretch a healthy default gauge has.
pub const T5_BELOW_FULL_MV: u32 = 350;
/// A new reading is taken at most this often (the Radio task reads PA1 every 2 s).
pub const SAMPLE_MS: u32 = 2_000;
/// Held this long after an unkey: the pack recovers from the transmit sag.
pub const HOLD_MS: u32 = 10_000;
/// A higher reading shows only once it has lasted this long (charging, not a recovery blip).
pub const RISE_MS: u32 = 60_000;
/// PWR-22.3: for this long after the first reading, the shown level follows the average both ways: the first reading
/// is taken under the power-up load (the screen, both chips starting, the boot sound's amplifier) and read low, and
/// [`RISE_MS`] then held it there for a minute (black, Oct 28, 2026: red at power-up at 51 %).
pub const SETTLE_MS: u32 = 15_000;
/// PWR-22.4 (Orjux): the charger's CV phase has to reach this reading before the pack counts as charged; a pack
/// unplugged after a short top-up isn't full and must not teach the gauge a low "full" point. Orjux beta19: 8.15 V,
/// not 8.30: a 2S pack whose charger stops at about 8.2 V (the owner's) never reached 8.30, so the automatic
/// learning never armed on it and only the manual OK ever set a full point.
pub const CAL_CHARGED_MV: u32 = 8_150;
/// Orjux beta19: the lowest reading "OK sets this as the full point" takes. 7.40 V was only about 45 % on a 2S
/// curve, so a press on a half-flat pack set a full point that dragged the whole top of the curve down.
pub const CAL_MANUAL_MV: u32 = 7_900;
/// PWR-22.4: after the charger comes off, the resting pack has to sit within one ADC step for this long before its
/// voltage is learned as 100 %. Five minutes covers the surface charge settling without asking the owner to wait
/// through a whole charge cycle twice.
pub const CAL_SETTLE_MS: u32 = 5 * 60_000;
/// PWR-22.4: below this the reading isn't a full pack (a damaged or very old one); the factory curve stays.
pub const CAL_MIN_MV: u32 = 7_950;

/// The percentage for a 12-bit PA1 reading on this gauge: 0 at or below the cut-off, 100 at 8.1 V and over.
pub fn percent(g: &Gauge, raw: u16) -> u8 {
    percent_with_full(g, raw, None)
}

/// PWR-22.4 (Orjux): the percentage with the full point this pack has learned (`full >> 4`: the 8-bit
/// threshold written at 0xF200, 0 = the factory 8.1 V). Only the top of the curve moves: the cut-off, the warning
/// and every knot below t5 stay on the factory calibration, so a learned full point never changes when transmit
/// is refused. A value outside 6.2-9.0 V is ignored as damaged.
pub fn percent_with_full(g: &Gauge, raw: u16, full: Option<u8>) -> u8 {
    let raw = raw as u32;
    let mut x = [0u32; 7];
    for (i, t) in g.0[..6].iter().enumerate() {
        x[i] = (*t as u32) << 4;
    }
    let learned = full.filter(|&f| (0x7F..=0xB0).contains(&f)).map(|f| (f as u32) << 4);
    x[5] = x[5].min((FULL_MV - T5_BELOW_FULL_MV) * 160 / 482);
    x[6] = learned.unwrap_or(FULL_RAW);
    let span = T5_BELOW_FULL_MV * 160 / 482;
    x[5] = x[5].min(x[6].saturating_sub(span));
    // A gauge with t4/t5 closer than one step would otherwise keep the steep top: move t4 (and t3) down with it.
    for i in (3..5).rev() {
        if x[i] + 16 > x[i + 1] {
            x[i] = x[i + 1].saturating_sub(16);
        }
    }
    x[6] = x[6].max(x[5] + 16);
    if raw <= x[0] {
        return 0;
    }
    for i in 0..6 {
        if raw < x[i + 1] {
            let (p0, p1) = (KNOT_PCT[i] as u32, KNOT_PCT[i + 1] as u32);
            // a calibration with thresholds out of order gives a flat step, never a division by zero
            let span = x[i + 1].saturating_sub(x[i]).max(1);
            return (p0 + raw.saturating_sub(x[i]) * (p1 - p0) / span) as u8;
        }
    }
    100
}

/// The status bar icon's fill, 1-4 (SBAR-9): stock's bars, one step less at each threshold from t5 down to t2.
/// The percentages at the thresholds are the knots, so the icon steps where stock's does.
pub fn bars(pct: u8) -> u8 {
    match pct {
        p if p >= KNOT_PCT[5] => 4,
        p if p >= KNOT_PCT[4] => 3,
        p if p >= KNOT_PCT[3] => 2,
        _ => 1,
    }
}

/// SBAR-9.1, DISP-21: the battery's colour by its level, for the bar's icon and the LED heartbeat alike: 0 green
/// above 80 %, 1 yellow (amber) down to 31 %, 2 red at 30 % and below, or at the low warning or cut-off whatever
/// the percentage says (Alex, Oct 22, 2026; decision 239).
pub fn tier(pct: u8, low: bool) -> u8 {
    match pct {
        _ if low => 2,
        p if p > 80 => 0,
        p if p > 30 => 1,
        _ => 2,
    }
}

/// SBAR-27: the four-colour band, with a one-point dead band at each edge (the mock-up's 74/76, 49/51 and
/// 24/26 tests): 0 green at 75 % and up, 1 blue at 50-74, 2 amber at 25-49, 3 red below 25. `prev` is the band
/// shown before (0-3), or 0xFF at power-on, which takes the band directly. A band only changes once the reading
/// is past the edge by one point, so a reading sitting on an edge does not flicker between two colours.
pub fn band(pct: u8, prev: u8) -> u8 {
    let raw = match pct {
        p if p >= 75 => 0,
        p if p >= 50 => 1,
        p if p >= 25 => 2,
        _ => 3,
    };
    if prev > 3 || raw == prev {
        return raw;
    }
    // The boundary between `prev` and `raw`: 75, 50 or 25.
    let edge = match raw.min(prev) {
        0 => 75,
        1 => 50,
        2 => 25,
        _ => 0,
    };
    if raw < prev {
        // Going up a band: only once past the edge by a point (76, 51, 26).
        if pct >= edge + 1 { raw } else { prev }
    } else {
        // Going down: only once below the edge (74, 49, 24).
        if pct < edge { raw } else { prev }
    }
}

/// What the battery shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    /// The reading shown (12-bit PA1 scale, averaged).
    pub raw: u16,
    pub pct: u8,
    /// Below the second threshold: the warning (PWR-20).
    pub low: bool,
    /// Below the first: the transmit cut-off (PWR-20).
    pub cutoff: bool,
    /// SBAR-27.2: a sustained rise says the charger is on (this board has no charger-detect input); cleared when
    /// the pack falls again. A best-effort indication, not a GPIO.
    pub charging: bool,
    /// PWR-22.4: set once when the automatic full-point learning just finished, the 8-bit threshold to save
    /// (`raw >> 4`); the owner's settings write keeps it.
    pub learned_full: Option<u8>,
    /// PWR-22.4: the charger is off and the rested pack is being watched for the five stable minutes.
    pub calibrating: bool,
}

/// The average and what it shows; fed every UI pass with the latest PA1 reading.
#[derive(Clone, Copy, Debug, Default)]
pub struct Battery {
    /// The average, x16 (fractions kept), None before the first reading.
    avg: Option<u32>,
    shown: Option<u16>,
    /// Orjux beta31: the percentage actually shown, stepping at most one point per sample (a 10 % jump in the
    /// curve takes ten samples, 20 s, instead of flicking there and back).
    pct: Option<u8>,
    last: u32,
    /// Readings wait until this time (keyed, then [`HOLD_MS`]).
    hold_until: Option<u32>,
    /// Since when the average has been above what shows.
    rise_since: Option<u32>,
    /// SBAR-27.2: the charger was seen charging (a sustained rise), until the pack falls again.
    charging: bool,
    /// When the first reading came (PWR-22.3's settling window).
    first: Option<u32>,

    // PWR-22.4 (Orjux): the automatic full-point learning. It learns only after a real charge (the CV phase
    // reaches CAL_CHARGED_MV), then waits for the charger to come off and the rested pack to sit still.
    /// The saved full point this pass runs with (0/None: the factory 8.1 V); a change re-arms the learning.
    cal_full: Option<u8>,
    /// A reading reached CAL_CHARGED_MV in this charge cycle (the CV phase, or a full pack just off the charger).
    cal_charged: bool,
    /// The highest reading seen while armed: the charger's CV voltage. The pack has to fall clearly below it
    /// before the rested reading is learned, so a charger still connected at its CV plateau is never "full".
    cal_peak: Option<u16>,
    /// The last reading while watching the rested pack, and since when it has stayed within one step.
    cal_last: Option<u16>,
    cal_since: Option<u32>,
    /// This saved point was learned here (or loaded from the owner): don't learn again until it changes.
    cal_done: bool,
}

impl Battery {
    /// Takes the reading `raw` (0 = none yet) at `now` ms; `keyed` while any slot transmits. This is the
    /// factory-curve form (tests and builds without the owner's settings); the firmware calls [`update_cal`].
    pub fn update(&mut self, g: &Gauge, raw: u16, now: u32, keyed: bool) -> Option<Shown> {
        self.update_cal(g, raw, now, keyed, None)
    }

    /// PWR-22.4 (Orjux): [`update`] with the saved automatic full point (`cal_full`: the 8-bit threshold, 0 or
    /// 0xFF = factory). Once a charge has reached the CV phase and the rested pack has sat still for
    /// [`CAL_SETTLE_MS`], the reading becomes 100 % and is returned once in [`Shown::learned_full`] for the
    /// settings to save. No owner input and no special voltage: just a normal full charge.
    pub fn update_cal(&mut self, g: &Gauge, raw: u16, now: u32, keyed: bool, cal_full: Option<u8>) -> Option<Shown> {
        let cal_full = cal_full.filter(|&f| f != 0 && f != 0xFF);
        let full_changed = cal_full != self.cal_full;
        if full_changed {
            self.cal_full = cal_full;
            self.cal_done = cal_full.is_some();
            self.cal_charged = false;
            self.cal_peak = None;
            self.cal_last = None;
            self.cal_since = None;
        }
        if keyed {
            self.hold_until = Some(now.wrapping_add(HOLD_MS));
            self.rise_since = None;
        }
        let held = self.hold_until.is_some_and(|t| (t.wrapping_sub(now) as i32) > 0);
        if !held {
            self.hold_until = None;
        }
        if raw != 0 && !held && (self.avg.is_none() || now.wrapping_sub(self.last) >= SAMPLE_MS) {
            self.last = now;
            let first = *self.first.get_or_insert(now);
            let settling = now.wrapping_sub(first) < SETTLE_MS;
            let r = (raw as u32) << 4;
            // a few seconds' average: each reading moves it a third of the way (about 5 s at one per 2 s)
            let a = self.avg.map_or(r, |a| (2 * a + r) / 3);
            self.avg = Some(a);
            let a = ((a + 8) >> 4) as u16;
            match self.shown {
                // Falls with the average; a fall also says the charger is off.
                Some(s) if a < s => {
                    self.charging = false;
                    self.shown = Some(a);
                    self.rise_since = None;
                }
                // Rises only once it has stayed higher for RISE_MS; that sustained rise is the charger.
                Some(s) if a > s && !settling => {
                    let since = *self.rise_since.get_or_insert(now);
                    if now.wrapping_sub(since) >= RISE_MS {
                        self.shown = Some(a);
                        self.charging = true;
                        self.rise_since = None;
                    }
                }
                _ => {
                    self.shown = Some(a);
                    self.rise_since = None;
                }
            }
            // PWR-22.4: a reading at 8.3 V or more arms the lesson: the CV phase, or a pack just off the
            // charger (charging with the radio off is common). A short top-up never reaches it.
            let charged = (CAL_CHARGED_MV * 160 / 482) as u16;
            if raw >= charged {
                self.cal_charged = true;
                self.cal_peak = Some(self.cal_peak.map_or(raw, |p| p.max(raw)));
            }
        }
        let raw = self.shown?;
        let v = raw >> 4;
        let mut learned_full = None;
        let mut calibrating = false;
        // The charger is off, the pack is high enough to be full, and it has stopped moving: after five minutes
        // this is the resting full point. Only one such lesson per saved point (or until the owner clears it).
        // Orjux beta19: the fall below the charger's peak is one step (48.2 mV), not two: a pack whose charger stops
        // at 8.2 V comes to rest only about 60 mV lower, so the two-step guard (96 mV) never let it learn. A charger
        // still connected at its CV plateau doesn't fall at all, so it is still never learned.
        if !keyed
            && !self.cal_done
            && self.cal_charged
            && !self.charging
            && raw >= (CAL_MIN_MV * 160 / 482) as u16
            && self.cal_peak.is_some_and(|p| p.saturating_sub(raw) >= 16)
        {
            match self.cal_last {
                Some(last) if last.abs_diff(raw) <= 16 => {
                    let since = *self.cal_since.get_or_insert(now);
                    if now.wrapping_sub(since) >= CAL_SETTLE_MS {
                        let full = (raw >> 4) as u8;
                        self.cal_done = true;
                        self.cal_charged = false;
                        self.cal_last = None;
                        self.cal_since = None;
                        learned_full = Some(full);
                    }
                }
                _ => {
                    self.cal_last = Some(raw);
                    self.cal_since = Some(now);
                }
            }
        } else {
            self.cal_last = None;
            self.cal_since = None;
        }
        calibrating = !self.cal_done && self.cal_charged && !self.charging && raw >= (CAL_MIN_MV * 160 / 482) as u16;
        let full = learned_full.or(self.cal_full);
        let target = percent_with_full(g, raw, full);
        // Orjux beta31: a percentage that steps one point at a time. It snaps only when the full point changes (a
        // new calibration) or on the first reading; otherwise a two-point difference moves it one point a sample,
        // and a one-point difference doesn't move it at all (no 1 % flicker).
        let pct = match self.pct {
            None => target,
            Some(p) if full_changed || learned_full.is_some() => target,
            Some(p) if target >= p + 2 => p + 1,
            Some(p) if target + 2 <= p => p - 1,
            Some(p) => p,
        };
        self.pct = Some(pct);
        Some(Shown {
            raw,
            pct,
            low: v < g.0[1] as u16,
            cutoff: v < g.0[0] as u16,
            charging: self.charging,
            learned_full,
            calibrating,
        })
    }
}

#[cfg(test)]
mod tests {

    /// SBAR-9.1: green above 80 %, amber down to 31 %, red at 30 % and below, and red at the low warning or
    /// cut-off whatever the percentage.
    #[test]
    fn colour_tiers() {
        assert_eq!([100, 81, 80, 31, 30, 0].map(|p| tier(p, false)), [0, 0, 1, 1, 2, 2]);
        assert_eq!(tier(90, true), 2);
    }
    /// SBAR-27: the mock-up's edges, with a one-point dead band (74/76, 49/51, 24/26).
    #[test]
    fn four_colour_bands_with_a_one_point_dead_band() {
        assert_eq!(band(100, 0xFF), 0);
        assert_eq!(band(75, 0xFF), 0);
        assert_eq!(band(74, 0xFF), 1);
        assert_eq!(band(50, 0xFF), 1);
        assert_eq!(band(49, 0xFF), 2);
        assert_eq!(band(25, 0xFF), 2);
        assert_eq!(band(24, 0xFF), 3);
        // blue -> green only at 76; green -> blue at 74
        assert_eq!((band(75, 1), band(76, 1), band(74, 0)), (1, 0, 1));
        // amber <-> blue: 50 and 49
        assert_eq!((band(50, 2), band(51, 2), band(49, 1)), (2, 1, 2));
        // red <-> amber: 25 and 26
        assert_eq!((band(24, 3), band(25, 3), band(26, 2), band(25, 2)), (3, 3, 2, 2));
    }

    use super::*;

    fn raw_mv(mv: u32) -> u16 {
        (mv * 160 / 482) as u16
    }

    /// PWR-22, PWR-22.1: the knots sit on the calibrated thresholds; 0 at the cut-off, about half at 7.4 V, 100 at 8.1 V
    /// (a full pack at rest, 8.14 V, reads 100) and flat above; the percentage never falls as the voltage rises.
    #[test]
    fn percent_on_the_thresholds() {
        let g = Gauge::defaults();
        for (i, t) in g.0[..6].iter().enumerate() {
            assert_eq!(percent(&g, (*t as u16) << 4), KNOT_PCT[i], "t{i}");
        }
        assert_eq!(percent(&g, raw_mv(6000)), 0);
        assert_eq!(percent(&g, raw_mv(8400)), 100);
        assert_eq!(percent(&g, raw_mv(8140)), 100, "Alex's full pack at rest");
        assert!(percent(&g, raw_mv(8000)) < 100, "below 8.1 V isn't full");
        assert_eq!(percent(&g, raw_mv(9000)), 100);
        let half = percent(&g, raw_mv(7400));
        assert!((45..=55).contains(&half), "7.4 V: {half}");
        let mut last = 0;
        for r in 1900..3000u16 {
            let p = percent(&g, r);
            assert!(p >= last, "{r}: {p} < {last}");
            last = p;
        }
        // a calibration with its thresholds moved moves the curve: shifted 3 steps up, t3's reading reads 30 %
        let mut c = g;
        for t in &mut c.0[..6] {
            *t += 3;
        }
        assert_eq!(percent(&c, (c.0[3] as u16) << 4), 30);
        assert!(percent(&c, (g.0[3] as u16) << 4) < 30);
        // thresholds out of order don't divide by zero
        let bad = Gauge([0x90, 0x90, 0x80, 0x93, 0x98, 0xA0, 0xBB]);
        for r in (0..4096).step_by(7) {
            assert!(percent(&bad, r) <= 100);
        }
    }

    /// PWR-22.2: a calibration whose full-icon threshold (t5) is above where a full pack rests (both our radios'
    /// template: 0xAA, 8.19 V) still reads a full pack, 8.14 V, as 100 % and four bars; t5 is capped at 7.75 V (so
    /// the top stretch is 350 mV, not 150), and the warning and cut-off stay on the calibrated thresholds.
    #[test]
    fn a_high_full_threshold_still_reads_full() {
        let g = Gauge([0x7F, 0x85, 0x91, 0x9A, 0xA2, 0xAA, 0xFF]);
        assert_eq!(percent(&g, raw_mv(8140)), 100);
        assert_eq!(bars(percent(&g, raw_mv(8140))), 4);
        assert_eq!(percent(&g, raw_mv(7950)), 85, "between the capped t5 (65 %) and full");
        assert!(percent(&g, raw_mv(7900)) > 65 && percent(&g, raw_mv(7900)) < 85);
        assert!(percent(&g, (0xA2u16) << 4) > 65, "the calibrated t4 at 7.81 V is now inside the top stretch");
        let mut last = 0;
        for r in 1900..3000u16 {
            let p = percent(&g, r);
            assert!(p >= last, "{r}: {p} < {last}");
            last = p;
        }
    }

    /// SBAR-9, PWR-22: the icon steps at the thresholds, as stock's bars.
    #[test]
    fn bars_step_at_the_thresholds() {
        let g = Gauge::defaults();
        let at = |i: usize, d: i32| bars(percent(&g, (((g.0[i] as i32) << 4) + d) as u16));
        assert_eq!((at(5, 0), at(5, -1)), (4, 3));
        assert_eq!((at(4, 0), at(4, -1)), (3, 2));
        assert_eq!((at(3, 0), at(3, -1)), (2, 1));
        assert_eq!(at(0, -100), 1);
    }

    /// PWR-22: a few seconds' average; held while keyed and for HOLD_MS after; a rise shows only after RISE_MS.
    #[test]
    fn averaged_held_and_slow_to_rise() {
        let g = Gauge::defaults();
        let mut b = Battery::default();
        assert_eq!(b.update(&g, 0, 0, false), None, "nothing before the first reading");
        let r0 = raw_mv(7700);
        assert_eq!(b.update(&g, r0, 0, false).unwrap().raw, r0, "the first reading shows at once");
        // a single low reading moves the average only part of the way
        let s = b.update(&g, raw_mv(7100), 2000, false).unwrap();
        assert!(s.raw < r0 && s.raw > raw_mv(7400), "{}", s.raw);
        let mut t = 2000;
        for _ in 0..10 {
            t += 2000;
            b.update(&g, r0, t, false);
        }
        let before = b.update(&g, r0, t, false).unwrap();
        // keyed: the sag is not taken, nor for HOLD_MS after the unkey
        t += 2000;
        assert_eq!(b.update(&g, raw_mv(6500), t, true).unwrap(), before);
        for _ in 0..4 {
            t += 2000;
            assert_eq!(b.update(&g, raw_mv(6900), t, false).unwrap(), before, "held after the unkey ({t})");
        }
        t += HOLD_MS;
        b.update(&g, raw_mv(7000), t, false);
        let fell = b.update(&g, raw_mv(7000), t + 2000, false).unwrap();
        assert!(fell.raw < before.raw, "falls once the hold ends: {fell:?} {before:?}");
        // charging: higher readings wait RISE_MS before they show
        t += 4000;
        let start = t;
        while t - start < RISE_MS {
            assert!(b.update(&g, raw_mv(8200), t, false).unwrap().raw <= fell.raw, "no rise yet at {}", t - start);
            t += 2000;
        }
        assert!(b.update(&g, raw_mv(8200), t, false).unwrap().raw > fell.raw, "a sustained rise shows");
    }

    /// PWR-22.3: a first reading taken under the power-up load (low) doesn't hold for RISE_MS: within SETTLE_MS of
    /// the first reading the level follows the average up; after it, rises wait RISE_MS again.
    #[test]
    fn power_up_settles_quickly() {
        let g = Gauge::defaults();
        let mut b = Battery::default();
        let low = raw_mv(6900);
        let real = raw_mv(7700);
        assert_eq!(b.update(&g, low, 0, false).unwrap().raw, low, "the sagging first reading shows");
        let mut t = 0;
        let mut shown = low;
        while t < 12_000 {
            t += 2000;
            shown = b.update(&g, real, t, false).unwrap().raw;
        }
        assert!(shown > real - (real - low) / 10, "settled close to the real level within 12 s: {shown} of {real}");
        // after the window, a rise waits RISE_MS again
        t = SETTLE_MS + 4000;
        let before = b.update(&g, real, t, false).unwrap().raw;
        t += 2000;
        assert_eq!(b.update(&g, raw_mv(8100), t, false).unwrap().raw, before, "no rise yet after the window");
    }

    /// PWR-22.4（Orjux）：充满一轮、拔掉充电器、静置五分钟，自动把当时读数学成 100 %；没有手动输入。
    #[test]
    fn learns_the_full_point_after_a_charge() {
        let g = Gauge::defaults();
        let mut b = Battery::default();
        let mut t = 0u32;
        // 先显示一个普通电压，再插上充电器：8.35 V 持续一分钟以上，充电标志出现。
        let _ = b.update_cal(&g, raw_mv(8100), t, false, None);
        for _ in 0..45 {
            t += 2000;
            b.update_cal(&g, raw_mv(8350), t, false, None);
        }
        assert!(b.update_cal(&g, raw_mv(8350), t, false, None).unwrap().charging, "charger seen");
        // 拔掉充电器，电压回落到满电静置的 8.10 V；等它稳住五分钟。
        let mut s = b.update_cal(&g, raw_mv(8100), t + 2000, false, None).unwrap();
        t += 2000;
        let mut learned = None;
        for _ in 0..200 {
            t += 2000;
            s = b.update_cal(&g, raw_mv(8100), t, false, None).unwrap();
            if let Some(f) = s.learned_full {
                learned = Some(f);
                break;
            }
        }
        assert_eq!(learned, Some(168), "8.10 V is the learned full point");
        assert_eq!(s.pct, 100, "the learned point is 100 %");
        // 下一次调用带着保存值：8.10 V 仍是 100 %，且不再重复学习。
        let after = b.update_cal(&g, raw_mv(8100), t + 2000, false, Some(168)).unwrap();
        assert_eq!((after.learned_full, after.pct), (None, 100));
    }

    /// Orjux beta19：充电只到 8.20 V 的电池组（老板的实际机器）也能自动学习——8.15 V 就能起学，拔电后只回落
    /// 60 mV 也算“离开充电器”。
    #[test]
    fn a_pack_that_tops_at_8_2_learns() {
        let g = Gauge::defaults();
        let mut b = Battery::default();
        let mut t = 0u32;
        let _ = b.update_cal(&g, raw_mv(8000), t, false, None);
        for _ in 0..45 {
            t += 2000;
            b.update_cal(&g, raw_mv(8200), t, false, None);
        }
        assert!(b.update_cal(&g, raw_mv(8200), t, false, None).unwrap().charging, "charger seen");
        t += 2000;
        let mut learned = None;
        for _ in 0..250 {
            t += 2000;
            let s = b.update_cal(&g, raw_mv(8140), t, false, None).unwrap();
            if let Some(f) = s.learned_full {
                learned = Some(f);
                break;
            }
        }
        assert_eq!(learned, Some(168), "8.14 V at rest is the learned full point");
        // 还插着电、CV 平台只回落 30 mV 时不学（没有离开充电器）。
        let mut c = Battery::default();
        let mut t = 0u32;
        let _ = c.update_cal(&g, raw_mv(8100), t, false, None);
        for _ in 0..400 {
            t += 2000;
            let s = c.update_cal(&g, raw_mv(8200), t, false, None).unwrap();
            assert_eq!(s.learned_full, None, "on the charger at {t}");
        }
    }

    /// Orjux beta31：百分比一次只走 1 个点，曲线再陡也不会从 82 跳到 94 再跳回来。
    #[test]
    fn percent_steps_one_point_at_a_time() {
        let g = Gauge::defaults();
        let mut b = Battery::default();
        let mut t = 0u32;
        let first = b.update(&g, raw_mv(8100), t, false).unwrap();
        let mut last = first.pct;
        // 一口很低的读数：目标值一下掉到 60 多，显示值每 2 秒只减 1。
        for _ in 0..5 {
            t += 2000;
            let s = b.update(&g, raw_mv(7000), t, false).unwrap();
            assert!(last.saturating_sub(s.pct) <= 1, "{last} -> {}", s.pct);
            last = s.pct;
        }
        assert!(last >= 95, "five samples move at most five points: {last}");
    }

    /// PWR-22.4：充电器仍插着、停在 CV 平台（只比峰值低不到两档）时不许学习，否则会把 8.3 V 当成满电。
    #[test]
    fn a_charger_held_at_cv_is_not_full() {
        let g = Gauge::defaults();
        let mut b = Battery::default();
        let mut t = 0u32;
        let _ = b.update_cal(&g, raw_mv(8100), t, false, None);
        for _ in 0..300 {
            t += 2000;
            b.update_cal(&g, raw_mv(8350), t, false, None);
        }
        // 还插着电，CV 平台略降一点：峰值只低 30 mV，不够“拔掉充电器”的判定。
        for _ in 0..300 {
            t += 2000;
            let s = b.update_cal(&g, raw_mv(8320), t, false, None).unwrap();
            assert_eq!(s.learned_full, None, "still on the charger at {t}");
        }
    }

    /// PWR-22.4：关机充电后开机，第一口读数就在 8.3 V 以上也能学习；不用先看到“充电中”。
    #[test]
    fn learns_when_powered_on_after_an_off_charge() {
        let g = Gauge::defaults();
        let mut b = Battery::default();
        let mut t = 0u32;
        let _ = b.update_cal(&g, raw_mv(8380), t, false, None);
        let _ = b.update_cal(&g, raw_mv(8140), t + 2000, false, None);
        let mut learned = None;
        for _ in 0..200 {
            t += 2000;
            let s = b.update_cal(&g, raw_mv(8140), t, false, None).unwrap();
            if let Some(f) = s.learned_full {
                learned = Some(f);
                break;
            }
        }
        assert!(learned.is_some(), "8.14 V after an off charge is learned");
    }

    /// PWR-22.4：学到的满电点只抬高曲线顶端，低电阈值和发射截止仍用工厂校准。
    #[test]
    fn learned_full_moves_only_the_top() {
        let g = Gauge::defaults();
        assert_eq!(percent_with_full(&g, raw_mv(8000), Some(160)), 100);
        assert_eq!(percent_with_full(&g, (g.0[5] as u16) << 4, Some(160)), 100, "the learned point is the full point");
        assert_eq!(percent_with_full(&g, (g.0[1] as u16) << 4, Some(160)), KNOT_PCT[1]);
        // 损坏的学习值（超出 6.2-9.0 V）退回出厂曲线
        assert_eq!(percent_with_full(&g, raw_mv(8000), Some(0xFF)), percent(&g, raw_mv(8000)));
    }

    /// PWR-20: the warning below t1, the cut-off below t0, from the shown reading.
    #[test]
    fn low_and_cutoff() {
        let g = Gauge::defaults();
        let s = |r: u16| Battery::default().update(&g, r, 0, false).unwrap();
        let t = |i: usize| (g.0[i] as u16) << 4;
        assert_eq!((s(t(1)).low, s(t(1) - 1).low), (false, true));
        assert_eq!((s(t(0)).cutoff, s(t(0) - 1).cutoff), (false, true));
        assert_eq!(s(t(0)).pct, 0);
    }
}
