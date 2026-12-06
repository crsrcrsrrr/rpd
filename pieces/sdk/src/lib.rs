//! rpd pieces: rpd's equivalent of Pd externals.
//!
//! A piece is a shared library named after the class it makes, with the extension `.rpdp`
//! (`browser~.rpdp` makes `[browser~]`), found like an abstraction: beside the patch, in
//! its declared / global paths (also inside a folder of the same name), or in
//! `<config>/rpd/pieces`.  rpd opens it the first time a box names an unknown class and
//! calls `rpd_piece_library`, which lists the classes it makes (a library may hold more
//! than one; each is then available once the library is loaded).
//!
//! The interface is plain C (`#[repr(C)]` structs below, version [`ABI`]), so pieces can be
//! written in any language and needn't be built with the same compiler as rpd.  From Rust,
//! implement [`Piece`] and name the types in [`export!`]:
//!
//! ```ignore
//! struct Twice;
//! impl rpd_piece::Piece for Twice {
//!     const NAME: &'static str = "twice";
//!     fn new(_: &[Atom], _: &NewCtx) -> Result<Self, String> { Ok(Twice) }
//!     fn shape(&self) -> Shape { Shape { inlets: 1, outlets: 1, ..Default::default() } }
//!     fn msg(&mut self, _: usize, _: &str, a: &[Atom], o: &mut Out) {
//!         if let Some(Atom::F(f)) = a.first() { o.float(0, f * 2.0) }
//!     }
//! }
//! rpd_piece::export!(Twice);
//! ```
//!
//! Threads: rpd calls a piece from one thread at a time (the engine's, or the editor's
//! while it holds the engine), never at once.

use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// Version of the interface below; rpd refuses a library reporting another.
pub const ABI: u32 = 2;
/// Name of the function every piece library exports (`extern "C" fn() -> *const RLibrary`).
pub const ENTRY: &str = "rpd_piece_library";

/// Saving a piece's state in the patch (no change to the C interface: two messages).  When
/// the patch is saved rpd sends [`SAVE`] to inlet 0; a piece with state to keep answers with
/// [`STATE`] and its atoms out of outlet [`STATE_OUTLET`] (not a real outlet: rpd keeps them
/// as an `#A _state ...` record after the box).  When the patch is opened rpd sends that
/// record back to inlet 0 as [`STATE`].  With [`Piece::save_state`] / [`Piece::restore_state`] the SDK
/// does this; a piece built before (which doesn't answer) just keeps nothing.
pub const SAVE: &str = "_save";
pub const STATE: &str = "_state";
pub const STATE_OUTLET: u32 = u32::MAX;

// ---------------------------------------------------------------- the C interface

/// An atom: `kind` 0 = float `f`, 1 = symbol `s` (UTF-8, NUL-terminated).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RAtom {
    pub kind: u32,
    pub f: f32,
    pub s: *const c_char,
}

/// What rpd hands to calls that may send messages out.
#[repr(C)]
pub struct RHost {
    pub ctx: *mut c_void,
    /// send `sel args` out of outlet `outlet` (selectors as in Pd: float, symbol, list, bang, anything)
    pub out: unsafe extern "C" fn(ctx: *mut c_void, outlet: u32, sel: *const c_char, argc: u32, argv: *const RAtom),
    /// print to rpd's console: kind 0 = post, 1 = error
    pub post: unsafe extern "C" fn(ctx: *mut c_void, kind: u32, text: *const c_char),
}

/// Inlets and outlets.  Signal inlets come first (inlets `0..sig_in`; a signal inlet also
/// takes messages), as do signal outlets.  `tick` 1: call `tick` every scheduler tick.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct RShape {
    pub inlets: u32,
    pub outlets: u32,
    pub sig_in: u32,
    pub sig_out: u32,
    pub tick: u32,
}

/// A picture the editor draws as the box: `w` x `h` pixels 0x00RRGGBB, row by row.
/// `serial` changes whenever the picture does.  `bw` x `bh`: the box's size in patch
/// pixels (0: `w` x `h`); the picture is scaled into it (it differs while the view is
/// shown elsewhere at another size, see EventKind::Viewport).
#[repr(C)]
pub struct RView {
    pub w: u32,
    pub h: u32,
    pub px: *const u32,
    pub serial: u64,
    pub bw: u32,
    pub bh: u32,
}

/// Mouse and keyboard from the editor, for pieces with a view.
#[repr(C)]
pub struct REvent {
    /// see [`EventKind`]
    pub kind: u32,
    /// pointer in view pixels
    pub x: f32,
    pub y: f32,
    /// 1 left, 2 middle, 3 right
    pub button: u32,
    /// bit 0 shift, 1 ctrl, 2 alt, 3 meta
    pub mods: u32,
    /// wheel: lines (down/right positive)
    pub dx: f32,
    pub dy: f32,
    /// key: the key's name (SDL names: "Return", "Left", "A", "F5" ...); text: the text typed
    pub text: *const c_char,
}

/// Something a piece with a view asks of the editor (see [`Ui`]): `kind` 1 = show a menu
/// at view point (`x`, `y`) with the items in `text` (one per line; the pick comes back as a
/// MenuPick event), 2 = put `text` on the clipboard, 3 = send the clipboard (as a Paste
/// event).  `text` stays valid until the next call.
#[repr(C)]
pub struct RUi {
    pub kind: u32,
    pub x: f32,
    pub y: f32,
    pub text: *const c_char,
}

#[repr(C)]
pub struct RNew {
    /// the folder of the patch the box is in
    pub dir: *const c_char,
    pub sr: f64,
    /// 1 in live runs (audio / editor), 0 in batch / check runs (don't start anything heavy)
    pub live: u32,
}

#[repr(C)]
pub struct RClass {
    pub name: *const c_char,
    /// null on failure, with a message written to `err` (`errlen` bytes)
    pub new: unsafe extern "C" fn(info: *const RNew, argc: u32, argv: *const RAtom, err: *mut c_char, errlen: u32) -> *mut c_void,
    pub free: unsafe extern "C" fn(inst: *mut c_void),
    pub shape: unsafe extern "C" fn(inst: *mut c_void, out: *mut RShape),
    pub msg: unsafe extern "C" fn(inst: *mut c_void, inlet: u32, sel: *const c_char, argc: u32, argv: *const RAtom, host: *const RHost),
    pub tick: unsafe extern "C" fn(inst: *mut c_void, host: *const RHost),
    pub dsp: unsafe extern "C" fn(inst: *mut c_void, sr: f64, n: u32),
    /// `ins`: n samples per signal inlet back to back; `outs` likewise per signal outlet
    pub perform: unsafe extern "C" fn(inst: *mut c_void, ins: *const f32, outs: *mut f32, n: u32, host: *const RHost),
    /// 1 and fills `out` if the piece has a picture to show
    pub view: unsafe extern "C" fn(inst: *mut c_void, out: *mut RView) -> u32,
    pub event: unsafe extern "C" fn(inst: *mut c_void, ev: *const REvent),
    /// polled by the editor while the view is shown: 1 and fills `out` if there's a request
    pub ui: unsafe extern "C" fn(inst: *mut c_void, out: *mut RUi) -> u32,
    /// the manager's group: one of [`CATEGORIES`] (anything else shows under "etc")
    pub category: *const c_char,
    /// one line about the class, for the manager and the object list
    pub about: *const c_char,
    /// the manager's thumbnail: ICON x ICON pixels 0x00RRGGBB (drawn as grey), or null
    pub icon: *const u32,
    /// 1 and fills `out` if the editor should draw a navigation bar above the view (back,
    /// forward, reload, an address field); its clicks come back as Nav events
    pub bar: unsafe extern "C" fn(inst: *mut c_void, out: *mut RBar) -> u32,
}

/// A navigation bar's state: the address shown (valid until the next call) and `flags`
/// bit 0 = can go back, bit 1 = can go forward, bit 2 = loading.
#[repr(C)]
pub struct RBar {
    pub text: *const c_char,
    pub flags: u32,
}

/// Side of a class's square thumbnail, in pixels.
pub const ICON: usize = 32;

/// The pieces manager's groups, in its order.
pub const CATEGORIES: &[&str] = &["audio", "abstraction", "system", "multimedia", "development", "electronics", "etc"];

#[repr(C)]
pub struct RLibrary {
    pub abi: u32,
    pub n: u32,
    pub classes: *const RClass,
}

// ---------------------------------------------------------------- the Rust side

#[derive(Clone, Debug, PartialEq)]
pub enum Atom {
    F(f32),
    S(String),
}

impl Atom {
    pub fn f(&self) -> Option<f32> {
        match self {
            Atom::F(f) => Some(*f),
            _ => None,
        }
    }
    pub fn s(&self) -> Option<&str> {
        match self {
            Atom::S(s) => Some(s),
            _ => None,
        }
    }
}

impl std::fmt::Display for Atom {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Atom::F(x) => write!(f, "{}", x),
            Atom::S(s) => f.write_str(s),
        }
    }
}

pub type Shape = RShape;

pub struct NewCtx {
    pub dir: std::path::PathBuf,
    pub sr: f64,
    pub live: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Move = 0,
    Down = 1,
    Up = 2,
    Wheel = 3,
    KeyDown = 4,
    KeyUp = 5,
    Text = 6,
    /// the box got (x = 1) or lost (x = 0) the keyboard
    Focus = 7,
    /// an item of the piece's menu was picked (`text`)
    MenuPick = 8,
    /// paste `text` (the clipboard: Ctrl+V, or asked for with [`Ui::WantClipboard`])
    Paste = 9,
    /// the navigation bar: `text` is "back", "forward", "reload", "stop" or "go <address>"
    Nav = 10,
    /// show the view at `x` x `y` pixels (the split pane), or at the box's size (0 x 0)
    Viewport = 11,
    /// the box was resized (its corner grip) to `x` x `y` patch pixels
    Resize = 12,
}

/// The navigation bar's state, from [`Piece::bar`].
pub struct Bar {
    pub text: String,
    pub back: bool,
    pub forward: bool,
    pub loading: bool,
}

/// Requests to the editor, from [`Piece::ui`].
pub enum Ui {
    Menu { x: f32, y: f32, items: Vec<String> },
    SetClipboard(String),
    WantClipboard,
}

pub struct Event<'a> {
    pub kind: EventKind,
    pub x: f32,
    pub y: f32,
    pub button: u32,
    pub mods: u32,
    pub dx: f32,
    pub dy: f32,
    pub text: &'a str,
}

/// Sends messages out of the box's outlets and prints to the console.
pub struct Out<'a> {
    host: &'a RHost,
}

impl Out<'_> {
    pub fn send(&mut self, outlet: usize, sel: &str, args: &[Atom]) {
        let keep: Vec<CString> = args.iter().filter_map(|a| a.s().map(cstr)).collect();
        let mut k = keep.iter();
        let raw: Vec<RAtom> = args
            .iter()
            .map(|a| match a {
                Atom::F(f) => RAtom { kind: 0, f: *f, s: std::ptr::null() },
                Atom::S(_) => RAtom { kind: 1, f: 0.0, s: k.next().unwrap().as_ptr() },
            })
            .collect();
        let sel = cstr(sel);
        unsafe { (self.host.out)(self.host.ctx, outlet as u32, sel.as_ptr(), raw.len() as u32, raw.as_ptr()) }
    }
    pub fn float(&mut self, outlet: usize, f: f32) {
        self.send(outlet, "float", &[Atom::F(f)])
    }
    pub fn list(&mut self, outlet: usize, args: &[Atom]) {
        self.send(outlet, "list", args)
    }
    pub fn post(&mut self, s: &str) {
        let c = cstr(s);
        unsafe { (self.host.post)(self.host.ctx, 0, c.as_ptr()) }
    }
    pub fn error(&mut self, s: &str) {
        let c = cstr(s);
        unsafe { (self.host.post)(self.host.ctx, 1, c.as_ptr()) }
    }
}

pub struct View<'a> {
    pub w: u32,
    pub h: u32,
    /// 0x00RRGGBB
    pub px: &'a [u32],
    pub serial: u64,
    /// the box's size (0: w x h)
    pub bw: u32,
    pub bh: u32,
}

pub trait Piece: Sized + 'static {
    /// the class name boxes use
    const NAME: &'static str;
    /// the manager's group, one of [`CATEGORIES`]
    const CATEGORY: &'static str = "etc";
    /// one line about the class
    const ABOUT: &'static str = "";
    /// The manager's square thumbnail: [`ICON`] x [`ICON`] pixels 0x00RRGGBB, row by row
    /// (shown in grey, as the editor is).  None: the manager draws the name's initials.
    fn icon() -> Option<Vec<u32>> {
        None
    }
    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String>;
    fn shape(&self) -> Shape;
    fn msg(&mut self, _inlet: usize, _sel: &str, _args: &[Atom], _out: &mut Out) {}
    fn tick(&mut self, _out: &mut Out) {}
    fn dsp(&mut self, _sr: f64, _n: usize) {}
    fn perform(&mut self, _ins: &[f32], _outs: &mut [f32], _n: usize, _out: &mut Out) {}
    fn view(&mut self) -> Option<View<'_>> {
        None
    }
    fn event(&mut self, _ev: &Event) {}
    /// The state to keep in the patch when it is saved (None: nothing).  Given back to
    /// [`Piece::restore_state`] when the patch is opened, after the box is made.
    fn save_state(&mut self) -> Option<Vec<Atom>> {
        None
    }
    fn restore_state(&mut self, _state: &[Atom]) {}
    /// A request to the editor, if any (polled while the view is shown).
    fn ui(&mut self) -> Option<Ui> {
        None
    }
    /// Some: the editor draws a navigation bar above the view (see [`EventKind::Nav`]).
    fn bar(&mut self) -> Option<Bar> {
        None
    }
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

unsafe fn rstr<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        ""
    } else {
        CStr::from_ptr(p).to_str().unwrap_or("")
    }
}

/// Atoms from C.  Safety: `argv` holds `argc` valid atoms.
pub unsafe fn atoms(argc: u32, argv: *const RAtom) -> Vec<Atom> {
    if argc == 0 || argv.is_null() {
        return vec![];
    }
    std::slice::from_raw_parts(argv, argc as usize)
        .iter()
        .map(|a| if a.kind == 1 { Atom::S(rstr(a.s).to_string()) } else { Atom::F(a.f) })
        .collect()
}

fn guard<R>(def: R, f: impl FnOnce() -> R) -> R {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(def)
}

unsafe extern "C" fn c_new<T: Piece>(info: *const RNew, argc: u32, argv: *const RAtom, err: *mut c_char, errlen: u32) -> *mut c_void {
    let info = &*info;
    let cx = NewCtx { dir: rstr(info.dir).into(), sr: info.sr, live: info.live != 0 };
    let args = atoms(argc, argv);
    let r = catch_unwind(AssertUnwindSafe(|| T::new(&args, &cx))).unwrap_or_else(|_| Err("panicked".into()));
    match r {
        Ok(p) => Box::into_raw(Box::new(p)) as *mut c_void,
        Err(e) => {
            if !err.is_null() && errlen > 0 {
                let b = e.as_bytes();
                let n = b.len().min(errlen as usize - 1);
                std::ptr::copy_nonoverlapping(b.as_ptr(), err as *mut u8, n);
                *err.add(n) = 0;
            }
            std::ptr::null_mut()
        }
    }
}
unsafe extern "C" fn c_free<T: Piece>(inst: *mut c_void) {
    guard((), || drop(Box::from_raw(inst as *mut T)))
}
unsafe extern "C" fn c_shape<T: Piece>(inst: *mut c_void, out: *mut RShape) {
    guard((), || *out = (*(inst as *mut T)).shape())
}
unsafe extern "C" fn c_msg<T: Piece>(inst: *mut c_void, inlet: u32, sel: *const c_char, argc: u32, argv: *const RAtom, host: *const RHost) {
    let args = atoms(argc, argv);
    let sel = rstr(sel);
    guard((), || {
        let p = &mut *(inst as *mut T);
        let mut o = Out { host: &*host };
        match sel {
            // the patch is being saved / opened (see SAVE)
            SAVE if inlet == 0 => {
                if let Some(v) = p.save_state() {
                    o.send(STATE_OUTLET as usize, STATE, &v);
                }
            }
            STATE if inlet == 0 => p.restore_state(&args),
            _ => p.msg(inlet as usize, sel, &args, &mut o),
        }
    })
}
unsafe extern "C" fn c_tick<T: Piece>(inst: *mut c_void, host: *const RHost) {
    guard((), || (*(inst as *mut T)).tick(&mut Out { host: &*host }))
}
unsafe extern "C" fn c_dsp<T: Piece>(inst: *mut c_void, sr: f64, n: u32) {
    guard((), || (*(inst as *mut T)).dsp(sr, n as usize))
}
unsafe extern "C" fn c_perform<T: Piece>(inst: *mut c_void, ins: *const f32, outs: *mut f32, n: u32, host: *const RHost) {
    let p = &mut *(inst as *mut T);
    let sh = p.shape();
    let ins = if ins.is_null() { &[][..] } else { std::slice::from_raw_parts(ins, sh.sig_in as usize * n as usize) };
    let outs = if outs.is_null() { &mut [][..] } else { std::slice::from_raw_parts_mut(outs, sh.sig_out as usize * n as usize) };
    guard((), || p.perform(ins, outs, n as usize, &mut Out { host: &*host }))
}
unsafe extern "C" fn c_view<T: Piece>(inst: *mut c_void, out: *mut RView) -> u32 {
    guard(0, || match (*(inst as *mut T)).view() {
        Some(v) if v.px.len() >= (v.w * v.h) as usize => {
            *out = RView { w: v.w, h: v.h, px: v.px.as_ptr(), serial: v.serial, bw: v.bw, bh: v.bh };
            1
        }
        _ => 0,
    })
}
unsafe extern "C" fn c_event<T: Piece>(inst: *mut c_void, ev: *const REvent) {
    let e = &*ev;
    let kind = match e.kind {
        0 => EventKind::Move,
        1 => EventKind::Down,
        2 => EventKind::Up,
        3 => EventKind::Wheel,
        4 => EventKind::KeyDown,
        5 => EventKind::KeyUp,
        6 => EventKind::Text,
        7 => EventKind::Focus,
        8 => EventKind::MenuPick,
        9 => EventKind::Paste,
        10 => EventKind::Nav,
        11 => EventKind::Viewport,
        12 => EventKind::Resize,
        _ => return,
    };
    let ev = Event { kind, x: e.x, y: e.y, button: e.button, mods: e.mods, dx: e.dx, dy: e.dy, text: rstr(e.text) };
    guard((), || (*(inst as *mut T)).event(&ev))
}

unsafe extern "C" fn c_ui<T: Piece>(inst: *mut c_void, out: *mut RUi) -> u32 {
    // the text handed out lives until the next call
    static KEEP: std::sync::Mutex<Option<CString>> = std::sync::Mutex::new(None);
    let Some(u) = guard(None, || (*(inst as *mut T)).ui()) else { return 0 };
    let (kind, x, y, text) = match u {
        Ui::Menu { x, y, items } => (1, x, y, items.join("\n")),
        Ui::SetClipboard(t) => (2, 0.0, 0.0, t),
        Ui::WantClipboard => (3, 0.0, 0.0, String::new()),
    };
    let mut k = KEEP.lock().unwrap_or_else(|e| e.into_inner());
    let c = k.insert(cstr(&text));
    *out = RUi { kind, x, y, text: c.as_ptr() };
    1
}

unsafe extern "C" fn c_bar<T: Piece>(inst: *mut c_void, out: *mut RBar) -> u32 {
    static KEEP: std::sync::Mutex<Option<CString>> = std::sync::Mutex::new(None);
    let Some(b) = guard(None, || (*(inst as *mut T)).bar()) else { return 0 };
    let mut k = KEEP.lock().unwrap_or_else(|e| e.into_inner());
    let c = k.insert(cstr(&b.text));
    *out = RBar { text: c.as_ptr(), flags: b.back as u32 | (b.forward as u32) << 1 | (b.loading as u32) << 2 };
    1
}

/// The C class record for a [`Piece`] (used by [`export!`]).
pub fn class<T: Piece>() -> RClass {
    let name = Box::leak(cstr(T::NAME).into_boxed_c_str());
    let category = Box::leak(cstr(T::CATEGORY).into_boxed_c_str());
    let about = Box::leak(cstr(T::ABOUT).into_boxed_c_str());
    RClass {
        name: name.as_ptr(),
        category: category.as_ptr(),
        about: about.as_ptr(),
        icon: match T::icon() {
            Some(v) if v.len() >= ICON * ICON => Box::leak(v.into_boxed_slice()).as_ptr(),
            _ => std::ptr::null(),
        },
        new: c_new::<T>,
        free: c_free::<T>,
        shape: c_shape::<T>,
        msg: c_msg::<T>,
        tick: c_tick::<T>,
        dsp: c_dsp::<T>,
        perform: c_perform::<T>,
        view: c_view::<T>,
        event: c_event::<T>,
        ui: c_ui::<T>,
        bar: c_bar::<T>,
    }
}

/// The library record (used by [`export!`]); lives for the program.
pub struct Lib(RLibrary, #[allow(dead_code)] Vec<RClass>);
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

impl Lib {
    pub fn new(classes: Vec<RClass>) -> Lib {
        Lib(RLibrary { abi: ABI, n: classes.len() as u32, classes: classes.as_ptr() }, classes)
    }
    pub fn ptr(&self) -> *const RLibrary {
        &self.0
    }
}

/// Export the given [`Piece`] types as this library's classes.
#[macro_export]
macro_rules! export {
    ($($t:ty),+ $(,)?) => {
        #[no_mangle]
        pub extern "C" fn rpd_piece_library() -> *const $crate::RLibrary {
            static L: std::sync::OnceLock<$crate::Lib> = std::sync::OnceLock::new();
            L.get_or_init(|| $crate::Lib::new(vec![$($crate::class::<$t>()),+])).ptr()
        }
    };
}

// ---------------------------------------------------------------- arrays

/// Pd arrays (`[array define]`, graphs) for pieces that read or write them, like
/// `[tabread~]` does.  Not part of the C interface above: a library opts in by exporting
///
///     void rpd_piece_arrays(const RArrays *host)
///
/// (from Rust: [`arrays!`]), which rpd calls once when it opens the library.  An rpd too
/// old to know this never calls it; [`find`](arrays::find) then finds nothing.
pub mod arrays {
    use std::ffi::{c_char, CStr};
    use std::sync::atomic::{AtomicPtr, Ordering};

    /// What rpd hands to `rpd_piece_arrays`.
    #[repr(C)]
    pub struct RArrays {
        /// 1
        pub version: u32,
        /// the array named `name`: its first sample, with its length written to `len`; null
        /// if there is none.  Only while rpd is calling the piece (msg, tick, dsp, perform),
        /// and only until that call returns: an array may be resized or deleted in between.
        pub find: unsafe extern "C" fn(name: *const c_char, len: *mut u32) -> *mut f32,
    }

    static HOST: AtomicPtr<RArrays> = AtomicPtr::new(std::ptr::null_mut());

    /// Called by the `rpd_piece_arrays` export ([`arrays!`](crate::arrays!)).
    pub fn set_host(h: *const RArrays) {
        if !h.is_null() && unsafe { (*h).version } >= 1 {
            HOST.store(h as *mut RArrays, Ordering::Release);
        }
    }

    /// Whether this rpd hands arrays to pieces at all.
    pub fn available() -> bool {
        !HOST.load(Ordering::Acquire).is_null()
    }

    /// The array named `name`, to read and write.  Only inside a call from rpd (msg,
    /// tick, dsp, perform), and not to be kept past it: look it up again next time.  The
    /// name is a `CStr` so a lookup in `perform` allocates nothing (keep a `CString`).
    pub fn find<'a>(name: &CStr) -> Option<&'a mut [f32]> {
        let h = HOST.load(Ordering::Acquire);
        if h.is_null() || name.is_empty() {
            return None;
        }
        let mut n = 0u32;
        let p = unsafe { ((*h).find)(name.as_ptr(), &mut n) };
        (!p.is_null()).then(|| unsafe { std::slice::from_raw_parts_mut(p, n as usize) })
    }
}

/// Export `rpd_piece_arrays`, so [`arrays::find`] works in this library.
#[macro_export]
macro_rules! arrays {
    () => {
        #[no_mangle]
        pub extern "C" fn rpd_piece_arrays(h: *const $crate::arrays::RArrays) {
            $crate::arrays::set_host(h)
        }
    };
}
