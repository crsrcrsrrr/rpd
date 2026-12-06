//! [mi.tides2~]: Mutable Instruments Tides (2018), running its own DSP code (the poly slope
//! generator and the ramp extractor) through the engine of the tides2~ Pd external, at the
//! hardware's 62.5 kHz: four related slopes / LFOs / oscillators.
//!
//! models (the output mode button): gates, amps (amplitudes), phases (slopes / phases),
//! freqs (frequencies).  knobs: freq (±4 octaves around the range's centre), shape, slope,
//! smooth, shift, and their attenuverters fmamt (with fm unpatched: ±1 semitone fine
//! tune), shpamt, slpamt, smtamt, shfamt; ramp (0 AD, 1 looping, 2 AR), range (0: 1/8 Hz,
//! 1: 2 Hz, 2: C3 -- audio).
//!
//! jacks in: trig (a gate, above 0.2 = 1 V), clock (Tides locks to it; freq picks the
//! ratio), v/oct (1 = an octave), fm (96 semitones per 5 V at fmamt 1), shape, slope,
//! smooth, shift (1 = 5 V = the whole knob, through its attenuverter).  outs 1 .. 4
//! (1 = 5 V: unipolar 0 .. 1.6, bipolar ±1).  A rising edge on trig or clock, or anything
//! on fm, counts as plugging that jack in; `unpatch trig|clock|fm` pulls it out.
//! `bang`: a 5 ms trigger.  `clear`: start the slopes over.

use mi_common::*;
use std::ffi::c_void;

extern "C" {
    fn mi_tides2_new() -> *mut c_void;
    fn mi_tides2_free(p: *mut c_void);
    fn mi_tides2_set(p: *mut c_void, knobs: *const f32, mode: i32, range: i32, output: i32);
    fn mi_tides2_trigger(p: *mut c_void);
    fn mi_tides2_reset(p: *mut c_void);
    fn mi_tides2_unpatch(p: *mut c_void, jack: i32);
    fn mi_tides2_render(p: *mut c_void, ins: *const *const f32, outs: *mut *mut f32, n: i32);
}

pub struct Tides2 {
    v: *mut c_void,
    lev: [f32; 4],
}

unsafe impl Send for Tides2 {}

impl Drop for Tides2 {
    fn drop(&mut self) {
        unsafe { mi_tides2_free(self.v) }
    }
}

const BLOCK: usize = 8;

impl Module for Tides2 {
    const NAME: &'static str = "mi.tides2~";
    const ABOUT: &'static str = "Mutable Instruments Tides (2018): four related slopes, LFOs or oscillators (its own code)";
    const KNOBS: &'static [Param] = &[
        Param::lin("freq", 0.0, 1.0, 0.5, ""),
        Param::lin("shape", 0.0, 1.0, 0.5, ""),
        Param::lin("slope", 0.0, 1.0, 0.5, ""),
        Param::lin("smooth", 0.0, 1.0, 0.5, ""),
        Param::lin("shift", 0.0, 1.0, 0.5, ""),
        Param::lin("fmamt", -1.0, 1.0, 0.0, ""),
        Param::lin("shpamt", -1.0, 1.0, 0.0, ""),
        Param::lin("slpamt", -1.0, 1.0, 0.0, ""),
        Param::lin("smtamt", -1.0, 1.0, 0.0, ""),
        Param::lin("shfamt", -1.0, 1.0, 0.0, ""),
        Param::steps("ramp", &[0.0, 1.0, 2.0], 1.0, ""),
        Param::steps("range", &[0.0, 1.0, 2.0], 2.0, ""),
    ];
    const MODELS: &'static [&'static str] = &["gates", "amps", "phases", "freqs"];
    const INS: &'static [&'static str] = &["trig", "clock", "v/oct", "fm", "shape", "slope", "smooth", "shift"];
    const OUTS: &'static [&'static str] = &["1", "2", "3", "4"];
    const RATE: f32 = 62500.0;
    const BLOCK: usize = BLOCK;
    const COLOR: u32 = 0x58c8c0;
    const W: u32 = 320;
    const H: u32 = 170;

    fn new() -> Self {
        let v = unsafe { mi_tides2_new() };
        assert!(!v.is_null(), "mi.tides2~: no memory");
        Tides2 { v, lev: [0.0; 4] }
    }

    fn bang(&mut self) {
        unsafe { mi_tides2_trigger(self.v) }
    }

    fn clear(&mut self) {
        unsafe { mi_tides2_reset(self.v) }
    }

    fn msg(&mut self, sel: &str, a: &[Atom], _p: &mut [f32]) -> bool {
        if sel == "unpatch" {
            let j = match a.first() {
                Some(Atom::S(s)) if s == "trig" => 0,
                Some(Atom::S(s)) if s == "clock" => 1,
                Some(Atom::S(s)) if s == "fm" => 2,
                _ => return false,
            };
            unsafe { mi_tides2_unpatch(self.v, j) };
            return true;
        }
        false
    }

    fn render(&mut self, ins: &[&[f32]], outs: &mut [&mut [f32]], c: &Ctl) {
        let p = c.p;
        unsafe { mi_tides2_set(self.v, p.as_ptr(), p[10] as i32, p[11] as i32, c.model as i32) };
        let ip: Vec<*const f32> = ins.iter().map(|x| x.as_ptr()).collect();
        let mut op: Vec<*mut f32> = outs.iter_mut().map(|x| x.as_mut_ptr()).collect();
        unsafe { mi_tides2_render(self.v, ip.as_ptr(), op.as_mut_ptr(), BLOCK as i32) };
        for (j, o) in outs.iter().enumerate() {
            let v = o[BLOCK - 1].abs();
            self.lev[j] = self.lev[j] * 0.99 + v * 0.01;
        }
    }

    fn lights(&self) -> Vec<f32> {
        self.lev.iter().map(|v| (v * 1.5).min(1.0)).collect()
    }
}

pub type Box = Mod<Tides2>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oscillates_at_c3() {
        // range 2 (C3), freq at the middle: the outputs run near 130.8 Hz in every mode
        // (amps: shift sends the wave to the outputs -- at its centre detent to none)
        for model in 0..4 {
            let mut e: Engine<Tides2> = Engine::new(48000.0);
            let mut p: Vec<f32> = Tides2::KNOBS.iter().map(|k| k.def).collect();
            if model == 1 {
                p[4] = 0.9;
            }
            let n = 64;
            let ins = vec![0.0; 8 * n];
            let mut outs = vec![0.0; 4 * n];
            let mut y = vec![vec![]; 4];
            for _ in 0..1500 {
                e.run(&ins, &mut outs, n, &Ctl { p: &p, model });
                assert!(outs.iter().all(|v| v.is_finite()));
                for j in 0..4 {
                    y[j].extend_from_slice(&outs[j * n..j * n + n]);
                }
            }
            // the output that swings most
            let span = |v: &Vec<f32>| v[v.len() / 2..].iter().fold(f32::MIN, |a, x| a.max(*x)) - v[v.len() / 2..].iter().fold(f32::MAX, |a, x| a.min(*x));
            let j = (0..4).max_by(|a, b| span(&y[*a]).total_cmp(&span(&y[*b]))).unwrap();
            assert!(span(&y[j]) > 0.5, "model {}: silent", Tides2::MODELS[model]);
            let h = &y[j][y[j].len() / 2..];
            let mean = h.iter().sum::<f32>() / h.len() as f32;
            let mut c = vec![];
            for i in 1..h.len() {
                if h[i - 1] <= mean && h[i] > mean {
                    c.push(i as f32);
                }
            }
            let f = (c.len() - 1) as f32 / (c[c.len() - 1] - c[0]) * 48000.0;
            assert!((f / 130.81 - 1.0).abs() < 0.02, "model {} out {}: {f}", Tides2::MODELS[model], j + 1);
        }
    }
}
