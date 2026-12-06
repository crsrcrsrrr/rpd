//! [field]: a rhythm field. A 32 x 32 grid of positions inside a one-cell perimeter.
//! Signals (movers) travel the grid, each at its own speed (cells per step: a 0..127 float into a
//! manifestor's inlet, 32 = one cell a step, 0 = none; an emitter's `speed`), and light up the dots they pass (faster: brighter);
//! several on one position draw a ring each around its dot. Sensors fire when one arrives: they send the inlet number the signal came from.
//!
//! - the **perimeter** is where the box's ports show: an inlet source (manifestor) there is
//!   inlet k+1: any message into it sends a mover from each of its cells, in that cell's
//!   direction (into the field; the corners emit diagonally).  A signal reaching a
//!   manifestor passes through it (it doesn't fire it) and leaves the field, and the manifestor
//!   turns 45 degrees on to its next way into the field (see turn_source); a sensor there is a
//!   way out that catches movers leaving the field.
//! - **inside**: emitters (send a mover every `period` steps, on the clock), redirectors
//!   (a mover entering takes their direction), carousels (a redirector that turns on by
//!   `turn` eighths of a circle after each signal, 90 degrees by default), mirrors (reflect
//!   signals by the law of reflection: at 0 / 45 / 90 / 135 degrees, two-sided), walls (absorb any signal that touches them, silently; painted as
//!   lines), accelerators / decelerators (a signal through goes 1.25 .. 4 times faster /
//!   slower; drawn as arrows out / in), splitters (a signal passes through and a copy
//!   leaves in the splitter's direction) and sensors.
//! - sensors absorb the signal (S) or let it go on (T, through); either way they fire.
//! - every sensor is an outlet: sensor n sends out of outlet n + 1 a list
//!   `source-inlet velocity age` for each signal that hits it: the inlet it came from (k + 1
//!   for manifestor k, 0 for an emitter's), its speed in 0..127 units (32: a cell a step)
//!   and ms since it was shot. Cells painted in one stroke are one
//!   sensor (or one source), so a wide sensor is still one outlet.
//! - outlet 0 bundles them all: every hit as `sensor source-inlet velocity age` (after the
//!   sensor's own outlet), for [route] or to record the whole field from one cord; it stays
//!   put as sensors come and go.
//!
//! `gen` / `generate [seed]` (G in the view) rerolls: fills the inside by wave function collapse, learning
//! from the layout as last made by hand together with a built-in example that has every
//! type (only the built-in one when the field is near empty);
//! `ungenerate` (U) undoes it.  It also places manifestors around the sides, four unless
//! `manifestors n` says otherwise (a reroll moves them, keeping their inlet numbers); the
//! rest of the perimeter stays.  Wall ends then grow into long walls, and emitters are
//! added or slowed until a silent run of the field gives about `rate r` triggers a second
//! (5 unless set; 0: no tuning).  `stats` posts the field in numbers.
//!
//! `pregen [n]` makes n fields (30 unless set) ahead, on threads, so the audio goes on.
//! PICK (P, `choose 1 / 0`, `pick` alone) shows them over the field, best first, each
//! with its triggers a second and randomness: click one to take it (right-click / Escape
//! closes; GEN there makes 30 new ones).  `pick k` takes the k-th best (0: the best).
//! With fields made ahead, GEN takes the best one not taken yet, at once; without, it
//! generates now and (in the editor) starts 30 more for the next GENs.  Editing the field
//! or the generation settings drops them.
//!
//! A panel at the field's right holds every thing: click one to take it as the tool, or
//! drag it into the field to put one there.  Under them, GEN (a generation, as G) and AUTO
//! (lit while on; also `auto 1 / 0`): every manifestor then shoots by itself every 1 .. 8
//! steps at random, with a random velocity 1 .. 127, as if its inlet were played.
//!
//! `bounce 1` makes the perimeter a mirror: signals reflect off it instead of leaving
//! (sensors on it still take them), 4 times at most per signal (`bounces n` sets it), then
//! the signal goes out; `bounce 0` lets them out again.
//!
//! Inlet 0 takes control messages. Steps come from the box's own clock (`bpm`, `div` steps
//! per beat), from MIDI clock (`clock`, 24 pulses a beat; `start` / `stop` / `continue`)
//! or from `bang`. Arguments: [field <name> <bpm>]. The layout is saved in the patch (an
//! `#A _state` record after the box, written when the patch is saved), so any [field] comes
//! back as it was. With a name it is also kept in `<name>.field` beside the patch, saved on
//! every edit; that file wins when both are there, and is written back from the patch if it
//! was lost. Positions in messages and the file are 0..31 inside; the perimeter is -1 and 32.
//!
//! Directions: right, downright, down, downleft, left, upleft, up, upright (or 0..7).
//! In the view: E emitter, R redirector, C carousel, M mirror, W wall (drag paints lines), A accelerator, D decelerator, Y splitter, + (or I) inlet manifestor, S absorbing sensor, T through sensor, X erase; arrows set the
//! direction of new emitters / redirectors (and of the thing under the pointer); click places
//! (click an emitter or redirector to turn it 45 degrees; click a + to shoot it), drag paints; the wheel changes an emitter's
//! period (Shift: its speed), a carousel's turn, a mirror's angle, an accelerator's factor or a source's / sensor's number; Space starts / stops; right-click: menu.

use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, Ui, View};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

mod wfc;

/// positions per side inside the perimeter
const N: usize = 32;
/// positions per side with the perimeter
const G: usize = N + 2;
/// cell size in pixels in the box (the split pane picks its own)
const BOX_CELL: u32 = 16;
/// most movers alive at once (the oldest go first)
const MAX_MOVERS: usize = 8192;
/// steps a sensor stays lit after a hit
const FLASH: u8 = 2;
/// most inlet sources / sensors (so inlets / outlets)
const MAX_NUM: u16 = 64;
/// direction steps, clockwise in 45 degree steps from right
const DIRS: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
const DIR_NAMES: [&str; 8] = ["right", "downright", "down", "downleft", "left", "upleft", "up", "upright"];

#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Empty,
    /// inside: sends a mover in `dir` every `period` steps; `count` steps since the last
    Emitter { dir: u8, period: u16, count: u16, speed: f32 },
    /// inside: a mover entering turns to `dir`
    Redirect { dir: u8 },
    /// inside: a carousel -- a mover entering turns to `dir`, then `dir` moves on by `turn`
    /// eighths of a circle (clockwise), so each signal leaves a different way
    Carousel { dir: u8, turn: u8 },
    /// inside: a two-sided mirror along `axis` (eighths of a circle, clockwise from
    /// horizontal: 0 is -, 1 is \, 2 is |, 3 is /).  A mover is reflected: the part of its
    /// way along the mirror stays, the part across it flips (direction 2 * axis - dir).
    Mirror { axis: u8 },
    /// inside: a wall -- any signal that touches it is gone (no bang).  Painted as lines;
    /// a diagonal step between two walls meeting at a corner touches them too.
    Wall,
    /// inside: an accelerator (`up`) or decelerator: a signal passing through goes
    /// MULTS[k] times faster (or slower), same direction
    Speed { up: bool, k: u8 },
    /// inside: a splitter -- a signal passes straight through, and a copy of it (same
    /// speed, inlet, age) leaves in `dir`
    Split { dir: u8 },
    /// perimeter: inlet `num` + 1 sends a mover in `dir` (into the field) from here
    Source { num: u16, dir: u8 },
    /// bangs outlet `num` when a mover arrives; lit for `flash` more steps
    /// `through`: the mover goes on (a pass-through sensor); else the sensor absorbs it.
    /// All cells of one sensor (number) have the same type.
    Sensor { num: u16, flash: u8, through: bool },
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Emitter,
    Redirect,
    Carousel,
    Mirror,
    Wall,
    Accel,
    Decel,
    Split,
    Source,
    Sensor,
    Through,
    Erase,
}

const TOOLS: [(Tool, &str); 12] =
    [(Tool::Emitter, "emitter"), (Tool::Redirect, "redirector"), (Tool::Carousel, "carousel"), (Tool::Mirror, "mirror"), (Tool::Wall, "wall"), (Tool::Accel, "accelerator"), (Tool::Decel, "decelerator"), (Tool::Split, "splitter"), (Tool::Source, "+ inlet manifestor"), (Tool::Sensor, "sensor (absorb)"), (Tool::Through, "sensor (through)"), (Tool::Erase, "erase")];

/// a moving thing: position (with the perimeter, 0..G), direction and speed
#[derive(Clone, Copy)]
struct Mover {
    x: i32,
    y: i32,
    dir: u8,
    /// cells per step (0.5: one cell every other step, 2: two cells a step)
    speed: f32,
    /// distance gone towards the next cell (0..1)
    acc: f32,
    /// the inlet it came from: k + 1 for manifestor k, 0 for an emitter's.  Sensors send it.
    src: u16,
    /// steps of time since it was shot (at the cell it is crossing into, during `cross`)
    age: f32,
    /// times it has bounced off the perimeter
    bounced: u8,
}

/// A sensor hit: the sensor, and the signal's inlet, speed (cells per step) and age (steps).
#[derive(Clone, Copy, PartialEq)]
struct Hit {
    sensor: u16,
    src: u16,
    speed: f32,
    age: f32,
}

/// A mirror's angle in degrees, counterclockwise from horizontal as on paper (0 -, 45 /,
/// 90 |, 135 \), to its axis (eighths clockwise, as directions are on screen), and back.
fn axis_of_deg(deg: f32) -> u8 {
    ((8 - ((deg / 45.0).round() as i32).rem_euclid(8)) % 4) as u8
}
fn deg_of_axis(axis: u8) -> u32 {
    ((8 - axis as u32) % 4) * 45
}

/// The mark where a signal hit a wall (only drawn, as an X; position in cells).
#[derive(Clone, Copy)]
struct Shard {
    x: f32,
    y: f32,
    /// cells per second
    vx: f32,
    vy: f32,
    /// seconds left, of `life0`
    life: f32,
    life0: f32,
}

/// seconds an X stays where a signal hit a wall, and most marks at once
const X_LIFE: f32 = 0.5;
const MAX_SHARDS: usize = 3000;

/// a manifestor inlet's 0..127 value per cell per step of speed (32: one cell a step)
const IN_UNIT: f32 = 32.0;

/// the speed factors of accelerators / decelerators (the wheel steps through them)
const MULTS: [f32; 5] = [1.25, 1.5, 2.0, 3.0, 4.0];
/// a factor to the nearest of MULTS
fn mult_k(f: f32) -> u8 {
    (0..MULTS.len()).min_by(|&a, &b| (MULTS[a] - f).abs().total_cmp(&(MULTS[b] - f).abs())).unwrap_or(2) as u8
}

/// signal speeds, cells per step
const SPEED_MIN: f32 = 1.0 / 16.0;
const SPEED_MAX: f32 = 8.0;
/// a speed from a message or file, in range
fn speed_of(v: f32) -> f32 {
    if v.is_finite() { v.clamp(SPEED_MIN, SPEED_MAX) } else { 1.0 }
}

/// Is (x, y) on the perimeter?  (positions with the perimeter, 0..G)
fn on_edge(x: usize, y: usize) -> bool {
    x == 0 || y == 0 || x == G - 1 || y == G - 1
}

/// The straight way into the field from perimeter position (x, y) (diagonal at the
/// corners); None inside.
fn inward(x: usize, y: usize) -> Option<u8> {
    let (l, t, r, b) = (x == 0, y == 0, x == G - 1, y == G - 1);
    Some(match (l, t, r, b) {
        (true, true, _, _) => 1,
        (_, true, true, _) => 3,
        (_, _, true, true) => 5,
        (true, _, _, true) => 7,
        (true, ..) => 0,
        (_, true, ..) => 2,
        (_, _, true, _) => 4,
        (_, _, _, true) => 6,
        _ => return None,
    })
}

/// Does a step in `dir` from (x, y) land inside the field?
fn enters(x: usize, y: usize, dir: u8) -> bool {
    let (dx, dy) = DIRS[dir as usize % 8];
    let (x, y) = (x as i32 + dx, y as i32 + dy);
    x >= 1 && y >= 1 && x <= N as i32 && y <= N as i32
}

/// A manifestor at (x, y) hit by a signal: its way turns 45 degrees clockwise, on to the
/// next one that still leads into the field (it fans across its side; a corner has one).
fn turn_source(x: usize, y: usize, dir: u8) -> u8 {
    (1..=8).map(|k| (dir + k) % 8).find(|&d| enters(x, y, d)).unwrap_or(dir)
}

fn dir_of(a: &Atom) -> Option<u8> {
    match a {
        Atom::F(f) => Some((*f as i32).rem_euclid(8) as u8),
        Atom::S(s) => DIR_NAMES.iter().position(|d| d == s).map(|i| i as u8),
    }
}

/// One cell of a mover's way (turning, hitting sensors and walls): false when
/// it ends there.  Sensors hit are added to `hits` (sensor, the mover's inlet), wall
/// impacts to `impacts`, copies made by splitters to `spawn`.
/// the panel's width, in cells
const PANEL: usize = 5;

/// Panel slot `k` (a thing, 2 cells square): x0, y0, x1, y1 in view pixels.  Two columns.
fn slot(cell: u32, k: usize) -> (u32, u32, u32, u32) {
    let c = cell;
    let x0 = G as u32 * c + c / 3 + (k as u32 % 2) * (2 * c + c / 3);
    let y0 = c / 2 + (k as u32 / 2) * c * 5 / 2;
    (x0, y0, x0 + 2 * c, y0 + 2 * c)
}

/// The panel's buttons under the things: GEN, AUTO, PICK (x0, y0, x1, y1).
fn buttons(cell: u32) -> [(u32, u32, u32, u32); 3] {
    let c = cell;
    let (x0, x1) = (G as u32 * c + c / 3, G as u32 * c + c * 14 / 3);
    let y = c / 2 + (TOOLS.len() as u32).div_ceil(2) * c * 5 / 2 + c;
    [(x0, y, x1, y + c * 2), (x0, y + c * 5 / 2, x1, y + c * 9 / 2), (x0, y + c * 5, x1, y + c * 7)]
}

/// A 3 x 5 letter (rows, top first; bit 2 the left column).
fn glyph(ch: char) -> [u8; 5] {
    match ch {
        'G' => [0b111, 0b100, 0b101, 0b101, 0b111],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        'N' => [0b101, 0b111, 0b111, 0b101, 0b101],
        'A' => [0b010, 0b101, 0b111, 0b101, 0b101],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'O' => [0b111, 0b101, 0b101, 0b101, 0b111],
        'P' => [0b111, 0b101, 0b111, 0b100, 0b100],
        'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        'C' => [0b111, 0b100, 0b100, 0b100, 0b111],
        'K' => [0b101, 0b110, 0b100, 0b110, 0b101],
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        '.' => [0, 0, 0, 0, 0b010],
        '/' => [0b001, 0b001, 0b010, 0b100, 0b100],
        _ => [0; 5],
    }
}

/// A field made ahead of time (`pregen`), waiting to be picked.
struct Cand {
    /// its place in the run (and its seed)
    id: usize,
    cells: Vec<Cell>,
    gen_src: Vec<usize>,
    /// triggers a second, randomness 0..1 (see sim), and the score they make
    rate: f32,
    rand: f32,
    score: f32,
    /// picked already (GEN takes the best one not picked yet)
    used: bool,
}

/// fields made ahead by `pregen` when no number is given
const POOL: usize = 30;
/// the chooser's grid of fields (columns, rows)
const CH_COLS: usize = 6;
const CH_ROWS: usize = 5;

/// A cell's shade in the chooser's small pictures.
fn shade(c: Cell, edge: bool) -> u32 {
    match c {
        Cell::Empty => if edge { 0x000000 } else { 0x161616 },
        Cell::Emitter { .. } | Cell::Source { .. } => 0xffffff,
        Cell::Wall => 0xa8a8a8,
        Cell::Mirror { .. } => 0xc8c8c8,
        Cell::Sensor { .. } => 0x6c6c6c,
        Cell::Speed { .. } => 0x707070,
        Cell::Redirect { .. } | Cell::Carousel { .. } | Cell::Split { .. } => 0x8c8c8c,
    }
}

/// `t` in 3 x 5 letters, `sc` pixels each, its top left at (x, y) of a picture `ww` wide.
fn text(out: &mut [u32], ww: usize, x: usize, y: usize, sc: usize, t: &str, col: u32) {
    for (j, ch) in t.chars().enumerate() {
        let g = glyph(ch);
        for r in 0..5 {
            for q in 0..3 {
                if g[r] >> (2 - q) & 1 == 1 {
                    for a in 0..sc {
                        for b in 0..sc {
                            if let Some(p) = out.get_mut((y + r * sc + a) * ww + x + (j * 4 + q) * sc + b) {
                                *p = col;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// layouts made per generation (the most random one is kept)
const GEN_TRIES: usize = 3;
/// placings of the manifestors tried per layout
const PLACE_TRIES: usize = 4;

/// How random a run of triggers is, 0 .. 1: 0 when they repeat (some shift lines them up
/// with themselves), 1 when no shift matches them better than chance would.
fn aperiodic(on: &[bool]) -> f32 {
    let n = on.len();
    let total = on.iter().filter(|&&b| b).count();
    if total < 3 {
        return 0.0;
    }
    let p = total as f32 / n as f32;
    if p >= 1.0 {
        return 0.0;
    }
    let mut worst = 0f32;
    for lag in 1..n / 2 {
        let (mut both, mut from) = (0, 0);
        for t in 0..n - lag {
            if on[t] {
                from += 1;
                if on[t + lag] {
                    both += 1;
                }
            }
        }
        if from > 0 {
            worst = worst.max(both as f32 / from as f32);
        }
    }
    ((1.0 - worst) / (1.0 - p)).clamp(0.0, 1.0)
}

fn cross(cells: &mut [Cell], hits: &mut Vec<Hit>, impacts: &mut Vec<(f32, f32, u8)>, spawn: &mut Vec<Mover>, bounce: u8, m: &mut Mover) -> bool {
        let (mut dx, mut dy) = DIRS[m.dir as usize];
        // the perimeter as a mirror (`bounce`): a step onto it (or out of the field) is
        // reflected -- the part across the edge flips, both at a corner -- unless it is onto a
        // sensor, which takes the signal as usual.  A signal bounces `bounce` times at most,
        // then goes out as without bouncing.
        if m.bounced < bounce {
            let (nx, ny) = (m.x + dx, m.y + dy);
            let outside = nx < 0 || ny < 0 || nx >= G as i32 || ny >= G as i32;
            let sensor = !outside && matches!(cells[ny as usize * G + nx as usize], Cell::Sensor { .. });
            if outside || (on_edge(nx as usize, ny as usize) && !sensor) {
                // bouncing off a manifestor hits it: it turns
                if !outside {
                    if let Cell::Source { dir, .. } = &mut cells[ny as usize * G + nx as usize] {
                        *dir = turn_source(nx as usize, ny as usize, *dir);
                    }
                }
                if nx <= 0 || nx >= G as i32 - 1 {
                    dx = -dx;
                }
                if ny <= 0 || ny >= G as i32 - 1 {
                    dy = -dy;
                }
                m.dir = DIRS.iter().position(|&d| d == (dx, dy)).unwrap_or(m.dir as usize) as u8;
                m.bounced += 1;
            }
        }
        // squeezing diagonally between two walls that meet at a corner: touched, gone
        if dx != 0 && dy != 0 {
            let wall = |x: i32, y: i32| x >= 0 && y >= 0 && x < G as i32 && y < G as i32 && cells[y as usize * G + x as usize] == Cell::Wall;
            if wall(m.x + dx, m.y) && wall(m.x, m.y + dy) {
                impacts.push((m.x as f32 + dx as f32 * 0.5, m.y as f32 + dy as f32 * 0.5, m.dir));
                return false;
            }
        }
        m.x += dx;
        m.y += dy;
        if m.x < 0 || m.y < 0 || m.x >= G as i32 || m.y >= G as i32 {
            return false;
        }
        let (x, y) = (m.x as usize, m.y as usize);
        match &mut cells[y * G + x] {
            Cell::Sensor { num, flash, through } => {
                *flash = FLASH;
                if !hits.iter().any(|h| h.sensor == *num && h.src == m.src) {
                    hits.push(Hit { sensor: *num, src: m.src, speed: m.speed, age: m.age });
                }
                // a through sensor lets it go on
                *through
            }
            Cell::Redirect { dir } => {
                m.dir = *dir;
                true
            }
            Cell::Carousel { dir, turn } => {
                m.dir = *dir;
                *dir = (*dir + *turn) % 8;
                true
            }
            Cell::Mirror { axis } => {
                m.dir = (2 * *axis + 8 - m.dir) % 8;
                true
            }
            Cell::Split { dir } => {
                if *dir != m.dir {
                    // the copy: from here, with the distance it has gone past this cell
                    let mut c = *m;
                    c.dir = *dir;
                    c.age = m.age + m.acc / m.speed.max(1e-6);
                    spawn.push(c);
                }
                true
            }
            Cell::Speed { up, k } => {
                let f = MULTS[*k as usize % MULTS.len()];
                m.speed = speed_of(if *up { m.speed * f } else { m.speed / f });
                true
            }
            // walls nullify every signal that reaches them
            Cell::Wall => {
                // marked right on the wall it hit
                impacts.push((m.x as f32, m.y as f32, m.dir));
                false
            }
            // a manifestor lets it pass without firing, but turns (45 degrees on, see turn_source)
            Cell::Source { dir, .. } => {
                *dir = turn_source(x, y, *dir);
                true
            }
            // anything else lets it pass.  On the
            // perimeter it shows for this step, and its next step takes it out of the field
            _ => true,
        }
}

/// The example generation learns from when the field has (almost) nothing in it: walls in
/// lines and corners, sensors beside them, mirrors, redirectors and carousels in the open.
/// . empty  # wall  - \ | / mirrors  > v < ^ redirectors  o carousel  s sensor 0
/// t through sensor 1  E U emitters (right, up; every 4 steps)  A D accelerator, decelerator  Y splitter (down)
const EXAMPLE: [&str; 16] = [
    "................",
    "..####....../...",
    "..#..s.....A....",
    "..#.........>...",
    r"......\.........",
    ".E........####..",
    "...o.......t#...",
    ".....Y......#...",
    "..-.....D.......",
    "......#####.....",
    ".........v......",
    r"..\..........o..",
    "...A....../.....",
    "...s##.......U..",
    ".....#....|..D..",
    "................",
];

/// A random number 0..1 from a xorshift state.
fn next_rand(r: &mut u32) -> f32 {
    *r ^= *r << 13;
    *r ^= *r >> 17;
    *r ^= *r << 5;
    (*r >> 8) as f32 / (1u32 << 24) as f32
}

fn builtin_example() -> (Vec<Cell>, usize, usize) {
    let h = EXAMPLE.len();
    let w = EXAMPLE[0].len();
    let cells = EXAMPLE
        .iter()
        .flat_map(|row| row.chars())
        .map(|ch| match ch {
            '#' => Cell::Wall,
            '-' => Cell::Mirror { axis: 0 },
            '\\' => Cell::Mirror { axis: 1 },
            '|' => Cell::Mirror { axis: 2 },
            '/' => Cell::Mirror { axis: 3 },
            '>' => Cell::Redirect { dir: 0 },
            'v' => Cell::Redirect { dir: 2 },
            '<' => Cell::Redirect { dir: 4 },
            '^' => Cell::Redirect { dir: 6 },
            'o' => Cell::Carousel { dir: 0, turn: 2 },
            's' => Cell::Sensor { num: 0, flash: 0, through: false },
            't' => Cell::Sensor { num: 1, flash: 0, through: true },
            'E' => Cell::Emitter { dir: 0, period: 4, count: 0, speed: 1.0 },
            'U' => Cell::Emitter { dir: 6, period: 4, count: 0, speed: 1.0 },
            'Y' => Cell::Split { dir: 2 },
            'A' => Cell::Speed { up: true, k: 2 },
            'D' => Cell::Speed { up: false, k: 2 },
            _ => Cell::Empty,
        })
        .collect();
    (cells, w, h)
}

struct Field {
    /// G x G cells, row by row (the perimeter included)
    cells: Vec<Cell>,
    movers: Vec<Mover>,
    /// steps since start / reset
    steps: u64,
    /// the internal clock: beats per minute
    bpm: f64,
    /// steps per beat
    div: f64,
    /// fraction of a step done (internal clock or MIDI clock)
    phase: f64,
    /// steps come from `clock` pulses, not the internal clock
    ext: bool,
    /// the clock runs (start / stop)
    running: bool,
    /// sample rate, for the scheduler tick's length (64 samples)
    sr: f64,
    /// the layout file, if the box has a name
    file: Option<PathBuf>,
    /// not a -batch / -check run: may write the file
    live: bool,
    /// the layout came from the file (then the copy kept in the patch isn't needed)
    from_file: bool,
    /// hits since they were last sent: (sensor, inlet the signal came from)
    hits: Vec<Hit>,
    /// hits made by a shot outside the clock (a click), not sent yet
    pending: Vec<Hit>,
    /// cells movers went through in the last step (x, y, brightness 0..255): drawn so a
    /// fast mover lights every dot on its way
    trail: Vec<(u8, u8, u8)>,
    // ---- editing
    tool: Tool,
    /// direction for new emitters and redirectors
    tool_dir: u8,
    /// period for new emitters, in steps
    tool_period: u16,
    /// axis for new mirrors (see Cell::Mirror)
    tool_axis: u8,
    /// cell under the pointer
    hover: Option<(usize, usize)>,
    /// left button held: last cell painted
    paint: Option<(usize, usize)>,
    /// the number the stroke being painted gives sources / sensors
    stroke_num: Option<u16>,
    /// a right-click asked for the menu at this view point
    menu: Option<(f32, f32)>,
    // ---- view
    /// split pane size in pixels, or None in the box
    vp: Option<(u32, u32)>,
    /// cell size the view is drawn at
    cell: u32,
    px: Vec<u32>,
    serial: u64,
    /// the picture is out of date
    dirty: bool,
    // ---- the wall-hit marks
    /// where signals hit walls in the last step(s): position in cells and the way they went
    impacts: Vec<(f32, f32, u8)>,
    shards: Vec<Shard>,
    /// when the shards last moved
    shard_t: Instant,
    /// the effect's random numbers (a xorshift state)
    rng: u32,
    // ---- generation
    /// the layout generation learns from (the interior as last edited by hand); None: take
    /// the interior as it is at the next `generate`
    example: Option<Vec<Cell>>,
    /// the cells before the last generation (for undo)
    before: Option<Vec<Cell>>,
    /// manifestors the last generation placed (cell index): the next one moves them
    gen_src: Vec<usize>,
    /// how many manifestors a generation places (`manifestors n`, 4 at first)
    gen_n: usize,
    /// emitter triggers a second a generation aims at (`rate r`, 5 at first; 0: as it comes)
    rate: f32,
    /// the perimeter reflects signals like a mirror (`bounce 1`), instead of letting them out
    bounce: bool,
    /// how many times a signal may bounce (`bounces n`, 4 at first)
    bounces: u8,
    /// auto (`auto 1`, the AUTO button): every manifestor shoots by itself, at random times
    /// with random velocities, as if its inlet were played
    auto: bool,
    /// auto: steps until each manifestor (by number) shoots next
    auto_wait: Vec<(u16, u32)>,
    /// a panel button held down (lit until let go): 0 GEN, 1 AUTO
    pressed: Option<usize>,
    /// a thing being dragged from the panel (an index in TOOLS)
    drag: Option<usize>,
    /// the panel's pictures of the things, 2 cells square each, and the cell size they are for
    icons: Vec<u32>,
    icon_cell: u32,
    /// the whole picture: the field, the panel at its right
    out: Vec<u32>,
    // ---- fields made ahead (`pregen`) and the chooser
    /// made so far, best first
    pool: Vec<Cand>,
    /// how many the run in progress makes
    pool_n: usize,
    /// the run in progress: its results, and its stop flag
    pool_rx: Option<mpsc::Receiver<Cand>>,
    pool_stop: Arc<AtomicBool>,
    /// changes to what generation starts from (hand edits, settings); the pool's value
    epoch: u64,
    pool_epoch: u64,
    /// the chooser is open (PICK, P, `choose`): the field area shows the pool
    choosing: bool,
    /// the chooser's slot under the pointer
    ch_hover: Option<usize>,
    /// the id of the pool's field in the field now
    chosen: Option<usize>,
}

impl Drop for Field {
    fn drop(&mut self) {
        self.pool_stop.store(true, Ordering::Relaxed);
    }
}

impl Field {
    fn at(&mut self, x: usize, y: usize) -> &mut Cell {
        &mut self.cells[y * G + x]
    }

    /// The lowest number no source (`src`) or sensor uses.
    fn free_num(&self, src: bool) -> u16 {
        let used = |n: u16| {
            self.cells.iter().any(|c| match *c {
                Cell::Source { num, .. } => src && num == n,
                Cell::Sensor { num, .. } => !src && num == n,
                _ => false,
            })
        };
        (0..MAX_NUM).find(|&n| !used(n)).unwrap_or(MAX_NUM - 1)
    }

    /// (sources, sensors): one past the highest number of each
    fn counts(&self) -> (u32, u32) {
        let (mut i, mut o) = (0, 0);
        for c in &self.cells {
            match *c {
                Cell::Source { num, .. } => i = i.max(num as u32 + 1),
                Cell::Sensor { num, .. } => o = o.max(num as u32 + 1),
                _ => {}
            }
        }
        (i, o)
    }

    /// A field with nothing in it (no file): `new` starts from it, and so does each layout
    /// `pregen` makes on its threads.
    fn blank(sr: f64, live: bool) -> Field {
        Field {
            cells: vec![Cell::Empty; G * G],
            movers: Vec::new(),
            steps: 0,
            bpm: 120.0,
            div: 4.0,
            phase: 0.0,
            ext: false,
            running: true,
                sr,
            file: None,
                live,
            hits: Vec::new(),
            pending: Vec::new(),
            trail: Vec::new(),
            tool: Tool::Emitter,
            tool_dir: 0,
            tool_period: 4,
            tool_axis: 3,
            hover: None,
            paint: None,
            stroke_num: None,
            menu: None,
            vp: None,
            cell: BOX_CELL,
            px: Vec::new(),
            serial: 0,
            from_file: false,
            dirty: true,
            impacts: Vec::new(),
            shards: Vec::new(),
            shard_t: Instant::now(),
            rng: 0x9e37_79b9,
            example: None,
            before: None,
            gen_src: Vec::new(),
            gen_n: 4,
            rate: 5.0,
            bounce: false,
            bounces: 4,
            auto: false,
            auto_wait: Vec::new(),
            pressed: None,
            drag: None,
            icons: Vec::new(),
            icon_cell: 0,
            out: Vec::new(),
            pool: Vec::new(),
            pool_n: 0,
            pool_rx: None,
            pool_stop: Arc::new(AtomicBool::new(false)),
            epoch: 0,
            pool_epoch: 0,
            choosing: false,
            ch_hover: None,
            chosen: None,
        }
    }

    /// Place `c` at (x, y) if it may go there: sources only on the perimeter (pointing into
    /// the field), emitters and redirectors only inside, sensors anywhere.
    fn put(&mut self, x: usize, y: usize, c: Cell) -> bool {
        // an edit by hand: the next generation learns from the new layout
        self.example = None;
        self.epoch += 1;
        let edge = on_edge(x, y);
        let ok = match c {
            Cell::Empty => true,
            Cell::Source { dir, .. } => edge && enters(x, y, dir),
            Cell::Emitter { .. } | Cell::Redirect { .. } | Cell::Carousel { .. } | Cell::Mirror { .. } | Cell::Wall | Cell::Speed { .. } | Cell::Split { .. } => !edge,
            Cell::Sensor { .. } => true,
        };
        if ok {
            *self.at(x, y) = c;
            self.dirty = true;
        }
        ok
    }

    /// Inlet source `num` fires: a mover from each of its cells, heading in at `speed`.
    fn emit_source(&mut self, num: u16, speed: f32) {
        for i in 0..G * G {
            if let Cell::Source { num: k, dir } = self.cells[i] {
                if k == num {
                    // shot on the action: its first cell now, the rest on the clock
                    let mut m = Mover { x: (i % G) as i32, y: (i / G) as i32, dir, speed, acc: 0.0, src: num + 1, age: 0.0, bounced: 0 };
                    let mut spawn = Vec::new();
                    let b = self.bounce_n();
                    if cross(&mut self.cells, &mut self.pending, &mut self.impacts, &mut spawn, b, &mut m) {
                        self.movers.push(m);
                    }
                    self.movers.append(&mut spawn);
                }
            }
        }
        self.dirty = true;
    }

    /// Every mover goes on by `ds` steps of time, each at its own speed from its own start
    /// (its own clock): a cell each time its gathered distance reaches one, every cell on
    /// the way visited.  Hits land in `self.hits`; the cells passed are lit (the trail).
    fn advance(&mut self, ds: f32) {
        if self.movers.is_empty() {
            return;
        }
        let bounce = self.bounce_n();
        let (cells, hits, impacts, trail) = (&mut self.cells, &mut self.hits, &mut self.impacts, &mut self.trail);
        let mut spawn: Vec<Mover> = Vec::new();
        self.movers.retain_mut(|m| {
            m.acc += m.speed * ds;
            m.age += ds;
            while m.acc >= 1.0 - 1e-6 {
                m.acc = (m.acc - 1.0).max(0.0);
                // its age when it reached this cell: the distance gone past it, back off
                let now = m.age;
                m.age = now - m.acc / m.speed.max(1e-6);
                let from = (m.x as u8, m.y as u8);
                let alive = cross(cells, hits, impacts, &mut spawn, bounce, m);
                m.age = now;
                if !alive {
                    return false;
                }
                trail.push((from.0, from.1, 0x80));
            }
            true
        });
        // splitters' copies go on from the next tick (their gathered distance carried)
        self.movers.append(&mut spawn);
        if self.movers.len() > MAX_MOVERS {
            let extra = self.movers.len() - MAX_MOVERS;
            self.movers.drain(..extra);
        }
        // only the view uses (and clears) these: keep the latest while nobody looks
        if self.impacts.len() > 256 {
            let extra = self.impacts.len() - 256;
            self.impacts.drain(..extra);
        }
        if self.trail.len() > 4096 {
            let extra = self.trail.len() - 4096;
            self.trail.drain(..extra);
        }
        self.dirty = true;
    }

    /// A step of the field's clock: lit sensors dim, emitters emit.  New movers start their
    /// own clocks `late` steps ago (the part of a tick past the step).
    fn step(&mut self, late: f32) {
        self.steps += 1;
        if self.auto {
            self.auto_step();
        }
        for c in &mut self.cells {
            if let Cell::Sensor { flash, .. } = c {
                *flash = flash.saturating_sub(1);
            }
        }
        for i in 0..G * G {
            if let Cell::Emitter { dir, period, count, speed } = &mut self.cells[i] {
                *count += 1;
                if *count >= *period {
                    *count = 0;
                    self.movers.push(Mover { x: (i % G) as i32, y: (i / G) as i32, dir: *dir, speed: *speed, acc: *speed * late, src: 0, age: late, bounced: 0 });
                }
            }
        }
        if self.movers.len() > MAX_MOVERS {
            let extra = self.movers.len() - MAX_MOVERS;
            self.movers.drain(..extra);
        }
        self.dirty = true;
    }

    /// Auto, a step on: each manifestor whose wait is over shoots with a random velocity
    /// (1 .. 127) and waits a random 1 .. 8 steps for the next.
    fn auto_step(&mut self) {
        let mut nums: Vec<u16> = self.cells.iter().filter_map(|c| if let Cell::Source { num, .. } = c { Some(*num) } else { None }).collect();
        nums.sort_unstable();
        nums.dedup();
        self.auto_wait.retain(|(n, _)| nums.contains(n));
        for n in nums {
            let k = match self.auto_wait.iter().position(|w| w.0 == n) {
                Some(k) => k,
                None => {
                    // new: a random start, so they don't all go together
                    let w = (next_rand(&mut self.rng) * 8.0) as u32 % 8;
                    self.auto_wait.push((n, w));
                    self.auto_wait.len() - 1
                }
            };
            if self.auto_wait[k].1 > 0 {
                self.auto_wait[k].1 -= 1;
                continue;
            }
            let vel = 1.0 + (next_rand(&mut self.rng) * 127.0).floor().min(126.0);
            self.emit_source(n, vel / IN_UNIT);
            self.auto_wait[k].1 = (next_rand(&mut self.rng) * 8.0) as u32 % 8;
        }
    }

    /// the bounces a signal has (0: bounce is off)
    fn bounce_n(&self) -> u8 {
        if self.bounce { self.bounces } else { 0 }
    }

    fn set_auto(&mut self, on: bool) {
        self.auto = on;
        self.auto_wait.clear();
        // auto plays on the field's clock: it starts it
        if on {
            self.running = true;
        }
        self.dirty = true;
        self.save();
    }

    /// The panel's pictures of the things: the field drawn with one of each (and nothing
    /// else), each cell then taken out at twice the size.  Kept per cell size.
    fn make_icons(&mut self) {
        let c = self.cell as usize;
        let row = |k: usize| (5usize, 2 + 2 * k);
        let mut cells = vec![Cell::Empty; G * G];
        for (k, (t, _)) in TOOLS.iter().enumerate() {
            let (x, y) = row(k);
            cells[y * G + x] = match t {
                Tool::Emitter => Cell::Emitter { dir: 0, period: 4, count: 0, speed: 1.0 },
                Tool::Redirect => Cell::Redirect { dir: 0 },
                Tool::Carousel => Cell::Carousel { dir: 0, turn: 2 },
                Tool::Mirror => Cell::Mirror { axis: 3 },
                Tool::Wall => {
                    cells[y * G + x - 1] = Cell::Wall;
                    cells[y * G + x + 1] = Cell::Wall;
                    Cell::Wall
                }
                Tool::Accel => Cell::Speed { up: true, k: 2 },
                Tool::Decel => Cell::Speed { up: false, k: 2 },
                Tool::Split => Cell::Split { dir: 2 },
                Tool::Source => Cell::Source { num: 0, dir: 0 },
                Tool::Sensor => Cell::Sensor { num: 0, flash: 0, through: false },
                Tool::Through => Cell::Sensor { num: 1, flash: 0, through: true },
                Tool::Erase => Cell::Empty,
            };
        }
        let keep = (
            std::mem::replace(&mut self.cells, cells),
            std::mem::take(&mut self.movers),
            std::mem::take(&mut self.trail),
            std::mem::take(&mut self.shards),
            self.hover.take(),
            self.serial,
        );
        self.render();
        (self.cells, self.movers, self.trail, self.shards, self.hover, self.serial) = keep;
        let w = G * c;
        let s = 2 * c;
        self.icons = vec![0; TOOLS.len() * s * s];
        for k in 0..TOOLS.len() {
            let (x, y) = row(k);
            for v in 0..s {
                for u in 0..s {
                    self.icons[k * s * s + v * s + u] = self.px[(y * c + v / 2) * w + x * c + u / 2];
                }
            }
            if TOOLS[k].0 == Tool::Erase {
                // an X
                for t in s / 4..s - s / 4 {
                    for (u, v) in [(t, t), (s - 1 - t, t)] {
                        self.icons[k * s * s + v * s + u] = 0xd0d0d0;
                    }
                }
            }
        }
        self.icon_cell = self.cell;
        self.dirty = true;
    }

    /// The picture as shown: the field, and the panel at its right -- every thing (click to
    /// pick it as the tool, or drag it into the field), then the GEN and AUTO buttons.
    fn compose(&mut self) {
        let c = self.cell as usize;
        let (gw, ww) = (G * c, (G + PANEL) * c);
        self.out.clear();
        self.out.resize(ww * gw, 0);
        for y in 0..gw {
            self.out[y * ww..y * ww + gw].copy_from_slice(&self.px[y * gw..(y + 1) * gw]);
            self.out[y * ww + gw] = 0x404040;
        }
        let s = 2 * c;
        for k in 0..TOOLS.len() {
            let (x0, y0, _, _) = slot(self.cell, k);
            let (x0, y0) = (x0 as usize, y0 as usize);
            for v in 0..s {
                for u in 0..s {
                    self.out[(y0 + v) * ww + x0 + u] = self.icons[k * s * s + v * s + u];
                }
            }
            // the tool in hand: framed
            if TOOLS[k].0 == self.tool || self.drag == Some(k) {
                for t in 0..s + 4 {
                    for (u, v) in [(t, 0), (t, s + 3), (0, t), (s + 3, t)] {
                        self.out[(y0 + v - 2) * ww + x0 + u - 2] = 0xe0e0e0;
                    }
                }
            }
        }
        for (k, (x0, y0, x1, y1)) in buttons(self.cell).into_iter().enumerate() {
            let (x0, y0, x1, y1) = (x0 as usize, y0 as usize, x1 as usize, y1 as usize);
            let on = (k == 1 && self.auto) || (k == 2 && self.choosing) || self.pressed == Some(k);
            let (bg, fg) = if on { (0xd8d8d8, 0x000000) } else { (0x000000, 0xd8d8d8) };
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let edge = yy == y0 || yy == y1 - 1 || xx == x0 || xx == x1 - 1;
                    self.out[yy * ww + xx] = if edge { 0xd8d8d8 } else { bg };
                }
            }
            let label = ["GEN", "AUTO", "PICK"][k];

            let sc = ((x1 - x0) / 20).max(1);
            let tw = label.len() * 4 * sc - sc;
            let (tx, ty) = ((x0 + x1 - tw) / 2, (y0 + y1 - 5 * sc) / 2);
            for (j, ch) in label.chars().enumerate() {
                let g = glyph(ch);
                for r in 0..5 {
                    for q in 0..3 {
                        if g[r] >> (2 - q) & 1 == 1 {
                            for a in 0..sc {
                                for b in 0..sc {
                                    self.out[(ty + r * sc + a) * ww + tx + (j * 4 + q) * sc + b] = fg;
                                }
                            }
                        }
                    }
                }
            }
        }
        if self.choosing {
            self.draw_chooser();
        }
    }

    /// Time goes on by `ds` steps: movers move, and the field's clock steps each time its
    /// phase passes a whole step.
    fn run_for(&mut self, ds: f64) {
        self.advance(ds as f32);
        self.phase += ds;
        while self.phase >= 1.0 - 1e-9 {
            self.phase = (self.phase - 1.0).max(0.0);
            self.step(self.phase as f32);
        }
    }

    /// Send the hits since the last time (by movers and by shots): each sensor's outlet gets
    /// a list `source-inlet velocity age` -- the inlet the signal came from (0: an
    /// emitter's), its speed in the inlets' 0..127 units (32: a cell a step) and its age in
    /// ms.  Right to left as Pd does, once per sensor and inlet.
    fn send_hits(&mut self, o: &mut Out) {
        if self.hits.is_empty() && self.pending.is_empty() {
            return;
        }
        let mut p = std::mem::take(&mut self.pending);
        p.append(&mut self.hits);
        p.sort_by(|a, b| (a.sensor, a.src).cmp(&(b.sensor, b.src)));
        p.dedup_by(|a, b| (a.sensor, a.src) == (b.sensor, b.src));
        let ms = 60000.0 / (self.bpm * self.div) as f32;
        for h in p.iter().rev() {
            let vel = (h.speed * IN_UNIT * 1000.0).round() / 1000.0;
            let age = (h.age * ms * 1000.0).round() / 1000.0;
            let (src, age) = (Atom::F(h.src as f32), Atom::F(age.max(0.0)));
            o.list(h.sensor as usize + 1, &[src.clone(), Atom::F(vel), age.clone()]);
            // outlet 0: every hit, with its sensor
            o.list(0, &[Atom::F(h.sensor as f32), src, Atom::F(vel), age]);
        }
    }

    /// One whole step at once (`bang`): every mover a step on, then the field's clock.
    fn step_out(&mut self, o: &mut Out) {
        self.send_hits(o);
        self.advance(1.0);
        self.step(0.0);
        self.send_hits(o);
    }

    // ---- the layout file: one line per cell, positions 0..31 inside, -1 / 32 on the perimeter
    //   auto 1  |  bounce 1  |  bounces n  |  manifestors n  |  y x y dir (splitter)  |  i x y num dir g (g: placed by generation)  |  e x y dir period speed  |  r x y dir  |  m x y degrees  |  w x y  |  a / d x y factor  |  t x y num (through)  |  c x y dir turn  |  i x y num dir  |  s x y num   (dir: right, downright ...)

    fn load(&mut self) {
        let Some(text) = self.file.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) else { return };
        self.from_file = true;
        self.load_text(&text);
    }

    fn load_text(&mut self, text: &str) {
        for line in text.lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| w.get(i).and_then(|s| s.parse::<i64>().ok());
            // how many manifestors a generation places
            if w.first() == Some(&"auto") {
                self.auto = num(1).unwrap_or(1) != 0;
                continue;
            }
            if w.first() == Some(&"bounces") {
                self.bounces = num(1).unwrap_or(4).clamp(0, 255) as u8;
                continue;
            }
            if w.first() == Some(&"bounce") {
                self.bounce = num(1).unwrap_or(1) != 0;
                continue;
            }
            if w.first() == Some(&"rate") {
                if let Some(r) = w.get(1).and_then(|t| t.parse::<f32>().ok()) {
                    self.rate = r.clamp(0.0, 1000.0);
                }
                continue;
            }
            if w.first() == Some(&"manifestors") {
                if let Some(n) = num(1) {
                    self.gen_n = n.clamp(0, 32) as usize;
                }
                continue;
            }
            let (Some(x), Some(y)) = (num(1), num(2)) else { continue };
            let (x, y) = (x + 1, y + 1);
            if !(0..G as i64).contains(&x) || !(0..G as i64).contains(&y) {
                continue;
            }
            let n = |i: usize, d: i64| num(i).unwrap_or(d).clamp(0, MAX_NUM as i64 - 1) as u16;
            let dir_at = |i: usize| w.get(i).and_then(|t| DIR_NAMES.iter().position(|d| d == t).map(|d| d as u8).or_else(|| t.parse::<i64>().ok().map(|n| n.rem_euclid(8) as u8)));
            let dir = dir_at(3).unwrap_or(0);
            let c = match w[0] {
                "e" => Cell::Emitter {
                    dir,
                    period: num(4).unwrap_or(4).clamp(1, 999) as u16,
                    count: 0,
                    speed: speed_of(w.get(5).and_then(|t| t.parse().ok()).unwrap_or(1.0)),
                },
                "r" => Cell::Redirect { dir },
                "w" => Cell::Wall,
                "y" => Cell::Split { dir },
                "a" | "d" => Cell::Speed { up: w[0] == "a", k: mult_k(w.get(3).and_then(|t| t.parse().ok()).unwrap_or(2.0)) },
                "m" => Cell::Mirror { axis: axis_of_deg(w.get(3).and_then(|t| t.parse().ok()).unwrap_or(0.0)) },
                "c" => Cell::Carousel { dir, turn: num(4).unwrap_or(2).rem_euclid(8) as u8 },
                "i" => Cell::Source { num: n(3, 0), dir: dir_at(4).or_else(|| inward(x as usize, y as usize)).unwrap_or(0) },
                "s" | "t" => Cell::Sensor { num: n(3, 0), flash: 0, through: w[0] == "t" },
                _ => continue,
            };
            if self.put(x as usize, y as usize, c) && w[0] == "i" && w.get(5) == Some(&"g") {
                // placed by a generation: the next one moves it
                self.gen_src.push(y as usize * G + x as usize);
            }
        }
    }

    fn save(&self) {
        let Some(p) = self.file.as_ref().filter(|_| self.live) else { return };
        let s = self.layout_text();
        // write beside, then rename: a crash mid-write keeps the old layout
        let tmp = p.with_extension("field.new");
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }

    /// The layout as the file's text.
    fn layout_text(&self) -> String {
        let mut s = String::new();
        for (i, c) in self.cells.iter().enumerate() {
            let (x, y) = ((i % G) as i64 - 1, (i / G) as i64 - 1);
            match c {
                Cell::Emitter { dir, period, speed, .. } => s += &format!("e {x} {y} {} {period} {speed}\n", DIR_NAMES[*dir as usize]),
                Cell::Redirect { dir } => s += &format!("r {x} {y} {}\n", DIR_NAMES[*dir as usize]),
                Cell::Wall => s += &format!("w {x} {y}\n"),
                Cell::Split { dir } => s += &format!("y {x} {y} {}\n", DIR_NAMES[*dir as usize]),
                Cell::Speed { up, k } => s += &format!("{} {x} {y} {}\n", if *up { "a" } else { "d" }, MULTS[*k as usize]),
                Cell::Mirror { axis } => s += &format!("m {x} {y} {}\n", deg_of_axis(*axis)),
                Cell::Carousel { dir, turn } => s += &format!("c {x} {y} {} {turn}\n", DIR_NAMES[*dir as usize]),
                Cell::Source { num, dir } => {
                    let g = if self.gen_src.contains(&i) { " g" } else { "" };
                    s += &format!("i {x} {y} {num} {}{g}\n", DIR_NAMES[*dir as usize])
                }
                Cell::Sensor { num, through, .. } => s += &format!("{} {x} {y} {num}\n", if *through { "t" } else { "s" }),
                Cell::Empty => {}
            }
        }
        if self.bounce {
            s += "bounce 1\n";
        }
        if self.bounces != 4 {
            s += &format!("bounces {}\n", self.bounces);
        }
        if self.auto {
            s += "auto 1\n";
        }
        if self.rate != 5.0 {
            s += &format!("rate {}\n", self.rate);
        }
        if self.gen_n != 4 {
            s += &format!("manifestors {}\n", self.gen_n);
        }
        s
    }

    // ---- editing

    fn cell_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let (cx, cy) = ((x / self.cell as f32).floor(), (y / self.cell as f32).floor());
        (cx >= 0.0 && cy >= 0.0 && (cx as usize) < G && (cy as usize) < G).then_some((cx as usize, cy as usize))
    }

    /// The tool at a cell. `first`: the click itself (not a drag), which may turn an emitter
    /// or redirector and starts a stroke's number.
    fn apply(&mut self, (x, y): (usize, usize), first: bool) {
        // manifestors live on the perimeter: a click inside puts one on the nearest edge
        let (x, y) = if self.tool == Tool::Source && !on_edge(x, y) {
            let d = [(x, 0), (G - 1 - x, 1), (y, 2), (G - 1 - y, 3)];
            match d.iter().min_by_key(|e| e.0).map(|e| e.1) {
                Some(0) => (0, y),
                Some(1) => (G - 1, y),
                Some(2) => (x, 0),
                _ => (x, G - 1),
            }
        } else {
            (x, y)
        };
        let cur = *self.at(x, y);
        // clicking a manifestor shoots it (any tool but erase); a drag from it with the +
        // tool widens it.  Its direction is set with the arrows.
        if let (true, Cell::Source { num, .. }) = (first && self.tool != Tool::Erase, cur) {
            self.emit_source(num, 1.0);
            self.stroke_num = Some(num);
            return;
        }
        let c = match (self.tool, cur) {
            (Tool::Emitter, Cell::Emitter { dir, period, count, speed }) if first => Cell::Emitter { dir: (dir + 1) % 8, period, count, speed },
            (Tool::Redirect, Cell::Redirect { dir }) if first => Cell::Redirect { dir: (dir + 1) % 8 },
            (Tool::Split, Cell::Split { dir }) if first => Cell::Split { dir: (dir + 1) % 8 },
            (Tool::Split, Cell::Split { .. }) => return,
            (Tool::Split, _) => Cell::Split { dir: self.tool_dir },
            (Tool::Accel, Cell::Speed { up: true, .. }) | (Tool::Decel, Cell::Speed { up: false, .. }) => return,
            (Tool::Accel | Tool::Decel, _) => Cell::Speed { up: self.tool == Tool::Accel, k: 2 },
            (Tool::Wall, Cell::Wall) => return,
            (Tool::Wall, _) => Cell::Wall,
            (Tool::Mirror, Cell::Mirror { axis }) if first => {
                // turn it 45 degrees; a drag from here paints mirrors at the new angle
                self.tool_axis = (axis + 1) % 4;
                Cell::Mirror { axis: self.tool_axis }
            }
            (Tool::Mirror, Cell::Mirror { .. }) => return,
            (Tool::Mirror, _) => Cell::Mirror { axis: self.tool_axis },
            (Tool::Carousel, Cell::Carousel { dir, turn }) if first => Cell::Carousel { dir: (dir + 1) % 8, turn },
            (Tool::Emitter, Cell::Emitter { .. }) | (Tool::Redirect, Cell::Redirect { .. }) | (Tool::Carousel, Cell::Carousel { .. }) => return,
            (Tool::Emitter, _) => Cell::Emitter { dir: self.tool_dir, period: self.tool_period, count: 0, speed: 1.0 },
            (Tool::Redirect, _) => Cell::Redirect { dir: self.tool_dir },
            (Tool::Carousel, _) => Cell::Carousel { dir: self.tool_dir, turn: 2 },
            (Tool::Sensor | Tool::Through, Cell::Sensor { num, through, .. }) if first => {
                // starting on one continues it: the stroke widens that sensor; the other
                // sensor tool turns the whole sensor into its type
                self.stroke_num = Some(num);
                let want = self.tool == Tool::Through;
                if through != want {
                    self.sensor_kind(num, want);
                }
                return;
            }
            (Tool::Source, _) | (Tool::Sensor, _) | (Tool::Through, _) => {
                let src = self.tool == Tool::Source;
                let num = match self.stroke_num {
                    Some(n) if !first => n,
                    _ => self.free_num(src),
                };
                self.stroke_num = Some(num);
                if src {
                    Cell::Source { num, dir: inward(x, y).unwrap_or(0) }
                } else {
                    let through = self.tool == Tool::Through;
                    self.sensor_kind(num, through);
                    Cell::Sensor { num, flash: 0, through }
                }
            }
            (Tool::Erase, _) => Cell::Empty,
        };
        self.put(x, y, c);
    }

    /// Every cell of sensor `num` becomes a through (or absorbing) one.
    fn sensor_kind(&mut self, num: u16, through: bool) {
        for c in &mut self.cells {
            if let Cell::Sensor { num: k, through: t, .. } = c {
                if *k == num {
                    *t = through;
                }
            }
        }
        self.dirty = true;
    }

    fn pick(&mut self, item: &str) {
        let item = item.trim_start_matches("* ");
        if let Some(&(t, _)) = TOOLS.iter().find(|(_, n)| *n == item) {
            self.tool = t;
        }
        match item {
            "start" | "stop" => self.running = item == "start",
            "clear movers" => self.movers.clear(),
            "perimeter bounce" => {
                self.bounce = !self.bounce;
                self.save();
            }
            "generate (wave function collapse)" => {
                self.gen_next();
            }
            "pick a generated field" | "* pick a generated field" => self.set_choosing(!self.choosing),
            "undo generate" => self.ungenerate(),
            "clear all" => {
                self.epoch += 1;
                self.cells.fill(Cell::Empty);
                self.movers.clear();
                self.save();
            }
            _ => {}
        }
        self.dirty = true;
    }

    // ---- generation: wave function collapse (wfc.rs) over the interior

    /// Fill the interior with a new layout in the style of the example: the hand-made
    /// layout together with the built-in one (which has every type), or the built-in one
    /// alone when the hand-made one has fewer than 3 things in it.  The
    /// perimeter (manifestors, edge sensors) stays.  False if it couldn't (a contradiction
    /// every try).
    fn generate(&mut self) -> bool {
        let cells = &self.cells;
        let ex = self.example.get_or_insert_with(|| (0..N * N).map(|i| cells[(i / N + 1) * G + i % N + 1]).collect()).clone();
        // the example: the hand-made layout and the built-in one side by side (an empty gap
        // between, wider than a pattern), so every type can turn up in the style of yours
        let (bi, bw, bh) = builtin_example();
        let (sample, sw, sh) = if ex.iter().filter(|c| **c != Cell::Empty).count() >= 3 {
            let gap = 3;
            let (w, h) = (N + gap + bw, N.max(bh));
            let mut v = vec![Cell::Empty; w * h];
            for y in 0..N {
                v[y * w..y * w + N].copy_from_slice(&ex[y * N..y * N + N]);
            }
            for y in 0..bh {
                v[y * w + N + gap..y * w + N + gap + bw].copy_from_slice(&bi[y * bw..y * bw + bw]);
            }
            (v, w, h)
        } else {
            (bi, bw, bh)
        };
        // tiles: the different cells in the example (fresh: no flash, no count)
        let fresh = |c: Cell| match c {
            Cell::Sensor { num, through, .. } => Cell::Sensor { num, flash: 0, through },
            Cell::Emitter { dir, period, speed, .. } => Cell::Emitter { dir, period, count: 0, speed },
            c => c,
        };
        let mut tiles: Vec<Cell> = Vec::new();
        let ids: Vec<usize> = sample
            .iter()
            .map(|&c| {
                let c = fresh(c);
                tiles.iter().position(|t| *t == c).unwrap_or_else(|| {
                    tiles.push(c);
                    tiles.len() - 1
                })
            })
            .collect();
        let mut rng = self.rng;
        let mut rand = || next_rand(&mut rng);
        let outs: Vec<Vec<usize>> = (0..GEN_TRIES).filter_map(|_| wfc::generate(&ids, sw, sh, tiles.len(), N, N, &mut rand, 30)).collect();
        self.rng = rng;
        if outs.is_empty() {
            return false;
        }
        self.before = Some(self.cells.clone());
        // the last generation's manifestors go first, so theirs are the inlet numbers reused
        for &i in &self.gen_src {
            if matches!(self.cells[i], Cell::Source { .. }) {
                self.cells[i] = Cell::Empty;
            }
        }
        self.gen_src.clear();
        let base = self.cells.clone();
        // each layout: grown, a few placings of its manifestors (the best kept), tuned; the
        // field kept is the one whose triggers come most at random near the rate
        let mut best: Option<(f32, Vec<Cell>, Vec<usize>)> = None;
        for out in outs {
            self.cells.clone_from(&base);
            for (i, t) in out.into_iter().enumerate() {
                self.cells[(i / N + 1) * G + i % N + 1] = tiles[t];
            }
            self.grow_walls();
            let grown = self.cells.clone();
            let mut placed: Option<(f32, Vec<Cell>, Vec<usize>)> = None;
            for _ in 0..PLACE_TRIES {
                self.cells.clone_from(&grown);
                self.place_manifestors();
                let score = self.score();
                if placed.as_ref().map_or(true, |b| score > b.0) {
                    placed = Some((score, self.cells.clone(), self.gen_src.clone()));
                }
            }
            if let Some((_, c, g)) = placed {
                self.cells = c;
                self.gen_src = g;
            }
            self.tune_rate();
            let score = self.score();
            if best.as_ref().map_or(true, |b| score > b.0) {
                best = Some((score, self.cells.clone(), self.gen_src.clone()));
            }
        }
        if let Some((_, c, g)) = best {
            self.cells = c;
            self.gen_src = g;
        }
        self.dirty = true;
        self.save();
        true
    }

    /// How good a generated field is: random triggers, near the rate.
    fn score(&self) -> f32 {
        let (r, a) = self.sim();
        if self.rate > 0.0 { a - (r - self.rate).abs() / self.rate } else { a }
    }

    /// `gen_n` manifestors around the sides in turn (top, right, bottom, left), each at a
    /// random place pointing a random way into the field.
    fn place_manifestors(&mut self) {
        self.gen_src.clear();
        for k in 0..self.gen_n {
            let side = k % 4;
            let free: Vec<usize> = (1..G - 1)
                .map(|k| match side {
                    0 => k,                 // top
                    1 => k * G + G - 1,     // right
                    2 => (G - 1) * G + k,   // bottom
                    _ => k * G,             // left
                })
                .filter(|&i| self.cells[i] == Cell::Empty)
                .collect();
            if free.is_empty() {
                continue;
            }
            let i = free[(next_rand(&mut self.rng) * free.len() as f32) as usize % free.len()];
            let (x, y) = (i % G, i / G);
            let dirs: Vec<u8> = (0..8).filter(|&d| enters(x, y, d)).collect();
            let dir = dirs[(next_rand(&mut self.rng) * dirs.len() as f32) as usize % dirs.len()];
            let num = self.free_num(true);
            self.cells[i] = Cell::Source { num, dir };
            self.gen_src.push(i);
        }
    }

    /// Wall ends grow on the way they point (4 .. 14 cells, stopping at anything), so a
    /// generated field has long walls: the 3 x 3 patterns alone only see short pieces.
    fn grow_walls(&mut self) {
        let inside = |x: i32, y: i32| x >= 1 && y >= 1 && x <= N as i32 && y <= N as i32;
        let ends: Vec<(i32, i32, i32, i32)> = (0..G * G)
            .filter(|&i| self.cells[i] == Cell::Wall)
            .filter_map(|i| {
                let (x, y) = ((i % G) as i32, (i / G) as i32);
                let nb: Vec<(i32, i32)> = DIRS
                    .iter()
                    .copied()
                    .filter(|&(dx, dy)| inside(x + dx, y + dy) && self.cells[(y + dy) as usize * G + (x + dx) as usize] == Cell::Wall)
                    .collect();
                // an end: exactly one wall beside it; it grows away from that one
                (nb.len() == 1).then(|| (x, y, -nb[0].0, -nb[0].1))
            })
            .collect();
        for (x, y, dx, dy) in ends {
            let len = 4 + (next_rand(&mut self.rng) * 11.0) as i32;
            let (mut cx, mut cy) = (x, y);
            for _ in 0..len {
                let (nx, ny) = (cx + dx, cy + dy);
                if !inside(nx, ny) || self.cells[ny as usize * G + nx as usize] != Cell::Empty {
                    break;
                }
                // don't touch another wall sideways (keeps walls apart)
                let side = |ax: i32, ay: i32| inside(ax, ay) && self.cells[ay as usize * G + ax as usize] == Cell::Wall;
                let (px, py) = (-dy, dx);
                if side(nx + px, ny + py) && (nx + px, ny + py) != (cx, cy) || side(nx - px, ny - py) && (nx - px, ny - py) != (cx, cy) {
                    break;
                }
                self.cells[ny as usize * G + nx as usize] = Cell::Wall;
                cx = nx;
                cy = ny;
            }
        }
    }

    /// Sensor hits a second by the emitters alone, from a silent run of the field as it is
    /// (8 s at the current tempo, after 3 s for signals to arrive).
    fn sim_rate(&self) -> f32 {
        self.sim().0
    }

    /// A silent run of the field (3 s to settle, then 12 s; emitters, and manifestors
    /// played as AUTO plays them): its triggers a second, and how random they come (see
    /// `aperiodic`).
    fn sim(&self) -> (f32, f32) {
        let per_s = (self.bpm * self.div / 60.0) as f32;
        let (warm, run) = ((3.0 * per_s).ceil() as usize, (12.0 * per_s).ceil() as usize);
        let mut onsets = vec![false; run];
        let mut dice = 0x2545_f491u32;
        let mut shots: Vec<(usize, u32)> = (0..G * G).filter(|&i| matches!(self.cells[i], Cell::Source { .. })).map(|i| (i, (next_rand(&mut dice) * 8.0) as u32 % 8)).collect();
        let mut cells = self.cells.clone();
        for c in &mut cells {
            if let Cell::Emitter { count, .. } = c {
                *count = 0;
            }
        }
        let mut movers: Vec<Mover> = Vec::new();
        let (mut hits, mut impacts, mut spawn, mut n) = (Vec::new(), Vec::new(), Vec::new(), 0usize);
        for step in 0..warm + run {
            hits.clear();
            movers.retain_mut(|m| {
                m.acc += m.speed;
                while m.acc >= 1.0 - 1e-6 {
                    m.acc = (m.acc - 1.0).max(0.0);
                    if !cross(&mut cells, &mut hits, &mut impacts, &mut spawn, self.bounce_n(), m) {
                        return false;
                    }
                }
                true
            });
            movers.append(&mut spawn);
            impacts.clear();
            if step >= warm {
                n += hits.len();
                onsets[step - warm] = !hits.is_empty();
            }
            for i in 0..G * G {
                if let Cell::Emitter { dir, period, count, speed } = &mut cells[i] {
                    *count += 1;
                    if *count >= *period {
                        *count = 0;
                        movers.push(Mover { x: (i % G) as i32, y: (i / G) as i32, dir: *dir, speed: *speed, acc: 0.0, src: 0, age: 0.0, bounced: 0 });
                    }
                }
            }
            // the manifestors, played as AUTO plays them: every 1 .. 8 steps at random, a
            // random velocity (the same dice every run, so runs compare fairly)
            for (i, wait) in shots.iter_mut() {
                if *wait > 0 {
                    *wait -= 1;
                    continue;
                }
                if let Cell::Source { num, dir } = cells[*i] {
                    let speed = (1.0 + (next_rand(&mut dice) * 127.0).floor().min(126.0)) / IN_UNIT;
                    movers.push(Mover { x: (*i % G) as i32, y: (*i / G) as i32, dir, speed, acc: 0.0, src: num + 1, age: 0.0, bounced: 0 });
                }
                *wait = (next_rand(&mut dice) * 8.0) as u32 % 8;
            }
            if movers.len() > MAX_MOVERS {
                let extra = movers.len() - MAX_MOVERS;
                movers.drain(..extra);
            }
        }
        (n as f32 / (run as f32 / per_s), aperiodic(&onsets))
    }

    /// Bring the emitters' hits near `rate` a second: too few, an emitter aimed down a
    /// clear line at a sensor (or a shorter period); too many, a longer period or one
    /// emitter less.  Up to 40 rounds.
    fn tune_rate(&mut self) {
        if self.rate <= 0.0 {
            return;
        }
        for _ in 0..40 {
            let r = self.sim_rate();
            if (r - self.rate).abs() <= self.rate * 0.1 {
                return;
            }
            let emitters: Vec<usize> = (0..G * G).filter(|&i| matches!(self.cells[i], Cell::Emitter { .. })).collect();
            let pick = |rng: &mut u32, v: &[usize]| v[(next_rand(rng) * v.len() as f32) as usize % v.len()];
            if r < self.rate {
                // mostly a new emitter aimed at a sensor (sure hits); now and then a busier one
                if !emitters.is_empty() && next_rand(&mut self.rng) < 0.25 {
                    let i = pick(&mut self.rng, &emitters);
                    if let Cell::Emitter { period, .. } = &mut self.cells[i] {
                        if *period > 1 {
                            *period = (*period * 2 / 3).max(1);
                            continue;
                        }
                    }
                }
                if !self.aim_best() {
                    // nowhere to aim from: make an emitter busier instead, if any can be
                    let busier = emitters.iter().copied().find(|&i| matches!(self.cells[i], Cell::Emitter { period, .. } if period > 1));
                    match busier {
                        Some(i) => {
                            if let Cell::Emitter { period, .. } = &mut self.cells[i] {
                                *period = (*period * 2 / 3).max(1);
                            }
                        }
                        None => return,
                    }
                }
            } else if !emitters.is_empty() {
                let i = pick(&mut self.rng, &emitters);
                let too_many = r > self.rate * 2.0 && emitters.len() > 1;
                if let Cell::Emitter { period, .. } = &mut self.cells[i] {
                    if too_many || *period >= 64 {
                        self.cells[i] = Cell::Empty;
                    } else {
                        *period = (*period * 3 / 2).max(*period + 1);
                    }
                }
            } else {
                return;
            }
        }
    }

    /// Of a few emitters aimed (each tried on its own), the one whose field triggers most at
    /// random while near the rate.  False if none could be placed.
    fn aim_best(&mut self) -> bool {
        let base = self.cells.clone();
        let mut best: Option<(f32, Vec<Cell>)> = None;
        for _ in 0..4 {
            if !self.aim_emitter() {
                continue;
            }
            let (r, a) = self.sim();
            let score = a - (r - self.rate).abs() / self.rate;
            if best.as_ref().map_or(true, |b| score > b.0) {
                best = Some((score, self.cells.clone()));
            }
            self.cells.clone_from(&base);
        }
        match best {
            Some((_, c)) => {
                self.cells = c;
                true
            }
            None => false,
        }
    }

    /// A new emitter inside, aimed along a clear straight line (1 .. 20 cells) at a sensor;
    /// a sensor first if there is none.  False if no place was found.
    fn aim_emitter(&mut self) -> bool {
        let inside = |x: i32, y: i32| x >= 1 && y >= 1 && x <= N as i32 && y <= N as i32;
        let mut sensors: Vec<usize> = (0..G * G).filter(|&i| matches!(self.cells[i], Cell::Sensor { .. })).collect();
        if sensors.is_empty() {
            let free: Vec<usize> = (0..G * G).filter(|&i| !on_edge(i % G, i / G) && self.cells[i] == Cell::Empty).collect();
            if free.is_empty() {
                return false;
            }
            let i = free[(next_rand(&mut self.rng) * free.len() as f32) as usize % free.len()];
            self.cells[i] = Cell::Sensor { num: self.free_num(false), flash: 0, through: false };
            sensors.push(i);
        }
        for _ in 0..200 {
            let si = sensors[(next_rand(&mut self.rng) * sensors.len() as f32) as usize % sensors.len()];
            let d = (next_rand(&mut self.rng) * 8.0) as usize % 8;
            let dist = 1 + (next_rand(&mut self.rng) * 20.0) as i32;
            let (dx, dy) = DIRS[d];
            let (sx, sy) = ((si % G) as i32, (si / G) as i32);
            // walk back from the sensor: every cell between empty, the emitter's cell inside
            let mut ok = true;
            for k in 1..=dist {
                let (x, y) = (sx - dx * k, sy - dy * k);
                if !inside(x, y) || self.cells[y as usize * G + x as usize] != Cell::Empty {
                    ok = false;
                    break;
                }
            }
            if !ok {
                continue;
            }
            let (ex, ey) = (sx - dx * dist, sy - dy * dist);
            // odd periods and uneven speeds: emitters that drift against each other, so the
            // triggers come at random rather than on a grid
            let period = [3u16, 5, 7, 11, 13, 17][(next_rand(&mut self.rng) * 6.0) as usize % 6];
            let speed = [0.5f32, 0.75, 1.0, 1.25, 1.5, 2.0][(next_rand(&mut self.rng) * 6.0) as usize % 6];
            self.cells[ey as usize * G + ex as usize] = Cell::Emitter { dir: d as u8, period, count: 0, speed };
            return true;
        }
        false
    }

    /// The field in numbers (posted by `stats`).
    fn stats(&self) -> String {
        let count = |f: &dyn Fn(&Cell) -> bool| self.cells.iter().filter(|c| f(c)).count();
        // the longest wall: the biggest group of walls touching (8 ways)
        let mut seen = vec![false; G * G];
        let mut longest = 0;
        for i in 0..G * G {
            if seen[i] || self.cells[i] != Cell::Wall {
                continue;
            }
            let (mut n, mut st) = (0, vec![i]);
            seen[i] = true;
            while let Some(j) = st.pop() {
                n += 1;
                let (x, y) = ((j % G) as i32, (j / G) as i32);
                for (dx, dy) in DIRS {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx >= 0 && ny >= 0 && nx < G as i32 && ny < G as i32 {
                        let k = ny as usize * G + nx as usize;
                        if !seen[k] && self.cells[k] == Cell::Wall {
                            seen[k] = true;
                            st.push(k);
                        }
                    }
                }
            }
            longest = longest.max(n);
        }
        format!(
            "field: walls {} (longest {}), emitters {}, sensors {}, mirrors {}, redirectors {}, carousels {}, accel/decel {}, splitters {}, manifestors {}, triggers ~{:.1}/s (emitters + manifestors on AUTO) (target {}), randomness {:.2}",
            count(&|c| *c == Cell::Wall),
            longest,
            count(&|c| matches!(c, Cell::Emitter { .. })),
            count(&|c| matches!(c, Cell::Sensor { .. })),
            count(&|c| matches!(c, Cell::Mirror { .. })),
            count(&|c| matches!(c, Cell::Redirect { .. })),
            count(&|c| matches!(c, Cell::Carousel { .. })),
            count(&|c| matches!(c, Cell::Speed { .. })),
            count(&|c| matches!(c, Cell::Split { .. })),
            count(&|c| matches!(c, Cell::Source { .. })),
            self.sim().0,
            self.rate,
            self.sim().1
        )
    }

    /// Back to the layout before the last generation.
    fn ungenerate(&mut self) {
        if let Some(b) = self.before.take() {
            self.gen_src.clear();
            self.cells = b;
            self.dirty = true;
            self.save();
        }
    }

    // ---- fields made ahead (`pregen`) and the chooser (PICK)

    /// Start making `n` fields ahead (30 at most), on threads, so the audio goes on: each a
    /// whole generation from the field as it is now, with its own seed.  The chooser shows
    /// them as they come, best first; GEN takes the best one not taken yet.
    fn pregen(&mut self, n: usize) {
        self.pool_stop.store(true, Ordering::Relaxed);
        self.pool.clear();
        self.chosen = None;
        self.dirty = true;
        let n = n.clamp(1, CH_COLS * CH_ROWS);
        let cells = &self.cells;
        let ex = self.example.get_or_insert_with(|| (0..N * N).map(|i| cells[(i / N + 1) * G + i % N + 1]).collect()).clone();
        let stop = Arc::new(AtomicBool::new(false));
        self.pool_stop = stop.clone();
        let (tx, rx) = mpsc::channel();
        self.pool_rx = Some(rx);
        self.pool_n = n;
        self.pool_epoch = self.epoch;
        next_rand(&mut self.rng);
        let seed0 = self.rng;
        let next = Arc::new(AtomicUsize::new(0));
        let base = Arc::new((self.cells.clone(), ex, self.gen_src.clone()));
        let (gen_n, rate, bounce, bounces, bpm, div) = (self.gen_n, self.rate, self.bounce, self.bounces, self.bpm, self.div);
        // a core left for the audio
        let workers = std::thread::available_parallelism().map_or(2, |p| p.get()).saturating_sub(1).clamp(1, 8).min(n);
        for _ in 0..workers {
            let (stop, tx, next, base) = (stop.clone(), tx.clone(), next.clone(), base.clone());
            std::thread::spawn(move || loop {
                let id = next.fetch_add(1, Ordering::Relaxed);
                if id >= n || stop.load(Ordering::Relaxed) {
                    break;
                }
                let mut f = Field::blank(48000.0, false);
                f.cells = base.0.clone();
                f.example = Some(base.1.clone());
                f.gen_src = base.2.clone();
                (f.gen_n, f.rate, f.bounce, f.bounces, f.bpm, f.div) = (gen_n, rate, bounce, bounces, bpm, div);
                f.rng = seed0.wrapping_add((id as u32 + 1).wrapping_mul(0x9e37_79b1)).max(1);
                if !f.generate() {
                    continue;
                }
                let (r, a) = f.sim();
                let score = if rate > 0.0 { a - (r - rate).abs() / rate } else { a };
                if tx.send(Cand { id, cells: std::mem::take(&mut f.cells), gen_src: std::mem::take(&mut f.gen_src), rate: r, rand: a, score, used: false }).is_err() {
                    break;
                }
            });
        }
    }

    /// Take in the fields made since last time.  A pool made before the field (or the
    /// generation settings) changed is dropped -- remade at once while the chooser is open.
    fn poll(&mut self) {
        if self.pool_epoch != self.epoch && (self.pool_rx.is_some() || !self.pool.is_empty()) {
            self.pool_stop.store(true, Ordering::Relaxed);
            self.pool_rx = None;
            self.pool.clear();
            self.chosen = None;
            self.dirty = true;
            if self.choosing {
                self.pregen(self.pool_n);
            }
        }
        let Some(rx) = &self.pool_rx else { return };
        let mut got = Vec::new();
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(c) => got.push(c),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        if done {
            self.pool_rx = None;
            self.dirty = true;
        }
        if !got.is_empty() {
            self.pool.extend(got);
            self.pool.sort_by(|a, b| b.score.total_cmp(&a.score));
            self.dirty = true;
        }
    }

    /// The pool's field `k` (0: the best) becomes the field (`ungenerate` takes it back).
    fn take(&mut self, k: usize) -> bool {
        self.poll();
        let Some(c) = self.pool.get_mut(k) else { return false };
        c.used = true;
        let (cells, src, id) = (c.cells.clone(), c.gen_src.clone(), c.id);
        self.before = Some(std::mem::replace(&mut self.cells, cells));
        self.gen_src = src;
        self.chosen = Some(id);
        self.dirty = true;
        self.save();
        true
    }

    /// GEN: the best field made ahead not taken yet, at once; with none, a generation now
    /// (and, in the editor, 30 more start being made for the next GENs).
    fn gen_next(&mut self) -> bool {
        self.poll();
        if let Some(k) = self.pool.iter().position(|c| !c.used) {
            return self.take(k);
        }
        let ok = self.generate();
        if self.live && self.pool_rx.is_none() {
            self.pregen(POOL);
        }
        ok
    }

    /// Open or close the chooser; opening it starts the fields being made if there are none.
    fn set_choosing(&mut self, on: bool) {
        self.choosing = on;
        self.ch_hover = None;
        self.dirty = true;
        if on {
            self.poll();
            if self.pool.is_empty() && self.pool_rx.is_none() {
                self.pregen(POOL);
            }
        }
    }

    /// The chooser's slot at view point (x, y), if any.
    fn ch_slot(&self, x: f32, y: f32) -> Option<usize> {
        let a = (G as u32 * self.cell) as f32;
        if x < 0.0 || y < 0.0 || x >= a || y >= a {
            return None;
        }
        let (sw, sh) = (a / CH_COLS as f32, a / CH_ROWS as f32);
        Some((y / sh) as usize * CH_COLS + (x / sw) as usize).filter(|&k| k < CH_COLS * CH_ROWS)
    }

    /// The chooser, over the field: the pool's fields in small, best first (top left), each
    /// with its triggers a second and randomness; frames where some are still being made.
    fn draw_chooser(&mut self) {
        let c = self.cell as usize;
        let ww = (G + PANEL) * c;
        let a = G * c;
        for y in 0..a {
            self.out[y * ww..y * ww + a].fill(0);
        }
        let (sw, sh) = (a / CH_COLS, a / CH_ROWS);
        let sc = (c / 8).max(1);
        let tc = ((sw.saturating_sub(6)).min(sh.saturating_sub(7 * sc + 6)) / G).max(1);
        let tw = tc * G;
        for k in 0..CH_COLS * CH_ROWS {
            let (x0, y0) = ((k % CH_COLS) * sw + sw.saturating_sub(tw) / 2, (k / CH_COLS) * sh + 3);
            let frame = |out: &mut Vec<u32>, col: u32| {
                for t in 0..tw + 4 {
                    for (u, v) in [(t, 0), (t, tw + 3), (0, t), (tw + 3, t)] {
                        if let Some(p) = out.get_mut((y0 + v - 2) * ww + x0 + u - 2) {
                            *p = col;
                        }
                    }
                }
            };
            let Some(cand) = self.pool.get(k) else {
                // still being made
                if k < self.pool_n && self.pool_rx.is_some() {
                    frame(&mut self.out, 0x282828);
                }
                continue;
            };
            for y in 0..G {
                for x in 0..G {
                    let col = shade(cand.cells[y * G + x], on_edge(x, y));
                    for v in 0..tc {
                        let row = (y0 + y * tc + v) * ww + x0 + x * tc;
                        self.out[row..row + tc].fill(col);
                    }
                }
            }
            let hover = self.ch_hover == Some(k);
            let now = self.chosen == Some(cand.id);
            frame(&mut self.out, if hover { 0xffffff } else if now { 0xa0a0a0 } else { 0x404040 });
            // triggers a second, randomness (.62)
            let r = format!("{:.2}", cand.rand);
            let t = format!("{:.1} {}", cand.rate, r.trim_start_matches('0'));
            let col = if hover || now { 0xffffff } else if cand.used { 0x505050 } else { 0x909090 };
            let x = (k % CH_COLS) * sw + sw.saturating_sub(t.len() * 4 * sc - sc) / 2;
            text(&mut self.out, ww, x, y0 + tw + 2 + sc * 2, sc, &t, col);
        }
    }

    // ---- wall-hit marks (the editor asks for the view every frame it shows it)

    /// New impacts become X marks; live marks fade.
    fn marks(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.shard_t).as_secs_f32().min(0.1);
        self.shard_t = now;
        let impacts = std::mem::take(&mut self.impacts);
        for (x, y, dir) in impacts {
            // an X where it hit, fading out
            let _ = dir;
            self.shards.push(Shard { x, y, vx: 0.0, vy: 0.0, life: X_LIFE, life0: X_LIFE });
        }
        if self.shards.len() > MAX_SHARDS {
            let extra = self.shards.len() - MAX_SHARDS;
            self.shards.drain(..extra);
        }
        if self.shards.is_empty() {
            return;
        }
        let drag = (-4.0 * dt).exp();
        for s in &mut self.shards {
            s.x += s.vx * dt;
            s.y += s.vy * dt;
            s.vx *= drag;
            s.vy *= drag;
            s.life -= dt;
        }
        self.shards.retain(|s| s.life > 0.0);
        // redraw while any are flying (and once more when the last is gone)
        self.dirty = true;
    }

    // ---- the picture

    fn render(&mut self) {
        // the box's inlet count (for the arrow to a manifestor's inlet)
        let n_in = 1 + self.counts().0 as usize;
        let c = self.cell as usize;
        let w = G * c;
        self.px.clear();
        self.px.resize(w * w, 0);
        let px = &mut self.px;
        let fill = |px: &mut Vec<u32>, x: usize, y: usize, x0: usize, y0: usize, x1: usize, y1: usize, col: u32| {
            for yy in y * c + y0..y * c + y1 {
                for xx in x * c + x0..x * c + x1 {
                    px[yy * w + xx] = col;
                }
            }
        };
        // the side of a cell facing `dir`, `t` pixels thick (a corner block for diagonals)
        let side = |dir: u8, t: usize, m: usize| {
            let (dx, dy) = DIRS[dir as usize % 8];
            let span = |d: i32| match d {
                1 => (c - m - t, c - m),
                -1 => (m, m + t),
                _ => (m, c - m),
            };
            let ((x0, x1), (y0, y1)) = (span(dx), span(dy));
            (x0, y0, x1, y1)
        };
        // a square dot at every position (dimmer on the perimeter, none at its corners)
        let d = (c / 4).max(1);
        let o = (c - d) / 2;
        let m = if c >= 4 { c / 8 + 1 } else { 0 };
        let t = (c / 3).max(1);
        for y in 0..G {
            for x in 0..G {
                let edge = on_edge(x, y);
                match self.cells[y * G + x] {
                    Cell::Empty => fill(px, x, y, o, o, o + d, o + d, if edge { 0x1c1c1c } else { 0x383838 }),
                    Cell::Emitter { dir, .. } => {
                        fill(px, x, y, m, m, c - m, c - m, 0x8c8c8c);
                        let (x0, y0, x1, y1) = side(dir, t, m);
                        fill(px, x, y, x0, y0, x1, y1, 0xffffff);
                    }
                    Cell::Redirect { dir } => {
                        fill(px, x, y, o, o, o + d, o + d, 0x8c8c8c);
                        let (x0, y0, x1, y1) = side(dir, t, m);
                        fill(px, x, y, x0, y0, x1, y1, 0xc8c8c8);
                    }
                    // walls are drawn below, as lines between their dots
                    Cell::Wall => fill(px, x, y, o, o, o + d, o + d, 0xa8a8a8),
                    Cell::Split { dir } => {
                        // a hollow diamond, with a bright mark on the side the copy leaves by
                        let h = c as i32 / 2;
                        let r = (h - (m as i32)).max(1);
                        for k in -r..=r {
                            let q = r - k.abs();
                            for (u, v) in [(k, q), (k, -q)] {
                                let (xx, yy) = (x as i32 * c as i32 + h + u, y as i32 * c as i32 + h + v);
                                if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < w {
                                    px[yy as usize * w + xx as usize] = 0xb0b0b0;
                                }
                            }
                        }
                        let (x0, y0, x1, y1) = side(dir, t, m);
                        fill(px, x, y, x0, y0, x1, y1, 0xffffff);
                    }
                    Cell::Speed { up, .. } => {
                        // four arrows: pointing out (accelerator) or in (decelerator)
                        fill(px, x, y, o, o, o + d, o + d, 0x8c8c8c);
                        if c >= 8 {
                            let h = c as i32 / 2;
                            let (a, b) = (h / 3, h - 1); // shaft from a to b off the centre
                            let tip = if up { b } else { a };
                            let back = if up { -1 } else { 1 };
                            let dot = |px: &mut Vec<u32>, u: i32, v: i32| {
                                let (xx, yy) = (x as i32 * c as i32 + h + u, y as i32 * c as i32 + h + v);
                                if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < w {
                                    px[yy as usize * w + xx as usize] = 0xe0e0e0;
                                }
                            };
                            for (ux, uy) in [(1i32, 0i32), (0, 1), (-1, 0), (0, -1)] {
                                for t in a..=b {
                                    dot(px, ux * t, uy * t);
                                }
                                // the head: a chevron at the tip
                                for s in 1..=(h / 4).max(1) {
                                    let (bx, by) = (ux * (tip + back * s), uy * (tip + back * s));
                                    dot(px, bx + uy * s, by + ux * s);
                                    dot(px, bx - uy * s, by - ux * s);
                                }
                            }
                        }
                    }
                    Cell::Mirror { axis } => {
                        // the mirror's line across the cell (2 pixels thick when there is room)
                        let th = if c >= 8 { 2 } else { 1 };
                        for k in 0..c {
                            for j in 0..th {
                                let (xx, yy) = match axis {
                                    0 => (k, (c - th) / 2 + j),
                                    1 => (k, (k + j).min(c - 1)),
                                    2 => ((c - th) / 2 + j, k),
                                    _ => (k, (c - 1 - k + j).min(c - 1)),
                                };
                                px[(y * c + yy) * w + x * c + xx] = 0xe0e0e0;
                            }
                        }
                    }
                    Cell::Carousel { dir, .. } => {
                        // a ring (it turns) with the way the next signal leaves bright
                        let r = (m, c - m);
                        for k in r.0..r.1 {
                            for (xx, yy) in [(k, r.0), (k, r.1 - 1), (r.0, k), (r.1 - 1, k)] {
                                px[(y * c + yy) * w + x * c + xx] = 0x8c8c8c;
                            }
                        }
                        let (x0, y0, x1, y1) = side(dir, t, m);
                        fill(px, x, y, x0, y0, x1, y1, 0xffffff);
                    }
                    Cell::Source { dir, .. } => {
                        // a grey + whose arm on the emitting side is bright (a bright
                        // corner for the diagonals)
                        let (a, b) = (c / 2 - c / 8, c / 2 + c.div_ceil(8));
                        let (a, b) = if b > a { (a, b) } else { (0, c) };
                        fill(px, x, y, 0, a, c, b, 0x808080);
                        fill(px, x, y, a, 0, b, c, 0x808080);
                        let (x0, y0, x1, y1) = match DIRS[dir as usize] {
                            (1, 0) => (a, a, c, b),
                            (-1, 0) => (0, a, b, b),
                            (0, 1) => (a, a, b, c),
                            (0, -1) => (a, 0, b, b),
                            _ => side(dir, (c / 4).max(1), 0),
                        };
                        fill(px, x, y, x0, y0, x1, y1, 0xffffff);
                    }
                    Cell::Sensor { flash, through, .. } => {
                        fill(px, x, y, 0, 0, c, c, if flash > 0 { 0xffffff } else { 0x6c6c6c });
                        if flash == 0 && c >= 4 {
                            // absorbing: a full outline; through: only its corners (open sides)
                            fill(px, x, y, 1, 1, c - 1, c - 1, 0x121212);
                            if through {
                                let k = (c / 4).max(1);
                                fill(px, x, y, k, 0, c - k, c, 0x121212);
                                fill(px, x, y, 0, k, c, c - k, 0x121212);
                            }
                            fill(px, x, y, o, o, o + d, o + d, 0x383838);
                        }
                    }
                }
            }
        }
        // walls: a line from dot to dot between neighbouring wall cells (a diagonal only
        // where no corner wall already joins the two), so a painted wall reads as one line
        let th = if c >= 8 { 2 } else { 1 };
        let wall = |x: i32, y: i32| x >= 0 && y >= 0 && x < G as i32 && y < G as i32 && self.cells[y as usize * G + x as usize] == Cell::Wall;
        for y in 0..G as i32 {
            for x in 0..G as i32 {
                if !wall(x, y) {
                    continue;
                }
                for (dx, dy) in [(1, 0), (0, 1), (1, 1), (-1, 1)] {
                    if !wall(x + dx, y + dy) || (dx != 0 && dy != 0 && (wall(x + dx, y) || wall(x, y + dy))) {
                        continue;
                    }
                    // from this dot's centre to the neighbour's, a th x th brush
                    let (cx, cy) = ((x as usize * c + c / 2) as i32, (y as usize * c + c / 2) as i32);
                    for k in 0..=c as i32 {
                        let (px0, py0) = (cx + dx * k - th / 2, cy + dy * k - th / 2);
                        for j in 0..th {
                            for i in 0..th {
                                let (xx, yy) = (px0 + i, py0 + j);
                                if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < w {
                                    px[yy as usize * w + xx as usize] = 0xa8a8a8;
                                }
                            }
                        }
                    }
                }
            }
        }
        // where signals hit walls: an X, fading out
        for sh in &self.shards {
            let l = (sh.life / sh.life0).clamp(0.0, 1.0);
            let col = ((0x40 as f32 + l * 0xbf as f32) as u32) * 0x010101;
            let (cx, cy) = ((sh.x + 0.5) * c as f32, (sh.y + 0.5) * c as f32);
            let r = (c as f32 * 0.35).max(1.5) as i32;
            for k in -r..=r {
                for (xx, yy) in [(cx as i32 + k, cy as i32 + k), (cx as i32 + k, cy as i32 - k)] {
                    if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < w {
                        px[yy as usize * w + xx as usize] = col;
                    }
                }
            }
        }
        // resting on a manifestor: an arrow from it to its inlet on the box's top edge (where
        // the editor draws inlet k of n: (box width - 7) * k / (n - 1), scaled to the view)
        if let Some((hx, hy)) = self.hover {
            if let Cell::Source { num, .. } = self.cells[hy * G + hx] {
                let n = n_in;
                let k = num as usize + 1;
                let bw = (G as u32 * BOX_CELL) as f32;
                let scale = w as f32 / bw;
                let ix = if n > 1 { ((bw - 7.0) * k as f32 / (n - 1) as f32 + 3.5) * scale } else { 3.5 * scale };
                let (x0, y0) = ((hx as f32 + 0.5) * c as f32, (hy as f32 + 0.5) * c as f32);
                let (x1, y1) = (ix.min(w as f32 - 1.0), 0.0f32);
                let th = if c >= 8 { 2 } else { 1 };
                let line = |px: &mut Vec<u32>, (ax, ay): (f32, f32), (bx, by): (f32, f32)| {
                    let n = ((bx - ax).abs().max((by - ay).abs()).ceil() as i32).max(1);
                    for i in 0..=n {
                        let t = i as f32 / n as f32;
                        let (x, y) = ((ax + (bx - ax) * t) as i32, (ay + (by - ay) * t) as i32);
                        for j in 0..th {
                            for q in 0..th {
                                let (xx, yy) = (x + q, y + j);
                                if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < w {
                                    px[yy as usize * w + xx as usize] = 0xffffff;
                                }
                            }
                        }
                    }
                };
                line(px, (x0, y0), (x1, y1));
                // the head: two strokes back from the tip, 25 degrees either side
                let (dx, dy) = (x1 - x0, y1 - y0);
                let len = (dx * dx + dy * dy).sqrt().max(1.0);
                let (ux, uy) = (dx / len, dy / len);
                let hl = (c as f32 * 0.9).max(6.0);
                for sgn in [-1.0f32, 1.0] {
                    let (ca, sa) = (25f32.to_radians().cos(), sgn * 25f32.to_radians().sin());
                    let (rx, ry) = (-(ux * ca - uy * sa), -(ux * sa + uy * ca));
                    line(px, (x1, y1), (x1 + rx * hl, y1 + ry * hl));
                }
            }
        }
        // signals light their dot; signals stacked on one position add a ring each around it
        // (as many as the cell has room for)
        let mut stack = vec![0u16; G * G];
        // the fastest signal on a position sets its dot's brightness (speed 2 and up: white)
        let mut fast = vec![0f32; G * G];
        for mv in &self.movers {
            let i = mv.y as usize * G + mv.x as usize;
            stack[i] = stack[i].saturating_add(1);
            fast[i] = fast[i].max(mv.speed);
        }
        // the way fast signals went this step, fading back from where they are
        for &(x, y, b) in &self.trail {
            let (x, y) = (x as usize, y as usize);
            let l = 0x48 + b as u32 * 0x70 / 255;
            if stack[y * G + x] == 0 && x < G && y < G {
                fill(px, x, y, o, o, o + d, o + d, l * 0x010101);
            }
        }
        for (i, &n) in stack.iter().enumerate().filter(|(_, &n)| n > 0) {
            let (x, y) = (i % G, i / G);
            let l = 0x60 + ((fast[i] / 2.0).min(1.0) * 159.0) as u32;
            fill(px, x, y, o, o, o + d, o + d, l * 0x010101);
            for r in 1..n as usize {
                let g = 2 * r;
                if g > o || o + d + g > c {
                    break;
                }
                let (a, b) = (o - g, o + d + g - 1);
                for t in a..=b {
                    for (xx, yy) in [(t, a), (t, b), (a, t), (b, t)] {
                        px[(y * c + yy) * w + x * c + xx] = 0xd0d0d0;
                    }
                }
            }
        }
        if let Some((x, y)) = self.hover {
            for t in 0..c {
                for (xx, yy) in [(x * c + t, y * c), (x * c + t, y * c + c - 1), (x * c, y * c + t), (x * c + c - 1, y * c + t)] {
                    px[yy * w + xx] = 0x7c7c7c;
                }
            }
        }
        // the trail is the way since the last picture
        self.trail.clear();
        self.serial += 1;
        self.dirty = false;
    }
}

impl Piece for Field {
    const NAME: &'static str = "field";
    const CATEGORY: &'static str = "audio";
    const ABOUT: &'static str = "rhythm field: emitters, redirectors and sensors on a 32 x 32 grid";

    /// a dotted square: the field's grid of square dots
    fn icon() -> Option<Vec<u32>> {
        let n = rpd_piece::ICON;
        let mut v = vec![0u32; n * n];
        // 7 x 7 dots, 2 pixels each, every 4 pixels, centred
        let o = (n - (6 * 4 + 2)) / 2;
        for j in 0..7 {
            for i in 0..7 {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    v[(o + j * 4 + dy) * n + o + i * 4 + dx] = 0xffffff;
                }
            }
        }
        Some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut f = Field::blank(if cx.sr > 0.0 { cx.sr } else { 48000.0 }, cx.live);
        for a in args {
            match a {
                Atom::S(s) => f.file = Some(cx.dir.join(format!("{s}.field"))),
                Atom::F(b) if *b > 0.0 => f.bpm = *b as f64,
                Atom::F(b) => return Err(format!("field: bad tempo {b}")),
            }
        }
        f.load();
        Ok(f)
    }

    /// Kept in the patch: the layout file's lines as atoms, `|` between lines (so the patch
    /// holds the field even without a name, or when the .field file is lost).
    fn save_state(&mut self) -> Option<Vec<Atom>> {
        let text = self.layout_text();
        let mut v = vec![];
        for line in text.lines() {
            if !v.is_empty() {
                v.push(Atom::S("|".into()));
            }
            for w in line.split_whitespace() {
                v.push(match w.parse::<f32>() {
                    Ok(f) if f.is_finite() => Atom::F(f),
                    _ => Atom::S(w.into()),
                });
            }
        }
        Some(v)
    }

    /// The copy from the patch: used unless the layout already came from the field's file
    /// (which is saved on every edit, so it's newer); writes the file back if it was lost.
    fn restore_state(&mut self, state: &[Atom]) {
        if self.from_file {
            return;
        }
        let mut text = String::new();
        for a in state {
            match a {
                Atom::S(s) if s.as_str() == "|" => text.push('\n'),
                Atom::S(s) => {
                    text += s.as_str();
                    text.push(' ');
                }
                Atom::F(f) => {
                    text += &f.to_string();
                    text.push(' ');
                }
            }
        }
        self.load_text(&text);
        self.dirty = true;
        self.save();
    }

    /// inlet 0: control; inlet k + 1: source k.  Outlet 0: every hit with its sensor;
    /// outlet n + 1: sensor n.
    fn shape(&self) -> Shape {
        let (i, o) = self.counts();
        Shape { inlets: 1 + i, outlets: 1 + o, tick: 1, ..Default::default() }
    }

    fn msg(&mut self, inlet: usize, sel: &str, a: &[Atom], o: &mut Out) {
        if inlet > 0 {
            // anything into a source's inlet sends its movers
            // a float 0..127 (as MIDI velocity) is the signals' speed: 32 is one cell a step,
            // 127 almost four, 0 sends nothing.  Anything else (bang) sends speed 1.
            let speed = match a.first().and_then(Atom::f).filter(|_| sel == "float" || sel == "list") {
                Some(v) if v.clamp(0.0, 127.0) <= 0.0 || v.is_nan() => return,
                Some(v) => speed_of(v.min(127.0) / IN_UNIT),
                None => 1.0,
            };
            self.emit_source(inlet as u16 - 1, speed);
            self.send_hits(o);
            return;
        }
        let f = |i: usize| a.get(i).and_then(Atom::f);
        // a position from the message: -1..32 (the perimeter included), to grid coordinates
        let xy = || match (f(0), f(1)) {
            (Some(x), Some(y)) if (-1.0..=N as f32).contains(&x) && (-1.0..=N as f32).contains(&y) => {
                Some(((x as i32 + 1) as usize, (y as i32 + 1) as usize))
            }
            _ => None,
        };
        let place = |me: &mut Self, c: Option<Cell>, what: &str, o: &mut Out| match (xy(), c) {
            (Some((x, y)), Some(c)) if me.put(x, y, c) => me.save(),
            (Some(_), Some(_)) => o.error(&format!("field: no {what} there (inlet sources go on the perimeter, emitters and redirectors inside)")),
            _ => o.error(&format!("field: {what} <x> <y> ...: positions are -1 to 32")),
        };
        match sel {
            "bang" | "step" => self.step_out(o),
            "bpm" | "float" => match f(0) {
                Some(b) if b > 0.0 => {
                    self.bpm = b as f64;
                    self.ext = false;
                }
                _ => o.error("field: bpm needs a positive number"),
            },
            "div" => match f(0) {
                Some(d) if d > 0.0 => self.div = d as f64,
                _ => o.error("field: div needs a positive number"),
            },
            // MIDI clock: 24 pulses a beat; the box follows them from now on (until `bpm`)
            "clock" => {
                if !self.ext {
                    self.ext = true;
                    self.phase = 0.0;
                }
                if self.running {
                    self.run_for(self.div / 24.0);
                    self.send_hits(o);
                }
            }
            "start" => {
                self.running = true;
                self.phase = 0.0;
                self.steps = 0;
                self.movers.clear();
                for c in &mut self.cells {
                    if let Cell::Emitter { period, count, .. } = c {
                        // emit on the first step
                        *count = period.saturating_sub(1);
                    }
                }
                self.dirty = true;
            }
            "continue" => self.running = true,
            "stop" => self.running = false,
            "sync" => self.phase = 0.0,
            "emitter" => {
                let c = Cell::Emitter {
                    dir: a.get(2).and_then(dir_of).unwrap_or(0),
                    period: f(3).unwrap_or(4.0).clamp(1.0, 999.0) as u16,
                    count: 0,
                    speed: speed_of(f(4).unwrap_or(1.0)),
                };
                place(self, Some(c), "emitter", o)
            }
            "wall" => place(self, Some(Cell::Wall), "wall", o),
            // accel / decel x y [factor]: signals through it go factor times faster / slower
            "splitter" => place(self, Some(Cell::Split { dir: a.get(2).and_then(dir_of).unwrap_or(0) }), "splitter", o),
            "accel" | "decel" => {
                let c = Cell::Speed { up: sel == "accel", k: mult_k(f(2).unwrap_or(2.0)) };
                place(self, Some(c), sel, o)
            }
            "mirror" => place(self, Some(Cell::Mirror { axis: axis_of_deg(f(2).unwrap_or(0.0)) }), "mirror", o),
            "carousel" => {
                let c = Cell::Carousel { dir: a.get(2).and_then(dir_of).unwrap_or(0), turn: (f(3).unwrap_or(2.0) as i32).rem_euclid(8) as u8 };
                place(self, Some(c), "carousel", o)
            }
            "redirect" => place(self, Some(Cell::Redirect { dir: a.get(2).and_then(dir_of).unwrap_or(0) }), "redirect", o),
            "inlet" => {
                let num = f(2).map(|n| n.clamp(0.0, MAX_NUM as f32 - 1.0) as u16).unwrap_or_else(|| self.free_num(true));
                let dir = match (a.get(3).and_then(dir_of), xy()) {
                    (Some(d), _) => d,
                    (None, Some((x, y))) => inward(x, y).unwrap_or(0),
                    _ => 0,
                };
                place(self, Some(Cell::Source { num, dir }), "inlet", o)
            }
            // sensor: absorbs the signals it senses; through: lets them go on
            "sensor" | "through" => {
                let num = f(2).map(|n| n.clamp(0.0, MAX_NUM as f32 - 1.0) as u16).unwrap_or_else(|| self.free_num(false));
                let through = sel == "through";
                self.sensor_kind(num, through);
                place(self, Some(Cell::Sensor { num, flash: 0, through }), sel, o)
            }
            "erase" => place(self, Some(Cell::Empty), "erase", o),
            "clear" => self.pick("clear all"),
            // generate [seed]: a new interior by wave function collapse; ungenerate: undo it
            "generate" | "gen" => {
                if let Some(seed) = f(0) {
                    // mixed (every bit of the seed counts), never 0 (xorshift's dead state)
                    self.rng = (seed as i64 as u32).wrapping_mul(0x9e37_79b1).wrapping_add(0x7f4a_7c15).max(1);
                }
                // with no seed, GEN's way: the best field made ahead, if there is one
                let ok = if f(0).is_some() { self.generate() } else { self.gen_next() };
                if !ok {
                    o.error("field: generate: no layout fits the example (try again or change it)");
                }
            }
            // pregen [n]: make n fields (30 at first) ahead, on threads; pick k: take the
            // k-th best (0: the best), or open / close the chooser; choose 1 / 0: the chooser
            "pregen" => self.pregen(f(0).map_or(POOL, |n| n.max(1.0) as usize)),
            "pick" => match f(0) {
                Some(k) if k >= 0.0 => {
                    if !self.take(k as usize) {
                        o.error(&format!("field: pick: no field {k} yet ({} made; pregen makes them)", self.pool.len()));
                    }
                }
                Some(_) => o.error("field: pick needs 0 (the best) or more"),
                None => self.set_choosing(!self.choosing),
            },
            "choose" => self.set_choosing(f(0).map_or(!self.choosing, |v| v != 0.0)),
            "ungenerate" => self.ungenerate(),
            // manifestors n: how many manifestors a generation places (0 .. 32)
            // rate r: the emitter triggers a second a generation aims at (0: don't tune)
            "rate" => match f(0) {
                Some(r) if r >= 0.0 => {
                    self.rate = r.min(1000.0);
                    self.epoch += 1;
                    self.save();
                }
                _ => o.error("field: rate needs a number of triggers a second (0: off)"),
            },
            // auto 1 / 0: manifestors shoot by themselves at random times and velocities
            "auto" => {
                let on = f(0).unwrap_or(if self.auto { 0.0 } else { 1.0 }) != 0.0;
                self.set_auto(on);
            }
            // bounce 1 / 0: the perimeter reflects signals like a mirror / lets them out
            // bounces n: how many times a signal may bounce before it goes out (4 at first)
            "bounces" => match f(0) {
                Some(n) if n >= 0.0 => {
                    self.bounces = n.min(255.0) as u8;
                    self.epoch += 1;
                    self.save();
                }
                _ => o.error("field: bounces needs a number 0 to 255"),
            },
            "bounce" => {
                self.bounce = f(0).unwrap_or(1.0) != 0.0;
                self.epoch += 1;
                self.save();
            }
            "stats" => {
                let t = self.stats();
                o.post(&t)
            }
            "manifestors" => match f(0) {
                Some(n) if n >= 0.0 => {
                    self.gen_n = (n as usize).min(32);
                    self.epoch += 1;
                    self.save();
                }
                _ => o.error("field: manifestors needs a number 0 to 32"),
            },
            "reset" => {
                self.steps = 0;
                self.movers.clear();
                self.dirty = true;
            }
            _ => o.error(&format!("field: no method for '{sel}'")),
        }
    }

    fn tick(&mut self, o: &mut Out) {
        self.poll();
        // a click's shot may have hit a sensor: the editor can't send, so it goes out now
        if !self.pending.is_empty() {
            self.send_hits(o);
        }
        if !self.running || self.ext {
            return;
        }
        // a scheduler tick is 64 samples: that much time for every signal's clock
        self.run_for(64.0 / self.sr * self.bpm / 60.0 * self.div);
        self.send_hits(o);
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        if sr > 0.0 {
            self.sr = sr;
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        self.marks();
        self.poll();
        // the field, and the panel (PANEL cells wide) at its right
        let cell = match self.vp {
            Some((w, h)) => (w / (G + PANEL) as u32).min(h / G as u32).max(1),
            None => BOX_CELL,
        };
        if cell != self.cell || self.dirty || self.px.is_empty() {
            self.cell = cell;
            if self.icon_cell != cell {
                self.make_icons();
            }
            self.render();
            self.compose();
        }
        let h = G as u32 * self.cell;
        let w = (G + PANEL) as u32 * self.cell;
        let (bw, bh) = ((G + PANEL) as u32 * BOX_CELL, G as u32 * BOX_CELL);
        Some(View { w, h, px: &self.out, serial: self.serial, bw, bh })
    }

    fn event(&mut self, ev: &Event) {
        let cell = self.cell_at(ev.x, ev.y);
        // the chooser takes the field area: hovering shows a field, a click takes it, a
        // right-click closes it
        if self.choosing && ev.x < (G as u32 * self.cell) as f32 {
            match ev.kind {
                EventKind::Move => {
                    let k = self.ch_slot(ev.x, ev.y).filter(|&k| k < self.pool.len());
                    if k != self.ch_hover {
                        self.ch_hover = k;
                        self.dirty = true;
                    }
                    return;
                }
                EventKind::Down if ev.button == 1 => {
                    if let Some(k) = self.ch_slot(ev.x, ev.y) {
                        if self.take(k) {
                            self.set_choosing(false);
                        }
                    }
                    return;
                }
                EventKind::Down if ev.button == 3 => {
                    self.set_choosing(false);
                    return;
                }
                EventKind::Up => {
                    // a thing dragged from the panel isn't dropped under the chooser
                    self.drag = None;
                }
                EventKind::Wheel => return,
                _ => {}
            }
        }
        match ev.kind {
            EventKind::Move => {
                if cell != self.hover {
                    self.hover = cell;
                    self.dirty = true;
                }
                if let (Some(c), Some(last)) = (cell, self.paint) {
                    if c != last && !matches!(self.tool, Tool::Emitter | Tool::Redirect | Tool::Carousel | Tool::Split) {
                        // every cell between the last pointer position and this one: a fast
                        // drag leaves no gaps
                        let (dx, dy) = (c.0 as i32 - last.0 as i32, c.1 as i32 - last.1 as i32);
                        let n = dx.abs().max(dy.abs());
                        for k in 1..=n {
                            let x = last.0 as i32 + (dx * k + dx.signum() * n / 2) / n;
                            let y = last.1 as i32 + (dy * k + dy.signum() * n / 2) / n;
                            self.apply((x as usize, y as usize), false);
                        }
                        self.paint = Some(c);
                    }
                }
            }
            EventKind::Down if ev.button == 1 && ev.x >= (G as u32 * self.cell) as f32 => {
                // the panel: a thing (picked as the tool, and dragged), or a button
                let (x, y) = (ev.x, ev.y);
                let inside = |(x0, y0, x1, y1): (u32, u32, u32, u32)| x >= x0 as f32 && x < x1 as f32 && y >= y0 as f32 && y < y1 as f32;
                if let Some(k) = (0..TOOLS.len()).find(|&k| inside(slot(self.cell, k))) {
                    self.tool = TOOLS[k].0;
                    self.drag = Some(k);
                } else if let Some(k) = buttons(self.cell).into_iter().position(inside) {
                    match k {
                        // GEN with the chooser open: 30 new fields to choose from
                        0 if self.choosing => self.pregen(POOL),
                        0 => {
                            self.gen_next();
                        }
                        1 => self.set_auto(!self.auto),
                        _ => self.set_choosing(!self.choosing),
                    }
                    self.pressed = Some(k);
                }
                self.dirty = true;
            }
            EventKind::Down if ev.button == 1 => {
                if let Some(c) = cell {
                    self.stroke_num = None;
                    self.apply(c, true);
                    self.paint = Some(c);
                }
            }
            EventKind::Down if ev.button == 3 => self.menu = Some((ev.x, ev.y)),
            EventKind::Up if ev.button == 1 => {
                if self.pressed.take().is_some() {
                    self.dirty = true;
                }
                // a thing dragged from the panel lands where it is let go
                if self.drag.take().is_some() {
                    if let Some(c) = cell {
                        self.stroke_num = None;
                        self.apply(c, true);
                        self.save();
                    }
                    self.dirty = true;
                }
                if self.paint.take().is_some() {
                    self.save();
                }
            }
            EventKind::Wheel => {
                let Some((x, y)) = cell else { return };
                let d: i32 = if ev.dy > 0.0 { -1 } else if ev.dy < 0.0 { 1 } else { return };
                match self.at(x, y) {
                    // shift: the speed of its signals, in quarter cells per step
                    Cell::Emitter { speed, .. } if ev.mods & 1 != 0 => *speed = speed_of(((*speed * 4.0).round() + d as f32) / 4.0),
                    Cell::Emitter { period, .. } => *period = (*period as i32 + d).clamp(1, 999) as u16,
                    // how far a carousel turns per signal: 1..7 eighths (45 .. 315 degrees)
                    Cell::Mirror { axis } => *axis = (*axis as i32 + d).rem_euclid(4) as u8,
                    Cell::Speed { k, .. } => *k = (*k as i32 + d).clamp(0, MULTS.len() as i32 - 1) as u8,
                    Cell::Carousel { turn, .. } => *turn = (*turn as i32 + d).clamp(1, 7) as u8,
                    Cell::Source { num, .. } | Cell::Sensor { num, .. } => *num = (*num as i32 + d).clamp(0, MAX_NUM as i32 - 1) as u16,
                    _ => return,
                }
                self.dirty = true;
                self.save();
            }
            EventKind::KeyDown => {
                let dir = ["Right", "Down", "Left", "Up"].iter().position(|k| *k == ev.text).map(|d| d * 2);
                match (ev.text, dir) {
                    (_, Some(d)) => {
                        self.tool_dir = d as u8;
                        if let Some((x, y)) = self.hover {
                            match self.at(x, y) {
                                Cell::Emitter { dir, .. } | Cell::Redirect { dir } | Cell::Carousel { dir, .. } | Cell::Split { dir } => *dir = d as u8,
                                Cell::Source { dir, .. } if enters(x, y, d as u8) => *dir = d as u8,
                                _ => {}
                            }
                            self.save();
                        }
                    }
                    ("E", _) => self.tool = Tool::Emitter,
                    ("R", _) => self.tool = Tool::Redirect,
                    ("C", _) => self.tool = Tool::Carousel,
                    ("M", _) => self.tool = Tool::Mirror,
                    ("W", _) => self.tool = Tool::Wall,
                    ("A", _) => self.tool = Tool::Accel,
                    ("Y", _) => self.tool = Tool::Split,
                    ("D", _) => self.tool = Tool::Decel,
                    ("I" | "+" | "Keypad +", _) => self.tool = Tool::Source,
                    ("S", _) => self.tool = Tool::Sensor,
                    ("T", _) => self.tool = Tool::Through,
                    ("X", _) => self.tool = Tool::Erase,
                    ("G", _) => {
                        self.gen_next();
                    }
                    ("P", _) => self.set_choosing(!self.choosing),
                    ("Escape", _) if self.choosing => self.set_choosing(false),
                    ("U", _) => self.ungenerate(),
                    ("Space", _) => self.running = !self.running,
                    ("Delete" | "Backspace", _) => {
                        if let Some((x, y)) = self.hover {
                            self.epoch += 1;
                            *self.at(x, y) = Cell::Empty;
                            self.save();
                        }
                    }
                    _ => return,
                }
                self.dirty = true;
            }
            EventKind::Text if ev.text == "+" => {
                self.tool = Tool::Source;
                self.dirty = true;
            }
            EventKind::MenuPick => self.pick(ev.text),
            EventKind::Viewport => {
                self.vp = (ev.x > 0.0 && ev.y > 0.0).then_some((ev.x as u32, ev.y as u32));
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn ui(&mut self) -> Option<Ui> {
        let (x, y) = self.menu.take()?;
        let mut items: Vec<String> = TOOLS.iter().map(|&(t, n)| if self.tool == t { format!("* {n}") } else { n.to_string() }).collect();
        items.push(if self.running { "stop" } else { "start" }.to_string());
        items.push(if self.bounce { "* perimeter bounce" } else { "perimeter bounce" }.to_string());
        items.push("clear movers".to_string());
        items.push("clear all".to_string());
        items.push("generate (wave function collapse)".to_string());
        items.push(if self.choosing { "* pick a generated field" } else { "pick a generated field" }.to_string());
        if self.before.is_some() {
            items.push("undo generate".to_string());
        }
        Some(Ui::Menu { x, y, items })
    }
}

rpd_piece::export!(Field);
