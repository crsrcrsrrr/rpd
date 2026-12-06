//! [ao.cmos~]: the Schmitt trigger relaxation oscillator -- one inverter of a 40106 with a
//! resistor from its output back to a capacitor at its input.  The capacitor charges toward
//! the supply until the upper threshold flips the output low, then discharges toward 0 until
//! the lower one flips it back: a square out of the inverter and a curved "shark fin" on the
//! capacitor.  The thresholds set the fin's shape and the duty; the cheap parts wander.
//! Lunetta synths, the Atari Punk Console's relatives, countless noise boxes.
//!
//! params: freq, hyst (0.1 .. 0.9: the gap between the thresholds, as a share of the
//! supply: small makes the fin a triangle, large makes it curl), center (0.3 .. 0.7: where
//! the thresholds sit: the duty), drift (default high: a 40106 is no precision part).
//! Modes: square, fin.

use ao_common::*;

#[derive(Clone)]
pub struct Cmos {
    v: f32,
}

impl Model for Cmos {
    const NAME: &'static str = "ao.cmos~";
    const ABOUT: &'static str = "CMOS Schmitt trigger RC oscillator (40106 style): square and the capacitor's shark fin";
    const PARAMS: &'static [Param] =
        &[Param::freq(220.0), Param::new("hyst", 0.1, 0.9, 0.45, false), Param::new("center", 0.3, 0.7, 0.5, false), Param::drift(0.6)];
    const MODES: &'static [&'static str] = &["square", "fin"];
    fn new() -> Self {
        Cmos { v: 0.0 }
    }
    fn reset(&mut self) {
        self.v = 0.0;
    }
    fn step(&mut self, f: f32, fm: f32, sync: Option<f32>, p: &[f32], mode: usize, sr: f32, e: &mut Edges) -> f32 {
        let f = expo(f, fm).max(0.0);
        let inc = (f / sr).min(0.45);
        // the thresholds (of a supply of 1)
        let (h, c) = (p[1], p[2]);
        let lo = (c - h / 2.0).max(0.02);
        let hi = (c + h / 2.0).min(0.98);
        let (mid, half) = ((lo + hi) / 2.0, (hi - lo) / 2.0);
        // charging time and discharging time (in RC), the charge's share of the cycle
        let t1 = ((1.0 - lo) / (1.0 - hi)).ln();
        let t2 = (hi / lo).ln();
        let d = t1 / (t1 + t2);
        let wave = |u: f32| -> (f32, f32) {
            if mode == 0 {
                return (if u < d { 1.0 } else { -1.0 }, 0.0);
            }
            let (cap, dc) = if u < d {
                let x = (-(u / d) * t1).exp();
                (1.0 - (1.0 - lo) * x, (1.0 - lo) * x * t1 / d)
            } else {
                let x = (-((u - d) / (1.0 - d)) * t2).exp();
                (hi * x, -hi * x * t2 / (1.0 - d))
            };
            ((cap - mid) / half, dc / half)
        };
        phase_step(&mut self.v, inc, sync, &[Bp::at(d)], wave, e)
    }
}

pub type OscBox = Osc<Cmos>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(OscBox);
