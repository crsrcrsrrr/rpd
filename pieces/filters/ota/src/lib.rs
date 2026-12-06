//! [af.ota~]: the OTA cascade low pass -- four transconductance-amp integrators in a loop,
//! each saturating on its input difference, the input raised as the feedback rises so the
//! low end holds.  The chip filters of the 1980s polysynths: Curtis CEM3320 (Prophet-5 rev3,
//! OB-Xa, Memorymoog), Roland IR3109 (Jupiter-8, Juno-60), SSM2040 / 2044, and their reissues
//! (AS3320); with the Xpander's tap mixes as modes.
//!
//! params: freq, res (0 .. 1.1), drive, comp (0: the low end drops as res rises, 1: it holds).

use af_common::*;

#[derive(Clone)]
pub struct Ota {
    c: Cascade4,
}

impl Model for Ota {
    const NAME: &'static str = "af.ota~";
    const ABOUT: &'static str = "OTA cascade filter (CEM3320 / IR3109 style), 24 dB, Xpander-like modes";
    const PARAMS: &'static [Param] = &[
        Param::freq(1000.0),
        Param::new("res", 0.0, 1.1, 0.3, false),
        Param::new("drive", 0.1, 10.0, 1.0, true),
        Param::new("comp", 0.0, 1.0, 0.5, false),
    ];
    const MODES: &'static [&'static str] = TAPS4;
    fn new() -> Self {
        Ota { c: Cascade4::default() }
    }
    fn reset(&mut self) {
        self.c = Cascade4::default();
    }
    fn run(&mut self, x: f32, p: &[f32], mode: usize, sr: f32) -> f32 {
        let k = 4.0 * p[1];
        self.c.run(x * p[2], warp(p[0], sr), k, 1.0 + p[3] * k, true);
        self.c.tap(mode)
    }
}

pub type FilterBox = Filter<Ota>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
