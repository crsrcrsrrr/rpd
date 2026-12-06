//! [ao.tri~]: the triangle core -- a capacitor charged up, then down, by a current whose
//! direction a Schmitt trigger flips each time the voltage reaches a threshold.  No reset,
//! so nothing to go flat; and the current can be driven through zero: linear FM that runs
//! the wave backwards when the modulation outweighs the pitch (through-zero FM, the bell
//! and metal of west coast patches).  Buchla's 259 complex oscillator and its timbre folder,
//! Make Noise's DPO, the Serge and many after them.
//!
//! params: freq, lin (0 .. 1: how much of inlet 1 is linear through-zero FM -- f (1 + fm) --
//! rather than exponential), timbre (0 .. 1: the folder, in mode fold), drift.
//! Modes: tri, sine (the triangle shaped), square (the Schmitt trigger), fold (the sine
//! folded over by timbre, the 259's timbre section).

use ao_common::*;
use std::f32::consts::FRAC_PI_2;

#[derive(Clone)]
pub struct Tri {
    v: f32,
}

impl Model for Tri {
    const NAME: &'static str = "ao.tri~";
    const ABOUT: &'static str = "triangle core VCO, through-zero FM (Buchla 259 / DPO style): tri, sine, square, fold";
    const PARAMS: &'static [Param] = &[Param::freq(220.0), Param::new("lin", 0.0, 1.0, 0.0, false), Param::new("timbre", 0.0, 1.0, 0.3, false), Param::drift(0.2)];
    const MODES: &'static [&'static str] = &["tri", "sine", "square", "fold"];
    fn new() -> Self {
        Tri { v: 0.25 }
    }
    fn reset(&mut self) {
        // the cycle starts at the middle of the rise (sine's 0)
        self.v = 0.25;
    }
    fn step(&mut self, f: f32, fm: f32, sync: Option<f32>, p: &[f32], mode: usize, sr: f32, e: &mut Edges) -> f32 {
        let lin = p[1];
        let f = (1.0 - lin) * expo(f, fm) + lin * f * (1.0 + fm);
        let inc = (f / sr).clamp(-0.45, 0.45);
        // the folder's gain: 1 (a sine) .. 6
        let g = if mode == 3 { 1.0 + 5.0 * p[2] } else { 1.0 };
        let wave = |u: f32| -> (f32, f32) {
            // phase 0 at the bottom: up for the first half, down for the second
            let (t, dt) = if u < 0.5 { (-1.0 + 4.0 * u, 4.0) } else { (3.0 - 4.0 * u, -4.0) };
            match mode {
                0 => (t, dt),
                2 => (if u < 0.5 { 1.0 } else { -1.0 }, 0.0),
                _ => {
                    let a = FRAC_PI_2 * g * t;
                    (a.sin(), a.cos() * FRAC_PI_2 * g * dt)
                }
            }
        };
        // the cycle starts (for sync) at the bottom; the wave's corners at the bottom and top
        let mut ph = self.v;
        let y = phase_step(&mut ph, inc, sync, &[Bp::at(0.5)], wave, e);
        self.v = ph;
        y
    }
}

pub type OscBox = Osc<Tri>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(OscBox);
