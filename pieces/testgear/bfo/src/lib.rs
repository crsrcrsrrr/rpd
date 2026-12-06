//! [te.bfo~]: the beat-frequency oscillator -- the audio generator of the 1920s and 30s
//! (General Radio 713, the BFOs in every broadcast lab before HP's Wien bridge).  Two radio
//! oscillators near 100 kHz, one fixed, one tuned by the big dial; a detector mixes them
//! and the difference comes out: 20 Hz .. 20 kHz in one turn of the dial, no range switch.
//!
//! What made it hard to live with, kept here:
//! - drift: the beat is the difference of two 100 kHz oscillators, so one of them moving by
//!   0.01% moves the output 10 Hz -- much more while it warms up (after `clear`, or the box
//!   is made), and the low end wanders most (`drift`)
//! - pulling: near zero beat the two oscillators pull on each other (Adler's equation):
//!   the low notes come out lower and bent (a sharpened, lopsided wave), and below `couple`
//!   Hz they lock together and the output stops
//! - the detector's 2nd and 3rd harmonics, a trace of mains hum, the output transformer
//!
//! knobs: freq (the dial), level, couple (Hz: how hard they pull), drift, time (the motor
//! drive's sweep, s).  Modes: dial (by hand), sweep (the motor turns the dial 20 Hz .. 20
//! kHz, again and again; `bang` starts it over).  Outlet 1: the dial's frequency as it turns.

use std::f64::consts::TAU;
use te_common::*;

pub struct Bfo {
    /// the phase difference of the two oscillators
    phi: f64,
    wander: Wander,
    /// the warm-up's offset (Hz at drift 1), decaying
    warm: f32,
    /// the dial as it turns (the knob glides, the motor sweeps): log2 of Hz
    dial: f32,
    sweep: f32,
    hp: [f32; 4],
    hum: f64,
    /// the beat as it comes out (Hz), measured
    beat: f32,
    locked: bool,
    sent: f32,
    since: usize,
    drag: Option<(f32, f32)>,
}

const LO: f32 = 20.0;
const HI: f32 = 20000.0;

impl Instrument for Bfo {
    const NAME: &'static str = "te.bfo~";
    const ABOUT: &'static str = "beat-frequency oscillator (1930s, General Radio 713 style): drifts, pulls and locks near zero beat";
    const PARAMS: &'static [Param] = &[
        Param::log("freq", LO, HI, 1000.0, ""),
        Param::lin("level", 0.0, 1.0, 0.5, ""),
        Param::lin("couple", 0.0, 30.0, 4.0, ""),
        Param::lin("drift", 0.0, 1.0, 0.3, ""),
        Param::log("time", 1.0, 300.0, 30.0, "s"),
    ];
    const MODES: &'static [&'static str] = &["dial", "sweep"];
    const SIG_IN: usize = 0;
    const SIG_OUT: usize = 1;
    const OUTLETS: usize = 1;
    const FLOAT: Option<usize> = Some(0);

    fn icon() -> Vec<u32> {
        let mut c = icon_canvas();
        c.disc(16.0, 17.0, 13.0, 0xffffff);
        c.disc(16.0, 17.0, 11.0, 0x303030);
        for k in 0..10 {
            let a = -2.6 + k as f32 * 0.58;
            c.line(16.0 + 8.0 * a.sin(), 17.0 - 8.0 * a.cos(), 16.0 + 11.0 * a.sin(), 17.0 - 11.0 * a.cos(), 0xffffff, 1.0);
        }
        c.line(16.0, 1.0, 16.0, 8.0, 0xffffff, 1.0);
        c.disc(16.0, 17.0, 4.0, 0xa0a0a0);
        c.px
    }

    fn new(_sr: f32) -> Self {
        Bfo {
            phi: 0.0,
            wander: Wander::new(),
            warm: 1.0,
            dial: 1000f32.log2(),
            sweep: 0.0,
            hp: [0.0; 4],
            hum: 0.0,
            beat: 0.0,
            locked: false,
            sent: 0.0,
            since: 0,
            drag: None,
        }
    }

    fn clear(&mut self) {
        // switched on again: cold
        self.warm = 1.0;
        self.phi = 0.0;
        self.hp = [0.0; 4];
    }

    fn bang(&mut self, _k: &mut Knobs, _e: &mut Emit) {
        self.sweep = 0.0;
    }

    fn process(&mut self, _ins: &[f32], outs: &mut [f32], n: usize, cx: &Ctx, e: &mut Emit) {
        let sr = cx.sr;
        let dt = n as f32 / sr;
        let p = cx.p;
        // the drift: wandering (a few Hz at drift 1) and the warm-up (25 Hz, about 40 s)
        let w = self.wander.step(dt, 0.3);
        self.warm *= (-dt / 40.0).exp();
        let off = p[3] * (2.5 * w + 25.0 * self.warm);
        let k = p[2] as f64 * TAU;
        let level = p[1];
        // the transformer: two 6 Hz high passes
        let a = (-TAU as f32 * 6.0 / sr).exp();
        let glide = 1.0 - (-1.0 / (0.03 * sr)).exp();
        let (l2lo, l2hi) = (LO.log2(), HI.log2());
        let mut travel = 0.0f64;
        for y in outs[..n].iter_mut() {
            if cx.mode == 1 {
                self.sweep += 1.0 / (p[4] * sr);
                if self.sweep >= 1.0 {
                    self.sweep -= 1.0;
                }
                self.dial = l2lo + (l2hi - l2lo) * self.sweep;
            } else {
                self.dial += (p[0].log2() - self.dial) * glide;
            }
            let dw = (self.dial.exp2() + off) as f64 * TAU;
            // Adler: the phase difference runs at the beat, held back by the pull
            let step = (dw - k * self.phi.sin()) / sr as f64;
            self.phi += step;
            travel += step;
            if self.phi.abs() > 1e6 {
                self.phi %= TAU;
            }
            let ph = self.phi;
            // the detector's harmonics, gone where they'd pass the output's filter
            let fb = (step.abs() * sr as f64 / TAU) as f32;
            let room = |h: f32| ((0.45 * sr - h * fb) / (0.1 * sr)).clamp(0.0, 1.0);
            let mut x = ph.cos() as f32 + 0.012 * room(2.0) * (2.0 * ph).cos() as f32 + 0.005 * room(3.0) * (3.0 * ph).cos() as f32;
            // a trace of the mains
            self.hum += TAU * 60.0 / sr as f64;
            if self.hum > TAU {
                self.hum -= TAU;
            }
            x += 0.0006 * self.hum.sin() as f32 + 0.0003 * (2.0 * self.hum).sin() as f32;
            // the output transformer (high passes: a locked, still phase gives nothing)
            let mut v = x;
            for j in 0..2 {
                let (xp, yp) = (self.hp[2 * j], self.hp[2 * j + 1]);
                let o = a * (yp + v - xp);
                self.hp[2 * j] = v;
                self.hp[2 * j + 1] = o;
                v = o;
            }
            *y = v * level;
        }
        // the beat as it came out, and whether they've locked
        let fb = (travel.abs() / TAU) as f32 / dt;
        self.beat += (fb - self.beat) * 0.15;
        let target = (self.dial.exp2() + off).abs();
        self.locked = target < p[2];
        // the dial's frequency out, as it turns (20 a second at most)
        self.since += n;
        let fd = self.dial.exp2();
        if self.since as f32 >= sr / 20.0 && (fd / self.sent.max(1e-3) - 1.0).abs() > 0.001 {
            self.since = 0;
            self.sent = fd;
            e.float(1, fd);
        }
    }

    fn draw(&mut self, c: &mut Canvas, r: Rect, cx: &Ctx, live: bool) {
        let sc = c.sc;
        // the panel: grey crackle
        c.fill(r, 0x26272a);
        // the dial: a disc turning under a hairline at the top
        let rad = (r.h() as f32 * 0.46).min(r.w() as f32 * 0.3);
        let (dx, dy) = (r.x0 as f32 + rad + 8.0 * sc as f32, (r.y0 + r.y1) as f32 / 2.0 + 2.0);
        c.disc(dx, dy, rad + 2.0, 0x101010);
        c.disc(dx, dy, rad, 0xd8d0b8);
        let dial = if live { self.dial } else if cx.mode == 1 { LO.log2() } else { cx.p[0].log2() };
        // 3 decades over 300 degrees
        let span = 300f32.to_radians();
        let ang = |f: f32| (f.log2() - dial) / (HI / LO).log2() * span;
        for dec in [10.0f32, 100.0, 1000.0, 10000.0] {
            for m in 1..10 {
                let f = dec * m as f32;
                if !(LO..=HI).contains(&f) {
                    continue;
                }
                let a = ang(f);
                if a.abs() > 2.9 {
                    continue;
                }
                let big = m == 1 || m == 2 || m == 5;
                let k0 = if big { 0.78 } else { 0.86 };
                c.line(dx + rad * k0 * a.sin(), dy - rad * k0 * a.cos(), dx + rad * 0.97 * a.sin(), dy - rad * 0.97 * a.cos(), 0x202020, 1.0);
                if big && rad > 30.0 {
                    let t = if f >= 1000.0 { format!("{}k", f / 1000.0) } else { format!("{f}") };
                    let (tx, ty) = (dx + rad * 0.62 * a.sin(), dy - rad * 0.62 * a.cos());
                    c.text_c(tx as i32, ty as i32 - 2 * sc as i32, sc, &t, 0x202020);
                }
            }
        }
        // the knob in the middle
        c.disc(dx, dy, rad * 0.3, 0x18181a);
        c.disc(dx - rad * 0.06, dy - rad * 0.06, rad * 0.22, 0x2c2c30);
        // the hairline
        c.line(dx, dy - rad - 4.0, dx, dy - rad * 0.74, 0xc01818, 1.0);
        // the right: what comes out
        let x = (dx + rad + 10.0 * sc as f32) as i32;
        let mut y = r.y0 + 6 * sc as i32;
        c.text(x, y, sc, "beat", 0x8a8a8a);
        y += 8 * sc as i32;
        let f = if live { self.beat } else { 0.0 };
        let big = sc * 2;
        c.text_glow(x, y, big, &hz(f), 0xf0e0b0, 0x806020, 0.12);
        y += 14 * sc as i32;
        c.text(x, y, sc, &format!("dial {}", hz(dial.exp2())), 0x8a8a8a);
        y += 10 * sc as i32;
        // the lamps: locked (the output gone) and the motor
        let lamp = |c: &mut Canvas, x: i32, y: i32, on: bool, t: &str, col: u32| {
            c.disc(x as f32 + 3.0, y as f32 + 2.5, 3.0 * sc as f32, if on { col } else { 0x302820 });
            c.text(x + 9 * sc as i32, y, sc, t, 0x8a8a8a);
        };
        lamp(c, x, y, live && self.locked, "locked", 0xff6020);
        y += 10 * sc as i32;
        lamp(c, x, y, live && cx.mode == 1, "motor", 0x60ff60);
        if cx.mode == 1 {
            // the sweep's place
            let (bx0, bx1) = (x, r.x1 - 6);
            let by = r.y1 - 6;
            c.rect(bx0, by, bx1, by + 2, 0x3a3a3a, true);
            let t = if live { self.sweep } else { 0.0 };
            let px = bx0 + ((bx1 - bx0) as f32 * t) as i32;
            c.rect(px - 1, by - 2, px + 2, by + 4, 0xd0d0d0, true);
        }
    }

    fn point(&mut self, p: &Pt, k: &mut Knobs) -> bool {
        match p.kind {
            rpd_piece::EventKind::Down => {
                self.drag = Some((p.v, k.get(0)));
                true
            }
            rpd_piece::EventKind::Move => {
                if let Some((v0, f0)) = self.drag {
                    // the height of the face: 2 octaves (Shift: finer)
                    let s = if p.mods & 1 != 0 { 0.2 } else { 2.0 };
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

pub type Box = Inst<Bfo>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: f32, couple: f32, secs: f32) -> Vec<f32> {
        let sr = 48000.0;
        let mut b = Bfo::new(sr);
        b.warm = 0.0;
        b.dial = f.log2();
        let p = [f, 1.0, couple, 0.0, 30.0];
        let cx = Ctx { p: &p, mode: 0, sr };
        let mut e = Emit::default();
        let mut out = vec![0.0; (secs * sr) as usize];
        for ch in out.chunks_mut(64) {
            let n = ch.len();
            b.process(&[], ch, n, &cx, &mut e);
        }
        out
    }
    /// rising crossings per second over the last half
    fn freq(y: &[f32]) -> f32 {
        let h = &y[y.len() / 2..];
        let mut c = vec![];
        for i in 1..h.len() {
            if h[i - 1] <= 0.0 && h[i] > 0.0 {
                c.push(i as f32 - h[i] / (h[i] - h[i - 1]));
            }
        }
        if c.len() < 2 {
            return 0.0;
        }
        (c.len() - 1) as f32 / (c[c.len() - 1] - c[0]) * 48000.0
    }

    #[test]
    fn beats_and_locks() {
        // far from zero beat: on the dial
        let f = freq(&run(1000.0, 4.0, 1.0));
        assert!((f - 1000.0).abs() < 0.5, "{f}");
        // near it: pulled lower, sqrt(f^2 - k^2)
        let f = freq(&run(10.0, 8.0, 4.0));
        assert!((f - 6.0).abs() < 0.3, "{f}");
        // inside it: locked, nothing comes out
        let y = run(5.0, 8.0, 3.0);
        let tail = &y[y.len() - 4800..];
        assert!(tail.iter().all(|v| v.abs() < 0.01), "{}", tail.iter().fold(0f32, |a, v| a.max(v.abs())));
    }
}
