//! [mi.warps~]: Mutable Instruments Warps (2015), running its own DSP code at 96 kHz: a
//! meta-modulator of two signals, the carrier and the modulator -- crossfade, cross-folding,
//! diode and digital ring modulation, XOR, comparator, vocoder -- along one knob
//! (algorithm), and its easter egg: a frequency shifter.
//!
//! models: ext (the carrier is the carrier jack), sine, tri, saw (the internal oscillator
//! is, at note), shifter (the easter egg: frequency shift by algorithm, phase by timbre).
//! knobs: algorithm, timbre, level1 (the carrier's drive; with the internal oscillator: its
//! note, 12 + 0 .. 60), level2 (the modulator's drive).
//!
//! jacks in: carrier, modulator (audio), level1, level2 (1 = 5 V: the drive, through the
//! knob; level1 is the oscillator's v/oct when it plays, 1 = an octave), algo, timbre
//! (1 = 5 V, added to the knobs).  out, aux (the modulator through the same treatment, or
//! the shifter's other side).

use mi_common::*;

#[repr(C)]
#[derive(Default)]
struct WarpsIn {
    drive1: f32,
    drive2: f32,
    algorithm: f32,
    parameter: f32,
    shift_pot: f32,
    shift_cv: f32,
    phase_shift: f32,
    note: f32,
    carrier_shape: i32,
    easter_egg: i32,
}

extern "C" {
    fn mi_warps_new() -> *mut std::ffi::c_void;
    fn mi_warps_free(p: *mut std::ffi::c_void);
    fn mi_warps_render(p: *mut std::ffi::c_void, w: *const WarpsIn, c: *const f32, m: *const f32, out: *mut f32, aux: *mut f32, n: i32);
}

pub struct Warps {
    v: *mut std::ffi::c_void,
    quiet: [u32; 2],
    note_cv: f32,
    env: [f32; 2],
}

unsafe impl Send for Warps {}

impl Drop for Warps {
    fn drop(&mut self) {
        unsafe { mi_warps_free(self.v) }
    }
}

const BLOCK: usize = 60;

impl Module for Warps {
    const NAME: &'static str = "mi.warps~";
    const ABOUT: &'static str = "Mutable Instruments Warps: meta-modulator (ring mod, fold, XOR, vocoder ..) and frequency shifter (its own code)";
    const KNOBS: &'static [Param] = &[
        Param::lin("algorithm", 0.0, 1.0, 0.25, ""),
        Param::lin("timbre", 0.0, 1.0, 0.5, ""),
        Param::lin("level1", 0.0, 1.0, 0.8, ""),
        Param::lin("level2", 0.0, 1.0, 0.8, ""),
    ];
    const MODELS: &'static [&'static str] = &["ext", "sine", "tri", "saw", "shifter"];
    const INS: &'static [&'static str] = &["carrier", "modulator", "level1", "level2", "algo", "timbre"];
    const OUTS: &'static [&'static str] = &["out", "aux"];
    const RATE: f32 = 96000.0;
    const BLOCK: usize = BLOCK;
    const COLOR: u32 = 0xe08850;
    const W: u32 = 250;
    const H: u32 = 130;

    fn new() -> Self {
        let v = unsafe { mi_warps_new() };
        assert!(!v.is_null(), "mi.warps~: no memory");
        Warps { v, quiet: [u32::MAX; 2], note_cv: 0.0, env: [0.0; 2] }
    }

    fn render(&mut self, ins: &[&[f32]], outs: &mut [&mut [f32]], c: &Ctl) {
        let p = c.p;
        let cv = |j: usize| mean(ins[j]);
        for k in 0..2 {
            self.quiet[k] = if patched(ins[2 + k]) { 0 } else { self.quiet[k].saturating_add(1) };
        }
        // patched: within the last half second (800 blocks of 60 at 96k)
        let on = |k: usize| self.quiet[k] < 800;
        let internal = (1..=3).contains(&c.model);
        // the drives: the knob squared, times the CV when one is patched (as the module)
        let drive = |k: usize| {
            let pot = p[2 + k];
            if on(k) && !(internal && k == 0) {
                (pot * pot * cv(2 + k) * 1.6).clamp(0.0, 1.0)
            } else {
                pot * pot
            }
        };
        let mut algorithm = (p[0] + cv(4) * 2.0 / 5.0 * 5.0 * 0.4).clamp(0.0, 1.0);
        if algorithm <= 0.125 {
            algorithm = (algorithm * 1.08 - 0.01).clamp(0.0, 1.0);
        }
        // the internal oscillator: its note from level1 (and level1 cv as v/oct)
        let target = if on(0) { cv(2) * 12.0 } else { 0.0 };
        let iv = target - self.note_cv;
        if iv.abs() > 0.4 {
            self.note_cv = target;
        } else {
            self.note_cv += 0.1 * iv;
        }
        let note = 12.0 + 60.0 * p[2] + self.note_cv;
        let shift_cv = (cv(4) * 2.0 * 0.2).clamp(-1.0, 1.0);
        let w = WarpsIn {
            drive1: if internal { 1.0 } else { drive(0) },
            drive2: drive(1),
            algorithm,
            parameter: (p[1] + cv(5) * 0.4 * 2.0).clamp(0.0, 1.0),
            shift_pot: p[0],
            shift_cv,
            phase_shift: (p[0] + shift_cv * 2.0).clamp(0.0, 1.0),
            note,
            carrier_shape: if internal { c.model as i32 } else { 0 },
            easter_egg: (c.model == 4) as i32,
        };
        let (o, a) = outs.split_at_mut(1);
        unsafe { mi_warps_render(self.v, &w, ins[0].as_ptr(), ins[1].as_ptr(), o[0].as_mut_ptr(), a[0].as_mut_ptr(), BLOCK as i32) };
        for (k, x) in [&*o[0], &*a[0]].iter().enumerate() {
            let pk = x.iter().fold(0f32, |m, v| m.max(v.abs()));
            self.env[k] = (self.env[k] * 0.97).max(pk);
        }
    }

    fn lights(&self) -> Vec<f32> {
        vec![self.env[0].min(1.0), self.env[1].min(1.0)]
    }
}

pub type Box = Mod<Warps>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    fn run(model: usize, algorithm: f32, carrier: f32, modulator: f32) -> (f32, Vec<f32>) {
        let sr = 48000.0;
        let mut e: Engine<Warps> = Engine::new(sr);
        let mut p: Vec<f32> = Warps::KNOBS.iter().map(|k| k.def).collect();
        p[0] = algorithm;
        p[2] = 1.0;
        p[3] = 1.0;
        let n = 64;
        let mut outs = vec![0.0; 2 * n];
        let mut y = vec![];
        let mut pk = 0f32;
        for b in 0..1500 {
            let mut ins = vec![0.0; 6 * n];
            for i in 0..n {
                let t = (b * n + i) as f64 / sr as f64;
                ins[i] = 0.5 * (std::f64::consts::TAU * carrier as f64 * t).sin() as f32;
                ins[n + i] = 0.5 * (std::f64::consts::TAU * modulator as f64 * t).sin() as f32;
            }
            e.run(&ins, &mut outs, n, &Ctl { p: &p, model });
            assert!(outs.iter().all(|v| v.is_finite()));
            if b > 750 {
                pk = outs[..n].iter().fold(pk, |a, v| a.max(v.abs()));
                y.extend_from_slice(&outs[..n]);
            }
        }
        (pk, y)
    }

    /// the level of f in y (48 kHz), by correlation
    fn level(y: &[f32], f: f32) -> f32 {
        let (mut s, mut c) = (0.0f64, 0.0f64);
        for (i, v) in y.iter().enumerate() {
            let w = std::f64::consts::TAU * f as f64 * i as f64 / 48000.0;
            s += *v as f64 * w.sin();
            c += *v as f64 * w.cos();
        }
        ((s * s + c * c).sqrt() * 2.0 / y.len() as f64) as f32
    }

    #[test]
    fn every_model_and_algorithm_sounds() {
        for model in 0..Warps::MODELS.len() {
            // (fully up the vocoder freezes its envelope: from the start, an empty one)
            for a in [0.0, 0.3, 0.5, 0.7, 0.9] {
                let (pk, _) = run(model, a, 300.0, 1100.0);
                // the saw model vocodes noise: through one band of a sine, quietly
                let least = if model == 3 && a > 0.75 { 0.0003 } else { 0.01 };
                assert!(pk > least && pk < 2.0, "model {} algorithm {a}: {pk}", Warps::MODELS[model]);
            }
        }
    }

    #[test]
    fn ring_modulates() {
        // around algorithm 0.25 (ring modulation): sum and difference, little of either input
        let (_, y) = run(0, 0.375, 300.0, 1100.0);
        let (sum, diff, car) = (level(&y, 1400.0), level(&y, 800.0), level(&y, 300.0));
        assert!(sum > 4.0 * car && diff > 4.0 * car, "sum {sum} diff {diff} carrier {car}");
    }
}
