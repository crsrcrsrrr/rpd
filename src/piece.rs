//! Pieces: rpd's externals.  A box naming a class rpd doesn't have looks for
//! `<name>.rpdp` (a shared library, interface in pieces/sdk) beside the patch, in its
//! paths (also `<name>/<name>.rpdp`), in `<config>/rpd/pieces` and in `pieces/` beside the
//! rpd executable -- before abstractions, as Pd tries externals first.  Libraries are
//! loaded once and stay loaded; every class a library lists becomes available.

use crate::atom::{sym, Atom, Msg};
use crate::engine::{Cx, DspCx, NewCx, Obj, World};
use rpd_piece::{RAtom, RBar, RClass, REvent, RHost, RLibrary, RNew, RShape, RUi, RView, ABI, ENTRY};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const EXT: &str = "rpdp";

#[derive(Clone, Copy)]
struct Class(&'static RClass);
unsafe impl Send for Class {}

/// A class as the manager shows it.
#[derive(Clone)]
pub struct Meta {
    pub name: String,
    pub category: String,
    pub about: String,
    /// rpd_piece::ICON squared pixels, if the class has a thumbnail
    pub icon: Option<std::sync::Arc<Vec<u32>>>,
}

#[derive(Default)]
struct Reg {
    classes: HashMap<String, Class>,
    /// every library file tried: its classes, or why it didn't load
    files: HashMap<PathBuf, Result<Vec<Meta>, String>>,
}

static REG: Mutex<Option<Reg>> = Mutex::new(None);

fn reg<R>(f: impl FnOnce(&mut Reg) -> R) -> R {
    let mut g = REG.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Reg::default))
}

pub fn known(name: &str) -> bool {
    reg(|r| r.classes.contains_key(name))
}

/// Classes on offer from pieces (for the editor's object list): every piece class in the
/// search folders, and the abstractions in installed packs.
pub fn available(w: &World, dir: Option<&Path>) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for e in list(w, dir) {
        if e.error.is_some() {
            continue;
        }
        if e.category == "abstraction" && e.path.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&e.path) {
                v.extend(rd.flatten().map(|f| f.path()).filter(|p| is_abstraction(p)).filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())));
            }
        } else {
            v.push(e.name);
        }
    }
    v.sort();
    v.dedup();
    v
}

fn dirs(dir: &Path, paths: &[PathBuf], w: &World) -> Vec<PathBuf> {
    let mut d = vec![dir.to_path_buf()];
    d.extend(paths.iter().cloned());
    d.extend(w.paths.iter().cloned());
    if let Some(c) = crate::paths::config() {
        d.push(c.join("rpd").join("pieces"));
    }
    d
}

/// Folders that may hold a piece's help patch (NAME-help.pd beside NAME.rpdp): the pieces
/// folder, its abstraction packs, and the catalog.
pub fn help_dirs() -> Vec<PathBuf> {
    let mut d: Vec<PathBuf> = install_dir().into_iter().collect();
    d.extend(abstraction_dirs());
    d.extend(catalog_dirs());
    d
}

/// The files that go with piece file `p`: NAME-* beside NAME.rpdp (its help patch
/// NAME-help.pd, pages or samples the help uses).
fn companions(p: &Path) -> Vec<PathBuf> {
    let (Some(stem), Some(dir)) = (p.file_stem(), p.parent()) else { return vec![] };
    let pre = format!("{}-", stem.to_string_lossy());
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|q| q.is_file() && q.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&pre))).collect();
    v.sort();
    v
}

/// The catalog: pieces on offer but not installed -- `pieces/` beside the rpd program (what
/// a release ships) and `<config>/rpd/catalog` (where pieces/install.sh puts builds).  The
/// manager's + copies one into the pieces folder.
pub fn catalog_dirs() -> Vec<PathBuf> {
    let mut d = vec![];
    if let Some(x) = crate::paths::exe_dir() {
        d.push(x.join("pieces"));
    }
    if let Some(c) = crate::paths::config() {
        d.push(c.join("rpd").join("catalog"));
    }
    d
}

/// Find and load the library for `name` if it isn't known yet.  True if `name` is now a
/// piece class.  Load errors are printed once per file.
pub fn find(w: &World, dir: &Path, paths: &[PathBuf], name: &str) -> bool {
    if known(name) {
        return true;
    }
    if name.is_empty() || name.contains(['/', '\\']) {
        return false;
    }
    let file = format!("{}.{}", name, EXT);
    for d in dirs(dir, paths, w) {
        for p in [d.join(&file), d.join(name).join(&file)] {
            if !p.is_file() || reg(|r| r.files.contains_key(&p)) {
                continue;
            }
            if let Err(e) = probe(&p, true) {
                w.error(&format!("{}: {}", p.display(), e));
            }
            if known(name) {
                return true;
            }
        }
    }
    false
}

/// Load a library file once (later calls give the first answer): its classes, which become
/// usable if `register` (catalog files are only read for the manager).
/// The classes a piece file makes, without registering them.
pub fn probe_meta(p: &Path) -> Result<Vec<Meta>, String> {
    probe(p, false)
}

fn probe(p: &Path, register: bool) -> Result<Vec<Meta>, String> {
    if let Some(r) = reg(|r| r.files.get(p).cloned()) {
        return r;
    }
    let r = load(p, register).and_then(|m| if m.is_empty() { Err("no classes".to_string()) } else { Ok(m) });
    reg(|g| g.files.insert(p.to_path_buf(), r.clone()));
    r
}

fn load(p: &Path, register: bool) -> Result<Vec<Meta>, String> {
    // a library for another platform: say so, rather than the loader's own words
    if let Ok(h) = crate::platform::head(p) {
        if crate::platform::of_library(&h).is_some() {
            crate::platform::check_library(&h)?;
        }
    }
    let entry = unsafe { dl::open(p)? };
    crate::frametap::found(p);
    crate::doctap::found(p);
    crate::piecearrays::found(p);
    let lib: *const RLibrary = unsafe { entry() };
    if lib.is_null() {
        return Err("no library record".into());
    }
    let lib = unsafe { &*lib };
    if lib.abi != ABI {
        return Err(format!("piece interface {} (this rpd: {})", lib.abi, ABI));
    }
    let classes: &'static [RClass] = if lib.n == 0 { &[] } else { unsafe { std::slice::from_raw_parts(lib.classes, lib.n as usize) } };
    let text = |p: *const c_char| if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
    let mut metas = vec![];
    reg(|r| {
        for c in classes {
            let name = text(c.name);
            let n = rpd_piece::ICON * rpd_piece::ICON;
            let icon = (!c.icon.is_null()).then(|| std::sync::Arc::new(unsafe { std::slice::from_raw_parts(c.icon, n) }.to_vec()));
            metas.push(Meta { name: name.clone(), category: text(c.category), about: text(c.about), icon });
            if register {
                r.classes.entry(name).or_insert(Class(c));
            }
        }
    });
    Ok(metas)
}

type EntryFn = unsafe extern "C" fn() -> *const RLibrary;

#[cfg(unix)]
mod dl {
    use super::*;
    pub unsafe fn open(p: &Path) -> Result<EntryFn, String> {
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let h = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if h.is_null() {
            let e = libc::dlerror();
            return Err(if e.is_null() { "can't open".into() } else { CStr::from_ptr(e).to_string_lossy().into_owned() });
        }
        let s = CString::new(ENTRY).unwrap();
        let f = libc::dlsym(h, s.as_ptr());
        if f.is_null() {
            return Err(format!("not a piece (no {})", ENTRY));
        }
        Ok(std::mem::transmute::<*mut c_void, EntryFn>(f))
    }
}

#[cfg(windows)]
mod dl {
    use super::*;
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(h: *mut c_void, name: *const c_char) -> *mut c_void;
        fn GetLastError() -> u32;
    }
    pub unsafe fn open(p: &Path) -> Result<EntryFn, String> {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let h = LoadLibraryW(w.as_ptr());
        if h.is_null() {
            return Err(format!("can't open (error {})", GetLastError()));
        }
        let s = CString::new(ENTRY).unwrap();
        let f = GetProcAddress(h, s.as_ptr());
        if f.is_null() {
            return Err(format!("not a piece (no {})", ENTRY));
        }
        Ok(std::mem::transmute::<*mut c_void, EntryFn>(f))
    }
}

// ---------------------------------------------------------------- the box

/// What a piece sent during one call; handed on to rpd afterwards.
/// where a piece's answer to `_save` comes out (not a real outlet)
const STATE_OUT: usize = rpd_piece::STATE_OUTLET as usize;

#[derive(Default)]
struct Sink {
    out: Vec<(usize, Msg)>,
    post: Vec<(u32, String)>,
}

unsafe extern "C" fn host_out(ctx: *mut c_void, outlet: u32, sel: *const c_char, argc: u32, argv: *const RAtom) {
    let s = &mut *(ctx as *mut Sink);
    let sel = if sel.is_null() { "bang".into() } else { CStr::from_ptr(sel).to_string_lossy().into_owned() };
    let args = rpd_piece::atoms(argc, argv)
        .into_iter()
        .map(|a| match a {
            rpd_piece::Atom::F(f) => Atom::F(f),
            rpd_piece::Atom::S(t) => Atom::S(sym(&t)),
        })
        .collect();
    s.out.push((outlet as usize, Msg::new(sym(&sel), args)));
}

unsafe extern "C" fn host_post(ctx: *mut c_void, kind: u32, text: *const c_char) {
    let s = &mut *(ctx as *mut Sink);
    if !text.is_null() {
        s.post.push((kind, CStr::from_ptr(text).to_string_lossy().into_owned()));
    }
}

/// Atoms for C: the strings live in the returned Vec<CString>.
fn c_atoms(args: &[Atom]) -> (Vec<RAtom>, Vec<CString>) {
    let keep: Vec<CString> = args.iter().filter_map(|a| a.s().map(|s| CString::new(s.replace('\0', "")).unwrap())).collect();
    let mut k = keep.iter();
    let raw = args
        .iter()
        .map(|a| match a {
            Atom::F(f) => RAtom { kind: 0, f: *f, s: std::ptr::null() },
            // pieces don't see data-structure pointers (no ABI for them): they get 0
            Atom::P(_) => RAtom { kind: 0, f: 0.0, s: std::ptr::null() },
            Atom::S(_) => RAtom { kind: 1, f: 0.0, s: k.next().unwrap().as_ptr() },
        })
        .collect();
    (raw, keep)
}

pub struct PieceObj {
    class: &'static RClass,
    inst: *mut c_void,
    shape: RShape,
    /// made with `-nogui`: no picture, bar or editor requests, so the editor shows a plain
    /// object box; the piece works by messages alone
    nogui: bool,
}

/// The creation flag that turns a piece's view off (any position among the arguments; the
/// piece never sees it).
pub const NOGUI: &str = "-nogui";

/// Make a box of piece class `name` (None if no such class is loaded).
pub fn create(name: &str, args: &[Atom], cx: &mut NewCx) -> Option<Result<Box<dyn Obj>, String>> {
    let class = reg(|r| r.classes.get(name).copied())?.0;
    let dir = CString::new(cx.dir.to_string_lossy().replace('\0', "")).unwrap();
    let info = RNew { dir: dir.as_ptr(), sr: cx.w.sr, live: crate::engine::bg_load() as u32 };
    let nogui = args.iter().any(|a| matches!(a, Atom::S(s) if &**s == NOGUI));
    let args: Vec<Atom> = args.iter().filter(|a| !matches!(a, Atom::S(s) if &**s == NOGUI)).cloned().collect();
    let (raw, _keep) = c_atoms(&args);
    let mut err = [0 as c_char; 512];
    let inst = unsafe { (class.new)(&info, raw.len() as u32, raw.as_ptr(), err.as_mut_ptr(), err.len() as u32) };
    if inst.is_null() {
        let e = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned();
        return Some(Err(if e.is_empty() { "couldn't create".into() } else { e }));
    }
    let mut shape = RShape::default();
    unsafe { (class.shape)(inst, &mut shape) };
    Some(Ok(Box::new(PieceObj { class, inst, shape, nogui })))
}

impl PieceObj {
    /// The piece's shape now.
    fn live_shape(&self) -> RShape {
        let mut sh = RShape::default();
        unsafe { (self.class.shape)(self.inst, &mut sh) };
        sh
    }

    fn call(&self, f: impl FnOnce(*const RHost)) -> Sink {
        let mut sink = Sink::default();
        let host = RHost { ctx: &mut sink as *mut Sink as *mut c_void, out: host_out, post: host_post };
        f(&host);
        sink
    }

    /// The state the piece keeps in the patch (an `#A _state ...` record after its box), if
    /// it has any: asked with `_save` (rpd_piece::SAVE).  A piece built before saving existed
    /// doesn't know the message: its complaint isn't shown, and it keeps nothing.
    pub fn save_state(&self) -> Option<Vec<Atom>> {
        let sel = CString::new(rpd_piece::SAVE).unwrap();
        let s = self.call(|h| unsafe { (self.class.msg)(self.inst, 0, sel.as_ptr(), 0, std::ptr::null(), h) });
        s.out.into_iter().find(|(o, m)| *o == STATE_OUT && &*m.sel == rpd_piece::STATE).map(|(_, m)| m.args)
    }

    /// The picture to draw as the box: (width, height, pixels, serial).
    pub fn view(&self) -> Option<(usize, usize, &[u32], u64)> {
        self.view_full().map(|v| (v.0, v.1, v.2, v.3))
    }

    /// The box's size for the picture, in patch pixels.
    pub fn box_size(&self) -> Option<(usize, usize)> {
        self.view_full().map(|v| v.4)
    }

    fn view_full(&self) -> Option<(usize, usize, &[u32], u64, (usize, usize))> {
        if self.nogui {
            return None;
        }
        let mut v = RView { w: 0, h: 0, px: std::ptr::null(), serial: 0, bw: 0, bh: 0 };
        if unsafe { (self.class.view)(self.inst, &mut v) } == 0 || v.px.is_null() || v.w == 0 || v.h == 0 {
            return None;
        }
        let px = unsafe { std::slice::from_raw_parts(v.px, (v.w * v.h) as usize) };
        let bs = if v.bw > 0 && v.bh > 0 { (v.bw as usize, v.bh as usize) } else { (v.w as usize, v.h as usize) };
        Some((v.w as usize, v.h as usize, px, v.serial, bs))
    }

    /// Pass a mouse / key event (see rpd_piece::EventKind) to the piece.
    pub fn event(&self, kind: u32, x: f32, y: f32, button: u32, mods: u32, dx: f32, dy: f32, text: &str) {
        let t = CString::new(text.replace('\0', "")).unwrap();
        let ev = REvent { kind, x, y, button, mods, dx, dy, text: t.as_ptr() };
        unsafe { (self.class.event)(self.inst, &ev) };
    }
}

/// A piece's request to the editor (see rpd_piece::RUi).
pub enum UiReq {
    Menu(f32, f32, Vec<String>),
    SetClipboard(String),
    WantClipboard,
}

impl PieceObj {
    /// The navigation bar, if the piece has one: (address, flags: 1 back, 2 forward, 4 loading).
    pub fn bar(&self) -> Option<(String, u32)> {
        if self.nogui {
            return None;
        }
        let mut b = RBar { text: std::ptr::null(), flags: 0 };
        if unsafe { (self.class.bar)(self.inst, &mut b) } == 0 {
            return None;
        }
        let t = if b.text.is_null() { String::new() } else { unsafe { CStr::from_ptr(b.text) }.to_string_lossy().into_owned() };
        Some((t, b.flags))
    }

    pub fn ui(&self) -> Option<UiReq> {
        if self.nogui {
            return None;
        }
        let mut u = RUi { kind: 0, x: 0.0, y: 0.0, text: std::ptr::null() };
        if unsafe { (self.class.ui)(self.inst, &mut u) } == 0 {
            return None;
        }
        let t = if u.text.is_null() { String::new() } else { unsafe { CStr::from_ptr(u.text) }.to_string_lossy().into_owned() };
        match u.kind {
            1 => Some(UiReq::Menu(u.x, u.y, t.lines().map(String::from).collect())),
            2 => Some(UiReq::SetClipboard(t)),
            3 => Some(UiReq::WantClipboard),
            _ => None,
        }
    }
}

impl Obj for PieceObj {
    // asked each time: a piece may change its control inlets/outlets as it goes (the
    // editor follows, Engine::fit_ports); signal counts stay as they were at creation
    fn ninlets(&self) -> usize {
        self.live_shape().inlets.max(self.shape.sig_in) as usize
    }
    fn noutlets(&self) -> usize {
        self.live_shape().outlets.max(self.shape.sig_out) as usize
    }
    fn sig_inlets(&self) -> usize {
        self.shape.sig_in as usize
    }
    fn sig_outlets(&self) -> usize {
        self.shape.sig_out as usize
    }
    fn wants_tick(&self) -> bool {
        self.shape.tick != 0
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let (raw, _keep) = c_atoms(&m.args);
        let sel = CString::new(m.sel.replace('\0', "")).unwrap();
        let s = crate::piecearrays::with(cx.w, || {
            self.call(|h| unsafe { (self.class.msg)(self.inst, inlet as u32, sel.as_ptr(), raw.len() as u32, raw.as_ptr(), h) })
        });
        flush(s, cx);
    }
    fn tick(&mut self, cx: &mut Cx) {
        let s = crate::piecearrays::with(cx.w, || self.call(|h| unsafe { (self.class.tick)(self.inst, h) }));
        flush(s, cx);
    }
    fn dsp_start(&mut self, w: &mut World) {
        let (sr, n) = (w.sr, w.n as u32);
        crate::piecearrays::with(w, || unsafe { (self.class.dsp)(self.inst, sr, n) });
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n as u32;
        let s = crate::piecearrays::with(cx.w, || {
            self.call(|h| unsafe { (self.class.perform)(self.inst, ins.as_ptr(), outs.as_mut_ptr(), n, h) })
        });
        for (o, m) in s.out {
            if o != STATE_OUT {
                cx.out(o, m);
            }
        }
        for (k, t) in s.post {
            if k == 0 {
                cx.w.post(&t)
            } else {
                cx.w.error(&t)
            }
        }
    }
    fn wants_dsp(&self) -> bool {
        false
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

fn flush(s: Sink, cx: &mut Cx) {
    for (k, t) in s.post {
        if k == 0 {
            cx.post(&t)
        } else {
            cx.error(&t)
        }
    }
    for (o, m) in s.out {
        if o != STATE_OUT {
            cx.out(o, m);
        }
    }
}

impl Drop for PieceObj {
    fn drop(&mut self) {
        unsafe { (self.class.free)(self.inst) };
    }
}

// ---------------------------------------------------------------- the pieces manager

/// Where pieces are installed: `<config>/rpd/pieces`.
pub fn install_dir() -> Option<PathBuf> {
    crate::paths::config().map(|c| c.join("rpd").join("pieces"))
}

/// A row of the pieces manager: a class of a library file, or an abstraction pack (a
/// folder of .pd files in the pieces folder).
pub struct Entry {
    pub name: String,
    pub category: String,
    pub about: String,
    pub icon: Option<std::sync::Arc<Vec<u32>>>,
    /// the file or pack folder
    pub path: PathBuf,
    /// installed (usable); false: in the catalog only (+ installs it)
    pub installed: bool,
    /// the file couldn't be loaded: why
    pub error: Option<String>,
}

/// Category shown for `c`: one of rpd_piece::CATEGORIES.
fn category(c: &str) -> String {
    let c = c.to_lowercase();
    if rpd_piece::CATEGORIES.contains(&c.as_str()) { c } else { "etc".into() }
}

fn rpdp_files(d: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(d) else { return vec![] };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| if e.path().is_dir() { e.path().join(format!("{}.{}", e.file_name().to_string_lossy(), EXT)) } else { e.path() })
        .filter(|f| f.is_file() && f.extension().is_some_and(|x| x == EXT))
        .collect();
    v.sort();
    v
}

/// Everything the manager lists: pieces in the search folders (`dir`: the shown patch's
/// folder; each file is loaded to read its classes), the installed abstraction packs, then
/// catalog pieces not installed.
pub fn list(w: &World, dir: Option<&Path>) -> Vec<Entry> {
    let d = dir.map(Path::to_path_buf).unwrap_or_default();
    let mut v: Vec<Entry> = vec![];
    let add = |v: &mut Vec<Entry>, f: PathBuf, installed: bool| {
        if v.iter().any(|x| x.path == f) {
            return;
        }
        let stem = f.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // a catalog piece already installed isn't offered again (unless the installed one
        // can't load, e.g. built for an older rpd: + then replaces it)
        if !installed && v.iter().any(|x| x.installed && x.name == stem && x.error.is_none()) {
            return;
        }
        match probe(&f, installed) {
            Ok(ms) => v.extend(ms.into_iter().map(|m| Entry { name: m.name, category: category(&m.category), about: m.about, icon: m.icon, path: f.clone(), installed, error: None })),
            Err(e) => v.push(Entry { name: stem, category: "etc".into(), about: String::new(), icon: None, path: f.clone(), installed, error: Some(e) }),
        }
    };
    for d in dirs(&d, &[], w) {
        for f in rpdp_files(&d) {
            add(&mut v, f, true);
        }
    }
    for p in abstraction_dirs() {
        let n = std::fs::read_dir(&p).map(|rd| rd.flatten().filter(|e| is_abstraction(&e.path())).count()).unwrap_or(0);
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        v.push(Entry { name, category: "abstraction".into(), about: format!("{} abstraction{}", n, if n == 1 { "" } else { "s" }), icon: None, path: p, installed: true, error: None });
    }
    for d in catalog_dirs() {
        for f in rpdp_files(&d) {
            add(&mut v, f, false);
        }
    }
    v
}

fn is_abstraction(p: &Path) -> bool {
    p.extension().is_some_and(|x| x == "pd") && !p.file_stem().is_some_and(|s| s.to_string_lossy().ends_with("-help"))
}

/// The abstraction packs installed in the pieces folder (its subfolders holding .pd files),
/// searched for abstractions after a patch's own paths.
pub fn abstraction_dirs() -> Vec<PathBuf> {
    let Some(d) = install_dir() else { return vec![] };
    let Ok(rd) = std::fs::read_dir(&d) else { return vec![] };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && std::fs::read_dir(p).is_ok_and(|mut r| r.any(|e| e.is_ok_and(|e| is_abstraction(&e.path())))))
        .collect();
    v.sort();
    v
}

/// An install running on its own thread (the manager shows its progress and report).
pub struct Job {
    /// 0..1, and what it's doing
    pub progress: std::sync::Arc<Mutex<(f32, String)>>,
    /// lines for the report: results and errors (errors start with "error: ")
    pub report: std::sync::Arc<Mutex<Vec<String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Job {
    pub fn done(&self) -> bool {
        self.thread.as_ref().map_or(true, |t| t.is_finished())
    }
}

/// Install files (.rpdp / .zip from a drop, or catalog pieces for +) in the background.
pub fn start_install(files: Vec<PathBuf>) -> Job {
    let progress = std::sync::Arc::new(Mutex::new((0.0, String::new())));
    let report = std::sync::Arc::new(Mutex::new(vec![]));
    let (p, r) = (progress.clone(), report.clone());
    let thread = std::thread::spawn(move || {
        let n = files.len().max(1) as f32;
        for (k, f) in files.iter().enumerate() {
            let name = f.file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
            let base = k as f32 / n;
            let step = |frac: f32, what: &str| *p.lock().unwrap() = (base + frac / n, format!("{} {}", what, name));
            // an online piece: download it first
            let local;
            let f = if crate::piece_server::is_url(f) {
                step(0.0, "downloading");
                match crate::piece_server::fetch_piece(&f.to_string_lossy()) {
                    Ok(p) => {
                        local = p;
                        &local
                    }
                    Err(e) => {
                        r.lock().unwrap().push(format!("error: {}", e));
                        continue;
                    }
                }
            } else {
                f
            };
            step(0.0, "reading");
            let res = install_with(f, &step);
            let mut rep = r.lock().unwrap();
            match res {
                Ok(lines) => rep.extend(lines),
                Err(e) => rep.push(format!("error: {}", e)),
            }
        }
        *p.lock().unwrap() = (1.0, "done".into());
    });
    Job { progress, report, thread: Some(thread) }
}

/// Which platform a library is built for, from its first bytes.
/// The platforms a library is for, in words ("macos-x86_64 + macos-aarch64").
fn platform_of(b: &[u8]) -> String {
    crate::platform::of_library(b).map(|v| v.join(" + ")).unwrap_or_else(|| "unknown".into())
}

fn runs_here(b: &[u8]) -> bool {
    crate::platform::check_library(b).is_ok()
}

/// Write `data` as `dest`, never in place: a library rpd has loaded keeps running from the
/// old file (renamed aside; removed when possible).
fn put(dest: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = dest.with_extension("rpdp-new");
    std::fs::write(&tmp, data).map_err(|e| format!("{}: {}", tmp.display(), e))?;
    if dest.exists() {
        let old = dest.with_extension(format!("rpdp-old{}", std::process::id()));
        let _ = std::fs::remove_file(&old);
        std::fs::rename(dest, &old).map_err(|e| format!("{}: {}", dest.display(), e))?;
        let _ = std::fs::remove_file(&old);
    }
    std::fs::rename(&tmp, dest).map_err(|e| format!("{}: {}", dest.display(), e))
}

/// Install a `.rpdp`, or every `.rpdp` (for this platform) and `.pd` file in a `.zip`, into
/// the pieces folder.  Returns what was installed, as lines for the user.
#[allow(dead_code)]
pub fn install(src: &Path) -> Result<Vec<String>, String> {
    install_with(src, &|_, _| {})
}

/// `install`, telling `step` how far it is (0..1) and what it's doing.
fn install_with(src: &Path, step: &dyn Fn(f32, &str)) -> Result<Vec<String>, String> {
    let dest = install_dir().ok_or("no config folder")?;
    std::fs::create_dir_all(&dest).map_err(|e| format!("{}: {}", dest.display(), e))?;
    let ext = src.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
    let data = std::fs::read(src).map_err(|e| format!("{}: {}", src.display(), e))?;
    let mut done = vec![];
    match ext.as_str() {
        "rpdp" => {
            if let Err(e) = crate::platform::check_library(&data) {
                return Err(format!("{}: {}", src.display(), e));
            }
            let name = src.file_name().unwrap();
            step(0.5, "installing");
            put(&dest.join(name), &data)?;
            done.push(format!("installed {}", name.to_string_lossy()));
            // its help patch and what that uses, when they sit beside it
            for c in companions(src) {
                if std::fs::copy(&c, dest.join(c.file_name().unwrap())).is_ok() {
                    done.push(format!("installed {}", c.file_name().unwrap().to_string_lossy()));
                }
            }
        }
        "zip" => {
            step(0.2, "unpacking");
            let files = unzip(&data)?;
            let total = files.len().max(1) as f32;
            let mut libs: Vec<(String, &[u8])> = vec![];
            let mut skipped = vec![];
            let mut pd = 0;
            let mut runtime = 0;
            for (k, (path, body)) in files.iter().enumerate() {
                step(0.3 + 0.6 * k as f32 / total, "installing");
                // a runtime a piece needs (the browser's CEF): kept as a folder beside the pieces
                if let Some(rel) = path.strip_prefix("cef/") {
                    if rel.is_empty() || rel.ends_with('/') || rel.split('/').any(|c| c == "..") {
                        continue;
                    }
                    let to = dest.join("cef").join(rel);
                    if let Some(d) = to.parent() {
                        std::fs::create_dir_all(d).map_err(|e| format!("{}: {}", d.display(), e))?;
                    }
                    put(&to, body)?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        // programs and libraries: by the file's own name, since on macOS the
                        // folders have dots (rpd-cef.app/Contents/MacOS/rpd-cef, *.framework)
                        let name = rel.rsplit('/').next().unwrap_or(rel);
                        if !name.contains('.') || name.ends_with(".so") || name.contains(".so.") || name.ends_with(".dylib") {
                            let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755));
                        }
                    }
                    runtime += 1;
                    continue;
                }
                let base = path.rsplit('/').next().unwrap_or(path);
                if base.is_empty() {
                    continue;
                }
                let low = base.to_lowercase();
                if low.ends_with(".rpdp") {
                    if runs_here(body) {
                        if !libs.iter().any(|l| l.0 == base) {
                            libs.push((base.to_string(), body));
                        }
                    } else {
                        skipped.push(format!("{} ({})", path, platform_of(body)));
                    }
                } else if files.iter().any(|(q, b)| {
                    let qb = q.rsplit('/').next().unwrap_or(q).to_lowercase();
                    qb.strip_suffix(".rpdp").is_some_and(|stem| low.starts_with(&format!("{}-", stem))) && runs_here(b)
                }) {
                    // a piece's companion (NAME-help.pd, NAME-demo.html ...): beside the piece
                    std::fs::write(dest.join(base), body).map_err(|e| format!("{}: {}", base, e))?;
                } else if low.ends_with(".pd") {
                    // abstractions and help patches: a pack folder named after the zip
                    let pack = dest.join(src.file_stem().unwrap_or_default());
                    std::fs::create_dir_all(&pack).map_err(|e| format!("{}: {}", pack.display(), e))?;
                    std::fs::write(pack.join(base), body).map_err(|e| format!("{}: {}", base, e))?;
                    pd += 1;
                }
            }
            for (base, body) in &libs {
                put(&dest.join(base), body)?;
                done.insert(0, format!("installed {}", base));
            }
            if runtime > 0 {
                done.push(format!("installed the browser runtime ({} files) into {}", runtime, dest.join("cef").display()));
            }
            if pd > 0 {
                done.push(format!("installed {} .pd file{} into {}", pd, if pd == 1 { "" } else { "s" }, src.file_stem().unwrap_or_default().to_string_lossy()));
            }
            if libs.is_empty() && pd == 0 && runtime == 0 {
                return Err(if skipped.is_empty() {
                    format!("{}: no .rpdp or .pd inside", src.display())
                } else {
                    format!("{}: no {} build inside (has {})", src.display(), crate::platform::this(), skipped.join(", "))
                });
            }
        }
        _ => return Err(format!("{}: not a piece (.rpdp or .zip)", src.display())),
    }
    if done.iter().any(|l| l.ends_with(".rpdp")) && done.iter().any(|l| reg(|r| r.classes.contains_key(l.trim_start_matches("installed ").trim_end_matches(".rpdp")))) {
        done.push("a piece that was already loaded updates when rpd restarts".into());
    }
    Ok(done)
}

/// Delete an installed piece file or abstraction pack (a loaded library keeps running until
/// rpd restarts).
pub fn remove(p: &Path) -> Result<(), String> {
    let dir = p.is_dir();
    if dir {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
    .map_err(|e| format!("{}: {}", p.display(), e))?;
    if !dir {
        for c in companions(p) {
            let _ = std::fs::remove_file(c);
        }
    }
    // forget the attempt, so a reinstalled file loads again (after a restart if it was loaded)
    reg(|r| r.files.remove(p));
    Ok(())
}

/// The files in a zip archive (stored or deflated), as (path, contents).
fn unzip(z: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let u16at = |i: usize| z.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).ok_or("zip: truncated");
    let u32at = |i: usize| z.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or("zip: truncated");
    // end of central directory: the last PK\5\6
    let eocd = (0..z.len().saturating_sub(21)).rev().take(65536 + 22).find(|&i| z[i..].starts_with(b"PK\x05\x06")).ok_or("not a zip file")?;
    let count = u16at(eocd + 10)?;
    let mut at = u32at(eocd + 16)?;
    let mut out = vec![];
    for _ in 0..count {
        if !z.get(at..).is_some_and(|r| r.starts_with(b"PK\x01\x02")) {
            return Err("zip: bad directory".into());
        }
        let (method, csize, size) = (u16at(at + 10)?, u32at(at + 20)?, u32at(at + 24)?);
        let (nlen, xlen, clen, local) = (u16at(at + 28)?, u16at(at + 30)?, u16at(at + 32)?, u32at(at + 42)?);
        let name = String::from_utf8_lossy(z.get(at + 46..at + 46 + nlen).ok_or("zip: truncated")?).replace('\\', "/");
        at += 46 + nlen + xlen + clen;
        if name.ends_with('/') || name.contains("..") {
            continue;
        }
        let start = local + 30 + u16at(local + 26)? + u16at(local + 28)?;
        let raw = z.get(start..start + csize).ok_or("zip: truncated")?;
        let body = match method {
            0 => raw.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec(raw).map_err(|e| format!("zip: {}: {:?}", name, e))?,
            m => return Err(format!("zip: {}: compression method {} not supported", name, m)),
        };
        if body.len() != size {
            return Err(format!("zip: {}: size mismatch", name));
        }
        out.push((name, body));
    }
    Ok(out)
}
