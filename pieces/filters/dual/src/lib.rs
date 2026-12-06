//! [af.dual~]: a resonant 12 dB high pass into a resonant 12 dB low pass, each with its own
//! cutoff and resonance: the band between them shaped from both sides, two peaks to play.
//! Yamaha's CS-80 / CS-50 (IG00156 filters), and the HPF-into-LPF of many synths since.
//!
//! params: freq and res (the low pass), hpfreq and hpres (the high pass), drive.

use af_common::*;

#[derive(Clone)]
pub struct Dual {
    hp: Svf,
    lp: Svf,
}

fn ota(v: f32) -> f32 {
    2.0 * tanh(v / 2.0)
}

impl Model for Dual {
    const NAME: &'static str = "af.dual~";
    const ABOUT: &'static str = "resonant HPF into resonant LPF (CS-80 style), 12 dB each";
    const PARAMS: &'static [Param] = &[
        Param::freq(2000.0),
        Param::new("res", 0.0, 1.0, 0.3, false),
        Param::new("hpfreq", 20.0, 20000.0, 100.0, true),
        Param::new("hpres", 0.0, 1.0, 0.2, false),
        Param::new("drive", 0.1, 10.0, 1.0, true),
    ];
    fn new() -> Self {
        Dual { hp: Svf::default(), lp: Svf::default() }
    }
    fn reset(&mut self) {
        *self = Dual::new();
    }
    fn run(&mut self, x: f32, p: &[f32], _mode: usize, sr: f32) -> f32 {
        let (.., h) = self.hp.run(tanh(x * p[4]), warp(p[2], sr), 2.0 - 1.9 * p[3], ota);
        let (l, ..) = self.lp.run(h, warp(p[0], sr), 2.0 - 1.95 * p[1], ota);
        l
    }
}

pub type FilterBox = Filter<Dual>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
