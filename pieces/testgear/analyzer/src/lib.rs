//! [te.analyzer~]: the heterodyne wave analyzer, swept (General Radio 736A and HP 302A
//! tuned by hand; the Panoramic adaptors of the 1940s and Bruel & Kjaer's analyzer driving
//! its level recorder swept them).  A local oscillator at the frequency looked at mixes the
//! input down to 0 Hz, a narrow low pass keeps what was there, and a detector reads its
//! level: one narrow band at a time, its width a share of its frequency (`bw`, %).
//!
//! It is a real filter, so it is as slow as it is narrow: a band of 1 Hz takes about half a
//! second to fill.  Sweep faster than the bands can fill and the peaks come out low and
//! late, smeared to the right -- the low end most.  Slow `time` for a true picture, as one
//! had to.  Outlet 0 is the band itself, mixed back up: listen to the sweep.
//!
//! knobs: time (s for 20 Hz .. 20 kHz), bw (%), range (dB shown), freq (the band, in tune
//! mode), top (dBFS at the top of the scale).  Modes: pan (a long-persistence CRT: the
//! panoramic adaptor), chart (the level recorder's pen on paper: the last sweeps stay),
//! tune (stopped at freq, a meter reads the band: a wave analyzer).  `bang`: sweep from the
//! start.  Outlet 1: a list, frequency and level (dBFS), 20 a second.

use std::f64::consts::TAU;
use te_common::*;

const LO: f32 = 20.0;
const HI: f32 = 20000.0;
const GW: usize = 250;
const GH: usize = 150;
/// the pen's points across the paper
const NPEN: usize = 480;

pub struct Analyzer {
    glow: Glow,
    phase: f64,
    /// the sweep's place, 0 .. 1
    s: f32,
    /// the low passes (3 one-poles), real and imaginary
    lp: [[f32; 2]; 3],
    /// the band's level now (amplitude) and the detector's in dB
    level: f32,
    /// the pen: this sweep and the two before (dB, NaN: not written)
    pens: [Vec<f32>; 3],
    pen: f32,
    last: (f32, f32),
    t_fade: f32,
    since: usize,
    needle: Needle,
}

impl Analyzer {
    fn freq(&self, cx: &Ctx) -> f32 {
        if cx.mode == 2 {
            cx.p[3]
        } else {
            LO * (HI / LO).powf(self.s)
        }
    }
    /// dB on the scale (top .. top - range) as 0 (bottom) .. 1
    fn y(d: f32, p: &[f32]) -> f32 {
        ((d - (p[4] - p[2])) / p[2]).clamp(0.0, 1.0)
    }
}

impl Instrument for Analyzer {
    const NAME: &'static str = "te.analyzer~";
    const ABOUT: &'static str = "swept heterodyne wave analyzer (1940s-50s): panoramic CRT, level recorder pen, or tuned with a meter";
    const PARAMS: &'static [Param] = &[
        Param::log("time", 0.2, 600.0, 8.0, "s"),
        Param::log("bw", 0.5, 30.0, 6.0, "%"),
        Param::steps("range", &[20.0, 30.0, 40.0, 50.0, 60.0, 80.0], 60.0, "dB"),
        Param::log("freq", LO, HI, 1000.0, ""),
        Param::lin("top", -40.0, 20.0, 0.0, "dB"),
    ];
    const MODES: &'static [&'static str] = &["pan", "chart", "tune"];
    const SIG_IN: usize = 1;
    const SIG_OUT: usize = 1;
    const OUTLETS: usize = 1;
    const W: u32 = 260;
    const H: u32 = 160;

    fn icon() -> Vec<u32> {
        let mut c = icon_canvas();
        c.line(2.0, 28.0, 30.0, 28.0, 0xffffff, 1.0);
        let mut last = (2.0, 27.0);
        for x in 2..31 {
            let xf = x as f32;
            let y = 27.0 - 20.0 * (-(xf - 11.0).powi(2) / 3.0).exp() - 11.0 * (-(xf - 22.0).powi(2) / 2.0).exp() - 6.0 * (-(xf - 27.0).powi(2) / 2.0).exp();
            c.line(last.0, last.1, xf, y, 0xffffff, 1.0);
            last = (xf, y);
        }
        c.px
    }

    fn new(_sr: f32) -> Self {
        Analyzer {
            glow: Glow::new(GW, GH),
            phase: 0.0,
            s: 0.0,
            lp: [[0.0; 2]; 3],
            level: 0.0,
            pens: [vec![f32::NAN; NPEN], vec![f32::NAN; NPEN], vec![f32::NAN; NPEN]],
            pen: -200.0,
            last: (0.0, GH as f32),
            t_fade: 0.0,
            since: 0,
            needle: Needle::default(),
        }
    }

    fn clear(&mut self) {
        self.glow.clear();
        self.lp = [[0.0; 2]; 3];
        for p in self.pens.iter_mut() {
            p.iter_mut().for_each(|v| *v = f32::NAN);
        }
        self.s = 0.0;
    }

    fn bang(&mut self, _k: &mut Knobs, _e: &mut Emit) {
        self.s = 0.0;
        self.pens.rotate_right(1);
        self.pens[0].iter_mut().for_each(|v| *v = f32::NAN);
    }

    fn process(&mut self, ins: &[f32], outs: &mut [f32], n: usize, cx: &Ctx, e: &mut Emit) {
        let sr = cx.sr;
        let p = cx.p;
        let sweeping = cx.mode != 2;
        let (gw, gh) = (GW as f32, GH as f32);
        let eb = gw / (p[0] * sr) * 6.0;
        // the pen: 250 dB a second at most
        let pen_max = 250.0 / sr;
        for i in 0..n {
            if sweeping {
                self.s += 1.0 / (p[0] * sr);
                if self.s >= 1.0 {
                    self.s = 0.0;
                    self.pens.rotate_right(1);
                    self.pens[0].iter_mut().for_each(|v| *v = f32::NAN);
                    self.last.0 = 0.0;
                }
            }
            let f = self.freq(cx).min(0.45 * sr);
            self.phase += TAU * f as f64 / sr as f64;
            if self.phase > TAU {
                self.phase -= TAU;
            }
            let (si, co) = (self.phase.sin() as f32, self.phase.cos() as f32);
            // down to 0 Hz, and the band's low pass: 3 one-poles, -3 dB at half the band
            let half = 0.5 * f * p[1] / 100.0;
            let fc = half / 0.51;
            let k = 1.0 - (-std::f32::consts::TAU * fc / sr).exp();
            let mut z = [ins[i] * co, -ins[i] * si];
            for st in self.lp.iter_mut() {
                for j in 0..2 {
                    st[j] += (z[j] - st[j]) * k;
                    z[j] = st[j];
                }
            }
            // and back up: the band, to hear
            outs[i] = 2.0 * (z[0] * co - z[1] * si);
            self.level = 2.0 * (z[0] * z[0] + z[1] * z[1]).sqrt();
            let d = db(self.level);
            // the pen follows as fast as it can
            self.pen += (d.max(p[4] - p[2] - 3.0) - self.pen).clamp(-pen_max, pen_max);
            if sweeping {
                let k = ((self.s * NPEN as f32) as usize).min(NPEN - 1);
                self.pens[0][k] = self.pen;
                let pos = (self.s * gw, gh * (1.0 - Analyzer::y(d, p)));
                self.glow.seg(self.last.0, self.last.1, pos.0, pos.1, eb);
                self.last = pos;
            }
            self.needle.run(Analyzer::y(d, p), 2.0 * std::f32::consts::PI * 1.2, 0.8, 1.0 / sr, 0.0, 1.03);
        }
        // a long-persistence screen: the trace stays most of a sweep
        self.t_fade += n as f32 / sr;
        if self.t_fade >= 0.02 {
            let tau = (0.5 * p[0]).clamp(0.3, 20.0);
            self.glow.fade((-self.t_fade / tau).exp());
            self.t_fade = 0.0;
        }
        self.since += n;
        if self.since as f32 >= sr / 20.0 {
            self.since = 0;
            let f = self.freq(cx);
            e.list(1, &[(f * 10.0).round() / 10.0, (db(self.level) * 10.0).round() / 10.0]);
        }
    }

    fn moving(&self) -> bool {
        false
    }

    fn draw(&mut self, c: &mut Canvas, r: Rect, cx: &Ctx, live: bool) {
        let sc = c.sc as i32;
        let p = cx.p;
        c.fill(r, 0x1e1f21);
        let lab = 7 * sc;
        let plot = Rect { x0: r.x0 + 4 * sc + tw("-60", sc as usize) as i32, y0: r.y0 + 3 * sc, x1: r.x1 - 4 * sc, y1: r.y1 - lab - 2 * sc };
        let fx = |f: f32| plot.x0 as f32 + (f / LO).ln() / (HI / LO).ln() * plot.w() as f32;
        let dy = |d: f32| plot.y1 as f32 - Analyzer::y(d, p) * plot.h() as f32;
        match cx.mode {
            0 | 1 => {
                let paper = cx.mode == 1;
                let (bg, grid, ink) = if paper { (0xf0e8cc, 0xc8b88a, 0x5a4a2a) } else { (0x0c120a, 0x2c3a26, 0x8a9a7a) };
                c.fill(plot, bg);
                // the grid: decades and their 2s and 5s, 10 dB lines
                for dec in [10.0f32, 100.0, 1000.0, 10000.0] {
                    for m in 1..10 {
                        let f = dec * m as f32;
                        if !(LO..=HI).contains(&f) {
                            continue;
                        }
                        let x = fx(f) as i32;
                        let strong = m == 1;
                        c.rect(x, plot.y0, x + 1, plot.y1, if strong { mix(grid, ink, 0.4) } else { grid }, true);
                        if strong || m == 2 || m == 5 {
                            let t = if f >= 1000.0 { format!("{}k", f / 1000.0) } else { format!("{f}") };
                            c.text_c(x, plot.y1 + 2 * sc, sc as usize, &t, 0x8a8a8a);
                        }
                    }
                }
                let mut d = p[4];
                while d >= p[4] - p[2] - 0.01 {
                    let y = dy(d) as i32;
                    c.rect(plot.x0, y, plot.x1, y + 1, grid, true);
                    c.text_r(plot.x0 - 2 * sc, y - 2 * sc, sc as usize, &format!("{d:.0}"), 0x8a8a8a);
                    d -= 10.0;
                }
                if paper {
                    // the last sweeps fainter, this one in red ink; the pen
                    for (j, pen) in self.pens.iter().enumerate().rev() {
                        let col = mix(bg, 0xb01818, [1.0, 0.45, 0.22][j]);
                        let mut last: Option<(f32, f32)> = None;
                        for (k, v) in pen.iter().enumerate() {
                            if v.is_nan() {
                                last = None;
                                continue;
                            }
                            let pt = (plot.x0 as f32 + (k as f32 + 0.5) / NPEN as f32 * plot.w() as f32, dy(*v));
                            if let Some(l) = last {
                                c.line(l.0, l.1, pt.0, pt.1, col, 1.0);
                            }
                            last = Some(pt);
                        }
                    }
                    if live {
                        let x = plot.x0 as f32 + self.s * plot.w() as f32;
                        let y = dy(self.pen);
                        c.line(x, y - 4.0, x, y, 0x303030, 1.0);
                        c.disc(x, y, 1.5, 0x601010);
                    }
                } else {
                    self.glow.show(c, plot, 0.8, 2.2, bg, 0xb8f060);
                    // the graticule in front
                    c.rect(plot.x0, plot.y0, plot.x1, plot.y1, 0x3a4a34, false);
                }
            }
            _ => {
                // tune: a meter reading the band, the frequency large
                let (left, right) = r.split_x(r.x0 + r.w() * 3 / 5);
                let fr = left.inset(3 * sc);
                c.fill(fr, 0xf0ece0);
                c.rect(fr.x0, fr.y0, fr.x1, fr.y1, 0x050505, false);
                let old = c.clip;
                c.clip = fr;
                let f = Face::fit(fr.inset(2));
                f.arc(c, 0.0, 1.0, 1.0, 0x101010, 1.0);
                let steps = (p[2] / 10.0) as i32;
                for k in 0..=steps {
                    let t = k as f32 / steps as f32;
                    f.tick(c, t, 1.0, 1.09, 0x101010);
                    let d = p[4] - p[2] + k as f32 * 10.0;
                    if steps <= 6 || k % 2 == 0 {
                        f.label(c, t, 1.2, &format!("{d:.0}"), 0x101010);
                    }
                }
                let (x, y) = f.pt(0.5, 0.62);
                c.text_c(x as i32, y as i32, sc as usize, "DB", 0x606060);
                f.needle(c, self.needle.x, 0x101010);
                c.clip = old;
                let x = right.x0 + 2 * sc;
                let mut y = right.y0 + 6 * sc;
                c.text(x, y, sc as usize, "band", 0x8a8a8a);
                y += 8 * sc;
                c.text_glow(x, y, 2 * sc as usize, &hz(p[3]), 0xf0e0b0, 0x806020, 0.12);
                y += 14 * sc;
                c.text(x, y, sc as usize, &format!("width {}", hz(p[3] * p[1] / 100.0)), 0x8a8a8a);
                y += 9 * sc;
                let lv = if live { format!("{:.1} dB", db(self.level)) } else { "-".into() };
                c.text(x, y, sc as usize, &lv, 0x8a8a8a);
            }
        }
    }

    fn point(&mut self, pt: &Pt, k: &mut Knobs) -> bool {
        // click on the pan / chart: tune to there (and the tune mode reads it)
        if k.mode != 2 && pt.kind == rpd_piece::EventKind::Down {
            let f = LO * (HI / LO).powf(pt.u.clamp(0.0, 1.0));
            k.set(3, f);
            return true;
        }
        false
    }
}

pub type Box = Inst<Analyzer>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    fn tuned(fin: f32, ftune: f32, bw: f32) -> f32 {
        let sr = 48000.0;
        let mut a = Analyzer::new(sr);
        let p = [8.0, bw, 60.0, ftune, 0.0];
        let cx = Ctx { p: &p, mode: 2, sr };
        let mut e = Emit::default();
        let n = 64;
        let mut out = vec![0.0; n];
        for b in 0..(3.0 * sr) as usize / n {
            let ins: Vec<f32> = (0..n).map(|i| 0.5 * (std::f32::consts::TAU * fin * (b * n + i) as f32 / sr).sin()).collect();
            a.process(&ins, &mut out, n, &cx, &mut e);
        }
        db(a.level)
    }

    #[test]
    fn a_band() {
        // on the band: the tone's level (0.5: -6 dB)
        let d = tuned(1000.0, 1000.0, 6.0);
        assert!((d + 6.02).abs() < 0.3, "{d}");
        // at half the band's width off: 3 dB down
        let d = tuned(1030.0, 1000.0, 6.0);
        assert!((d + 9.0).abs() < 0.7, "{d}");
        // an octave off: nearly gone
        let d = tuned(2000.0, 1000.0, 6.0);
        assert!(d < -60.0, "{d}");
    }
}
