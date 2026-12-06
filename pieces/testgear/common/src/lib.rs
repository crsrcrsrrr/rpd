//! The shared part of the te.* pieces: models of early electronic test equipment (the
//! 1930s .. 60s bench), one class (and one `.rpdp` file) each.  An instrument crate writes
//! an [`Instrument`] (what it does to the signal, and its face) and exports
//! `Inst<ItsInstrument>`; this crate gives every one the same box:
//!
//! - the instrument's face in the middle; its modes (a front-panel switch) as tabs across the
//!   top; its knobs' values along the bottom: drag one up / down, or wheel on it
//! - messages to inlet 0: `<param> v` (a knob by name), `mode <name or number>` (or the
//!   mode's name alone), `bang` (the instrument's own: restart, reset, single shot), `clear`,
//!   `print` (posts the creation arguments that make the box as it is now)
//! - creation arguments: the knobs' values in order, and a mode's name anywhere
//! - the knobs and the mode are kept in the patch
//!
//! Drawing: [`Canvas`] (pixels, lines, 3 x 5 letters), [`Glow`] (a CRT's phosphor: the beam
//! leaves light that fades), [`Face`] (a moving-coil meter's arc and needle), [`nixie`].

use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};
use std::time::Instant;

pub use rpd_piece;

// ---------------------------------------------------------------- knobs

#[derive(Clone, Copy)]
pub enum Kind {
    Lin,
    /// spread out logarithmically (min > 0)
    Log,
    /// whole numbers
    Int,
    /// a switch: one of these values
    Steps(&'static [f32]),
    /// a note selector: 0 .. 11, shown as C .. B
    Note,
}

/// A knob: its name (as messages use it), range, value at first, how it turns, its unit.
#[derive(Clone, Copy)]
pub struct Param {
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    pub kind: Kind,
    pub unit: &'static str,
}

pub const NOTES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

impl Param {
    pub const fn new(name: &'static str, min: f32, max: f32, def: f32, kind: Kind, unit: &'static str) -> Param {
        Param { name, min, max, def, kind, unit }
    }
    pub const fn lin(name: &'static str, min: f32, max: f32, def: f32, unit: &'static str) -> Param {
        Param::new(name, min, max, def, Kind::Lin, unit)
    }
    pub const fn log(name: &'static str, min: f32, max: f32, def: f32, unit: &'static str) -> Param {
        Param::new(name, min, max, def, Kind::Log, unit)
    }
    pub const fn steps(name: &'static str, s: &'static [f32], def: f32, unit: &'static str) -> Param {
        Param::new(name, s[0], s[s.len() - 1], def, Kind::Steps(s), unit)
    }
    /// v as 0..1 along the range.
    pub fn norm(&self, v: f32) -> f32 {
        let t = match self.kind {
            Kind::Log => (v / self.min).ln() / (self.max / self.min).ln(),
            Kind::Steps(s) => {
                let k = s.iter().enumerate().min_by(|a, b| (a.1 - v).abs().total_cmp(&(b.1 - v).abs())).map_or(0, |a| a.0);
                k as f32 / (s.len() - 1).max(1) as f32
            }
            _ => (v - self.min) / (self.max - self.min),
        };
        t.clamp(0.0, 1.0)
    }
    /// 0..1 along the range as a value.
    pub fn at(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self.kind {
            Kind::Log => self.min * (self.max / self.min).powf(t),
            Kind::Steps(s) => s[(t * (s.len() - 1) as f32).round() as usize],
            Kind::Int | Kind::Note => (self.min + (self.max - self.min) * t).round(),
            Kind::Lin => self.min + (self.max - self.min) * t,
        }
    }
    pub fn clamp(&self, v: f32) -> f32 {
        if v.is_nan() {
            return self.def;
        }
        match self.kind {
            Kind::Steps(_) => self.at(self.norm(v)),
            Kind::Int | Kind::Note => v.round().clamp(self.min, self.max),
            _ => v.clamp(self.min, self.max),
        }
    }
    /// One step of the wheel up (+1) or down (-1); `fine`: a smaller one.
    pub fn nudge(&self, v: f32, dir: f32, fine: bool) -> f32 {
        match self.kind {
            Kind::Steps(s) => self.at(self.norm(v) + dir / (s.len() - 1).max(1) as f32),
            Kind::Int | Kind::Note => self.clamp(v + dir),
            _ => self.at(self.norm(v) + dir * if fine { 0.002 } else { 0.02 }),
        }
    }
    /// The value as the panel shows it.
    pub fn show(&self, v: f32) -> String {
        match self.kind {
            Kind::Note => NOTES[(v as usize).min(11)].to_string(),
            _ => fmt(v) + self.unit,
        }
    }
}

/// The knobs as set, and the mode.
pub struct Knobs {
    pub p: Vec<f32>,
    pub mode: usize,
    params: &'static [Param],
    modes: &'static [&'static str],
    changed: bool,
}

impl Knobs {
    fn new(params: &'static [Param], modes: &'static [&'static str]) -> Knobs {
        Knobs { p: params.iter().map(|p| p.def).collect(), mode: 0, params, modes, changed: true }
    }
    pub fn set(&mut self, k: usize, v: f32) {
        if let Some(par) = self.params.get(k) {
            self.p[k] = par.clamp(v);
            self.changed = true;
        }
    }
    pub fn get(&self, k: usize) -> f32 {
        self.p[k]
    }
    pub fn set_mode(&mut self, a: &Atom) -> bool {
        let k = match a {
            Atom::F(f) => Some(*f as usize).filter(|k| *k < self.modes.len()),
            Atom::S(s) => self.modes.iter().position(|m| m == s),
        };
        if let Some(k) = k {
            self.mode = k;
            self.changed = true;
        }
        k.is_some()
    }
}

/// Messages an instrument sends out (outlet numbers count the signal outlets first, as Pd's).
#[derive(Default)]
pub struct Emit(pub Vec<(usize, &'static str, Vec<Atom>)>);

impl Emit {
    pub fn float(&mut self, outlet: usize, v: f32) {
        self.0.push((outlet, "float", vec![Atom::F(v)]));
    }
    pub fn list(&mut self, outlet: usize, v: &[f32]) {
        self.0.push((outlet, "list", v.iter().map(|x| Atom::F(*x)).collect()));
    }
    pub fn bang(&mut self, outlet: usize) {
        self.0.push((outlet, "bang", vec![]));
    }
    fn flush(&mut self, o: &mut Out) {
        for (k, s, a) in self.0.drain(..) {
            o.send(k, s, &a);
        }
    }
}

/// The face's rectangle in view pixels: x0, y0 (top left), x1, y1 (past the bottom right).
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub fn w(&self) -> i32 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> i32 {
        self.y1 - self.y0
    }
    pub fn inset(&self, d: i32) -> Rect {
        Rect { x0: self.x0 + d, y0: self.y0 + d, x1: self.x1 - d, y1: self.y1 - d }
    }
    /// split at x (left, right)
    pub fn split_x(&self, x: i32) -> (Rect, Rect) {
        (Rect { x1: x, ..*self }, Rect { x0: x, ..*self })
    }
    pub fn split_y(&self, y: i32) -> (Rect, Rect) {
        (Rect { y1: y, ..*self }, Rect { y0: y, ..*self })
    }
}

/// The pointer on the face: `u`, `v` 0..1 across it (v from the top), as the mouse moves,
/// presses (Down), lets go (Up) or wheels (`dy`: lines, down positive).
pub struct Pt {
    pub kind: EventKind,
    pub u: f32,
    pub v: f32,
    pub dy: f32,
    /// bit 0 shift
    pub mods: u32,
}

/// What the knobs, the mode and the sample rate are now.
pub struct Ctx<'a> {
    pub p: &'a [f32],
    pub mode: usize,
    pub sr: f32,
}

/// An instrument.  At most 8 knobs.
pub trait Instrument: Sized + 'static {
    /// the class name (te.something~)
    const NAME: &'static str;
    /// one line for the pieces manager
    const ABOUT: &'static str;
    const PARAMS: &'static [Param];
    /// the modes' names (its function switch); none: one mode
    const MODES: &'static [&'static str] = &[];
    /// signal inlets and outlets, and control outlets after the signal ones
    const SIG_IN: usize;
    const SIG_OUT: usize = 0;
    const OUTLETS: usize = 0;
    /// a float to inlet 0 sets this knob
    const FLOAT: Option<usize> = None;
    /// the box's size in patch pixels
    const W: u32 = 240;
    const H: u32 = 140;
    /// the pieces manager's thumbnail: ICON x ICON pixels
    fn icon() -> Vec<u32>;
    fn new(sr: f32) -> Self;
    /// `clear`: to rest
    fn clear(&mut self) {}
    /// `bang`
    fn bang(&mut self, _k: &mut Knobs, _e: &mut Emit) {}
    /// Other messages: true if taken.
    fn msg(&mut self, _sel: &str, _a: &[Atom], _k: &mut Knobs, _e: &mut Emit) -> bool {
        false
    }
    /// A block: `ins` n samples per signal inlet back to back, `outs` likewise.
    fn process(&mut self, ins: &[f32], outs: &mut [f32], n: usize, cx: &Ctx, e: &mut Emit);
    /// The face into `r` (the canvas is cleared to black first).  `live`: DSP is running.
    fn draw(&mut self, c: &mut Canvas, r: Rect, cx: &Ctx, live: bool);
    /// The pointer on the face; true if taken (else the wheel turns knob 0).
    fn point(&mut self, _p: &Pt, _k: &mut Knobs) -> bool {
        false
    }
    /// Something still moves on the face with DSP off (a needle settling): keep drawing.
    fn moving(&self) -> bool {
        false
    }
}

// ---------------------------------------------------------------- drawing

/// 3 x 5 letters (rows top first, bit 2 the left column)
pub fn glyph(c: char) -> [u8; 5] {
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
        ',' => [0, 0, 0, 2, 4],
        '-' => [0, 0, 7, 0, 0],
        '+' => [0, 2, 7, 2, 0],
        '/' => [1, 1, 2, 4, 4],
        '~' => [0, 3, 6, 0, 0],
        ':' => [0, 2, 0, 2, 0],
        '#' => [5, 7, 5, 7, 5],
        '%' => [5, 1, 2, 4, 5],
        '=' => [0, 7, 0, 7, 0],
        '<' => [1, 2, 4, 2, 1],
        '>' => [4, 2, 1, 2, 4],
        '(' => [1, 2, 2, 2, 1],
        ')' => [4, 2, 2, 2, 4],
        '|' => [2, 2, 2, 2, 2],
        '_' => [0, 0, 0, 0, 7],
        '\'' => [2, 2, 0, 0, 0],
        _ => [0; 5],
    }
}

/// Text width in pixels at scale `sc`.
pub fn tw(t: &str, sc: usize) -> usize {
    (t.chars().count() * 4).saturating_sub(1) * sc
}

/// A value, short: 1.2k, 440, 12.5, .80, -6.0
pub fn fmt(v: f32) -> String {
    let a = v.abs();
    let s = if a >= 10000.0 {
        format!("{:.0}k", v / 1000.0)
    } else if a >= 1000.0 {
        format!("{:.1}k", v / 1000.0)
    } else if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else if a >= 0.1 || a == 0.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    };
    s.replacen("0.", ".", if s.starts_with("0.") || s.starts_with("-0.") { 1 } else { 0 })
}

/// a colour between a (t 0) and b (t 1)
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |s: u32| {
        let x = (a >> s & 255) as f32;
        let y = (b >> s & 255) as f32;
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// Pixels 0x00RRGGBB, and a clip rectangle drawing stays in.
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
    /// letter scale for the panel's text
    pub sc: usize,
    pub clip: Rect,
}

impl Canvas {
    pub fn new() -> Canvas {
        Canvas { w: 0, h: 0, px: Vec::new(), sc: 1, clip: Rect { x0: 0, y0: 0, x1: 0, y1: 0 } }
    }
    pub fn resize(&mut self, w: usize, h: usize) {
        (self.w, self.h) = (w, h);
        self.px.clear();
        self.px.resize(w * h, 0);
        self.sc = (h / 100).max(1);
        self.unclip();
    }
    pub fn unclip(&mut self) {
        self.clip = Rect { x0: 0, y0: 0, x1: self.w as i32, y1: self.h as i32 };
    }
    #[inline]
    fn inside(&self, x: i32, y: i32) -> bool {
        x >= self.clip.x0 && x < self.clip.x1 && y >= self.clip.y0 && y < self.clip.y1
    }
    #[inline]
    pub fn put(&mut self, x: i32, y: i32, c: u32) {
        if self.inside(x, y) {
            self.px[y as usize * self.w + x as usize] = c;
        }
    }
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u32 {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            self.px[y as usize * self.w + x as usize]
        } else {
            0
        }
    }
    /// c over what is there, by a (0..1)
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        if a > 0.0 && self.inside(x, y) {
            let i = y as usize * self.w + x as usize;
            self.px[i] = mix(self.px[i], c, a);
        }
    }
    pub fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u32, fill: bool) {
        for y in y0..y1 {
            for x in x0..x1 {
                if fill || y == y0 || y == y1 - 1 || x == x0 || x == x1 - 1 {
                    self.put(x, y, c);
                }
            }
        }
    }
    pub fn fill(&mut self, r: Rect, c: u32) {
        self.rect(r.x0, r.y0, r.x1, r.y1, c, true)
    }
    /// A smooth line (a dot every half pixel, shared between its 4 pixels), `a` its opacity.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: u32, a: f32) {
        let n = ((x1 - x0).abs().max((y1 - y0).abs()) * 2.0).ceil().max(1.0) as usize;
        for i in 0..=n {
            let t = i as f32 / n as f32;
            self.dot(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, c, a);
        }
    }
    /// a dot at a point between pixels
    pub fn dot(&mut self, x: f32, y: f32, c: u32, a: f32) {
        let (fx, fy) = (x - 0.5, y - 0.5);
        let (ix, iy) = (fx.floor(), fy.floor());
        let (dx, dy) = (fx - ix, fy - iy);
        let (ix, iy) = (ix as i32, iy as i32);
        self.blend(ix, iy, c, a * (1.0 - dx) * (1.0 - dy) * 1.6);
        self.blend(ix + 1, iy, c, a * dx * (1.0 - dy) * 1.6);
        self.blend(ix, iy + 1, c, a * (1.0 - dx) * dy * 1.6);
        self.blend(ix + 1, iy + 1, c, a * dx * dy * 1.6);
    }
    /// A filled circle with a soft edge.
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, c: u32) {
        for y in (cy - r - 1.0) as i32..=(cy + r + 1.0) as i32 {
            for x in (cx - r - 1.0) as i32..=(cx + r + 1.0) as i32 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                self.blend(x, y, c, (r + 0.5 - d).clamp(0.0, 1.0));
            }
        }
    }
    pub fn text(&mut self, x: i32, y: i32, sc: usize, t: &str, c: u32) {
        let sc = sc as i32;
        for (j, ch) in t.chars().enumerate() {
            for (r, bits) in glyph(ch).iter().enumerate() {
                for q in 0..3 {
                    if bits >> (2 - q) & 1 == 1 {
                        for a in 0..sc {
                            for b in 0..sc {
                                self.put(x + (j as i32 * 4 + q) * sc + b, y + r as i32 * sc + a, c);
                            }
                        }
                    }
                }
            }
        }
    }
    /// text centred on x
    pub fn text_c(&mut self, x: i32, y: i32, sc: usize, t: &str, c: u32) {
        self.text(x - tw(t, sc) as i32 / 2, y, sc, t, c)
    }
    /// text ending at x
    pub fn text_r(&mut self, x: i32, y: i32, sc: usize, t: &str, c: u32) {
        self.text(x - tw(t, sc) as i32, y, sc, t, c)
    }
    /// text with a glow around it (a lamp, a nixie, a neon)
    pub fn text_glow(&mut self, x: i32, y: i32, sc: usize, t: &str, c: u32, halo: u32, a: f32) {
        let s = sc as i32;
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
            let mut tmp = Vec::new();
            // the letter's pixels, moved
            for (j, ch) in t.chars().enumerate() {
                for (r, bits) in glyph(ch).iter().enumerate() {
                    for q in 0..3 {
                        if bits >> (2 - q) & 1 == 1 {
                            for aa in 0..s {
                                for b in 0..s {
                                    tmp.push((x + (j as i32 * 4 + q) * s + b + dx * s.max(2) / 2, y + r as i32 * s + aa + dy * s.max(2) / 2));
                                }
                            }
                        }
                    }
                }
            }
            for (px, py) in tmp {
                self.blend(px, py, halo, a);
            }
        }
        self.text(x, y, sc, t, c);
    }
}

// ---------------------------------------------------------------- phosphor

/// A CRT's screen: the beam leaves energy that glows and fades.  A fixed grid (`W` x `H`),
/// drawn scaled into the face; the beam is written from the audio, the light read when shown.
pub struct Glow {
    pub w: usize,
    pub h: usize,
    pub e: Vec<f32>,
}

impl Glow {
    pub fn new(w: usize, h: usize) -> Glow {
        Glow { w, h, e: vec![0.0; w * h] }
    }
    pub fn clear(&mut self) {
        self.e.iter_mut().for_each(|v| *v = 0.0);
    }
    /// everything fades by k (0..1 left)
    pub fn fade(&mut self, k: f32) {
        self.e.iter_mut().for_each(|v| *v *= k);
    }
    /// `e` of light at (x, y) in grid units, shared between 4 cells
    #[inline]
    pub fn dot(&mut self, x: f32, y: f32, e: f32) {
        let (ix, iy) = (x.floor(), y.floor());
        let (dx, dy) = (x - ix, y - iy);
        let (ix, iy) = (ix as isize, iy as isize);
        let (w, h) = (self.w as isize, self.h as isize);
        let mut add = |x: isize, y: isize, v: f32| {
            if x >= 0 && y >= 0 && x < w && y < h {
                self.e[(y * w + x) as usize] += v;
            }
        };
        add(ix, iy, e * (1.0 - dx) * (1.0 - dy));
        add(ix + 1, iy, e * dx * (1.0 - dy));
        add(ix, iy + 1, e * (1.0 - dx) * dy);
        add(ix + 1, iy + 1, e * dx * dy);
    }
    /// The beam from a to b leaving `e` in all: a slow beam is bright, a fast one faint.
    pub fn seg(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, e: f32) {
        let len = (x1 - x0).abs().max((y1 - y0).abs());
        // off the screen by far: nothing (and no long loop)
        if len > 4.0 * (self.w + self.h) as f32 || !len.is_finite() {
            return;
        }
        let n = len.ceil().max(1.0) as usize;
        let k = e / n as f32;
        for i in 0..n {
            let t = (i as f32 + 0.5) / n as f32;
            self.dot(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, k);
        }
    }
    /// Show it in `r`: `blur` the spot's spread (cells), `gain` light to brightness, `col`
    /// the phosphor's colour (bright spots go white).
    pub fn show(&self, c: &mut Canvas, r: Rect, blur: f32, gain: f32, bg: u32, col: u32) {
        let (w, h) = (self.w, self.h);
        // the spot: a few passes of a small box blur
        let mut a = self.e.clone();
        let passes = (blur * 2.0).round() as usize;
        let mut b = vec![0.0f32; w * h];
        for _ in 0..passes {
            for y in 0..h {
                for x in 0..w {
                    let l = a[y * w + x.saturating_sub(1)];
                    let rr = a[y * w + (x + 1).min(w - 1)];
                    b[y * w + x] = 0.25 * l + 0.5 * a[y * w + x] + 0.25 * rr;
                }
            }
            for y in 0..h {
                for x in 0..w {
                    let u = b[y.saturating_sub(1) * w + x];
                    let d = b[(y + 1).min(h - 1) * w + x];
                    a[y * w + x] = 0.25 * u + 0.5 * b[y * w + x] + 0.25 * d;
                }
            }
        }
        let (rw, rh) = (r.w().max(1) as f32, r.h().max(1) as f32);
        for py in r.y0.max(0)..r.y1.min(c.h as i32) {
            let gy = (py - r.y0) as f32 / rh * h as f32 - 0.5;
            let y0 = gy.floor().clamp(0.0, (h - 1) as f32) as usize;
            let y1 = (y0 + 1).min(h - 1);
            let fy = (gy - y0 as f32).clamp(0.0, 1.0);
            for px in r.x0.max(0)..r.x1.min(c.w as i32) {
                let gx = (px - r.x0) as f32 / rw * w as f32 - 0.5;
                let x0 = gx.floor().clamp(0.0, (w - 1) as f32) as usize;
                let x1 = (x0 + 1).min(w - 1);
                let fx = (gx - x0 as f32).clamp(0.0, 1.0);
                let v = (a[y0 * w + x0] * (1.0 - fx) + a[y0 * w + x1] * fx) * (1.0 - fy) + (a[y1 * w + x0] * (1.0 - fx) + a[y1 * w + x1] * fx) * fy;
                let t = 1.0 - (-v * gain).exp();
                let cc = if t < 0.85 { mix(bg, col, t / 0.85) } else { mix(col, 0xf0fff0, (t - 0.85) / 0.15 * 0.6) };
                let i = py as usize * c.w + px as usize;
                c.px[i] = cc;
            }
        }
    }
}

// ---------------------------------------------------------------- meters

/// A moving-coil meter's face: an arc around a pivot below it; 0..1 along the arc.
pub struct Face {
    pub cx: f32,
    pub cy: f32,
    pub r: f32,
    /// the arc's angle, radians
    pub span: f32,
}

impl Face {
    /// The biggest arc that fits in `r` (the pivot below it, hidden).
    pub fn fit(r: Rect) -> Face {
        let span = 1.65f32;
        let w = r.w() as f32 * 0.84;
        let rad = (w / 2.0 / (span / 2.0).sin()).min(r.h() as f32 * 1.25);
        let top = r.y0 as f32 + r.h() as f32 * 0.24;
        Face { cx: (r.x0 + r.x1) as f32 / 2.0, cy: top + rad, r: rad, span }
    }
    /// the point at t along the arc, radius k (1: the arc)
    pub fn pt(&self, t: f32, k: f32) -> (f32, f32) {
        let a = (t - 0.5) * self.span;
        (self.cx + self.r * k * a.sin(), self.cy - self.r * k * a.cos())
    }
    pub fn arc(&self, c: &mut Canvas, t0: f32, t1: f32, k: f32, col: u32, thick: f32) {
        let n = ((t1 - t0).abs() * self.span * self.r * k).ceil().max(2.0) as usize;
        let mut j = 0.0;
        while j < thick {
            for i in 0..n {
                let (a, b) = (t0 + (t1 - t0) * i as f32 / n as f32, t0 + (t1 - t0) * (i + 1) as f32 / n as f32);
                let (x0, y0) = self.pt(a, k + j / self.r);
                let (x1, y1) = self.pt(b, k + j / self.r);
                c.line(x0, y0, x1, y1, col, 1.0);
            }
            j += 0.7;
        }
    }
    /// a mark at t from radius k0 to k1
    pub fn tick(&self, c: &mut Canvas, t: f32, k0: f32, k1: f32, col: u32) {
        let (x0, y0) = self.pt(t, k0);
        let (x1, y1) = self.pt(t, k1);
        c.line(x0, y0, x1, y1, col, 1.0);
    }
    /// a label centred at t, radius k
    pub fn label(&self, c: &mut Canvas, t: f32, k: f32, s: &str, col: u32) {
        let (x, y) = self.pt(t, k);
        c.text_c(x as i32, y as i32 - 2 * c.sc as i32, c.sc, s, col);
    }
    /// the needle at t (it may pin past the ends a little)
    pub fn needle(&self, c: &mut Canvas, t: f32, col: u32) {
        let t = t.clamp(-0.04, 1.04);
        let (x0, y0) = self.pt(t, 0.45);
        let (x1, y1) = self.pt(t, 1.06);
        c.line(x0, y0, x1, y1, col, 1.0);
        // the shadow, for depth
        c.line(x0 + 1.5, y0 + 1.0, x1 + 1.5, y1 + 1.0, 0, 0.18);
    }
}

/// A moving coil: a mass on a spring with damping, driven by the rectified current.
/// `wn` its natural frequency (rad/s), `zeta` the damping (1: critical).
#[derive(Clone, Default)]
pub struct Needle {
    pub x: f32,
    pub v: f32,
}

impl Needle {
    /// `n` steps of `dt` toward `drive`; the needle stops at the pins (lo, hi).
    pub fn run(&mut self, drive: f32, wn: f32, zeta: f32, dt: f32, lo: f32, hi: f32) {
        // semi-implicit Euler, stable while wn dt < 1 (the caller steps small enough)
        let a = wn * wn * (drive - self.x) - 2.0 * zeta * wn * self.v;
        self.v += a * dt;
        self.x += self.v * dt;
        if self.x < lo {
            self.x = lo;
            self.v = self.v.max(0.0) * -0.3;
        } else if self.x > hi {
            self.x = hi;
            self.v = self.v.min(0.0) * -0.3;
        }
    }
}

/// A nixie tube at (x, y), `sc` its letters' scale: `ch` lit (or ' ': dark, the stacked
/// numerals faint behind the mesh); `dp` its decimal point.
pub fn nixie(c: &mut Canvas, x: i32, y: i32, sc: usize, ch: char, dp: bool) {
    let s = sc as i32;
    let (w, h) = (4 * s + 4, 6 * s + 6);
    // the glass
    c.rect(x, y, x + w, y + h, 0x1a120c, true);
    c.rect(x, y, x + w, y + h, 0x3a2a1c, false);
    // the mesh
    for yy in (y + 2..y + h - 1).step_by(2) {
        for xx in (x + 2..x + w - 1).step_by(2) {
            c.blend(xx, yy, 0x4a3a2a, 0.5);
        }
    }
    // the other numerals, dark behind
    c.text(x + 2, y + 3, sc, "8", 0x3a2c22);
    if ch != ' ' {
        c.text_glow(x + 2, y + 3, sc, &ch.to_string(), 0xffb060, 0xff5a10, 0.22);
    }
    if dp {
        c.disc((x + w) as f32 - 1.0, (y + h) as f32 - 3.0, s as f32 * 0.6, 0xffa050);
    }
}

// ---------------------------------------------------------------- odds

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

/// Slow wandering: a random walk pulled back to 0 (Ornstein-Uhlenbeck), about 1 / theta s
/// to forget; it stays mostly within +-1.
#[derive(Clone)]
pub struct Wander {
    pub x: f32,
    rng: Rng,
}

impl Wander {
    pub fn new() -> Wander {
        Wander { x: 0.0, rng: Rng::seeded() }
    }
    pub fn step(&mut self, dt: f32, theta: f32) -> f32 {
        let n = self.rng.next() * 1.732;
        self.x += -theta * self.x * dt + n * (2.0 * theta * dt).sqrt();
        self.x = self.x.clamp(-3.5, 3.5);
        self.x
    }
}

impl Default for Wander {
    fn default() -> Self {
        Wander::new()
    }
}

pub fn db(a: f32) -> f32 {
    20.0 * a.max(1e-12).log10()
}
pub fn undb(d: f32) -> f32 {
    10f32.powf(d / 20.0)
}

/// A frequency short, with its unit: 440Hz, 1.25kHz
pub fn hz(f: f32) -> String {
    if f >= 1000.0 {
        format!("{}kHz", fmt(f / 1000.0))
    } else {
        format!("{}Hz", fmt(f))
    }
}

// ---------------------------------------------------------------- the box

enum Drag {
    /// knob k by its readout: where the drag started (y) and its value then (0..1)
    Param(usize, f32, f32),
    Face,
}

/// The box of instrument `I`: export it with `rpd_piece::export!(Inst<I>)`.
pub struct Inst<I: Instrument> {
    pub m: I,
    pub k: Knobs,
    sr: f32,
    c: Canvas,
    vp: Option<(u32, u32)>,
    serial: u64,
    dirty: bool,
    ran: Option<Instant>,
    drawn: Option<Instant>,
    drag: Option<Drag>,
    tabs: Vec<(usize, usize)>,
    reads: Vec<(usize, usize)>,
    rows: [(usize, usize); 3],
    face: Rect,
    e: Emit,
}

impl<I: Instrument> Inst<I> {
    /// Knobs in order and a mode's name, as creation arguments are.
    fn apply(&mut self, args: &[Atom]) -> Result<(), String> {
        let mut k = 0;
        for a in args {
            match a {
                Atom::F(v) => {
                    if k >= I::PARAMS.len() {
                        return Err(format!("{}: {} knobs at most ({})", I::NAME, I::PARAMS.len(), I::PARAMS.iter().map(|p| p.name).collect::<Vec<_>>().join(" ")));
                    }
                    self.k.set(k, *v);
                    k += 1;
                }
                Atom::S(s) => {
                    if !self.k.set_mode(a) {
                        return Err(format!("{}: no mode {s} (modes: {})", I::NAME, I::MODES.join(" ")));
                    }
                }
            }
        }
        Ok(())
    }
    fn state(&self) -> Vec<Atom> {
        let mut v: Vec<Atom> = self.k.p.iter().map(|x| Atom::F((x * 1000.0).round() / 1000.0)).collect();
        if let Some(m) = I::MODES.get(self.k.mode) {
            v.push(Atom::S(m.to_string()));
        }
        v
    }
    fn args(&self) -> String {
        let mut s = I::NAME.to_string();
        for a in self.state() {
            s += &format!(" {a}");
        }
        s
    }
    fn running(&self) -> bool {
        self.ran.is_some_and(|t| t.elapsed().as_secs_f32() < 0.25)
    }

    fn render(&mut self) {
        let (w, h) = match self.vp {
            Some((w, h)) => (w.max(80) as usize, h.max(60) as usize),
            None => (I::W as usize, I::H as usize),
        };
        self.c.resize(w, h);
        let sc = self.c.sc;
        let row = 5 * sc + 8;
        self.rows = [(0, row), (row, h - row), (h - row, h)];
        let c = &mut self.c;
        // the panel
        c.rect(0, 0, w as i32, h as i32, 0x141414, true);
        // the modes: tabs across the top (smaller letters if they don't fit)
        self.tabs.clear();
        if !I::MODES.is_empty() {
            let gap = 3 * sc + 4;
            let mut s = sc;
            while s > 1 && I::MODES.iter().map(|m| tw(m, s) + gap).sum::<usize>() > w - 4 {
                s -= 1;
            }
            let mut x: usize = 4;
            for (k, m) in I::MODES.iter().enumerate() {
                let t = tw(m, s);
                let on = k == self.k.mode;
                if on {
                    c.rect(x as i32 - 2, 2, (x + t + 2) as i32, row as i32 - 2, 0xd8d8d8, true);
                }
                c.text(x as i32, ((row - 5 * s) / 2) as i32, s, m, if on { 0 } else { 0x9a9a9a });
                self.tabs.push((x - 2, x + t + 2));
                x += t + gap;
            }
            // the name at the right, if there's room
            let name = I::NAME.trim_start_matches("te.").trim_end_matches('~');
            if x + tw(name, s) + 6 < w {
                c.text_r(w as i32 - 5, ((row - 5 * s) / 2) as i32, s, name, 0x5a5a5a);
            }
        } else {
            c.text(4, ((row - 5 * sc) / 2) as i32, sc, I::NAME, 0x9a9a9a);
        }
        // the face
        self.face = Rect { x0: 2, y0: self.rows[1].0 as i32, x1: w as i32 - 2, y1: self.rows[1].1 as i32 };
        c.clip = self.face;
        let cx = Ctx { p: &self.k.p, mode: self.k.mode, sr: self.sr };
        let live = self.ran.is_some_and(|t| t.elapsed().as_secs_f32() < 0.25);
        self.m.draw(c, self.face, &cx, live);
        c.unclip();
        // the knobs along the bottom
        self.reads.clear();
        let mk = |short: bool| -> Vec<String> {
            I::PARAMS
                .iter()
                .zip(&self.k.p)
                .map(|(par, v)| format!("{} {}", if short { &par.name[..par.name.len().min(2)] } else { par.name }, par.show(*v)))
                .collect()
        };
        let (ry0, ry1) = self.rows[2];
        let mut items = mk(false);
        let mut s = sc;
        let width = |it: &Vec<String>, s: usize| it.iter().map(|t| tw(t, s) + 8 * s).sum::<usize>();
        while s > 1 && width(&items, s) > w - 4 {
            s -= 1;
        }
        if width(&items, s) > w - 4 {
            items = mk(true);
        }
        let mut x: usize = 4;
        for (k, t) in items.iter().enumerate() {
            let col = if matches!(self.drag, Some(Drag::Param(j, ..)) if j == k) { 0xffffff } else { 0x9a9a9a };
            c.text(x as i32, (ry0 + (ry1 - ry0 - 5 * s) / 2) as i32, s, t, col);
            self.reads.push((x.saturating_sub(3), x + tw(t, s) + 3));
            x += tw(t, s) + 8 * s;
        }
        c.rect(0, 0, w as i32, h as i32, 0x5a5a5a, false);
        self.serial += 1;
        self.dirty = false;
        self.k.changed = false;
        self.drawn = Some(Instant::now());
    }
    fn pt(&self, kind: EventKind, x: f32, y: f32, dy: f32, mods: u32) -> Pt {
        let f = self.face;
        Pt { kind, u: (x - f.x0 as f32) / f.w().max(1) as f32, v: (y - f.y0 as f32) / f.h().max(1) as f32, dy, mods }
    }
}

impl<I: Instrument> Piece for Inst<I> {
    const NAME: &'static str = I::NAME;
    const CATEGORY: &'static str = "audio";
    const ABOUT: &'static str = I::ABOUT;

    fn icon() -> Option<Vec<u32>> {
        let v = I::icon();
        (v.len() >= ICON * ICON).then_some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        assert!(I::PARAMS.len() <= 8);
        let sr = if cx.sr > 0.0 { cx.sr as f32 } else { 48000.0 };
        let mut o = Inst {
            m: I::new(sr),
            k: Knobs::new(I::PARAMS, I::MODES),
            sr,
            c: Canvas::new(),
            vp: None,
            serial: 0,
            dirty: true,
            ran: None,
            drawn: None,
            drag: None,
            tabs: Vec::new(),
            reads: Vec::new(),
            rows: [(0, 0); 3],
            face: Rect { x0: 0, y0: 0, x1: 1, y1: 1 },
            e: Emit::default(),
        };
        o.apply(args)?;
        Ok(o)
    }

    fn shape(&self) -> Shape {
        Shape {
            inlets: I::SIG_IN.max(1) as u32,
            outlets: (I::SIG_OUT + I::OUTLETS) as u32,
            sig_in: I::SIG_IN as u32,
            sig_out: I::SIG_OUT as u32,
            tick: 0,
        }
    }

    fn msg(&mut self, inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let f0 = args.first().and_then(|a| a.f());
        if inlet > 0 {
            o.error(&format!("{}: inlet {inlet} takes a signal", I::NAME));
            return;
        }
        if let Some(k) = I::PARAMS.iter().position(|p| p.name == sel) {
            match f0 {
                Some(v) => self.k.set(k, v),
                None => o.error(&format!("{}: {sel} needs a number", I::NAME)),
            }
        } else {
            match sel {
                "float" => match (I::FLOAT, f0) {
                    (Some(k), Some(v)) => self.k.set(k, v),
                    _ => o.error(&format!("{}: no method for float", I::NAME)),
                },
                "bang" => self.m.bang(&mut self.k, &mut self.e),
                "clear" | "reset" => self.m.clear(),
                "print" => {
                    let s = self.args();
                    o.post(&s)
                }
                "mode" => {
                    if !args.first().is_some_and(|a| self.k.set_mode(a)) {
                        o.error(&format!("{}: modes: {}", I::NAME, I::MODES.join(" ")));
                    }
                }
                s if I::MODES.contains(&s) => {
                    self.k.set_mode(&Atom::S(s.to_string()));
                }
                _ => {
                    if !self.m.msg(sel, args, &mut self.k, &mut self.e) {
                        o.error(&format!(
                            "{}: no method for '{sel}' (knobs: {}{}{})",
                            I::NAME,
                            I::PARAMS.iter().map(|p| p.name).collect::<Vec<_>>().join(" "),
                            if I::MODES.is_empty() { "" } else { "; modes: " },
                            I::MODES.join(" ")
                        ))
                    }
                }
            }
        }
        if self.k.changed {
            self.dirty = true;
        }
        self.e.flush(o);
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        if sr > 0.0 && (sr as f32 - self.sr).abs() > 0.5 {
            self.sr = sr as f32;
            self.m = I::new(self.sr);
            self.dirty = true;
        }
    }

    fn perform(&mut self, ins: &[f32], outs: &mut [f32], n: usize, o: &mut Out) {
        let cx = Ctx { p: &self.k.p, mode: self.k.mode, sr: self.sr };
        self.m.process(ins, outs, n, &cx, &mut self.e);
        self.ran = Some(Instant::now());
        self.e.flush(o);
    }

    fn view(&mut self) -> Option<View<'_>> {
        let since = self.drawn.map_or(1.0, |t| t.elapsed().as_secs_f32());
        if self.dirty || self.k.changed || self.c.px.is_empty() || ((self.running() || self.m.moving()) && since >= 1.0 / 30.0) {
            self.render();
        }
        Some(View { w: self.c.w as u32, h: self.c.h as u32, px: &self.c.px, serial: self.serial, bw: I::W, bh: I::H })
    }

    fn event(&mut self, ev: &Event) {
        let (x, y) = (ev.x, ev.y);
        let inrow = |r: (usize, usize)| y >= r.0 as f32 && y < r.1 as f32;
        let at = |v: &Vec<(usize, usize)>| v.iter().position(|&(a, b)| x >= a as f32 && x < b as f32);
        match ev.kind {
            EventKind::Down if ev.button == 1 => {
                if inrow(self.rows[0]) {
                    if let Some(k) = at(&self.tabs) {
                        self.k.set_mode(&Atom::F(k as f32));
                    }
                } else if inrow(self.rows[2]) {
                    if let Some(k) = at(&self.reads) {
                        self.drag = Some(Drag::Param(k, y, I::PARAMS[k].norm(self.k.p[k])));
                        self.dirty = true;
                    }
                } else {
                    let p = self.pt(EventKind::Down, x, y, 0.0, ev.mods);
                    if self.m.point(&p, &mut self.k) {
                        self.drag = Some(Drag::Face);
                    }
                }
            }
            EventKind::Move => match self.drag {
                Some(Drag::Param(k, y0, t0)) => {
                    // 200 pixels up: the whole range
                    let par = I::PARAMS[k];
                    self.k.set(k, par.at(t0 + (y0 - y) / 200.0));
                }
                Some(Drag::Face) => {
                    let p = self.pt(EventKind::Move, x, y, 0.0, ev.mods);
                    self.m.point(&p, &mut self.k);
                }
                None => {}
            },
            EventKind::Up => {
                if let Some(Drag::Face) = self.drag {
                    let p = self.pt(EventKind::Up, x, y, 0.0, ev.mods);
                    self.m.point(&p, &mut self.k);
                }
                if self.drag.take().is_some() {
                    self.dirty = true;
                }
            }
            EventKind::Wheel => {
                let fine = ev.mods & 1 != 0;
                if inrow(self.rows[2]) {
                    if let Some(k) = at(&self.reads) {
                        let v = I::PARAMS[k].nudge(self.k.p[k], -ev.dy.signum(), fine);
                        self.k.set(k, v);
                    }
                } else if inrow(self.rows[1]) {
                    let p = self.pt(EventKind::Wheel, x, y, ev.dy, ev.mods);
                    if !self.m.point(&p, &mut self.k) && !I::PARAMS.is_empty() {
                        let v = I::PARAMS[0].nudge(self.k.p[0], -ev.dy.signum(), fine);
                        self.k.set(0, v);
                    }
                }
            }
            EventKind::Viewport => {
                self.vp = (ev.x > 0.0 && ev.y > 0.0).then_some((ev.x as u32, ev.y as u32));
                self.dirty = true;
            }
            _ => {}
        }
        if self.k.changed {
            self.dirty = true;
        }
    }

    fn save_state(&mut self) -> Option<Vec<Atom>> {
        Some(self.state())
    }

    fn restore_state(&mut self, state: &[Atom]) {
        let _ = self.apply(state);
    }
}

/// An empty icon to draw on, and a pen for it.
pub fn icon_canvas() -> Canvas {
    let mut c = Canvas::new();
    c.resize(ICON, ICON);
    c.sc = 1;
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steps() {
        let p = Param::steps("range", &[0.1, 0.3, 1.0, 3.0], 1.0, "%");
        assert_eq!(p.clamp(0.25), 0.3);
        assert_eq!(p.nudge(1.0, 1.0, false), 3.0);
        assert_eq!(p.nudge(0.1, -1.0, false), 0.1);
        assert_eq!(p.show(0.3), ".30%");
    }
}
