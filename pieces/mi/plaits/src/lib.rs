//! [mi.plaits~]: Mutable Instruments Plaits (2018, firmware 1.2), running its own DSP code:
//! 24 synthesis models in three banks, the low pass gate and its envelope, the internal
//! decay envelope that modulates timbre / FM / morph when the trigger is patched.
//!
//! knobs: note (the frequency knob, MIDI note), harmonics, timbre, morph, the three
//! attenuverters (fm, timbre, morph CV amounts), decay and colour (the LPG's hidden
//! settings).  The model selector: 24 models (see the help).
//!
//! jacks in: trig (above 0.5: strike; patched, the LPG and envelope follow it), level (opens
//! the LPG, 1 = fully), v/oct (1 = an octave), fm (1 = 5 V, through the fm attenuverter),
//! harmonics, timbre, morph (1 = 5 V), model (CV, 1 = 5 V).  out, aux.
//! `bang`: strike (and from then on the LPG closes after each strike, as if trig were
//! patched -- `clear` sets it free again).

use mi_common::*;

#[repr(C)]
#[derive(Default)]
struct PlaitsIn {
    note: f32,
    harmonics: f32,
    timbre: f32,
    morph: f32,
    fm_amount: f32,
    timbre_amount: f32,
    morph_amount: f32,
    decay: f32,
    lpg_colour: f32,
    engine: i32,
    m_engine: f32,
    m_note: f32,
    m_frequency: f32,
    m_harmonics: f32,
    m_timbre: f32,
    m_morph: f32,
    m_trigger: f32,
    m_level: f32,
    frequency_patched: i32,
    timbre_patched: i32,
    morph_patched: i32,
    trigger_patched: i32,
    level_patched: i32,
}

extern "C" {
    fn mi_plaits_new() -> *mut std::ffi::c_void;
    fn mi_plaits_free(p: *mut std::ffi::c_void);
    fn mi_plaits_render(p: *mut std::ffi::c_void, i: *const PlaitsIn, out: *mut f32, aux: *mut f32, n: i32) -> i32;
}

pub struct Plaits {
    v: *mut std::ffi::c_void,
    /// samples left of a bang's trigger pulse; whether a bang has struck it
    strike: usize,
    struck: bool,
    /// how long since each jack was last nonzero (blocks): "patched"
    quiet: [u32; 8],
    active: i32,
    env: f32,
}

// the voice is only ever used from the box's own thread at a time
unsafe impl Send for Plaits {}

impl Drop for Plaits {
    fn drop(&mut self) {
        unsafe { mi_plaits_free(self.v) }
    }
}

const BLOCK: usize = 12;

impl Module for Plaits {
    const NAME: &'static str = "mi.plaits~";
    const ABOUT: &'static str = "Mutable Instruments Plaits: macro oscillator, 24 models (its own code)";
    const KNOBS: &'static [Param] = &[
        Param::lin("note", 0.0, 120.0, 48.0, ""),
        Param::lin("harmonics", 0.0, 1.0, 0.5, ""),
        Param::lin("timbre", 0.0, 1.0, 0.5, ""),
        Param::lin("morph", 0.0, 1.0, 0.5, ""),
        Param::lin("fm", -1.0, 1.0, 0.0, ""),
        Param::lin("tmod", -1.0, 1.0, 0.0, ""),
        Param::lin("mmod", -1.0, 1.0, 0.0, ""),
        Param::lin("decay", 0.0, 1.0, 0.5, ""),
        Param::lin("colour", 0.0, 1.0, 0.5, ""),
    ];
    const MODELS: &'static [&'static str] = &[
        "vcf", "phase", "fm6a", "fm6b", "fm6c", "terrain", "machine", "chip", //
        "va", "shaper", "fm", "grain", "additive", "table", "chords", "speech", //
        "swarm", "noise", "particle", "string", "modal", "kick", "snare", "hihat",
    ];
    const INS: &'static [&'static str] = &["trig", "level", "v/oct", "fm", "harm", "timbre", "morph", "model"];
    const OUTS: &'static [&'static str] = &["out", "aux"];
    const RATE: f32 = 48000.0;
    const BLOCK: usize = BLOCK;
    const COLOR: u32 = 0x8fd06a;
    const W: u32 = 280;
    const H: u32 = 160;

    fn new() -> Self {
        let v = unsafe { mi_plaits_new() };
        assert!(!v.is_null(), "mi.plaits~: no memory");
        Plaits { v, strike: 0, struck: false, quiet: [u32::MAX; 8], active: 0, env: 0.0 }
    }

    fn bang(&mut self) {
        // a 2 ms pulse on the trigger
        self.strike = 96;
        self.struck = true;
    }

    fn render(&mut self, ins: &[&[f32]], outs: &mut [&mut [f32]], c: &Ctl) {
        // a jack is patched while anything came in on it in the last half second
        for (j, q) in self.quiet.iter_mut().enumerate() {
            if patched(ins[j]) {
                *q = 0;
            } else {
                *q = q.saturating_add(1);
            }
        }
        let on = |j: usize| self.quiet[j] < 2000;
        let p = c.p;
        let mut trig = ins[0].iter().cloned().fold(0f32, f32::max);
        if self.strike > 0 {
            trig = 1.0;
            self.strike = self.strike.saturating_sub(BLOCK);
        }
        let i = PlaitsIn {
            note: p[0],
            harmonics: p[1],
            timbre: p[2],
            morph: p[3],
            fm_amount: p[4],
            timbre_amount: p[5],
            morph_amount: p[6],
            decay: p[7],
            lpg_colour: p[8],
            engine: c.model as i32,
            m_engine: mean(ins[7]) * 1.03,
            m_note: mean(ins[2]) * 12.0,
            m_frequency: mean(ins[3]) * 60.0,
            m_harmonics: mean(ins[4]),
            m_timbre: mean(ins[5]) * 1.6,
            m_morph: mean(ins[6]) * 1.6,
            m_trigger: trig,
            m_level: mean(ins[1]),
            frequency_patched: on(3) as i32,
            timbre_patched: on(5) as i32,
            morph_patched: on(6) as i32,
            trigger_patched: (on(0) || self.struck) as i32,
            level_patched: on(1) as i32,
        };
        let (o, a) = outs.split_at_mut(1);
        self.active = unsafe { mi_plaits_render(self.v, &i, o[0].as_mut_ptr(), a[0].as_mut_ptr(), BLOCK as i32) };
        let pk = o[0].iter().fold(0f32, |m, v| m.max(v.abs()));
        self.env = (self.env * 0.97).max(pk);
    }

    fn clear(&mut self) {
        *self = Self::new();
    }

    fn lights(&self) -> Vec<f32> {
        // the bank's eight LEDs: the model playing lit, as bright as the sound
        let k = (self.active.max(0) as usize) % 8;
        (0..8).map(|j| if j == k { 0.35 + 0.65 * self.env.min(1.0) } else { 0.0 }).collect()
    }

    fn icon() -> Vec<u32> {
        default_icon("plaits")
    }
}

pub type Box = Mod<Plaits>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    fn run(model: usize, note: f32, secs: f32, bang_at: Option<usize>) -> Vec<f32> {
        let mut e: Engine<Plaits> = Engine::new(44100.0);
        let mut p: Vec<f32> = Plaits::KNOBS.iter().map(|k| k.def).collect();
        p[0] = note;
        let n = 64;
        let ins = vec![0.0; 8 * n];
        let mut outs = vec![0.0; 2 * n];
        let mut y = vec![];
        for b in 0..(secs * 44100.0) as usize / n {
            if Some(b) == bang_at {
                e.m.bang();
            }
            e.run(&ins, &mut outs, n, &Ctl { p: &p, model });
            y.extend_from_slice(&outs[..n]);
        }
        y
    }

    fn pitch(y: &[f32]) -> f32 {
        let h = &y[y.len() / 2..];
        let mut c = vec![];
        for i in 1..h.len() {
            if h[i - 1] <= 0.0 && h[i] > 0.0 {
                c.push(i as f32 - h[i] / (h[i] - h[i - 1]));
            }
        }
        (c.len() - 1) as f32 / (c[c.len() - 1] - c[0]) * 44100.0
    }

    #[test]
    fn every_model_sounds() {
        for m in 0..24 {
            // the drums and the plucked ones need striking
            let y = run(m, 48.0, 0.5, Some(10));
            let pk = y.iter().fold(0f32, |a, v| a.max(v.abs()));
            assert!(pk > 0.01 && pk <= 1.5 && y.iter().all(|v| v.is_finite()), "model {} ({}): peak {pk}", m, Plaits::MODELS[m]);
        }
    }

    #[test]
    fn in_tune() {
        // the VA model at A4 (note 69): 440 Hz, through the 48k -> 44.1k resampling
        let f = pitch(&run(8, 69.0, 1.0, None));
        assert!((f / 440.0 - 1.0).abs() < 0.003, "{f}");
    }
}
