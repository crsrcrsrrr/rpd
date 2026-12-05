//! The engine: object table, message dispatch, scheduler and DSP chain.

use crate::atom::*;
use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub type ObjId = usize;
pub type CanvasId = usize;

/// Multichannel behaviour of a signal object.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mc {
    /// One-channel only: a multichannel input is an error (Pd: "can't take multichannel inputs").
    No,
    /// Runs channel by channel (stateless per-sample objects): every outlet gets the largest
    /// input channel count and narrower inputs are reused cyclically, as Pd's binops do.
    Wrap,
    /// The object handles channels itself (`out_chans`, `DspCx::ich`/`och`).
    Custom,
}

/// Something an object asks the engine to do after its method returns.
pub enum Out {
    Outlet(usize, Msg),
    Send(Sym, Msg),
    /// Call `resume` again once the outputs before this one are dispatched (used by [until]).
    Repeat,
    /// Print an error in sequence with the messages around it.
    Error(String),
    /// Deliver straight to an object's inlet (Gem's frame clock calling each [gemhead]).
    Deliver(ObjId, usize, Msg),
}

pub trait Obj {
    fn ninlets(&self) -> usize;
    fn noutlets(&self) -> usize;
    /// Signal inlets come first: inlets `0..sig_inlets()` take signals.
    fn sig_inlets(&self) -> usize {
        0
    }
    fn sig_outlets(&self) -> usize {
        0
    }
    /// Initial scalar for an unconnected signal inlet (floats sent there replace it).
    fn sig_init(&self, _inlet: usize) -> f32 {
        0.0
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx);
    /// How multichannel signal inputs are handled (Pd's CLASS_MULTICHANNEL).
    fn mc(&self) -> Mc {
        Mc::No
    }
    /// For `Mc::Custom`: channel count of each signal outlet, given the channel count of
    /// each signal inlet (1 for an unconnected one).  `perform` then sees inlet/outlet i as
    /// `chans[i]` blocks of `n` samples back to back (see `DspCx::ich`/`och`).
    fn out_chans(&self, _ins: &[usize], _w: &World) -> Vec<usize> {
        vec![1; self.sig_outlets()]
    }
    /// A message arriving through a bound receive name.
    fn receive(&mut self, m: &Msg, cx: &mut Cx) {
        self.msg(0, m, cx)
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn clock(&mut self, _tag: u32, _cx: &mut Cx) {}
    fn loadbang(&mut self, _cx: &mut Cx) {}
    /// Called every scheduler tick if `wants_tick` (for network/file polling).
    fn tick(&mut self, _cx: &mut Cx) {}
    fn wants_tick(&self) -> bool {
        false
    }
    /// Called when the DSP chain is (re)built.
    fn dsp_start(&mut self, _w: &mut World) {}
    /// `ins`/`outs` hold `n` samples per signal inlet/outlet, back to back.
    fn perform(&mut self, _ins: &[f32], _outs: &mut [f32], _cx: &mut DspCx) {}
    /// Called before the object is deleted.
    fn free(&mut self, _w: &mut World) {}
    /// If this object is a [switch~]: Some(on).
    fn switch_state(&self) -> Option<bool> {
        None
    }
    /// Needs `perform` every block even without signal inlets/outlets (e.g. [bang~]).
    fn wants_dsp(&self) -> bool {
        false
    }
    /// false: lists are spread over the inlets by the engine (Pd's default obj_list).
    fn list_method(&self) -> bool {
        true
    }
    /// Current displayed value of a GUI object (atom boxes, IEM GUIs), for the editor.
    fn gui_value(&self) -> Option<Vec<Atom>> {
        None
    }    /// For the editor to read an object's own state (afile~'s waveform).
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

/// When Some, post/error lines are also collected here (for the editor's console).  Global,
/// not per thread: the engine posts from its own thread while the editor reads.
/// Live runs (audio / editor): slow file reads ([soundfiler] read, [afile~]) decode on
/// their own thread and finish a few ticks later, so the audio never waits on them.  Off
/// for batch / render / check runs, which keep Pd's synchronous reads (and match it).
pub static BG_LOAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn bg_load() -> bool {
    BG_LOAD.load(std::sync::atomic::Ordering::Relaxed)
}

pub static CONSOLE: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

fn console_push(s: String) {
    if let Some(v) = CONSOLE.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        v.push(s);
    }
}

#[derive(PartialEq, PartialOrd, Clone, Copy)]
struct OrdF(f64);
impl Eq for OrdF {}
impl Ord for OrdF {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.partial_cmp(o).unwrap_or(std::cmp::Ordering::Equal)
    }
}

pub type Array = Rc<RefCell<Vec<f32>>>;

pub struct DelLine {
    pub buf: Vec<f32>,
    /// write position (next sample to write)
    pub phase: usize,
    /// tick count at which the writer last ran
    pub written_tick: u64,
}

/// Shared state reachable from object methods.
/// A sound being auditioned: interleaved samples, played at `step` file frames per
/// output frame (file rate / output rate).
pub struct Preview {
    pub data: std::sync::Arc<Vec<f32>>,
    pub ch: usize,
    pub pos: f64,
    pub step: f64,
    pub gain: f32,
}

pub struct World {
    pub sr: f64,
    pub n: usize,
    /// elapsed samples (logical time)
    pub samples: u64,
    /// logical time in ms (may sit between blocks while clocks fire)
    pub time: f64,
    pub ticks: u64,
    seq: u64,
    clocks: BinaryHeap<Reverse<(OrdF, u64, ObjId, u32, u64)>>,
    clock_gen: HashMap<(ObjId, u32), u64>,
    pub receivers: HashMap<Sym, Vec<ObjId>>,
    pub arrays: HashMap<Sym, Array>,
    pub values: HashMap<Sym, Rc<Cell<f32>>>,
    pub sig_sends: HashMap<Sym, Array>,
    pub catches: HashMap<Sym, Array>,
    pub dellines: HashMap<Sym, Rc<RefCell<DelLine>>>,
    pub texts: HashMap<Sym, crate::objects::text::Text>,
    /// MIDI messages that arrived for this tick, and bytes to send
    pub midi_in: Vec<Vec<u8>>,
    pub midi_out: Vec<Vec<u8>>,
    pub dsp_on: bool,
    pub dsp_dirty: bool,
    pub quit: bool,
    pub dac: Vec<f32>,
    pub adc: Vec<f32>,
    pub nout: usize,
    pub nin: usize,
    pub paths: Vec<PathBuf>,
    pub pending: Vec<Cmd>,
    pub rand_seed: u32,
    pub verbose: bool,
    pub next_dollar0: u32,
    /// -check mode: load only, no loadbang
    pub no_loadbang: bool,
    /// recent dac~ output for the editor's scope: `scope_len` samples per channel, ring
    /// buffers written at `scope_pos`; only filled while `scope_on`
    pub scope: Vec<f32>,
    pub scope_len: usize,
    pub scope_pos: usize,
    pub scope_on: bool,
    /// per output channel: peak level with a ~300 ms fall, for the editor's VU
    pub out_peak: Vec<f32>,
    /// while an abstraction's parent is being saved: state lists sent to [savestate]
    pub savestate_buf: Option<Vec<Vec<Atom>>>,
    /// (object, outlet) of each message sent along cords since the editor last looked, so
    /// it can light those cords up; None when no editor is watching
    pub cord_log: Option<Vec<(ObjId, usize)>>,
    /// the editor's control monitor: (time ms, "MIDI"/"OSC", text), newest last; None when off
    pub ctl_log: Option<std::collections::VecDeque<(f64, &'static str, String)>>,
    /// lines sent into [term] objects, for the editor to type into their shells
    pub term_in: Vec<(ObjId, String)>,
    /// the last message out of each outlet with cords, with its time and how many went
    /// (kept while the editor runs, for hovering a cord)
    pub cord_last: HashMap<(ObjId, usize), (Msg, f64, u64)>,
    /// a signal outlet the editor is looking at, and its recent samples (a ring)
    pub tap: Option<(ObjId, usize)>,
    /// Gem: the window, the frame being recorded, what the editor's renderer shows
    pub gem: crate::gem::GemWorld,
    pub tap_buf: Vec<f32>,
    pub tap_pos: usize,
    /// MIDI clock ticks seen (time ms), for the monitor's tempo
    pub midi_clock: std::collections::VecDeque<f64>,
    /// a sound file the editor's browser is auditioning, mixed into the output after
    /// the patch (DSP on or off)
    pub preview: Option<Preview>,
}

/// Engine-level commands queued from object methods.
pub enum Cmd {
    Open(PathBuf, Vec<Atom>),
    Dsp(bool),
    Quit,
    Bind(Sym, ObjId),
    Unbind(Sym, ObjId),
}

impl World {
    fn new(sr: f64, nin: usize, nout: usize) -> World {
        World {
            sr,
            n: 64,
            samples: 0,
            time: 0.0,
            ticks: 0,
            seq: 0,
            clocks: BinaryHeap::new(),
            clock_gen: HashMap::new(),
            receivers: HashMap::new(),
            arrays: HashMap::new(),
            values: HashMap::new(),
            sig_sends: HashMap::new(),
            catches: HashMap::new(),
            dellines: HashMap::new(),
            texts: HashMap::new(),
            midi_in: vec![],
            midi_out: vec![],
            dsp_on: false,
            dsp_dirty: true,
            quit: false,
            dac: vec![0.0; nout * 64],
            adc: vec![0.0; nin * 64],
            nout,
            nin,
            paths: vec![],
            pending: vec![],
            rand_seed: 307 * 1319,
            verbose: false,
            next_dollar0: 1000,
            no_loadbang: false,
            scope: vec![],
            scope_len: 4096,
            scope_pos: 0,
            scope_on: false,
            out_peak: vec![],
            savestate_buf: None,
            cord_log: None,
            ctl_log: None,
            term_in: vec![],
            cord_last: HashMap::new(),
            tap: None,
            gem: Default::default(),
            tap_buf: vec![0.0; 2048],
            tap_pos: 0,
            midi_clock: Default::default(),
            preview: None,
        }
    }
    pub fn bind(&mut self, name: &Sym, id: ObjId) {
        self.receivers.entry(name.clone()).or_default().push(id);
    }
    pub fn unbind(&mut self, name: &Sym, id: ObjId) {
        if let Some(v) = self.receivers.get_mut(name) {
            if let Some(p) = v.iter().position(|&x| x == id) {
                v.remove(p);
            }
            if v.is_empty() {
                self.receivers.remove(name);
            }
        }
    }
    pub fn set_clock(&mut self, id: ObjId, tag: u32, delay_ms: f64) {
        let g = self.clock_gen.entry((id, tag)).or_insert(0);
        *g += 1;
        let gen = *g;
        let when = self.time + delay_ms.max(0.0);
        self.seq += 1;
        self.clocks.push(Reverse((OrdF(when), self.seq, id, tag, gen)));
    }
    pub fn unset_clock(&mut self, id: ObjId, tag: u32) {
        if let Some(g) = self.clock_gen.get_mut(&(id, tag)) {
            *g += 1;
        }
    }
    pub fn array(&self, name: &str) -> Option<Array> {
        self.arrays.get(name).cloned()
    }
    pub fn value(&mut self, name: &Sym) -> Rc<Cell<f32>> {
        self.values.entry(name.clone()).or_insert_with(|| Rc::new(Cell::new(0.0))).clone()
    }
    /// Add a line to the control monitor (when it is on).
    pub fn ctl_push(&mut self, kind: &'static str, text: String) {
        let t = self.time;
        if let Some(l) = &mut self.ctl_log {
            l.push_back((t, kind, text));
            while l.len() > 500 {
                l.pop_front();
            }
        }
    }
    pub fn block_ms(&self) -> f64 {
        self.n as f64 * 1000.0 / self.sr
    }
    pub fn post(&self, s: &str) {
        eprintln!("{}", s);
        console_push(s.to_string());
    }
    pub fn error(&self, s: &str) {
        eprintln!("error: {}", s);
        console_push(format!("error: {}", s));
    }
    pub fn dollar0(&mut self) -> f32 {
        self.next_dollar0 += 1;
        self.next_dollar0 as f32
    }
}

/// Context handed to message methods.
pub struct Cx<'a> {
    pub w: &'a mut World,
    pub me: ObjId,
    pub out: &'a mut Vec<Out>,
}

impl<'a> Cx<'a> {
    pub fn out(&mut self, outlet: usize, m: Msg) {
        self.out.push(Out::Outlet(outlet, m));
    }
    pub fn outf(&mut self, outlet: usize, f: f32) {
        self.out(outlet, Msg::float(f));
    }
    pub fn outb(&mut self, outlet: usize) {
        self.out(outlet, Msg::bang());
    }
    pub fn outsym(&mut self, outlet: usize, s: Sym) {
        self.out(outlet, Msg::symbol(s));
    }
    pub fn outlist(&mut self, outlet: usize, l: Vec<Atom>) {
        self.out(outlet, Msg::list(l));
    }
    /// Output atoms as Pd's outlet_list would, then normalised on delivery.
    pub fn outatoms(&mut self, outlet: usize, l: Vec<Atom>) {
        self.out(outlet, Msg::list(l));
    }
    pub fn send(&mut self, name: Sym, m: Msg) {
        self.out.push(Out::Send(name, m));
    }
    pub fn repeat(&mut self) {
        self.out.push(Out::Repeat);
    }
    pub fn now(&self) -> f64 {
        self.w.time
    }
    pub fn clock(&mut self, tag: u32, delay_ms: f64) {
        self.w.set_clock(self.me, tag, delay_ms);
    }
    pub fn unclock(&mut self, tag: u32) {
        self.w.unset_clock(self.me, tag);
    }
    pub fn bind(&mut self, name: &Sym) {
        self.w.pending.push(Cmd::Bind(name.clone(), self.me));
    }
    pub fn unbind(&mut self, name: &Sym) {
        self.w.pending.push(Cmd::Unbind(name.clone(), self.me));
    }
    pub fn post(&self, s: &str) {
        self.w.post(s)
    }
    pub fn error(&mut self, s: &str) {
        self.out.push(Out::Error(s.to_string()));
    }
}

/// Context handed to `perform`.
pub struct DspCx<'a> {
    pub w: &'a mut World,
    pub me: ObjId,
    pub n: usize,
    pub msgs: &'a mut Vec<(ObjId, Out)>,
    /// Channel count of each signal inlet / outlet (all 1 unless the object is `Mc::Custom`).
    pub ich: &'a [usize],
    pub och: &'a [usize],
}

impl<'a> DspCx<'a> {
    pub fn out(&mut self, outlet: usize, m: Msg) {
        self.msgs.push((self.me, Out::Outlet(outlet, m)));
    }
}

/// Context handed to constructors.
pub struct NewCx<'a> {
    pub w: &'a mut World,
    pub id: ObjId,
    pub dir: &'a Path,
    pub canvas: CanvasId,
    pub dollar0: f32,
}

pub type Ctor = fn(&[Atom], &mut NewCx) -> Result<Box<dyn Obj>, String>;

struct Info {
    canvas: CanvasId,
    name: Sym,
    sig_in: usize,
    sig_out: usize,
    scalars: Vec<f32>,
    dsp: bool,
}

pub struct Canvas {
    pub parent: Option<CanvasId>,
    pub dir: PathBuf,
    pub name: String,
    pub dollar0: f32,
    pub children: Vec<CanvasId>,
    pub objs: Vec<ObjId>,
    pub alive: bool,
    pub is_abstraction: bool,
    /// objects and child canvases in creation order (the parent's view of the patch)
    pub items: Vec<Item>,
    /// the box's outlet objects, left to right
    pub outlets: Vec<ObjId>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Item {
    Obj(ObjId),
    Canvas(CanvasId),
}

enum InSrc {
    Scalar,
    /// Sample offsets in `outbufs` of the sources summed into this inlet (same channel count).
    Bufs(Vec<usize>),
}

struct Step {
    id: ObjId,
    ins: Vec<InSrc>,
    ich: Vec<usize>,
    och: Vec<usize>,
    out_base: usize,
    /// Total output samples (sum of och * n).
    out_len: usize,
    nout: usize,
    mode: Mc,
    /// A one-channel object fed a multichannel signal: outputs silence.
    skip: bool,
    canvas: CanvasId,
}
impl Step {
    /// Sample offset of outlet `k` in `outbufs`.
    fn out_off(&self, k: usize, n: usize) -> usize {
        self.out_base + self.och[..k].iter().sum::<usize>() * n
    }
}

#[derive(Default)]
struct Chain {
    steps: Vec<Step>,
    outbufs: Vec<f32>,
    scratch: Vec<f32>,
    wrap_in: Vec<f32>,
    wrap_out: Vec<f32>,
    switches: Vec<(ObjId, CanvasId)>,
}

pub struct Engine {
    pub w: World,
    objs: Vec<Option<Box<dyn Obj>>>,
    info: Vec<Info>,
    conns: Vec<Vec<Vec<(ObjId, usize)>>>,
    pub canvases: Vec<Canvas>,
    chain: Chain,
    depth: usize,
    tickers: Vec<ObjId>,
    pub registry: HashMap<&'static str, Ctor>,
    dsp_msgs: Vec<(ObjId, Out)>,
}

const MAX_DEPTH: usize = 1000;

impl Engine {
    pub fn new(sr: f64, nin: usize, nout: usize) -> Engine {
        let mut e = Engine {
            w: World::new(sr, nin, nout),
            objs: vec![],
            info: vec![],
            conns: vec![],
            canvases: vec![],
            chain: Chain::default(),
            depth: 0,
            tickers: vec![],
            registry: HashMap::new(),
            dsp_msgs: vec![],
        };
        crate::objects::register_all(&mut e.registry);
        e
    }

    pub fn new_canvas(&mut self, parent: Option<CanvasId>, dir: PathBuf, name: &str, dollar0: f32, abs: bool) -> CanvasId {
        let id = self.canvases.len();
        self.canvases.push(Canvas {
            parent,
            dir,
            name: name.to_string(),
            dollar0,
            children: vec![],
            objs: vec![],
            alive: true,
            is_abstraction: abs,
            items: vec![],
            outlets: vec![],
        });
        if let Some(p) = parent {
            self.canvases[p].children.push(id);
            self.canvases[p].items.push(Item::Canvas(id));
        }
        id
    }

    pub fn next_id(&self) -> ObjId {
        self.objs.len()
    }

    /// Create an object from its expanded atoms.  Returns its id (or a placeholder on failure).
    pub fn create(&mut self, canvas: CanvasId, atoms: &[Atom]) -> Result<ObjId, String> {
        let name: Sym = match atoms.first() {
            Some(Atom::S(s)) => s.clone(),
            Some(Atom::F(_)) => sym("float"),
            None => return Err("empty object".into()),
        };
        let args: &[Atom] = if matches!(atoms.first(), Some(Atom::F(_))) { atoms } else { &atoms[1..] };
        let ctor = self
            .registry
            .get(&*name)
            .copied()
            .ok_or_else(|| format!("{}: couldn't create", atoms.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" ")))?;
        let id = self.next_id();
        let dir = self.canvases[canvas].dir.clone();
        let d0 = self.canvases[canvas].dollar0;
        let mut ncx = NewCx { w: &mut self.w, id, dir: &dir, canvas, dollar0: d0 };
        let obj = ctor(args, &mut ncx).map_err(|e| format!("{}: {}", name, e))?;
        Ok(self.add(canvas, name, obj))
    }

    pub fn add(&mut self, canvas: CanvasId, name: Sym, obj: Box<dyn Obj>) -> ObjId {
        let id = self.objs.len();
        let sig_in = obj.sig_inlets();
        let sig_out = obj.sig_outlets();
        let scalars = (0..sig_in).map(|i| obj.sig_init(i)).collect();
        let nout = obj.noutlets();
        let dsp = sig_in + sig_out > 0 || obj.wants_dsp();
        if obj.wants_tick() {
            self.tickers.push(id);
        }
        self.objs.push(Some(obj));
        self.info.push(Info { canvas, name, sig_in, sig_out, scalars, dsp });
        self.conns.push(vec![vec![]; nout]);
        self.canvases[canvas].objs.push(id);
        self.canvases[canvas].items.push(Item::Obj(id));
        if dsp {
            self.w.dsp_dirty = true;
        }
        self.process_pending();
        id
    }

    pub fn ninlets(&self, id: ObjId) -> usize {
        self.objs[id].as_ref().map(|o| o.ninlets()).unwrap_or(0)
    }
    pub fn noutlets(&self, id: ObjId) -> usize {
        self.conns[id].len()
    }
    pub fn name(&self, id: ObjId) -> &str {
        &self.info[id].name
    }

    pub fn connect(&mut self, src: ObjId, outlet: usize, dst: ObjId, inlet: usize) -> Result<(), String> {
        if outlet >= self.noutlets(src) {
            return Err(format!("{} has no outlet {}", self.name(src), outlet));
        }
        if inlet >= self.ninlets(dst) {
            return Err(format!("{} has no inlet {}", self.name(dst), inlet));
        }
        let sig_src = outlet < self.info[src].sig_out;
        let sig_dst = inlet < self.info[dst].sig_in;
        if sig_src && !sig_dst {
            return Err(format!("can't connect signal outlet of {} to control inlet of {}", self.name(src), self.name(dst)));
        }
        if !self.conns[src][outlet].contains(&(dst, inlet)) {
            self.conns[src][outlet].push((dst, inlet));
        }
        if sig_src {
            self.w.dsp_dirty = true;
        }
        Ok(())
    }

    pub fn obj_ref(&self, id: ObjId) -> Option<&dyn Obj> {
        self.objs.get(id).and_then(|o| o.as_deref())
    }
    pub fn obj_canvas(&self, id: ObjId) -> CanvasId {
        self.info[id].canvas
    }
    pub fn is_sig_out(&self, id: ObjId, outlet: usize) -> bool {
        outlet < self.info[id].sig_out
    }
    pub fn is_sig_in(&self, id: ObjId, inlet: usize) -> bool {
        inlet < self.info[id].sig_in
    }

    /// Delete one object and every connection to or from it.
    pub fn delete_obj(&mut self, id: ObjId) {
        let Some(mut o) = self.objs.get_mut(id).and_then(|o| o.take()) else { return };
        o.free(&mut self.w);
        for v in self.w.receivers.values_mut() {
            v.retain(|x| *x != id);
        }
        self.w.receivers.retain(|_, v| !v.is_empty());
        self.conns[id].iter_mut().for_each(|v| v.clear());
        for c in self.conns.iter_mut() {
            for v in c.iter_mut() {
                v.retain(|(t, _)| *t != id);
            }
        }
        self.tickers.retain(|t| *t != id);
        self.w.cord_last.retain(|(o, _), _| *o != id);
        if self.w.tap.is_some_and(|t| t.0 == id) {
            self.w.tap = None;
        }
        let c = self.info[id].canvas;
        self.canvases[c].objs.retain(|x| *x != id);
        self.canvases[c].items.retain(|x| *x != Item::Obj(id));
        self.canvases[c].outlets.retain(|x| *x != id);
        self.w.dsp_dirty = true;
    }

    /// Delete a canvas tree and detach it from its parent.
    pub fn remove_canvas(&mut self, c: CanvasId) {
        self.close_canvas(c);
        if let Some(p) = self.canvases[c].parent {
            self.canvases[p].children.retain(|x| *x != c);
            self.canvases[p].items.retain(|x| *x != Item::Canvas(c));
        }
    }

    pub fn disconnect(&mut self, src: ObjId, outlet: usize, dst: ObjId, inlet: usize) {
        if let Some(v) = self.conns.get_mut(src).and_then(|c| c.get_mut(outlet)) {
            v.retain(|&c| c != (dst, inlet));
            self.w.dsp_dirty = true;
        }
    }

    fn process_pending(&mut self) {
        let cmds = std::mem::take(&mut self.w.pending);
        for c in cmds {
            match c {
                Cmd::Bind(s, id) => self.w.bind(&s, id),
                Cmd::Unbind(s, id) => self.w.unbind(&s, id),
                Cmd::Dsp(on) => self.set_dsp(on),
                Cmd::Quit => self.w.quit = true,
                Cmd::Open(p, args) => {
                    if let Err(e) = crate::patch::open_patch(self, &p, &args) {
                        self.w.error(&e);
                    }
                }
            }
        }
    }

    /// New audio settings while running: sample rate and channel counts.  Logical time
    /// carries on (the sample counter is rescaled) and the DSP chain is rebuilt.
    pub fn set_io(&mut self, sr: f64, nin: usize, nout: usize) {
        let n = self.w.n;
        self.w.samples = (self.w.time * sr / 1000.0).round() as u64;
        self.w.sr = sr;
        self.w.nin = nin;
        self.w.nout = nout;
        self.w.dac = vec![0.0; nout * n];
        self.w.adc = vec![0.0; nin * n];
        self.w.scope.clear();
        self.w.dsp_dirty = true;
    }

    pub fn set_dsp(&mut self, on: bool) {
        if on != self.w.dsp_on {
            self.w.dsp_on = on;
            self.w.dsp_dirty = true;
        }
    }

    // ---------------------------------------------------------------- messages

    /// Deliver a message to an inlet, then dispatch whatever it outputs (depth first).
    pub fn deliver(&mut self, id: ObjId, inlet: usize, m: Msg) {
        let m = m.normalize();
        if inlet < self.info[id].sig_in {
            if let Some(f) = m.as_float() {
                self.info[id].scalars[inlet] = f;
                return;
            }
        }
        if inlet == 0 && m.is("list") && m.args.len() > 1 {
            let spread = self.objs[id].as_ref().map(|o| !o.list_method()).unwrap_or(false);
            if spread {
                let nin = self.ninlets(id);
                for i in (1..m.args.len().min(nin)).rev() {
                    let a = m.args[i].clone();
                    self.deliver(id, i, Msg::list(vec![a]));
                }
                let first = Msg::list(vec![m.args[0].clone()]);
                self.deliver(id, 0, first);
                return;
            }
        }
        self.call(id, |o, cx| o.msg(inlet, &m, cx));
    }

    fn call(&mut self, id: ObjId, f: impl FnOnce(&mut dyn Obj, &mut Cx)) {
        if self.depth >= MAX_DEPTH {
            self.w.error("stack overflow");
            return;
        }
        let mut obj = match self.objs[id].take() {
            Some(o) => o,
            None => return,
        };
        let mut outs = Vec::new();
        {
            let mut cx = Cx { w: &mut self.w, me: id, out: &mut outs };
            f(&mut *obj, &mut cx);
        }
        self.objs[id] = Some(obj);
        if !self.w.pending.is_empty() {
            self.process_pending();
        }
        self.depth += 1;
        self.flush(id, outs);
        self.depth -= 1;
    }

    fn flush(&mut self, id: ObjId, mut outs: Vec<Out>) {
        loop {
            let mut repeat = false;
            for o in outs {
                match o {
                    Out::Outlet(k, m) => {
                        let n = self.conns[id].get(k).map(|v| v.len()).unwrap_or(0);
                        if n > 0 {
                            if let Some(log) = &mut self.w.cord_log {
                                // capped: a busy patch between two frames lights what it lights
                                // Gem chains carry a gemlist every frame: they don't flash
                                if log.len() < 8192 && &*m.sel != "gemlist" {
                                    log.push((id, k));
                                }
                                let t = self.w.time;
                                let ent = self.w.cord_last.entry((id, k)).or_insert_with(|| (m.clone(), t, 0));
                                ent.0 = m.clone();
                                ent.1 = t;
                                ent.2 += 1;
                            }
                        }
                        for j in 0..n {
                            let Some(&(t, i)) = self.conns[id][k].get(j) else { break };
                            self.deliver(t, i, m.clone());
                        }
                    }
                    Out::Send(name, m) => self.send(&name, m),
                    Out::Error(s) => self.w.error(&s),
                    Out::Deliver(t, i, m) => self.deliver(t, i, m),
                    Out::Repeat => {
                        repeat = true;
                        break;
                    }
                }
                if self.w.quit {
                    return;
                }
            }
            if !repeat {
                return;
            }
            let mut obj = match self.objs[id].take() {
                Some(o) => o,
                None => return,
            };
            let mut more = Vec::new();
            {
                let mut cx = Cx { w: &mut self.w, me: id, out: &mut more };
                obj.resume(&mut cx);
            }
            self.objs[id] = Some(obj);
            outs = more;
        }
    }

    /// Gem window input (mouse, keys, resize) to [gemmouse] / [gemkeyboard] / [gemkeyname] /
    /// [gemwin], and errors from the renderer to the console.
    fn gem_input(&mut self) {
        for e in std::mem::take(&mut self.w.gem.errors) {
            self.w.error(&e);
        }
        let evs = std::mem::take(&mut self.w.gem.input);
        for ev in evs {
            if let crate::gem::Ev::Dimen(w, h) = ev {
                self.w.gem.real = (w, h);
            }
            let m = ev.to_msg();
            for id in self.w.gem.listeners.clone() {
                self.deliver(id, 0, m.clone());
            }
        }
    }

    /// Send a message to a receive name (like `; name msg` in a message box).
    pub fn send(&mut self, name: &str, m: Msg) {
        let m = m.normalize();
        if name == "pd" {
            self.pd_message(&m);
            return;
        }
        // a [value] name is bound too (Pd's vcommon): it takes floats
        let val = self.w.values.get(name).cloned();
        if let Some(c) = &val {
            if m.is("float") {
                c.set(m.arg_f(0));
            } else {
                self.w.error(&format!("value: no method for '{}'", m.sel));
            }
        }
        let ids = match self.w.receivers.get(name) {
            Some(v) => v.clone(),
            None => {
                if val.is_none() {
                    self.w.error(&format!("{}: no such object ", name));
                }
                return;
            }
        };
        for id in ids {
            self.call(id, |o, cx| o.receive(&m, cx));
        }
    }

    fn pd_message(&mut self, m: &Msg) {
        match &*m.sel {
            "dsp" => self.set_dsp(m.arg_f(0) != 0.0),
            "quit" | "verifyquit" => self.w.quit = true,
            "open" => {
                if let (Some(f), Some(d)) = (m.arg_s(0), m.arg_s(1)) {
                    let p = Path::new(&*d).join(&*f);
                    if let Err(e) = crate::patch::open_patch(self, &p, &[]) {
                        self.w.error(&e);
                    }
                }
            }
            "fast-forward" => {
                let ms = m.arg_f(0) as f64;
                let end = self.w.time + ms;
                while self.w.time < end && !self.w.quit {
                    self.tick();
                }
            }
            "verbose" => self.w.verbose = m.arg_f(0) != 0.0,
            _ => {
                if self.w.verbose {
                    self.w.post(&format!("pd: ignoring '{}'", m));
                }
            }
        }
    }

    /// Run text in Pd syntax (`name msg; name msg;`), as a `;`-message or FUDI input.
    pub fn eval_text(&mut self, text: &str) {
        let atoms = parse_text(text);
        for rec in split_semis(&atoms) {
            let rec = expand(&rec, &[]);
            if rec.is_empty() {
                continue;
            }
            let name = match &rec[0] {
                Atom::S(s) => s.clone(),
                _ => {
                    self.w.error("message must start with a receiver name");
                    continue;
                }
            };
            // commas separate several messages to the same receiver
            for part in rec[1..].split(|a| matches!(a, Atom::S(s) if &**s == ",")) {
                self.send(&name, Msg::from_atoms(part.to_vec()));
            }
        }
    }

    pub fn loadbang(&mut self, canvas: CanvasId) {
        let children = self.canvases[canvas].children.clone();
        for c in children {
            self.loadbang(c);
        }
        let objs = self.canvases[canvas].objs.clone();
        for id in objs {
            self.call(id, |o, cx| o.loadbang(cx));
        }
    }

    /// Delete every object in a canvas tree.
    pub fn close_canvas(&mut self, canvas: CanvasId) {
        let children = self.canvases[canvas].children.clone();
        for c in children {
            self.close_canvas(c);
        }
        let objs = std::mem::take(&mut self.canvases[canvas].objs);
        for id in &objs {
            if let Some(mut o) = self.objs[*id].take() {
                o.free(&mut self.w);
            }
            for v in self.w.receivers.values_mut() {
                v.retain(|x| x != id);
            }
            self.conns[*id].iter_mut().for_each(|v| v.clear());
        }
        for c in self.conns.iter_mut() {
            for v in c.iter_mut() {
                v.retain(|(t, _)| !objs.contains(t));
            }
        }
        self.w.receivers.retain(|_, v| !v.is_empty());
        self.tickers.retain(|t| !objs.contains(t));
        self.w.cord_last.retain(|(id, _), _| !objs.contains(id));
        self.canvases[canvas].alive = false;
        self.w.dsp_dirty = true;
    }

    // ---------------------------------------------------------------- time

    /// Advance one block: run tickers, fire due clocks, compute DSP.
    pub fn tick(&mut self) {
        if !self.w.gem.input.is_empty() || !self.w.gem.errors.is_empty() {
            self.gem_input();
        }
        let tickers = self.tickers.clone();
        for id in tickers {
            self.call(id, |o, cx| o.tick(cx));
        }
        if self.w.ctl_log.is_some() && !self.w.midi_in.is_empty() {
            let evs = std::mem::take(&mut self.w.midi_in);
            for m in &evs {
                if m.first() == Some(&0xf8) {
                    let t = self.w.time;
                    self.w.midi_clock.push_back(t);
                    while self.w.midi_clock.len() > 97 {
                        self.w.midi_clock.pop_front();
                    }
                } else if let Some(t) = midi_text(m) {
                    self.w.ctl_push("MIDI", t);
                }
            }
            self.w.midi_in = evs;
        }
        self.w.midi_in.clear();
        let next_samples = self.w.samples + self.w.n as u64;
        let next_time = next_samples as f64 * 1000.0 / self.w.sr;
        loop {
            let Some(Reverse((OrdF(t), _, id, tag, gen))) = self.w.clocks.peek().copied() else { break };
            if t >= next_time {
                break;
            }
            self.w.clocks.pop();
            if self.w.clock_gen.get(&(id, tag)).copied() != Some(gen) {
                continue;
            }
            self.w.time = t.max(self.w.time);
            self.call(id, |o, cx| o.clock(tag, cx));
            if self.w.quit {
                return;
            }
        }
        self.w.samples = next_samples;
        self.w.time = next_time;
        self.w.ticks += 1;
        if self.w.dsp_on {
            if self.w.dsp_dirty {
                self.build_chain();
            }
            self.run_chain();
            if self.w.tap.is_some() {
                self.capture_tap();
            }
            if self.w.scope_on {
                self.capture_scope();
            }
        } else {
            self.w.dac.iter_mut().for_each(|x| *x = 0.0);
        }
        if self.w.preview.is_some() {
            self.mix_preview();
        }
        self.meter();
    }

    fn meter(&mut self) {
        let (n, nout) = (self.w.n, self.w.nout);
        if self.w.out_peak.len() != nout {
            self.w.out_peak = vec![0.0; nout];
        }
        let fall = (-(n as f64) / self.w.sr / 0.3).exp() as f32;
        for c in 0..nout {
            let blk = self.w.dac.get(c * n..(c + 1) * n).map(|b| b.iter().fold(0f32, |m, x| m.max(x.abs()))).unwrap_or(0.0);
            let p = &mut self.w.out_peak[c];
            *p = blk.max(*p * fall);
        }
    }

    /// Add this block of the auditioned file to the output (linear interpolation, a mono
    /// file on every channel), and let it go at its end.
    fn mix_preview(&mut self) {
        let (n, nout) = (self.w.n, self.w.nout);
        let Some(p) = &mut self.w.preview else { return };
        let frames = p.data.len() / p.ch.max(1);
        for i in 0..n {
            let k = p.pos as usize;
            if k + 1 >= frames {
                self.w.preview = None;
                return;
            }
            let f = (p.pos - k as f64) as f32;
            for c in 0..nout {
                let sc = if p.ch == 1 { 0 } else if c < p.ch { c } else { continue };
                let (a, b) = (p.data[k * p.ch + sc], p.data[(k + 1) * p.ch + sc]);
                self.w.dac[c * n + i] += (a + (b - a) * f) * p.gain;
            }
            p.pos += p.step;
        }
    }

    // ---------------------------------------------------------------- DSP

    /// Append this block's dac~ output to the scope history.
    /// Copy this block of the tapped signal outlet into the tap ring.
    fn capture_tap(&mut self) {
        let Some((id, k)) = self.w.tap else { return };
        let n = self.w.n;
        let Some(step) = self.chain.steps.iter().find(|s| s.id == id && k < s.nout) else { return };
        let base = step.out_off(k, n);
        let len = self.w.tap_buf.len();
        for i in 0..n {
            let v = self.chain.outbufs.get(base + i).copied().unwrap_or(0.0);
            self.w.tap_buf[(self.w.tap_pos + i) % len] = v;
        }
        self.w.tap_pos = (self.w.tap_pos + n) % len;
    }

    fn capture_scope(&mut self) {
        let (n, len, nout) = (self.w.n, self.w.scope_len, self.w.nout);
        if self.w.scope.len() != len * nout {
            self.w.scope = vec![0.0; len * nout];
            self.w.scope_pos = 0;
        }
        let pos = self.w.scope_pos;
        for c in 0..nout {
            for i in 0..n {
                self.w.scope[c * len + (pos + i) % len] = self.w.dac[c * n + i];
            }
        }
        self.w.scope_pos = (pos + n) % len;
    }

    fn canvas_on(&self, mut c: CanvasId, off: &[CanvasId]) -> bool {
        loop {
            if off.contains(&c) {
                return false;
            }
            match self.canvases[c].parent {
                Some(p) => c = p,
                None => return true,
            }
        }
    }

    fn build_chain(&mut self) {
        self.w.dsp_dirty = false;
        let n = self.w.n;
        let nobj = self.objs.len();
        let is_node: Vec<bool> = (0..nobj)
            .map(|i| self.objs[i].is_some() && self.info[i].dsp)
            .collect();
        // count incoming signal connections per node
        let mut nin = vec![0usize; nobj];
        let mut sources: Vec<Vec<Vec<(ObjId, usize)>>> = (0..nobj).map(|i| vec![vec![]; self.info[i].sig_in]).collect();
        for src in 0..nobj {
            if !is_node[src] {
                continue;
            }
            for k in 0..self.info[src].sig_out.min(self.conns[src].len()) {
                for &(dst, inlet) in &self.conns[src][k] {
                    if is_node[dst] && inlet < self.info[dst].sig_in {
                        nin[dst] += 1;
                        sources[dst][inlet].push((src, k));
                    }
                }
            }
        }
        // Pd's sort: every canvas is a DSP context, sorted depth-first starting from the
        // input-less ugens in reverse creation order; a subcanvas is one ugen in its parent.
        let mut order = Vec::new();
        let mut done = vec![false; nobj];
        let roots: Vec<CanvasId> = (0..self.canvases.len()).filter(|&c| self.canvases[c].parent.is_none() && self.canvases[c].alive).collect();
        for r in roots {
            self.sort_context(r, &is_node, &mut order, &mut done);
        }
        let looped: Vec<ObjId> = (0..nobj).filter(|&i| is_node[i] && !done[i]).collect();
        if !looped.is_empty() {
            let names: Vec<&str> = looped.iter().map(|&i| &*self.info[i].name).collect();
            self.w.error(&format!("DSP loop detected (some tilde objects not scheduled): {}", names.join(", ")));
        }
        // channel counts and output buffers, in schedule order (sources come first)
        let mut pos = vec![usize::MAX; nobj];
        for (i, &u) in order.iter().enumerate() {
            pos[u] = i;
        }
        let mut out_at: Vec<Vec<(usize, usize)>> = vec![vec![]; nobj]; // (offset, nchans) per outlet
        let mut total = 0usize;
        let mut steps = Vec::new();
        let (mut max_in, mut max_win, mut max_wout) = (0usize, 0usize, 0usize);
        for &u in &order {
            let mut ins = vec![];
            let mut ich = vec![];
            for srcs in sources[u].iter_mut() {
                srcs.sort_by_key(|&(src, _)| pos[src]);
                let mut acc: Vec<usize> = vec![];
                let mut nch = 1;
                for &(src, k) in srcs.iter() {
                    let Some(&(off, c)) = out_at[src].get(k) else { continue };
                    if !acc.is_empty() && c != nch {
                        self.w.error(&format!("{}: incompatible signal inputs ({}x{} vs. {}x{})", self.info[src].name, c, n, nch, n));
                        acc.clear();
                    }
                    acc.push(off);
                    nch = c;
                }
                ich.push(nch);
                ins.push(if acc.is_empty() { InSrc::Scalar } else { InSrc::Bufs(acc) });
            }
            let nout = self.info[u].sig_out;
            let obj = self.objs[u].as_ref().unwrap();
            let mode = obj.mc();
            let multi = ich.iter().any(|&c| c != 1);
            let skip = mode == Mc::No && multi;
            if skip {
                self.w.error(&format!("object {} can't take multichannel inputs", self.info[u].name));
            }
            let mut och = match mode {
                Mc::Custom => obj.out_chans(&ich, &self.w),
                Mc::Wrap => vec![ich.iter().copied().max().unwrap_or(1); nout],
                Mc::No => vec![1; nout],
            };
            och.resize(nout, 1);
            och.iter_mut().for_each(|c| *c = (*c).max(1));
            let base = total;
            let mut off = base;
            for &c in &och {
                out_at[u].push((off, c));
                off += c * n;
            }
            total = off;
            max_in = max_in.max(ich.iter().sum::<usize>());
            if mode == Mc::Wrap {
                max_win = max_win.max(ich.len());
                max_wout = max_wout.max(nout);
            }
            steps.push(Step { id: u, ins, ich, och, out_base: base, out_len: off - base, nout, mode, skip, canvas: self.info[u].canvas });
        }
        let mut switches = Vec::new();
        for i in 0..nobj {
            if let Some(o) = &self.objs[i] {
                if o.switch_state().is_some() {
                    switches.push((i, self.info[i].canvas));
                }
            }
        }
        self.chain = Chain {
            steps,
            outbufs: vec![0.0; total],
            scratch: vec![0.0; max_in * n],
            wrap_in: vec![0.0; max_win * n],
            wrap_out: vec![0.0; max_wout * n],
            switches,
        };
        for &u in &order {
            if let Some(o) = self.objs[u].as_mut() {
                o.dsp_start(&mut self.w);
            }
        }
    }

    /// Which item of canvas `c` contains object `id` (None if it is outside `c`).
    fn rep(&self, id: ObjId, c: CanvasId) -> Option<Item> {
        let mut cur = self.info[id].canvas;
        if cur == c {
            return Some(Item::Obj(id));
        }
        loop {
            let p = self.canvases[cur].parent?;
            if p == c {
                return Some(Item::Canvas(cur));
            }
            cur = p;
        }
    }

    /// Signal edges leaving an item, per outlet, in Pd's visiting order.
    fn item_edges(&self, it: Item, c: CanvasId, is_node: &[bool]) -> Vec<Item> {
        let srcs: Vec<ObjId> = match it {
            Item::Obj(id) => vec![id],
            Item::Canvas(cc) => self.canvases[cc].outlets.clone(),
        };
        let mut v = vec![];
        for src in srcs {
            if !is_node[src] {
                continue;
            }
            for k in 0..self.info[src].sig_out.min(self.conns[src].len()) {
                // ugen_connect prepends, so connections are visited newest first
                for &(dst, inlet) in self.conns[src][k].iter().rev() {
                    if !is_node[dst] || inlet >= self.info[dst].sig_in {
                        continue;
                    }
                    match self.rep(dst, c) {
                        Some(t) if t != it => v.push(t),
                        _ => {}
                    }
                }
            }
        }
        v
    }

    fn sort_context(&self, c: CanvasId, is_node: &[bool], order: &mut Vec<ObjId>, done: &mut Vec<bool>) {
        let items: Vec<Item> = self.canvases[c]
            .items
            .iter()
            .rev()
            .copied()
            .filter(|it| match it {
                Item::Obj(id) => is_node[*id],
                Item::Canvas(cc) => self.canvases[*cc].alive,
            })
            .collect();
        let idx = |it: Item| items.iter().position(|x| *x == it);
        let edges: Vec<Vec<Item>> = items.iter().map(|&it| self.item_edges(it, c, is_node)).collect();
        let mut nconnect = vec![0usize; items.len()];
        for e in &edges {
            for t in e {
                if let Some(i) = idx(*t) {
                    nconnect[i] += 1;
                }
            }
        }
        let mut ngot = vec![0usize; items.len()];
        let mut idone = vec![false; items.len()];
        fn doit(
            e: &Engine,
            c: CanvasId,
            i: usize,
            items: &[Item],
            edges: &[Vec<Item>],
            nconnect: &[usize],
            ngot: &mut [usize],
            idone: &mut [bool],
            is_node: &[bool],
            order: &mut Vec<ObjId>,
            done: &mut Vec<bool>,
        ) {
            idone[i] = true;
            match items[i] {
                Item::Obj(id) => {
                    done[id] = true;
                    order.push(id);
                }
                Item::Canvas(cc) => e.sort_context(cc, is_node, order, done),
            }
            for t in &edges[i] {
                if let Some(j) = items.iter().position(|x| x == t) {
                    ngot[j] += 1;
                    if ngot[j] == nconnect[j] && !idone[j] {
                        doit(e, c, j, items, edges, nconnect, ngot, idone, is_node, order, done);
                    }
                }
            }
        }
        for i in 0..items.len() {
            if idone[i] || nconnect[i] > 0 {
                continue;
            }
            doit(self, c, i, &items, &edges, &nconnect, &mut ngot, &mut idone, is_node, order, done);
        }
    }

    fn run_chain(&mut self) {
        let n = self.w.n;
        self.w.dac.iter_mut().for_each(|x| *x = 0.0);
        let off: Vec<CanvasId> = self
            .chain
            .switches
            .iter()
            .filter(|(id, _)| self.objs[*id].as_ref().and_then(|o| o.switch_state()) == Some(false))
            .map(|&(_, c)| c)
            .collect();
        let mut msgs = std::mem::take(&mut self.dsp_msgs);
        let nsteps = self.chain.steps.len();
        for si in 0..nsteps {
            let step = &self.chain.steps[si];
            let id = step.id;
            if (!off.is_empty() && !self.canvas_on(step.canvas, &off)) || step.skip {
                let (base, len) = (step.out_base, step.out_len);
                self.chain.outbufs[base..base + len].iter_mut().for_each(|x| *x = 0.0);
                continue;
            }
            let Chain { steps, outbufs, scratch, wrap_in, wrap_out, .. } = &mut self.chain;
            let step = &steps[si];
            let mut at = 0;
            for (i, src) in step.ins.iter().enumerate() {
                let len = step.ich[i] * n;
                let dst = &mut scratch[at..at + len];
                at += len;
                match src {
                    InSrc::Scalar => dst.fill(self.info[id].scalars[i]),
                    InSrc::Bufs(b) => {
                        dst.copy_from_slice(&outbufs[b[0]..b[0] + len]);
                        for &bi in &b[1..] {
                            for (d, s) in dst.iter_mut().zip(&outbufs[bi..bi + len]) {
                                *d += *s;
                            }
                        }
                    }
                }
            }
            let (base, len) = (step.out_base, step.out_len);
            let Some(obj) = self.objs[id].as_mut() else { continue };
            let nch = step.och.first().copied().unwrap_or(1);
            if step.mode == Mc::Wrap && step.ich.iter().any(|&c| c > 1) {
                // run once per channel; inlet i's channel c is c % ich[i]
                let (nin, nout) = (step.ich.len(), step.nout);
                let ones = [1usize; 16];
                for c in 0..nch {
                    let mut at = 0;
                    for i in 0..nin {
                        let ci = c % step.ich[i];
                        wrap_in[i * n..(i + 1) * n].copy_from_slice(&scratch[at + ci * n..at + (ci + 1) * n]);
                        at += step.ich[i] * n;
                    }
                    let mut dcx = DspCx { w: &mut self.w, me: id, n, msgs: &mut msgs, ich: &ones[..nin.min(16)], och: &ones[..nout.min(16)] };
                    obj.perform(&wrap_in[..nin * n], &mut wrap_out[..nout * n], &mut dcx);
                    for k in 0..nout {
                        let o = base + (k * nch + c) * n;
                        outbufs[o..o + n].copy_from_slice(&wrap_out[k * n..(k + 1) * n]);
                    }
                }
            } else {
                let mut dcx = DspCx { w: &mut self.w, me: id, n, msgs: &mut msgs, ich: &step.ich, och: &step.och };
                obj.perform(&scratch[..at], &mut outbufs[base..base + len], &mut dcx);
            }
        }
        for (id, o) in msgs.drain(..) {
            self.flush(id, vec![o]);
        }
        self.dsp_msgs = msgs;
    }

    // ---------------------------------------------------------------- savestate

    /// [savestate] objects of a canvas, in Pd's order (subpatches but not nested abstractions).
    fn savestates(&self, c: CanvasId, v: &mut Vec<ObjId>) {
        for it in &self.canvases[c].items {
            match *it {
                Item::Obj(id) if self.objs[id].is_some() && &*self.info[id].name == "savestate" => v.push(id),
                Item::Canvas(cc) if self.canvases[cc].alive && !self.canvases[cc].is_abstraction => self.savestates(cc, v),
                _ => {}
            }
        }
    }

    /// `saved` message to an abstraction (from `#A saved ...` in its parent's file).
    pub fn canvas_saved(&mut self, c: CanvasId, args: &[Atom]) {
        let mut v = vec![];
        self.savestates(c, &mut v);
        for id in v {
            let l = args.to_vec();
            self.call(id, move |_, cx| cx.outatoms(0, l));
        }
    }

    /// Ask an abstraction's [savestate] objects for their state (Pd's canvas_statesavers_doit).
    pub fn statesavers(&mut self, c: CanvasId) -> Vec<Vec<Atom>> {
        let mut v = vec![];
        self.savestates(c, &mut v);
        let was = self.w.savestate_buf.replace(vec![]);
        for id in v {
            self.call(id, |_, cx| cx.outb(1));
        }
        std::mem::replace(&mut self.w.savestate_buf, was).unwrap_or_default()
    }

    /// The `#A` records that follow an abstraction (one canvas) or clone (its instances) when saved.
    pub fn state_records(&mut self, insts: &[CanvasId], clone: bool) -> Vec<Vec<Atom>> {
        let saved = |l: Vec<Atom>| {
            let mut r = vec![Atom::S(sym("#A")), Atom::S(sym("saved"))];
            r.extend(l);
            r
        };
        if !clone {
            return insts.first().map(|&c| self.statesavers(c).into_iter().map(saved).collect()).unwrap_or_default();
        }
        let mut out = vec![];
        for (i, &c) in insts.iter().enumerate() {
            let st = self.statesavers(c);
            if !st.is_empty() {
                out.push(vec![Atom::S(sym("#A")), Atom::S(sym("set")), Atom::F(i as f32)]);
                out.extend(st.into_iter().map(saved));
            }
        }
        if !out.is_empty() {
            out.push(vec![Atom::S(sym("#A")), Atom::S(sym("set")), Atom::F(insts.len() as f32 - 1.0)]);
        }
        out
    }
}

/// A MIDI message as monitor text ("ch 1  note 60  vel 100"); None for active sensing.
pub fn midi_text(m: &[u8]) -> Option<String> {
    let st = *m.first()?;
    let d = |k: usize| m.get(k).copied().unwrap_or(0) as i32;
    let ch = (st & 15) + 1;
    Some(match st & 0xf0 {
        0x80 => format!("ch {:<2} note off {:>3}  vel {}", ch, d(1), d(2)),
        0x90 if d(2) == 0 => format!("ch {:<2} note off {:>3}", ch, d(1)),
        0x90 => format!("ch {:<2} note {:>3}  vel {}", ch, d(1), d(2)),
        0xa0 => format!("ch {:<2} poly at {:>3}  {}", ch, d(1), d(2)),
        0xb0 => format!("ch {:<2} cc {:>3}  {}", ch, d(1), d(2)),
        0xc0 => format!("ch {:<2} program {}", ch, d(1)),
        0xd0 => format!("ch {:<2} touch {}", ch, d(1)),
        0xe0 => format!("ch {:<2} bend {}", ch, (d(1) | d(2) << 7) - 8192),
        _ => match st {
            0xf0 => format!("sysex {} bytes", m.len()),
            0xfa => "start".into(),
            0xfb => "continue".into(),
            0xfc => "stop".into(),
            0xf2 => format!("song position {}", d(1) | d(2) << 7),
            0xfe => return None,
            _ => m.iter().map(|b| format!("{:02x}", b)).collect::<Vec<_>>().join(" "),
        },
    })
}
