//! [af.svf~]: the OTA state variable 2-pole -- two integrators in a loop, low, band and high
//! pass at once, and the SEM's sweep from low pass through notch to high pass.  Oberheim's
//! SEM (also the Two / Four / Eight Voice), and the many multimode SVFs since.  It
//! saturates gently and doesn't self-oscillate.
//!
//! params: freq, res (0 .. 1), drive, morph (mode `sem`: 0 low pass, .5 notch, 1 high pass).
//! Modes: lp, bp, hp, notch, sem.

use af_common::*;

#[derive(Clone)]
pub struct StateVar {
    f: Svf,
}

fn soft(v: f32) -> f32 {
    1.5 * tanh(v / 1.5)
}

impl Model for StateVar {
    const NAME: &'static str = "af.svf~";
    const ABOUT: &'static str = "OTA state variable filter (SEM style), 12 dB lp bp hp notch and lp-notch-hp sweep";
    const PARAMS: &'static [Param] = &[
        Param::freq(1000.0),
        Param::new("res", 0.0, 1.0, 0.3, false),
        Param::new("drive", 0.1, 10.0, 1.0, true),
        Param::new("morph", 0.0, 1.0, 0.5, false),
    ];
    const MODES: &'static [&'static str] = &["lp", "bp", "hp", "notch", "sem"];
    fn new() -> Self {
        StateVar { f: Svf::default() }
    }
    fn reset(&mut self) {
        self.f = Svf::default();
    }
    fn run(&mut self, x: f32, p: &[f32], mode: usize, sr: f32) -> f32 {
        let k = 2.0 - 1.96 * p[1];
        let (lp, bp, hp) = self.f.run(tanh(x * p[2]), warp(p[0], sr), k, soft);
        match mode {
            0 => lp,
            1 => bp * k,
            2 => hp,
            3 => lp + hp,
            _ => {
                let m = p[3];
                ((1.0 - m) * lp + m * hp) * (1.0 + 2.0 * m * (1.0 - m))
            }
        }
    }
}

pub type FilterBox = Filter<StateVar>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
