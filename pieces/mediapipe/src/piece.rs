//! The [mediapipe] box: a camera or file in, landmarks out as Pd messages, and a view of
//! the frame with what was found drawn over it.
//!
//! Each task runs on a thread of its own (models load there, so creating the box is
//! instant); results come back through a channel and go out on `tick`.

use crate::geom::Image;
use crate::source::{Input, Reader, Slot};
use crate::tasks::*;
use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

/// threads each task's models may use
const POOL: usize = 2;

/// What the box tracks.
#[derive(Clone, Copy, PartialEq)]
struct Want {
    hands: bool,
    gestures: bool,
    pose: bool,
    face: bool,
    blend: bool,
    /// world landmarks out too (metres)
    world: bool,
    num_hands: usize,
    num_faces: usize,
}

/// From the worker threads.
enum Res {
    Size(usize, usize),
    /// (with the frame they were found in, for the view)
    Hands(Vec<Hand>, Arc<Image>),
    Pose(Vec<Body>, Arc<Image>),
    Face(Vec<FaceMesh>, Arc<Image>),
    Fps(usize, f32),
    Err(String),
}

/// The tasks, in the order of the view's toggles and of the fps readouts.
const TASKS: [&str; 5] = ["hands", "gestures", "pose", "face", "blendshapes"];

/// A running source and its trackers (the trackers stop on their own once `slot` ends).
struct Run {
    slot: Arc<Slot>,
    _reader: Reader,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.slot.end();
    }
}

/// A tracker thread: make the task (loading its models), then run it on each new frame.
fn worker<T: 'static>(
    k: usize,
    slot: Arc<Slot>,
    tx: Sender<Res>,
    track: bool,
    make: impl FnOnce() -> Result<T, String> + Send + 'static,
    mut run: impl FnMut(&mut T, &Arc<Image>, bool) -> Result<Res, String> + Send + 'static,
) {
    let _ = std::thread::Builder::new().name(format!("mediapipe-{}", TASKS[k])).spawn(move || {
        // a pool of its own, so the tasks don't wait on each other
        let pool = tract_linalg::multithread::Executor::multithread_with_name(POOL, &format!("mediapipe-{}", TASKS[k]));
        tract_linalg::multithread::multithread_tract_scope(pool, move || {
        let mut t = match make() {
            Ok(t) => t,
            Err(e) => return drop(tx.send(Res::Err(format!("{}: {e}", TASKS[k])))),
        };
        let (mut seen, mut n, mut since) = (0, 0, Instant::now());
        while let Some((f, img)) = slot.next(seen) {
            seen = f;
            match run(&mut t, &img, track) {
                Ok(r) => {
                    if tx.send(r).is_err() {
                        return;
                    }
                }
                Err(e) => return drop(tx.send(Res::Err(format!("{}: {e}", TASKS[k])))),
            }
            n += 1;
            let dt = since.elapsed().as_secs_f32();
            if dt >= 1.0 {
                let _ = tx.send(Res::Fps(k, n as f32 / dt));
                (n, since) = (0, Instant::now());
            }
        }
        })
    });
}

const HAND_LINES: [(usize, usize); 21] = [
    (0, 1), (1, 2), (2, 3), (3, 4), (0, 5), (5, 6), (6, 7), (7, 8), (5, 9), (9, 10), (10, 11), (11, 12), (9, 13), (13, 14), (14, 15),
    (15, 16), (13, 17), (0, 17), (17, 18), (18, 19), (19, 20),
];
const POSE_LINES: [(usize, usize); 35] = [
    (11, 12), (11, 13), (13, 15), (12, 14), (14, 16), (11, 23), (12, 24), (23, 24), (23, 25), (25, 27), (24, 26), (26, 28), (27, 29),
    (29, 31), (27, 31), (28, 30), (30, 32), (28, 32), (15, 17), (15, 19), (15, 21), (17, 19), (16, 18), (16, 20), (16, 22), (18, 20),
    (0, 1), (1, 2), (2, 3), (3, 7), (0, 4), (4, 5), (5, 6), (6, 8), (9, 10),
];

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
        ':' => [0, 2, 0, 2, 0],
        '/' => [1, 1, 2, 4, 4],
        _ => [0; 5],
    }
}

fn tw(t: &str, sc: usize) -> usize {
    (t.chars().count() * 4).saturating_sub(1) * sc
}

const BW: u32 = 240;
const BH: u32 = 210;

pub struct MediaPipe {
    want: Want,
    mirror: bool,
    dir: PathBuf,
    input: Option<Input>,
    run: Option<Run>,
    rx: Option<Receiver<Res>>,
    seen: u64,
    /// the newest frame, for the view
    frame: Option<Arc<Image>>,
    size: (usize, usize),
    // the last results, for the view: point lists
    hands: Vec<Vec<(f32, f32)>>,
    pose: Vec<Vec<(f32, f32)>>,
    face: Vec<Vec<(f32, f32)>>,
    fps: [f32; 5],
    // ---- the view
    vp: Option<(u32, u32)>,
    px: Vec<u32>,
    pw: usize,
    ph: usize,
    serial: u64,
    toggles: Vec<(usize, usize)>,
    cam_btn: (usize, usize),
    rows: [(usize, usize); 3],
    /// started / stopped from the view: done (and told) on the next tick
    pending: Option<Input>,
    stopped: bool,
    /// a task has sent results (the view then shows the frames they came from)
    answered: bool,
}

fn f(v: f32) -> Atom {
    Atom::F(v)
}

impl MediaPipe {
    fn task_on(&self, k: usize) -> bool {
        [self.want.hands, self.want.gestures, self.want.pose, self.want.face, self.want.blend][k]
    }
    fn set_task(&mut self, k: usize, on: bool) {
        let w = &mut self.want;
        match k {
            0 => w.hands = on,
            1 => w.gestures = on,
            2 => w.pose = on,
            3 => w.face = on,
            _ => w.blend = on,
        }
    }

    /// Start (or restart) reading `input` with the tasks wanted.
    fn start(&mut self, input: Input, o: &mut Out) {
        self.stop();
        let slot = Slot::new();
        let (tx, rx) = channel();
        let tx2 = tx.clone();
        let reader = match Reader::start(&input, self.mirror, slot.clone(), move |r| {
            let _ = tx2.send(match r {
                Ok((w, h)) => Res::Size(w, h),
                Err(e) => Res::Err(e),
            });
        }) {
            Ok(r) => r,
            Err(e) => return o.error(&format!("mediapipe: {e}")),
        };
        let track = !input.still();
        let w = self.want;
        let e = |x: String| x;
        if w.hands || w.gestures {
            let g = w.gestures;
            let n = w.num_hands;
            worker(0, slot.clone(), tx.clone(), track, move || {
                let mut h = Hands::new(g).map_err(|x| e(x.to_string()))?;
                h.max = n;
                Ok(h)
            }, |h, img, tr| h.run(img, tr).map(|v| Res::Hands(v, img.clone())).map_err(|x| x.to_string()));
        }
        if w.pose {
            worker(2, slot.clone(), tx.clone(), track, || Pose::new().map_err(|x| x.to_string()), |p, img, tr| p.run(img, tr).map(|v| Res::Pose(v, img.clone())).map_err(|x| x.to_string()));
        }
        if w.face || w.blend {
            let (b, n) = (w.blend, w.num_faces);
            worker(3, slot.clone(), tx.clone(), track, move || {
                let mut f = Face::new(b).map_err(|x| x.to_string())?;
                f.max = n;
                Ok(f)
            }, |f, img, tr| f.run(img, tr).map(|v| Res::Face(v, img.clone())).map_err(|x| x.to_string()));
        }
        self.run = Some(Run { slot, _reader: reader });
        self.rx = Some(rx);
        self.input = Some(input);
        self.seen = 0;
        self.answered = false;
        self.fps = [0.0; 5];
        o.send(3, "running", &[f(1.0)]);
    }

    fn stop(&mut self) {
        self.run = None;
        self.rx = None;
        self.hands.clear();
        self.pose.clear();
        self.face.clear();
    }

    /// Restart with the same input (after the tasks or mirror changed).
    fn restart(&mut self, o: &mut Out) {
        if self.run.is_some() {
            if let Some(i) = self.input.clone() {
                self.start(i, o);
            }
        }
    }

    fn emit(&mut self, r: Res, o: &mut Out) {
        let w = self.want;
        match r {
            Res::Size(x, y) => {
                self.size = (x, y);
                o.send(3, "size", &[f(x as f32), f(y as f32)]);
            }
            Res::Fps(k, v) => {
                self.fps[k] = v;
                if k == 0 && w.gestures {
                    self.fps[1] = v;
                }
                if k == 3 && w.blend {
                    self.fps[4] = v;
                }
                o.send(3, "fps", &[Atom::S(TASKS[k].into()), f((v * 10.0).round() / 10.0)]);
            }
            Res::Err(e) => o.error(&format!("mediapipe: {e}")),
            Res::Hands(v, img) => {
                self.frame = Some(img);
                self.answered = true;
                o.send(0, "count", &[f(v.len() as f32)]);
                for (i, h) in v.iter().enumerate() {
                    if w.hands {
                        let mut a = vec![f(i as f32), Atom::S(h.side.into()), f(h.side_score)];
                        a.extend(h.lm.iter().flat_map(|p| p.map(f)));
                        o.send(0, "hand", &a);
                        if w.world {
                            let mut a = vec![f(i as f32)];
                            a.extend(h.world.iter().flat_map(|p| p.map(f)));
                            o.send(0, "world", &a);
                        }
                    }
                    if let Some((g, s)) = h.gesture.filter(|_| w.gestures) {
                        o.send(0, "gesture", &[f(i as f32), Atom::S(GESTURES[g].into()), f(s)]);
                    }
                }
                self.hands = v.iter().map(|h| h.lm.iter().map(|p| (p[0], p[1])).collect()).collect();
            }
            Res::Pose(v, img) => {
                self.frame = Some(img);
                self.answered = true;
                o.send(1, "count", &[f(v.len() as f32)]);
                for (i, b) in v.iter().enumerate() {
                    let mut a = vec![f(i as f32)];
                    a.extend((0..33).flat_map(|k| [f(b.lm[k][0]), f(b.lm[k][1]), f(b.lm[k][2]), f(b.vis[k])]));
                    o.send(1, "pose", &a);
                    if w.world {
                        let mut a = vec![f(i as f32)];
                        a.extend(b.world.iter().flat_map(|p| p.map(f)));
                        o.send(1, "world", &a);
                    }
                }
                self.pose = v.iter().map(|b| b.lm.iter().map(|p| (p[0], p[1])).collect()).collect();
            }
            Res::Face(v, img) => {
                self.frame = Some(img);
                self.answered = true;
                o.send(2, "count", &[f(v.len() as f32)]);
                for (i, m) in v.iter().enumerate() {
                    if w.face {
                        let mut a = vec![f(i as f32)];
                        a.extend(m.lm.iter().flat_map(|p| p.map(f)));
                        o.send(2, "face", &a);
                    }
                    if w.blend {
                        for (k, b) in m.blend.iter().enumerate() {
                            o.send(2, "blend", &[f(i as f32), Atom::S(BLENDSHAPES[k].into()), f(*b)]);
                        }
                    }
                }
                self.face = v.iter().map(|m| m.lm.iter().map(|p| (p[0], p[1])).collect()).collect();
            }
        }
    }

    // ---------------------------------------------------------------- drawing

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

    fn dot(&mut self, x: f32, y: f32, col: u32) {
        if x >= 0.0 && y >= 0.0 && (x as usize) < self.pw && (y as usize) < self.ph {
            self.px[y as usize * self.pw + x as usize] = col;
        }
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32), col: u32) {
        let n = ((b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil() as usize).clamp(1, 600);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            self.dot(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, col);
        }
    }

    fn render(&mut self) {
        let (w, h) = match self.vp {
            Some((w, h)) => (w.max(120) as usize, h.max(90) as usize),
            None => (BW as usize, BH as usize),
        };
        (self.pw, self.ph) = (w, h);
        self.px.clear();
        self.px.resize(w * h, 0);
        let sc = (h / 160).max(1);
        let row = 5 * sc + 8;
        self.rows = [(0, row), (row, h - row), (h - row, h)];
        let ty = |r: (usize, usize)| r.0 + (r.1 - r.0 - 5 * sc) / 2;

        // the tasks along the top
        self.toggles.clear();
        let mut x = 4;
        for (k, t) in ["hands", "gest", "pose", "face", "blend"].iter().enumerate() {
            let tl = tw(t, sc);
            let on = self.task_on(k);
            if on {
                self.rect(x - 2, 2, x + tl + 2, row - 2, 0xd8d8d8, true);
            }
            self.text(x, ty(self.rows[0]), sc, t, if on { 0 } else { 0x9a9a9a });
            self.toggles.push((x - 2, x + tl + 2));
            x += tl + 4 * sc + 4;
        }

        // the frame, fitted, and what was found
        let (y0, y1) = self.rows[1];
        let (aw, ah) = (w - 4, y1 - y0 - 2);
        if let Some(img) = self.frame.clone() {
            let k = (aw as f32 / img.w as f32).min(ah as f32 / img.h as f32);
            let (dw, dh) = ((img.w as f32 * k) as usize, (img.h as f32 * k) as usize);
            let (ox, oy) = (2 + (aw - dw) / 2, y0 + 1 + (ah - dh) / 2);
            for y in 0..dh {
                let sy = ((y as f32 + 0.5) / k) as usize;
                for x in 0..dw {
                    let sx = ((x as f32 + 0.5) / k) as usize;
                    let p = (sy.min(img.h - 1) * img.w + sx.min(img.w - 1)) * 3;
                    let (r, g, b) = (img.px[p] as u32, img.px[p + 1] as u32, img.px[p + 2] as u32);
                    // dimmed, so the marks read on top
                    self.px[(oy + y) * w + ox + x] = (r * 3 / 5) << 16 | (g * 3 / 5) << 8 | (b * 3 / 5);
                }
            }
            let at = |p: (f32, f32)| (ox as f32 + p.0 * dw as f32, oy as f32 + p.1 * dh as f32);
            for f in self.face.clone() {
                for p in f {
                    let (x, y) = at(p);
                    self.dot(x, y, 0xb0b0b0);
                }
            }
            for b in self.pose.clone() {
                for (i, j) in POSE_LINES {
                    self.line(at(b[i]), at(b[j]), 0xe0e0e0);
                }
            }
            for hd in self.hands.clone() {
                for (i, j) in HAND_LINES {
                    self.line(at(hd[i]), at(hd[j]), 0xffffff);
                }
            }
        } else {
            let t = if self.run.is_some() { "starting" } else { "click cam or send camera / open" };
            self.text(6, (y0 + y1) / 2 - 2 * sc, sc, t, 0x5a5a5a);
        }

        // the camera button and the speeds
        let (b0, _) = self.rows[2];
        let on = self.run.is_some();
        let t = "cam";
        let tl = tw(t, sc);
        if on {
            self.rect(2, b0 + 2, 6 + tl, h - 2, 0xd8d8d8, true);
        }
        self.text(4, ty(self.rows[2]), sc, t, if on { 0 } else { 0x9a9a9a });
        self.cam_btn = (2, 6 + tl);
        let mut s = String::new();
        for (k, n) in ["h", "g", "p", "f", "b"].iter().enumerate() {
            if self.task_on(k) && on && (k != 1 && k != 4 || self.fps[k] > 0.0) {
                s.push_str(&format!(" {n}:{:.0}", self.fps[k]));
            }
        }
        if on && self.size.0 > 0 {
            s.push_str(&format!("  {}x{}", self.size.0, self.size.1));
        }
        self.text(10 + tl, ty(self.rows[2]), sc, &s, 0x9a9a9a);
        self.rect(0, 0, w, h, 0x5a5a5a, false);
        self.serial += 1;
    }
}

impl Piece for MediaPipe {
    const NAME: &'static str = "mediapipe";
    const CATEGORY: &'static str = "multimedia";
    const ABOUT: &'static str = "hands, gestures, pose and face (with blendshapes) from a camera or video: Google MediaPipe's models, run in Rust";

    /// a hand's skeleton
    fn icon() -> Option<Vec<u32>> {
        let n = ICON;
        let mut v = vec![0u32; n * n];
        let pts: [(f32, f32); 21] = [
            (16.0, 29.0), (11.0, 26.0), (7.0, 22.0), (5.0, 18.0), (3.0, 15.0), (12.0, 16.0), (11.0, 10.0), (11.0, 6.0), (11.0, 2.0),
            (16.0, 15.0), (16.0, 9.0), (16.0, 5.0), (16.0, 1.0), (20.0, 16.0), (21.0, 10.0), (21.0, 6.0), (22.0, 3.0), (24.0, 18.0),
            (26.0, 14.0), (27.0, 11.0), (28.0, 8.0),
        ];
        for (i, j) in HAND_LINES {
            let (a, b) = (pts[i], pts[j]);
            for t in 0..=40 {
                let t = t as f32 / 40.0;
                let (x, y) = ((a.0 + (b.0 - a.0) * t) as usize, (a.1 + (b.1 - a.1) * t) as usize);
                if x < n && y < n {
                    v[y * n + x] = 0xb0b0b0;
                }
            }
        }
        for (x, y) in pts {
            v[y as usize * n + x as usize] = 0xffffff;
        }
        Some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut m = MediaPipe {
            want: Want { hands: true, gestures: true, pose: true, face: true, blend: true, world: false, num_hands: 2, num_faces: 1 },
            mirror: false,
            dir: cx.dir.clone(),
            input: None,
            run: None,
            rx: None,
            seen: 0,
            frame: None,
            size: (0, 0),
            hands: vec![],
            pose: vec![],
            face: vec![],
            fps: [0.0; 5],
            vp: None,
            px: vec![],
            pw: 0,
            ph: 0,
            serial: 0,
            toggles: vec![],
            cam_btn: (0, 0),
            rows: [(0, 0); 3],
            pending: None,
            stopped: false,
            answered: false,
        };
        // task names: only those (none: all)
        let names: Vec<&str> = args.iter().filter_map(|a| a.s()).collect();
        if !names.is_empty() {
            for k in 0..5 {
                m.set_task(k, false);
            }
            for n in names {
                match TASKS.iter().position(|t| *t == n || (n == "blend" && *t == "blendshapes") || (n == "gesture" && *t == "gestures")) {
                    Some(k) => m.set_task(k, true),
                    None => return Err(format!("mediapipe: no task {n} (hands gestures pose face blendshapes)")),
                }
            }
        }
        Ok(m)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 4, sig_in: 0, sig_out: 0, tick: 1 }
    }

    fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let on = args.first().and_then(|a| a.f()).map(|v| v != 0.0);
        if let Some(k) = TASKS.iter().position(|t| *t == sel) {
            let v = on.unwrap_or(!self.task_on(k));
            if v != self.task_on(k) {
                self.set_task(k, v);
                self.restart(o);
            }
            return;
        }
        match sel {
            "camera" => {
                let c = match args.first() {
                    Some(Atom::F(v)) => format!("{}", *v as i64),
                    Some(Atom::S(s)) => s.clone(),
                    None => "0".into(),
                };
                self.start(Input::Camera(c), o)
            }
            "open" => match args.first().and_then(|a| a.s()) {
                Some(p) => {
                    let p = PathBuf::from(p);
                    let p = if p.is_absolute() { p } else { self.dir.join(p) };
                    if !p.exists() {
                        return o.error(&format!("mediapipe: {}: no such file", p.display()));
                    }
                    self.start(Input::File(p.to_string_lossy().into_owned()), o)
                }
                None => o.error("mediapipe: open needs a file"),
            },
            "stop" => {
                if self.run.is_some() {
                    self.stop();
                    o.send(3, "running", &[f(0.0)]);
                }
            }
            "mirror" => {
                let v = on.unwrap_or(!self.mirror);
                if v != self.mirror {
                    self.mirror = v;
                    self.restart(o);
                }
            }
            "world" => self.want.world = on.unwrap_or(!self.want.world),
            "num_hands" | "num_faces" => {
                let n = args.first().and_then(|a| a.f()).unwrap_or(1.0).clamp(1.0, 4.0) as usize;
                if sel == "num_hands" {
                    self.want.num_hands = n
                } else {
                    self.want.num_faces = n
                }
                self.restart(o);
            }
            "print" => {
                let on: Vec<&str> = (0..5).filter(|&k| self.task_on(k)).map(|k| TASKS[k]).collect();
                o.post(&format!(
                    "mediapipe: {} | source {} | mirror {} world {} num_hands {} num_faces {}",
                    on.join(" "),
                    match (&self.input, self.run.is_some()) {
                        (Some(Input::Camera(c)), true) => format!("camera {c}"),
                        (Some(Input::File(p)), true) => p.clone(),
                        _ => "none".into(),
                    },
                    self.mirror as u8,
                    self.want.world as u8,
                    self.want.num_hands,
                    self.want.num_faces
                ));
            }
            _ => o.error(&format!(
                "mediapipe: no method for '{sel}' (camera open stop, hands gestures pose face blendshapes 0/1, mirror world num_hands num_faces print)"
            )),
        }
    }

    fn tick(&mut self, o: &mut Out) {
        if let Some(i) = self.pending.take() {
            self.start(i, o);
        }
        if std::mem::take(&mut self.stopped) {
            o.send(3, "running", &[f(0.0)]);
        }
        let Some(rx) = self.rx.take() else { return };
        let mut ended = false;
        loop {
            match rx.try_recv() {
                Ok(r) => self.emit(r, o),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    ended = true;
                    break;
                }
            }
        }
        self.rx = Some(rx);
        if let Some(run) = &self.run {
            let g = run.slot.frame.lock().unwrap_or_else(|e| e.into_inner());
            // until a task answers, show the frames as they come
            if g.0 != self.seen && !self.answered {
                self.seen = g.0;
                self.frame = g.1.clone();
            }
            drop(g);
            if ended || run.slot.stop.load(std::sync::atomic::Ordering::Relaxed) {
                self.stop();
                o.send(3, "running", &[f(0.0)]);
            }
        }
    }

    fn save_state(&mut self) -> Option<Vec<Atom>> {
        let w = &self.want;
        Some([w.hands, w.gestures, w.pose, w.face, w.blend, w.world, self.mirror].iter().map(|b| f(*b as u8 as f32)).chain([f(w.num_hands as f32), f(w.num_faces as f32)]).collect())
    }

    fn restore_state(&mut self, s: &[Atom]) {
        let v: Vec<f32> = s.iter().filter_map(|a| a.f()).collect();
        if v.len() == 9 {
            for k in 0..5 {
                self.set_task(k, v[k] != 0.0);
            }
            self.want.world = v[5] != 0.0;
            self.mirror = v[6] != 0.0;
            self.want.num_hands = (v[7] as usize).clamp(1, 4);
            self.want.num_faces = (v[8] as usize).clamp(1, 4);
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        self.render();
        Some(View { w: self.pw as u32, h: self.ph as u32, px: &self.px, serial: self.serial, bw: BW, bh: BH })
    }

    fn event(&mut self, ev: &Event) {
        let (x, y) = (ev.x, ev.y);
        let inrow = |r: (usize, usize)| y >= r.0 as f32 && y < r.1 as f32;
        match ev.kind {
            EventKind::Down if ev.button == 1 => {
                // events can't send messages: the next tick starts / restarts
                if inrow(self.rows[0]) {
                    if let Some(k) = self.toggles.iter().position(|&(a, b)| x >= a as f32 && x < b as f32) {
                        let v = !self.task_on(k);
                        self.set_task(k, v);
                        if self.run.is_some() {
                            self.pending = self.input.clone();
                        }
                    }
                } else if inrow(self.rows[2]) && x < self.cam_btn.1 as f32 {
                    if self.run.is_some() {
                        self.stop();
                        self.stopped = true;
                    } else {
                        self.pending = Some(self.input.clone().unwrap_or(Input::Camera("0".into())));
                    }
                }
            }
            EventKind::Viewport => self.vp = (ev.x > 0.0 && ev.y > 0.0).then_some((ev.x as u32, ev.y as u32)),
            _ => {}
        }
    }
}
