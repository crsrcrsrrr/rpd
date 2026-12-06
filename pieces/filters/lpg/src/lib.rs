//! [af.lpg~]: the low pass gate -- a vactrol (a lamp and a light-dependent resistor) opens
//! a low pass filter and an amplifier together: fast to open, slow and uneven to close, so
//! a strike rings out like a struck thing.  Don Buchla's 292 (and the Optomix, Natural Gate
//! and the many after them).
//!
//! params: level (0 .. 1: how open; inlet 1's signal above 0 takes over -- a control
//! voltage, e.g. an envelope), res, decay (s: the vactrol's fall from open).  `bang` strikes
//! it (opens it fully, then it falls).  Modes: combo (filter + amplifier), lp, vca.

use af_common::*;

#[derive(Clone)]
pub struct Lpg {
    f: Svf,
    /// the vactrol's light (0 dark .. 1 open)
    v: f32,
    strike: bool,
}

/// The filter's cutoff with the vactrol at `v` (0 dark .. 1 open), Hz: 30 .. about 19 k.
fn cutoff(v: f32) -> f32 {
    30.0 * 2f32.powf(9.3 * v.clamp(0.0, 1.0).powf(0.8))
}

impl Model for Lpg {
    const NAME: &'static str = "af.lpg~";
    const ABOUT: &'static str = "vactrol low pass gate (Buchla 292 style): lp + vca, bang strikes it";
    const PARAMS: &'static [Param] = &[
        Param::new("level", 0.0, 1.0, 0.0, false),
        Param::new("res", 0.0, 1.0, 0.2, false),
        Param::new("decay", 0.05, 3.0, 0.6, true),
    ];
    const MODES: &'static [&'static str] = &["combo", "lp", "vca"];
    // the handle sits at the cutoff the level opens it to
    fn hz(level: f32) -> f32 {
        cutoff(level)
    }
    fn from_hz(hz: f32) -> f32 {
        ((hz.max(30.0) / 30.0).log2() / 9.3).clamp(0.0, 1.0).powf(1.0 / 0.8)
    }
    fn new() -> Self {
        Lpg { f: Svf::default(), v: 0.0, strike: false }
    }
    fn reset(&mut self) {
        *self = Lpg::new();
    }
    fn trigger(&mut self) {
        self.strike = true;
    }
    fn run(&mut self, x: f32, p: &[f32], mode: usize, sr: f32) -> f32 {
        if std::mem::take(&mut self.strike) {
            self.v = 1.0;
        }
        let t = p[0].clamp(0.0, 1.0);
        // the vactrol: opens in a few ms; closes over `decay`, slower the darker it gets
        let tau = if t > self.v { 0.004 } else { p[2] * (0.35 + (1.0 - self.v)) };
        self.v += (t - self.v) * (1.0 - (-1.0 / (tau * sr)).exp());
        let v = self.v;
        let fc = if mode == 2 { 20000.0 } else { cutoff(v) };
        let k = 2.0 - 1.6 * p[1];
        let (lp, ..) = self.f.run(x, warp(fc, sr), k, |s| s);
        let amp = if mode == 1 { 1.0 } else { v.powf(1.3) };
        lp * amp
    }
}

pub type FilterBox = Filter<Lpg>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(FilterBox);
