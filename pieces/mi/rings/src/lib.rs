//! [mi.rings~]: Mutable Instruments Rings (2015), running its own DSP code: a resonator
//! (modal, sympathetic strings, Karplus-Strong string, and the hidden FM voice, quantized
//! sympathetic strings, string and reverb) excited by the input or by its own exciter, 1, 2
//! or 4 voices; and the easter egg, "Disastrous Peace": a string synth with six effects.
//!
//! knobs: note (the frequency knob: 12 + 0 .. 60 semitones), structure, brightness,
//! damping, position, fm (the attenuverter on the fm jack), poly (1, 2, 4 voices).
//!
//! jacks in: in (audio: the exciter; unpatched, Rings strikes itself), strum (above 0.5),
//! v/oct (1 = an octave; unpatched, the note is free, not quantized), fm (1 = 5 V, through
//! fm), structure, brightness, damping, position (1 = 5 V, added to the knobs).
//! out (odd voices), aux (even).  `bang`: strum.

use mi_common::*;

#[repr(C)]
#[derive(Default)]
struct RingsIn {
    structure: f32,
    brightness: f32,
    damping: f32,
    position: f32,
    tonic: f32,
    note: f32,
    fm: f32,
    chord: i32,
    strum: i32,
    internal_exciter: i32,
    internal_strum: i32,
    internal_note: i32,
    model: i32,
    poly: i32,
}

extern "C" {
    fn mi_rings_new() -> *mut std::ffi::c_void;
    fn mi_rings_free(p: *mut std::ffi::c_void);
    fn mi_rings_render(p: *mut std::ffi::c_void, r: *const RingsIn, i: *const f32, out: *mut f32, aux: *mut f32, n: i32);
}

pub struct Rings {
    v: *mut std::ffi::c_void,
    strum: Edge,
    banged: bool,
    quiet: [u32; 8],
    fm_cv: f32,
    chord: i32,
    env: f32,
}

unsafe impl Send for Rings {}

impl Drop for Rings {
    fn drop(&mut self) {
        unsafe { mi_rings_free(self.v) }
    }
}

const BLOCK: usize = 24;
const NUM_CHORDS: i32 = 11;

impl Module for Rings {
    const NAME: &'static str = "mi.rings~";
    const ABOUT: &'static str = "Mutable Instruments Rings: resonator (modal, strings, FM) and its easter egg string synth (its own code)";
    const KNOBS: &'static [Param] = &[
        Param::lin("note", 12.0, 72.0, 36.0, ""),
        Param::lin("structure", 0.0, 1.0, 0.4, ""),
        Param::lin("brightness", 0.0, 1.0, 0.5, ""),
        Param::lin("damping", 0.0, 1.0, 0.5, ""),
        Param::lin("position", 0.0, 1.0, 0.5, ""),
        Param::lin("fm", -1.0, 1.0, 0.0, ""),
        Param::steps("poly", &[1.0, 2.0, 4.0], 1.0, ""),
    ];
    const MODELS: &'static [&'static str] =
        &["modal", "sympathetic", "string", "fm", "quantized", "reverb", "formant", "chorus", "verb", "formant2", "ensemble", "verb2"];
    const INS: &'static [&'static str] = &["in", "strum", "v/oct", "fm", "struct", "bright", "damp", "pos"];
    const OUTS: &'static [&'static str] = &["out", "aux"];
    const RATE: f32 = 48000.0;
    const BLOCK: usize = BLOCK;
    const COLOR: u32 = 0xe0c060;
    const W: u32 = 280;
    const H: u32 = 150;

    fn new() -> Self {
        let v = unsafe { mi_rings_new() };
        assert!(!v.is_null(), "mi.rings~: no memory");
        Rings { v, strum: Edge::default(), banged: false, quiet: [u32::MAX; 8], fm_cv: 0.0, chord: 0, env: 0.0 }
    }

    fn bang(&mut self) {
        self.banged = true;
    }

    fn render(&mut self, ins: &[&[f32]], outs: &mut [&mut [f32]], c: &Ctl) {
        for (j, q) in self.quiet.iter_mut().enumerate() {
            *q = if patched(ins[j]) { 0 } else { q.saturating_add(1) };
        }
        // patched: anything in the last half second (2000 blocks of 24 at 48k is 1 s)
        let on = |j: usize| self.quiet[j] < 1000;
        let p = c.p;
        let cv = |j: usize| mean(ins[j]);
        let (rise, _) = self.strum.rise(ins[1]);
        // fm: as the firmware smooths it (48 semitones for 5 V, through the attenuverter)
        let fm = cv(3) * 48.0;
        let err = fm - self.fm_cv;
        if err.abs() >= 0.8 {
            self.fm_cv = fm;
        } else {
            self.fm_cv += 0.02 * err;
        }
        // the chord: structure with hysteresis
        let chord = (p[1] + cv(4)).clamp(0.0, 1.0) * (NUM_CHORDS - 1) as f32;
        let hy = if chord - self.chord as f32 > 0.0 { -0.1 } else { 0.1 };
        self.chord = ((chord + hy + 0.5) as i32).clamp(0, NUM_CHORDS - 1);
        let internal_note = !on(2);
        let r = RingsIn {
            structure: (p[1] + cv(4)).clamp(0.0, 0.9995),
            brightness: (p[2] + cv(5)).clamp(0.0, 1.0),
            damping: (p[3] + cv(6)).clamp(0.0, 1.0),
            position: (p[4] + cv(7)).clamp(0.0, 1.0),
            // with v/oct patched the knob is quantized to semitones
            tonic: if internal_note { p[0] } else { p[0].round() },
            note: if internal_note { 0.0 } else { cv(2) * 12.0 },
            fm: (self.fm_cv * p[5]).clamp(-48.0, 48.0),
            chord: self.chord,
            strum: (rise || self.banged) as i32,
            internal_exciter: !on(0) as i32,
            internal_strum: !(on(1) || self.banged) as i32,
            internal_note: internal_note as i32,
            model: c.model as i32,
            poly: p[6] as i32,
        };
        self.banged = false;
        let (o, a) = outs.split_at_mut(1);
        unsafe { mi_rings_render(self.v, &r, ins[0].as_ptr(), o[0].as_mut_ptr(), a[0].as_mut_ptr(), BLOCK as i32) };
        let pk = o[0].iter().chain(a[0].iter()).fold(0f32, |m, v| m.max(v.abs()));
        self.env = (self.env * 0.95).max(pk);
    }

    fn lights(&self) -> Vec<f32> {
        // the two LEDs: polyphony (here: the voices) and the model's colour as its level
        vec![self.env.min(1.0), self.env.min(1.0) * 0.5]
    }
}

pub type Box = Mod<Rings>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    fn run(model: usize, secs: f32, strum_every: Option<usize>) -> Vec<f32> {
        let mut e: Engine<Rings> = Engine::new(48000.0);
        let p: Vec<f32> = Rings::KNOBS.iter().map(|k| k.def).collect();
        let n = 64;
        let ins = vec![0.0; 8 * n];
        let mut outs = vec![0.0; 2 * n];
        let mut y = vec![];
        for b in 0..(secs * 48000.0) as usize / n {
            if strum_every.is_some_and(|k| b % k == 0) {
                e.m.bang();
            }
            e.run(&ins, &mut outs, n, &Ctl { p: &p, model });
            y.extend(outs[..n].iter().zip(&outs[n..]).map(|(a, b)| a + b));
        }
        y
    }

    #[test]
    fn every_model_rings() {
        for m in 0..Rings::MODELS.len() {
            let y = run(m, 1.0, Some(200));
            let pk = y.iter().fold(0f32, |a, v| a.max(v.abs()));
            assert!(pk > 0.01 && pk < 4.0 && y.iter().all(|v| v.is_finite()), "model {} ({}): peak {pk}", m, Rings::MODELS[m]);
        }
    }
}
