//! [te.meter~]: the needle meters of the studio and the bench, a pair (left, right):
//!
//! - vu: the Volume Indicator of 1939 (Bell Labs, CBS and NBC; Weston and Triplett made
//!   them): a copper-oxide rectifier into a moving coil, damped so a tone reaches 99% in
//!   0.3 s and swings past by about 1.5%.  It reads the average, so peaks pass it by.
//! - ppm: the BBC's peak programme meter (1938): a peak detector that catches in about 10
//!   ms and lets go slowly (24 dB in 2.8 s), on a log scale marked 1 .. 7, 4 dB a mark
//!   (6 between 1 and 2); 4 is the alignment level.  White on black.
//! - vtvm: the vacuum-tube voltmeter (HP 400A, Ballantine): average-reading, calibrated in
//!   volts and dB, a slow sure needle with a mirror under it.
//!
//! Each needle is a mass on a spring with its damping (it overshoots, quivers on low notes,
//! knocks against the pins), and falls back to rest when DSP stops.
//!
//! knobs: ref (dBFS: the level a sine's peak has at 0 VU / mark 4 / 0 dB; -18 as the EBU).
//! Inlets: left, right.  Outlet 0: a list, left and right in dB from ref, 20 a second.

use std::time::Instant;
use te_common::*;

#[derive(Default, Clone)]
struct Chan {
    needle: Needle,
    /// the ppm's detector (volts, held)
    held: f32,
}

pub struct Meter {
    ch: [Chan; 2],
    since: usize,
    last_draw: Option<Instant>,
}

/// where 0 VU sits on the arc
const VU0: f32 = 0.708;
/// the VU's dynamics: 99% in 0.3 s with 1.5% overshoot
const VU_WN: f32 = 13.13;
const VU_Z: f32 = 0.80;
/// the ppm is calibrated on a steady 1 kHz tone (its detector droops between the peaks)
const PPM_CAL: f32 = 1.0375;
/// the detector's charging time: a 10 ms burst reads 4 dB low
const PPM_ATTACK: f32 = 0.0053;

fn sine_avg(p0: f32) -> f32 {
    // a sine's rectified average, per its peak
    std::f32::consts::FRAC_PI_2 / p0
}

/// a ppm reading in dB from alignment as a place on the arc (marks 1 .. 7)
fn ppm_t(d: f32) -> f32 {
    let mark = if d >= -8.0 { 4.0 + d / 4.0 } else { 2.0 + (d + 8.0) / 6.0 };
    if mark >= 1.0 {
        0.06 + (mark - 1.0) / 6.0 * 0.86
    } else {
        // below 1: crowded toward the pin
        0.06 * undb((mark - 1.0) * 6.0)
    }
}

fn ppm_db(t: f32) -> f32 {
    if t < 0.06 {
        return -14.0 + db(t.max(1e-6) / 0.06);
    }
    let mark = 1.0 + (t - 0.06) / 0.86 * 6.0;
    if mark >= 2.0 {
        (mark - 4.0) * 4.0
    } else {
        (mark - 2.0) * 6.0 - 8.0
    }
}

impl Meter {
    fn dyn_of(mode: usize) -> (f32, f32) {
        match mode {
            0 => (VU_WN, VU_Z),
            // the ppm's movement is fast; its detector does the timing
            1 => (2.0 * std::f32::consts::PI * 18.0, 0.75),
            _ => (2.0 * std::f32::consts::PI * 0.9, 0.72),
        }
    }
    /// what a needle at t reads, dB from ref
    fn reading(mode: usize, t: f32) -> f32 {
        match mode {
            0 => db(t.max(1e-6) / VU0),
            1 => ppm_db(t),
            _ => db(t.max(1e-6) * undb(2.0)),
        }
    }
}

impl Instrument for Meter {
    const NAME: &'static str = "te.meter~";
    const ABOUT: &'static str = "needle level meters, a pair: 1939 VU, BBC PPM, vacuum-tube voltmeter, with their ballistics";
    const PARAMS: &'static [Param] = &[Param::lin("ref", -40.0, 0.0, -18.0, "dB")];
    const MODES: &'static [&'static str] = &["vu", "ppm", "vtvm"];
    const SIG_IN: usize = 2;
    const OUTLETS: usize = 1;

    fn icon() -> Vec<u32> {
        let mut c = icon_canvas();
        c.rect(1, 5, 31, 27, 0xffffff, false);
        let f = Face { cx: 16.0, cy: 34.0, r: 24.0, span: 1.5 };
        f.arc(&mut c, 0.0, 1.0, 1.0, 0xffffff, 1.0);
        for k in 0..=6 {
            f.tick(&mut c, k as f32 / 6.0, 0.9, 1.0, 0xffffff);
        }
        f.needle(&mut c, 0.72, 0xffffff);
        c.px
    }

    fn new(_sr: f32) -> Self {
        Meter { ch: Default::default(), since: 0, last_draw: None }
    }

    fn clear(&mut self) {
        self.ch = Default::default();
    }

    fn process(&mut self, ins: &[f32], _outs: &mut [f32], n: usize, cx: &Ctx, e: &mut Emit) {
        let sr = cx.sr;
        let dt = 1.0 / sr;
        let p0 = undb(cx.p[0]);
        let (wn, z) = Meter::dyn_of(cx.mode);
        // the ppm: about 10 ms to catch (a 10 ms burst reads 4 dB low), 24 dB in 2.8 s back
        let ka = 1.0 - (-1.0 / (PPM_ATTACK * sr)).exp();
        let kr = (-1.0 / (1.013 * sr)).exp();
        for (c, x) in self.ch.iter_mut().zip(ins.chunks(n)) {
            for &v in &x[..n] {
                let a = v.abs();
                let drive = match cx.mode {
                    0 => a * sine_avg(p0) * VU0,
                    1 => {
                        c.held = if a > c.held { c.held + (a - c.held) * ka } else { c.held * kr };
                        ppm_t(db(c.held * PPM_CAL / p0))
                    }
                    _ => a * sine_avg(p0) / undb(2.0),
                };
                c.needle.run(drive, wn, z, dt, 0.0, 1.03);
            }
        }
        self.since += n;
        if self.since as f32 >= sr / 20.0 {
            self.since = 0;
            let r: Vec<f32> = self.ch.iter().map(|c| (Meter::reading(cx.mode, c.needle.x) * 10.0).round() / 10.0).collect();
            e.list(0, &r);
        }
    }

    fn moving(&self) -> bool {
        self.ch.iter().any(|c| c.needle.x > 1e-3 || c.needle.v.abs() > 1e-3)
    }

    fn draw(&mut self, c: &mut Canvas, r: Rect, cx: &Ctx, live: bool) {
        // with DSP off the needles fall back to rest
        let now = Instant::now();
        if !live {
            let el = self.last_draw.map_or(0.0, |t| (now - t).as_secs_f32()).min(0.2);
            let (wn, z) = Meter::dyn_of(cx.mode);
            let steps = (el / 0.0005) as usize;
            for ch in self.ch.iter_mut() {
                ch.held = 0.0;
                for _ in 0..steps {
                    ch.needle.run(0.0, wn, z, 0.0005, 0.0, 1.03);
                }
            }
        }
        self.last_draw = Some(now);
        c.fill(r, 0x222325);
        let sc = c.sc as i32;
        let gap = 4 * sc;
        let half = (r.w() - 3 * gap) / 2;
        for k in 0..2 {
            let fr = Rect { x0: r.x0 + gap + k * (half + gap), y0: r.y0 + gap, x1: r.x0 + gap + k * (half + gap) + half, y1: r.y1 - gap };
            self.face(c, fr, cx.mode, self.ch[k as usize].needle.x, if k == 0 { "L" } else { "R" });
        }
    }
}

impl Meter {
    fn face(&self, c: &mut Canvas, fr: Rect, mode: usize, t: f32, side: &str) {
        let sc = c.sc;
        let (bg, ink, red, needle) = match mode {
            0 => (0xe9d9a6, 0x1a1408, 0xb02010, 0x101010),
            1 => (0x0c0c0c, 0xf0f0f0, 0xf0f0f0, 0xf4f4f4),
            _ => (0xf2f0ea, 0x101010, 0x101010, 0x101010),
        };
        // the face, lit from below (vu) or flat
        for y in fr.y0..fr.y1 {
            let s = (y - fr.y0) as f32 / fr.h().max(1) as f32;
            let col = if mode == 0 { mix(mix(bg, 0x8a7040, 0.35), bg, s * 1.4) } else { bg };
            c.rect(fr.x0, y, fr.x1, y + 1, col, true);
        }
        c.rect(fr.x0, fr.y0, fr.x1, fr.y1, 0x050505, false);
        let old = c.clip;
        c.clip = Rect { x0: fr.x0.max(old.x0), y0: fr.y0.max(old.y0), x1: fr.x1.min(old.x1), y1: fr.y1.min(old.y1) };
        let f = Face::fit(fr.inset(2));
        match mode {
            0 => {
                // VU: -20 .. +3, red from 0; percent beneath
                let at = |vu: f32| VU0 * undb(vu);
                f.arc(c, 0.0, at(0.0), 1.0, ink, 1.0);
                f.arc(c, at(0.0), 1.0, 1.0, red, 2.5);
                for vu in [-20.0, -10.0, -7.0, -5.0, -3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0] {
                    let tt = at(vu);
                    let col = if vu > 0.0 { red } else { ink };
                    f.tick(c, tt, 1.0, 1.09, col);
                    if [-20.0, -10.0, -5.0, -3.0, 0.0, 3.0].contains(&vu) || (sc > 1 && vu != -7.0) {
                        let s = if vu > 0.0 { format!("+{vu}") } else { format!("{}", vu.abs()) };
                        f.label(c, tt, 1.2, &s, col);
                    }
                }
                for pc in [0.0, 20.0, 40.0, 60.0, 80.0, 100.0] {
                    let tt = pc / 100.0 * VU0;
                    f.tick(c, tt, 0.93, 1.0, ink);
                    if pc == 0.0 || pc == 50.0 || pc == 100.0 {
                        f.label(c, tt, 0.84, &format!("{pc}"), ink);
                    }
                }
                let (x, y) = f.pt(0.5, 0.62);
                c.text_c(x as i32, y as i32, sc * 2, "VU", ink);
            }
            1 => {
                f.arc(c, 0.06, 0.92, 1.0, ink, 1.0);
                for m in 1..=7 {
                    let tt = 0.06 + (m - 1) as f32 / 6.0 * 0.86;
                    f.tick(c, tt, 0.92, 1.08, ink);
                    f.label(c, tt, 1.2, &format!("{m}"), ink);
                }
                // half marks
                for m in 1..6 {
                    f.tick(c, 0.06 + (m as f32 + 0.5) / 6.0 * 0.86, 0.96, 1.04, ink);
                }
                let (x, y) = f.pt(0.5, 0.62);
                c.text_c(x as i32, y as i32, sc, "PPM", 0x9a9a9a);
            }
            _ => {
                // volts 0 .. 1 (linear), dB beneath; the mirror strip
                f.arc(c, 0.0, 1.0, 1.0, ink, 1.0);
                for k in 0..=50 {
                    let tt = k as f32 / 50.0;
                    let big = k % 10 == 0;
                    f.tick(c, tt, 1.0, if big { 1.09 } else if k % 5 == 0 { 1.06 } else { 1.035 }, ink);
                    if big {
                        f.label(c, tt, 1.19, &format!("{}", k / 10 * 2), ink);
                    }
                }
                f.arc(c, 0.0, 1.0, 0.9, 0xb8bcc4, 3.0);
                for d in [-20.0, -10.0, -6.0, -4.0, -2.0, 0.0, 2.0] {
                    let tt = undb(d - 2.0);
                    f.tick(c, tt, 0.82, 0.88, ink);
                    if d != -6.0 || sc > 1 {
                        f.label(c, tt, 0.74, &format!("{d}"), ink);
                    }
                }
                let (x, y) = f.pt(0.5, 0.58);
                c.text_c(x as i32, y as i32, sc, "DB", 0x606060);
            }
        }
        f.needle(c, t, needle);
        c.text(fr.x0 + 3, fr.y1 - 7 * sc as i32, sc, side, if mode == 1 { 0x9a9a9a } else { 0x5a4a30 });
        c.clip = old;
    }
}

pub type Box = Inst<Meter>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    /// a tone (peak a) for secs; the left needle's path
    fn run(mode: usize, a: f32, f: f32, secs: f32) -> Vec<f32> {
        let sr = 48000.0;
        let mut m = Meter::new(sr);
        let p = [-18.0];
        let cx = Ctx { p: &p, mode, sr };
        let mut e = Emit::default();
        let n = 48;
        let mut path = vec![];
        for b in 0..(secs * sr) as usize / n {
            let mut ins = vec![0.0; 2 * n];
            for i in 0..n {
                ins[i] = a * (std::f32::consts::TAU * f * (b * n + i) as f32 / sr).sin();
            }
            m.process(&ins, &mut [], n, &cx, &mut e);
            path.push(m.ch[0].needle.x);
        }
        path
    }

    #[test]
    fn vu_ballistics() {
        let a = undb(-18.0);
        let p = run(0, a, 1000.0, 1.5);
        let end = p[p.len() - 1];
        assert!((end / VU0 - 1.0).abs() < 0.01, "0 VU reads {}", db(end / VU0));
        // 99% at 0.3 s (+-10%), overshoot 1 .. 1.5%
        let t99 = p.iter().position(|v| *v >= 0.99 * end).unwrap() as f32 / 1000.0;
        let over = p.iter().cloned().fold(0.0, f32::max) / end - 1.0;
        assert!((0.27..0.33).contains(&t99), "{t99}");
        assert!((0.008..0.02).contains(&over), "{over}");
    }

    #[test]
    fn ppm_bursts() {
        let a = undb(-18.0);
        // steady tone: mark 4
        let p = run(1, a, 1000.0, 1.0);
        let d = ppm_db(p[p.len() - 1]);
        assert!(d.abs() < 0.1, "{d}");
        // a 10 ms burst: about 4 dB low
        let mut m = Meter::new(48000.0);
        let pp = [-18.0];
        let cx = Ctx { p: &pp, mode: 1, sr: 48000.0 };
        let mut e = Emit::default();
        let mut peak = 0.0f32;
        for b in 0..200 {
            let mut ins = vec![0.0; 96];
            for i in 0..48 {
                let k = b * 48 + i;
                ins[i] = if k < 480 { a * (std::f32::consts::TAU * 1000.0 * k as f32 / 48000.0).sin() } else { 0.0 };
            }
            m.process(&ins, &mut [], 48, &cx, &mut e);
            peak = peak.max(m.ch[0].needle.x);
        }
        let d = ppm_db(peak);
        assert!((-4.3..-3.7).contains(&d), "{d}");
    }
}
