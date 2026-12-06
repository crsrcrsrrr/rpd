//! [ao.dco~]: the digitally controlled oscillator -- a counter, clocked a few MHz, resets
//! an integrator each period: the pitch never drifts.  The ramp's slope is set apart, by a
//! current from a DAC that follows the pitch through a smoothing filter; when the pitch
//! jumps or glides, the current lags and each ramp ends too low or too high until it
//! catches up (the swell and dip of a Juno's glide).  A flip-flop on the counter gives the
//! sub oscillator, a square an octave down.  Roland's Juno-6 / 60 / 106, the Alpha Juno, the
//! Korg Poly-61 and the DCOs after them.
//!
//! params: freq, pw (0.05 .. 0.95), sub (0 .. 1: the sub's level in mix), lag (0 .. 1: the
//! current's smoothing, 0 .. 50 ms).  Modes: saw, pulse, sub, mix (saw + pulse + sub, as
//! the Juno's mixer).

use ao_common::*;

#[derive(Clone)]
pub struct Dco {
    /// phase over two cycles (the sub's)
    w: f32,
    /// the ramp's charging current, as the frequency it would make
    i: f32,
}

impl Model for Dco {
    const NAME: &'static str = "ao.dco~";
    const ABOUT: &'static str = "DCO (Juno-106 style): counter-reset ramp, lagging amplitude, sub octave; saw, pulse, sub, mix";
    const PARAMS: &'static [Param] =
        &[Param::freq(220.0), Param::new("pw", 0.05, 0.95, 0.5, false), Param::new("sub", 0.0, 1.0, 0.5, false), Param::new("lag", 0.0, 1.0, 0.3, false)];
    const MODES: &'static [&'static str] = &["saw", "pulse", "sub", "mix"];
    fn new() -> Self {
        Dco { w: 0.0, i: 0.0 }
    }
    fn reset(&mut self) {
        self.w = 0.0;
    }
    fn step(&mut self, f: f32, fm: f32, sync: Option<f32>, p: &[f32], mode: usize, sr: f32, e: &mut Edges) -> f32 {
        let f = expo(f, fm).max(0.0);
        // the DAC's current follows the pitch (a fresh one starts on it)
        let tau = p[3] * 0.05;
        if self.i <= 0.0 || tau <= 0.0 {
            self.i = f;
        } else {
            self.i += (f - self.i) * (1.0 - (-1.0 / (tau * sr)).exp());
        }
        // how far the ramp gets in a period: 1 when the current fits the pitch
        let a = if f > 0.0 { (self.i / f).clamp(0.25, 2.5) } else { 1.0 };
        let inc = (f / sr * 0.5).min(0.225);
        let (pw, subl) = (p[1], p[2]);
        // the comparator: high until the ramp passes 2 pw - 1 (never, if it ends lower)
        let tp = pw / a;
        let wave = |w: f32| -> (f32, f32) {
            let v = if w < 0.5 { 2.0 * w } else { 2.0 * w - 1.0 };
            let saw = (-1.0 + 2.0 * a * v, 4.0 * a);
            let pulse = if v < tp { 1.0 } else { -1.0 };
            let sub = if w < 0.5 { 1.0 } else { -1.0 };
            match mode {
                0 => saw,
                1 => (pulse, 0.0),
                2 => (sub, 0.0),
                _ => (0.4 * (saw.0 + pulse + subl * sub), 0.4 * saw.1),
            }
        };
        let mut bps = [Bp { at: 0.5, start: true }, Bp::at(0.0), Bp::at(0.0)];
        let mut n = 1;
        if (mode == 1 || mode == 3) && tp < 1.0 {
            bps[1] = Bp::at(tp / 2.0);
            bps[2] = Bp::at(0.5 + tp / 2.0);
            n = 3;
        }
        phase_step(&mut self.w, inc, sync, &bps[..n], wave, e)
    }
}

pub type OscBox = Osc<Dco>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(OscBox);
