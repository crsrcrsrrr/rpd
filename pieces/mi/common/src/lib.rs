//! The shared part of the mi.* pieces: Mutable Instruments' eurorack modules, each its own
//! piece (and its own download), running the modules' own DSP code (pieces/mi/eurorack,
//! MIT / GPL3 as upstream) or, for the analog ones, a model of the circuit.
//!
//! A module crate writes a [`Module`] -- its knobs, its models (if it has a selector), its
//! jacks, and what it computes, a block at a time at the module's own sample rate -- and
//! exports `Mod<ItsModule>`.  This crate gives every one the same box:
//!
//! - the panel: the knobs as dials (drag up / down on one, or wheel on it; Shift finer),
//!   a model selector at the top (click the arrows or the name, or wheel on it), a small
//!   scope of the outputs, the jacks' names
//! - inlets: signals as the module's jacks (inlet 0 also takes messages); outlets: signals
//! - messages: `<knob> v`, `model <name or number>` (or the name alone), `bang` (the
//!   module's own: a trigger, a reset), `clear`, `print` (the creation arguments that make
//!   the box as it is now)
//! - creation arguments: the knobs in order, and a model's name anywhere
//! - the knobs and the model are kept in the patch
//!
//! The module runs at its native rate (Plaits 48 kHz, Elements 32 kHz, Tides 62.5 kHz ..)
//! whatever rpd's is: the jacks are resampled into it and out of it (4-point Hermite, with
//! a 4th-order Butterworth low pass on the faster side).

use rpd_piece::{Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};
use std::collections::VecDeque;
use std::time::Instant;

pub use rpd_piece;
pub use rpd_piece::Atom;
pub use te_common::{db, fmt, hz, icon_canvas, mix, tw, undb, Canvas, Kind, Param, Rect, Rng, NOTES};

// ---------------------------------------------------------------- the module

/// What a module sees each block: its knobs as set, its model.
pub struct Ctl<'a> {
    pub p: &'a [f32],
    pub model: usize,
}

/// A Mutable Instruments module.
pub trait Module: Sized + Send + 'static {
    /// the class name (mi.something~)
    const NAME: &'static str;
    /// one line for the pieces manager
    const ABOUT: &'static str;
    /// the panel's knobs (and switches), at most 20
    const KNOBS: &'static [Param];
    /// the model selector's names; none: no selector
    const MODELS: &'static [&'static str] = &[];
    /// the signal inlets' and outlets' names (the jacks)
    const INS: &'static [&'static str];
    const OUTS: &'static [&'static str];
    /// the module's own sample rate (0: rpd's) and block size
    const RATE: f32;
    const BLOCK: usize;
    /// the panel's colour (its accent: dials' pointers, the selector)
    const COLOR: u32 = 0xd0d0d0;
    /// the box's size in patch pixels
    const W: u32 = 260;
    const H: u32 = 150;
    fn new() -> Self;
    /// One block of BLOCK frames: `ins[j]` the inlet j's samples, `outs[j]` the outlet j's.
    fn render(&mut self, ins: &[&[f32]], outs: &mut [&mut [f32]], c: &Ctl);
    /// With RATE 0: rpd's sample rate, once made (and when it changes)
    fn host_rate(&mut self, _sr: f32) {}
    /// `bang`
    fn bang(&mut self) {}
    /// `clear`: as switched on
    fn clear(&mut self) {
        *self = Self::new();
    }
    /// Other messages: true if taken.
    fn msg(&mut self, _sel: &str, _a: &[Atom], _p: &mut [f32]) -> bool {
        false
    }
    /// The panel's lights (0..1), shown as a row of LEDs under the selector.
    fn lights(&self) -> Vec<f32> {
        vec![]
    }
    /// The pieces manager's thumbnail (ICON x ICON).
    fn icon() -> Vec<u32> {
        default_icon(Self::NAME)
    }
}

/// A thumbnail: a panel with three dials and the module's initial.
pub fn default_icon(name: &str) -> Vec<u32> {
    let mut c = icon_canvas();
    c.rect(6, 1, 26, 31, 0xffffff, false);
    for (x, y, r) in [(16.0, 9.0, 5.0), (11.0, 19.0, 3.0), (21.0, 19.0, 3.0)] {
        c.disc(x, y, r, 0xffffff);
        c.disc(x, y, r - 1.2, 0x000000);
    }
    let n = name.trim_start_matches("mi.").chars().next().unwrap_or('?').to_ascii_uppercase();
    c.text_c(16, 24, 1, &n.to_string(), 0xffffff);
    c.px
}

// ---------------------------------------------------------------- resampling

/// A 4th-order Butterworth low pass (two biquads), one channel.
#[derive(Clone, Default)]
struct Lp4 {
    on: bool,
    s: [[f32; 5]; 2],
    z: [[f32; 4]; 2],
}

impl Lp4 {
    /// cutoff as a share of the rate it runs at (0.5 or more: off)
    fn new(f: f32) -> Lp4 {
        let mut l = Lp4 { on: f < 0.49, ..Default::default() };
        if l.on {
            for (k, q) in [0.541_196_1f32, 1.306_563].iter().enumerate() {
                let w = std::f32::consts::TAU * f;
                let (sn, cs) = w.sin_cos();
                let al = sn / (2.0 * q);
                let a0 = 1.0 + al;
                let b0 = (1.0 - cs) / 2.0 / a0;
                l.s[k] = [b0, 2.0 * b0, b0, -2.0 * cs / a0, (1.0 - al) / a0];
            }
        }
        l
    }
    fn run(&mut self, x: f32) -> f32 {
        if !self.on {
            return x;
        }
        let mut v = x;
        for k in 0..2 {
            let [b0, b1, b2, a1, a2] = self.s[k];
            let [x1, x2, y1, y2] = self.z[k];
            let y = b0 * v + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
            self.z[k] = [v, x1, y, y1];
            v = y;
        }
        v
    }
}

/// One channel from one rate to another: Hermite between the last samples, a low pass on
/// the faster side.
#[derive(Clone)]
pub struct Conv {
    step: f64,
    t: f64,
    h: [f32; 4],
    pre: Lp4,
    post: Lp4,
}

impl Conv {
    pub fn new(from: f32, to: f32) -> Conv {
        let cut = 0.45 * from.min(to);
        Conv {
            step: from as f64 / to as f64,
            t: 0.0,
            h: [0.0; 4],
            // down: filter before (at `from`); up: after (at `to`)
            pre: Lp4::new(if from > to { cut / from } else { 1.0 }),
            post: Lp4::new(if to > from { cut / to } else { 1.0 }),
        }
    }
    /// A sample in; the samples it makes come out into `out`.
    pub fn push(&mut self, x: f32, out: &mut VecDeque<f32>) {
        let x = self.pre.run(x);
        self.h = [self.h[1], self.h[2], self.h[3], x];
        while self.t < 1.0 {
            let [xm1, x0, x1, x2] = self.h;
            let t = self.t as f32;
            let c = (x1 - xm1) * 0.5;
            let v = x0 - x1;
            let w = c + v;
            let a = w + v + (x2 - x0) * 0.5;
            let b = w + a;
            let y = (((a * t) - b) * t + c) * t + x0;
            out.push_back(self.post.run(y));
            self.t += self.step;
        }
        self.t -= 1.0;
    }
}

/// The module between rpd's rate and its own: the jacks in, blocks of BLOCK, the jacks out.
pub struct Engine<M: Module> {
    pub m: M,
    host: f32,
    same: bool,
    cin: Vec<Conv>,
    cout: Vec<Conv>,
    clock: Conv,
    /// at the module's rate: waiting to be a block; and at rpd's: waiting to go out
    qin: Vec<VecDeque<f32>>,
    qout: Vec<VecDeque<f32>>,
    bin: Vec<Vec<f32>>,
    bout: Vec<Vec<f32>>,
    tmp: VecDeque<f32>,
    /// the last outputs, for the scope (rpd's rate, decimated)
    pub scope: Vec<VecDeque<f32>>,
    sc_n: usize,
}

const SCOPE: usize = 256;

impl<M: Module> Engine<M> {
    pub fn new(host: f32) -> Engine<M> {
        let rate = if M::RATE > 0.0 { M::RATE } else { host };
        let same = (rate - host).abs() < 0.5;
        let (ni, no) = (M::INS.len(), M::OUTS.len());
        let mut e = Engine {
            m: M::new(),
            host,
            same,
            cin: (0..ni).map(|_| Conv::new(host, rate)).collect(),
            cout: (0..no).map(|_| Conv::new(rate, host)).collect(),
            clock: Conv::new(host, rate),
            qin: vec![VecDeque::new(); ni.max(1)],
            qout: vec![VecDeque::new(); no],
            bin: vec![vec![0.0; M::BLOCK]; ni],
            bout: vec![vec![0.0; M::BLOCK]; no],
            tmp: VecDeque::new(),
            scope: vec![VecDeque::new(); no],
            sc_n: 0,
        };
        e.m.host_rate(host);
        // a block (in rpd's samples) of silence ahead, so the outputs never run dry
        let lead = (M::BLOCK as f32 * host / rate).ceil() as usize + 8;
        for q in e.qout.iter_mut() {
            q.extend(std::iter::repeat(0.0).take(lead));
        }
        e
    }
    /// The module's time per rpd sample
    pub fn rate(&self) -> f32 {
        if M::RATE > 0.0 {
            M::RATE
        } else {
            self.host
        }
    }
    /// n samples per inlet in (back to back), n per outlet out.
    pub fn run(&mut self, ins: &[f32], outs: &mut [f32], n: usize, c: &Ctl) {
        let (ni, no) = (M::INS.len(), M::OUTS.len());
        // the inputs, into the module's rate (no inputs: count the time in qin[0])
        if ni == 0 {
            if self.same {
                self.qin[0].extend(std::iter::repeat(0.0).take(n));
            } else {
                // a clock: how many of the module's samples n of rpd's make
                for _ in 0..n {
                    self.clock.push(0.0, &mut self.qin[0]);
                }
            }
        }
        for j in 0..ni {
            let x = &ins[j * n..j * n + n];
            if self.same {
                self.qin[j].extend(x.iter().copied());
            } else {
                for &v in x {
                    self.cin[j].push(v, &mut self.qin[j]);
                }
            }
        }
        // whole blocks
        while self.qin[0].len() >= M::BLOCK {
            for j in 0..ni {
                for (i, v) in self.qin[j].drain(..M::BLOCK).enumerate() {
                    self.bin[j][i] = v;
                }
            }
            if ni == 0 {
                self.qin[0].drain(..M::BLOCK);
            }
            {
                let bi: Vec<&[f32]> = self.bin.iter().map(|v| v.as_slice()).collect();
                let mut bo: Vec<&mut [f32]> = self.bout.iter_mut().map(|v| v.as_mut_slice()).collect();
                for b in bo.iter_mut() {
                    b.fill(0.0);
                }
                self.m.render(&bi, &mut bo, c);
            }
            for j in 0..no {
                if self.same {
                    self.qout[j].extend(self.bout[j].iter().copied());
                } else {
                    self.tmp.clear();
                    for &v in &self.bout[j] {
                        self.cout[j].push(v, &mut self.tmp);
                    }
                    self.qout[j].extend(self.tmp.drain(..));
                }
            }
        }
        // out: n samples each (short at the very start: silence)
        for j in 0..no {
            let o = &mut outs[j * n..j * n + n];
            for y in o.iter_mut() {
                *y = self.qout[j].pop_front().unwrap_or(0.0);
            }
            // don't let it drift: more than two blocks waiting, drop the extra
            let most = 2 * (M::BLOCK as f32 * self.host / self.rate()).ceil() as usize + 16;
            while self.qout[j].len() > most {
                self.qout[j].pop_front();
            }
        }
        // the scope: about 256 points over ~20 ms
        let every = ((self.host * 0.02) / SCOPE as f32).max(1.0) as usize;
        for i in 0..n {
            self.sc_n += 1;
            if self.sc_n >= every {
                self.sc_n = 0;
                for j in 0..no {
                    let s = &mut self.scope[j];
                    s.push_back(outs[j * n + i]);
                    if s.len() > SCOPE {
                        s.pop_front();
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- the box

enum Drag {
    Knob(usize, f32, f32),
}

pub struct Mod<M: Module> {
    pub e: Engine<M>,
    pub p: Vec<f32>,
    pub model: usize,
    sr: f32,
    c: Canvas,
    vp: Option<(u32, u32)>,
    serial: u64,
    dirty: bool,
    ran: Option<Instant>,
    drawn: Option<Instant>,
    drag: Option<Drag>,
    /// where things are on the panel (view pixels)
    dials: Vec<(f32, f32, f32)>,
    sel: (i32, i32, i32, i32),
    hover: Option<usize>,
}

impl<M: Module> Mod<M> {
    fn set(&mut self, k: usize, v: f32) {
        if let Some(par) = M::KNOBS.get(k) {
            self.p[k] = par.clamp(v);
            self.dirty = true;
        }
    }
    fn set_model(&mut self, a: &Atom) -> bool {
        let k = match a {
            Atom::F(f) => Some(*f as usize).filter(|k| *k < M::MODELS.len()),
            Atom::S(s) => M::MODELS.iter().position(|m| m == s),
        };
        if let Some(k) = k {
            self.model = k;
            self.dirty = true;
        }
        k.is_some()
    }
    fn apply(&mut self, args: &[Atom]) -> Result<(), String> {
        let mut k = 0;
        for a in args {
            match a {
                Atom::F(v) => {
                    if k >= M::KNOBS.len() {
                        return Err(format!("{}: {} knobs at most ({})", M::NAME, M::KNOBS.len(), M::KNOBS.iter().map(|p| p.name).collect::<Vec<_>>().join(" ")));
                    }
                    self.set(k, *v);
                    k += 1;
                }
                Atom::S(s) => {
                    if !self.set_model(a) {
                        return Err(format!("{}: no model {s} (models: {})", M::NAME, M::MODELS.join(" ")));
                    }
                }
            }
        }
        Ok(())
    }
    fn state(&self) -> Vec<Atom> {
        let mut v: Vec<Atom> = self.p.iter().map(|x| Atom::F((x * 1000.0).round() / 1000.0)).collect();
        if let Some(m) = M::MODELS.get(self.model) {
            v.push(Atom::S(m.to_string()));
        }
        v
    }
    fn running(&self) -> bool {
        self.ran.is_some_and(|t| t.elapsed().as_secs_f32() < 0.25)
    }

    fn render(&mut self) {
        let (w, h) = match self.vp {
            Some((w, h)) => (w.max(80) as usize, h.max(60) as usize),
            None => (M::W as usize, M::H as usize),
        };
        self.c.resize(w, h);
        let sc = self.c.sc;
        let s = sc as i32;
        let (wi, hi) = (w as i32, h as i32);
        let acc = M::COLOR;
        let c = &mut self.c;
        // the panel: dark aluminium, the name at the top left
        c.rect(0, 0, wi, hi, 0x1b1c1e, true);
        let top = 5 * s + 8;
        let name = M::NAME.trim_start_matches("mi.").trim_end_matches('~');
        c.text(5, (top - 5 * s) / 2, sc, name, acc);
        // the selector: < model >
        self.sel = (0, 0, 0, 0);
        if !M::MODELS.is_empty() {
            let x0 = 5 + tw(name, sc) as i32 + 10 * s;
            let x1 = wi - 5;
            c.rect(x0, 2, x1, top - 2, 0x2a2b2e, true);
            let m = M::MODELS[self.model];
            c.text(x0 + 3 * s, (top - 5 * s) / 2, sc, "<", 0x9a9a9a);
            c.text_r(x1 - 3 * s, (top - 5 * s) / 2, sc, ">", 0x9a9a9a);
            let label = format!("{} {}", self.model + 1, m);
            c.text_c((x0 + x1) / 2, (top - 5 * s) / 2, sc, &label, 0xffffff);
            self.sel = (x0, 0, x1, top);
        }
        // the lights
        let lights = self.e.m.lights();
        let mut y = top + 2;
        if !lights.is_empty() {
            let n = lights.len() as i32;
            let span = (wi - 10).min(n * 9 * s);
            for (k, l) in lights.iter().enumerate() {
                let x = 5 + (k as i32 * span) / n + 3 * s;
                let col = mix(0x2a1a10, acc, l.clamp(0.0, 1.0));
                c.disc(x as f32, (y + 3 * s) as f32, 2.0 * s as f32, col);
            }
            y += 7 * s;
        }
        // the scope at the right
        let jacks_h = 7 * s + 4;
        let sw = (wi / 3).max(40);
        let sr = Rect { x0: wi - sw - 4, y0: y + 2, x1: wi - 4, y1: hi - jacks_h - 2 };
        c.rect(sr.x0, sr.y0, sr.x1, sr.y1, 0x0a0c0a, true);
        c.rect(sr.x0, (sr.y0 + sr.y1) / 2, sr.x1, (sr.y0 + sr.y1) / 2 + 1, 0x1c241c, true);
        let cols = [0x60ff80, 0xffb040, 0x60c0ff, 0xff6080];
        for (j, q) in self.e.scope.iter().enumerate().take(4) {
            if q.len() < 2 {
                continue;
            }
            let n = q.len();
            let mut prev = None;
            for (i, v) in q.iter().enumerate() {
                let x = sr.x0 as f32 + (sr.w() - 1) as f32 * i as f32 / (n - 1) as f32;
                let yy = (sr.y0 + sr.y1) as f32 / 2.0 - v.clamp(-1.2, 1.2) * (sr.h() as f32 / 2.4);
                if let Some((px, py)) = prev {
                    c.line(px, py, x, yy, cols[j % 4], 0.9);
                }
                prev = Some((x, yy));
            }
        }
        // the dials: in rows across what's left
        self.dials.clear();
        let area = Rect { x0: 4, y0: y + 2, x1: sr.x0 - 4, y1: hi - jacks_h - 2 };
        let nk = M::KNOBS.len() as i32;
        if nk > 0 {
            let aw = area.w().max(1);
            let ah = area.h().max(1);
            // the most dials a row that keeps them big
            let mut best = (1, 0.0f32);
            for cols_n in 1..=nk {
                let rows_n = (nk + cols_n - 1) / cols_n;
                let cw = aw as f32 / cols_n as f32;
                let rh = ah as f32 / rows_n as f32;
                let r = (cw * 0.38).min((rh - 7.0 * s as f32 - 2.0) * 0.45);
                if r > best.1 {
                    best = (cols_n, r);
                }
            }
            let (cols_n, r) = (best.0, best.1.max(4.0));
            let rows_n = (nk + cols_n - 1) / cols_n;
            let cw = aw as f32 / cols_n as f32;
            let rh = ah as f32 / rows_n as f32;
            // one letter size for every name: the largest that fits each column
            let room = (cw - 3.0).max(4.0) as usize;
            let mut lab_s = sc;
            while lab_s > 1 && M::KNOBS.iter().any(|k| tw(k.name, lab_s) > room) {
                lab_s -= 1;
            }
            for k in 0..nk {
                let (cx, cy) = (area.x0 as f32 + cw * ((k % cols_n) as f32 + 0.5), area.y0 as f32 + rh * (k / cols_n) as f32 + r + 2.0);
                let par = &M::KNOBS[k as usize];
                let t = par.norm(self.p[k as usize]);
                let hot = self.hover == Some(k as usize) || matches!(self.drag, Some(Drag::Knob(j, ..)) if j == k as usize);
                c.disc(cx, cy, r, if hot { 0x55575c } else { 0x3c3e42 });
                c.disc(cx, cy, r * 0.8, 0x232427);
                // the arc it turns through, lit to where it is
                let (a0, a1) = (-2.4f32, 2.4f32);
                let steps = (r * 3.0) as usize + 8;
                for i in 0..=steps {
                    let u = i as f32 / steps as f32;
                    let a = a0 + (a1 - a0) * u;
                    // bipolar knobs light from the middle
                    let lit = if par.min < 0.0 && par.max > 0.0 {
                        let z = par.norm(0.0);
                        (u >= t.min(z)) && (u <= t.max(z))
                    } else {
                        u <= t
                    };
                    let col = if lit { acc } else { 0x34363a };
                    c.dot(cx + (r + 1.5) * a.sin(), cy - (r + 1.5) * a.cos(), col, 1.0);
                }
                let a = a0 + (a1 - a0) * t;
                c.line(cx, cy, cx + r * 0.8 * a.sin(), cy - r * 0.8 * a.cos(), 0xf0f0f0, 1.0);
                // its name, or its value while touched
                let label = if hot { par.show(self.p[k as usize]) } else { par.name.to_string() };
                // fit the column: smaller letters, then fewer
                let ls = lab_s;
                let mut label = label;
                while label.chars().count() > 1 && tw(&label, ls) > room {
                    label.pop();
                }
                c.text_c(cx as i32, (cy + r + 3.0) as i32, ls, &label, if hot { 0xffffff } else { 0x9a9a9a });
                self.dials.push((cx, cy, r + 2.0));
            }
        }
        // the jacks along the bottom: in  ..  out
        let jy = hi - jacks_h + 2;
        c.rect(0, jy - 2, wi, jy - 1, 0x2c2d30, true);
        let ins = M::INS.join(" ");
        let outs = M::OUTS.join(" ");
        let mut js = sc;
        while js > 1 && tw(&ins, js) + tw(&outs, js) + 30 > w {
            js -= 1;
        }
        c.text(5, jy + 1, js, &ins, 0x7a7a7a);
        c.text_r(wi - 5, jy + 1, js, &outs, acc);
        c.rect(0, 0, wi, hi, 0x5a5a5a, false);
        self.serial += 1;
        self.dirty = false;
        self.drawn = Some(Instant::now());
    }

    fn dial_at(&self, x: f32, y: f32) -> Option<usize> {
        self.dials.iter().position(|&(cx, cy, r)| (x - cx).powi(2) + (y - cy).powi(2) <= (r * 1.3).powi(2))
    }
    fn step_model(&mut self, d: i32) {
        let n = M::MODELS.len() as i32;
        if n > 0 {
            self.model = (self.model as i32 + d).rem_euclid(n) as usize;
            self.dirty = true;
        }
    }
}

impl<M: Module> Piece for Mod<M> {
    const NAME: &'static str = M::NAME;
    const CATEGORY: &'static str = "audio";
    const ABOUT: &'static str = M::ABOUT;

    fn icon() -> Option<Vec<u32>> {
        let v = M::icon();
        (v.len() >= ICON * ICON).then_some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        assert!(M::KNOBS.len() <= 20);
        let sr = if cx.sr > 0.0 { cx.sr as f32 } else { 48000.0 };
        let mut o = Mod {
            e: Engine::new(sr),
            p: M::KNOBS.iter().map(|k| k.def).collect(),
            model: 0,
            sr,
            c: Canvas::new(),
            vp: None,
            serial: 0,
            dirty: true,
            ran: None,
            drawn: None,
            drag: None,
            dials: vec![],
            sel: (0, 0, 0, 0),
            hover: None,
        };
        o.apply(args)?;
        Ok(o)
    }

    fn shape(&self) -> Shape {
        Shape {
            inlets: M::INS.len().max(1) as u32,
            outlets: M::OUTS.len() as u32,
            sig_in: M::INS.len() as u32,
            sig_out: M::OUTS.len() as u32,
            tick: 0,
        }
    }

    fn msg(&mut self, inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let f0 = args.first().and_then(|a| a.f());
        if inlet > 0 {
            o.error(&format!("{}: inlet {inlet} takes a signal", M::NAME));
            return;
        }
        if let Some(k) = M::KNOBS.iter().position(|p| p.name == sel) {
            match f0 {
                Some(v) => self.set(k, v),
                None => o.error(&format!("{}: {sel} needs a number", M::NAME)),
            }
            return;
        }
        match sel {
            "bang" => self.e.m.bang(),
            "clear" | "reset" => self.e.m.clear(),
            "print" => {
                let mut s = M::NAME.to_string();
                for a in self.state() {
                    s += &format!(" {a}");
                }
                o.post(&s)
            }
            "model" if !M::MODELS.is_empty() => {
                if !args.first().is_some_and(|a| self.set_model(a)) {
                    o.error(&format!("{}: models: {}", M::NAME, M::MODELS.join(" ")));
                }
            }
            s if M::MODELS.contains(&s) => {
                self.set_model(&Atom::S(s.to_string()));
            }
            _ => {
                if !self.e.m.msg(sel, args, &mut self.p) {
                    o.error(&format!(
                        "{}: no method for '{sel}' (knobs: {}{}{})",
                        M::NAME,
                        M::KNOBS.iter().map(|p| p.name).collect::<Vec<_>>().join(" "),
                        if M::MODELS.is_empty() { "" } else { "; models: " },
                        M::MODELS.join(" ")
                    ))
                }
                self.dirty = true;
            }
        }
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        if sr > 0.0 && (sr as f32 - self.sr).abs() > 0.5 {
            self.sr = sr as f32;
            self.e = Engine::new(self.sr);
            self.dirty = true;
        }
    }

    fn perform(&mut self, ins: &[f32], outs: &mut [f32], n: usize, _o: &mut Out) {
        let c = Ctl { p: &self.p, model: self.model };
        self.e.run(ins, outs, n, &c);
        self.ran = Some(Instant::now());
    }

    fn view(&mut self) -> Option<View<'_>> {
        let since = self.drawn.map_or(1.0, |t| t.elapsed().as_secs_f32());
        if self.dirty || self.c.px.is_empty() || (self.running() && since >= 1.0 / 30.0) {
            self.render();
        }
        Some(View { w: self.c.w as u32, h: self.c.h as u32, px: &self.c.px, serial: self.serial, bw: M::W, bh: M::H })
    }

    fn event(&mut self, ev: &Event) {
        let (x, y) = (ev.x, ev.y);
        let in_sel = |s: &(i32, i32, i32, i32)| s.2 > s.0 && x >= s.0 as f32 && x < s.2 as f32 && y >= s.1 as f32 && y < s.3 as f32;
        match ev.kind {
            EventKind::Down if ev.button == 1 => {
                if in_sel(&self.sel) {
                    // the left third: back; else on
                    let left = x < (self.sel.0 + (self.sel.2 - self.sel.0) / 3) as f32;
                    self.step_model(if left { -1 } else { 1 });
                } else if let Some(k) = self.dial_at(x, y) {
                    self.drag = Some(Drag::Knob(k, y, M::KNOBS[k].norm(self.p[k])));
                    self.dirty = true;
                }
            }
            EventKind::Move => {
                if let Some(Drag::Knob(k, y0, t0)) = self.drag {
                    // 150 pixels: the whole turn (Shift: a tenth)
                    let s = if ev.mods & 1 != 0 { 1500.0 } else { 150.0 };
                    let v = M::KNOBS[k].at(t0 + (y0 - y) / s);
                    self.set(k, v);
                } else {
                    let h = self.dial_at(x, y);
                    if h != self.hover {
                        self.hover = h;
                        self.dirty = true;
                    }
                }
            }
            EventKind::Up => {
                if self.drag.take().is_some() {
                    self.dirty = true;
                }
            }
            EventKind::Wheel => {
                let fine = ev.mods & 1 != 0;
                if in_sel(&self.sel) {
                    self.step_model(if ev.dy > 0.0 { 1 } else { -1 });
                } else if let Some(k) = self.dial_at(x, y) {
                    let v = M::KNOBS[k].nudge(self.p[k], -ev.dy.signum(), fine);
                    self.set(k, v);
                }
            }
            EventKind::Viewport => {
                self.vp = (ev.x > 0.0 && ev.y > 0.0).then_some((ev.x as u32, ev.y as u32));
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn save_state(&mut self) -> Option<Vec<Atom>> {
        Some(self.state())
    }

    fn restore_state(&mut self, state: &[Atom]) {
        let _ = self.apply(state);
    }
}

// ---------------------------------------------------------------- helpers for modules

/// A gate / trigger jack: true on the block where it went above 0.5 (a rising edge).
#[derive(Default, Clone)]
pub struct Edge {
    high: bool,
}

impl Edge {
    /// any rising edge in x; and whether it is high at the end
    pub fn rise(&mut self, x: &[f32]) -> (bool, bool) {
        let mut r = false;
        for &v in x {
            let h = if self.high { v > 0.4 } else { v > 0.5 };
            if h && !self.high {
                r = true;
            }
            self.high = h;
        }
        (r, self.high)
    }
}

/// The mean of a block (a CV jack, as the module's ADC reads it once a block).
pub fn mean(x: &[f32]) -> f32 {
    if x.is_empty() {
        0.0
    } else {
        x.iter().sum::<f32>() / x.len() as f32
    }
}

/// Whether anything came in on a jack this block (a "patched" CV).
pub fn patched(x: &[f32]) -> bool {
    x.iter().any(|v| *v != 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conv_keeps_a_sine() {
        // 48k -> 32k -> 48k: a 1 kHz sine comes back the same (after the delay)
        let mut a = Conv::new(48000.0, 32000.0);
        let mut b = Conv::new(32000.0, 48000.0);
        let (mut mid, mut out) = (VecDeque::new(), VecDeque::new());
        for i in 0..48000 {
            a.push((std::f32::consts::TAU * 1000.0 * i as f32 / 48000.0).sin(), &mut mid);
            while let Some(v) = mid.pop_front() {
                b.push(v, &mut out);
            }
        }
        let o: Vec<f32> = out.into_iter().collect();
        assert!((o.len() as i32 - 48000).abs() < 4, "{}", o.len());
        let tail = &o[24000..];
        let pk = tail.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((pk - 1.0).abs() < 0.03, "{pk}");
    }
}
