//! The shared part of the ao.* pieces: models of analog oscillator cores, one class (and one
//! `.rpdp` file) each.  An oscillator crate writes a [`Model`] (its core, sample by sample)
//! and exports `Osc<ItsModel>`; this crate gives every one of them the same box:
//!
//! - inlet 0: the frequency as a signal (Hz: where it is above 0 it takes over from the set
//!   value; a float there sets it, as in Pd), and messages: `<param> v` (a param by name),
//!   `mode <name or number>` (or the mode's name alone), `bang` (hard sync now: back to the
//!   cycle's start; the Wien bridge is kicked instead), `clear` (the core to rest), `print`
//!   (posts the creation arguments that make the box as it is now)
//! - inlet 1: FM, a signal: exponential, 1 = an octave up (as 1 V/octave); cores with a
//!   linear input (the triangle core) mix in linear through-zero FM by their `lin`
//! - inlet 2: hard sync, a signal: each upward crossing of 0 restarts the cycle (where between
//!   the samples it crossed counts: outlet 1 of another ao is exact)
//! - outlet 0: the wave (about -1 .. 1)
//! - outlet 1: sync out: 0, and a small blip up through 0 at each cycle's start (for another
//!   ao's inlet 2: its value says where between the samples the cycle began)
//! - creation arguments: the params' values in order, and a mode's name anywhere
//!
//! Edges are band-limited: a core reports where between two samples a jump (a reset, a
//! comparator flipping, a sync) or a corner (a triangle's peak) happens and by how much,
//! and the box smooths each with a 2-sample polynomial step (polyBLEP / polyBLAMP).  The
//! core runs at twice the sample rate and comes down through a half-band filter, so high
//! notes don't fold back into the audio band (12 samples of latency for it all).
//!
//! A param named `drift` sets slow wandering of the pitch, as a warming analog core's.
//!
//! The box shows the wave as a scope (two cycles from a cycle's start: steady, as triggered)
//! -- what comes out while DSP runs, a fresh copy's wave when it doesn't.  Modes are tabs
//! across the top; the params' values along the bottom: drag one up / down, or wheel on it.
//! Drag in the scope: x = param 1, y = param 2 (the handle); the wheel there steps the
//! frequency by a semitone (Shift: a cent).

use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};
use std::collections::VecDeque;
use std::time::Instant;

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
    /// The frequency, 0.05 Hz (an LFO) .. 20 kHz.
    pub const fn freq(def: f32) -> Param {
        Param::new("freq", 0.05, 20000.0, def, true)
    }
    /// The pitch's slow wandering, 0 .. 1 (1: about +-10 cents).
    pub const fn drift(def: f32) -> Param {
        Param::new("drift", 0.0, 1.0, def, false)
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

/// An oscillator core.  `PARAMS[0]` is the frequency (Hz, `Param::freq`), played by inlet 0's
/// signal; `PARAMS[1]` and `PARAMS[2]` are the scope's handle.  At most 8 params.
pub trait Model: Clone + 'static {
    /// the class name (ao.something~)
    const NAME: &'static str;
    /// one line for the pieces manager
    const ABOUT: &'static str;
    const PARAMS: &'static [Param];
    /// the modes' names (outputs or variants); none: one mode
    const MODES: &'static [&'static str] = &[];
    /// samples to run a fresh copy before the scope shows it (a core that has to start up)
    const SETTLE: usize = 0;
    fn new() -> Self;
    /// To rest (and the cycle's start).
    fn reset(&mut self);
    /// One sample at rate `sr`: `f` the frequency (Hz, drift applied, before FM), `fm`
    /// inlet 1's signal, `sync` Some(d) if a hard sync came d samples (0..1) before this one,
    /// params `p` (as many as PARAMS), the mode.  Report jumps and corners of the wave
    /// between the last sample and this one, and cycle starts, to `e`; return the wave's
    /// value now, unsmoothed.
    fn step(&mut self, f: f32, fm: f32, sync: Option<f32>, p: &[f32], mode: usize, sr: f32, e: &mut Edges) -> f32;
    /// `bang`: true if the core does something of its own (else the box syncs it).
    fn trigger(&mut self) -> bool {
        false
    }
}

// ---------------------------------------------------------------- band-limited edges

/// What happened between the last sample and this one: corrections for the last sample
/// (still to go out) and this one, and where a cycle started.
#[derive(Clone, Copy, Default, Debug)]
pub struct Edges {
    pub before: f32,
    pub after: f32,
    /// a cycle began `d` samples before this one
    pub start: Option<f32>,
}

impl Edges {
    /// A jump of `h` that happened `d` samples (0..1) before this sample (polyBLEP).
    #[inline]
    pub fn step(&mut self, d: f32, h: f32) {
        if h != 0.0 {
            self.before += 0.5 * h * d * d;
            self.after -= 0.5 * h * (1.0 - d) * (1.0 - d);
        }
    }
    /// A corner `d` samples before this one: the slope changed by `m` per sample (polyBLAMP).
    #[inline]
    pub fn kink(&mut self, d: f32, m: f32) {
        if m != 0.0 {
            self.before += m * d * d * d / 6.0;
            let a = 1.0 - d;
            self.after += m * a * a * a / 6.0;
        }
    }
    #[inline]
    pub fn begin(&mut self, d: f32) {
        if self.start.is_none() {
            self.start = Some(d);
        }
    }
}

/// A point on a phase core's cycle where the wave jumps or turns a corner (`at`, 0..1);
/// `start`: a cycle starts there too (for sync out).
#[derive(Clone, Copy)]
pub struct Bp {
    pub at: f32,
    pub start: bool,
}

impl Bp {
    pub const fn at(at: f32) -> Bp {
        Bp { at, start: false }
    }
}

const EPS: f32 = 2e-6;

/// One sample of a phase core: phase `v` (0..1, the wrap a cycle start) moves `inc` (may be
/// negative: through zero), restarting at a hard sync.  `wave(v)` gives the wave and its
/// slope (per unit of phase) there; `bps` are the points (besides the wrap) where it jumps or
/// turns a corner.  Every jump and corner crossed goes to `e`, placed where it happened.
/// Returns the wave's value now.
pub fn phase_step(v: &mut f32, inc: f32, sync: Option<f32>, bps: &[Bp], wave: impl Fn(f32) -> (f32, f32), e: &mut Edges) -> f32 {
    let mut pos = 0.0f32;
    let mut ts = sync.map(|d| 1.0 - d.clamp(0.0, 1.0));
    let dir = if inc < 0.0 { -1.0 } else { 1.0 };
    for _ in 0..64 {
        if inc < 0.0 && *v <= 0.0 {
            *v += 1.0;
        }
        let rem = 1.0 - pos;
        // the next point crossed
        let mut t = f32::INFINITY;
        let mut hit: Option<Bp> = None;
        let wrap = Bp { at: if inc < 0.0 { 0.0 } else { 1.0 }, start: true };
        for b in bps.iter().chain(std::iter::once(&wrap)) {
            let tb = if inc > 0.0 && b.at > *v {
                (b.at - *v) / inc
            } else if inc < 0.0 && b.at < *v {
                (*v - b.at) / -inc
            } else {
                continue;
            };
            if tb < t {
                t = tb;
                hit = Some(*b);
            }
        }
        let mut sync_now = false;
        if let Some(s) = ts {
            let tt = (s - pos).max(0.0);
            if tt <= t {
                t = tt;
                sync_now = true;
            }
        }
        if t > rem {
            *v += inc * rem;
            break;
        }
        pos += t;
        let d = (1.0 - pos).clamp(0.0, 1.0);
        let (before, after) = if sync_now {
            ts = None;
            *v += inc * t;
            let before = wave(v.clamp(0.0, 1.0));
            *v = if inc < 0.0 { 1.0 } else { 0.0 };
            e.begin(d);
            (before, wave(*v + dir * EPS))
        } else {
            let b = hit.unwrap();
            let before = wave(b.at - dir * EPS);
            *v = if b.at >= 1.0 {
                0.0
            } else if b.at <= 0.0 {
                1.0
            } else {
                b.at
            };
            if b.start {
                e.begin(d);
            }
            (before, wave(*v + dir * EPS))
        };
        e.step(d, after.0 - before.0);
        e.kink(d, (after.1 - before.1) * inc);
    }
    if !(0.0..=1.0).contains(v) {
        *v = v.rem_euclid(1.0);
    }
    wave(*v).0
}

// ---------------------------------------------------------------- shared circuit parts

/// tanh, a rational approximation (exact at 0, flat from +-3)
#[inline]
pub fn tanh(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    x * (27.0 + x * x) / (27.0 + 9.0 * x * x)
}

/// d tanh / dx of [`tanh`]
#[inline]
pub fn dtanh(x: f32) -> f32 {
    if x.abs() >= 3.0 {
        return 0.0;
    }
    let (x2, den) = (x * x, 27.0 + 9.0 * x * x);
    ((27.0 + 3.0 * x2) * den - x * (27.0 + x2) * 18.0 * x) / (den * den)
}

/// Exponential FM: f up `fm` octaves.
#[inline]
pub fn expo(f: f32, fm: f32) -> f32 {
    f * fm.clamp(-12.0, 12.0).exp2()
}

/// A small fast random generator (xorshift), -1 .. 1.
#[derive(Clone)]
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Rng {
        Rng(seed | 1)
    }
    pub fn seeded() -> Rng {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0x9e37_79b9);
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        Rng::new(N.fetch_add(0x6d2b_79f5, Ordering::Relaxed) ^ t)
    }
    #[inline]
    pub fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// Slow wandering of the pitch: a random walk pulled back to the middle (Ornstein-Uhlenbeck,
/// about 2 s to forget), stepped once a block.  `cents` at drift 1: about +-10.
#[derive(Clone)]
struct Drift {
    x: f32,
    rng: Rng,
}

impl Drift {
    fn step(&mut self, dt: f32) {
        // dx = -theta x dt + sigma dW: stationary deviation sigma / sqrt(2 theta) = 1
        let theta = 0.5;
        let n = self.rng.next() * 1.732;
        self.x += -theta * self.x * dt + n * dt.sqrt();
        self.x = self.x.clamp(-3.5, 3.5);
    }
    fn ratio(&self, amount: f32) -> f32 {
        (amount * 10.0 * self.x / 1200.0).exp2()
    }
}

// ---------------------------------------------------------------- 2x down

const TAPS: usize = 47;
/// the delay of the way down, in base samples (half the FIR's, plus the edges' sample at 2x)
const LAT: u64 = 12;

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
        let sinc = if n == 0.0 { 2.0 * fc } else { (2.0 * std::f32::consts::PI * fc * n).sin() / (std::f32::consts::PI * n) };
        let r = n / m;
        *v = sinc * i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0(beta);
    }
    let s: f32 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= s);
    h
}

/// From twice the rate down to the base rate: filtered, every other sample.
#[derive(Clone)]
struct Down {
    h: [f32; TAPS],
    /// doubled ring: a window is always one slice
    buf: [f32; 2 * TAPS],
    i: usize,
}

impl Down {
    fn new() -> Down {
        Down { h: halfband(), buf: [0.0; 2 * TAPS], i: 0 }
    }
    fn clear(&mut self) {
        self.buf = [0.0; 2 * TAPS];
    }
    #[inline]
    fn run(&mut self, y: [f32; 2]) -> f32 {
        for v in y {
            self.i = (self.i + 1) % TAPS;
            self.buf[self.i] = v;
            self.buf[self.i + TAPS] = v;
        }
        let w = &self.buf[self.i + 1..self.i + 1 + TAPS];
        // w[TAPS - 1] is the newest; the filter is symmetric
        self.h.iter().zip(w).map(|(h, v)| h * v).sum()
    }
}

// ---------------------------------------------------------------- the running core

/// A core with what goes around it: twice the rate, the smoothing of edges (one sample
/// late) and the way down, sync in and out, drift.
#[derive(Clone)]
struct Runner<M: Model> {
    m: M,
    /// the last sample (at 2x), still to be corrected and sent; sync out's likewise
    yp: f32,
    sp: f32,
    /// inlet 1 and 2 last sample
    fmp: f32,
    sx: f32,
    down: Down,
    drift: Drift,
    bang: bool,
}

impl<M: Model> Runner<M> {
    fn new(seed: Option<u32>) -> Self {
        let mut m = M::new();
        m.reset();
        Runner { m, yp: 0.0, sp: 0.0, fmp: 0.0, sx: 0.0, down: Down::new(), drift: Drift { x: 0.0, rng: seed.map_or_else(Rng::seeded, Rng::new) }, bang: false }
    }
    fn reset(&mut self) {
        self.m.reset();
        self.yp = 0.0;
        self.sp = 0.0;
        self.down.clear();
    }
    /// One sample: the wave, sync out, and whether a cycle started (in the core: the wave
    /// shows it LAT samples later).
    #[inline]
    fn tick(&mut self, f: f32, fm: f32, sx: f32, p: &[f32], mode: usize, sr: f32, ratio: f32) -> (f32, f32, bool) {
        // an upward crossing of 0: where it was between the samples, by a straight line;
        // in which half (at 2x) it was
        let mut sync = [None, None];
        if self.sx <= 0.0 && sx > 0.0 {
            let d2 = 2.0 * (sx / (sx - self.sx)).clamp(0.0, 1.0);
            if d2 <= 1.0 {
                sync[1] = Some(d2);
            } else {
                sync[0] = Some(d2 - 1.0);
            }
        }
        self.sx = sx;
        if std::mem::take(&mut self.bang) {
            sync[0] = Some(1.0);
        }
        let mut o2 = [0.0; 2];
        let mut start: Option<f32> = None;
        for j in 0..2 {
            let fmj = self.fmp + (fm - self.fmp) * (j + 1) as f32 * 0.5;
            let mut e = Edges::default();
            let y = self.m.step(f * ratio, fmj, sync[j], p, mode, 2.0 * sr, &mut e);
            o2[j] = self.yp + e.before;
            self.yp = y + e.after;
            if let Some(d) = e.start {
                // in base samples before this one; the earliest counts
                let d = d * 0.5 + if j == 0 { 0.5 } else { 0.0 };
                start = Some(start.map_or(d, |s: f32| s.max(d)));
            }
        }
        self.fmp = fm;
        let out = self.down.run(o2);
        // sync out: 0, and at a cycle's start the line from the last sample to this one
        // crosses 0 where the cycle began
        let mut s = 0.0;
        if let Some(d) = start {
            let d = d.max(1e-4);
            if d >= 0.5 {
                self.sp = 1.0 - 1.0 / d;
                s = 1.0;
            } else {
                self.sp = -1.0;
                s = d / (1.0 - d);
            }
        }
        let so = self.sp;
        self.sp = s;
        if !out.is_finite() || !self.yp.is_finite() {
            // blown up: start again from rest
            self.reset();
            return (0.0, so, false);
        }
        (out, so, start.is_some())
    }
}

// ---------------------------------------------------------------- the scope's memory

const RING: usize = 8192;

/// The last RING samples out, and where cycles started in them: the scope's picture is
/// taken from there, starting at a cycle's start.
#[derive(Clone)]
struct Scope {
    ring: Vec<f32>,
    /// samples so far
    n: u64,
    /// cycle starts (sample numbers), the latest last
    starts: VecDeque<u64>,
    since: u64,
}

impl Scope {
    fn new() -> Scope {
        Scope { ring: vec![0.0; RING], n: 0, starts: VecDeque::new(), since: 0 }
    }
    #[inline]
    fn push(&mut self, y: f32, start_next: bool) {
        self.ring[(self.n % RING as u64) as usize] = y;
        self.n += 1;
        self.since += 1;
        if start_next {
            if self.starts.len() >= 128 {
                self.starts.pop_front();
            }
            self.starts.push_back(self.n + LAT);
        }
    }
    /// The picture: whole cycles from a start (at least 2, more until 48 samples), or, if
    /// a cycle is longer than the memory, the latest samples.
    fn shot(&self, sr: f32) -> Vec<f32> {
        let lo = self.n.saturating_sub(RING as u64);
        let starts: Vec<u64> = self.starts.iter().copied().filter(|&s| s >= lo && s <= self.n).collect();
        let (a, b) = if starts.len() >= 3 {
            let b = starts[starts.len() - 1];
            let mut k = starts.len() - 3;
            while k > 0 && b - starts[k] < 48 && b - starts[k - 1] <= RING as u64 {
                k -= 1;
            }
            (starts[k], b)
        } else {
            let len = (RING as u64).min((sr * 0.5) as u64).min(self.n);
            (self.n - len, self.n)
        };
        (a..b).map(|i| self.ring[(i % RING as u64) as usize]).collect()
    }
}

// ---------------------------------------------------------------- the box's letters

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

// ---------------------------------------------------------------- the box

/// the box's size in patch pixels
const BW: u32 = 240;
const BH: u32 = 140;
/// the scope's half height in wave units
const YR: f32 = 1.3;

enum Drag {
    /// the handle (params 1 and 2)
    Handle,
    /// param k by its readout: where the drag started (y) and its value then (0..1)
    Param(usize, f32, f32),
}

/// The box of model `M`: export it with `rpd_piece::export!(Osc<M>)`.
pub struct Osc<M: Model> {
    r: Runner<M>,
    scope: Scope,
    /// the params as set, and as they glide there (5 ms)
    p: Vec<f32>,
    cur: Vec<f32>,
    mode: usize,
    sr: f32,
    drift_k: Option<usize>,
    // ---- the view
    vp: Option<(u32, u32)>,
    px: Vec<u32>,
    pw: usize,
    ph: usize,
    serial: u64,
    dirty: bool,
    /// the wave the scope shows; `stale`: a fresh copy's wave is to be made again
    shot: Vec<f32>,
    stale: bool,
    /// the last block DSP ran
    ran: Option<Instant>,
    drag: Option<Drag>,
    tabs: Vec<(usize, usize)>,
    reads: Vec<(usize, usize)>,
    rows: [(usize, usize); 3],
    /// the frequency as inlet 0's signal plays it (last block), if it does
    live: Option<f32>,
}

impl<M: Model> Osc<M> {
    fn set(&mut self, k: usize, v: f32) {
        if let Some(par) = M::PARAMS.get(k) {
            self.p[k] = par.clamp(v);
            self.stale = true;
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
            self.stale = true;
            self.dirty = true;
        }
        k.is_some()
    }
    /// Params in order and a mode's name, as creation arguments are.
    fn apply(&mut self, args: &[Atom]) -> Result<(), String> {
        let mut k = 0;
        for a in args {
            match a {
                Atom::F(v) => {
                    if k >= M::PARAMS.len() {
                        return Err(format!("{}: {} params at most ({})", M::NAME, M::PARAMS.len(), M::PARAMS.iter().map(|p| p.name).collect::<Vec<_>>().join(" ")));
                    }
                    self.set(k, *v);
                    k += 1;
                }
                Atom::S(s) => {
                    if !self.set_mode(a) {
                        return Err(format!("{}: no mode {s} (modes: {})", M::NAME, M::MODES.join(" ")));
                    }
                }
            }
        }
        Ok(())
    }
    fn state(&self) -> Vec<Atom> {
        let mut v: Vec<Atom> = self.p.iter().map(|x| Atom::F((x * 1000.0).round() / 1000.0)).collect();
        if let Some(m) = M::MODES.get(self.mode) {
            v.push(Atom::S(m.to_string()));
        }
        v
    }
    /// The creation arguments that make the box as it is now.
    fn args(&self) -> String {
        let mut s = M::NAME.to_string();
        for a in self.state() {
            s += &format!(" {a}");
        }
        s
    }

    /// A fresh copy's wave at the params as set (shown while DSP is off).
    fn preview(&mut self) {
        let mut r = Runner::<M>::new(Some(1));
        let mut sc = Scope::new();
        let p = self.p.clone();
        let f = self.p[0];
        let sr = self.sr;
        for _ in 0..M::SETTLE {
            r.tick(f, 0.0, 0.0, &p, self.mode, sr, 1.0);
        }
        // until 3 cycles (and 48 samples) have gone by, or a second
        let mut n = 0;
        while n < sr as usize {
            let (y, _, st) = r.tick(f, 0.0, 0.0, &p, self.mode, sr, 1.0);
            sc.push(y, st);
            n += 1;
            let k = sc.starts.len();
            if k >= 3 && (sc.starts[k - 1] - sc.starts[k - 3] >= 48 || k >= 100) {
                break;
            }
        }
        self.shot = sc.shot(sr);
        self.stale = false;
        self.dirty = true;
    }

    /// The scope's rectangle: x0, y0, x1, y1.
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
        // the scope: 0 and +-1, the wave
        let (x0, y0, x1, y1) = self.plot();
        let yc = (y0 + y1) as f32 / 2.0;
        let ys = (y1 - y0) as f32 / 2.0 / YR;
        let wy = |v: f32| ((yc - v.clamp(-YR, YR) * ys) as usize).clamp(y0, y1 - 1);
        let (a, b) = (wy(1.0), wy(-1.0));
        self.rect(x0, a, x1, a + 1, 0x181818, true);
        self.rect(x0, b, x1, b + 1, 0x181818, true);
        let z = wy(0.0);
        self.rect(x0, z, x1, z + 1, 0x343434, true);
        if self.shot.len() >= 2 {
            let n = self.shot.len();
            let mut last: Option<usize> = None;
            for x in x0..x1 {
                let t = (x - x0) as f32 / (x1 - x0 - 1).max(1) as f32 * (n - 1) as f32;
                let i = (t as usize).min(n - 2);
                let f = t - i as f32;
                let v = self.shot[i] * (1.0 - f) + self.shot[i + 1] * f;
                let y = wy(v);
                let (lo, hi) = last.map_or((y, y), |l| (l.min(y), l.max(y)));
                for yy in lo..=hi {
                    self.px[yy * w + x] = 0xd8d8d8;
                }
                last = Some(y);
            }
        }
        // the handle: params 1 (x) and 2 (y)
        if M::PARAMS.len() >= 2 {
            let hx = x0 as f32 + M::PARAMS[1].norm(self.p[1]) * (x1 - x0) as f32;
            let hy = if M::PARAMS.len() >= 3 { y1 as f32 - M::PARAMS[2].norm(self.p[2]) * (y1 - y0) as f32 } else { yc };
            let r = 3 * sc + 1;
            let hx = (hx as usize).clamp(x0 + r, x1 - r - 1);
            let hy = (hy as usize).clamp(y0 + r, y1 - r - 1);
            self.rect(hx - r, hy - r, hx + r + 1, hy + r + 1, 0x707070, false);
            self.rect(hx - 1, hy - 1, hx + 2, hy + 2, 0x707070, true);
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
        // still too wide: shorter names (freq -> fre ...)
        let items: Vec<String> = if items.iter().map(|t| tw(t, s) + 8 * s).sum::<usize>() > w - 4 {
            M::PARAMS
                .iter()
                .zip(&self.p)
                .enumerate()
                .map(|(k, (par, v))| format!("{} {}", &par.name[..par.name.len().min(2)], fmt(if k == 0 { self.live.unwrap_or(*v) } else { *v })))
                .collect()
        } else {
            items
        };
        let mut x = 4;
        for (k, t) in items.iter().enumerate() {
            // bright: being dragged, or played by inlet 0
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
        let tx = (x - x0 as f32) / (x1 - x0) as f32;
        let ty = (y1 as f32 - y) / (y1 - y0) as f32;
        self.set(1, M::PARAMS[1].at(tx));
        if M::PARAMS.len() >= 3 {
            self.set(2, M::PARAMS[2].at(ty));
        }
    }

    fn running(&self) -> bool {
        self.ran.is_some_and(|t| t.elapsed().as_secs_f32() < 0.25)
    }
}

impl<M: Model> Piece for Osc<M> {
    const NAME: &'static str = M::NAME;
    const CATEGORY: &'static str = "audio";
    const ABOUT: &'static str = M::ABOUT;

    /// a sawtooth: two ramps and their resets
    fn icon() -> Option<Vec<u32>> {
        let n = ICON;
        let mut v = vec![0u32; n * n];
        let (top, bot) = (7usize, n - 8);
        let per = (n - 4) / 2;
        let mut last: Option<usize> = None;
        for x in 2..n - 2 {
            let ph = ((x - 2) % per) as f32 / (per - 1) as f32;
            let y = bot - ((bot - top) as f32 * ph) as usize;
            for yy in y..n - 4 {
                v[yy * n + x] = 0x303030;
            }
            let (a, b) = last.map_or((y, y), |l| (l.min(y), l.max(y)));
            for yy in a..=b {
                v[yy * n + x] = 0xffffff;
                v[yy * n + x + 1] = 0xffffff;
            }
            last = Some(y);
        }
        Some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        assert!(M::PARAMS.len() <= 8);
        let mut o = Osc {
            r: Runner::new(None),
            scope: Scope::new(),
            p: M::PARAMS.iter().map(|p| p.def).collect(),
            cur: M::PARAMS.iter().map(|p| p.def).collect(),
            mode: 0,
            sr: if cx.sr > 0.0 { cx.sr as f32 } else { 48000.0 },
            drift_k: M::PARAMS.iter().position(|p| p.name == "drift"),
            vp: None,
            px: Vec::new(),
            pw: 0,
            ph: 0,
            serial: 0,
            dirty: true,
            shot: Vec::new(),
            stale: true,
            ran: None,
            drag: None,
            tabs: Vec::new(),
            reads: Vec::new(),
            rows: [(0, 0); 3],
            live: None,
        };
        o.apply(args)?;
        o.cur.clone_from(&o.p);
        Ok(o)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 3, outlets: 2, sig_in: 3, sig_out: 2, tick: 0 }
    }

    fn msg(&mut self, inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let f0 = args.first().and_then(|a| a.f());
        if inlet > 0 {
            o.error(&format!("{}: inlet {inlet} takes a signal ({})", M::NAME, if inlet == 1 { "FM" } else { "sync" }));
            return;
        }
        if sel == "float" {
            if let Some(v) = f0 {
                self.set(0, v);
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
            "bang" => {
                if !self.r.m.trigger() {
                    self.r.bang = true;
                }
            }
            "clear" | "reset" => self.r.reset(),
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
            self.stale = true;
            self.dirty = true;
        }
    }

    fn perform(&mut self, ins: &[f32], outs: &mut [f32], n: usize, _o: &mut Out) {
        let (fin, rest) = ins.split_at(n);
        let (fm, sx) = rest.split_at(n);
        let (out, sout) = outs.split_at_mut(n);
        let sr = self.sr;
        let a = 1.0 - (-1.0 / (0.005 * sr)).exp();
        let np = M::PARAMS.len();
        let mut pv = [0f32; 8];
        self.r.drift.step(n as f32 / sr);
        let ratio = self.drift_k.map_or(1.0, |k| self.r.drift.ratio(self.p[k]));
        let mut live = None;
        for i in 0..n {
            for k in 0..np {
                self.cur[k] += (self.p[k] - self.cur[k]) * a;
                pv[k] = self.cur[k];
            }
            let f = if fin[i] > 0.0 {
                let v = fin[i].min(0.49 * sr);
                live = Some(v);
                v
            } else {
                pv[0]
            };
            let (y, s, st) = self.r.tick(f, fm[i], sx[i], &pv[..np], self.mode, sr, ratio);
            out[i] = y;
            sout[i] = s;
            self.scope.push(y, st);
        }
        if live.is_some() != self.live.is_some() || live.zip(self.live).is_some_and(|(a, b)| (a / b - 1.0).abs() > 0.005) {
            self.dirty = true;
        }
        self.live = live;
        self.ran = Some(Instant::now());
        // a new picture, 25 a second
        if self.scope.since as f32 >= sr / 25.0 {
            self.scope.since = 0;
            self.shot = self.scope.shot(sr);
            self.dirty = true;
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        if self.stale && !self.running() {
            self.preview();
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
                if inrow(self.rows[2]) {
                    // over a readout: that param
                    if let Some(k) = at(&self.reads) {
                        let par = M::PARAMS[k];
                        let fine = if ev.mods & 1 != 0 { 0.002 } else { 0.02 };
                        self.set(k, par.at(par.norm(self.p[k]) - ev.dy.signum() * fine));
                    }
                } else {
                    // elsewhere: the frequency by a semitone (Shift: a cent)
                    let st = if ev.mods & 1 != 0 { 0.01 } else { 1.0 };
                    let v = self.p[0] * (-ev.dy.signum() * st / 12.0).exp2();
                    self.set(0, v);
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
        if self.apply(state).is_ok() {
            self.cur.clone_from(&self.p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A naive saw through phase_step: the smoothed edges land between the samples.
    #[test]
    fn saw_edges() {
        let mut v = 0.0;
        let inc = 0.3;
        let mut prev = 0.0;
        let mut outs = vec![];
        for _ in 0..20 {
            let mut e = Edges::default();
            let y = phase_step(&mut v, inc, None, &[], |v| (2.0 * v - 1.0, 2.0), &mut e);
            outs.push(prev + e.before);
            prev = y + e.after;
        }
        // mean of a band-limited saw is about 0
        let m: f32 = outs[4..].iter().sum::<f32>() / (outs.len() - 4) as f32;
        assert!(m.abs() < 0.2, "{m} {outs:?}");
    }
}
