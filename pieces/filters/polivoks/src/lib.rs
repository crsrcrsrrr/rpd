//! [af.polivoks~]: the slewing op-amp state variable -- its integrators are op-amps that
//! can't move fast enough (slew limiting) and hit their rails: loud, aggressive, the
//! resonance tearing rather than ringing.  The Formanta Polivoks (1982) filter.
//!
//! params: freq, res (0 .. 1.1: past 1 it sings), drive, slew (how fast the op-amps can
//! move: lower is dirtier).  Modes: lp, bp.

use af_common::*;

#[derive(Clone)]
pub struct Polivoks {
    ic1: f32,
    ic2: f32,
}

/// the op-amps' rails
const RAIL: f32 = 1.3;

impl Model for Polivoks {
    const NAME: &'static str = "af.polivoks~";
    const ABOUT: &'static str = "slewing op-amp filter (Polivoks style), 12 dB lp bp, aggressive";
    const PARAMS: &'static [Param] = &[
        Param::freq(1000.0),
        Param::new("res", 0.0, 1.1, 0.5, false),
        Param::new("drive", 0.1, 10.0, 1.0, true),
        Param::new("slew", 0.1, 1.0, 0.5, true),
    ];
    const MODES: &'static [&'static str] = &["lp", "bp"];
    fn new() -> Self {
        Polivoks { ic1: 0.0, ic2: 0.0 }
    }
    fn reset(&mut self) {
        *self = Polivoks::new();
    }
    fn run(&mut self, x: f32, p: &[f32], mode: usize, sr: f32) -> f32 {
        let g = warp(p[0], sr);
        // past res 1 the damping goes negative: it oscillates, held by the rails
        let k = 2.0 - 2.05 * p[1];
        let v0 = tanh(x * p[2]);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let (a2, a3) = (g * a1, g * g * a1);
        let v3 = v0 - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        // how far an integrator may move this step (60000 units a second at slew 1)
        let max = 60000.0 * p[3] * p[3] / sr;
        let step = |old: f32, new: f32| (old + (new - old).clamp(-max, max)).clamp(-RAIL, RAIL);
        self.ic1 = step(self.ic1, 2.0 * v1 - self.ic1);
        self.ic2 = step(self.ic2, 2.0 * v2 - self.ic2);
        if mode == 0 {
            v2
        } else {
            v1 * k.max(0.1)
        }
    }
}

pub type FilterBox = Filter<Polivoks>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
