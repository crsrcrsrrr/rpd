//! [chaos~]: chaotic systems running as signals.  Never repeating, never random: a point
//! moving on a strange attractor, its three coordinates out of three signal outlets (about
//! -1 .. 1), and a bang each time x crosses 0 upward (a rhythm that never settles).
//!
//! Systems (the mode; a message of the name, or `mode name`): flows -- lorenz, rossler,
//! chua (Chua's circuit, the double scroll: chaos from an analog circuit), thomas,
//! halvorsen, duffing (a forced, damped spring); maps, stepped `rate` times a second and
//! glided between -- logistic, henon.
//!
//! - inlet 0: a signal pushing the system (added to x's motion: audio or slow control can
//!   steer it), and messages: a system's name, `rate r`, `chaos c`, `bang` (kick it: a nudge
//!   off its path), `reset` (back to its start), `print` (the arguments that make the box as
//!   it is now)
//! - inlet 1: rate (about orbits a second for a flow, steps a second for a map; 0.01 .. 5000)
//! - inlet 2: chaos (0 .. 1: the system's own parameter swept over its range -- Lorenz's
//!   rho, Rossler's c, Chua's alpha ...; somewhere in it the system goes from order to chaos)
//! - outlets 0 1 2: x y z; outlet 3: bang when x crosses 0 upward (once a block at most)
//! - creation arguments: a system, then rate, then chaos (`[chaos~ lorenz 2 0.5]`)
//!
//! The box draws the attractor (the point's trail, newest brightest) with the system's tabs
//! above and the values below; drag in it: across for rate, up / down for chaos.

use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};

/// A system: its parameter's name and range (chaos 0..1 over it) and the value it starts at,
/// its time for about one orbit (rate's scale), the largest step that stays accurate, where
/// it starts, and how its coordinates map to -1..1 (centre, half range); which two are drawn.
pub struct System {
    pub name: &'static str,
    /// the tab's label
    tab: &'static str,
    pub param: &'static str,
    pub lo: f64,
    pub hi: f64,
    pub canon: f64,
    period: f64,
    hmax: f64,
    init: [f64; 3],
    center: [f64; 3],
    scale: [f64; 3],
    view: (usize, usize),
    /// a map: stepped, not flowed
    pub map: bool,
}

pub const SYSTEMS: &[System] = &[
    System { name: "lorenz", tab: "LOR", param: "rho", lo: 14.0, hi: 45.0, canon: 28.0, period: 0.75, hmax: 0.004, init: [1.0, 1.0, 20.0], center: [0.0, 0.0, 25.0], scale: [20.0, 27.0, 22.0], view: (0, 2), map: false },
    System { name: "rossler", tab: "ROS", param: "c", lo: 2.5, hi: 9.0, canon: 5.7, period: 6.0, hmax: 0.02, init: [1.0, 0.0, 0.0], center: [0.0, -1.5, 10.0], scale: [11.0, 11.0, 12.0], view: (0, 1), map: false },
    System { name: "chua", tab: "CHU", param: "alpha", lo: 8.0, hi: 16.5, canon: 15.6, period: 2.5, hmax: 0.005, init: [0.7, 0.0, 0.0], center: [0.0, 0.0, 0.0], scale: [2.2, 0.45, 3.2], view: (0, 2), map: false },
    System { name: "thomas", tab: "THO", param: "b", lo: 0.25, hi: 0.1, canon: 0.208, period: 12.0, hmax: 0.05, init: [0.1, 0.0, 0.0], center: [0.0, 0.0, 0.0], scale: [4.0, 4.0, 4.0], view: (0, 1), map: false },
    System { name: "halvorsen", tab: "HAL", param: "a", lo: 2.0, hi: 1.25, canon: 1.4, period: 3.0, hmax: 0.004, init: [-5.0, 0.0, 0.0], center: [-3.0, -3.0, -3.0], scale: [8.0, 8.0, 8.0], view: (0, 1), map: false },
    System { name: "duffing", tab: "DUF", param: "gamma", lo: 0.2, hi: 0.65, canon: 0.37, period: 5.236, hmax: 0.02, init: [1.0, 0.0, 0.0], center: [0.0, 0.0, 0.0], scale: [1.6, 1.2, 1.0], view: (0, 1), map: false },
    System { name: "logistic", tab: "LOG", param: "r", lo: 2.9, hi: 4.0, canon: 3.9, period: 1.0, hmax: 1.0, init: [0.4, 0.4, 0.4], center: [0.5, 0.5, 0.5], scale: [0.5, 0.5, 0.5], view: (0, 1), map: true },
    System { name: "henon", tab: "HEN", param: "a", lo: 1.0, hi: 1.42, canon: 1.4, period: 1.0, hmax: 1.0, init: [0.1, 0.1, 0.1], center: [0.0, 0.0, 0.0], scale: [1.3, 0.4, 1.3], view: (0, 1), map: true },
];

/// The flow: the state's rate of change, `c` the system's parameter.
fn deriv(k: usize, s: [f64; 3], c: f64) -> [f64; 3] {
    let [x, y, z] = s;
    match k {
        // lorenz
        0 => [10.0 * (y - x), x * (c - z) - y, x * y - 8.0 / 3.0 * z],
        // rossler
        1 => [-y - z, x + 0.2 * y, 0.2 + z * (x - c)],
        // chua: the diode's piecewise-linear current
        2 => {
            let (m0, m1) = (-1.143, -0.714);
            let f = m1 * x + 0.5 * (m0 - m1) * ((x + 1.0).abs() - (x - 1.0).abs());
            [c * (y - x - f), x - y + z, -28.0 * y]
        }
        // thomas
        3 => [y.sin() - c * x, z.sin() - c * y, x.sin() - c * z],
        // halvorsen
        4 => [-c * x - 4.0 * y - 4.0 * z - y * y, -c * y - 4.0 * z - 4.0 * x - z * z, -c * z - 4.0 * x - 4.0 * y - x * x],
        // duffing: x'' + 0.3 x' - x + x^3 = gamma cos(phase), phase' = 1.2
        _ => [y, -0.3 * y + x - x * x * x + c * z.cos(), 1.2],
    }
}

/// One step of a map.
fn map(k: usize, s: [f64; 3], c: f64) -> [f64; 3] {
    let [x, y, _] = s;
    if k == 6 {
        // logistic: x, and the two before it
        [c * x * (1.0 - x), x, y]
    } else {
        // henon (z: the x before)
        [1.0 - c * x * x + y, 0.3 * x, x]
    }
}

/// The point's place in -1 .. 1 (about).
fn norm(k: usize, s: [f64; 3]) -> [f32; 3] {
    let sys = &SYSTEMS[k];
    let mut o = [0f32; 3];
    for i in 0..3 {
        let v = if k == 5 && i == 2 { s[2].cos() } else { (s[i] - sys.center[i]) / sys.scale[i] };
        o[i] = v as f32;
    }
    o
}

/// The systems, stepping at a sample rate: what the box runs (and tests use).
#[derive(Clone)]
pub struct Chaos {
    pub sys: usize,
    /// rate (orbits or steps a second) and chaos (0..1), as set
    pub rate: f32,
    pub chaos: f32,
    s: [f64; 3],
    /// maps: the step before, and how far toward the next (0..1)
    prev: [f64; 3],
    acc: f64,
    rng: u32,
}

impl Chaos {
    pub fn new(sys: usize) -> Chaos {
        let mut c = Chaos { sys, rate: 1.0, chaos: 0.5, s: [0.0; 3], prev: [0.0; 3], acc: 0.0, rng: 0x1234_5678 };
        c.set_system(sys);
        c
    }
    /// Another system: chaos goes to where that system is at its classic value.
    pub fn set_system(&mut self, k: usize) {
        self.sys = k.min(SYSTEMS.len() - 1);
        let s = &SYSTEMS[self.sys];
        self.chaos = ((s.canon - s.lo) / (s.hi - s.lo)) as f32;
        self.reset();
    }
    pub fn reset(&mut self) {
        let s = &SYSTEMS[self.sys];
        self.s = s.init;
        self.prev = s.init;
        self.acc = 0.0;
    }
    /// The system's own parameter now.
    pub fn param(&self) -> f64 {
        let s = &SYSTEMS[self.sys];
        s.lo + (s.hi - s.lo) * self.chaos.clamp(0.0, 1.0) as f64
    }
    /// A nudge off its path.
    pub fn kick(&mut self) {
        let sc = SYSTEMS[self.sys].scale;
        for i in 0..3 {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 17;
            self.rng ^= self.rng << 5;
            let r = self.rng as f64 / u32::MAX as f64 * 2.0 - 1.0;
            if SYSTEMS[self.sys].map {
                self.s[i] += r * sc[i] * 0.05;
            } else {
                self.s[i] += r * sc[i] * 0.3;
            }
        }
    }
    /// One sample: the push `f` (inlet 0), the sample rate.  The point in -1..1, and
    /// whether a map stepped (for the trail).
    pub fn tick(&mut self, f: f32, sr: f32) -> ([f32; 3], bool) {
        let k = self.sys;
        let sys = &SYSTEMS[k];
        let c = self.param();
        let mut stepped = false;
        let out = if sys.map {
            self.acc += (self.rate as f64 / sr as f64).min(1.0);
            if self.acc >= 1.0 {
                self.acc -= 1.0;
                self.prev = self.s;
                let mut n = map(k, self.s, c);
                n[0] += f as f64 * sys.scale[0] * 0.1;
                self.s = n;
                stepped = true;
            }
            // glide from the step before to this one
            let t = self.acc.min(1.0);
            let mut g = [0.0; 3];
            for i in 0..3 {
                g[i] = self.prev[i] + (self.s[i] - self.prev[i]) * t;
            }
            norm(k, g)
        } else {
            // time this sample, in the system's own units, in steps it can take accurately
            let h = self.rate as f64 * sys.period / sr as f64;
            let n = ((h / sys.hmax).ceil() as usize).clamp(1, 64);
            let dt = h / n as f64;
            let push = f as f64 * sys.scale[0] * std::f64::consts::TAU / sys.period;
            for _ in 0..n {
                // Runge-Kutta, 4th order
                let d = |s: [f64; 3]| {
                    let mut v = deriv(k, s, c);
                    v[0] += push;
                    v
                };
                let s0 = self.s;
                let k1 = d(s0);
                let k2 = d(add(s0, k1, dt / 2.0));
                let k3 = d(add(s0, k2, dt / 2.0));
                let k4 = d(add(s0, k3, dt));
                for i in 0..3 {
                    self.s[i] = s0[i] + dt / 6.0 * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]);
                }
            }
            if k == 5 {
                self.s[2] %= std::f64::consts::TAU;
            }
            norm(k, self.s)
        };
        // flung off to infinity (a parameter past where it holds together): start again
        if self.s.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
            self.reset();
            return ([0.0; 3], stepped);
        }
        (out, stepped)
    }
}

fn add(a: [f64; 3], b: [f64; 3], h: f64) -> [f64; 3] {
    [a[0] + b[0] * h, a[1] + b[1] * h, a[2] + b[2] * h]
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
        'K' => [5, 6, 4, 6, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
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

const BW: u32 = 240;
const BH: u32 = 160;
/// rate's range
const RMIN: f32 = 0.01;
const RMAX: f32 = 5000.0;
/// the trail: points kept
const TRAIL: usize = 2048;

fn rate_norm(r: f32) -> f32 {
    ((r / RMIN).ln() / (RMAX / RMIN).ln()).clamp(0.0, 1.0)
}
fn rate_at(t: f32) -> f32 {
    RMIN * (RMAX / RMIN).powf(t.clamp(0.0, 1.0))
}

enum Drag {
    Plot,
    /// a value by its readout (0 rate, 1 chaos): where the drag started and its value then
    Read(usize, f32, f32),
}

pub struct ChaosBox {
    c: Chaos,
    sr: f32,
    /// the trail (the two drawn coordinates), oldest first from `head`
    trail: Vec<(f32, f32)>,
    head: usize,
    /// samples until the next trail point
    every: f32,
    since: f32,
    /// x last sample (for the crossing bang)
    lastx: f32,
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
}

impl ChaosBox {
    fn args(&self) -> String {
        format!("chaos~ {} {} {}", SYSTEMS[self.c.sys].name, (self.c.rate * 1000.0).round() / 1000.0, (self.c.chaos * 1000.0).round() / 1000.0)
    }
    fn set_rate(&mut self, r: f32) {
        self.c.rate = if r.is_nan() { 1.0 } else { r.clamp(RMIN, RMAX) };
    }
    fn set_chaos(&mut self, v: f32) {
        self.c.chaos = if v.is_nan() { 0.5 } else { v.clamp(0.0, 1.0) };
    }
    fn set_system(&mut self, k: usize) {
        self.c.set_system(k);
        self.trail.iter_mut().for_each(|p| *p = (f32::NAN, f32::NAN));
    }
    fn plot(&self) -> (usize, usize, usize, usize) {
        (2, self.rows[1].0, self.pw - 2, self.rows[1].1)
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

    /// A line from (x0, y0) to (x1, y1), brightest `col` (max with what is there).
    fn line(&mut self, a: (f32, f32), b: (f32, f32), col: u32) {
        let n = ((b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil() as usize).clamp(1, 400);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            if x >= 0.0 && y >= 0.0 && (x as usize) < self.pw && (y as usize) < self.ph {
                let p = &mut self.px[y as usize * self.pw + x as usize];
                if *p & 0xff < col & 0xff {
                    *p = col;
                }
            }
        }
    }

    fn render(&mut self) {
        let (w, h) = match self.vp {
            Some((w, h)) => (w.max(80) as usize, h.max(60) as usize),
            None => (BW as usize, BH as usize),
        };
        (self.pw, self.ph) = (w, h);
        self.px.clear();
        self.px.resize(w * h, 0);
        let sc = (h / 120).max(1);
        let row = 5 * sc + 8;
        self.rows = [(0, row), (row, h - row), (h - row, h)];
        // the systems along the top
        self.tabs.clear();
        let gap = 3 * sc + 4;
        let mut s = sc;
        while s > 1 && SYSTEMS.iter().map(|m| tw(m.tab, s) + gap).sum::<usize>() > w - 4 {
            s -= 1;
        }
        let mut x = 4;
        for (k, m) in SYSTEMS.iter().enumerate() {
            let t = tw(m.tab, s);
            let on = k == self.c.sys;
            if on {
                self.rect(x - 2, 2, x + t + 2, row - 2, 0xd8d8d8, true);
            }
            self.text(x, (row - 5 * s) / 2, s, m.tab, if on { 0 } else { 0x9a9a9a });
            self.tabs.push((x - 2, x + t + 2));
            x += t + gap;
        }
        // the trail, newest brightest
        let (x0, y0, x1, y1) = self.plot();
        let (cx, cy) = ((x0 + x1) as f32 / 2.0, (y0 + y1) as f32 / 2.0);
        let (rx, ry) = ((x1 - x0) as f32 / 2.3, (y1 - y0) as f32 / 2.3);
        let map = SYSTEMS[self.c.sys].map;
        let n = self.trail.len();
        let mut last: Option<(f32, f32)> = None;
        for i in 0..n {
            let (u, v) = self.trail[(self.head + i) % n];
            if !u.is_finite() {
                last = None;
                continue;
            }
            let p = (cx + u * rx, cy - v * ry);
            let b = (40.0 + 215.0 * (i as f32 / n as f32).powf(1.5)) as u32;
            let col = b << 16 | b << 8 | b;
            match (map, last) {
                (false, Some(q)) => self.line(q, p, col),
                _ => self.line(p, p, col),
            }
            last = Some(p);
        }
        // the handle: rate across, chaos up
        let hx = x0 as f32 + rate_norm(self.c.rate) * (x1 - x0) as f32;
        let hy = y1 as f32 - self.c.chaos * (y1 - y0) as f32;
        let r = 2 * sc + 1;
        let (hx, hy) = ((hx as usize).clamp(x0 + r, x1 - r - 1), (hy as usize).clamp(y0 + r, y1 - r - 1));
        self.rect(hx - r, hy - r, hx + r + 1, hy + r + 1, 0x707070, false);
        // the values along the bottom
        self.reads.clear();
        let sys = &SYSTEMS[self.c.sys];
        let items = [format!("rate {}", fmt(self.c.rate)), format!("chaos {}", fmt(self.c.chaos)), format!("{} {}", sys.param, fmt(self.c.param() as f32))];
        let (ry0, ry1) = self.rows[2];
        let mut x = 4;
        for (k, t) in items.iter().enumerate() {
            let col = if matches!(self.drag, Some(Drag::Read(j, ..)) if j == k) { 0xffffff } else { 0x9a9a9a };
            self.text(x, ry0 + (ry1 - ry0 - 5 * sc) / 2, sc, t, col);
            self.reads.push((x.saturating_sub(3), x + tw(t, sc) + 3));
            x += tw(t, sc) + 8 * sc;
        }
        self.rect(0, 0, w, h, 0x5a5a5a, false);
        self.serial += 1;
    }

    fn plot_to(&mut self, x: f32, y: f32) {
        let (x0, y0, x1, y1) = self.plot();
        self.set_rate(rate_at((x - x0 as f32) / (x1 - x0) as f32));
        self.set_chaos((y1 as f32 - y) / (y1 - y0) as f32);
    }
}

impl Piece for ChaosBox {
    const NAME: &'static str = "chaos~";
    const CATEGORY: &'static str = "audio";
    const ABOUT: &'static str = "chaotic systems as signals (Lorenz, Rossler, Chua, Thomas, Halvorsen, Duffing, logistic, Henon), bangs on x's crossings";

    /// the Lorenz butterfly
    fn icon() -> Option<Vec<u32>> {
        let n = ICON;
        let mut v = vec![0u32; n * n];
        let mut c = Chaos::new(0);
        c.rate = 20.0;
        for i in 0..40000 {
            let (p, _) = c.tick(0.0, 48000.0);
            if i > 2000 {
                let x = ((p[0] * 0.48 + 0.5) * (n - 1) as f32) as usize;
                let y = (((-p[2]) * 0.46 + 0.5) * (n - 1) as f32) as usize;
                if x < n && y < n {
                    v[y * n + x] = 0xffffff;
                }
            }
        }
        Some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut b = ChaosBox {
            c: Chaos::new(0),
            sr: if cx.sr > 0.0 { cx.sr as f32 } else { 48000.0 },
            trail: vec![(f32::NAN, f32::NAN); TRAIL],
            head: 0,
            every: 1.0,
            since: 0.0,
            lastx: 0.0,
            vp: None,
            px: Vec::new(),
            pw: 0,
            ph: 0,
            serial: 0,
            drag: None,
            tabs: Vec::new(),
            reads: Vec::new(),
            rows: [(0, 0); 3],
        };
        let mut nf = 0;
        for a in args {
            match a {
                Atom::S(s) => match SYSTEMS.iter().position(|m| m.name == s) {
                    Some(k) => b.set_system(k),
                    None => return Err(format!("chaos~: no system {s} ({})", SYSTEMS.iter().map(|m| m.name).collect::<Vec<_>>().join(" "))),
                },
                Atom::F(v) => {
                    match nf {
                        0 => b.set_rate(*v),
                        1 => b.set_chaos(*v),
                        _ => return Err("chaos~: arguments: system rate chaos".into()),
                    }
                    nf += 1;
                }
            }
        }
        Ok(b)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 3, outlets: 4, sig_in: 1, sig_out: 3, tick: 0 }
    }

    fn msg(&mut self, inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let f0 = args.first().and_then(|a| a.f());
        match (inlet, sel, f0) {
            (1, "float" | "list", Some(v)) | (0, "rate", Some(v)) => self.set_rate(v),
            (2, "float" | "list", Some(v)) | (0, "chaos", Some(v)) => self.set_chaos(v),
            (0, "bang", _) => self.c.kick(),
            (0, "reset", _) => self.c.reset(),
            (0, "print", _) => {
                let s = self.args();
                o.post(&s)
            }
            (0, "mode", _) => match args.first().and_then(|a| match a {
                Atom::S(s) => SYSTEMS.iter().position(|m| m.name == s),
                Atom::F(f) => Some(*f as usize).filter(|k| *k < SYSTEMS.len()),
            }) {
                Some(k) => self.set_system(k),
                None => o.error("chaos~: mode needs a system's name or number"),
            },
            (0, s, _) if SYSTEMS.iter().any(|m| m.name == s) => {
                let k = SYSTEMS.iter().position(|m| m.name == s).unwrap_or(0);
                self.set_system(k)
            }
            _ => o.error(&format!("chaos~: no method for '{sel}' on inlet {inlet} (systems: {}; rate, chaos, bang, reset, print)", SYSTEMS.iter().map(|m| m.name).collect::<Vec<_>>().join(" "))),
        }
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        if sr > 0.0 {
            self.sr = sr as f32;
        }
    }

    fn perform(&mut self, ins: &[f32], outs: &mut [f32], n: usize, o: &mut Out) {
        let map = SYSTEMS[self.c.sys].map;
        // a trail point every so often: about 300 an orbit (a flow), every step (a map)
        self.every = if map { 1.0 } else { (self.sr / (self.c.rate * 300.0)).max(1.0) };
        let (sx, rest) = outs.split_at_mut(n);
        let (sy, sz) = rest.split_at_mut(n);
        let mut cross = false;
        for i in 0..n {
            let (p, stepped) = self.c.tick(ins.get(i).copied().unwrap_or(0.0), self.sr);
            sx[i] = p[0];
            sy[i] = p[1];
            sz[i] = p[2];
            if self.lastx <= 0.0 && p[0] > 0.0 {
                cross = true;
            }
            self.lastx = p[0];
            let (a, b) = SYSTEMS[self.c.sys].view;
            let add = if map {
                stepped
            } else {
                self.since += 1.0;
                if self.since >= self.every {
                    self.since -= self.every;
                    true
                } else {
                    false
                }
            };
            if add {
                self.trail[self.head] = (p[a], p[b]);
                self.head = (self.head + 1) % TRAIL;
            }
        }
        if cross {
            o.send(3, "bang", &[]);
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        // it moves all the time: drawn every frame the editor asks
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
                    if let Some(k) = at(&self.tabs) {
                        self.set_system(k);
                    }
                } else if inrow(self.rows[2]) {
                    match at(&self.reads) {
                        Some(0) => self.drag = Some(Drag::Read(0, y, rate_norm(self.c.rate))),
                        Some(_) => self.drag = Some(Drag::Read(1, y, self.c.chaos)),
                        None => {}
                    }
                } else {
                    self.drag = Some(Drag::Plot);
                    self.plot_to(x, y);
                }
            }
            EventKind::Move => match self.drag {
                Some(Drag::Plot) => self.plot_to(x, y),
                Some(Drag::Read(k, y0, t0)) => {
                    let t = t0 + (y0 - y) / 200.0;
                    if k == 0 {
                        self.set_rate(rate_at(t))
                    } else {
                        self.set_chaos(t)
                    }
                }
                None => {}
            },
            EventKind::Up => self.drag = None,
            EventKind::Wheel => {
                let fine = if ev.mods & 1 != 0 { 0.002 } else { 0.02 };
                if inrow(self.rows[2]) && at(&self.reads) == Some(0) {
                    self.set_rate(rate_at(rate_norm(self.c.rate) - ev.dy.signum() * fine));
                } else {
                    self.set_chaos(self.c.chaos - ev.dy.signum() * fine);
                }
            }
            EventKind::Viewport => self.vp = (ev.x > 0.0 && ev.y > 0.0).then_some((ev.x as u32, ev.y as u32)),
            _ => {}
        }
    }
}

// the library entry (left out when used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(ChaosBox);
