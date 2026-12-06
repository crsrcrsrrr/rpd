//! [mi.elements~]: Mutable Instruments Elements (2014), running its own DSP code: a modal
//! synthesis voice -- an exciter (bow, blow, strike with its mallets, samples and
//! particles) into a resonator (64 modes, or strings) and a reverb ("space").  The easter
//! egg, "Ominous Voice", is a model too.
//!
//! knobs: contour (the exciter envelope), bow, blow, strike (the exciters' levels), flow
//! (blow meta), mallet (strike meta), bowt blowt striket (their timbres), coarse (0 .. 60
//! semitones over 19), fine, fm (the attenuverter on the fm jack), geometry, brightness,
//! damping, position, space.
//!
//! jacks in: blow, strike (audio into the exciters), gate (above 0.5: plays), v/oct (1 =
//! an octave), fm (1 = 5 V, through fm), strength (pressure, 0 .. 1), geometry,
//! brightness, damping, position, space, timbre (all three timbres) (1 = 5 V).
//! out, aux (the stereo pair).  `bang`: a 50 ms gate.

use mi_common::*;

#[repr(C)]
#[derive(Default)]
struct ElementsIn {
    contour: f32,
    bow: f32,
    blow: f32,
    strike: f32,
    bow_timbre: f32,
    blow_meta: f32,
    blow_timbre: f32,
    strike_meta: f32,
    strike_timbre: f32,
    geometry: f32,
    brightness: f32,
    damping: f32,
    position: f32,
    space: f32,
    note: f32,
    modulation: f32,
    strength: f32,
    gate: i32,
    model: i32,
    easter_egg: i32,
}

extern "C" {
    fn mi_elements_new() -> *mut std::ffi::c_void;
    fn mi_elements_free(p: *mut std::ffi::c_void);
    fn mi_elements_render(p: *mut std::ffi::c_void, e: *const ElementsIn, blow: *const f32, strike: *const f32, out: *mut f32, aux: *mut f32, n: i32);
}

pub struct Elements {
    v: *mut std::ffi::c_void,
    /// a bang's gate, samples left
    held: usize,
    note: f32,
    modulation: f32,
    quiet: u32,
    env: f32,
}

unsafe impl Send for Elements {}

impl Drop for Elements {
    fn drop(&mut self) {
        unsafe { mi_elements_free(self.v) }
    }
}

const BLOCK: usize = 16;

impl Module for Elements {
    const NAME: &'static str = "mi.elements~";
    const ABOUT: &'static str = "Mutable Instruments Elements: modal synthesis voice, bow / blow / strike into resonators (its own code)";
    const KNOBS: &'static [Param] = &[
        Param::lin("contour", 0.0, 1.0, 0.5, ""),
        Param::lin("bow", 0.0, 1.0, 0.0, ""),
        Param::lin("blow", 0.0, 1.0, 0.0, ""),
        Param::lin("strike", 0.0, 1.0, 0.7, ""),
        Param::lin("flow", 0.0, 1.0, 0.5, ""),
        Param::lin("mallet", 0.0, 1.0, 0.5, ""),
        Param::lin("bowt", 0.0, 1.0, 0.5, ""),
        Param::lin("blowt", 0.0, 1.0, 0.5, ""),
        Param::lin("striket", 0.0, 1.0, 0.5, ""),
        Param::lin("coarse", 0.0, 60.0, 29.0, ""),
        Param::lin("fine", -1.0, 1.0, 0.0, ""),
        Param::lin("fm", -1.0, 1.0, 0.0, ""),
        Param::lin("geometry", 0.0, 1.0, 0.4, ""),
        Param::lin("brightness", 0.0, 1.0, 0.5, ""),
        Param::lin("damping", 0.0, 1.0, 0.5, ""),
        Param::lin("position", 0.0, 1.0, 0.3, ""),
        Param::lin("space", 0.0, 1.0, 0.3, ""),
    ];
    const MODELS: &'static [&'static str] = &["modal", "string", "strings", "ominous"];
    const INS: &'static [&'static str] = &["blow", "strike", "gate", "v/oct", "fm", "strength", "geom", "bright", "damp", "pos", "space", "timbre"];
    const OUTS: &'static [&'static str] = &["out", "aux"];
    const RATE: f32 = 32000.0;
    const BLOCK: usize = BLOCK;
    const COLOR: u32 = 0x70b8e8;
    const W: u32 = 360;
    const H: u32 = 200;

    fn new() -> Self {
        let v = unsafe { mi_elements_new() };
        assert!(!v.is_null(), "mi.elements~: no memory");
        Elements { v, held: 0, note: 0.0, modulation: 0.0, quiet: u32::MAX, env: 0.0 }
    }

    fn bang(&mut self) {
        self.held = 1600;
    }

    fn render(&mut self, ins: &[&[f32]], outs: &mut [&mut [f32]], c: &Ctl) {
        let p = c.p;
        let cv = |j: usize| mean(ins[j]);
        // v/oct, slewed below a quarter tone as the firmware does
        let target = cv(3) * 12.0;
        let iv = target - self.note;
        if iv.abs() > 0.4 {
            self.note = target;
        } else {
            self.note += 0.1 * iv;
        }
        let m = p[11] * 49.5 * cv(4) / 5.0 * 5.0;
        self.modulation += 0.5 * (m - self.modulation);
        let gate = ins[2].iter().any(|v| *v > 0.5) || self.held > 0;
        self.held = self.held.saturating_sub(BLOCK);
        if patched(ins[5]) {
            self.quiet = 0;
        } else {
            self.quiet = self.quiet.saturating_add(1);
        }
        let strength = if self.quiet < 1000 { cv(5).clamp(0.0, 1.0) } else { 1.0 };
        let t = cv(11);
        let e = ElementsIn {
            contour: p[0],
            bow: p[1],
            blow: p[2],
            strike: p[3],
            blow_meta: p[4].clamp(0.0, 0.9995),
            strike_meta: p[5].clamp(0.0, 0.9995),
            bow_timbre: (p[6] + t).clamp(0.0, 0.9995),
            blow_timbre: (p[7] + t).clamp(0.0, 0.9995),
            strike_timbre: (p[8] + t).clamp(0.0, 0.995),
            geometry: (p[12] + cv(6)).clamp(0.0, 0.9995),
            brightness: (p[13] + cv(7)).clamp(0.0, 0.9995),
            damping: (p[14] + cv(8)).clamp(0.0, 0.9995),
            position: (p[15] + cv(9)).clamp(0.0, 0.9995),
            space: (p[16] * 2.0 + cv(10) * 2.0).clamp(0.0, 2.0),
            note: self.note + p[9].round() + 19.0 + p[10] * (2.0 / 3.3),
            modulation: self.modulation.clamp(-60.0, 60.0),
            strength,
            gate: gate as i32,
            model: c.model.min(2) as i32,
            easter_egg: (c.model == 3) as i32,
        };
        let (o, a) = outs.split_at_mut(1);
        unsafe { mi_elements_render(self.v, &e, ins[0].as_ptr(), ins[1].as_ptr(), o[0].as_mut_ptr(), a[0].as_mut_ptr(), BLOCK as i32) };
        let pk = o[0].iter().fold(0f32, |m, v| m.max(v.abs()));
        self.env = (self.env * 0.95).max(pk);
    }

    fn lights(&self) -> Vec<f32> {
        vec![if self.held > 0 { 1.0 } else { 0.0 }, self.env.min(1.0)]
    }
}

pub type Box = Mod<Elements>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_sounds() {
        for model in 0..Elements::MODELS.len() {
            let mut e: Engine<Elements> = Engine::new(48000.0);
            let p: Vec<f32> = Elements::KNOBS.iter().map(|k| k.def).collect();
            let n = 64;
            let ins = vec![0.0; 12 * n];
            let mut outs = vec![0.0; 2 * n];
            let mut pk = 0f32;
            for b in 0..750 {
                if b % 250 == 0 {
                    e.m.bang();
                }
                e.run(&ins, &mut outs, n, &Ctl { p: &p, model });
                assert!(outs.iter().all(|v| v.is_finite()));
                pk = outs.iter().fold(pk, |a, v| a.max(v.abs()));
            }
            assert!(pk > 0.01 && pk < 4.0, "model {} ({}): peak {pk}", model, Elements::MODELS[model]);
        }
    }
}
