//! [ao.wien~]: the Wien bridge -- an amplifier with an RC band pass in its feedback rings
//! at the band's centre when its gain is just 3.  A little lamp in the negative feedback
//! holds it there: louder warms the filament, its resistance rises, the gain falls.  The lamp
//! is slow, so the level breathes: it swells up from nothing at the start and bounces after a
//! kick or a change, and with too much gain the amplifier clips before the lamp catches it.
//! Hewlett and Packard's 200A (1939), and every sine generator on a bench since.
//!
//! params: freq, gain (0 .. 1: the amplifier's gain past 3: how fast it starts and how hard
//! it drives), lamp (0.01 .. 2 s: the filament's warming time), drift.  `bang` kicks it.
//! Modes: out (the amplifier), quad (the bridge's other capacitor: the same sine, a quarter
//! cycle later).

use ao_common::*;
use std::f32::consts::PI;

#[derive(Clone)]
pub struct Wien {
    /// the two capacitors (a state variable resonator's integrators)
    ic1: f32,
    ic2: f32,
    /// the lamp's heat (mean square of the output, lagged)
    heat: f32,
    /// the output last sample (for cycle starts)
    y: f32,
    kick: bool,
    rng: Rng,
}

/// the lamp's pull on the gain per unit of heat (settles at 0.8 at gain 0.15)
const LAMP: f32 = 0.028;

/// the rails: straight to +-1, then bending over to +-1.2
#[inline]
fn rail(x: f32) -> f32 {
    let a = x.abs();
    if a <= 1.0 {
        x
    } else {
        (1.0 + 0.2 * tanh((a - 1.0) / 0.2)).copysign(x)
    }
}

impl Model for Wien {
    const NAME: &'static str = "ao.wien~";
    const ABOUT: &'static str = "Wien bridge sine oscillator with lamp (HP 200A style): breathing level, bang kicks it";
    const PARAMS: &'static [Param] =
        &[Param::freq(440.0), Param::new("gain", 0.0, 1.0, 0.15, false), Param::new("lamp", 0.01, 2.0, 0.25, true), Param::drift(0.1)];
    const MODES: &'static [&'static str] = &["out", "quad"];
    const SETTLE: usize = 96000;
    fn new() -> Self {
        Wien { ic1: 0.0, ic2: 0.0, heat: 0.0, y: 0.0, kick: false, rng: Rng::new(0x5eed) }
    }
    fn reset(&mut self) {
        self.ic1 = 0.0;
        self.ic2 = 0.0;
        self.heat = 0.0;
        self.y = 0.0;
    }
    fn trigger(&mut self) -> bool {
        self.kick = true;
        true
    }
    fn step(&mut self, f: f32, fm: f32, _sync: Option<f32>, p: &[f32], mode: usize, sr: f32, e: &mut Edges) -> f32 {
        let f = expo(f, fm).abs().clamp(1.0, 0.45 * sr);
        let g = (PI * f / sr).tan();
        // the loop's gain past 3, less what the lamp's heat takes: negative damping grows
        let excess = 0.003 + 0.1 * p[1];
        let k = LAMP * self.heat - excess;
        // thermal noise starts it; a kick knocks it
        let v0 = self.rng.next() * 1e-5;
        if std::mem::take(&mut self.kick) {
            self.ic1 += if self.ic1 < 0.0 { -1.5 } else { 1.5 };
        }
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = v0 - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = rail(2.0 * v1 - self.ic1);
        self.ic2 = rail(2.0 * v2 - self.ic2);
        let y = rail(v1);
        // the lamp warms to the output's power, cools over `lamp`
        self.heat += (2.0 * y * y - self.heat) * (1.0 - (-1.0 / (p[2] * sr)).exp());
        if self.y <= 0.0 && y > 0.0 {
            e.begin(y / (y - self.y));
        }
        self.y = y;
        if !(self.ic1.is_finite() && self.ic2.is_finite()) {
            self.reset();
        }
        if mode == 1 {
            rail(v2)
        } else {
            y
        }
    }
}

pub type OscBox = Osc<Wien>;
// the library entry (left out when the model is used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(OscBox);
