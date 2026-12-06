//! [shady.*]: shaders as dataflow.  Picture boxes fuse into one GPU shader per [shady.out];
//! point boxes are compute shaders over GPU attribute buffers (P, Color), each box making
//! only the attributes it writes and passing the rest by reference, drawn into a picture by
//! [shady.prender].  Cords between shady boxes carry `shady <id>`; numbers into the other
//! inlets (or `name value`) set the parameters.

pub mod cloud;
pub mod gpu;
pub mod graph;
pub mod ops;

use ops::{Fam, OPS};
use rpd_piece::*;
use std::marker::PhantomData;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// the index of class `name` in OPS (a compile error if there is none)
const fn op(name: &str) -> usize {
    let mut i = 0;
    while i < OPS.len() {
        if same(OPS[i].name, name) {
            return i;
        }
        i += 1;
    }
    panic!("no such shady class")
}

pub trait Def: 'static {
    const OP: usize;
}

/// Any shady box but [shady.out].
pub struct Shady<D: Def> {
    id: u64,
    beat: Instant,
    _d: PhantomData<D>,
}

impl<D: Def> Drop for Shady<D> {
    fn drop(&mut self) {
        graph::remove(self.id);
    }
}

fn floats(args: &[Atom]) -> Vec<f32> {
    args.iter().filter_map(Atom::f).collect()
}

/// Messages every shady box takes: handles, parameters, print.
fn common(id: u64, opi: usize, inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
    let op = &OPS[opi];
    let fs = floats(args);
    if sel == "shady" {
        if inlet < op.handles {
            graph::set_input(id, inlet, fs.first().map(|&f| f as u64));
        } else {
            o.error(&format!("[{}]: inlet {} takes numbers, not a shady cord", op.name, inlet + 1));
        }
        return;
    }
    if sel == "print" {
        let (params, info) = graph::with(id, |n| (n.params.clone(), n.info.clone())).unwrap_or_default();
        let ps: Vec<String> = op.params.iter().zip(&params).map(|((n, _), v)| format!("{} {}", n, v)).collect();
        let all: Vec<String> = [ps.join(", "), info].into_iter().filter(|s| !s.is_empty()).collect();
        o.post(&format!("[{}] {}", op.name, all.join("; ")));
        return;
    }
    // "name value"
    if let Some(k) = op.params.iter().position(|(n, _)| *n == sel) {
        if let Some(&v) = fs.first() {
            graph::with(id, |n| n.params[k] = v);
        }
        return;
    }
    if (sel == "float" || sel == "list") && inlet >= op.handles {
        let k0 = inlet - op.handles;
        graph::with(id, |n| {
            for (k, v) in fs.iter().enumerate() {
                if let Some(p) = n.params.get_mut(k0 + k) {
                    *p = *v;
                }
            }
        });
        return;
    }
    if sel == "bang" {
        return;
    }
    let names: Vec<&str> = op.params.iter().map(|p| p.0).collect();
    o.error(&format!("[{}]: no method for '{}' (takes: {}, print)", op.name, sel, names.join(", ")));
}

impl<D: Def> Piece for Shady<D> {
    const NAME: &'static str = OPS[D::OP].name;
    const CATEGORY: &'static str = "multimedia";
    const ABOUT: &'static str = OPS[D::OP].about;

    fn new(args: &[Atom], _cx: &NewCtx) -> Result<Self, String> {
        let op = &OPS[D::OP];
        let mut params: Vec<f32> = op.params.iter().map(|p| p.1).collect();
        for (p, v) in params.iter_mut().zip(floats(args)) {
            *p = v;
        }
        Ok(Shady { id: graph::add(D::OP, params), beat: Instant::now() - graph::BEAT, _d: PhantomData })
    }

    fn shape(&self) -> Shape {
        Shape { inlets: OPS[D::OP].inlets() as u32, outlets: 1, sig_in: 0, sig_out: 0, tick: 1 }
    }

    fn msg(&mut self, inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        common(self.id, D::OP, inlet, sel, args, o);
    }

    fn tick(&mut self, o: &mut Out) {
        if self.beat.elapsed() >= graph::BEAT {
            self.beat = Instant::now();
            o.send(0, "shady", &[Atom::F(self.id as f32)]);
        }
    }
}

/// [shady.out w h]: renders the picture plugged into it at w x h (1920 x 1080 unless
/// given, up to 8K), shows a preview, and saves full-size PNGs.
pub struct ShadyOut {
    id: u64,
    frame: Arc<Mutex<graph::Frame>>,
    dir: PathBuf,
    px: Vec<u32>,
    w: u32,
    h: u32,
    serial: u64,
    /// the box's width on the canvas
    bw: u32,
    shown_err: String,
}

impl Drop for ShadyOut {
    fn drop(&mut self) {
        graph::remove(self.id);
    }
}

const OUT: usize = op("shady.out");

fn out_size(fs: &[f32]) -> (i64, i64) {
    let w = fs.first().copied().unwrap_or(1920.0).round() as i64;
    let h = fs.get(1).map(|h| h.round() as i64).unwrap_or(w * 9 / 16);
    (w, h)
}

impl Piece for ShadyOut {
    const NAME: &'static str = "shady.out";
    const CATEGORY: &'static str = "multimedia";
    const ABOUT: &'static str = OPS[OUT].about;

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let (w, h) = out_size(&floats(args));
        let m = graph::MAX_SIDE as i64;
        if w < 1 || h < 1 || w > m || h > m {
            return Err(format!("size {} x {}: each side 1 .. {}", w, h, m));
        }
        let id = graph::add(OUT, vec![]);
        let frame = graph::with(id, |n| n.frame.clone()).flatten().ok_or("no frame")?;
        graph::with(id, |n| n.size = (w as u32, h as u32));
        gpu::start();
        Ok(ShadyOut { id, frame, dir: cx.dir.clone(), px: vec![0; 16 * 9], w: 16, h: 9, serial: 0, bw: 320, shown_err: String::new() })
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 1, sig_in: 0, sig_out: 0, tick: 1 }
    }

    fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let fs = floats(args);
        match sel {
            "shady" => graph::set_input(self.id, 0, fs.first().map(|&f| f as u64)),
            "size" => {
                let (w, h) = out_size(&fs);
                let m = graph::MAX_SIDE as i64;
                if w < 1 || h < 1 || w > m || h > m {
                    o.error(&format!("[shady.out]: size {} x {}: each side 1 .. {}", w, h, m));
                } else {
                    graph::with(self.id, |n| n.size = (w as u32, h as u32));
                }
            }
            "view" => {
                self.bw = fs.first().copied().unwrap_or(320.0).clamp(32.0, 1920.0) as u32;
                graph::with(self.id, |n| n.view = self.bw);
            }
            "save" => {
                let name = args.iter().filter_map(Atom::s).collect::<Vec<_>>().join(" ");
                let name = if name.is_empty() { "shady.png".to_string() } else { name };
                let p = PathBuf::from(&name);
                let p = if p.is_absolute() { p } else { self.dir.join(p) };
                self.frame.lock().unwrap_or_else(|e| e.into_inner()).save = Some(p.to_string_lossy().into_owned());
            }
            "print" => {
                let (ms, err) = {
                    let f = self.frame.lock().unwrap_or_else(|e| e.into_inner());
                    (f.ms, f.err.clone())
                };
                let size = graph::with(self.id, |n| n.size).unwrap_or_default();
                o.post(&format!(
                    "[shady.out] {} x {}, preview {} x {}, {:.1} ms a frame{}{}",
                    size.0,
                    size.1,
                    self.w,
                    self.h,
                    ms,
                    if err.is_empty() { "" } else { "; " },
                    err
                ));
            }
            "bang" => {}
            _ => o.error(&format!("[shady.out]: no method for '{}' (takes: size w h, save file.png, view width, print)", sel)),
        }
    }

    fn tick(&mut self, o: &mut Out) {
        let (err, saved) = {
            let mut f = self.frame.lock().unwrap_or_else(|e| e.into_inner());
            (f.err.clone(), f.saved.take())
        };
        if err != self.shown_err {
            if !err.is_empty() {
                o.error(&format!("[shady.out]: {}", err));
            }
            self.shown_err = err;
        }
        match saved {
            Some(Ok(p)) => o.send(0, "saved", &[Atom::S(p)]),
            Some(Err(e)) => o.error(&format!("[shady.out]: can't save {}", e)),
            None => {}
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        {
            let f = self.frame.lock().unwrap_or_else(|e| e.into_inner());
            if f.serial != self.serial && !f.px.is_empty() && f.px.len() == (f.w * f.h) as usize {
                self.serial = f.serial;
                self.w = f.w;
                self.h = f.h;
                self.px.clear();
                self.px.extend_from_slice(&f.px);
            }
        }
        Some(View { w: self.w, h: self.h, px: &self.px, serial: self.serial, bw: 0, bh: 0 })
    }

    fn save_state(&mut self) -> Option<Vec<Atom>> {
        Some(vec![Atom::F(self.bw as f32)])
    }

    fn restore_state(&mut self, s: &[Atom]) {
        if let Some(b) = s.first().and_then(Atom::f) {
            self.bw = (b as u32).clamp(32, 1920);
            graph::with(self.id, |n| n.view = self.bw);
        }
    }
}

const CLOUD: usize = op("shady.pcloud");

/// [shady.pcloud file]: a point cloud from a file, loaded in the background.
pub struct ShadyCloud {
    id: u64,
    beat: Instant,
    dir: PathBuf,
    /// what the last load came to, to post
    done: Arc<Mutex<Option<Result<String, String>>>>,
}

impl Drop for ShadyCloud {
    fn drop(&mut self) {
        graph::remove(self.id);
    }
}

impl ShadyCloud {
    fn open(&self, name: &str) {
        let p = PathBuf::from(name);
        let p = if p.is_absolute() { p } else { self.dir.join(p) };
        let (id, done) = (self.id, self.done.clone());
        std::thread::spawn(move || {
            static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let r = cloud::load(&p).map(|mut c| {
                let all = c.p.len();
                c.thin(graph::MAX_POINTS as usize);
                c.fit();
                let n = c.p.len();
                let colour = if c.c.is_some() { "with colours" } else { "no colours" };
                graph::with(id, |nd| nd.cloud = Some(Arc::new((SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed), c))));
                if n < all {
                    format!("{} points of {} ({}), from {}", n, all, colour, p.display())
                } else {
                    format!("{} points ({}), from {}", n, colour, p.display())
                }
            });
            *done.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.map_err(|e| format!("{}: {}", p.display(), e)));
        });
    }
}

impl Piece for ShadyCloud {
    const NAME: &'static str = "shady.pcloud";
    const CATEGORY: &'static str = "multimedia";
    const ABOUT: &'static str = OPS[CLOUD].about;

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let c = ShadyCloud { id: graph::add(CLOUD, vec![]), beat: Instant::now() - graph::BEAT, dir: cx.dir.clone(), done: Default::default() };
        let name = args.iter().filter_map(Atom::s).collect::<Vec<_>>().join(" ");
        if !name.is_empty() {
            c.open(&name);
        }
        Ok(c)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 1, sig_in: 0, sig_out: 0, tick: 1 }
    }

    fn msg(&mut self, inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        match sel {
            "open" => {
                let name = args.iter().filter_map(Atom::s).collect::<Vec<_>>().join(" ");
                if name.is_empty() {
                    o.error("[shady.pcloud]: open <file> (PLY, OBJ, XYZ, PTS, CSV)");
                } else {
                    self.open(&name);
                }
            }
            "clear" => {
                graph::with(self.id, |n| n.cloud = None);
            }
            "print" | "shady" => common(self.id, CLOUD, inlet, sel, args, o),
            "bang" => {}
            _ => o.error(&format!("[shady.pcloud]: no method for '{}' (takes: open file, clear, print)", sel)),
        }
    }

    fn tick(&mut self, o: &mut Out) {
        if let Some(r) = self.done.lock().unwrap_or_else(|e| e.into_inner()).take() {
            match r {
                Ok(s) => o.post(&format!("[shady.pcloud]: {}", s)),
                Err(e) => o.error(&format!("[shady.pcloud]: can't load {}", e)),
            }
        }
        if self.beat.elapsed() >= graph::BEAT {
            self.beat = Instant::now();
            o.send(0, "shady", &[Atom::F(self.id as f32)]);
        }
    }
}

macro_rules! defs {
    ($($t:ident = $n:literal),* $(,)?) => {
        $(
            pub struct $t;
            impl Def for $t {
                const OP: usize = op($n);
            }
        )*
    };
}

defs!(
    Solid = "shady.solid",
    Osc = "shady.osc",
    Noise = "shady.noise",
    ShapeOp = "shady.shape",
    Gradient = "shady.gradient",
    Rotate = "shady.rotate",
    Scale = "shady.scale",
    Kaleid = "shady.kaleid",
    Color = "shady.color",
    Invert = "shady.invert",
    Mix = "shady.mix",
    Add = "shady.add",
    Mult = "shady.mult",
    Prender = "shady.prender",
    Pgrid = "shady.pgrid",
    Pnoise = "shady.pnoise",
    Pcolor = "shady.pcolor",
    Pcircle = "shady.pcircle",
    Particle = "shady.particle",
    Ptransform = "shady.ptransform",
);

// every class in OPS has a box type above: keep the two in step
const _: () = assert!(OPS.len() == 22);
const _: () = assert!(matches!(OPS[OUT].fam, Fam::Out));

export!(
    ShadyOut,
    Shady<Solid>,
    Shady<Osc>,
    Shady<Noise>,
    Shady<ShapeOp>,
    Shady<Gradient>,
    Shady<Rotate>,
    Shady<Scale>,
    Shady<Kaleid>,
    Shady<Color>,
    Shady<Invert>,
    Shady<Mix>,
    Shady<Add>,
    Shady<Mult>,
    Shady<Prender>,
    Shady<Pgrid>,
    Shady<Pnoise>,
    Shady<Pcolor>,
    Shady<Pcircle>,
    Shady<Particle>,
    Shady<Ptransform>,
    ShadyCloud,
);
