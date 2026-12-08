//! [pll~]: a phase-locked loop, built like the CD4046 (and its 74HC4046 child): the input
//! squared up by a self-biasing amplifier, a phase comparator, a passive loop filter, a
//! linear VCO, and dividers in the loop.  It locks a square wave onto whatever comes in:
//! a pitch tracker, a frequency multiplier (÷N in the feedback: the VCO runs N times the
//! input), a ratio harmonizer (÷M on the input too: N/M times), and -- with a slow or badly
//! damped loop -- a thing that hunts, slides and warbles around the note.
//!
//! Comparators (the mode; a message of the name, or `mode name`):
//! - `xor` -- PC1, exclusive OR: locks 90° apart, the ripple at twice the frequency
//!   colours the VCO; it can lock onto harmonics, and with no input it rests mid range
//! - `pfd` -- PC2, the edge-triggered phase-frequency detector with the three-state
//!   output: locks in phase, never on a harmonic, and holds still once locked (the
//!   filter capacitor just sits); with no input it sinks to `lo`
//! - `sr` -- PC3 (74HC4046), a set-reset flip-flop: the input's edge sets it, the loop's
//!   resets it; locks 180° apart over the whole range
//!
//! Parameters (messages by name; creation arguments after the mode, in this order):
//! - `lo`, `hi` -- the VCO's range in Hz (the 4046's fmin and fmax; it is linear between)
//! - `time` -- the loop filter's time constant, ms ((R3 + R4) C2)
//! - `damp` -- 0 .. 1: R4's share (the lag-lead's zero): 0 = a plain lag, slow loops ring
//! - `div` -- N, the divider from the VCO back to the comparator (the VCO runs N x)
//! - `ref` -- M, the divider on the input (the VCO runs N / M x)
//!
//! Also `hold 1` (the filter capacitor is disconnected: the VCO stays where it is),
//! `hold 0`, `reset` (the capacitor to half), `print` (the arguments that make the box).
//!
//! - inlet 0: the signal to lock to (any wave: it is squared, DC blocked, small hysteresis)
//! - outlet 0: the VCO's square (band limited); outlet 1: the VCO's frequency, Hz (the
//!   loop's VCO-in: a pitch tracker); outlet 2: the comparator's output, -1 .. 1 (0 when
//!   PC2 is off); outlet 3: lock, 0 or 1 (the loop's period matches the input's)
//!
//! The box draws the VCO's frequency over the last seconds (log scale, lo .. hi) against
//! the frequency it should be at (grey dots), the comparators above and the values below:
//! drag a value up / down, or in the plot: across for time, up / down for damp.

use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};

pub const MODES: &[(&str, &str)] = &[("xor", "XOR"), ("pfd", "PFD"), ("sr", "SR")];

/// name, label, min, max, default, log scale, whole numbers
pub struct Param {
    pub name: &'static str,
    label: &'static str,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    log: bool,
    int: bool,
}

pub const PARAMS: &[Param] = &[
    Param { name: "lo", label: "LO", min: 1.0, max: 20000.0, def: 50.0, log: true, int: false },
    Param { name: "hi", label: "HI", min: 1.0, max: 20000.0, def: 2000.0, log: true, int: false },
    Param { name: "time", label: "TIME", min: 0.05, max: 5000.0, def: 20.0, log: true, int: false },
    Param { name: "damp", label: "DAMP", min: 0.0, max: 1.0, def: 0.2, log: false, int: false },
    Param { name: "div", label: "DIV", min: 1.0, max: 64.0, def: 1.0, log: false, int: true },
    Param { name: "ref", label: "REF", min: 1.0, max: 64.0, def: 1.0, log: false, int: true },
];
const LO: usize = 0;
const HI: usize = 1;
const TIME: usize = 2;
const DAMP: usize = 3;
const DIV: usize = 4;
const REF: usize = 5;

impl Param {
    pub fn clamp(&self, v: f32) -> f32 {
        if v.is_nan() {
            return self.def;
        }
        let v = v.clamp(self.min, self.max);
        if self.int {
            v.round()
        } else {
            v
        }
    }
    fn norm(&self, v: f32) -> f32 {
        if self.log {
            ((v / self.min).ln() / (self.max / self.min).ln()).clamp(0.0, 1.0)
        } else {
            ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
        }
    }
    fn at(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        self.clamp(if self.log { self.min * (self.max / self.min).powf(t) } else { self.min + (self.max - self.min) * t })
    }
}

/// What the comparator does to the filter: drive it high, low, or let go (PC2's third state).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Drive {
    High,
    Low,
    Off,
}

/// The loop, sample by sample: what the box runs (and tests use).
#[derive(Clone)]
pub struct Pll {
    pub mode: usize,
    pub p: [f32; 6],
    pub hold: bool,
    sr: f64,
    // the input amplifier: DC block, then a Schmitt trigger
    hx: f32,
    hy: f32,
    sq: bool,
    // the input divider (÷M) and its output
    rcnt: u32,
    rsig: bool,
    // the VCO: phase in VCO cycles, 0 .. N (the ÷N divider's count and the cycle in one)
    psi: f64,
    comp: bool,
    // PC2's flip-flops, PC3's
    up: bool,
    dn: bool,
    q: bool,
    // the filter capacitor, and the VCO's control voltage this sample (0 .. 1)
    vc: f64,
    vin: f64,
    // the square's band limiting: the sample held back one
    held: f32,
    // lock: sample clock, the divided input's and the loop's rising edges and periods
    now: f64,
    rlast: f64,
    rper: f64,
    clast: f64,
    cper: f64,
    good: bool,
    lock_s: f32,
    pub locked: bool,
}

/// One sample's outputs.
pub struct Frame {
    pub out: f32,
    pub freq: f32,
    pub pc: f32,
    pub lock: f32,
}

impl Pll {
    pub fn new(sr: f64) -> Pll {
        Pll {
            mode: 1,
            p: std::array::from_fn(|i| PARAMS[i].def),
            hold: false,
            sr: if sr > 0.0 { sr } else { 48000.0 },
            hx: 0.0,
            hy: 0.0,
            sq: false,
            rcnt: 0,
            rsig: false,
            psi: 0.0,
            comp: true,
            up: false,
            dn: false,
            q: false,
            vc: 0.5,
            vin: 0.5,
            held: 0.0,
            now: 0.0,
            rlast: -1e9,
            rper: 0.0,
            clast: -1e9,
            cper: 0.0,
            good: false,
            lock_s: 0.0,
            locked: false,
        }
    }
    pub fn set_sr(&mut self, sr: f64) {
        if sr > 0.0 {
            self.sr = sr;
        }
    }
    pub fn set(&mut self, k: usize, v: f32) {
        self.p[k] = PARAMS[k].clamp(v);
        if k == DIV {
            self.psi %= self.p[DIV] as f64;
        }
        if k == REF {
            self.rcnt %= self.p[REF] as u32;
        }
    }
    /// The capacitor to half, the flip-flops cleared.
    pub fn reset(&mut self) {
        self.vc = 0.5;
        self.vin = 0.5;
        self.up = false;
        self.dn = false;
        self.q = false;
    }
    /// The VCO's range, low first.
    fn range(&self) -> (f64, f64) {
        let (a, b) = (self.p[LO] as f64, self.p[HI] as f64);
        let ny = self.sr * 0.45;
        (a.min(b).min(ny), a.max(b).min(ny))
    }
    /// The VCO's frequency at control voltage `v`.
    pub fn vco(&self, v: f64) -> f64 {
        let (a, b) = self.range();
        a + (b - a) * v.clamp(0.0, 1.0)
    }
    /// The frequency the loop is heading for: N / M times the input's (0: no input).
    pub fn target(&self) -> f32 {
        if self.rper > 0.0 && self.now - self.rlast < 3.0 * self.rper {
            (self.p[DIV] as f64 * self.sr / self.rper) as f32
        } else {
            0.0
        }
    }

    fn drive(&self) -> Drive {
        let b = match self.mode {
            0 => self.rsig ^ self.comp,
            1 => {
                return if self.up {
                    Drive::High
                } else if self.dn {
                    Drive::Low
                } else {
                    Drive::Off
                }
            }
            _ => self.q,
        };
        if b {
            Drive::High
        } else {
            Drive::Low
        }
    }

    /// An edge of the divided input (rising or falling) at time `t`.
    fn ref_edge(&mut self, rising: bool, t: f64) {
        if rising {
            if self.rper == 0.0 || t - self.rlast < 4.0 * self.rper {
                self.rper = t - self.rlast;
            } else {
                // after a gap: start measuring again
                self.rper = 0.0;
            }
            self.rlast = t;
            self.up_edge(true);
        }
    }
    /// A rising edge of the input (`sig`) or the loop (comp) into PC2 / PC3.
    fn up_edge(&mut self, sig: bool) {
        match (sig, self.mode) {
            (true, 1) => {
                if self.dn {
                    self.dn = false
                } else {
                    self.up = true
                }
            }
            (false, 1) => {
                if self.up {
                    self.up = false
                } else {
                    self.dn = true
                }
            }
            (true, 2) => self.q = true,
            (false, 2) => self.q = false,
            _ => {}
        }
    }

    /// One sample in; the VCO's square, its frequency, the comparator, lock.
    pub fn tick(&mut self, x: f32) -> Frame {
        let sr = self.sr;
        let n = self.p[DIV] as f64;
        let m = self.p[REF] as u32;
        // the input amplifier: DC blocked (10 Hz), squared with a little hysteresis
        let r = 1.0 - (std::f32::consts::TAU * 10.0 / sr as f32);
        let y = x - self.hx + r * self.hy;
        self.hx = x;
        let y0 = self.hy;
        self.hy = if y.is_finite() { y } else { 0.0 };
        const HYST: f32 = 0.002;
        let mut ref_ev: Option<(f64, bool)> = None;
        if !self.sq && y > HYST {
            self.sq = true;
            ref_ev = Some((((HYST - y0) / (y - y0)).clamp(0.0, 1.0) as f64, true));
        } else if self.sq && y < -HYST {
            self.sq = false;
            ref_ev = Some((((-HYST - y0) / (y - y0)).clamp(0.0, 1.0) as f64, false));
        }

        // the VCO runs at the control voltage the loop filter gave it
        let f = self.vco(self.vin);
        let inc = (f / sr).min(0.49);
        let tau = (self.p[TIME] as f64 * 0.001 * sr).max(0.01);
        let damp = self.p[DAMP] as f64;
        let mut level = if self.psi.fract() < 0.5 { 1.0f32 } else { -1.0 };
        let mut held = self.held;
        let mut cur = 0.0f32;
        let (mut vin_acc, mut pc_acc) = (0.0f64, 0.0f64);
        let mut t = 0.0f64;
        loop {
            // the next VCO edge (a half cycle boundary), the input's edge, or the sample's end
            let b = ((self.psi * 2.0).floor() + 1.0) / 2.0;
            let tv = if inc > 0.0 { t + (b - self.psi) / inc } else { 2.0 };
            let tr = ref_ev.map(|(p, _)| p).filter(|&p| p >= t).unwrap_or(2.0);
            let next = tv.min(tr).min(1.0);
            // the filter over [t, next) with the comparator as it is
            let dt = next - t;
            if dt > 0.0 {
                let d = if self.hold { Drive::Off } else { self.drive() };
                let ctrl = match d {
                    Drive::Off => self.vc,
                    _ => {
                        let v = if d == Drive::High { 1.0 } else { 0.0 };
                        self.vc += (v - self.vc) * (1.0 - (-dt / tau).exp());
                        self.vc + (v - self.vc) * damp
                    }
                };
                vin_acc += ctrl * dt;
                pc_acc += dt * match d {
                    Drive::High => 1.0,
                    Drive::Low => -1.0,
                    Drive::Off => 0.0,
                };
                self.psi += inc * dt;
            }
            t = next;
            if next >= 1.0 {
                break;
            }
            if tr <= tv {
                // the input's edge, through the ÷M divider
                let (_, rising) = ref_ev.take().unwrap();
                let at = self.now + t;
                if m <= 1 {
                    self.rsig = rising;
                    self.ref_edge(rising, at);
                } else if rising {
                    self.rcnt = (self.rcnt + 1) % m;
                    let s = self.rcnt < m.div_ceil(2);
                    if s != self.rsig {
                        self.rsig = s;
                        self.ref_edge(s, at);
                    }
                }
            } else {
                // a VCO edge: the square steps (smoothed across the two samples around it)
                self.psi = b;
                let hgt = if b.fract() == 0.0 { 2.0 } else { -2.0 };
                level += hgt;
                let p = t as f32;
                held += hgt / 2.0 * (1.0 - p) * (1.0 - p);
                cur -= hgt / 2.0 * p * p;
                // the ÷N divider: its output falls half way, rises at the wrap
                if b >= n {
                    self.psi = 0.0;
                    self.comp = true;
                    let at = self.now + t;
                    self.cper = at - self.clast;
                    self.clast = at;
                    self.good = self.rper > 0.0 && (self.cper / self.rper - 1.0).abs() < 0.01;
                    self.up_edge(false);
                } else if (b - n / 2.0).abs() < 1e-9 {
                    self.comp = false;
                }
            }
        }
        if !self.vc.is_finite() {
            self.reset();
        }
        self.vin = vin_acc;
        let out = held;
        self.held = level + cur;

        // lock: the loop's period matches the input's, and the input is still there
        self.now += 1.0;
        let present = self.rper > 0.0 && self.now - self.rlast < 2.5 * self.rper;
        let want = if self.good && present { 1.0 } else { 0.0 };
        let k = 1.0 - (-1.0 / (0.03 * sr as f32)).exp();
        self.lock_s += (want - self.lock_s) * k;
        if self.lock_s > 0.7 {
            self.locked = true;
        } else if self.lock_s < 0.3 {
            self.locked = false;
        }
        Frame { out, freq: f as f32, pc: pc_acc as f32, lock: if self.locked { 1.0 } else { 0.0 } }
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
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'K' => [5, 6, 4, 6, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'V' => [5, 5, 5, 5, 2],
        'X' => [5, 5, 2, 5, 5],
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
        _ => [0; 5],
    }
}

fn tw(t: &str, sc: usize) -> usize {
    (t.chars().count() * 4).saturating_sub(1) * sc
}

/// A value, short: 1.2k, 440, 12.5, .80
fn fmt(v: f32) -> String {
    let a = v.abs();
    let s = if a >= 1000.0 {
        format!("{:.1}k", v / 1000.0)
    } else if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else if a >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    };
    s.replacen("0.", ".", if s.starts_with("0.") { 1 } else { 0 })
}

fn fmt_p(k: usize, v: f32) -> String {
    if PARAMS[k].int {
        format!("{}", v as i32)
    } else {
        fmt(v)
    }
}

const BW: u32 = 240;
const BH: u32 = 150;
/// the plot's history: columns, and the seconds they span
const HIST: usize = 240;
const SPAN: f32 = 3.0;

enum Drag {
    Plot,
    /// a value by its readout: which, where the drag started, its place (0..1) then
    Read(usize, f32, f32),
}

#[derive(Clone, Copy)]
struct Col {
    lo: f32,
    hi: f32,
    target: f32,
    lock: bool,
}

pub struct PllBox {
    pll: Pll,
    // the history: columns, newest at `head - 1`; the column being gathered
    hist: Vec<Col>,
    head: usize,
    acc: Col,
    acc_n: usize,
    // ---- the view
    vp: Option<(u32, u32)>,
    px: Vec<u32>,
    pw: usize,
    ph: usize,
    serial: u64,
    drag: Option<Drag>,
    tabs: Vec<(usize, usize)>,
    reads: Vec<(usize, usize)>,
    rows: [(usize, usize); 3],
    /// what the picture was drawn from (see `view`)
    drawn: u64,
}

const EMPTY: Col = Col { lo: f32::INFINITY, hi: 0.0, target: 0.0, lock: false };

impl PllBox {
    fn args(&self) -> String {
        let mut s = format!("pll~ {}", MODES[self.pll.mode].0);
        for (k, v) in self.pll.p.iter().enumerate() {
            s += &format!(" {}", if PARAMS[k].int { format!("{}", *v as i32) } else { format!("{}", (v * 1000.0).round() / 1000.0) });
        }
        s
    }
    fn apply(&mut self, args: &[Atom]) -> Result<(), String> {
        let mut nf = 0;
        for a in args {
            match a {
                Atom::S(s) => match mode_of(s) {
                    Some(k) => self.pll.mode = k,
                    None => return Err(format!("pll~: no comparator {s} (xor pfd sr)")),
                },
                Atom::F(v) => {
                    if nf >= PARAMS.len() {
                        return Err("pll~: arguments: comparator lo hi time damp div ref".into());
                    }
                    self.pll.set(nf, *v);
                    nf += 1;
                }
            }
        }
        Ok(())
    }
    fn plot(&self) -> (usize, usize, usize, usize) {
        (2, self.rows[1].0, self.pw - 2, self.rows[1].1)
    }
    /// The plot's frequency span: what the history holds (VCO and target), at least a fifth.
    fn span(&self) -> (f32, f32) {
        let (mut a, mut b) = (f32::INFINITY, 0f32);
        for c in &self.hist {
            if c.hi > 0.0 && c.lo.is_finite() {
                a = a.min(c.lo);
                b = b.max(c.hi);
            }
            if c.target > 0.0 {
                a = a.min(c.target);
                b = b.max(c.target);
            }
        }
        if b <= 0.0 {
            let (x, y) = self.pll.range();
            return (x.max(1.0) as f32, y.max(2.0) as f32);
        }
        let a = a.max(0.5);
        let mid = (a * b).sqrt();
        let half = (b / a).sqrt().max(1.5f32.sqrt()) * 1.08;
        (mid / half, mid * half)
    }
    /// A frequency's height in the plot (log, over `span`).
    fn fy(&self, f: f32, (a, b): (f32, f32)) -> f32 {
        let (_, y0, _, y1) = self.plot();
        let t = ((f.max(0.01) / a).ln() / (b / a).ln()).clamp(0.0, 1.0);
        y1 as f32 - 1.0 - t * (y1 - y0 - 2) as f32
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

    fn vline(&mut self, x: usize, ya: f32, yb: f32, col: u32) {
        let (a, b) = (ya.min(yb).max(0.0) as usize, yb.max(ya).max(0.0) as usize);
        for y in a..=b.min(self.ph.saturating_sub(1)) {
            if x < self.pw {
                self.px[y * self.pw + x] = col;
            }
        }
    }

    fn render(&mut self) {
        let (w, h) = match self.vp {
            Some((w, h)) => (w.max(120) as usize, h.max(60) as usize),
            None => (BW as usize, BH as usize),
        };
        (self.pw, self.ph) = (w, h);
        self.px.clear();
        self.px.resize(w * h, 0);
        let sc = (h / 120).max(1);
        let row = 5 * sc + 8;
        self.rows = [(0, row), (row, h - row), (h - row, h)];
        // the comparators, and the lock light at the right
        self.tabs.clear();
        let mut x = 4;
        for (k, m) in MODES.iter().enumerate() {
            let t = tw(m.1, sc);
            let on = k == self.pll.mode;
            if on {
                self.rect(x - 2, 2, x + t + 2, row - 2, 0xd8d8d8, true);
            }
            self.text(x, (row - 5 * sc) / 2, sc, m.1, if on { 0 } else { 0x9a9a9a });
            self.tabs.push((x - 2, x + t + 2));
            x += t + 3 * sc + 6;
        }
        let lt = tw("LOCK", sc);
        let lx = w - lt - 6;
        if self.pll.locked {
            self.rect(lx - 2, 2, lx + lt + 2, row - 2, 0xffffff, true);
            self.text(lx, (row - 5 * sc) / 2, sc, "LOCK", 0);
        } else {
            self.text(lx, (row - 5 * sc) / 2, sc, "LOCK", 0x5a5a5a);
        }
        if self.pll.hold {
            let ht = tw("HOLD", sc);
            self.text(lx - ht - 8 * sc, (row - 5 * sc) / 2, sc, "HOLD", 0xd8d8d8);
        }
        // the history: the VCO's frequency (its spread over a column), the target as dots
        let (x0, y0, x1, y1) = self.plot();
        // the span shown, and the range's ends when they are in it
        let sp = self.span();
        let (ra, rb) = self.pll.range();
        for f in [ra as f32, rb as f32] {
            if f > sp.0 && f < sp.1 {
                let y = self.fy(f, sp) as usize;
                for x in (x0..x1).step_by(4) {
                    if y < h {
                        self.px[y * w + x] = 0x303030;
                    }
                }
            }
        }
        let cols = x1 - x0;
        for i in 0..cols {
            // newest at the right
            let j = (self.head + HIST - cols.min(HIST) + i * HIST.min(cols) / cols.max(1)) % HIST;
            let c = self.hist[j];
            let x = x0 + i;
            if c.target > 0.0 {
                let y = self.fy(c.target, sp) as usize;
                if y < h && x < w {
                    self.px[y * w + x] = 0x6a6a6a;
                }
            }
            if c.hi > 0.0 && c.lo.is_finite() {
                let col = if c.lock { 0xffffff } else { 0xa0a0a0 };
                let (ya, yb) = (self.fy(c.lo, sp), self.fy(c.hi, sp));
                self.vline(x, ya, yb, col);
            }
        }
        // the frequency now, top left of the plot
        let f = self.pll.vco(self.pll.vin) as f32;
        let ft = format!("{} HZ", fmt(f));
        self.text(x0 + 3, y0 + 3, sc, &ft, 0x9a9a9a);
        let tg = self.pll.target();
        if tg > 0.0 {
            let tt = format!("IN {} HZ", fmt(tg / self.pll.p[DIV] * self.pll.p[REF]));
            self.text(x1 - tw(&tt, sc) - 3, y0 + 3, sc, &tt, 0x6a6a6a);
        }
        // the span's floor, bottom left
        self.text(x0 + 3, y1 - 5 * sc - 3, sc, &fmt(sp.0), 0x5a5a5a);
        // the values along the bottom
        self.reads.clear();
        let (ry0, ry1) = self.rows[2];
        let mut x = 4;
        for (k, pa) in PARAMS.iter().enumerate() {
            let t = format!("{} {}", pa.label, fmt_p(k, self.pll.p[k]));
            let col = if matches!(self.drag, Some(Drag::Read(j, ..)) if j == k) { 0xffffff } else { 0x9a9a9a };
            self.text(x, ry0 + (ry1 - ry0 - 5 * sc) / 2, sc, &t, col);
            self.reads.push((x.saturating_sub(3), x + tw(&t, sc) + 3));
            x += tw(&t, sc) + 7 * sc;
        }
        self.rect(0, 0, w, h, 0x5a5a5a, false);
        self.serial += 1;
    }

    fn plot_to(&mut self, x: f32, y: f32) {
        let (x0, y0, x1, y1) = self.plot();
        self.pll.set(TIME, PARAMS[TIME].at((x - x0 as f32) / (x1 - x0) as f32));
        self.pll.set(DAMP, PARAMS[DAMP].at((y1 as f32 - y) / (y1 - y0) as f32));
    }
}

fn mode_of(s: &str) -> Option<usize> {
    match s {
        "xor" | "pc1" => Some(0),
        "pfd" | "pc2" => Some(1),
        "sr" | "pc3" => Some(2),
        _ => None,
    }
}

impl Piece for PllBox {
    const NAME: &'static str = "pll~";
    const CATEGORY: &'static str = "audio";
    const ABOUT: &'static str = "phase-locked loop (CD4046 style): locks a square onto the input; XOR / PFD / SR comparators, ÷N ÷M multiplier, pitch tracker";

    /// a square locked onto a sine
    fn icon() -> Option<Vec<u32>> {
        let n = ICON;
        let mut v = vec![0u32; n * n];
        for x in 0..n {
            let s = (x as f32 / n as f32 * std::f32::consts::TAU * 1.5).sin();
            let y = (n as f32 / 2.0 - s * 9.0) as usize;
            v[y.min(n - 1) * n + x] = 0x808080;
            let sq = if s >= 0.0 { 5 } else { n - 6 };
            v[sq * n + x] = 0xffffff;
            if x > 0 {
                let sp = ((x - 1) as f32 / n as f32 * std::f32::consts::TAU * 1.5).sin();
                if (sp >= 0.0) != (s >= 0.0) {
                    for yy in 5..n - 5 {
                        v[yy * n + x] = 0xffffff;
                    }
                }
            }
        }
        Some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut b = PllBox {
            pll: Pll::new(cx.sr),
            hist: vec![EMPTY; HIST],
            head: 0,
            acc: EMPTY,
            acc_n: 0,
            vp: None,
            px: Vec::new(),
            pw: 0,
            ph: 0,
            serial: 0,
            drag: None,
            tabs: Vec::new(),
            reads: Vec::new(),
            rows: [(0, 0); 3],
            drawn: 0,
        };
        b.apply(args)?;
        Ok(b)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 4, sig_in: 1, sig_out: 4, tick: 0 }
    }

    fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let f0 = args.first().and_then(|a| a.f());
        if let Some(k) = PARAMS.iter().position(|p| p.name == sel) {
            match f0 {
                Some(v) => self.pll.set(k, v),
                None => o.error(&format!("pll~: {sel} needs a number")),
            }
            return;
        }
        match sel {
            "hold" => self.pll.hold = f0.is_none_or(|v| v != 0.0),
            "reset" => self.pll.reset(),
            "print" => {
                let s = self.args();
                o.post(&s)
            }
            "mode" => match args.first().and_then(|a| match a {
                Atom::S(s) => mode_of(s),
                Atom::F(f) => Some(*f as usize).filter(|k| *k < MODES.len()),
            }) {
                Some(k) => self.pll.mode = k,
                None => o.error("pll~: mode needs xor, pfd or sr"),
            },
            s if mode_of(s).is_some() => self.pll.mode = mode_of(s).unwrap_or(1),
            _ => o.error(&format!("pll~: no method for '{sel}' (xor pfd sr; lo hi time damp div ref; hold reset print)")),
        }
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        self.pll.set_sr(sr);
    }

    fn perform(&mut self, ins: &[f32], outs: &mut [f32], n: usize, _o: &mut Out) {
        let (o0, rest) = outs.split_at_mut(n);
        let (o1, rest) = rest.split_at_mut(n);
        let (o2, o3) = rest.split_at_mut(n);
        let per = ((self.pll.sr as f32 * SPAN / HIST as f32) as usize).max(1);
        for i in 0..n {
            let fr = self.pll.tick(ins.get(i).copied().unwrap_or(0.0));
            o0[i] = fr.out;
            o1[i] = fr.freq;
            o2[i] = fr.pc;
            o3[i] = fr.lock;
            self.acc.lo = self.acc.lo.min(fr.freq);
            self.acc.hi = self.acc.hi.max(fr.freq);
            self.acc_n += 1;
            if self.acc_n >= per {
                self.acc.target = self.pll.target();
                self.acc.lock = self.pll.locked;
                self.hist[self.head] = self.acc;
                self.head = (self.head + 1) % HIST;
                self.acc = EMPTY;
                self.acc_n = 0;
            }
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        // drawn again only when something shown changed (a new history column, a value)
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (self.head, self.pll.mode, self.pll.locked, self.pll.hold, self.vp).hash(&mut h);
            self.pll.p.iter().for_each(|v| v.to_bits().hash(&mut h));
            match self.drag {
                Some(Drag::Read(k, ..)) => k + 1,
                _ => 0,
            }
            .hash(&mut h);
            h.finish()
        };
        if key != self.drawn || self.px.is_empty() {
            self.drawn = key;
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
                        self.pll.mode = k;
                    }
                } else if inrow(self.rows[2]) {
                    if let Some(k) = at(&self.reads) {
                        self.drag = Some(Drag::Read(k, y, PARAMS[k].norm(self.pll.p[k])));
                    }
                } else {
                    self.drag = Some(Drag::Plot);
                    self.plot_to(x, y);
                }
            }
            EventKind::Move => match self.drag {
                Some(Drag::Plot) => self.plot_to(x, y),
                Some(Drag::Read(k, y0, t0)) => {
                    let fine = if ev.mods & 1 != 0 { 1000.0 } else { 200.0 };
                    self.pll.set(k, PARAMS[k].at(t0 + (y0 - y) / fine));
                }
                None => {}
            },
            EventKind::Up => self.drag = None,
            EventKind::Wheel => {
                let k = if inrow(self.rows[2]) { at(&self.reads) } else { Some(DAMP) };
                if let Some(k) = k {
                    let p = &PARAMS[k];
                    if p.int {
                        self.pll.set(k, self.pll.p[k] - ev.dy.signum());
                    } else {
                        let fine = if ev.mods & 1 != 0 { 0.002 } else { 0.02 };
                        self.pll.set(k, p.at(p.norm(self.pll.p[k]) - ev.dy.signum() * fine));
                    }
                }
            }
            EventKind::Viewport => self.vp = (ev.x > 0.0 && ev.y > 0.0).then_some((ev.x as u32, ev.y as u32)),
            _ => {}
        }
    }

    fn save_state(&mut self) -> Option<Vec<Atom>> {
        let mut v = vec![Atom::S(MODES[self.pll.mode].0.into())];
        v.extend(self.pll.p.iter().map(|&f| Atom::F(f)));
        Some(v)
    }

    fn restore_state(&mut self, state: &[Atom]) {
        let keep = (self.pll.mode, self.pll.p);
        if self.apply(state).is_err() {
            (self.pll.mode, self.pll.p) = keep;
        }
    }
}

// the library entry (left out when used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(PllBox);

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48000.0;

    /// Run a sine of `f` Hz for `secs`; the VCO's mean frequency and lock over the last 10%.
    fn run(p: &mut Pll, f: f64, secs: f64) -> (f64, f32) {
        let n = (secs * SR) as usize;
        let (mut sum, mut lock, mut k) = (0.0, 0.0, 0);
        for i in 0..n {
            let x = (std::f64::consts::TAU * f * i as f64 / SR).sin() as f32 * 0.5;
            let fr = p.tick(x);
            assert!(fr.out.is_finite() && fr.out.abs() < 1.5, "square out of range: {}", fr.out);
            if i >= n * 9 / 10 {
                sum += fr.freq as f64;
                lock += fr.lock;
                k += 1;
            }
        }
        (sum / k as f64, lock / k as f32)
    }

    #[test]
    fn each_comparator_locks() {
        for mode in 0..3 {
            for f in [110.0, 440.0, 1234.5] {
                let mut p = Pll::new(SR);
                p.mode = mode;
                if mode != 1 {
                    // XOR and SR lock onto harmonics too: start them near the note
                    p.set(LO, (f * 0.7) as f32);
                    p.set(HI, (f * 1.4) as f32);
                }
                let (got, lock) = run(&mut p, f, 1.5);
                let err = (got / f - 1.0).abs();
                println!("{} {f}: {got:.2} lock {lock:.2}", MODES[mode].0);
                assert!(err < 0.01, "{} at {f}: VCO {got}", MODES[mode].0);
                assert!(lock > 0.99, "{} at {f}: lock {lock}", MODES[mode].0);
            }
        }
    }

    #[test]
    fn dividers_multiply() {
        for (n, m) in [(2.0, 1.0), (3.0, 2.0), (5.0, 4.0), (8.0, 1.0)] {
            let mut p = Pll::new(SR);
            p.set(HI, 4000.0);
            p.set(DIV, n);
            p.set(REF, m);
            // comparing at 200 / M Hz: the loop must be slower than that
            p.set(TIME, 25.0 * m);
            p.set(DAMP, 0.4);
            let f = 200.0;
            let (got, lock) = run(&mut p, f, 2.0);
            let want = f * n as f64 / m as f64;
            println!("{n}/{m}: {got:.2} (want {want}) lock {lock:.2}");
            assert!((got / want - 1.0).abs() < 0.01, "{n}/{m}: {got} vs {want}");
            assert!(lock > 0.99);
        }
    }

    #[test]
    fn no_input() {
        // PC2 sinks to lo, PC1 rests in the middle; neither claims lock
        let mut p = Pll::new(SR);
        let (f, lock) = run(&mut p, 0.0, 1.0);
        assert!(lock == 0.0);
        assert!(f < 60.0, "pfd with no input: {f}");
        let mut p = Pll::new(SR);
        p.mode = 0;
        let (f, _) = run(&mut p, 0.0, 1.0);
        let mid = p.vco(0.5);
        assert!((f / mid - 1.0).abs() < 0.25, "xor with no input: {f} vs {mid}");
    }

    #[test]
    fn out_of_range_does_not_lock() {
        let mut p = Pll::new(SR);
        p.set(HI, 300.0);
        let (f, lock) = run(&mut p, 800.0, 1.0);
        assert!(lock == 0.0, "locked outside its range");
        assert!(f > 290.0, "pfd should pin at hi: {f}");
    }

    #[test]
    fn follows_a_jump() {
        let mut p = Pll::new(SR);
        run(&mut p, 220.0, 1.0);
        let (got, lock) = run(&mut p, 330.0, 1.0);
        assert!((got / 330.0 - 1.0).abs() < 0.01 && lock > 0.99, "{got} {lock}");
    }

    #[test]
    fn hold_keeps_the_frequency() {
        let mut p = Pll::new(SR);
        run(&mut p, 500.0, 1.0);
        p.hold = true;
        let (got, _) = run(&mut p, 0.0, 0.5);
        assert!((got / 500.0 - 1.0).abs() < 0.02, "{got}");
    }
}

