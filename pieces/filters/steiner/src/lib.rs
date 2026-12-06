//! [af.steiner~]: the Steiner-Parker 2-pole -- a Sallen-Key-like loop that takes its input
//! at the low, band or high pass point at once (here: `input`, swept between them) with
//! diodes clipping the feedback hard: a raw, buzzy, unstable-sounding resonance.  Nyle
//! Steiner's Synthacon filter (1975), and its many modern copies.
//!
//! params: freq, res (0 .. 1.1), drive, input (0 low pass, 1 band pass, 2 high pass).

use af_common::*;

#[derive(Clone)]
pub struct Steiner {
    f: Sk,
}

impl Model for Steiner {
    const NAME: &'static str = "af.steiner~";
    const ABOUT: &'static str = "Steiner-Parker filter (Synthacon style), 12 dB, inputs swept lp-bp-hp, diode clipped";
    const PARAMS: &'static [Param] = &[
        Param::freq(1000.0),
        Param::new("res", 0.0, 1.1, 0.5, false),
        Param::new("drive", 0.1, 10.0, 1.0, true),
        Param::new("input", 0.0, 2.0, 0.0, false),
    ];
    fn new() -> Self {
        Steiner { f: Sk::default() }
    }
    fn reset(&mut self) {
        self.f = Sk::default();
    }
    fn run(&mut self, x: f32, p: &[f32], _mode: usize, sr: f32) -> f32 {
        // diodes: harder than tanh, their slope at the last output
        let y = 2.0 * self.f.y;
        let k = 3.0 * p[1] / (1.0 + y * y * y * y).sqrt().sqrt();
        let (lp, bp, hp) = self.f.run(tanh(x * p[2]), warp(p[0], sr), k);
        let m = p[3];
        let (wl, wb, wh) = ((1.0 - m).max(0.0), 1.0 - (m - 1.0).abs(), (m - 1.0).max(0.0));
        wl * lp + wb * bp + wh * hp
    }
}

pub type FilterBox = Filter<Steiner>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
