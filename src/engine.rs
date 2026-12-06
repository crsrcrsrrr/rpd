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
    /// [block~] / [switch~]: its block size, overlap, resampling and on/off.
    fn block_state(&self) -> Option<Rc<RefCell<BlockState>>> {
        None
    }
    /// Needs `perform` every block even without signal inlets/outlets (e.g. [bang~]).
    fn wants_dsp(&self) -> bool {
        false
    }
    /// true: takes "pointer" messages itself; otherwise a pointer arrives as a one-atom list
    /// (Pd's pd_defaultpointer).
    fn pointer_method(&self) -> bool {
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
    /// The text buffer of [text define], [qlist] and [textfile] (for the editor's text dock).
    fn text_buf(&self) -> Option<crate::objects::text::Text> {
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

/// Console lines, each with the object it came from (errors raised by an object).
pub static CONSOLE: std::sync::Mutex<Option<Vec<(String, Option<ObjId>)>>> = std::sync::Mutex::new(None);

fn console_push(s: String, src: Option<ObjId>) {
    if let Some(v) = CONSOLE.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        v.push((s, src));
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
    /// data structures: templates, scalars per canvas, canvas bind names
    pub ds: crate::ds::Ds,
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
    /// `pd compatibility` level (Pd's pd_compatibilitylevel: 43 for 0.43; default "latest")
    pub compat: i32,
    /// the object being run (its errors point to it)
    pub err_src: Option<ObjId>,
    /// DSP ticks so far (Pd's u_phase: where reblocked subpatches are in their period)
    pub dsp_phase: u64,
    /// [switch~] objects banged: run their subpatch's DSP once
    pub switch_bang: Vec<ObjId>,
    /// ms the scheduler still runs ahead of real time (`pd fast-forward`)
    pub fast_forward: f64,
    /// `pd set-tracing` state
    pub tracing: bool,
    /// how many "file format newer" warnings `pd version` has posted
    pub version_warned: u32,
    /// something the editor should open (`pd audio-properties` -> "io")
    pub gui_request: Option<String>,
    /// the editor is running (it opens patches asked for by `pd open` / `pd menunew`)
    pub gui: bool,
    /// patches for the editor to open: (path, new and empty)
    pub gui_open: Vec<(PathBuf, bool)>,
    /// a text object asked for its editor (`click`: true) or to close it (`close`: false)
    pub text_edit: Vec<(ObjId, bool)>,
    pub pending: Vec<Cmd>,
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
    /// the editor is recording: output, 2 channels interleaved, taken by the editor
    pub rec: Option<Vec<f32>>,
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
            ds: Default::default(),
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
            compat: 100000,
            err_src: None,
            dsp_phase: 0,
            switch_bang: vec![],
            fast_forward: 0.0,
            tracing: false,
            version_warned: 0,
            gui_request: None,
            gui: false,
            gui_open: vec![],
            text_edit: vec![],
            pending: vec![],
            verbose: false,
            next_dollar0: 1000,
            no_loadbang: false,
            scope: vec![],
            scope_len: 4096,
            scope_pos: 0,
            scope_on: false,
            out_peak: vec![],
            rec: None,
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
        console_push(s.to_string(), None);
    }
    pub fn error(&self, s: &str) {
        eprintln!("error: {}", s);
        console_push(format!("error: {}", s), self.err_src);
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

/// A [block~] / [switch~]'s settings and run state (Pd's t_block).
#[derive(Default)]
pub struct BlockState {
    pub calcsize: i64,
    pub overlap: i64,
    pub up: i64,
    pub down: i64,
    pub offset: i64,
    /// a switch~ (off until switched on; bang runs it once)
    pub switched: bool,
    pub on: bool,
    // set when the DSP chain is built, stepped as it runs
    pub period: i64,
    pub frequency: i64,
    pub phase: i64,
    pub count: i64,
    pub reblock: bool,
}

impl BlockState {
    /// Pd's block_set: block size (0: the parent's), overlap, up/downsampling, offset.
    pub fn set(&mut self, calcsize: f32, overlap: f32, up: f32, offset: f32, w: &mut World) {
        let mut calcsize = calcsize as i64;
        let mut overlap = overlap as i64;
        let mut offset = offset as i64;
        if overlap < 1 {
            overlap = 1;
        }
        if calcsize < 0 {
            calcsize = 0;
        }
        let (mut upsample, mut downsample) = if up <= 0.0 {
            (1, 1)
        } else if up >= 1.0 {
            (up as i64, 1)
        } else {
            (1, (1.0 / up) as i64)
        };
        let pow2 = |x: i64| x > 0 && x & (x - 1) == 0;
        if !pow2(overlap) {
            w.error("block~: overlap not a power of 2");
            overlap = 1;
        }
        if !pow2(downsample) {
            w.error("block~: downsampling not a power of 2");
            downsample = 1;
        }
        if !pow2(upsample) {
            w.error("block~: upsampling not a power of 2");
            upsample = 1;
        }
        if offset > calcsize {
            offset = if calcsize > 0 { offset % calcsize } else { 0 };
        } else if offset < 0 {
            offset = 0;
        }
        self.calcsize = calcsize;
        self.overlap = overlap;
        self.up = upsample;
        self.down = downsample;
        self.offset = offset;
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

/// What running a step does: perform the object, or (inlet~ / outlet~ of a reblocked
/// subpatch) read from / overlap-add into its ring buffer.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Normal,
    VinRead(usize),
    VoutWrite(usize),
}

/// The DSP program (Pd's DSP chain): steps, and the code around reblocked / switched
/// subpatches.
#[derive(Clone, Copy)]
enum Op {
    Run(usize),
    /// inlet~ of a reblocked subpatch: copy the parent's signal into its buffer
    VinProlog(usize),
    /// block~ / switch~: skip the subpatch (off, or not its turn) or start its period
    Prolog(usize),
    /// back to the body while the subpatch runs more than once per parent block
    Epilog(usize),
    /// outlet~ of a reblocked subpatch: its buffer out to the parent
    VoutEpilog(usize),
    /// outlet~ of a switched-off (not reblocked) subpatch: silence
    Zero(usize),
}

/// The DSP order with subpatch boundaries.
#[derive(Clone, Copy, PartialEq)]
enum Ent {
    Obj(ObjId),
    Enter(CanvasId),
    Leave(CanvasId),
}

struct BlockCtx {
    st: Rc<RefCell<BlockState>>,
    reblock: bool,
    /// the op after the prolog, after the epilog, after the outlet epilogs
    body: usize,
    blockend: usize,
    after: usize,
}

/// The buffer of an inlet~ / outlet~ in a reblocked subpatch (Pd's reblocker).
struct Ring {
    step: usize,
    ctx: usize,
    bufs: Vec<Vec<f32>>,
    len: usize,
    hop: usize,
    write: usize,
    read: usize,
    /// the subpatch's block; the parent's; the parent's at the subpatch's rate
    n: usize,
    parent_n: usize,
    re_n: usize,
    method: i32,
    /// linear upsampling's last sample, per channel
    lin: Vec<f32>,
    tmp: Vec<f32>,
}

/// Resample `inp` to `out`'s length (Pd's d_resample.c): down by taking every nth sample,
/// up by `method` 0 zero padding, 1 sample and hold, 2 linear interpolation.
fn resample(inp: &[f32], out: &mut [f32], method: i32, lin_a: &mut f32) {
    let (ni, no) = (inp.len(), out.len());
    if ni == 0 || no == 0 {
        return;
    }
    if ni == no {
        out.copy_from_slice(inp);
    } else if ni > no {
        let d = ni / no;
        for k in 0..no {
            out[k] = inp[k * d];
        }
    } else {
        let up = no / ni;
        match method {
            1 => {
                for k in 0..ni {
                    out[k * up..(k + 1) * up].fill(inp[k]);
                }
            }
            2 => {
                let (mut a, mut b) = (*lin_a, inp[0]);
                for (n, o) in out.iter_mut().enumerate() {
                    let findex = (n + 1) as f32 / up as f32;
                    let index = findex as usize;
                    let mut frac = findex - index as f32;
                    if frac == 0.0 {
                        frac = 1.0;
                    }
                    *o = frac * b + (1.0 - frac) * a;
                    if index < ni {
                        b = inp[index];
                    }
                    if index > 0 {
                        a = inp[(index - 1).min(ni - 1)];
                    }
                }
                *lin_a = a;
            }
            _ => {
                out.fill(0.0);
                for k in 0..ni {
                    out[k * up] = inp[k];
                }
            }
        }
    }
}

struct Step {
    id: ObjId,
    /// samples per channel coming in, going out (they differ only for the iolets of a
    /// reblocked subpatch); the block size and rate the object runs at
    n_in: usize,
    n_out: usize,
    n: usize,
    sr: f64,
    role: Role,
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
    fn out_off(&self, k: usize) -> usize {
        self.out_base + self.och[..k].iter().sum::<usize>() * self.n_out
    }
}

#[derive(Default)]
struct Chain {
    steps: Vec<Step>,
    outbufs: Vec<f32>,
    scratch: Vec<f32>,
    wrap_in: Vec<f32>,
    wrap_out: Vec<f32>,
    ops: Vec<Op>,
    ctxs: Vec<BlockCtx>,
    rings: Vec<Ring>,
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
        self.w.ds.name_canvas(id, None, name);
        id
    }

    /// Rename a canvas (it is bound as "pd-<name>", like Pd's canvas_rename).
    pub fn rename_canvas(&mut self, c: CanvasId, name: String) {
        let old = std::mem::replace(&mut self.canvases[c].name, name);
        let new = self.canvases[c].name.clone();
        self.w.ds.name_canvas(c, Some(&old), &new);
    }

    pub fn next_id(&self) -> ObjId {
        self.objs.len()
    }

    /// Create an object from its expanded atoms.  Returns its id (or a placeholder on failure).
    pub fn create(&mut self, canvas: CanvasId, atoms: &[Atom]) -> Result<ObjId, String> {
        let name: Sym = match atoms.first() {
            Some(Atom::S(s)) => s.clone(),
            Some(Atom::F(_)) => sym("float"),
            Some(Atom::P(_)) | None => return Err("empty object".into()),
        };
        let args: &[Atom] = if matches!(atoms.first(), Some(Atom::F(_))) { atoms } else { &atoms[1..] };
        let ctor = self.registry.get(&*name).copied();
        let id = self.next_id();
        let dir = self.canvases[canvas].dir.clone();
        let d0 = self.canvases[canvas].dollar0;
        let mut ncx = NewCx { w: &mut self.w, id, dir: &dir, canvas, dollar0: d0 };
        let made = match ctor {
            Some(ctor) => ctor(args, &mut ncx),
            // a piece (rpd's external), loaded by the patch loader's search
            None => crate::piece::create(&name, args, &mut ncx)
                .ok_or_else(|| format!("{}: couldn't create", atoms.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" ")))?,
        };
        let obj = made.map_err(|e| format!("{}: {}", name, e))?;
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
    /// Box `id`'s outlet table to its object's outlet count now (pieces may change it);
    /// cords from outlets that went away are dropped.  True if it changed.
    pub fn fit_ports(&mut self, id: ObjId) -> bool {
        let Some(n) = self.objs.get(id).and_then(|o| o.as_ref()).map(|o| o.noutlets()) else { return false };
        if self.conns[id].len() == n {
            return false;
        }
        self.conns[id].resize(n, vec![]);
        true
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

    /// The state a piece box keeps in the patch (see PieceObj::save_state); None for other
    /// boxes and pieces with nothing to keep.
    pub fn piece_state(&self, id: ObjId) -> Option<Vec<Atom>> {
        self.obj_ref(id)?.as_any()?.downcast_ref::<crate::piece::PieceObj>()?.save_state()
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
        if m.is("pointer") && !self.objs[id].as_ref().is_some_and(|o| o.pointer_method()) {
            let m = Msg::list(m.args);
            self.call(id, |o, cx| o.msg(inlet, &m, cx));
            return;
        }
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
        let prev = self.w.err_src.replace(id);
        {
            let mut cx = Cx { w: &mut self.w, me: id, out: &mut outs };
            f(&mut *obj, &mut cx);
        }
        self.w.err_src = prev;
        self.objs[id] = Some(obj);
        if !self.w.ds.notes.is_empty() {
            self.ds_notes();
        }
        if !self.w.pending.is_empty() {
            self.process_pending();
        }
        if !self.w.switch_bang.is_empty() {
            for b in std::mem::take(&mut self.w.switch_bang) {
                self.switch_bang(b);
            }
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
                    Out::Error(s) => {
                        let prev = self.w.err_src.replace(id);
                        self.w.error(&s);
                        self.w.err_src = prev;
                    }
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
        // Pd's own receiver; "rpd" is the same thing under rpd's name
        if name == "pd" || name == "rpd" {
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
        // a canvas, bound as "pd-<name>"
        let canvas = if name.starts_with("pd-") { self.w.ds.find_canvas(name) } else { None };
        if let Some(c) = canvas {
            self.canvas_message(c, &m);
        }
        let ids = match self.w.receivers.get(name) {
            Some(v) => v.clone(),
            None => {
                if val.is_none() && canvas.is_none() {
                    self.w.error(&format!("{}: no such object ", name));
                }
                return;
            }
        };
        for id in ids {
            self.call(id, |o, cx| o.receive(&m, cx));
        }
    }

    /// A message to a canvas (`; pd-foo clear`): the data-structure methods of Pd's canvas.
    fn canvas_message(&mut self, c: CanvasId, m: &Msg) {
        self.canvas_method(c, m);
        self.ds_notes();
    }

    fn canvas_method(&mut self, c: CanvasId, m: &Msg) {
        match &*m.sel {
            "clear" => self.w.ds.clear(c),
            "scalar" => {
                let mut errs = vec![];
                self.w.ds.read_scalar(c, &m.args, &mut 0, &mut errs);
                for e in errs {
                    self.w.error(&e);
                }
            }
            "read" | "write" | "mergefile" => {
                let dir = self.canvases[c].dir.clone();
                crate::ds::canvas_file(&mut self.w, &dir, c, m)
            }
            "obj" | "msg" | "floatatom" | "symbolatom" | "text" | "connect" | "disconnect" | "array" | "graph" | "bng" | "toggle" | "tgl" | "hsl"
            | "vsl" | "nbx" | "hradio" | "vradio" | "cnv" | "vu" => {
                self.w.error(&format!("canvas {}: dynamic patching isn't supported by rpd yet", m.sel))
            }
            "dsp" | "vis" | "menu-open" | "editmode" | "dirty" | "loadbang" | "coords" | "donecanvasdialog" | "map" | "pop" | "restore" | "editing" | "mouse" | "mouseup" | "key" | "motion" | "find" | "findagain"
            | "selectall" | "copy" | "paste" | "cut" | "duplicate" | "undo" | "redo" | "tidy" | "goprect" | "setbounds" | "rename" | "declare"
            | "menuarray" | "saveto"
            | "savetofile" | "menusave" | "menusaveas" | "menuclose" | "close" | "width" | "font" | "zoom" => {}
            _ => self.w.error(&format!("canvas: no method for '{}'", m.sel)),
        }
    }

    /// A message to Pd itself (`; pd ...` or `; rpd ...`): Pd 0.57's methods of its "pd"
    /// object (m_glob.c).  Methods that only drive Pd's Tk GUI are accepted and do nothing.
    fn pd_message(&mut self, m: &Msg) {
        match &*m.sel {
            "dsp" => self.set_dsp(m.arg_f(0) != 0.0),
            "quit" | "exit" | "verifyquit" => self.w.quit = true,
            "open" => {
                if let (Some(f), Some(d)) = (m.arg_s(0), m.arg_s(1)) {
                    let p = Path::new(&*d).join(&*f);
                    if self.w.gui {
                        // the editor opens it (so it shows and can be edited)
                        self.w.gui_open.push((p, false));
                    } else if let Err(e) = crate::patch::open_patch(self, &p, &[]) {
                        self.w.error(&e);
                    }
                }
            }
            "menunew" => {
                // a new, empty patch named `name` in `dir` (Pd: "Untitled-1" from File/New)
                let name = m.arg_s(0).map(|s| s.to_string()).unwrap_or_else(|| "Untitled".into());
                let dir = m.arg_s(1).map(|s| PathBuf::from(&*s)).unwrap_or_else(|| PathBuf::from("."));
                let name = if name.ends_with(".pd") { name } else { format!("{}.pd", name) };
                let p = dir.join(&name);
                if self.w.gui {
                    self.w.gui_open.push((p, true));
                } else if let Err(e) = crate::patch::open_text(self, &p, "#N canvas 0 50 450 300 12;\n", &[]) {
                    self.w.error(&e);
                }
            }
            // as in Pd, the scheduler then runs that many ms without waiting for real time
            // (time doesn't move within this message)
            "fast-forward" => self.w.fast_forward = m.arg_f(0) as f64,
            "set-tracing" => {
                let on = m.arg_f(0) != 0.0;
                if on == self.w.tracing {
                    self.w.post(if on { "pd: tracing already enabled" } else { "pd: tracing already disabled" });
                }
                self.w.tracing = on;
            }
            // Pd's GUI sends this once at startup; from a patch Pd complains
            "init" => self.w.error("consistency check failed: glob_initfromgui"),
            "key" => self.pd_key(&m.args),
            "version" => {
                // the patch file's format version: warn when it is newer than ours (0.57)
                let f = m.arg_f(0);
                if f > 0.57 + 0.001 {
                    if self.w.version_warned < 1 {
                        self.w.post(&format!("warning: file format ({}) newer than this version ({}) of Pd", crate::atom::fmt_g(f), 0.57));
                    } else if self.w.version_warned < 2 {
                        self.w.post("(... more file format messages suppressed)");
                    }
                    self.w.version_warned += 1;
                }
            }
            "compatibility" => self.w.compat = (0.5 + 100.0 * m.arg_f(0) as f64) as i32,
            "verbose" => self.w.verbose = m.arg_f(0) != 0.0,
            "audiostatus" => {
                let s = format!("audio: {} Hz, {} in, {} out, DSP {}", self.w.sr, self.w.nin, self.w.nout, if self.w.dsp_on { "on" } else { "off" });
                self.w.post(&s);
            }
            "audio-properties" | "midi-properties" | "start-preference-dialog" => self.w.gui_request = Some("io".into()),
            "add-to-path" => {
                if let Some(d) = m.arg_s(0) {
                    let p = PathBuf::from(&*d);
                    if !self.w.paths.contains(&p) {
                        self.w.paths.push(p);
                    }
                }
            }
            // Tk-GUI and system-level methods: nothing to do in rpd
            "ping" | "perf" | "watchdog" | "vis" | "close-subwindows" | "colors" | "zoom-open" | "foo" | "findinstance" | "finderror" | "help-intro" | "plugin-dispatch" | "rescan-audio" | "audio-dialog" | "audio-setapi" | "midi-setapi" | "midi-dialog" | "start-path-dialog" | "path-dialog" | "start-startup-dialog" | "startup-dialog" | "load-preferences" | "save-preferences" | "forget-preferences" => {}
            _ => {
                // Pd's max_default wording (a post, not an error)
                let mut t = format!("pd: unknown message {} ", m.sel);
                for a in &m.args {
                    t.push(' ');
                    t.push_str(&a.to_string());
                }
                self.w.post(&t);
            }
        }
    }

    /// `pd key <down> <key> <shift>` (Pd's canvas_key with no canvas): feeds [key], [keyup]
    /// and [keyname].  The key is a number (character code) or a key name.
    pub fn pd_key(&mut self, av: &[Atom]) {
        if av.len() < 3 {
            return;
        }
        let down = av[0].getf() != 0.0;
        let sym = |s: &str| Atom::S(crate::atom::sym(s));
        let (mut keynum, mut name) = match &av[1] {
            Atom::F(f) => {
                let k = *f as i64;
                let name = match k {
                    8 => "BackSpace".to_string(),
                    9 => "Tab".to_string(),
                    10 => "Return".to_string(),
                    27 => "Escape".to_string(),
                    32 => "Space".to_string(),
                    127 => "Delete".to_string(),
                    _ => char::from_u32(k.max(0) as u32).map(|c| c.to_string()).unwrap_or_default(),
                };
                (k, name)
            }
            Atom::S(s) => (0, s.to_string()),
            Atom::P(_) => (0, String::new()),
        };
        if keynum == '\r' as i64 || name == "Return" {
            keynum = '\n' as i64;
        }
        // Apple key numbers become names
        let apple: &[(i64, &str)] = &[(30, "Up"), (63232, "Up"), (31, "Down"), (63233, "Down"), (28, "Left"), (63234, "Left"), (29, "Right"), (63235, "Right"), (63273, "Home"), (63275, "End"), (63276, "Prior"), (63277, "Next")];
        if let Some((_, n)) = apple.iter().find(|(k, _)| *k == keynum) {
            keynum = 0;
            name = n.to_string();
        } else if (63236..=63247).contains(&keynum) {
            name = format!("F{}", keynum - 63235);
            keynum = 0;
        }
        if down && self.w.receivers.contains_key("#key") {
            self.send("#key", Msg::float(keynum as f32));
        }
        if !down && self.w.receivers.contains_key("#keyup") {
            self.send("#keyup", Msg::float(keynum as f32));
        }
        if self.w.receivers.contains_key("#keyname") {
            self.send("#keyname", Msg::list(vec![Atom::F(if down { 1.0 } else { 0.0 }), sym(&name)]));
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
        // Pd 0.57: each scalar tells its [struct] "new <pointer> 1" at loadbang
        if let Some(gl) = self.w.ds.glists.get(&canvas).cloned() {
            let items = gl.borrow().items.clone();
            for sc in items {
                let t = sc.borrow().tmpl.clone();
                self.w.ds.notify(&t, Msg::new(sym("new"), vec![Atom::P(crate::ds::Gptr::to(&gl, &sc)), Atom::F(1.0)]));
                self.ds_notes();
            }
        }
    }

    /// Send queued data-structure notifications out of their [struct] objects.
    fn ds_notes(&mut self) {
        for (t, m) in std::mem::take(&mut self.w.ds.notes) {
            let Some(&(sid, _)) = self.w.ds.templates.get(&t).and_then(|t| t.structs.first()) else { continue };
            self.depth += 1;
            self.flush(sid, vec![Out::Outlet(0, m)]);
            self.depth -= 1;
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
        self.w.ds.canvas_gone(canvas);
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
        if let Some(r) = &mut self.w.rec {
            // the first two outputs (a mono patch on both); dropped if the editor stalls
            if nout > 0 && r.len() < 10 * 48000 * 2 {
                let b = nout.min(2) - 1;
                for i in 0..n {
                    r.push(self.w.dac.get(i).copied().unwrap_or(0.0));
                    r.push(self.w.dac.get(b * n + i).copied().unwrap_or(0.0));
                }
            }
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
        let base = step.out_off(k);
        // a reblocked subpatch's outlet holds its own block size
        let sn = step.n_out.max(1);
        let len = self.w.tap_buf.len();
        for i in 0..n {
            let v = self.chain.outbufs.get(base + i % sn).copied().unwrap_or(0.0);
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

    fn build_chain(&mut self) {
        self.w.dsp_dirty = false;
        let (sys_n, sys_sr) = (self.w.n, self.w.sr);
        let nobj = self.objs.len();
        let is_node: Vec<bool> = (0..nobj)
            .map(|i| self.objs[i].is_some() && self.info[i].dsp)
            .collect();
        // incoming signal connections per node
        let mut sources: Vec<Vec<Vec<(ObjId, usize)>>> = (0..nobj).map(|i| vec![vec![]; self.info[i].sig_in]).collect();
        for src in 0..nobj {
            if !is_node[src] {
                continue;
            }
            for k in 0..self.info[src].sig_out.min(self.conns[src].len()) {
                for &(dst, inlet) in &self.conns[src][k] {
                    if is_node[dst] && inlet < self.info[dst].sig_in {
                        sources[dst][inlet].push((src, k));
                    }
                }
            }
        }
        // Pd's sort: every canvas is a DSP context, sorted depth-first starting from the
        // input-less ugens in reverse creation order; a subcanvas is one ugen in its parent.
        let mut ents = Vec::new();
        let mut done = vec![false; nobj];
        let roots: Vec<CanvasId> = (0..self.canvases.len()).filter(|&c| self.canvases[c].parent.is_none() && self.canvases[c].alive).collect();
        for r in roots {
            ents.push(Ent::Enter(r));
            self.sort_context(r, &is_node, &mut ents, &mut done);
            ents.push(Ent::Leave(r));
        }
        let looped: Vec<ObjId> = (0..nobj).filter(|&i| is_node[i] && !done[i]).collect();
        if !looped.is_empty() {
            let names: Vec<&str> = looped.iter().map(|&i| &*self.info[i].name).collect();
            self.w.err_src = looped.first().copied();
            self.w.error(&format!("DSP loop detected (some tilde objects not scheduled): {}", names.join(", ")));
            self.w.err_src = None;
        }
        let order: Vec<ObjId> = ents.iter().filter_map(|e| if let Ent::Obj(u) = e { Some(*u) } else { None }).collect();

        // each canvas's block size and rate, from its [block~] / [switch~] (Pd's
        // ugen_done_graph); a canvas without one runs as its parent does
        struct Frame {
            n: usize,
            sr: f64,
            ctx: Option<usize>,
            skip: bool,
        }
        struct CtxInfo {
            canvas: CanvasId,
            st: Rc<RefCell<BlockState>>,
            n: usize,
            parent_n: usize,
            has_parent: bool,
            period: i64,
            frequency: i64,
            phase: i64,
            reblock: bool,
            up: usize,
            down: usize,
        }
        let mut cinfo: Vec<CtxInfo> = vec![];
        let mut ctx_of: HashMap<CanvasId, usize> = HashMap::new();
        let mut obj_n = vec![sys_n; nobj];
        let mut obj_sr = vec![sys_sr; nobj];
        let mut obj_skip = vec![false; nobj];
        let mut stack: Vec<Frame> = vec![];
        for ent in &ents {
            match *ent {
                Ent::Enter(c) => {
                    let (pn, psr, pskip, has_parent) = stack.last().map(|f| (f.n, f.sr, f.skip, true)).unwrap_or((sys_n, sys_sr, false, false));
                    let blks: Vec<ObjId> = self.canvases[c].objs.iter().copied().filter(|&o| self.objs[o].as_ref().is_some_and(|x| x.block_state().is_some())).collect();
                    if blks.len() > 1 {
                        self.w.err_src = Some(blks[1]);
                        self.w.error("conflicting block~ and/or switch~ objects in same window");
                        self.w.err_src = None;
                    }
                    let mut fr = Frame { n: pn, sr: psr, ctx: None, skip: pskip };
                    if let Some(&b) = blks.first() {
                        let st = self.objs[b].as_ref().unwrap().block_state().unwrap();
                        let (calcsize, overlap, up, down, offset, switched) = {
                            let s = st.borrow();
                            (s.calcsize, s.overlap, s.up.max(1), s.down.max(1), s.offset, s.switched)
                        };
                        let pn_i = pn as i64;
                        let calcsize = if calcsize == 0 { pn_i } else { calcsize };
                        let realoverlap = overlap.min(calcsize).max(1);
                        let down = down.min(pn_i);
                        let period = ((calcsize * down) / (pn_i * realoverlap * up)).max(1);
                        let frequency = ((pn_i * realoverlap * up) / (calcsize * down)).max(1);
                        let sr = psr * (realoverlap * up) as f64 / down as f64;
                        // one full period added to keep the phase positive
                        let offset = if offset != 0 { period - (((offset * down) / (pn_i * realoverlap * up)) % period) } else { 0 };
                        let reblock = !has_parent || realoverlap != 1 || calcsize != pn_i || down != 1 || up != 1;
                        let phase = self.w.dsp_phase as i64 + offset;
                        {
                            let mut s = st.borrow_mut();
                            s.frequency = frequency;
                            s.period = period;
                            s.phase = phase & (period - 1);
                            s.reblock = reblock;
                        }
                        let cs = calcsize as usize;
                        let iolets = self.canvases[c].objs.iter().any(|&o| is_node[o] && matches!(&*self.info[o].name, "inlet~" | "outlet~"));
                        let bad = iolets && (if pn > cs { pn % cs } else { cs % pn }) != 0;
                        if bad {
                            self.w.err_src = Some(b);
                            self.w.error(&format!("{}: invalid reblocking from {} to {} detected (canvas was not scheduled)", if switched { "switch~" } else { "block~" }, pn, cs));
                            fr.skip = true;
                        }
                        fr.n = cs;
                        fr.sr = sr;
                        if !bad && (reblock || switched) {
                            ctx_of.insert(c, cinfo.len());
                            fr.ctx = Some(cinfo.len());
                            cinfo.push(CtxInfo { canvas: c, st, n: cs, parent_n: pn, has_parent, period, frequency, phase, reblock, up: up as usize, down: down as usize });
                        }
                    }
                    stack.push(fr);
                }
                Ent::Leave(_) => {
                    stack.pop();
                }
                Ent::Obj(u) => {
                    let f = stack.last().unwrap();
                    obj_n[u] = f.n;
                    obj_sr[u] = f.sr;
                    obj_skip[u] = f.skip;
                }
            }
        }
        // the iolets of a reblocked subpatch take / give the parent's block size
        let mut in_n = obj_n.clone();
        let mut out_n = obj_n.clone();
        let mut iolet_ctx: Vec<Option<usize>> = vec![None; nobj];
        for (ci, c) in cinfo.iter().enumerate() {
            if !c.reblock || !c.has_parent {
                continue;
            }
            for &o in &self.canvases[c.canvas].objs {
                if !is_node[o] {
                    continue;
                }
                match &*self.info[o].name {
                    "inlet~" => {
                        in_n[o] = c.parent_n;
                        iolet_ctx[o] = Some(ci);
                    }
                    "outlet~" => {
                        out_n[o] = c.parent_n;
                        iolet_ctx[o] = Some(ci);
                    }
                    _ => {}
                }
            }
        }
        let resolve_method = |m: i32, w: &World| if m < 0 { if w.compat < 44 { 0 } else { 1 } } else { m };

        // channel counts and output buffers, in schedule order (sources come first)
        let mut pos = vec![usize::MAX; nobj];
        for (i, &u) in order.iter().enumerate() {
            pos[u] = i;
        }
        let mut out_at: Vec<Vec<(usize, usize)>> = vec![vec![]; nobj]; // (offset, nchans) per outlet
        let mut total = 0usize;
        let mut steps = Vec::new();
        let mut rings: Vec<Ring> = vec![];
        let mut step_of = vec![usize::MAX; nobj];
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
                    self.w.err_src = Some(u);
                    if out_n[src] != in_n[u] {
                        self.w.error(&format!("{}: signal block size mismatch ({} vs. {})", self.info[u].name, out_n[src], in_n[u]));
                        continue;
                    }
                    if !acc.is_empty() && c != nch {
                        self.w.error(&format!("{}: incompatible signal inputs ({}x{} vs. {}x{})", self.info[src].name, c, in_n[u], nch, in_n[u]));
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
            self.w.err_src = Some(u);
            if skip {
                self.w.error(&format!("object {} can't take multichannel inputs", self.info[u].name));
            }
            let saved = (self.w.n, self.w.sr);
            self.w.n = obj_n[u];
            self.w.sr = obj_sr[u];
            let mut och = match mode {
                Mc::Custom => obj.out_chans(&ich, &self.w),
                Mc::Wrap => vec![ich.iter().copied().max().unwrap_or(1); nout],
                Mc::No => vec![1; nout],
            };
            (self.w.n, self.w.sr) = saved;
            och.resize(nout, 1);
            och.iter_mut().for_each(|c| *c = (*c).max(1));
            let base = total;
            let mut off = base;
            for &c in &och {
                out_at[u].push((off, c));
                off += c * out_n[u];
            }
            total = off;
            max_in = max_in.max(ich.iter().sum::<usize>() * in_n[u]);
            if mode == Mc::Wrap {
                max_win = max_win.max(ich.len() * in_n[u]);
                max_wout = max_wout.max(nout * out_n[u]);
            }
            let si = steps.len();
            let mut role = Role::Normal;
            if let Some(ci) = iolet_ctx[u] {
                let c = &cinfo[ci];
                let nch = ich.first().copied().unwrap_or(1);
                let re_n = c.parent_n * c.up / c.down;
                let len = re_n.max(c.n);
                let o = self.objs[u].as_ref().unwrap();
                let any = o.as_any();
                let ph = c.phase;
                let period = c.period;
                if &*self.info[u].name == "inlet~" {
                    let m = any.and_then(|a| a.downcast_ref::<crate::objects::control::InletSig>()).map(|x| x.method).unwrap_or(-1);
                    // the prolog counts 0..period-1, one behind, so that after it runs the
                    // write position is in step with the read position
                    let pphase = ((ph + period - 1) % period) as usize;
                    let hop = period as usize * re_n;
                    let write = if pphase != 0 { len.saturating_sub(hop - pphase * re_n) } else { len };
                    role = Role::VinRead(rings.len());
                    rings.push(Ring { step: si, ctx: ci, bufs: vec![vec![0.0; len]; nch], len, hop, write, read: 0, n: c.n, parent_n: c.parent_n, re_n, method: resolve_method(m, &self.w), lin: vec![0.0; nch], tmp: vec![0.0; re_n.max(c.parent_n)] });
                } else {
                    let m = any.and_then(|a| a.downcast_ref::<crate::objects::control::OutletSig>()).map(|x| x.method).unwrap_or(-1);
                    let bigperiod = (c.n / re_n.max(1)).max(1) as i64;
                    let epilogphase = (ph & (bigperiod - 1)) as usize;
                    let blockphase = ((ph + period - 1) & (bigperiod - 1) & (-period)) as usize;
                    let mut write = re_n * blockphase;
                    if write == len {
                        write = 0;
                    }
                    let hop = if period == 1 && c.frequency > 1 { re_n / c.frequency as usize } else { period as usize * re_n };
                    role = Role::VoutWrite(rings.len());
                    rings.push(Ring { step: si, ctx: ci, bufs: vec![vec![0.0; len]; nch], len, hop, write, read: re_n * epilogphase, n: c.n, parent_n: c.parent_n, re_n, method: resolve_method(m, &self.w), lin: vec![0.0; nch], tmp: vec![0.0; re_n.max(c.parent_n)] });
                }
            }
            step_of[u] = si;
            steps.push(Step { id: u, n_in: in_n[u], n_out: out_n[u], n: obj_n[u], sr: obj_sr[u], role, ins, ich, och, out_base: base, out_len: off - base, nout, mode, skip, canvas: self.info[u].canvas });
        }

        // the program: steps, wrapped in prolog / epilog code for block~ / switch~ subpatches
        let mut ops = vec![];
        let mut ctxs: Vec<BlockCtx> = cinfo.iter().map(|c| BlockCtx { st: c.st.clone(), reblock: c.reblock, body: 0, blockend: 0, after: 0 }).collect();
        for ent in &ents {
            match *ent {
                Ent::Enter(c) => {
                    if let Some(&ci) = ctx_of.get(&c) {
                        for (ri, r) in rings.iter().enumerate() {
                            if r.ctx == ci && matches!(steps[r.step].role, Role::VinRead(_)) {
                                ops.push(Op::VinProlog(ri));
                            }
                        }
                        ops.push(Op::Prolog(ci));
                        ctxs[ci].body = ops.len();
                    }
                }
                Ent::Obj(u) => {
                    if !obj_skip[u] && step_of[u] != usize::MAX {
                        ops.push(Op::Run(step_of[u]));
                    }
                }
                Ent::Leave(c) => {
                    if let Some(&ci) = ctx_of.get(&c) {
                        ops.push(Op::Epilog(ci));
                        ctxs[ci].blockend = ops.len();
                        if cinfo[ci].reblock {
                            for (ri, r) in rings.iter().enumerate() {
                                if r.ctx == ci && matches!(steps[r.step].role, Role::VoutWrite(_)) {
                                    ops.push(Op::VoutEpilog(ri));
                                }
                            }
                        } else {
                            for &o in &self.canvases[c].objs {
                                if is_node[o] && &*self.info[o].name == "outlet~" && step_of[o] != usize::MAX {
                                    ops.push(Op::Zero(step_of[o]));
                                }
                            }
                        }
                        ctxs[ci].after = ops.len();
                    }
                }
            }
        }
        let max_ring = rings.iter().map(|r| r.parent_n.max(r.n)).max().unwrap_or(0);
        self.chain = Chain {
            steps,
            outbufs: vec![0.0; total],
            scratch: vec![0.0; max_in.max(max_ring * 64)],
            wrap_in: vec![0.0; max_win],
            wrap_out: vec![0.0; max_wout],
            ops,
            ctxs,
            rings,
        };
        for &u in &order {
            let saved = (self.w.n, self.w.sr);
            self.w.n = obj_n[u];
            self.w.sr = obj_sr[u];
            self.w.err_src = Some(u);
            if let Some(o) = self.objs[u].as_mut() {
                o.dsp_start(&mut self.w);
            }
            (self.w.n, self.w.sr) = saved;
        }
        self.w.err_src = None;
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

    fn sort_context(&self, c: CanvasId, is_node: &[bool], order: &mut Vec<Ent>, done: &mut Vec<bool>) {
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
            order: &mut Vec<Ent>,
            done: &mut Vec<bool>,
        ) {
            idone[i] = true;
            match items[i] {
                Item::Obj(id) => {
                    done[id] = true;
                    order.push(Ent::Obj(id));
                }
                Item::Canvas(cc) => {
                    order.push(Ent::Enter(cc));
                    e.sort_context(cc, is_node, order, done);
                    order.push(Ent::Leave(cc));
                }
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
        self.w.dac.iter_mut().for_each(|x| *x = 0.0);
        self.run_ops(0, None);
        self.w.dsp_phase += 1;
    }

    /// Run the DSP program from op `start`.  `once`: a banged switch~'s subpatch, run once
    /// (it stops at that subpatch's epilog).
    fn run_ops(&mut self, start: usize, once: Option<usize>) {
        let saved = (self.w.n, self.w.sr);
        let prev_src = self.w.err_src;
        let mut msgs = std::mem::take(&mut self.dsp_msgs);
        let mut pc = start;
        while pc < self.chain.ops.len() {
            match self.chain.ops[pc] {
                Op::Run(si) => {
                    self.run_step(si, &mut msgs);
                    pc += 1;
                }
                Op::Prolog(ci) => {
                    let c = &self.chain.ctxs[ci];
                    let mut s = c.st.borrow_mut();
                    if !s.on {
                        pc = c.blockend;
                    } else if s.phase != 0 {
                        // not this block's turn
                        s.phase += 1;
                        if s.phase == s.period {
                            s.phase = 0;
                        }
                        pc = c.blockend;
                    } else {
                        s.count = s.frequency;
                        s.phase = if s.period > 1 { 1 } else { 0 };
                        pc += 1;
                    }
                }
                Op::Epilog(ci) => {
                    if once == Some(ci) {
                        break;
                    }
                    let c = &self.chain.ctxs[ci];
                    if !c.reblock {
                        pc = c.after;
                    } else {
                        let mut s = c.st.borrow_mut();
                        s.count -= 1;
                        pc = if s.count > 0 { c.body } else { pc + 1 };
                    }
                }
                Op::VinProlog(ri) => {
                    self.vin_prolog(ri);
                    pc += 1;
                }
                Op::VoutEpilog(ri) => {
                    self.vout_epilog(ri);
                    pc += 1;
                }
                Op::Zero(si) => {
                    let st = &self.chain.steps[si];
                    let (b, l) = (st.out_base, st.out_len);
                    self.chain.outbufs[b..b + l].fill(0.0);
                    pc += 1;
                }
            }
        }
        (self.w.n, self.w.sr) = saved;
        self.w.err_src = prev_src;
        for (id, o) in msgs.drain(..) {
            self.flush(id, vec![o]);
        }
        self.dsp_msgs = msgs;
    }

    /// Sum a step's signal inputs into `scratch` (n_in samples a channel).  Returns the length.
    fn gather(&mut self, si: usize) -> usize {
        let Chain { steps, outbufs, scratch, .. } = &mut self.chain;
        let step = &steps[si];
        let n = step.n_in;
        let mut at = 0;
        for (i, src) in step.ins.iter().enumerate() {
            let len = step.ich[i] * n;
            let dst = &mut scratch[at..at + len];
            at += len;
            match src {
                InSrc::Scalar => dst.fill(self.info[step.id].scalars[i]),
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
        at
    }

    fn run_step(&mut self, si: usize, msgs: &mut Vec<(ObjId, Out)>) {
        let step = &self.chain.steps[si];
        let id = step.id;
        if step.skip {
            let (base, len) = (step.out_base, step.out_len);
            self.chain.outbufs[base..base + len].fill(0.0);
            return;
        }
        // objects see their own subpatch's block size and sample rate
        self.w.n = step.n;
        self.w.sr = step.sr;
        self.w.err_src = Some(id);
        match step.role {
            Role::VinRead(ri) => {
                let Chain { steps, outbufs, rings, .. } = &mut self.chain;
                let step = &steps[si];
                let r = &mut rings[ri];
                let n = r.n;
                for (ch, buf) in r.bufs.iter().enumerate() {
                    let o = step.out_base + ch * n;
                    if o + n > outbufs.len() {
                        break;
                    }
                    for k in 0..n {
                        outbufs[o + k] = buf[(r.read + k) % r.len];
                    }
                }
                r.read += n;
                if r.read >= r.len {
                    r.read = 0;
                }
                return;
            }
            Role::VoutWrite(ri) => {
                self.gather(si);
                let Chain { scratch, rings, .. } = &mut self.chain;
                let r = &mut rings[ri];
                let n = r.n;
                let w0 = r.write;
                for (ch, buf) in r.bufs.iter_mut().enumerate() {
                    for k in 0..n {
                        buf[(w0 + k) % r.len] += scratch[ch * n + k];
                    }
                }
                r.write += r.hop;
                if r.write >= r.len {
                    r.write = 0;
                }
                return;
            }
            Role::Normal => {}
        }
        let at = self.gather(si);
        let Chain { steps, outbufs, scratch, wrap_in, wrap_out, .. } = &mut self.chain;
        let step = &steps[si];
        let n = step.n;
        let (base, len) = (step.out_base, step.out_len);
        let Some(obj) = self.objs[id].as_mut() else { return };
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
                let mut dcx = DspCx { w: &mut self.w, me: id, n, msgs, ich: &ones[..nin.min(16)], och: &ones[..nout.min(16)] };
                obj.perform(&wrap_in[..nin * n], &mut wrap_out[..nout * n], &mut dcx);
                for k in 0..nout {
                    let o = base + (k * nch + c) * n;
                    outbufs[o..o + n].copy_from_slice(&wrap_out[k * n..(k + 1) * n]);
                }
            }
        } else {
            let mut dcx = DspCx { w: &mut self.w, me: id, n, msgs, ich: &step.ich, och: &step.och };
            obj.perform(&scratch[..at], &mut outbufs[base..base + len], &mut dcx);
        }
    }

    /// inlet~ of a reblocked subpatch, at the parent's rate: the parent's block (resampled to
    /// the subpatch's rate) into the buffer (Pd's vinlet_doprolog).
    fn vin_prolog(&mut self, ri: usize) {
        let si = self.chain.rings[ri].step;
        self.gather(si);
        let Chain { scratch, rings, .. } = &mut self.chain;
        let r = &mut rings[ri];
        let (pn, re_n) = (r.parent_n, r.re_n);
        let mut w0 = r.write;
        if w0 >= r.len {
            let hop = r.hop.min(r.len);
            for buf in r.bufs.iter_mut() {
                buf.copy_within(hop..r.len, 0);
            }
            w0 = r.len - hop;
        }
        for (ch, buf) in r.bufs.iter_mut().enumerate() {
            let src = &scratch[ch * pn..(ch + 1) * pn];
            let tmp = &mut r.tmp[..re_n];
            resample(src, tmp, r.method, &mut r.lin[ch]);
            for k in 0..re_n {
                if w0 + k < r.len {
                    buf[w0 + k] = tmp[k];
                }
            }
        }
        r.write = w0 + re_n;
    }

    /// outlet~ of a reblocked subpatch, at the parent's rate: a block out of the buffer
    /// (zeroing what it takes), resampled to the parent's rate (Pd's voutlet_doepilog).
    fn vout_epilog(&mut self, ri: usize) {
        let Chain { steps, outbufs, rings, .. } = &mut self.chain;
        let r = &mut rings[ri];
        let step = &steps[r.step];
        let (pn, re_n) = (r.parent_n, r.re_n);
        if r.read >= r.len {
            r.read = 0;
        }
        let r0 = r.read;
        for (ch, buf) in r.bufs.iter_mut().enumerate() {
            let tmp = &mut r.tmp[..re_n];
            for k in 0..re_n {
                let i = (r0 + k) % r.len;
                tmp[k] = buf[i];
                buf[i] = 0.0;
            }
            let o = step.out_base + ch * pn;
            if o + pn <= outbufs.len() {
                resample(tmp, &mut outbufs[o..o + pn], r.method, &mut r.lin[ch]);
            }
        }
        r.read = r0 + re_n;
    }

    /// A [switch~] that is off was banged: run its subpatch's DSP once (Pd's block_bang).
    fn switch_bang(&mut self, id: ObjId) {
        if self.w.dsp_dirty && self.w.dsp_on {
            self.build_chain();
        }
        let Some(st) = self.objs[id].as_ref().and_then(|o| o.block_state()) else { return };
        let Some(ci) = self.chain.ctxs.iter().position(|c| Rc::ptr_eq(&c.st, &st)) else { return };
        let body = self.chain.ctxs[ci].body;
        self.run_ops(body, Some(ci));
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
