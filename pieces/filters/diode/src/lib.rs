//! [af.diode~]: the diode ladder low pass -- four capacitors joined by diode pairs, each
//! stage loading the one before (not buffered, as in the transistor ladder), so the slope
//! is softer near the cutoff and the resonance squelchy and rubbery.  The Roland TB-303 and
//! the EMS VCS3 / Synthi filters.  A coupling capacitor in the feedback keeps the low end
//! when the resonance is up.
//!
//! params: freq, res (0 .. 1.1), drive.

use af_common::*;

/// the feedback where it starts to sing, and the cutoff's correction (measured, see tests)
pub const K_OSC: f32 = 18.9;
pub const F_TUNE: f32 = 0.858;
/// the input saturator's ceiling
const SAT: f32 = 6.0;
/// the output's gain
const MAKEUP: f32 = 2.0;

#[derive(Clone)]
pub struct Diode {
    y: [f32; 4],
    /// the loop's input after the diodes' saturation, and before it (last step)
    u: f32,
    r: f32,
    /// the coupling capacitor in the feedback: what it holds back (a low pass of the output)
    cap: OnePole,
}

impl Model for Diode {
    const NAME: &'static str = "af.diode~";
    const ABOUT: &'static str = "diode ladder filter (TB-303 / VCS3 style), squelchy resonance";
    const PARAMS: &'static [Param] = &[Param::freq(800.0), Param::new("res", 0.0, 1.1, 0.4, false), Param::new("drive", 0.1, 10.0, 1.0, true)];
    fn new() -> Self {
        Diode { y: [0.0; 4], u: 0.0, r: 0.0, cap: OnePole::default() }
    }
    fn reset(&mut self) {
        *self = Diode::new();
    }
    fn run(&mut self, x: f32, p: &[f32], _mode: usize, sr: f32) -> f32 {
        let c = warp(p[0] * F_TUNE, sr);
        let k = K_OSC * p[1];
        // the diodes as conductances at their last operating point (tanh's slope)
        let y = self.y;
        let g = [sec(self.u - y[0]), sec(y[0] - y[1]), sec(y[1] - y[2]), sec(y[2] - y[3])];
        // y' = w (A y + b u), A tridiagonal: sub / main / super diagonals
        let main = [-g[0] - g[1], -g[1] - g[2], -g[2] - g[3], -g[3]];
        let sub = [0.0, g[1], g[2], g[3]];
        let sup = [g[1], g[2], g[3], 0.0];
        // trapezoidal: (I - cA) y' = (I + cA) y + c b (u_old + u')
        let mut r = [0f32; 4];
        for i in 0..4 {
            let mut v = y[i] + c * main[i] * y[i];
            if i > 0 {
                v += c * sub[i] * y[i - 1];
            }
            if i < 3 {
                v += c * sup[i] * y[i + 1];
            }
            r[i] = v;
        }
        r[0] += c * g[0] * self.u;
        // (I - cA) z = rhs, by the Thomas algorithm
        let solve = |rhs: [f32; 4]| {
            let mut e2 = [0f32; 4];
            let mut r2 = [0f32; 4];
            for i in 0..4 {
                let a = -c * sub[i];
                let d = 1.0 - c * main[i] - if i > 0 { a * e2[i - 1] } else { 0.0 };
                e2[i] = -c * sup[i] / d;
                r2[i] = (rhs[i] - if i > 0 { a * r2[i - 1] } else { 0.0 }) / d;
            }
            let mut z = [0f32; 4];
            z[3] = r2[3];
            for i in (0..3).rev() {
                z[i] = r2[i] - e2[i] * z[i + 1];
            }
            z
        };
        // y' = y0 + y1 u': the loop solved in this step (no delay: it stays in tune up top)
        let y0 = solve(r);
        let y1 = solve([c * g[0], 0.0, 0.0, 0.0]);
        // u' = SAT tanh(r' / SAT), r' = drive x - k (y4' - held), the saturator frozen at its
        // last slope; the capacitor's charge moves slowly: last step's
        let held = self.cap.s;
        let dx = x * p[2];
        let sr_ = sec(self.r / SAT);
        let lin = sr_ * (dx - k * (y0[3] - held)) / (1.0 + sr_ * k * y1[3]);
        self.r = dx - k * (y0[3] + y1[3] * lin - held);
        // (the diodes' ceiling is high: the ladder loses a lot at the resonance, and the
        // singing must still come out at a good level)
        let u = SAT * tanh(self.r / SAT);
        let mut out = [0f32; 4];
        for i in 0..4 {
            out[i] = y0[i] + y1[i] * u;
        }
        self.y = out;
        self.u = u;
        self.cap.lp(out[3], warp(20.0, sr));
        // the ladder is dark at its set cutoff (its slope starts early): made up after it
        out[3] * MAKEUP
    }
}

pub type FilterBox = Filter<Diode>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
