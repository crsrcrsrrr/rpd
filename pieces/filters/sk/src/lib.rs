//! [af.sk~]: the Sallen-Key 2-pole with a saturating feedback amp -- Korg's 35 filter (the
//! MS-20 and 700S, KORG35 chip) and the many Sallen-Key VCFs since.  Pushed, the feedback amp
//! clips: the resonance growls and screams instead of ringing clean.
//!
//! params: freq, res (0 .. 1.1: past 1 it sings), drive.  Modes: lp, bp, hp.

use af_common::*;

#[derive(Clone)]
pub struct SallenKey {
    f: Sk,
}

impl Model for SallenKey {
    const NAME: &'static str = "af.sk~";
    const ABOUT: &'static str = "Sallen-Key / Korg35 filter (MS-20 style), 12 dB lp bp hp, screaming feedback";
    const PARAMS: &'static [Param] = &[Param::freq(1000.0), Param::new("res", 0.0, 1.1, 0.4, false), Param::new("drive", 0.1, 10.0, 1.0, true)];
    const MODES: &'static [&'static str] = &["lp", "bp", "hp"];
    fn new() -> Self {
        SallenKey { f: Sk::default() }
    }
    fn reset(&mut self) {
        self.f = Sk::default();
    }
    fn run(&mut self, x: f32, p: &[f32], mode: usize, sr: f32) -> f32 {
        // the feedback amp's gain at its last output (it clips at about 1)
        let k = 3.0 * p[1] * sec(1.5 * self.f.y);
        let (lp, bp, hp) = self.f.run(tanh(x * p[2]), warp(p[0], sr), k);
        [lp, bp, hp][mode.min(2)]
    }
}

pub type FilterBox = Filter<SallenKey>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
