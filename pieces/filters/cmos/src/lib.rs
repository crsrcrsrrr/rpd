//! [af.cmos~]: the CMOS inverter state variable -- integrators built from digital logic
//! inverters (CD4069) run as amplifiers: lopsided, gritty distortion everywhere, a
//! resonance that never quite sings.  Electronic Dream Plant's Wasp (1978), and the Wasp
//! filter modules since.
//!
//! params: freq, res (0 .. 1), drive.  Modes: lp, bp, hp, notch.

use af_common::*;

#[derive(Clone)]
pub struct Cmos {
    f: Svf,
    dc: DcBlock,
}

/// an inverter as an amplifier: it bends sooner one way than the other (slope 1 at 0)
fn inv(v: f32) -> f32 {
    const B: f32 = 0.3;
    let t = tanh(B);
    1.2 * (tanh(v / 1.2 + B) - t) / (1.0 - t * t)
}

impl Model for Cmos {
    const NAME: &'static str = "af.cmos~";
    const ABOUT: &'static str = "CMOS inverter filter (Wasp style), 12 dB lp bp hp notch, gritty";
    const PARAMS: &'static [Param] = &[Param::freq(1000.0), Param::new("res", 0.0, 1.0, 0.4, false), Param::new("drive", 0.1, 10.0, 1.0, true)];
    const MODES: &'static [&'static str] = &["lp", "bp", "hp", "notch"];
    fn new() -> Self {
        Cmos { f: Svf::default(), dc: DcBlock::default() }
    }
    fn reset(&mut self) {
        *self = Cmos::new();
    }
    fn run(&mut self, x: f32, p: &[f32], mode: usize, sr: f32) -> f32 {
        let k = 2.0 - 1.7 * p[1];
        // the integrators clip (an offset inside the loop would choke it: they bend evenly);
        // the stages in and out bend lopsided
        let (lp, bp, hp) = self.f.run(inv(x * p[2]), warp(p[0], sr), k, |v| 1.6 * tanh(v / 1.6));
        let y = inv([lp, bp * k, hp, lp + hp][mode.min(3)]);
        // the lopsided stages leave an offset
        self.dc.run(y, 8.0, sr)
    }
}

pub type FilterBox = Filter<Cmos>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
