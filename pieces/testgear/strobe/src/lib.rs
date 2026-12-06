//! [te.strobe~]: the stroboscopic tuner (Conn's Strobotuner, 1936; Peterson's in the 60s).
//! A disc printed with bands of black and white segments spins at the selected note's
//! speed, each band an octave above the one inside it; behind it a neon lamp flashes with
//! the input.  Where a band's segments pass at the rate the lamp flashes, the lamp catches
//! them in the same place each time and the band stands still; a little sharp and it creeps
//! one way, flat the other, faster the further off; far off it is a grey blur.
//!
//! Here each band is worked out as the eye sees it: the flashes, weighed against the
//! band's turning (a correlation over the eye's 40 ms), give how sharply its pattern shows
//! and where it stands.  So harmonics, two notes at once, a wobbling string show as they
//! would.  The lamp is a neon: it strikes above a voltage and goes out below a lower one
//! (`gain` brings the input up to it).
//!
//! knobs: note (the selector, C .. B), a4 (the reference pitch, Hz), gain.  Modes: manual
//! (the selector as set), auto (it follows the note it hears).  Outlet 0: how far off the
//! clearest band is, in cents (sharp: positive), 10 a second.

use std::f64::consts::TAU;
use te_common::*;

/// bands: octaves 1 .. 7
const BANDS: usize = 7;
/// the eye's memory, s
const EYE: f32 = 0.04;

pub struct Strobe {
    /// each band's turning, and the flashes weighed against it
    ph: [f64; BANDS],
    acc: [(f32, f32); BANDS],
    lamp_sum: f32,
    lit: bool,
    /// the note followed (auto): strikes counted, time
    strikes: u32,
    t_count: f32,
    auto_note: usize,
    /// for the cents: each band's angle at the last report
    ang: [f32; BANDS],
    cents: f32,
    since: usize,
    sr: f32,
}

fn note_hz(a4: f32, note: usize, octave: usize) -> f32 {
    let midi = 12 * (octave + 1) + note;
    a4 * ((midi as f32 - 69.0) / 12.0).exp2()
}

impl Strobe {
    fn note(&self, cx: &Ctx) -> usize {
        if cx.mode == 1 {
            self.auto_note
        } else {
            cx.p[0] as usize % 12
        }
    }
}

impl Instrument for Strobe {
    const NAME: &'static str = "te.strobe~";
    const ABOUT: &'static str = "stroboscopic tuner (Conn Strobotuner, 1936): a neon lamp flashing on a spinning disc of octave bands";
    const PARAMS: &'static [Param] =
        &[Param::new("note", 0.0, 11.0, 9.0, Kind::Note, ""), Param::lin("a4", 415.0, 466.0, 440.0, ""), Param::log("gain", 0.5, 100.0, 4.0, "")];
    const MODES: &'static [&'static str] = &["manual", "auto"];
    const SIG_IN: usize = 1;
    const OUTLETS: usize = 1;
    const W: u32 = 240;
    const H: u32 = 130;

    fn icon() -> Vec<u32> {
        let mut c = icon_canvas();
        for b in 0..4 {
            let y = 4 + b * 7;
            let n = 2 << b;
            for x in 2..30 {
                if (x - 2) * n / 28 % 2 == 0 {
                    c.rect(x, y, x + 1, y + 5, 0xffffff, true);
                }
            }
        }
        c.px
    }

    fn new(sr: f32) -> Self {
        Strobe {
            ph: [0.0; BANDS],
            acc: [(0.0, 0.0); BANDS],
            lamp_sum: 0.0,
            lit: false,
            strikes: 0,
            t_count: 0.0,
            auto_note: 9,
            ang: [0.0; BANDS],
            cents: 0.0,
            since: 0,
            sr,
        }
    }

    fn clear(&mut self) {
        self.acc = [(0.0, 0.0); BANDS];
        self.lamp_sum = 0.0;
    }

    fn process(&mut self, ins: &[f32], _outs: &mut [f32], n: usize, cx: &Ctx, e: &mut Emit) {
        let sr = cx.sr;
        self.sr = sr;
        let note = self.note(cx);
        let a4 = cx.p[1];
        let g = cx.p[2];
        let decay = (-1.0 / (EYE * sr)).exp();
        let mut inc = [0f64; BANDS];
        for (b, v) in inc.iter_mut().enumerate() {
            *v = TAU * note_hz(a4, note, b + 1) as f64 / sr as f64;
        }
        for &x in &ins[..n] {
            // the neon: strikes at 1, goes out below 0.6
            let v = x * g;
            if self.lit {
                if v < 0.6 {
                    self.lit = false;
                }
            } else if v > 1.0 {
                self.lit = true;
                self.strikes += 1;
            }
            let l = if self.lit { 1.0 } else { 0.0 };
            self.lamp_sum = self.lamp_sum * decay + l;
            for b in 0..BANDS {
                self.ph[b] += inc[b];
                if self.ph[b] > TAU {
                    self.ph[b] -= TAU;
                }
                let (s, c) = self.ph[b].sin_cos();
                let a = &mut self.acc[b];
                a.0 = a.0 * decay + l * c as f32;
                a.1 = a.1 * decay - l * s as f32;
            }
        }
        // auto: the note from the strikes' rate, four times a second
        self.t_count += n as f32 / sr;
        if self.t_count >= 0.25 {
            let f = self.strikes as f32 / self.t_count;
            if self.strikes >= 4 && cx.mode == 1 {
                let m = (12.0 * (f / a4).log2() + 69.0).round() as i32;
                self.auto_note = m.rem_euclid(12) as usize;
            }
            self.strikes = 0;
            self.t_count = 0.0;
        }
        // how far off: the clearest band's drift
        self.since += n;
        let dt = self.since as f32 / sr;
        if dt >= 0.1 {
            self.since = 0;
            let mut best = (0.0f32, None);
            for b in 0..BANDS {
                let (re, im) = self.acc[b];
                let k = (re * re + im * im).sqrt() / self.lamp_sum.max(1e-6);
                let ang = im.atan2(re);
                let mut d = ang - self.ang[b];
                while d > std::f32::consts::PI {
                    d -= std::f32::consts::TAU;
                }
                while d < -std::f32::consts::PI {
                    d += std::f32::consts::TAU;
                }
                self.ang[b] = ang;
                if k > best.0 && k > 0.3 {
                    let df = d / std::f32::consts::TAU / dt;
                    let fr = note_hz(a4, note, b + 1);
                    best = (k, Some(1200.0 * ((fr + df) / fr).max(1e-3).log2()));
                }
            }
            if let Some(c) = best.1 {
                self.cents = c;
                e.float(0, (c * 10.0).round() / 10.0);
            }
        }
    }

    fn draw(&mut self, c: &mut Canvas, r: Rect, cx: &Ctx, live: bool) {
        let sc = c.sc as i32;
        c.fill(r, 0x202022);
        let (win, side) = r.split_x(r.x0 + r.w() * 64 / 100);
        let win = win.inset(3 * sc);
        // the window onto the disc
        c.fill(win, 0x050505);
        let duty = if live { self.lamp_sum * (1.0 - (-1.0 / (EYE * self.sr)).exp()) } else { 0.0 };
        let bright = (duty * 2.5).min(1.0);
        let lab = tw("7", sc as usize) as i32 + 3 * sc;
        let bh = (win.h() - 2) as f32 / BANDS as f32;
        for b in 0..BANDS {
            // the outer band (high octave) at the top
            let row = BANDS - 1 - b;
            let y0 = win.y0 + 1 + (row as f32 * bh) as i32;
            let y1 = win.y0 + 1 + ((row + 1) as f32 * bh) as i32 - 1;
            c.text(win.x0 + 2, (y0 + y1) / 2 - 2 * sc, sc as usize, &format!("{}", b + 1), 0x5a5a5a);
            let (re, im) = self.acc[b];
            let k = if live { ((re * re + im * im).sqrt() / self.lamp_sum.max(1e-6)).min(1.0) } else { 0.0 };
            let ang = im.atan2(re);
            let stripes = 3.0 + b as f32;
            let (x0, x1) = (win.x0 + lab, win.x1 - 1);
            for x in x0..x1 {
                let u = (x - x0) as f32 / (x1 - x0) as f32;
                let s = 0.5 + 0.5 * k * (std::f32::consts::TAU * stripes * u - ang).cos();
                // the black and white segments as the flashes light them (sharpened a little)
                let s = ((s - 0.5) * 1.6 + 0.5).clamp(0.0, 1.0);
                let col = mix(0x0a0806, 0xff7a30, bright * (0.08 + 0.92 * s));
                for y in y0..y1 {
                    c.put(x, y, col);
                }
            }
        }
        // the selector and the reference
        let note = self.note(cx);
        let x = side.x0 + 2 * sc;
        let big = (3 * sc) as usize;
        let mut y = side.y0 + 6 * sc;
        c.text(x, y, sc as usize, if cx.mode == 1 { "auto" } else { "note" }, 0x8a8a8a);
        y += 9 * sc;
        c.text_glow(x, y, big, NOTES[note], 0xf0e0c0, 0x805020, 0.12);
        y += 22 * sc;
        c.text(x, y, sc as usize, &format!("a4 {}", fmt(cx.p[1])), 0x8a8a8a);
        y += 9 * sc;
        c.disc(x as f32 + 2.5 * sc as f32, y as f32 + 2.5 * sc as f32, 2.4 * sc as f32, mix(0x3a2820, 0xff6a20, bright * 1.5));
        c.text(x + 7 * sc, y, sc as usize, "lamp", 0x8a8a8a);
    }
}

pub type Box = Inst<Strobe>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    fn cents(f: f32, note: f32) -> Vec<f32> {
        let sr = 48000.0;
        let mut s = Strobe::new(sr);
        let p = [note, 440.0, 4.0];
        let cx = Ctx { p: &p, mode: 0, sr };
        let mut e = Emit::default();
        let n = 64;
        for b in 0..(2.0 * sr) as usize / n {
            let ins: Vec<f32> = (0..n).map(|i| 0.5 * (std::f64::consts::TAU * f as f64 * (b * n + i) as f64 / sr as f64).sin() as f32).collect();
            s.process(&ins, &mut [], n, &cx, &mut e);
        }
        e.0.iter().filter_map(|(_, _, a)| a[0].f()).collect()
    }

    #[test]
    fn reads_cents() {
        // A 440 on A: still
        let c = cents(440.0, 9.0);
        let tail = &c[c.len() - 5..];
        assert!(tail.iter().all(|v| v.abs() < 0.5), "{c:?}");
        // 5 cents sharp
        let c = cents(440.0 * (5.0f32 / 1200.0).exp2(), 9.0);
        let tail = &c[c.len() - 5..];
        assert!(tail.iter().all(|v| (v - 5.0).abs() < 1.0), "{tail:?}");
        // 10 cents flat on E (329.63 Hz)
        let c = cents(329.63 * (-10.0f32 / 1200.0).exp2(), 4.0);
        let tail = &c[c.len() - 5..];
        assert!(tail.iter().all(|v| (v + 10.0).abs() < 1.5), "{tail:?}");
    }
}
