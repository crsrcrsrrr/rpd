//! [ao.saw~]: the sawtooth core -- a current (from an exponential converter) charges a
//! capacitor up a ramp; a comparator sees it reach the top and a transistor dumps it back
//! down.  The dump takes a few microseconds, so each cycle is a little longer than the
//! converter asks for (high notes go flat unless trimmed) and the fall is a steep slope,
//! not a jump.  Moog's 921 and the Minimoog, the ARP 2600, the CEM3340 / SSM2030 chips of
//! the Prophet-5, OB-Xa and most of the rest.
//!
//! The other waves come off the ramp as in those circuits: pulse from a comparator against
//! pw, triangle from a full-wave rectifier (with its little notch at the reset), sine from
//! the triangle through a transistor pair's tanh.
//!
//! params: freq, pw (0.05 .. 0.95), track (0 .. 1: the reset's length, 0 .. 20 us: 0 is the
//! perfectly trimmed core), drift.  Modes: saw, pulse, tri, sine.

use ao_common::*;

#[derive(Clone)]
pub struct Saw {
    v: f32,
}

/// the longest reset, s
const RESET: f32 = 20e-6;
/// the sine shaper's drive
const K: f32 = 1.5;

impl Model for Saw {
    const NAME: &'static str = "ao.saw~";
    const ABOUT: &'static str = "sawtooth core VCO (Moog 921 / Minimoog / CEM3340 style): saw, pulse, tri, sine";
    const PARAMS: &'static [Param] = &[Param::freq(110.0), Param::new("pw", 0.05, 0.95, 0.5, false), Param::new("track", 0.0, 1.0, 0.1, false), Param::drift(0.3)];
    const MODES: &'static [&'static str] = &["saw", "pulse", "tri", "sine"];
    fn new() -> Self {
        Saw { v: 0.0 }
    }
    fn reset(&mut self) {
        self.v = 0.0;
    }
    fn step(&mut self, f: f32, fm: f32, sync: Option<f32>, p: &[f32], mode: usize, sr: f32, e: &mut Edges) -> f32 {
        // the ramp can't run backwards
        let f = expo(f, fm).max(0.0);
        let tr = p[2] * RESET;
        // a cycle: the ramp (1/f) and the reset (tr); q the reset's share of it
        let mut q = f * tr / (1.0 + f * tr);
        if q < 0.002 {
            q = 0.0;
        }
        let r = 1.0 - q;
        let inc = (f / (1.0 + f * tr) / sr).min(0.45);
        let c = 2.0 * p[1] - 1.0;
        let saw = |u: f32| {
            if u < r {
                (-1.0 + 2.0 * u / r, 2.0 / r)
            } else {
                (1.0 - 2.0 * (u - r) / q, -2.0 / q)
            }
        };
        let (sn, tk) = (K.tanh(), K);
        let wave = |u: f32| -> (f32, f32) {
            let (s, ds) = saw(u);
            match mode {
                0 => (s, ds),
                1 => (if s > c { -1.0 } else { 1.0 }, 0.0),
                2 => (2.0 * s.abs() - 1.0, 2.0 * ds * s.signum()),
                // in the reset's notch (far shorter than a sample) the shaper's curve can't
                // be heard, and would alias: there it is the triangle's straight lines
                _ if u >= r => (2.0 * s.abs() - 1.0, 2.0 * ds * s.signum()),
                _ => {
                    let t = 2.0 * s.abs() - 1.0;
                    (tanh(tk * t) / sn, tk * dtanh(tk * t) / sn * 2.0 * ds * s.signum())
                }
            }
        };
        let mut bps = [Bp::at(0.0); 3];
        let mut n = 0;
        if q > 0.0 {
            bps[n] = Bp::at(r);
            n += 1;
        }
        match mode {
            0 => {}
            1 => {
                bps[n] = Bp::at((c + 1.0) / 2.0 * r);
                n += 1;
                if q > 0.0 {
                    bps[n] = Bp::at(r + (1.0 - c) / 2.0 * q);
                    n += 1;
                }
            }
            _ => {
                bps[n] = Bp::at(r / 2.0);
                n += 1;
                if q > 0.0 {
                    bps[n] = Bp::at(r + q / 2.0);
                    n += 1;
                }
            }
        }
        phase_step(&mut self.v, inc, sync, &bps[..n], wave, e)
    }
}

pub type OscBox = Osc<Saw>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(OscBox);
