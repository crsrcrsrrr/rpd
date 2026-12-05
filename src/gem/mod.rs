//! Gem, Pd's OpenGL library, written for rpd (ported from Gem 0.94's C++ in ~/Gem/src).
//!
//! The engine never touches OpenGL.  Each frame, [gemwin]'s clock sends a render message to
//! every [gemhead] in priority order; the objects down each chain record the GL calls Gem
//! would make (matrix ops, glBegin/glVertex, enables, textures, shaders) into
//! `GemWorld::ops`, depth-first, each object's "postrender" running after its children (the
//! engine's `Out::Repeat` / `resume`).  The finished frame is handed to the editor thread,
//! which owns SDL and replays it into a real GL window (render.rs).  Window settings go the
//! same way; window input comes back as `Ev`s that the engine delivers to [gemmouse],
//! [gemkeyboard], [gemkeyname].
//!
//! Images and video are decoded with ffmpeg (media.rs), so [pix_film] opens whatever
//! ffmpeg reads.

pub mod gl;
pub mod glconst;
pub mod media;
pub mod objs;
pub mod render;

use crate::atom::{sym, Atom, Msg};
use crate::engine::ObjId;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub use glconst::lookup as gl_const;

// GL constants used by the recorder and the objects
pub const POINTS: u32 = 0x0000;
pub const LINES: u32 = 0x0001;
pub const LINE_LOOP: u32 = 0x0002;
pub const LINE_STRIP: u32 = 0x0003;
pub const TRIANGLES: u32 = 0x0004;
pub const TRIANGLE_STRIP: u32 = 0x0005;
pub const TRIANGLE_FAN: u32 = 0x0006;
pub const QUADS: u32 = 0x0007;
pub const QUAD_STRIP: u32 = 0x0008;
pub const POLYGON: u32 = 0x0009;
/// Gem's "draw default": each shape picks its own
pub const DEFAULT_GEM: u32 = 0xFFFF;
pub const MODELVIEW: u32 = 0x1700;
pub const PROJECTION: u32 = 0x1701;
pub const TEXTURE: u32 = 0x1702;
pub const TEXTURE_2D: u32 = 0x0DE1;
pub const BLEND: u32 = 0x0BE2;
pub const DEPTH_TEST: u32 = 0x0B71;
pub const ALPHA_TEST: u32 = 0x0BC0;
pub const LIGHTING: u32 = 0x0B50;
pub const POLYGON_SMOOTH: u32 = 0x0B41;
pub const SRC_ALPHA: u32 = 0x0302;
pub const ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
pub const ONE: u32 = 1;
pub const GREATER: u32 = 0x0204;
pub const LINEAR: u32 = 0x2601;
pub const NEAREST: u32 = 0x2600;
pub const LINEAR_MIPMAP_LINEAR: u32 = 0x2703;
pub const REPEAT: u32 = 0x2901;
pub const CLAMP_TO_EDGE: u32 = 0x812F;
pub const MODULATE: u32 = 0x2100;
pub const FRONT_AND_BACK: u32 = 0x0408;
pub const AMBIENT: u32 = 0x1200;
pub const DIFFUSE: u32 = 0x1201;
pub const SPECULAR: u32 = 0x1202;
pub const EMISSION: u32 = 0x1600;
pub const SHININESS: u32 = 0x1601;
pub const VERTEX_SHADER: u32 = 0x8B31;
pub const FRAGMENT_SHADER: u32 = 0x8B30;
pub const GEOMETRY_SHADER: u32 = 0x8DD9;
pub const COLOR_BUFFER_BIT: u32 = 0x4000;
pub const DEPTH_BUFFER_BIT: u32 = 0x0100;

static PIX_ID: AtomicU64 = AtomicU64::new(1);

/// An image: RGBA, top row first (Gem's "upsidedown" images, as its loaders give them).
pub struct Pix {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
    pub upsidedown: bool,
    /// changes with every new image, so the renderer knows when to upload
    pub id: u64,
}

impl Pix {
    pub fn new(w: usize, h: usize, data: Vec<u8>) -> Pix {
        Pix { w, h, data, upsidedown: true, id: PIX_ID.fetch_add(1, Ordering::Relaxed) }
    }
}

/// A linked GLSL program as the patch defined it; the renderer compiles it the first time
/// it sees this `version`.
pub struct ProgramDef {
    pub id: u32,
    pub version: u64,
    pub shaders: Vec<(u32, Arc<String>)>,
}

/// A uniform's type: floats / ints with this many components, or an NxN matrix.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum UniKind {
    Float(u8),
    Int(u8),
    Mat(u8),
}

impl UniKind {
    pub fn comps(self) -> usize {
        match self {
            UniKind::Float(n) | UniKind::Int(n) => n as usize,
            UniKind::Mat(n) => (n * n) as usize,
        }
    }
}

/// One recorded GL call (or a small group the renderer does as one).
#[derive(Clone)]
pub enum Op {
    MatrixMode(u32),
    Push,
    Pop,
    Identity,
    Translate([f32; 3]),
    Rotate([f32; 4]),
    Scale([f32; 3]),
    /// column-major, as glMultMatrixf takes it
    Mult([f32; 16]),
    Frustum([f64; 6]),
    Ortho([f64; 6]),
    LookAt([f64; 9]),
    Color([f32; 4]),
    Normal([f32; 3]),
    TexCoord([f32; 2]),
    Vertex([f32; 3]),
    Begin(u32),
    End,
    Enable(u32),
    Disable(u32),
    BlendFunc(u32, u32),
    DepthMask(bool),
    AlphaFunc(u32, f32),
    LineWidth(f32),
    PointSize(f32),
    ShadeModel(u32),
    Material(u32, u32, [f32; 4]),
    LightModeli(u32, i32),
    ColorMaterial(u32, u32),
    Light(u32, u32, [f32; 4]),
    Viewport([i32; 4]),
    PushViewport,
    PopViewport,
    ClearColor([f32; 4]),
    Clear(u32),
    /// bind texture `slot` on `unit`, enable it, upload `pix` if it's new
    Tex { unit: u32, slot: u32, pix: Option<Arc<Pix>>, min: u32, mag: u32, wrap: u32, env: u32, mipmap: bool },
    TexOff { unit: u32 },
    Program(Option<Arc<ProgramDef>>),
    Uniform { name: Arc<str>, kind: UniKind, vals: Vec<f32> },
    FboBegin { slot: u32, w: i32, h: i32, color: [f32; 4], unit: u32 },
    FboEnd { slot: u32, unit: u32 },
    /// a [GEMgl...] call by name, the args as given
    Call(&'static str, Vec<f64>),
    /// an object's viewer: its thumbnail is this chain's ops from `start` to here (or the
    /// image, for pix objects)
    Mark { id: ObjId, start: usize, own: usize, pix: Option<Arc<Pix>> },
}

/// The per-chain state Gem passes down with each gemlist (GemState).
#[derive(Clone, Default)]
pub struct GState {
    pub pix: Option<Arc<Pix>>,
    pub coords: Option<Vec<[f32; 2]>>,
    pub tex_type: i32,
    pub tex_units: i32,
    pub lighting: bool,
    pub smooth: bool,
    /// ms since the last frame
    pub tick: f32,
}

/// The window as the patch wants it.
#[derive(Clone)]
pub struct WinCfg {
    pub open: bool,
    pub w: i32,
    pub h: i32,
    pub x: i32,
    pub y: i32,
    pub title: String,
    pub border: bool,
    pub fullscreen: bool,
    pub cursor: bool,
    pub fsaa: i32,
    pub topmost: bool,
    /// rpd: drawn in a pane of the patch editor instead of a window of its own
    pub dock: bool,
}

impl Default for WinCfg {
    fn default() -> Self {
        WinCfg { open: false, w: 500, h: 500, x: 0, y: 0, title: "GEM".into(), border: true, fullscreen: false, cursor: true, fsaa: 0, topmost: false, dock: false }
    }
}

pub struct Frame {
    pub ops: Vec<Op>,
    /// the ops before this, the projection and camera, start every thumbnail
    pub prelude: usize,
    pub clear: [f32; 4],
    pub clear_mask: u32,
    pub seq: u64,
}

/// Window input, delivered to the gem listener objects as `__gemev ...` messages.
#[derive(Clone, Debug)]
pub enum Ev {
    Motion(i32, i32),
    Button(i32, i32, i32, i32),
    Wheel(i32, i32),
    /// name, X keycode, down
    Key(String, i32, i32),
    Dimen(i32, i32),
    Close,
}

impl Ev {
    pub fn to_msg(&self) -> Msg {
        let f = |v: i32| Atom::F(v as f32);
        let (k, a) = match self {
            Ev::Motion(x, y) => ("motion", vec![f(*x), f(*y)]),
            Ev::Button(b, s, x, y) => ("button", vec![f(*b), f(*s), f(*x), f(*y)]),
            Ev::Wheel(a, v) => ("wheel", vec![f(*a), f(*v)]),
            Ev::Key(n, c, s) => ("key", vec![Atom::S(sym(n)), f(*c), f(*s)]),
            Ev::Dimen(w, h) => ("dimen", vec![f(*w), f(*h)]),
            Ev::Close => ("close", vec![]),
        };
        let mut v = vec![Atom::S(sym(k))];
        v.extend(a);
        Msg::new(sym("__gemev"), v)
    }
}

pub struct Head {
    pub prio: f32,
    pub seq: u64,
    pub id: ObjId,
}

pub struct GemWorld {
    pub win: WinCfg,
    /// bumped on every window change, for the renderer
    pub win_gen: u64,
    pub rendering: bool,
    /// the [gemwin] whose clock drives the frames
    pub owner: Option<ObjId>,
    pub fps: f32,
    /// measured by the renderer
    pub real_fps: f32,
    pub perspect: [f64; 6],
    pub lookat: [f64; 9],
    pub clear: [f32; 4],
    pub clear_mask: u32,
    pub lighting: bool,
    pub ambient: [f32; 4],
    pub specular: [f32; 4],
    pub shininess: f32,
    pub buffer: i32,
    pub heads: Vec<Head>,
    head_seq: u64,
    pub ops: Vec<Op>,
    pub in_frame: bool,
    pub state: GState,
    /// where the chain being rendered starts in `ops`, and where the frame's prelude ends
    pub chain_start: usize,
    prelude: usize,
    pub frame: Option<Frame>,
    frame_seq: u64,
    pub last_frame_time: f64,
    pub input: Vec<Ev>,
    pub listeners: Vec<ObjId>,
    pub errors: Vec<String>,
    /// the window's real size (as the renderer reports it)
    pub real: (i32, i32),
    next_slot: u32,
    next_shader: u32,
    pub shaders: HashMap<u32, (u32, Arc<String>)>,
    next_prog: u32,
    prog_version: u64,
    /// the render thread's mailbox (while the window is open): frames go straight there
    pub sink: Option<Arc<render::Sink>>,
    /// objects whose viewer is on (the editor's v boxes)
    pub viewers: std::collections::HashSet<ObjId>,
}

impl Default for GemWorld {
    fn default() -> Self {
        GemWorld {
            win: WinCfg::default(),
            win_gen: 0,
            rendering: false,
            owner: None,
            fps: 20.0,
            real_fps: 0.0,
            perspect: [-1.0, 1.0, -1.0, 1.0, 1.0, 20.0],
            lookat: [0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            clear: [0.0; 4],
            clear_mask: COLOR_BUFFER_BIT | DEPTH_BUFFER_BIT,
            lighting: false,
            ambient: [0.1, 0.1, 0.1, 1.0],
            specular: [1.0; 4],
            shininess: 100.0,
            buffer: 2,
            heads: vec![],
            head_seq: 0,
            ops: vec![],
            in_frame: false,
            state: GState::default(),
            chain_start: 0,
            prelude: 0,
            frame: None,
            frame_seq: 0,
            last_frame_time: 0.0,
            input: vec![],
            listeners: vec![],
            errors: vec![],
            real: (500, 500),
            next_slot: 0,
            next_shader: 0,
            shaders: HashMap::new(),
            next_prog: 0,
            prog_version: 0,
            sink: None,
            viewers: Default::default(),
        }
    }
}

impl GemWorld {
    pub fn op(&mut self, o: Op) {
        if self.in_frame {
            self.ops.push(o);
        }
    }
    pub fn begin(&mut self, mode: u32) {
        self.op(Op::Begin(mode));
    }
    pub fn end(&mut self) {
        self.op(Op::End);
    }
    pub fn v(&mut self, x: f32, y: f32, z: f32) {
        self.op(Op::Vertex([x, y, z]));
    }
    pub fn t(&mut self, s: f32, t: f32) {
        self.op(Op::TexCoord([s, t]));
    }
    pub fn n(&mut self, x: f32, y: f32, z: f32) {
        self.op(Op::Normal([x, y, z]));
    }
    pub fn mode(&mut self, m: u32) {
        self.op(Op::MatrixMode(m));
    }

    /// GemShape::SetVertex: the texcoords from the state when a texture set them.
    pub fn set_vertex(&mut self, x: f32, y: f32, z: f32, tx: f32, ty: f32, k: usize) {
        let (s, t) = match &self.state.coords {
            Some(c) if !c.is_empty() => {
                let c = c[k.min(c.len() - 1)];
                (c[0], c[1])
            }
            _ => (tx, ty),
        };
        self.t(s, t);
        self.v(x, y, z);
    }

    pub fn add_head(&mut self, id: ObjId, prio: f32) {
        self.heads.retain(|h| h.id != id);
        self.head_seq += 1;
        self.heads.push(Head { prio, seq: self.head_seq, id });
    }
    pub fn remove(&mut self, id: ObjId) {
        self.heads.retain(|h| h.id != id);
        self.listeners.retain(|&l| l != id);
        self.viewers.remove(&id);
        if self.owner == Some(id) {
            self.owner = None;
        }
    }
    /// The heads in render order: ascending priority, the newest first among equals (as
    /// gemreceive inserts them); `osd` for the negative ones.
    pub fn heads_in_order(&self, osd: bool) -> Vec<ObjId> {
        let mut v: Vec<&Head> = self.heads.iter().filter(|h| (h.prio < 0.0) == osd).collect();
        v.sort_by(|a, b| a.prio.partial_cmp(&b.prio).unwrap_or(std::cmp::Ordering::Equal).then(b.seq.cmp(&a.seq)));
        v.into_iter().map(|h| h.id).collect()
    }

    pub fn new_slot(&mut self) -> u32 {
        self.next_slot += 1;
        self.next_slot
    }
    pub fn new_shader(&mut self, kind: u32, src: String) -> u32 {
        self.next_shader += 1;
        self.shaders.insert(self.next_shader, (kind, Arc::new(src)));
        self.next_shader
    }
    pub fn new_program(&mut self, shaders: &[u32]) -> Option<Arc<ProgramDef>> {
        let list: Vec<(u32, Arc<String>)> = shaders.iter().filter_map(|i| self.shaders.get(i).cloned()).collect();
        if list.is_empty() {
            return None;
        }
        self.next_prog += 1;
        self.prog_version += 1;
        Some(Arc::new(ProgramDef { id: self.next_prog, version: self.prog_version, shaders: list }))
    }

    pub fn win_changed(&mut self) {
        self.win_gen += 1;
    }

    /// GemMan::resetValues + the start of a frame: fresh ops, projection, camera.
    pub fn begin_frame(&mut self, now: f64) {
        self.ops.clear();
        self.in_frame = true;
        let tick = if self.buffer == 1 { 50.0 } else { (now - self.last_frame_time) as f32 };
        self.last_frame_time = now;
        self.state = GState { lighting: self.lighting, tick, ..Default::default() };
        if self.lighting {
            self.op(Op::Enable(LIGHTING));
            self.op(Op::LightModeli(0x0B52, 1));
            self.op(Op::ColorMaterial(FRONT_AND_BACK, DIFFUSE));
            self.op(Op::Enable(0x0B57));
            self.op(Op::Material(FRONT_AND_BACK, AMBIENT, self.ambient));
            self.op(Op::Material(FRONT_AND_BACK, SPECULAR, self.specular));
            self.op(Op::Material(FRONT_AND_BACK, SHININESS, [self.shininess, 0.0, 0.0, 0.0]));
            self.op(Op::Enable(0x0D80));
            self.op(Op::Enable(0x0BA1));
            self.op(Op::ShadeModel(0x1D01));
        } else {
            self.op(Op::Disable(LIGHTING));
            self.op(Op::LightModeli(0x0B52, 0));
            self.op(Op::Disable(0x0B57));
            self.op(Op::Disable(0x0D80));
            self.op(Op::Disable(0x0BA1));
            self.op(Op::ShadeModel(0x1D00));
        }
        let (w, h) = self.real;
        let a = if w == 0 || h == 0 { 1.0 } else { w as f64 / h as f64 };
        let p = self.perspect;
        self.mode(TEXTURE);
        self.op(Op::Identity);
        self.mode(PROJECTION);
        self.op(Op::Identity);
        self.op(Op::Frustum([p[0] * a, p[1] * a, p[2], p[3], p[4], p[5]]));
        self.mode(MODELVIEW);
        self.op(Op::Identity);
        self.op(Op::LookAt(self.lookat));
        self.prelude = self.ops.len();
    }

    /// A viewer marker for `id`, if its viewer is on.
    /// `own`: where this object's own ops begin.
    pub fn mark(&mut self, id: ObjId, pix: bool, own: usize) {
        if self.in_frame && self.viewers.contains(&id) {
            let p = if pix { self.state.pix.clone() } else { None };
            let start = self.chain_start;
            self.ops.push(Op::Mark { id, start, own, pix: p });
        }
    }

    /// Between the main chains and the on-screen-display ones (negative priority).
    pub fn begin_osd(&mut self) {
        self.mode(MODELVIEW);
        self.op(Op::Identity);
        self.op(Op::LookAt([0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]));
    }

    pub fn end_frame(&mut self) {
        self.in_frame = false;
        self.frame_seq += 1;
        let f = Frame { ops: std::mem::take(&mut self.ops), prelude: self.prelude, clear: self.clear, clear_mask: self.clear_mask, seq: self.frame_seq };
        self.state = GState::default();
        match &self.sink {
            Some(s) => s.put(f),
            None => self.frame = Some(f),
        }
    }
}

/// A Gem file argument resolved like Pd's canvas_open: absolute, next to the patch, then the
/// search paths.
pub fn find_file(name: &str, dir: &std::path::Path, paths: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(name);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    let here = dir.join(p);
    if here.exists() {
        return Some(here);
    }
    paths.iter().map(|d| d.join(p)).find(|c| c.exists())
}

/// 4x4 matrix in Gem's layout (mat[row][col], passed flat to glMultMatrixf).
#[derive(Clone, Copy)]
pub struct Mat4(pub [[f32; 4]; 4]);

impl Mat4 {
    pub fn identity() -> Mat4 {
        let mut m = [[0.0; 4]; 4];
        for (i, r) in m.iter_mut().enumerate() {
            r[i] = 1.0;
        }
        Mat4(m)
    }
    fn cs(deg: f32) -> (f32, f32) {
        let r = deg * std::f32::consts::PI / 180.0;
        (r.cos(), r.sin())
    }
    pub fn rotate_x(&mut self, deg: f32) {
        let t = self.0;
        let (c, s) = Self::cs(deg);
        for i in 0..3 {
            self.0[i][1] = c * t[i][1] + s * t[i][2];
            self.0[i][2] = c * t[i][2] - s * t[i][1];
        }
    }
    pub fn rotate_y(&mut self, deg: f32) {
        let t = self.0;
        let (c, s) = Self::cs(deg);
        for i in 0..3 {
            self.0[i][2] = c * t[i][2] + s * t[i][0];
            self.0[i][0] = c * t[i][0] - s * t[i][2];
        }
    }
    pub fn rotate_z(&mut self, deg: f32) {
        let t = self.0;
        let (c, s) = Self::cs(deg);
        for i in 0..3 {
            self.0[i][0] = c * t[i][0] + s * t[i][1];
            self.0[i][1] = c * t[i][1] - s * t[i][0];
        }
    }
    pub fn flat(&self) -> [f32; 16] {
        let mut f = [0.0; 16];
        for i in 0..4 {
            for j in 0..4 {
                f[i * 4 + j] = self.0[i][j];
            }
        }
        f
    }
}
