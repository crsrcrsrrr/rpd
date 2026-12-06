//! [af.ladder~]: the transistor ladder low pass -- four transistor stages in a loop, each
//! saturating, the loop's feedback eating the low end as it rises.  Moog's 1965 ladder (the
//! Minimoog, the modular 904A, and the ARP 4075 / 2600 filters after it).
//!
//! params: freq (Hz), res (0 .. 1.1: past 1 it sings by itself), drive (input gain into the
//! saturating stages).  Modes: the ladder's taps and their mixes (lp24 is the classic).

use af_common::*;

#[derive(Clone)]
pub struct Ladder {
    c: Cascade4,
}

impl Model for Ladder {
    const NAME: &'static str = "af.ladder~";
    const ABOUT: &'static str = "transistor ladder filter (Minimoog / 904A style), 24 dB, taps for 10 modes";
    const PARAMS: &'static [Param] = &[Param::freq(1000.0), Param::new("res", 0.0, 1.1, 0.3, false), Param::new("drive", 0.1, 10.0, 1.0, true)];
    const MODES: &'static [&'static str] = TAPS4;
    fn new() -> Self {
        Ladder { c: Cascade4::default() }
    }
    fn reset(&mut self) {
        self.c = Cascade4::default();
    }
    fn run(&mut self, x: f32, p: &[f32], mode: usize, sr: f32) -> f32 {
        self.c.run(x * p[2], warp(p[0], sr), 4.0 * p[1], 1.0, false);
        self.c.tap(mode)
    }
}

pub type FilterBox = Filter<Ladder>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
