//! [mi.beads~]: Mutable Instruments Beads (2021), running its own DSP code through the
//! engine of the beads~ Pd external: a granular texture synthesizer -- grains from a
//! recording buffer (or, in synth mode, from wavetables), a delay / feedback path and a
//! reverb, at the quality's own rate and bit depth.
//!
//! models (the quality setting): digital (48 kHz 16-bit), vintage (32 kHz 12-bit), clean
//! (tape: 24 kHz 12-bit), dirty (tape: 24 kHz mu-law, wow and flutter), synth (no input:
//! grains of the wavetables; feedback picks the bank).
//! knobs: time, size, shape, pitch (semitones, ±24), their attenuverters timeamt sizeamt
//! shapeamt pitchamt (with nothing patched: + a smooth random walk, - random jumps),
//! density (below 0.48 regular grains, above 0.52 random, between: only on seeds),
//! feedback, drywet, reverb; lock (SEED held down for good: grains all the time, on by
//! default -- off, as on the module, grains come only from the SEED jack or `bang`).
//!
//! jacks in: left, right (audio), seed (a gate: grains on its edges; patched, density
//! picks a clock division or a probability), freeze (a gate), time, size, shape
//! (1 = 5 V), v/oct (1 = an octave), density (1 = 5 V).  left, right.
//! `bang`: tap SEED; `freeze 0/1`, `seedlock 0/1` (= lock), `mono 0/1` (twice
//! the buffer), `gatemode 0/1`, `trim`; `clear`: empty the buffer.

use mi_common::*;
use std::ffi::c_void;

extern "C" {
    fn mi_beads_new(sr: f32) -> *mut c_void;
    fn mi_beads_free(p: *mut c_void);
    fn mi_beads_rate(p: *mut c_void, sr: f32);
    fn mi_beads_set(p: *mut c_void, knobs: *const f32, quality: i32, synth: i32);
    fn mi_beads_cv(p: *mut c_void, c: i32, patched: i32, v: f32);
    fn mi_beads_do(p: *mut c_void, what: i32, v: i32);
    fn mi_beads_reserve(p: *mut c_void) -> f32;
    fn mi_beads_render(p: *mut c_void, l: *const f32, r: *const f32, ol: *mut f32, or: *mut f32, n: i32);
}

pub struct Beads {
    v: *mut c_void,
    quiet: [u32; 7],
    seed: Edge,
    frozen: bool,
    freeze_msg: bool,
    reserve: f32,
    env: f32,
    lock: Option<bool>,
}

unsafe impl Send for Beads {}

impl Drop for Beads {
    fn drop(&mut self) {
        unsafe { mi_beads_free(self.v) }
    }
}

const BLOCK: usize = 16;
/// jacks
const SEED: usize = 2;
const FREEZE: usize = 3;

impl Module for Beads {
    const NAME: &'static str = "mi.beads~";
    const ABOUT: &'static str = "Mutable Instruments Beads: granular texture synthesizer with delay and reverb (its own code)";
    const KNOBS: &'static [Param] = &[
        Param::lin("time", 0.0, 1.0, 0.5, ""),
        Param::lin("size", 0.0, 1.0, 0.5, ""),
        Param::lin("shape", 0.0, 1.0, 0.5, ""),
        Param::lin("pitch", -24.0, 24.0, 0.0, ""),
        Param::lin("timeamt", -1.0, 1.0, 0.0, ""),
        Param::lin("sizeamt", -1.0, 1.0, 0.0, ""),
        Param::lin("shapeamt", -1.0, 1.0, 0.0, ""),
        Param::lin("pitchamt", -1.0, 1.0, 0.0, ""),
        Param::lin("density", 0.0, 1.0, 0.7, ""),
        Param::lin("feedback", 0.0, 1.0, 0.0, ""),
        Param::lin("drywet", 0.0, 1.0, 0.5, ""),
        Param::lin("reverb", 0.0, 1.0, 0.0, ""),
        Param::steps("lock", &[0.0, 1.0], 1.0, ""),
    ];
    const MODELS: &'static [&'static str] = &["digital", "vintage", "clean", "dirty", "synth"];
    const INS: &'static [&'static str] = &["left", "right", "seed", "freeze", "time", "size", "shape", "v/oct", "density"];
    const OUTS: &'static [&'static str] = &["left", "right"];
    /// the engine resamples itself (Beads' rate depends on the quality)
    const RATE: f32 = 0.0;
    const BLOCK: usize = BLOCK;
    const COLOR: u32 = 0xc8a0e8;
    const W: u32 = 320;
    const H: u32 = 170;

    fn new() -> Self {
        let v = unsafe { mi_beads_new(48000.0) };
        assert!(!v.is_null(), "mi.beads~: no memory");
        Beads { v, quiet: [u32::MAX; 7], seed: Edge::default(), frozen: false, freeze_msg: false, reserve: 1.0, env: 0.0, lock: None }
    }

    fn host_rate(&mut self, sr: f32) {
        unsafe { mi_beads_rate(self.v, sr) }
    }

    fn bang(&mut self) {
        unsafe { mi_beads_do(self.v, 6, 1) }
    }

    fn clear(&mut self) {
        unsafe { mi_beads_do(self.v, 8, 0) }
    }

    fn msg(&mut self, sel: &str, a: &[Atom], p: &mut [f32]) -> bool {
        let on = a.first().and_then(|x| x.f()).unwrap_or(1.0) != 0.0;
        let what = match sel {
            "freeze" => {
                self.freeze_msg = on;
                return true;
            }
            "seedlock" => {
                p[12] = on as i32 as f32;
                return true;
            }
            "mono" => 3,
            "gatemode" => 9,
            "trim" => 7,
            _ => return false,
        };
        unsafe { mi_beads_do(self.v, what, on as i32) };
        true
    }

    fn render(&mut self, ins: &[&[f32]], outs: &mut [&mut [f32]], c: &Ctl) {
        // patched: anything in the last half second (blocks of 16 at rpd's rate, ~48k)
        for (k, q) in self.quiet.iter_mut().enumerate() {
            *q = if patched(ins[2 + k]) { 0 } else { q.saturating_add(1) };
        }
        let on = |k: usize| self.quiet[k] < 1500;
        let synth = c.model == 4;
        // Beads' Media runs the other way: 0 dirty tape .. 3 digital (in synth mode: the resolution)
        let media = 3 - c.model.min(3) as i32;
        unsafe { mi_beads_set(self.v, c.p.as_ptr(), media, synth as i32) };
        let lock = c.p[12] > 0.5;
        if self.lock != Some(lock) {
            self.lock = Some(lock);
            unsafe { mi_beads_do(self.v, 2, lock as i32) };
        }
        // the seed jack: a gate (patching it while signal comes)
        if on(0) {
            let (_, high) = self.seed.rise(ins[SEED]);
            unsafe { mi_beads_do(self.v, 4, high as i32) };
        } else if self.quiet[0] == 1500 {
            unsafe { mi_beads_do(self.v, 5, 0) };
        }
        let frozen = self.freeze_msg || ins[FREEZE].iter().any(|v| *v > 0.5);
        if frozen != self.frozen {
            self.frozen = frozen;
            unsafe { mi_beads_do(self.v, 0, frozen as i32) };
        }
        // the CVs: time size shape (1 = 5 V), v/oct in semitones, density
        for (k, j) in [(0, 4), (1, 5), (2, 6), (3, 7), (4, 8)] {
            let v = mean(ins[j]) * if k == 3 { 12.0 } else { 1.0 };
            unsafe { mi_beads_cv(self.v, k, on(j - 2) as i32, v) };
        }
        let (o, r) = outs.split_at_mut(1);
        unsafe { mi_beads_render(self.v, ins[0].as_ptr(), ins[1].as_ptr(), o[0].as_mut_ptr(), r[0].as_mut_ptr(), BLOCK as i32) };
        self.reserve = unsafe { mi_beads_reserve(self.v) };
        let pk = o[0].iter().chain(r[0].iter()).fold(0f32, |m, v| m.max(v.abs()));
        self.env = (self.env * 0.97).max(pk);
    }

    fn lights(&self) -> Vec<f32> {
        // the buffer's room to write (the overwrite reserve), frozen, the level
        vec![self.reserve.clamp(0.0, 1.0), if self.frozen { 1.0 } else { 0.0 }, self.env.min(1.0)]
    }
}

pub type Box = Mod<Beads>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    fn wet_peak(model: usize, lock: f32) -> f32 {
        let sr = 48000.0;
        let mut e: Engine<Beads> = Engine::new(sr);
        let mut p: Vec<f32> = Beads::KNOBS.iter().map(|k| k.def).collect();
        p[10] = 1.0;
        p[12] = lock;
        // time 0: grains of the newest audio (further back the buffer is still empty)
        p[0] = 0.0;
        let n = 64;
        let mut outs = vec![0.0; 2 * n];
        let mut pk = 0f32;
        for b in 0..1500 {
            let mut ins = vec![0.0; 9 * n];
            for i in 0..n {
                let s = 0.5 * (std::f64::consts::TAU * 440.0 * (b * n + i) as f64 / sr as f64).sin() as f32;
                ins[i] = s;
                ins[n + i] = s;
            }
            e.run(&ins, &mut outs, n, &Ctl { p: &p, model });
            assert!(outs.iter().all(|v| v.is_finite()));
            if b > 750 {
                pk = outs.iter().fold(pk, |a, v| a.max(v.abs()));
            }
        }
        pk
    }

    #[test]
    fn grains_come_out() {
        // a 440 Hz sine in, all wet, seed locked: grains in every quality and in synth mode
        for model in 0..Beads::MODELS.len() {
            let pk = wet_peak(model, 1.0);
            assert!(pk > 0.02 && pk <= 1.0, "model {}: {pk}", Beads::MODELS[model]);
        }
    }

    #[test]
    fn no_seed_no_grains() {
        // unlocked with nothing at SEED: as the module, no grains
        assert!(wet_peak(0, 0.0) < 0.001);
    }
}
