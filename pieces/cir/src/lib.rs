//! [cir~]: a norns softcut-style circular buffer voice, the rpd piece of the `cir~` Pd
//! external (~/Documents/Pd/cir/cir~.c), ported line by line so patches built on it (mlre)
//! sound the same.
//!
//! It reads from and writes to a Pd array; several [cir~] on one array are several voices
//! sharing a buffer.  A voice has two sub-heads: a loop wrap or a `position` jump starts the
//! idle head at the new spot and crossfades over fade_time, so cuts don't click.  Recording
//! uses the same fades (buf = buf * pre_level + in * rec_level, weighted by each head's
//! fade) and is resampled so any rate, negative and fractional too, fills the buffer
//! without gaps.  Times and positions are in seconds, like softcut.
//!
//! The box shows the buffer (kept as a min / max overview, rescanned a little every block
//! and wherever a head writes), the loop, and both heads.

use rpd_piece::{arrays, Atom, Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};
use std::ffi::CString;
use std::f32::consts::FRAC_PI_2;

/// most buffer samples one head may write per sample tick
const MAX_SPLAT: f64 = 64.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HeadState {
    Stopped,
    FadeIn,
    Play,
    FadeOut,
}

#[derive(Clone, Copy, Debug)]
pub struct Head {
    /// position in samples
    pub phase: f64,
    /// position on the previous tick (for writing)
    pub prevphase: f64,
    /// 0..1
    pub fade: f32,
    pub state: HeadState,
}

/// One voice: everything of the C object but the array.
pub struct Voice {
    pub sr: f64,
    pub head: [Head; 2],
    /// the head that follows the transport (the other one is fading out or stopped)
    pub active: usize,
    pub play: bool,
    pub rec: bool,
    pub looping: bool,
    /// seconds
    pub loopstart: f64,
    /// seconds, < 0 = end of buffer
    pub loopend: f64,
    /// seconds
    pub fadetime: f64,
    fadeinc: f32,
    // slewed parameters: current, target, slew time (s), coefficient
    pub rate: f32,
    pub rate_t: f32,
    rate_coef: f32,
    pub rate_slew: f64,
    pub level: f32,
    pub level_t: f32,
    level_coef: f32,
    pub level_slew: f64,
    pub reclev: f32,
    pub reclev_t: f32,
    pub prelev: f32,
    pub prelev_t: f32,
    recpre_coef: f32,
    pub recpre_slew: f64,
    /// ramps 0..1 over fade_time when rec toggles
    recgate: f32,
    prev_in: f32,
}

fn wrapi(i: i64, n: i64) -> i64 {
    let i = i % n;
    if i < 0 {
        i + n
    } else {
        i
    }
}

fn wrapd(p: f64, n: f64) -> f64 {
    let p = p % n;
    if p < 0.0 {
        p + n
    } else {
        p
    }
}

fn slew_coef(t: f64, sr: f64) -> f32 {
    if t > 0.0 && sr > 0.0 {
        (-1.0 / (t * sr)).exp() as f32
    } else {
        0.0
    }
}

#[inline]
fn hermite(f: f32, y0: f32, y1: f32, y2: f32, y3: f32) -> f32 {
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * f + c2) * f + c1) * f + y1
}

#[inline]
fn peek(v: &[f32], phase: f64) -> f32 {
    let n = v.len() as i64;
    let fl = phase.floor();
    let i = fl as i64;
    let f = (phase - fl) as f32;
    hermite(f, v[wrapi(i - 1, n) as usize], v[wrapi(i, n) as usize], v[wrapi(i + 1, n) as usize], v[wrapi(i + 2, n) as usize])
}

/// Write the stretch of buffer the head crossed since the last tick, interpolating the
/// input across it; whether anything was written.
#[inline]
fn poke(v: &mut [f32], h: &Head, in0: f32, in1: f32, rec: f32, pre: f32) -> bool {
    let n = v.len() as i64;
    let (p0, p1) = (h.prevphase, h.phase);
    let d = p1 - p0;
    if d == 0.0 {
        return false;
    }
    if d.abs() > MAX_SPLAT {
        let i = wrapi((p1 + 0.5).floor() as i64, n) as usize;
        v[i] = v[i] * pre + in1 * rec;
        return true;
    }
    let (mut k, kend) = if d > 0.0 { (p0.floor() as i64 + 1, p1.floor() as i64) } else { (p1.ceil() as i64, p0.ceil() as i64 - 1) };
    let mut any = false;
    while k <= kend {
        let t = ((k as f64 - p0) / d) as f32;
        let x = in0 + (in1 - in0) * t;
        let i = wrapi(k, n) as usize;
        v[i] = v[i] * pre + x * rec;
        k += 1;
        any = true;
    }
    any
}

impl Voice {
    pub fn new(sr: f64) -> Voice {
        let h = Head { phase: 0.0, prevphase: 0.0, fade: 0.0, state: HeadState::Stopped };
        let mut v = Voice {
            sr: if sr > 0.0 { sr } else { 44100.0 },
            head: [h; 2],
            active: 0,
            play: false,
            rec: false,
            looping: true,
            loopstart: 0.0,
            loopend: -1.0,
            fadetime: 0.01,
            fadeinc: 1.0,
            rate: 1.0,
            rate_t: 1.0,
            rate_coef: 0.0,
            rate_slew: 0.0,
            level: 1.0,
            level_t: 1.0,
            level_coef: 0.0,
            level_slew: 0.0,
            reclev: 1.0,
            reclev_t: 1.0,
            prelev: 0.0,
            prelev_t: 0.0,
            recpre_coef: 0.0,
            recpre_slew: 0.0,
            recgate: 0.0,
            prev_in: 0.0,
        };
        v.update_coefs();
        v
    }

    pub fn set_sr(&mut self, sr: f64) {
        if sr > 0.0 && sr != self.sr {
            self.sr = sr;
            self.update_coefs();
        }
    }

    fn update_coefs(&mut self) {
        let ft = self.fadetime * self.sr;
        self.fadeinc = if ft > 1.0 { (1.0 / ft) as f32 } else { 1.0 };
        self.rate_coef = slew_coef(self.rate_slew, self.sr);
        self.level_coef = slew_coef(self.level_slew, self.sr);
        self.recpre_coef = slew_coef(self.recpre_slew, self.sr);
    }

    /// Loop bounds in samples, sanitised against a buffer of `n` samples.
    pub fn loop_bounds(&self, n: usize) -> (f64, f64) {
        let n = n as f64;
        let mut s = self.loopstart * self.sr;
        let mut e = if self.loopend < 0.0 { n } else { self.loopend * self.sr };
        if s < 0.0 {
            s = 0.0;
        }
        if s > n - 2.0 {
            s = n - 2.0;
        }
        if e > n {
            e = n;
        }
        if e < s + 2.0 {
            e = s + 2.0;
        }
        (s, e)
    }

    /// Jump: fade out the active head, fade in the other one at `pos` (samples).
    pub fn cut(&mut self, pos: f64) {
        let a = self.active;
        if self.head[a].state != HeadState::Stopped {
            self.head[a].state = HeadState::FadeOut;
        }
        let nu = &mut self.head[1 - a];
        nu.phase = pos;
        nu.prevphase = pos;
        nu.fade = 0.0;
        nu.state = HeadState::FadeIn;
        self.active = 1 - a;
    }

    pub fn set_play(&mut self, on: bool) {
        let act = self.head[self.active];
        if on && matches!(act.state, HeadState::Stopped | HeadState::FadeOut) {
            self.cut(act.phase);
        } else if !on && act.state != HeadState::Stopped {
            self.head[self.active].state = HeadState::FadeOut;
        }
        self.play = on;
    }

    /// Jump to `secs` in a buffer of `n` samples (0: unknown, not wrapped).
    pub fn position(&mut self, secs: f64, n: usize) {
        let mut p = secs * self.sr;
        if n > 0 {
            p = wrapd(p, n as f64);
        }
        if self.play {
            self.cut(p);
        } else {
            // not playing: just move the parked head
            let h = &mut self.head[self.active];
            h.phase = p;
            h.prevphase = p;
        }
    }

    pub fn set_fade_time(&mut self, t: f64) {
        self.fadetime = t.max(0.0);
        self.update_coefs();
    }
    pub fn set_rate_slew(&mut self, t: f64) {
        self.rate_slew = t.max(0.0);
        self.update_coefs();
    }
    pub fn set_level_slew(&mut self, t: f64) {
        self.level_slew = t.max(0.0);
        self.update_coefs();
    }
    pub fn set_recpre_slew(&mut self, t: f64) {
        self.recpre_slew = t.max(0.0);
        self.update_coefs();
    }

    /// One block: `inp` recorded, `out` = audio, `pos` = position in seconds.  `buf` is
    /// the array (None or shorter than 4: silence).  Whether anything was written.
    pub fn run(&mut self, buf: Option<&mut [f32]>, inp: &[f32], out: &mut [f32], pos: &mut [f32]) -> bool {
        let Some(v) = buf.filter(|v| v.len() >= 4) else {
            out.fill(0.0);
            pos.fill(0.0);
            return false;
        };
        let n = v.len();
        let (start, end) = self.loop_bounds(n);
        let len = end - start;
        let gateinc = self.fadeinc;
        let mut wrote = false;
        for i in 0..out.len() {
            let xin = inp.get(i).copied().unwrap_or(0.0);
            let mut y = 0.0f32;

            // parameter slews
            self.rate = self.rate_t + (self.rate - self.rate_t) * self.rate_coef;
            self.level = self.level_t + (self.level - self.level_t) * self.level_coef;
            self.reclev = self.reclev_t + (self.reclev - self.reclev_t) * self.recpre_coef;
            self.prelev = self.prelev_t + (self.prelev - self.prelev_t) * self.recpre_coef;
            if self.rec {
                self.recgate += gateinc;
                if self.recgate > 1.0 {
                    self.recgate = 1.0;
                }
            } else {
                self.recgate -= gateinc;
                if self.recgate < 0.0 {
                    self.recgate = 0.0;
                }
            }

            for h in 0..2 {
                let hd = self.head[h];
                if hd.state == HeadState::Stopped {
                    continue;
                }
                // read (before write, so we hear the old material)
                y += peek(v, hd.phase) * (hd.fade * FRAC_PI_2).sin();
                // write
                if self.recgate > 0.0 {
                    let g = self.recgate * hd.fade;
                    wrote |= poke(v, &hd, self.prev_in, xin, self.reclev * g, 1.0 - g * (1.0 - self.prelev));
                }
                // advance
                let hd = &mut self.head[h];
                hd.prevphase = hd.phase;
                hd.phase += self.rate as f64;
                if hd.state == HeadState::FadeIn {
                    hd.fade += self.fadeinc;
                    if hd.fade >= 1.0 {
                        hd.fade = 1.0;
                        hd.state = HeadState::Play;
                    }
                } else if hd.state == HeadState::FadeOut {
                    hd.fade -= self.fadeinc;
                    if hd.fade <= 0.0 {
                        hd.fade = 0.0;
                        hd.state = HeadState::Stopped;
                    }
                }
            }

            // loop / end-of-region handling on the active head
            let act = self.head[self.active];
            if matches!(act.state, HeadState::FadeIn | HeadState::Play) {
                if self.rate > 0.0 && act.phase >= end {
                    if self.looping {
                        self.cut(start + (act.phase - end) % len);
                    } else {
                        self.head[self.active].state = HeadState::FadeOut;
                    }
                } else if self.rate < 0.0 && act.phase < start {
                    if self.looping {
                        self.cut(end - (start - act.phase) % len);
                    } else {
                        self.head[self.active].state = HeadState::FadeOut;
                    }
                }
            }

            out[i] = y * self.level;
            pos[i] = (wrapd(self.head[self.active].phase, n as f64) / self.sr) as f32;
            self.prev_in = xin;
        }
        wrote
    }
}

// ---------------------------------------------------------------- the box

/// 3 x 5 letters (rows top first, bit 2 the left column)
fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 6, 4, 6, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 6, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 2, 2, 2],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        '.' => [0, 0, 0, 0, 2],
        '-' => [0, 0, 7, 0, 0],
        '_' => [0, 0, 0, 0, 7],
        '+' => [0, 2, 7, 2, 0],
        ':' => [0, 2, 0, 2, 0],
        _ => [0; 5],
    }
}

fn tw(t: &str, sc: usize) -> usize {
    (t.chars().count() * 4).saturating_sub(1) * sc
}

/// A value, short: 12.5, 1.25, .800, -1.00
fn fmt(v: f32) -> String {
    let a = v.abs();
    let s = if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else if a >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    };
    s.replacen("0.", ".", if s.starts_with("0.") || s.starts_with("-0.") { 1 } else { 0 })
}

/// A number as C's %g prints it (Pd's post): 6 significant digits, no trailing zeros.
fn g(x: f64) -> String {
    if x == 0.0 || !x.is_finite() {
        return if x.is_nan() { "nan".into() } else if x.is_infinite() { if x > 0.0 { "inf" } else { "-inf" }.into() } else { "0".into() };
    }
    // the exponent after rounding to 6 digits
    let e = format!("{x:.5e}");
    let (m, ex) = e.split_once('e').unwrap_or((&e, "0"));
    let ex: i32 = ex.parse().unwrap_or(0);
    let trim = |s: String| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if !(-4..6).contains(&ex) {
        format!("{}e{}{:02}", trim(m.to_string()), if ex < 0 { '-' } else { '+' }, ex.abs())
    } else {
        trim(format!("{:.*}", (5 - ex).max(0) as usize, x))
    }
}

const BW: u32 = 240;
const BH: u32 = 140;
/// columns of the buffer overview
const OV: usize = 512;
/// buffer samples rescanned for the overview each block
const SCAN: usize = 4096;

/// The values along the bottom, dragged up / down: (label, low, high, units a pixel).
const READS: &[(&str, f32, f32, f32)] =
    &[("rate", -4.0, 4.0, 0.01), ("lvl", 0.0, 1.0, 0.005), ("rec", 0.0, 1.0, 0.005), ("pre", 0.0, 1.0, 0.005), ("fade", 0.0, 1.0, 0.002)];

enum Drag {
    /// in the buffer: where it started (view x), and whether it has moved (a loop) yet
    Plot(f32, bool),
    /// a value by its readout: which, where the drag started (view y) and its value then
    Read(usize, f32, f32),
}

pub struct CirBox {
    v: Voice,
    /// the array's name ("" = none)
    name: String,
    cname: CString,
    /// say once that the array is missing (after dsp starts or `set`)
    complain: bool,
    /// samples in the array as the C object knows it: looked at when DSP starts, on `set`
    /// and on a clear (so `position` before DSP ever ran isn't wrapped, as in Pd)
    npoints: usize,
    /// samples in the array now, for the view (looked at every tick)
    vn: usize,
    /// the overview: (min, max) a column, and the array it was made from (pointer, length)
    ov: Vec<(f32, f32)>,
    ov_key: (usize, usize),
    scan: usize,
    /// a head wrote since the last tick
    wrote: bool,
    // ---- the view
    vp: Option<(u32, u32)>,
    px: Vec<u32>,
    pw: usize,
    ph: usize,
    serial: u64,
    drag: Option<Drag>,
    toggles: Vec<(usize, usize)>,
    reads: Vec<(usize, usize)>,
    rows: [(usize, usize); 3],
}

impl CirBox {
    fn read_value(&self, k: usize) -> f32 {
        match k {
            0 => self.v.rate_t,
            1 => self.v.level_t,
            2 => self.v.reclev_t,
            3 => self.v.prelev_t,
            _ => self.v.fadetime as f32,
        }
    }
    fn set_read(&mut self, k: usize, x: f32) {
        let (_, lo, hi, _) = READS[k];
        let x = if x.is_nan() { lo } else { x.clamp(lo, hi) };
        match k {
            0 => self.v.rate_t = x,
            1 => self.v.level_t = x,
            2 => self.v.reclev_t = x,
            3 => self.v.prelev_t = x,
            _ => self.v.set_fade_time(x as f64),
        }
    }

    fn set_array(&mut self, s: &str) {
        self.name = s.to_string();
        self.cname = CString::new(s.replace('\0', "")).unwrap_or_default();
        self.complain = true;
        self.ov_key = (0, 0);
    }

    /// The array now, noting its length; complains once if it is missing.
    fn array<'a>(&mut self, o: &mut Out) -> Option<&'a mut [f32]> {
        let a = arrays::find(&self.cname);
        self.npoints = a.as_ref().map_or(0, |a| a.len());
        if a.is_none() && self.complain && !self.name.is_empty() {
            self.complain = false;
            if arrays::available() {
                o.error(&format!("cir~: {}: no such array", self.name));
            } else {
                o.error("cir~: this rpd doesn't hand arrays to pieces (update rpd)");
            }
        }
        if a.is_some() {
            self.complain = true;
        }
        a
    }

    /// Rescan overview columns `a..b` from `v`.
    fn scan_cols(&mut self, v: &[f32], a: usize, b: usize) {
        let n = v.len();
        for k in a..b.min(OV) {
            let (s, e) = (k * n / OV, ((k + 1) * n / OV).max(k * n / OV + 1).min(n));
            let (mut lo, mut hi) = (0.0f32, 0.0f32);
            for &x in &v[s.min(n)..e] {
                lo = lo.min(x);
                hi = hi.max(x);
            }
            self.ov[k] = (lo, hi);
        }
    }

    /// Keep the overview up to date: a little of it every block, and where the heads write.
    fn overview(&mut self, v: &[f32], wrote: bool) {
        let n = v.len();
        if n == 0 {
            return;
        }
        let key = (v.as_ptr() as usize, n);
        if key != self.ov_key {
            self.ov_key = key;
            self.ov.iter_mut().for_each(|c| *c = (0.0, 0.0));
            self.scan = 0;
        }
        let per = n.div_ceil(OV).max(1);
        let cols = (SCAN / per).max(1);
        let a = self.scan;
        self.scan_cols(v, a, a + cols);
        self.scan = if a + cols >= OV { 0 } else { a + cols };
        if wrote {
            let heads = self.v.head;
            for h in heads {
                if h.state != HeadState::Stopped {
                    let k = (wrapd(h.phase, n as f64) as usize * OV / n).min(OV - 1);
                    // the column the head is in and the one it just left
                    self.scan_cols(v, k.saturating_sub(1), k + 2);
                }
            }
        }
    }

    fn plot(&self) -> (usize, usize, usize, usize) {
        (2, self.rows[1].0, self.pw - 2, self.rows[1].1)
    }

    /// Buffer seconds at view x.
    fn secs_at(&self, x: f32) -> f64 {
        let (x0, _, x1, _) = self.plot();
        let t = ((x - x0 as f32) / (x1 - x0) as f32).clamp(0.0, 1.0) as f64;
        t * self.vn as f64 / self.v.sr
    }

    fn rect(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, col: u32, fill: bool) {
        let (w, h) = (self.pw, self.ph);
        for y in y0.min(h)..y1.min(h) {
            for x in x0.min(w)..x1.min(w) {
                if fill || y == y0 || y == y1 - 1 || x == x0 || x == x1 - 1 {
                    self.px[y * w + x] = col;
                }
            }
        }
    }

    fn text(&mut self, x: usize, y: usize, sc: usize, t: &str, col: u32) {
        let w = self.pw;
        for (j, ch) in t.chars().enumerate() {
            for (r, bits) in glyph(ch).iter().enumerate() {
                for q in 0..3 {
                    if bits >> (2 - q) & 1 == 1 {
                        for a in 0..sc {
                            for b in 0..sc {
                                let (xx, yy) = (x + (j * 4 + q) * sc + b, y + r * sc + a);
                                if xx < w && yy < self.ph {
                                    self.px[yy * w + xx] = col;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn render(&mut self) {
        let (w, h) = match self.vp {
            Some((w, h)) => (w.max(100) as usize, h.max(60) as usize),
            None => (BW as usize, BH as usize),
        };
        (self.pw, self.ph) = (w, h);
        self.px.clear();
        self.px.resize(w * h, 0);
        let sc = (h / 120).max(1);
        let row = 5 * sc + 8;
        self.rows = [(0, row), (row, h - row), (h - row, h)];
        let ty = |r: (usize, usize)| r.0 + (r.1 - r.0 - 5 * sc) / 2;

        // play / rec / loop, the array's name on the right
        self.toggles.clear();
        let mut x = 4;
        for (t, on) in [("play", self.v.play), ("rec", self.v.rec), ("loop", self.v.looping)] {
            let tl = tw(t, sc);
            if on {
                self.rect(x - 2, 2, x + tl + 2, row - 2, 0xd8d8d8, true);
            }
            self.text(x, ty(self.rows[0]), sc, t, if on { 0 } else { 0x9a9a9a });
            self.toggles.push((x - 2, x + tl + 2));
            x += tl + 4 * sc + 4;
        }
        let label = if self.vn > 0 {
            format!("{} {}s", self.name, fmt((self.vn as f64 / self.v.sr) as f32))
        } else if self.name.is_empty() {
            "no array".to_string()
        } else {
            format!("{} -", self.name)
        };
        let lw = tw(&label, sc);
        if lw + 4 < w.saturating_sub(x) {
            self.text(w - 4 - lw, ty(self.rows[0]), sc, &label, 0x707070);
        }

        // the buffer: loop region lighter, the overview, the heads
        let (x0, y0, x1, y1) = self.plot();
        let pw = x1 - x0;
        let n = self.vn;
        if n >= 4 {
            let (s, e) = self.v.loop_bounds(n);
            let (lx0, lx1) = (x0 + (s / n as f64 * pw as f64) as usize, x0 + ((e / n as f64 * pw as f64).ceil() as usize).min(pw));
            self.rect(lx0, y0, lx1.max(lx0 + 1), y1, 0x1c1c1c, true);
            let cy = (y0 + y1) as f32 / 2.0;
            let ry = (y1 - y0) as f32 / 2.0 - 1.0;
            for c in 0..pw {
                // the overview columns under this pixel column
                let (ka, kb) = (c * OV / pw, ((c + 1) * OV / pw).max(c * OV / pw + 1));
                let (mut lo, mut hi) = (0.0f32, 0.0f32);
                for k in ka..kb.min(OV) {
                    lo = lo.min(self.ov[k].0);
                    hi = hi.max(self.ov[k].1);
                }
                let ya = (cy - hi.clamp(-1.0, 1.0) * ry).round() as usize;
                let yb = (cy - lo.clamp(-1.0, 1.0) * ry).round() as usize;
                let inloop = x0 + c >= lx0 && x0 + c < lx1;
                self.rect(x0 + c, ya, x0 + c + 1, yb + 1, if inloop { 0x8a8a8a } else { 0x4a4a4a }, true);
            }
            self.rect(lx0, y0, lx0 + 1, y1, 0x5a5a5a, true);
            self.rect(lx1.saturating_sub(1).max(lx0), y0, lx1.max(lx0 + 1), y1, 0x5a5a5a, true);
            let heads = self.v.head;
            for (k, hd) in heads.iter().enumerate() {
                let parked = hd.state == HeadState::Stopped && k == self.v.active;
                if hd.state == HeadState::Stopped && !parked {
                    continue;
                }
                let b = if parked { 0x60 } else { (0x40 as f32 + 0xbf as f32 * hd.fade) as u32 };
                let hx = x0 + ((wrapd(hd.phase, n as f64) / n as f64 * pw as f64) as usize).min(pw - 1);
                self.rect(hx, y0, hx + 1, y1, b << 16 | b << 8 | b, true);
            }
        } else {
            self.text(x0 + 4, (y0 + y1) / 2 - 2 * sc, sc, "no array", 0x5a5a5a);
        }

        // the values along the bottom
        self.reads.clear();
        let (ry0, _) = self.rows[2];
        let mut x = 4;
        for k in 0..READS.len() {
            let t = format!("{} {}", READS[k].0, fmt(self.read_value(k)));
            let col = if matches!(self.drag, Some(Drag::Read(j, ..)) if j == k) { 0xffffff } else { 0x9a9a9a };
            self.text(x, ty((ry0, h)), sc, &t, col);
            self.reads.push((x.saturating_sub(3), x + tw(&t, sc) + 3));
            x += tw(&t, sc) + 6 * sc;
        }
        self.rect(0, 0, w, h, 0x5a5a5a, false);
        self.serial += 1;
    }

    /// The state the patch keeps (`#A _state ...`): the settings, not the transport.
    fn state(&self) -> Vec<Atom> {
        let v = &self.v;
        [
            v.rate_t as f64,
            v.level_t as f64,
            v.reclev_t as f64,
            v.prelev_t as f64,
            v.fadetime,
            v.rate_slew,
            v.level_slew,
            v.recpre_slew,
            v.looping as u8 as f64,
            v.loopstart,
            v.loopend,
        ]
        .iter()
        .map(|&x| Atom::F(x as f32))
        .collect()
    }
}

impl Piece for CirBox {
    const NAME: &'static str = "cir~";
    const CATEGORY: &'static str = "audio";
    const ABOUT: &'static str = "softcut-style circular buffer voice on a Pd array: crossfaded loops and jumps, overdub at any rate";

    /// a circle with a playhead
    fn icon() -> Option<Vec<u32>> {
        let n = ICON;
        let mut v = vec![0u32; n * n];
        let c = (n as f32 - 1.0) / 2.0;
        for y in 0..n {
            for x in 0..n {
                let (dx, dy) = (x as f32 - c, y as f32 - c);
                let r = (dx * dx + dy * dy).sqrt();
                if (r - 12.5).abs() < 1.0 {
                    v[y * n + x] = 0xb0b0b0;
                }
            }
        }
        for t in 0..12 {
            let a = -0.6f32;
            let (x, y) = (c + a.cos() * (2.0 + t as f32), c + a.sin() * (2.0 + t as f32));
            v[y.round() as usize * n + x.round() as usize] = 0xffffff;
        }
        Some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut b = CirBox {
            v: Voice::new(cx.sr),
            name: String::new(),
            cname: CString::default(),
            complain: true,
            npoints: 0,
            vn: 0,
            ov: vec![(0.0, 0.0); OV],
            ov_key: (0, 0),
            scan: 0,
            wrote: false,
            vp: None,
            px: Vec::new(),
            pw: 0,
            ph: 0,
            serial: 0,
            drag: None,
            toggles: Vec::new(),
            reads: Vec::new(),
            rows: [(0, 0); 3],
        };
        match args {
            [] => {}
            [Atom::S(s)] => b.set_array(s),
            _ => return Err("cir~: argument: array name".into()),
        }
        Ok(b)
    }

    fn shape(&self) -> Shape {
        // tick: the overview follows the array with DSP off too
        Shape { inlets: 1, outlets: 2, sig_in: 1, sig_out: 2, tick: 1 }
    }

    fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let f = |k: usize| args.get(k).and_then(|a| a.f()).unwrap_or(0.0);
        let v = &mut self.v;
        match sel {
            "set" => match args.first().and_then(|a| a.s()) {
                Some(s) => {
                    self.set_array(s);
                    self.array(o);
                }
                None => o.error("cir~: set needs an array name"),
            },
            "play" => v.set_play(f(0) != 0.0),
            "rec" => v.rec = f(0) != 0.0,
            "loop" => v.looping = f(0) != 0.0,
            "loop_start" => v.loopstart = (f(0) as f64).max(0.0),
            "loop_end" => v.loopend = f(0) as f64,
            "position" => {
                let p = f(0) as f64;
                self.v.position(p, self.npoints);
            }
            "rate" => v.rate_t = f(0),
            "level" => v.level_t = f(0),
            "rec_level" => v.reclev_t = f(0),
            "pre_level" => v.prelev_t = f(0),
            "fade_time" => v.set_fade_time(f(0) as f64),
            "rate_slew_time" => v.set_rate_slew(f(0) as f64),
            "level_slew_time" => v.set_level_slew(f(0) as f64),
            "recpre_slew_time" => v.set_recpre_slew(f(0) as f64),
            "buffer_clear" => {
                if let Some(a) = self.array(o) {
                    a.fill(0.0);
                    self.ov_key = (0, 0);
                }
            }
            "buffer_clear_region" => {
                let (start, dur) = (f(0) as f64, f(1) as f64);
                let sr = self.v.sr;
                if let Some(a) = self.array(o).filter(|_| dur > 0.0) {
                    let n = a.len() as i64;
                    let count = ((dur * sr) as i64).min(n);
                    let from = (start * sr) as i64;
                    for i in 0..count {
                        a[wrapi(from + i, n) as usize] = 0.0;
                    }
                    self.ov_key = (0, 0);
                }
            }
            "print" => {
                let v = &self.v;
                let n = self.npoints;
                o.post(&format!("cir~ [{}] {} samples @ {} Hz", self.name, n, g(v.sr)));
                let le = if v.loopend < 0.0 { n as f64 / v.sr } else { v.loopend };
                o.post(&format!(
                    "  play {}  rec {}  loop {}  loop {}..{} s  fade_time {} s",
                    v.play as u8,
                    v.rec as u8,
                    v.looping as u8,
                    g(v.loopstart),
                    g(le),
                    g(v.fadetime)
                ));
                let f = |x: f32| g(x as f64);
                o.post(&format!("  rate {}  level {}  rec_level {}  pre_level {}", f(v.rate_t), f(v.level_t), f(v.reclev_t), f(v.prelev_t)));
                o.post(&format!("  position {} s", g(v.head[v.active].phase / v.sr)));
            }
            "float" => {}
            _ => o.error(&format!(
                "cir~: no method for '{sel}' (play rec loop loop_start loop_end position rate level rec_level pre_level \
                 fade_time rate_slew_time level_slew_time recpre_slew_time set buffer_clear buffer_clear_region print)"
            )),
        }
    }

    fn save_state(&mut self) -> Option<Vec<Atom>> {
        Some(self.state())
    }

    fn restore_state(&mut self, args: &[Atom]) {
        let g = |k: usize| args.get(k).and_then(|a| a.f());
        if let [Some(r), Some(l), Some(rl), Some(pl), Some(ft), Some(rs), Some(ls), Some(ps), Some(lp), Some(st), Some(en)] =
            std::array::from_fn::<_, 11, _>(g)
        {
            let v = &mut self.v;
            (v.rate, v.rate_t, v.level, v.level_t) = (r, r, l, l);
            (v.reclev, v.reclev_t, v.prelev, v.prelev_t) = (rl, rl, pl, pl);
            v.fadetime = (ft as f64).max(0.0);
            v.rate_slew = (rs as f64).max(0.0);
            v.level_slew = (ls as f64).max(0.0);
            v.set_recpre_slew(ps as f64);
            (v.looping, v.loopstart, v.loopend) = (lp != 0.0, (st as f64).max(0.0), en as f64);
        }
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        self.v.set_sr(sr);
        self.complain = true;
        self.npoints = arrays::find(&self.cname).map_or(0, |a| a.len());
    }

    fn perform(&mut self, ins: &[f32], outs: &mut [f32], n: usize, o: &mut Out) {
        let (out, pos) = outs.split_at_mut(n);
        let a = self.array(o);
        self.wrote |= self.v.run(a, &ins[..n.min(ins.len())], out, &mut pos[..n]);
    }

    fn tick(&mut self, _o: &mut Out) {
        let a = arrays::find(&self.cname);
        self.vn = a.as_ref().map_or(0, |a| a.len());
        if let Some(a) = a {
            let w = std::mem::take(&mut self.wrote);
            self.overview(a, w);
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        // the heads move all the time: drawn every frame the editor asks
        self.render();
        Some(View { w: self.pw as u32, h: self.ph as u32, px: &self.px, serial: self.serial, bw: BW, bh: BH })
    }

    fn event(&mut self, ev: &Event) {
        let (x, y) = (ev.x, ev.y);
        let inrow = |r: (usize, usize)| y >= r.0 as f32 && y < r.1 as f32;
        let at = |v: &Vec<(usize, usize)>| v.iter().position(|&(a, b)| x >= a as f32 && x < b as f32);
        match ev.kind {
            EventKind::Down if ev.button == 1 => {
                if inrow(self.rows[0]) {
                    match at(&self.toggles) {
                        Some(0) => {
                            let on = !self.v.play;
                            self.v.set_play(on)
                        }
                        Some(1) => self.v.rec = !self.v.rec,
                        Some(2) => self.v.looping = !self.v.looping,
                        _ => {}
                    }
                } else if inrow(self.rows[2]) {
                    if let Some(k) = at(&self.reads) {
                        self.drag = Some(Drag::Read(k, y, self.read_value(k)));
                    }
                } else if self.vn >= 4 {
                    self.drag = Some(Drag::Plot(x, false));
                }
            }
            // right click in the buffer: loop the whole of it
            EventKind::Down if ev.button == 3 && inrow(self.rows[1]) => {
                self.v.loopstart = 0.0;
                self.v.loopend = -1.0;
            }
            EventKind::Move => match self.drag {
                Some(Drag::Plot(x0, moved)) if moved || (x - x0).abs() > 3.0 => {
                    let (a, b) = (self.secs_at(x0.min(x)), self.secs_at(x0.max(x)));
                    self.v.loopstart = a;
                    self.v.loopend = b;
                    self.drag = Some(Drag::Plot(x0, true));
                }
                Some(Drag::Read(k, y0, v0)) => self.set_read(k, v0 + (y0 - y) * READS[k].3),
                _ => {}
            },
            EventKind::Up => {
                if let Some(Drag::Plot(x0, false)) = self.drag {
                    let p = self.secs_at(x0);
                    self.v.position(p, self.vn);
                }
                self.drag = None;
            }
            EventKind::Wheel if inrow(self.rows[2]) => {
                if let Some(k) = at(&self.reads) {
                    let step = READS[k].3 * if ev.mods & 1 != 0 { 1.0 } else { 10.0 };
                    self.set_read(k, self.read_value(k) - ev.dy.signum() * step);
                }
            }
            EventKind::Viewport => self.vp = (ev.x > 0.0 && ev.y > 0.0).then_some((ev.x as u32, ev.y as u32)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn g_like_c() {
        for (x, s) in [(1.6101695597171783, "1.61017"), (48000.0, "48000"), (0.01, "0.01"), (1e6, "1e+06"), (0.0001234, "0.0001234"), (1e-5, "1e-05"), (-2.5, "-2.5"), (999999.7, "1e+06")] {
            assert_eq!(g(x), s);
        }
    }
}

// the library entry (left out when used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(CirBox);
#[cfg(not(feature = "model-only"))]
rpd_piece::arrays!();
