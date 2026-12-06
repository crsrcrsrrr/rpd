//! The shared part of the af.* pieces: models of analog filters, one class (and one
//! `.rpdp` file) each.  A filter crate writes a [`Model`] (its circuit, sample by sample)
//! and exports `Filter<ItsModel>`; this crate gives every one of them the same box:
//!
//! - inlet 0: the audio (signal), and messages: `<param> v` (a param by name), `mode <name
//!   or number>` (or the mode's name alone), `bang` (models that can be struck, e.g. the
//!   low pass gate), `clear` (silence the circuit), `print` (posts the creation arguments
//!   that make the box as it is now)
//! - inlet 1: the first param (the cutoff, in Hz) as a signal: where it is above 0 it takes
//!   over from the set value (a float there sets it, as in Pd)
//! - inlet 2: the second param (resonance, Q ...) as a float
//! - outlet 0: the audio
//! - creation arguments: the params' values in order, and a mode's name anywhere
//!
//! The box shows the filter's response (measured: a small click through a fresh copy of the
//! circuit, so what you see is what it does at low level) with a handle at the first two
//! params: drag it (x: param 0, y: param 1), wheel over it for param 1.  The modes are tabs
//! across the top; the params' values along the bottom: drag one up / down, or wheel on it.
//!
//! Most models run at twice the sample rate (a half-band FIR either side), so their
//! nonlinearities alias less and their feedback stays in tune near the top.

use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};
use std::f32::consts::PI;

pub use rpd_piece;

// ---------------------------------------------------------------- the model a crate writes

/// A param: its name (as messages use it), range, value at first; `log`: spread out
/// logarithmically (on the view, and by the drag).
#[derive(Clone, Copy)]
pub struct Param {
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    pub log: bool,
}

impl Param {
    pub const fn new(name: &'static str, min: f32, max: f32, def: f32, log: bool) -> Param {
        Param { name, min, max, def, log }
    }
    /// The cutoff, 20 Hz .. 20 kHz.
    pub const fn freq(def: f32) -> Param {
        Param::new("freq", 20.0, 20000.0, def, true)
    }
    /// v as 0..1 along the range.
    pub fn norm(&self, v: f32) -> f32 {
        let t = if self.log { (v / self.min).ln() / (self.max / self.min).ln() } else { (v - self.min) / (self.max - self.min) };
        t.clamp(0.0, 1.0)
    }
    /// 0..1 along the range as a value.
    pub fn at(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if self.log {
            self.min * (self.max / self.min).powf(t)
        } else {
            self.min + (self.max - self.min) * t
        }
    }
    pub fn clamp(&self, v: f32) -> f32 {
        if v.is_nan() {
            self.def
        } else {
            v.clamp(self.min, self.max)
        }
    }
}

/// A filter circuit.  `PARAMS[0]` is the handle's x and inlet 1's signal (a cutoff in Hz
/// when it is `Param::freq`), `PARAMS[1]` the handle's y and inlet 2.  At most 8 params.
pub trait Model: Clone + 'static {
    /// the class name (af.something~)
    const NAME: &'static str;
    /// one line for the pieces manager
    const ABOUT: &'static str;
    const PARAMS: &'static [Param];
    /// the modes' names (outputs or variants); none: one mode
    const MODES: &'static [&'static str] = &[];
    /// the rate it runs at, in sample rates: 2 (oversampled) or 1
    const OS: usize = 2;
    /// the click's size when the response is measured (small: the circuit's quiet response)
    const PROBE: f32 = 0.01;
    /// Where param 0's value `v` sits on the view's frequency axis, in Hz (the cutoff it
    /// gives): v itself for a `Param::freq`.  `from_hz` is the other way round.
    fn hz(v: f32) -> f32 {
        v
    }
    fn from_hz(hz: f32) -> f32 {
        hz
    }
    fn new() -> Self;
    /// Silence: every state to rest.
    fn reset(&mut self);
    /// One sample of input `x` at sample rate `sr` (already multiplied by OS), with the
    /// params' values now `p` (as many as PARAMS) and the mode.
    fn run(&mut self, x: f32, p: &[f32], mode: usize, sr: f32) -> f32;
    /// `bang`: strike it (if the model can be struck)
    fn trigger(&mut self) {}
}

// ---------------------------------------------------------------- shared circuit parts

/// tanh, a rational approximation (exact at 0, flat from +-3)
#[inline]
pub fn tanh(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    x * (27.0 + x * x) / (27.0 + 9.0 * x * x)
}

/// tanh(x) / x: the slope of the line from 0 to tanh at x (1 at 0).  A nonlinear part
/// frozen at its last operating point: the circuit is then linear for one step, which an
/// implicit (trapezoidal) step solves without delay in the loop.
#[inline]
pub fn sec(x: f32) -> f32 {
    if x.abs() < 1e-4 {
        1.0
    } else {
        tanh(x) / x
    }
}

/// The trapezoidal integrator gain for cutoff `fc` at `sr` (prewarped: the cutoff lands where
/// asked), fc kept below 0.45 of the base rate.
#[inline]
pub fn warp(fc: f32, sr: f32) -> f32 {
    (PI * fc.clamp(1.0, 0.24 * sr) / sr).tan()
}

/// A one-pole stage solved by the trapezoidal rule (TPT): low pass out; `hp` = in - lp.
#[derive(Clone, Copy, Default)]
pub struct OnePole {
    pub s: f32,
}

impl OnePole {
    #[inline]
    pub fn lp(&mut self, x: f32, g: f32) -> f32 {
        let v = (x - self.s) * g / (1.0 + g);
        let y = v + self.s;
        self.s = y + v;
        y
    }
}

/// A state variable filter, Andrew Simper's trapezoidal form.  `k` is the damping
/// (2: no resonance, 0: endless).  Returns (lp, bp, hp).  `sat` shapes the two integrators'
/// states each step (identity for the linear filter).
#[derive(Clone, Copy, Default)]
pub struct Svf {
    pub ic1: f32,
    pub ic2: f32,
}

impl Svf {
    #[inline]
    pub fn run(&mut self, v0: f32, g: f32, k: f32, sat: impl Fn(f32) -> f32) -> (f32, f32, f32) {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = v0 - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = sat(2.0 * v1 - self.ic1);
        self.ic2 = sat(2.0 * v2 - self.ic2);
        (v2, v1, v0 - k * v1 - v2)
    }
}

/// A Sallen-Key 2-pole (equal R, equal C, feedback amp gain `k`; 3 = endless):
///   v1' = w (x - 2 v1 + y + k (v1 - y)),  y' = w (v1 - y)
/// solved by the trapezoidal rule.  `k` may change every step (a saturating feedback amp:
/// pass its gain at the last operating point, see [`sec`]).  Returns (lp, bp, hp), bp with
/// 0 dB at its peak.
#[derive(Clone, Copy, Default)]
pub struct Sk {
    pub v1: f32,
    pub y: f32,
    x1: f32,
}

impl Sk {
    #[inline]
    pub fn run(&mut self, x: f32, c: f32, k: f32) -> (f32, f32, f32) {
        // z' = w (M z + b x):  M = [-2 + k, 1 - k; 1, -1], b = (1, 0)
        let (m00, m01, m10, m11) = (-2.0 + k, 1.0 - k, 1.0, -1.0);
        let (v1, y) = (self.v1, self.y);
        let r0 = v1 + c * (m00 * v1 + m01 * y) + c * (self.x1 + x);
        let r1 = y + c * (m10 * v1 + m11 * y);
        let (a, b) = solve2(1.0 - c * m00, -c * m01, -c * m10, 1.0 - c * m11, r0, r1);
        self.v1 = a;
        self.y = b;
        self.x1 = x;
        let d = 3.0 - k;
        (b, (a - b) * d.max(0.05), x - b - d * (a - b))
    }
}

/// Four one-pole stages in a loop (k: feedback; 4 = endless), the input saturating:
/// - transistor ladder (`ota` false): each stage y' = w (tanh(a) - tanh(y)), a the stage before
/// - OTA cascade (`ota` true): each stage y' = w tanh(a - y)
/// The nonlinear parts are frozen at their last operating point (see [`sec`]) and the loop is
/// solved without delay (trapezoidal), so it stays in tune and stable up to the top.
#[derive(Clone, Copy, Default)]
pub struct Cascade4 {
    /// the loop's input after the saturator, then the stages' outputs
    pub u: f32,
    pub y: [f32; 4],
    /// the saturator's input, last step
    r: f32,
}

/// The modes of a 4-stage cascade: taps and their mixes (as on Oberheim's Xpander).
pub const TAPS4: &[&str] = &["lp24", "lp18", "lp12", "lp6", "bp12", "bp24", "hp6", "hp12", "hp24", "notch"];

impl Cascade4 {
    /// One step: `x` the input (driven), `c` the integrator gain ([`warp`]), `k` feedback,
    /// `gain` the input's gain into the loop (compensation of the low end).
    #[inline]
    pub fn run(&mut self, x: f32, c: f32, k: f32, gain: f32, ota: bool) -> f32 {
        // each stage, as P + Q a' (a' its input this step); the chain: y4' = al + be u'
        let mut p = [0f32; 4];
        let mut q = [0f32; 4];
        let mut a_old = self.u;
        for i in 0..4 {
            let y = self.y[i];
            let (sa, sy) = if ota {
                let s = sec(a_old - y);
                (s, s)
            } else {
                (if i == 0 { 1.0 } else { sec(a_old) }, sec(y))
            };
            let d = 1.0 + c * sy;
            p[i] = (y * (1.0 - c * sy) + c * sa * a_old) / d;
            q[i] = c * sa / d;
            a_old = y;
        }
        let (mut al, mut be) = (0.0, 1.0);
        for i in 0..4 {
            al = p[i] + q[i] * al;
            be *= q[i];
        }
        // u' = tanh(r'), r' = gain x - k y4' ; tanh frozen as its slope at the last r
        let sr = sec(self.r);
        let u = sr * (gain * x - k * al) / (1.0 + sr * k * be);
        self.r = gain * x - k * (al + be * u);
        let u = tanh(self.r);
        let mut a = u;
        for i in 0..4 {
            self.y[i] = p[i] + q[i] * a;
            a = self.y[i];
        }
        self.u = u;
        u
    }

    /// Mode `m` of [`TAPS4`] from the last step.
    #[inline]
    pub fn tap(&self, m: usize) -> f32 {
        let (u, [y1, y2, y3, y4]) = (self.u, self.y);
        match m {
            0 => y4,
            1 => y3,
            2 => y2,
            3 => y1,
            4 => 2.0 * (y1 - y2),
            5 => 4.0 * (y2 - 2.0 * y3 + y4),
            6 => u - y1,
            7 => u - 2.0 * y1 + y2,
            8 => u - 4.0 * y1 + 6.0 * y2 - 4.0 * y3 + y4,
            _ => u - 2.0 * y1 + 2.0 * y2,
        }
    }
}

/// A one-pole high pass at `fc` (DC blocking, coupling capacitors).
#[derive(Clone, Copy, Default)]
pub struct DcBlock {
    lp: OnePole,
}

impl DcBlock {
    #[inline]
    pub fn run(&mut self, x: f32, fc: f32, sr: f32) -> f32 {
        x - self.lp.lp(x, warp(fc, sr))
    }
}

/// Solve the 2 x 2 system [a b; c d] z = r.
#[inline]
pub fn solve2(a: f32, b: f32, c: f32, d: f32, r0: f32, r1: f32) -> (f32, f32) {
    let det = a * d - b * c;
    let det = if det.abs() < 1e-12 { 1e-12 } else { det };
    ((r0 * d - b * r1) / det, (a * r1 - c * r0) / det)
}

// ---------------------------------------------------------------- 2x oversampling

const TAPS: usize = 47;

fn halfband() -> [f32; TAPS] {
    // windowed sinc (Kaiser, beta 8) at 0.22 of the doubled rate: flat to 20 kHz at 48 kHz
    let fc = 0.22f32;
    let m = (TAPS - 1) as f32 / 2.0;
    let i0 = |x: f32| {
        let (mut s, mut t) = (1.0f32, 1.0f32);
        for k in 1..30 {
            t *= (x / 2.0 / k as f32).powi(2);
            s += t;
        }
        s
    };
    let beta = 8.0;
    let mut h = [0.0; TAPS];
    for (i, v) in h.iter_mut().enumerate() {
        let n = i as f32 - m;
        let sinc = if n == 0.0 { 2.0 * fc } else { (2.0 * PI * fc * n).sin() / (PI * n) };
        let r = n / m;
        *v = sinc * i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0(beta);
    }
    let s: f32 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= s);
    h
}

/// Up to twice the rate (zeros between, filtered) and back down (filtered, every other one).
#[derive(Clone)]
struct Os {
    h: [f32; TAPS],
    /// input at the base rate (doubled ring: a window is always one slice)
    up: [f32; 2 * TAPS],
    ui: usize,
    /// output at the doubled rate
    dn: [f32; 2 * TAPS],
    di: usize,
}

impl Os {
    fn new() -> Os {
        Os { h: halfband(), up: [0.0; 2 * TAPS], ui: 0, dn: [0.0; 2 * TAPS], di: 0 }
    }
    fn clear(&mut self) {
        self.up = [0.0; 2 * TAPS];
        self.dn = [0.0; 2 * TAPS];
    }
    /// One base sample in: two at the doubled rate.
    fn up(&mut self, x: f32) -> [f32; 2] {
        const K: usize = TAPS / 2 + 1;
        self.ui = (self.ui + 1) % K;
        self.up[self.ui] = x;
        self.up[self.ui + K] = x;
        // newest first: up[ui + K - j], j = 0..K
        let (mut a, mut b) = (0.0, 0.0);
        for j in 0..K {
            let v = self.up[self.ui + K - j];
            a += self.h[2 * j] * v;
            if 2 * j + 1 < TAPS {
                b += self.h[2 * j + 1] * v;
            }
        }
        [2.0 * a, 2.0 * b]
    }
    /// Two samples at the doubled rate in: one base sample.
    fn down(&mut self, y: [f32; 2]) -> f32 {
        for v in y {
            self.di = (self.di + 1) % TAPS;
            self.dn[self.di] = v;
            self.dn[self.di + TAPS] = v;
        }
        let mut s = 0.0;
        for (j, h) in self.h.iter().enumerate() {
            s += h * self.dn[self.di + TAPS - j];
        }
        s
    }
}

// ---------------------------------------------------------------- the response (FFT)

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let a = -2.0 * std::f64::consts::PI / len as f64;
        for i in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = ((a * k as f64).sin() as f32, (a * k as f64).cos() as f32);
                let (p, q) = (i + k, i + k + len / 2);
                let (tr, ti) = (re[q] * c - im[q] * s, re[q] * s + im[q] * c);
                re[q] = re[p] - tr;
                im[q] = im[p] - ti;
                re[p] += tr;
                im[p] += ti;
            }
        }
        len <<= 1;
    }
}

const FFT_N: usize = 8192;

/// The response of a fresh `M` with params `p` and `mode` at base rate `sr`: dB per FFT bin
/// (bin k at k * sr * OS / FFT_N Hz), and the rate of a bin.
fn measure<M: Model>(p: &[f32], mode: usize, sr: f32) -> (Vec<f32>, f32) {
    let sri = sr * M::OS as f32;
    let mut m = M::new();
    m.reset();
    // settle (a gate opening, an envelope ...)
    for _ in 0..2048 {
        m.run(0.0, p, mode, sri);
    }
    let mut re = vec![0.0f32; FFT_N];
    let mut im = vec![0.0f32; FFT_N];
    for (i, v) in re.iter_mut().enumerate() {
        let y = m.run(if i == 0 { M::PROBE } else { 0.0 }, p, mode, sri) / M::PROBE;
        *v = if y.is_finite() { y } else { 0.0 };
    }
    fft(&mut re, &mut im);
    let db = (0..FFT_N / 2).map(|k| 10.0 * (re[k] * re[k] + im[k] * im[k] + 1e-12).log10()).collect();
    (db, sri / FFT_N as f32)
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
        '+' => [0, 2, 7, 2, 0],
        '/' => [1, 1, 2, 4, 4],
        '~' => [0, 3, 6, 0, 0],
        ':' => [0, 2, 0, 2, 0],
        _ => [0; 5],
    }
}

/// Text width in pixels at scale `sc`.
fn tw(t: &str, sc: usize) -> usize {
    (t.chars().count() * 4).saturating_sub(1) * sc
}

/// A value, short: 1.2k, 440, 12.5, .80, -6.0
fn fmt(v: f32) -> String {
    let a = v.abs();
    let s = if a >= 10000.0 {
        format!("{:.0}k", v / 1000.0)
    } else if a >= 1000.0 {
        format!("{:.1}k", v / 1000.0)
    } else if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    };
    // 0.80 -> .80
    s.replacen("0.", ".", if s.starts_with("0.") || s.starts_with("-0.") { 1 } else { 0 })
}

/// the box's size in patch pixels
const BW: u32 = 240;
const BH: u32 = 140;
/// the response plot's range, dB
const DB_TOP: f32 = 24.0;
const DB_BOT: f32 = -48.0;

enum Drag {
    /// the handle (params 0 and 1)
    Handle,
    /// param k by its readout: where the drag started (y) and its value then (0..1)
    Param(usize, f32, f32),
}

/// The box of model `M`: export it with `rpd_piece::export!(Filter<M>)`.
pub struct Filter<M: Model> {
    m: M,
    os: Os,
    /// the params as set, and as they glide there (5 ms)
    p: Vec<f32>,
    cur: Vec<f32>,
    mode: usize,
    sr: f32,
    // ---- the view
    vp: Option<(u32, u32)>,
    px: Vec<u32>,
    pw: usize,
    ph: usize,
    serial: u64,
    dirty: bool,
    /// the measured response (dB per bin, bin width Hz), for these params / mode
    resp: Option<(Vec<f32>, f32)>,
    drag: Option<Drag>,
    /// where the tabs (modes) and readouts (params) are: x0, x1; and the rows' y ranges
    tabs: Vec<(usize, usize)>,
    reads: Vec<(usize, usize)>,
    rows: [(usize, usize); 3],
    /// param 0 as inlet 1's signal plays it (last block), if it does; and the value the
    /// picture shows
    live: Option<f32>,
    shown: Option<f32>,
}

impl<M: Model> Filter<M> {
    fn set(&mut self, k: usize, v: f32) {
        if let Some(par) = M::PARAMS.get(k) {
            self.p[k] = par.clamp(v);
            self.resp = None;
            self.dirty = true;
        }
    }
    fn set_mode(&mut self, a: &Atom) -> bool {
        let k = match a {
            Atom::F(f) => Some(*f as usize).filter(|k| *k < M::MODES.len()),
            Atom::S(s) => M::MODES.iter().position(|m| m == s),
        };
        if let Some(k) = k {
            self.mode = k;
            self.resp = None;
            self.dirty = true;
        }
        k.is_some()
    }
    /// The creation arguments that make the box as it is now.
    fn args(&self) -> String {
        let mut s = M::NAME.to_string();
        for v in &self.p {
            s += &format!(" {}", (v * 1000.0).round() / 1000.0);
        }
        if let Some(m) = M::MODES.get(self.mode) {
            s += &format!(" {m}");
        }
        s
    }

    /// The plot's rectangle: x0, y0, x1, y1.
    fn plot(&self) -> (usize, usize, usize, usize) {
        (2, self.rows[1].0, self.pw - 2, self.rows[1].1)
    }

    fn render(&mut self) {
        let (w, h) = match self.vp {
            Some((w, h)) => (w.max(80) as usize, h.max(60) as usize),
            None => (BW as usize, BH as usize),
        };
        (self.pw, self.ph) = (w, h);
        self.px.clear();
        self.px.resize(w * h, 0);
        let sc = (h / 100).max(1);
        let row = 5 * sc + 8;
        self.rows = [(0, row), (row, h - row), (h - row, h)];
        // the modes: tabs across the top (smaller letters if they don't fit)
        self.tabs.clear();
        if !M::MODES.is_empty() {
            let gap = 3 * sc + 4;
            let mut s = sc;
            while s > 1 && M::MODES.iter().map(|m| tw(m, s) + gap).sum::<usize>() > w - 4 {
                s -= 1;
            }
            let mut x = 4;
            for (k, m) in M::MODES.iter().enumerate() {
                let t = tw(m, s);
                let on = k == self.mode;
                if on {
                    self.rect(x - 2, 2, x + t + 2, row - 2, 0xd8d8d8, true);
                }
                self.text(x, (row - 5 * s) / 2, s, m, if on { 0 } else { 0x9a9a9a });
                self.tabs.push((x - 2, x + t + 2));
                x += t + gap;
            }
        } else {
            self.text(4, (row - 5 * sc) / 2, sc, M::NAME, 0x9a9a9a);
        }
        // the plot: grid, the response, the handle
        let (x0, y0, x1, y1) = self.plot();
        let fx = |f: f32| x0 as f32 + (f / 20.0).ln() / 1000f32.ln() * (x1 - x0) as f32;
        let dy = |db: f32| y0 as f32 + (DB_TOP - db) / (DB_TOP - DB_BOT) * (y1 - y0) as f32;
        for f in [100.0, 1000.0, 10000.0] {
            let x = fx(f) as usize;
            self.rect(x, y0, x + 1, y1, 0x202020, true);
        }
        for db in [12.0, -12.0, -24.0, -36.0] {
            let y = dy(db) as usize;
            self.rect(x0, y, x1, y + 1, 0x181818, true);
        }
        let y = dy(0.0) as usize;
        self.rect(x0, y, x1, y + 1, 0x343434, true);
        self.shown = self.live;
        if self.resp.is_none() {
            let mut p: Vec<f32> = self.p.clone();
            if let Some(v) = self.live {
                p[0] = v;
            }
            self.resp = Some(measure::<M>(&p, self.mode, self.sr));
        }
        if let Some((db, bin)) = &self.resp {
            let mut last: Option<usize> = None;
            let ys: Vec<usize> = (x0..x1)
                .map(|x| {
                    let f = 20.0 * 1000f32.powf((x - x0) as f32 / (x1 - x0) as f32);
                    let k = f / bin;
                    let i = (k as usize).min(db.len() - 2);
                    let t = (k - i as f32).clamp(0.0, 1.0);
                    let v = db[i] * (1.0 - t) + db[i + 1] * t;
                    (dy(v.clamp(DB_BOT - 6.0, DB_TOP + 6.0)).max(y0 as f32) as usize).min(y1 - 1)
                })
                .collect();
            for (i, &y) in ys.iter().enumerate() {
                let x = x0 + i;
                for yy in y..y1 {
                    self.px[yy * w + x] = 0x1e1e1e;
                }
                let (a, b) = match last {
                    Some(l) => (l.min(y), l.max(y)),
                    None => (y, y),
                };
                for yy in a..=b {
                    self.px[yy * w + x] = 0xd8d8d8;
                }
                last = Some(y);
            }
        }
        // the handle: params 0 (x) and 1 (y)
        if M::PARAMS.len() >= 2 {
            // at the cutoff param 0 gives (as played by inlet 1, if it is)
            let hx = fx(M::hz(self.live.unwrap_or(self.p[0])).clamp(20.0, 20000.0));
            let hy = y1 as f32 - M::PARAMS[1].norm(self.p[1]) * (y1 - y0) as f32;
            let r = 3 * sc + 1;
            let (hx, hy) = (hx as usize, (hy as usize).clamp(y0 + r, y1 - r - 1));
            let hx = hx.clamp(x0 + r, x1 - r - 1);
            self.rect(hx - r, hy - r, hx + r + 1, hy + r + 1, 0xffffff, false);
            self.rect(hx - 1, hy - 1, hx + 2, hy + 2, 0xffffff, true);
        }
        // the params along the bottom
        self.reads.clear();
        let items: Vec<String> = M::PARAMS
            .iter()
            .zip(&self.p)
            .enumerate()
            .map(|(k, (par, v))| format!("{} {}", par.name, fmt(if k == 0 { self.live.unwrap_or(*v) } else { *v })))
            .collect();
        let (ry0, ry1) = self.rows[2];
        let mut s = sc;
        while s > 1 && items.iter().map(|t| tw(t, s) + 8 * s).sum::<usize>() > w - 4 {
            s -= 1;
        }
        let mut x = 4;
        for (k, t) in items.iter().enumerate() {
            // bright: being dragged, or played by inlet 1
            let col = if matches!(self.drag, Some(Drag::Param(j, ..)) if j == k) || (k == 0 && self.live.is_some()) { 0xffffff } else { 0x9a9a9a };
            self.text(x, ry0 + (ry1 - ry0 - 5 * s) / 2, s, t, col);
            self.reads.push((x.saturating_sub(3), x + tw(t, s) + 3));
            x += tw(t, s) + 8 * s.max(1);
        }
        self.rect(0, 0, w, h, 0x5a5a5a, false);
        self.serial += 1;
        self.dirty = false;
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
            let g = glyph(ch);
            for (r, bits) in g.iter().enumerate() {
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

    /// The handle to (x, y) in view pixels.
    fn handle_to(&mut self, x: f32, y: f32) {
        let (x0, y0, x1, y1) = self.plot();
        let tx = ((x - x0 as f32) / (x1 - x0) as f32).clamp(0.0, 1.0);
        let ty = (y1 as f32 - y) / (y1 - y0) as f32;
        let (a, b) = (M::from_hz(20.0 * 1000f32.powf(tx)), M::PARAMS[1].at(ty));
        self.set(0, a);
        self.set(1, b);
    }
}

impl<M: Model> Piece for Filter<M> {
    const NAME: &'static str = M::NAME;
    const CATEGORY: &'static str = "audio";
    const ABOUT: &'static str = M::ABOUT;

    /// a low pass: flat, a small resonant bump, then the slope down
    fn icon() -> Option<Vec<u32>> {
        let n = ICON;
        let mut v = vec![0u32; n * n];
        let mut last: Option<usize> = None;
        for x in 0..n {
            // y in 0..1 (1 at the top): a 2-pole response with some resonance, on log axes
            let f = 10f32.powf((x as f32 / (n - 1) as f32) * 2.4 - 1.4);
            let (re, im) = (1.0 - f * f, f / 2.5);
            let db = -10.0 * (re * re + im * im).log10();
            let y = ((14.0 - db) / 40.0 * (n - 1) as f32).clamp(0.0, (n - 1) as f32) as usize;
            for yy in y..n {
                v[yy * n + x] = 0x404040;
            }
            let (a, b) = last.map_or((y, y), |l| (l.min(y), l.max(y)));
            for yy in a..=b {
                v[yy * n + x] = 0xffffff;
                if x + 1 < n {
                    v[yy * n + x + 1] = 0xffffff;
                }
            }
            last = Some(y);
        }
        Some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        assert!(M::PARAMS.len() <= 8);
        let mut f = Filter {
            m: M::new(),
            os: Os::new(),
            p: M::PARAMS.iter().map(|p| p.def).collect(),
            cur: M::PARAMS.iter().map(|p| p.def).collect(),
            mode: 0,
            sr: if cx.sr > 0.0 { cx.sr as f32 } else { 48000.0 },
            vp: None,
            px: Vec::new(),
            pw: 0,
            ph: 0,
            serial: 0,
            dirty: true,
            resp: None,
            drag: None,
            tabs: Vec::new(),
            reads: Vec::new(),
            rows: [(0, 0); 3],
            live: None,
            shown: None,
        };
        let mut k = 0;
        for a in args {
            match a {
                Atom::F(v) => {
                    if k >= M::PARAMS.len() {
                        return Err(format!("{}: {} params at most ({})", M::NAME, M::PARAMS.len(), M::PARAMS.iter().map(|p| p.name).collect::<Vec<_>>().join(" ")));
                    }
                    f.set(k, *v);
                    k += 1;
                }
                Atom::S(s) => {
                    if !f.set_mode(a) {
                        return Err(format!("{}: no mode {s} (modes: {})", M::NAME, M::MODES.join(" ")));
                    }
                }
            }
        }
        f.cur.clone_from(&f.p);
        f.m.reset();
        Ok(f)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 3, outlets: 1, sig_in: 2, sig_out: 1, tick: 0 }
    }

    fn msg(&mut self, inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let f0 = args.first().and_then(|a| a.f());
        if inlet == 2 {
            match (sel, f0) {
                ("float" | "list", Some(v)) => self.set(1, v),
                _ => o.error(&format!("{}: inlet 2 takes a number ({})", M::NAME, M::PARAMS.get(1).map_or("", |p| p.name))),
            }
            return;
        }
        if let Some(k) = M::PARAMS.iter().position(|p| p.name == sel) {
            match f0 {
                Some(v) => self.set(k, v),
                None => o.error(&format!("{}: {sel} needs a number", M::NAME)),
            }
            return;
        }
        match sel {
            "bang" => self.m.trigger(),
            "clear" | "reset" => {
                self.m.reset();
                self.os.clear();
            }
            "print" => {
                let s = self.args();
                o.post(&s)
            }
            "mode" => {
                if !args.first().is_some_and(|a| self.set_mode(a)) {
                    o.error(&format!("{}: modes: {}", M::NAME, M::MODES.join(" ")));
                }
            }
            s if M::MODES.contains(&s) => {
                self.set_mode(&Atom::S(s.to_string()));
            }
            _ => o.error(&format!(
                "{}: no method for '{sel}' (params: {}{}{})",
                M::NAME,
                M::PARAMS.iter().map(|p| p.name).collect::<Vec<_>>().join(" "),
                if M::MODES.is_empty() { "" } else { "; modes: " },
                M::MODES.join(" ")
            )),
        }
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        if sr > 0.0 && (sr as f32 - self.sr).abs() > 0.5 {
            self.sr = sr as f32;
            self.resp = None;
            self.dirty = true;
        }
    }

    fn perform(&mut self, ins: &[f32], outs: &mut [f32], n: usize, _o: &mut Out) {
        let (x, fm) = ins.split_at(n);
        let sri = self.sr * M::OS as f32;
        let a = 1.0 - (-1.0 / (0.005 * self.sr)).exp();
        let np = M::PARAMS.len();
        let mut pv = [0f32; 8];
        let f0 = M::PARAMS.first();
        let mut live = None;
        for i in 0..n {
            for k in 0..np {
                self.cur[k] += (self.p[k] - self.cur[k]) * a;
                pv[k] = self.cur[k];
            }
            if let (Some(par), Some(&m)) = (f0, fm.get(i)) {
                if m > 0.0 {
                    pv[0] = par.clamp(m);
                    live = Some(pv[0]);
                }
            }
            let y = if M::OS == 2 {
                let u = self.os.up(x[i]);
                let a = self.m.run(u[0], &pv[..np], self.mode, sri);
                let b = self.m.run(u[1], &pv[..np], self.mode, sri);
                self.os.down([a, b])
            } else {
                self.m.run(x[i], &pv[..np], self.mode, sri)
            };
            outs[i] = if y.is_finite() {
                y
            } else {
                // blown up: start again from silence
                self.m.reset();
                self.os.clear();
                0.0
            };
        }
        self.live = live;
    }

    fn view(&mut self) -> Option<View<'_>> {
        // inlet 1 moves param 0: the picture follows (past a small change)
        let moved = match (self.live, self.shown) {
            (Some(a), Some(b)) => (a / b - 1.0).abs() > 0.005,
            (a, b) => a.is_some() != b.is_some(),
        };
        if moved {
            self.resp = None;
            self.dirty = true;
        }
        if self.dirty || self.px.is_empty() {
            self.render();
        }
        Some(View { w: self.pw as u32, h: self.ph as u32, px: &self.px, serial: self.serial, bw: BW, bh: BH })
    }

    fn event(&mut self, ev: &Event) {
        let (x, y) = (ev.x, ev.y);
        let inrow = |r: (usize, usize)| y >= r.0 as f32 && y < r.1 as f32;
        let at = |v: &Vec<(usize, usize)>| v.iter().position(|&(a, b)| x >= a as f32 && x < b as f32);
        match ev.kind {
            EventKind::Down if ev.button == 1 => {
                if inrow(self.rows[0]) {
                    if let Some(k) = at(&self.tabs) {
                        self.set_mode(&Atom::F(k as f32));
                    }
                } else if inrow(self.rows[2]) {
                    if let Some(k) = at(&self.reads) {
                        self.drag = Some(Drag::Param(k, y, M::PARAMS[k].norm(self.p[k])));
                        self.dirty = true;
                    }
                } else if M::PARAMS.len() >= 2 {
                    self.drag = Some(Drag::Handle);
                    self.handle_to(x, y);
                }
            }
            EventKind::Move => match self.drag {
                Some(Drag::Handle) => self.handle_to(x, y),
                Some(Drag::Param(k, y0, t0)) => {
                    // 200 pixels up: the whole range
                    let t = t0 + (y0 - y) / 200.0;
                    self.set(k, M::PARAMS[k].at(t));
                }
                None => {}
            },
            EventKind::Up => {
                if self.drag.take().is_some() {
                    self.dirty = true;
                }
            }
            EventKind::Wheel => {
                // over a readout: that param; elsewhere param 1
                let k = if inrow(self.rows[2]) { at(&self.reads) } else { Some(1).filter(|&k| k < M::PARAMS.len()) };
                if let Some(k) = k {
                    let par = M::PARAMS[k];
                    let fine = if ev.mods & 1 != 0 { 0.002 } else { 0.02 };
                    self.set(k, par.at(par.norm(self.p[k]) - ev.dy.signum() * fine));
                }
            }
            EventKind::Viewport => {
                self.vp = (ev.x > 0.0 && ev.y > 0.0).then_some((ev.x as u32, ev.y as u32));
                self.dirty = true;
            }
            _ => {}
        }
    }
}
