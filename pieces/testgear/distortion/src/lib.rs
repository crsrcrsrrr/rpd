//! [te.distortion~]: the distortion analyzer (HP 330B of 1946, the 331A and 333A/334A of
//! the 60s; General Radio's 1932).  A tuned notch takes the fundamental out, and a meter
//! reads what is left -- harmonics, hum and hiss together (THD+N) -- against the whole
//! signal, in percent and dB.  You set the level, then turn the frequency dial and its
//! vernier for the deepest dip of the needle; the 334A's auto-null holds it there.
//!
//! - level: the meter reads the input (rms of a sine, dBFS; full scale a sine of peak 1)
//! - manual: the notch where the dials put it (`freq`, and `fine` in percent)
//! - auto: the notch follows the input's fundamental (starting from the dial)
//!
//! What the real ones did, kept here:
//! - the notch is a Wien bridge sharpened by feedback (Q 1), so it takes a little of the
//!   harmonics too: the 2nd reads 1.6 dB low, the 3rd 0.6 dB
//! - the meter is average-responding, calibrated in the rms of a sine: a residual that
//!   isn't one reads a little off
//! - its own floor: a hiss about 0.005% (-86 dB) under the set level
//! - `filter` 400: the 334A's high pass, to keep mains hum out of the reading
//!
//! knobs: freq, fine (%), range (the meter's full scale, %), filter (Hz: 0 off).
//! Outlet 0: the monitor (what the meter reads: the residual, or the input in level mode).
//! Outlet 1: a list, 10 a second: percent and dB (dist), or rms and dBFS (level).

use std::f32::consts::{PI, TAU};
use std::time::Instant;
use te_common::*;

const LO: f32 = 20.0;
const HI: f32 = 20000.0;
/// the notch's Q (the bridge's own 1/3, sharpened by the feedback)
const Q: f32 = 1.0;
/// the analyzer's own floor under the set level
const FLOOR: f32 = 5e-5;
/// a sine's rms per its rectified average
const FORM: f32 = PI / (2.0 * std::f32::consts::SQRT_2);
const RANGES: &[f32] = &[0.1, 0.3, 1.0, 3.0, 10.0, 30.0, 100.0];

#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
    /// RBJ's notch / band pass / high pass at f, q
    fn set(&mut self, kind: u8, f: f32, q: f32, sr: f32) {
        let w = TAU * f.clamp(1.0, 0.45 * sr) / sr;
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        let a0 = 1.0 + al;
        let b = match kind {
            0 => [1.0, -2.0 * c, 1.0],
            1 => [al, 0.0, -al],
            _ => [(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0],
        };
        self.b = [b[0] / a0, b[1] / a0, b[2] / a0];
        self.a = [-2.0 * c / a0, (1.0 - al) / a0];
    }
}

pub struct Distortion {
    notch: Biquad,
    hp: Biquad,
    bp: Biquad,
    /// where the notch is (auto: following), Hz
    f0: f32,
    /// the averages (rectified) of the whole and of what's left
    tot: f32,
    res: f32,
    /// auto: the band-passed input's last value, crossings counted and timed
    prev: f32,
    t: f64,
    last_x: Option<f64>,
    first_x: Option<f64>,
    periods: u32,
    locked: bool,
    rng: Rng,
    needle: Needle,
    /// what the needle is driven to (0..1 of full scale) and the reading it stands for
    drive: f32,
    reading: f32,
    since: usize,
    last_draw: Option<Instant>,
    drag: Option<(f32, f32)>,
}

impl Distortion {
    fn dial(p: &[f32]) -> f32 {
        (p[0] * (1.0 + p[1] / 100.0)).clamp(LO, HI)
    }
    /// what the needle at t reads in this mode: (the number, its unit)
    fn read_at(mode: usize, p: &[f32], t: f32) -> f32 {
        if mode == 0 {
            db(t.max(1e-6) / std::f32::consts::SQRT_2)
        } else {
            t * p[2]
        }
    }
}

const WN: f32 = 2.0 * PI * 1.2;
const ZETA: f32 = 0.7;

impl Instrument for Distortion {
    const NAME: &'static str = "te.distortion~";
    const ABOUT: &'static str = "distortion analyzer (HP 330/334A style): notch out the fundamental, read the THD+N on a needle";
    const PARAMS: &'static [Param] = &[
        Param::log("freq", LO, HI, 1000.0, ""),
        Param::lin("fine", -2.0, 2.0, 0.0, "%"),
        Param::steps("range", RANGES, 100.0, "%"),
        Param::steps("filter", &[0.0, 400.0], 0.0, "Hz"),
    ];
    const MODES: &'static [&'static str] = &["level", "manual", "auto"];
    const SIG_IN: usize = 1;
    const SIG_OUT: usize = 1;
    const OUTLETS: usize = 1;
    const FLOAT: Option<usize> = Some(0);

    fn icon() -> Vec<u32> {
        let mut c = icon_canvas();
        // a notch: flat, a deep V, flat
        let pts = [(1.0, 9.0), (11.0, 9.0), (14.0, 12.0), (16.0, 28.0), (18.0, 12.0), (21.0, 9.0), (31.0, 9.0)];
        for w in pts.windows(2) {
            c.line(w[0].0, w[0].1, w[1].0, w[1].1, 0xffffff, 1.0);
        }
        // the harmonics left standing
        for (x, h) in [(23.0, 6.0), (26.0, 4.0), (29.0, 2.5)] {
            c.line(x, 22.0, x, 22.0 - h, 0xffffff, 1.0);
        }
        c.line(1.0, 22.0, 31.0, 22.0, 0x808080, 1.0);
        c.px
    }

    fn new(_sr: f32) -> Self {
        Distortion {
            notch: Biquad::default(),
            hp: Biquad::default(),
            bp: Biquad::default(),
            f0: 1000.0,
            tot: 0.0,
            res: 0.0,
            prev: 0.0,
            t: 0.0,
            last_x: None,
            first_x: None,
            periods: 0,
            locked: false,
            rng: Rng::seeded(),
            needle: Needle::default(),
            drive: 0.0,
            reading: 0.0,
            since: 0,
            last_draw: None,
            drag: None,
        }
    }

    fn clear(&mut self) {
        self.notch.z = [0.0; 2];
        self.hp.z = [0.0; 2];
        self.bp.z = [0.0; 2];
        self.tot = 0.0;
        self.res = 0.0;
        self.first_x = None;
        self.last_x = None;
        self.periods = 0;
        self.locked = false;
        self.needle = Needle::default();
    }

    /// bang: auto starts its search again from the dial
    fn bang(&mut self, _k: &mut Knobs, _e: &mut Emit) {
        self.f0 = 0.0;
        self.locked = false;
    }

    fn process(&mut self, ins: &[f32], outs: &mut [f32], n: usize, cx: &Ctx, e: &mut Emit) {
        let sr = cx.sr;
        let p = cx.p;
        let dial = Distortion::dial(p);
        if cx.mode != 2 || self.f0 <= 0.0 {
            self.f0 = dial;
        }
        self.notch.set(0, self.f0, Q, sr);
        self.bp.set(1, self.f0, 2.0, sr);
        let filt = p[3] > 0.0;
        if filt {
            self.hp.set(2, p[3], std::f32::consts::FRAC_1_SQRT_2, sr);
        }
        // the meter's averaging (the rectifier's capacitor): 0.15 s
        let k = 1.0 - (-1.0 / (0.15 * sr)).exp();
        let dt = 1.0 / sr as f64;
        for i in 0..n {
            let x = ins[i];
            // what's left: the notch, the high pass, the analyzer's own hiss
            let mut r = self.notch.run(x);
            if filt {
                r = self.hp.run(r);
            }
            r += FLOOR * 1.7 * self.tot * FORM * self.rng.next();
            self.tot += (x.abs() - self.tot) * k;
            self.res += (r.abs() - self.res) * k;
            outs[i] = if cx.mode == 0 { x } else { r };
            // auto: time the fundamental's upward crossings (band-passed around the notch)
            if cx.mode == 2 {
                let b = self.bp.run(x);
                if self.prev <= 0.0 && b > 0.0 {
                    let at = self.t + dt * (-self.prev / (b - self.prev)) as f64 - dt;
                    if self.first_x.is_none() {
                        self.first_x = Some(at);
                        self.periods = 0;
                    } else {
                        self.periods += 1;
                    }
                    self.last_x = Some(at);
                }
                self.prev = b;
            }
            self.t += dt;
        }
        if cx.mode == 2 {
            // at least 50 ms of whole periods: a measured frequency; the notch moves to it
            if let (Some(a), Some(b)) = (self.first_x, self.last_x) {
                if self.periods >= 2 && b - a >= 0.05 {
                    let f = self.periods as f64 / (b - a);
                    let f = (f as f32).clamp(LO, HI);
                    let off = (f / self.f0).ln().abs();
                    // far away: glide there (the bridge's motor); near: step
                    self.f0 = if off > 0.05 { self.f0 * (f / self.f0).powf(0.3) } else { f };
                    self.locked = off < 0.0005;
                    self.first_x = Some(b);
                    self.periods = 0;
                }
            }
            if self.tot < 1e-5 {
                self.locked = false;
            }
        } else {
            self.first_x = None;
            self.locked = false;
        }
        // the needle
        self.drive = if cx.mode == 0 {
            // full scale: a sine of peak 1
            self.tot * FORM * std::f32::consts::SQRT_2
        } else if self.tot > 1e-6 {
            self.res / self.tot * 100.0 / p[2]
        } else {
            0.0
        };
        let ndt = 1.0 / sr;
        for _ in 0..n {
            self.needle.run(self.drive, WN, ZETA, ndt, 0.0, 1.04);
        }
        self.reading = Distortion::read_at(cx.mode, p, self.drive);
        self.since += n;
        if self.since as f32 >= sr / 10.0 {
            self.since = 0;
            let r = self.reading;
            if cx.mode == 0 {
                let rms = self.tot * FORM;
                e.list(1, &[rms, (db(rms.max(1e-9)) * 10.0).round() / 10.0]);
            } else {
                e.list(1, &[r, (db((r / 100.0).max(1e-9)) * 10.0).round() / 10.0]);
            }
        }
    }

    fn moving(&self) -> bool {
        self.needle.x > 1e-3 || self.needle.v.abs() > 1e-3
    }

    fn draw(&mut self, c: &mut Canvas, r: Rect, cx: &Ctx, live: bool) {
        let now = Instant::now();
        if !live {
            // DSP off: the needle falls back
            let el = self.last_draw.map_or(0.0, |t| (now - t).as_secs_f32()).min(0.2);
            for _ in 0..(el / 0.0005) as usize {
                self.needle.run(0.0, WN, ZETA, 0.0005, 0.0, 1.04);
            }
            self.tot = 0.0;
            self.res = 0.0;
        }
        self.last_draw = Some(now);
        let sc = c.sc;
        let s = sc as i32;
        c.fill(r, 0x26272a);
        // the meter: left 3/5
        let gap = 4 * s;
        let fr = Rect { x0: r.x0 + gap, y0: r.y0 + gap, x1: r.x0 + r.w() * 3 / 5, y1: r.y1 - gap };
        let (bg, ink, red) = (0xf2f0ea, 0x101010, 0xb02010);
        c.fill(fr, bg);
        c.rect(fr.x0, fr.y0, fr.x1, fr.y1, 0x050505, false);
        let old = c.clip;
        c.clip = Rect { x0: fr.x0.max(old.x0), y0: fr.y0.max(old.y0), x1: fr.x1.min(old.x1), y1: fr.y1.min(old.y1) };
        let f = Face::fit(fr.inset(2));
        let three = cx.mode != 0 && [0.3, 3.0, 30.0].iter().any(|v| (cx.p[2] - v).abs() < 1e-3);
        // the 0..1 scale above, the 0..3 scale inside it (sqrt(10) apart), dB beneath
        f.arc(c, 0.0, 1.0, 1.0, ink, 1.0);
        for k in 0..=50 {
            let t = k as f32 / 50.0;
            f.tick(c, t, 1.0, if k % 10 == 0 { 1.09 } else if k % 5 == 0 { 1.06 } else { 1.035 }, ink);
            if k % 10 == 0 && !three {
                f.label(c, t, 1.19, &format!(".{}", k / 10 * 2).replace(".10", "1").replace(".0", "0"), ink);
            }
        }
        for k in 0..=30 {
            let t = k as f32 / 30.0;
            f.tick(c, t, 0.94, if k % 5 == 0 { 0.89 } else { 0.92 }, ink);
            if k % 10 == 0 && three {
                f.label(c, t, 1.19, &format!("{}", k / 10), ink);
            }
        }
        // dB: 0 at full scale (each range 10 dB under the one above)
        for d in [-20.0f32, -10.0, -6.0, -3.0, 0.0] {
            let t = undb(d);
            let col = if d == 0.0 { red } else { ink };
            f.tick(c, t, 0.78, 0.84, col);
            if d != -3.0 || sc > 1 {
                f.label(c, t, 0.7, &format!("{d}"), col);
            }
        }
        let (x, y) = f.pt(0.5, 0.52);
        c.text_c(x as i32, y as i32, sc, if cx.mode == 0 { "DBFS" } else { "%  DIST" }, 0x606060);
        f.needle(c, self.needle.x, ink);
        c.clip = old;
        // the right: the reading, the notch, the range, the lamps
        let x = fr.x1 + 6 * s;
        let mut y = r.y0 + 6 * s;
        let live_r = live && self.tot > 1e-6;
        let (big, unit) = if cx.mode == 0 {
            (if live_r { format!("{:.1}", self.reading) } else { "--".into() }, "dBFS")
        } else {
            let v = self.reading;
            (if live_r { if v < 1.0 { format!("{:.3}", v) } else { format!("{:.2}", v) } } else { "--".into() }, "%")
        };
        c.text(x, y, sc, if cx.mode == 0 { "level" } else { "thd+n" }, 0x8a8a8a);
        y += 8 * s;
        c.text_glow(x, y, sc * 2, &big, 0xf0e0b0, 0x806020, 0.12);
        y += 12 * s;
        if cx.mode != 0 {
            let d = if live_r { format!("{:.1} dB", db((self.reading / 100.0).max(1e-9))) } else { "dB".into() };
            c.text(x, y, sc, &d, 0x8a8a8a);
        } else {
            c.text(x, y, sc, unit, 0x8a8a8a);
        }
        y += 10 * s;
        let f0 = if cx.mode == 2 && live { self.f0 } else { Distortion::dial(cx.p) };
        c.text(x, y, sc, &format!("null {}", hz(f0)), 0xc8c8c8);
        y += 8 * s;
        if cx.mode != 0 {
            c.text(x, y, sc, &format!("range {}%", fmt(cx.p[2])), 0x8a8a8a);
        }
        y += 8 * s;
        if cx.p[3] > 0.0 {
            c.text(x, y, sc, "400 hp", 0x8a8a8a);
        }
        y += 9 * s;
        let lamp = |c: &mut Canvas, x: i32, y: i32, on: bool, t: &str, col: u32| {
            c.disc(x as f32 + 3.0, y as f32 + 2.5, 3.0 * sc as f32, if on { col } else { 0x302820 });
            c.text(x + 9 * s, y, sc, t, 0x8a8a8a);
        };
        lamp(c, x, y, live && self.locked, "nulled", 0x60ff60);
        y += 9 * s;
        lamp(c, x, y, live && cx.mode != 0 && self.drive > 1.0, "over", 0xff6020);
    }

    fn point(&mut self, p: &Pt, k: &mut Knobs) -> bool {
        match p.kind {
            rpd_piece::EventKind::Down => {
                self.drag = Some((p.v, k.get(0)));
                true
            }
            rpd_piece::EventKind::Move => {
                if let Some((v0, f0)) = self.drag {
                    // the height of the face: an octave (Shift: a twentieth of it)
                    let s = if p.mods & 1 != 0 { 0.05 } else { 1.0 };
                    k.set(0, f0 * ((v0 - p.v) * s).exp2());
                }
                true
            }
            rpd_piece::EventKind::Up => {
                self.drag = None;
                true
            }
            _ => false,
        }
    }
}

pub type Box = Inst<Distortion>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    /// `secs` of a 1 kHz-ish sine (peak a) plus harmonics (k, relative amplitude); the reading
    fn run(mode: usize, p: [f32; 4], f: f32, a: f32, harm: &[(f32, f32)], secs: f32) -> (f32, Distortion) {
        let sr = 48000.0;
        let mut d = Distortion::new(sr);
        let cx = Ctx { p: &p, mode, sr };
        let mut e = Emit::default();
        let n = 64;
        let mut out = vec![0.0; n];
        for b in 0..(secs * sr) as usize / n {
            let mut ins = vec![0.0; n];
            for (i, v) in ins.iter_mut().enumerate() {
                let t = (b * n + i) as f64 / sr as f64;
                let w = std::f64::consts::TAU * f as f64 * t;
                *v = a * w.sin() as f32;
                for &(k, r) in harm {
                    *v += a * r * (w * k as f64).sin() as f32;
                }
            }
            d.process(&ins, &mut out, n, &cx, &mut e);
        }
        (d.reading, d)
    }

    #[test]
    fn reads_distortion() {
        // the level: a sine of peak 0.5 is -6 dBFS (rms -9, full scale a sine of peak 1)
        let (r, _) = run(0, [1000.0, 0.0, 100.0, 0.0], 1000.0, 0.5, &[], 1.0);
        assert!((r - -9.03).abs() < 0.1, "{r}");
        // a clean sine, nulled by hand: the floor
        let (r, _) = run(1, [1000.0, 0.0, 1.0, 0.0], 1000.0, 0.5, &[], 1.5);
        assert!(r < 0.01, "{r}");
        // 1% of 3rd: reads 0.6 dB low (the notch's skirt)
        let (r, _) = run(1, [1000.0, 0.0, 1.0, 0.0], 1000.0, 0.5, &[(3.0, 0.01)], 1.5);
        assert!((r - 0.936).abs() < 0.02, "{r}");
        // 1% of 2nd: 1.6 dB low
        let (r, _) = run(1, [1000.0, 0.0, 1.0, 0.0], 1000.0, 0.5, &[(2.0, 0.01)], 1.5);
        assert!((r - 0.832).abs() < 0.02, "{r}");
        // the dial 1% off: the fundamental comes through, about 2%
        let (r, _) = run(1, [1000.0, 1.0, 3.0, 0.0], 1000.0, 0.5, &[], 1.5);
        assert!((1.8..2.2).contains(&r), "{r}");
    }

    #[test]
    fn auto_nulls() {
        // the dial at 900, the signal at 1234.5 Hz with 0.1% of 3rd: auto finds it
        let (r, d) = run(2, [900.0, 0.0, 0.3, 0.0], 1234.5, 0.5, &[(3.0, 0.001)], 3.0);
        assert!((d.f0 / 1234.5 - 1.0).abs() < 1e-4, "{}", d.f0);
        assert!(d.locked);
        assert!((r - 0.094).abs() < 0.01, "{r}");
        // hum under the tone: the 400 Hz high pass takes it out of the reading
        let (r0, _) = run(1, [1000.0, 0.0, 1.0, 0.0], 1000.0, 0.5, &[(0.06, 0.01)], 1.5);
        let (r1, _) = run(1, [1000.0, 0.0, 1.0, 400.0], 1000.0, 0.5, &[(0.06, 0.01)], 1.5);
        assert!(r0 > 0.8 && r1 < 0.05, "{r0} {r1}");
    }
}
