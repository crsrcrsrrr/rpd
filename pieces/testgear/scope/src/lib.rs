//! [te.scope~]: the oscilloscope as it was before triggered sweeps (DuMont 208, the RCA and
//! Cossor scopes of the 1930s and 40s).  The time base is a relaxation oscillator: a
//! capacitor charges through a resistor (an exponential, so the trace is cramped toward the
//! right) until a gas thyratron fires and dumps it, and the beam flies back (unblanked: a
//! faint return line).  Nothing waits for the signal: the sweep runs free at the rate the
//! knob sets, and `sync` feeds a little of the signal to the thyratron's grid, so its peaks
//! fire it a moment early -- set the sweep just below the signal's rate (or a whole fraction
//! of it) and the picture locks; off, it rolls.
//!
//! The screen is green P1 phosphor: where the beam goes slowly it is bright, where it flies
//! it is faint, and the light lingers (`persist`).  `focus` sets the spot.
//!
//! knobs: sweep (Hz), sync (0 .. 1), gain (the vertical amplifier), persist (s), focus.
//! Modes: sweep (inlet 0 up and down, the time base across), xy (inlet 1 across: Lissajous
//! figures).  Inlet 1 is also the external sync in sweep mode when anything is connected.
//! Outlet 0: the sweep's sawtooth (-1 .. 1), as the jack on the panel.

use te_common::*;

const GW: usize = 250;
const GH: usize = 200;

pub struct Scope {
    glow: Glow,
    /// the timing capacitor (0 .. 1: fired at 1)
    v: f32,
    firing: bool,
    /// the beam's last place, grid cells
    last: (f32, f32),
    /// time since the screen last faded
    t_fade: f32,
    drag: Option<(f32, f32)>,
}

/// the supply the capacitor charges toward (the thyratron fires at 1)
const E: f32 = 1.8;

impl Instrument for Scope {
    const NAME: &'static str = "te.scope~";
    const ABOUT: &'static str = "early CRT oscilloscope (1930s-40s, DuMont 208 style): free-running thyratron sweep with sync, phosphor";
    const PARAMS: &'static [Param] = &[
        Param::log("sweep", 0.5, 20000.0, 100.0, ""),
        Param::lin("sync", 0.0, 1.0, 0.3, ""),
        Param::log("gain", 0.1, 10.0, 1.0, ""),
        Param::log("persist", 0.005, 2.0, 0.05, "s"),
        Param::lin("focus", 0.0, 1.0, 0.7, ""),
    ];
    const MODES: &'static [&'static str] = &["sweep", "xy"];
    const SIG_IN: usize = 2;
    const SIG_OUT: usize = 1;
    const W: u32 = 240;
    const H: u32 = 180;

    fn icon() -> Vec<u32> {
        let mut c = icon_canvas();
        c.rect(2, 4, 30, 28, 0xffffff, false);
        let mut last = (3.0, 16.0);
        for x in 3..29 {
            let y = 16.0 - 8.0 * (x as f32 * 0.55).sin();
            c.line(last.0, last.1, x as f32, y, 0xffffff, 1.0);
            last = (x as f32, y);
        }
        c.px
    }

    fn new(_sr: f32) -> Self {
        Scope { glow: Glow::new(GW, GH), v: 0.0, firing: false, last: (0.0, GH as f32 / 2.0), t_fade: 0.0, drag: None }
    }

    fn clear(&mut self) {
        self.glow.clear();
        self.v = 0.0;
    }

    fn process(&mut self, ins: &[f32], outs: &mut [f32], n: usize, cx: &Ctx, _e: &mut Emit) {
        let (yin, xin) = ins.split_at(n);
        let sr = cx.sr;
        let p = cx.p;
        let f = p[0].min(0.25 * sr);
        let period = 1.0 / f;
        // the return: a twentieth of the period, at least 10 us
        let ret = (0.05 * period).max(10e-6);
        let ramp = period - ret;
        // charging time constant so 0 -> 1 takes the ramp
        let tau = ramp / (E / (E - 1.0)).ln();
        let kc = 1.0 - (-1.0 / (tau * sr)).exp();
        let kd = 1.0 - (-1.0 / (ret / 4.0 * sr)).exp();
        let gain = p[2];
        // external sync when inlet 1 has anything on it
        let ext = cx.mode == 0 && xin.iter().any(|v| *v != 0.0);
        // the beam's light per sample (ms of dwell)
        let eb = 1000.0 / sr;
        let (gw, gh) = (GW as f32, GH as f32);
        let sy = |v: f32| gh / 2.0 - v * gain * 0.75 * gh / 2.0;
        for i in 0..n {
            let s = if ext { xin[i] } else { yin[i] * gain };
            // the thyratron: positive peaks on its grid fire it early
            let thr = 1.0 - p[1] * 0.5 * s.clamp(-1.0, 1.0);
            if self.firing {
                self.v -= self.v * kd;
                if self.v < 0.02 {
                    self.firing = false;
                }
            } else {
                self.v += (E - self.v) * kc;
                if self.v >= thr {
                    self.firing = true;
                }
            }
            outs[i] = 2.0 * self.v.clamp(0.0, 1.0) - 1.0;
            let pos = if cx.mode == 1 {
                (gw / 2.0 + xin[i] * gain * 0.75 * gw / 2.0, sy(yin[i]))
            } else {
                (gw * (0.02 + 0.96 * self.v), sy(yin[i]))
            };
            self.glow.seg(self.last.0, self.last.1, pos.0, pos.1, eb);
            self.last = pos;
        }
        // the phosphor fades (in steps: 100 a second)
        self.t_fade += n as f32 / sr;
        if self.t_fade >= 0.01 {
            self.glow.fade((-self.t_fade / p[3]).exp());
            self.t_fade = 0.0;
        }
    }

    fn draw(&mut self, c: &mut Canvas, r: Rect, cx: &Ctx, live: bool) {
        let sc = c.sc as i32;
        c.fill(r, 0x1c1d1f);
        // the screen: 10 x 8 divisions, as large as fits
        let (w, h) = (r.w() - 8 * sc, r.h() - 6 * sc);
        let (sw, sh) = if w * 4 > h * 5 { (h * 5 / 4, h) } else { (w, w * 4 / 5) };
        let s = Rect { x0: (r.x0 + r.x1 - sw) / 2, y0: (r.y0 + r.y1 - sh) / 2, x1: (r.x0 + r.x1 + sw) / 2, y1: (r.y0 + r.y1 + sh) / 2 };
        // the bezel
        c.rect(s.x0 - 3, s.y0 - 3, s.x1 + 3, s.y1 + 3, 0x08090a, true);
        let blur = 0.4 + (1.0 - cx.p[4]) * 3.0;
        let gain = 0.9 / cx.p[3].max(0.005) * 0.05 * 14.0;
        let _ = live;
        self.glow.show(c, s, blur, gain, 0x0b130d, 0x46f070);
        // round corners: the tube's face
        let rr = (sw.min(sh) / 8) as f32;
        for (cx0, cy0, dx, dy) in [(s.x0, s.y0, 1, 1), (s.x1 - 1, s.y0, -1, 1), (s.x0, s.y1 - 1, 1, -1), (s.x1 - 1, s.y1 - 1, -1, -1)] {
            for j in 0..rr as i32 {
                for i in 0..rr as i32 {
                    let d = (((rr - i as f32 - 0.5).powi(2) + (rr - j as f32 - 0.5).powi(2)).sqrt() - rr).clamp(0.0, 1.0);
                    c.blend(cx0 + dx * i, cy0 + dy * j, 0x08090a, d);
                }
            }
        }
        // the graticule: a scratched plate in front (faint, lit from the edge)
        let gcol = 0x6a7a6a;
        for k in 0..=10 {
            let x = s.x0 + (sw - 1) * k / 10;
            for y in s.y0..s.y1 {
                if k == 0 || k == 10 || k == 5 || (y - s.y0) % 3 == 0 {
                    c.blend(x, y, gcol, if k == 5 { 0.35 } else { 0.22 });
                }
            }
        }
        for k in 0..=8 {
            let y = s.y0 + (sh - 1) * k / 8;
            for x in s.x0..s.x1 {
                if k == 0 || k == 8 || k == 4 || (x - s.x0) % 3 == 0 {
                    c.blend(x, y, gcol, if k == 4 { 0.35 } else { 0.22 });
                }
            }
        }
        // small ticks on the centre lines: fifths of a division
        for k in 0..=50 {
            let x = s.x0 + (sw - 1) * k / 50;
            let y = s.y0 + (sh - 1) / 2;
            c.blend(x, y - 1, gcol, 0.3);
            c.blend(x, y + 1, gcol, 0.3);
        }
        for k in 0..=40 {
            let y = s.y0 + (sh - 1) * k / 40;
            let x = s.x0 + (sw - 1) / 2;
            c.blend(x - 1, y, gcol, 0.3);
            c.blend(x + 1, y, gcol, 0.3);
        }
    }

    fn point(&mut self, p: &Pt, k: &mut Knobs) -> bool {
        use rpd_piece::EventKind::*;
        match p.kind {
            // drag across: the sweep's vernier (the face's width: an octave; Shift: finer)
            Down => {
                self.drag = Some((p.u, k.get(0)));
                true
            }
            Move => {
                if let Some((u0, f0)) = self.drag {
                    let s = if p.mods & 1 != 0 { 0.1 } else { 1.0 };
                    k.set(0, f0 * ((p.u - u0) * s).exp2());
                }
                true
            }
            Up => {
                self.drag = None;
                true
            }
            _ => false,
        }
    }
}

pub type Box = Inst<Scope>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    /// the sweep's firing times with a sine at `fs` and the sweep knob at `fsw`
    fn fires(fs: f32, fsw: f32, sync: f32) -> Vec<f32> {
        let sr = 48000.0;
        let mut s = Scope::new(sr);
        let p = [fsw, sync, 1.0, 0.05, 0.7];
        let cx = Ctx { p: &p, mode: 0, sr };
        let mut e = Emit::default();
        let n = 64;
        let mut t = vec![];
        let mut last = 0.0;
        let mut up = true;
        for b in 0..(2.0 * sr) as usize / n {
            let mut ins = vec![0.0; 2 * n];
            for i in 0..n {
                ins[i] = (std::f32::consts::TAU * fs * (b * n + i) as f32 / sr).sin();
            }
            let mut out = vec![0.0; n];
            s.process(&ins, &mut out, n, &cx, &mut e);
            for i in 0..n {
                if up && out[i] < last {
                    t.push((b * n + i) as f32 / sr);
                }
                up = out[i] >= last;
                last = out[i];
            }
        }
        t
    }

    #[test]
    fn free_and_locked() {
        // free: the sweep at its knob
        let t = fires(0.0, 100.0, 0.0);
        let per = (t[t.len() - 1] - t[1]) / (t.len() - 2) as f32;
        assert!((1.0 / per - 100.0).abs() < 1.5, "{}", 1.0 / per);
        // synced: a little below 200 Hz locks to it; just below a half, to 100
        for (fsw, want) in [(185.0, 200.0), (95.0, 100.0)] {
            let t = fires(200.0, fsw, 0.4);
            let h = &t[t.len() / 2..];
            let per = (h[h.len() - 1] - h[0]) / (h.len() - 1) as f32;
            assert!((1.0 / per - want).abs() < 0.2, "{fsw}: {}", 1.0 / per);
        }
    }
}
