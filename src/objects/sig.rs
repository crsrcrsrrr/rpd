//! Signal generators, arithmetic, I/O and signal <-> control conversion.

use super::*;
use crate::objects::math::{dbtopow, dbtorms, ftom, mtof, pd_pow, powtodb, rmstodb};
use std::sync::atomic::{AtomicI32, Ordering};

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("dac~", |a, _| {
        let ch: Vec<usize> = if a.is_empty() { vec![1, 2] } else { a.iter().map(|x| x.getf().max(1.0) as usize).collect() };
        ok(Dac { ch })
    });
    r.insert("adc~", |a, _| {
        let ch: Vec<usize> = if a.is_empty() { vec![1, 2] } else { a.iter().map(|x| x.getf().max(1.0) as usize).collect() };
        ok(Adc { ch })
    });
    r.insert("osc~", |a, _| ok(Osc { phase: 0.0, init: argf(a, 0, 0.0), cos: true }));
    r.insert("phasor~", |a, _| ok(Osc { phase: 0.0, init: argf(a, 0, 0.0), cos: false }));
    r.insert("cos~", |_, _| ok(Map1 { f: |x| costab_lookup((x * COSTABSIZE as f32) as f64) }));
    r.insert("sig~", |a, _| ok(SigConst { v: if a.is_empty() { vec![0.0] } else { a.iter().map(|x| x.getf()).collect() } }));
    r.insert("snake~", |a, _| match a.first() {
        Some(Atom::S(s)) if &**s == "in" => ok(SnakeIn { n: snake_n(a, 1) }),
        Some(Atom::S(s)) if &**s == "out" => ok(SnakeOut { n: snake_n(a, 1) }),
        Some(Atom::S(s)) => Err(format!("list {}: unknown function", s)),
        _ => ok(SnakeIn { n: snake_n(a, 0) }),
    });
    r.insert("line~", |_, _| ok(LineSig::default()));
    r.insert("vline~", |_, _| ok(VLine::default()));
    r.insert("noise~", |_, _| {
        static INIT: AtomicI32 = AtomicI32::new(307);
        let v = INIT.load(Ordering::Relaxed).wrapping_mul(1319);
        INIT.store(v, Ordering::Relaxed);
        ok(Noise { val: v })
    });
    macro_rules! bin {
        ($($name:expr => $f:expr),* $(,)?) => {
            $( r.insert($name, |a, _| ok(Bin { f: $f, init: argf(a, 0, 0.0) })); )*
        };
    }
    bin! {
        "+~" => |a, b| a + b,
        "-~" => |a, b| a - b,
        "*~" => |a, b| a * b,
        "/~" => |a, b| if b != 0.0 { a / b } else { 0.0 },
        "max~" => |a: f32, b: f32| a.max(b),
        "min~" => |a: f32, b: f32| a.min(b),
        "pow~" => pd_pow,
        ">~" => |a, b| (a > b) as i32 as f32,
        "<~" => |a, b| (a < b) as i32 as f32,
        ">=~" => |a, b| (a >= b) as i32 as f32,
        "<=~" => |a, b| (a <= b) as i32 as f32,
        "==~" => |a, b| (a == b) as i32 as f32,
        "!=~" => |a, b| (a != b) as i32 as f32,
        "fmod~" => |a: f32, b: f32| if b == 0.0 { 0.0 } else { a % b },
        "atan2~" => |a: f32, b: f32| a.atan2(b),
        "log~" => |a: f32, b: f32| if a <= 0.0 { -1000.0 } else if b <= 0.0 { a.ln() } else { a.ln() / b.ln() },
    }
    macro_rules! un {
        ($($name:expr => $f:expr),* $(,)?) => {
            $( r.insert($name, |_, _| ok(Map1 { f: $f })); )*
        };
    }
    un! {
        "abs~" => |x: f32| x.abs(),
        "wrap~" => |x: f32| x - x.floor(),
        "sqrt~" => |x: f32| if x > 0.0 { x.sqrt() } else { 0.0 },
        "rsqrt~" => |x: f32| if x > 0.0 { 1.0 / x.sqrt() } else { 0.0 },
        "exp~" => |x: f32| x.exp(),
        "mtof~" => mtof,
        "ftom~" => ftom,
        "dbtorms~" => dbtorms,
        "rmstodb~" => rmstodb,
        "dbtopow~" => dbtopow,
        "powtodb~" => powtodb,
        "sin~" => |x: f32| (x as f64 * std::f64::consts::TAU).sin() as f32,
        "tanh~" => |x: f32| x.tanh(),
    }
    r.insert("clip~", |a, _| ok(ClipSig { lo: argf(a, 0, 0.0), hi: argf(a, 1, 0.0) }));
    r.insert("samphold~", |_, _| ok(SampHold { last_ctl: 0.0, last_val: 0.0 }));
    r.insert("snapshot~", |_, _| ok(Snapshot { v: vec![0.0] }));
    r.insert("env~", Env::new);
    r.insert("threshold~", Threshold::new);
    r.insert("bang~", |_, _| ok(BangSig));
    r.insert("samplerate~", |_, _| ok(SampleRate));
    r.insert("print~", |a, _| ok(PrintSig { name: args_sym(a, 0).map(|s| s.to_string()).unwrap_or_else(|| "print~".into()), count: 0 }));
    r.insert("send~", SendSig::new);
    r.insert("s~", SendSig::new);
    r.insert("receive~", |a, _| ok(RecvSig { name: args_sym(a, 0), buf: None }));
    r.insert("r~", |a, _| ok(RecvSig { name: args_sym(a, 0), buf: None }));
    r.insert("throw~", |a, _| ok(Throw { name: args_sym(a, 0), buf: None }));
    r.insert("catch~", |a, cx| {
        let name = args_sym(a, 0).ok_or("needs a name")?;
        let nch = (argf(a, 1, 1.0) as i64).max(1) as usize;
        let buf = std::rc::Rc::new(std::cell::RefCell::new(vec![0.0; nch * cx.w.n]));
        if cx.w.catches.contains_key(&name) {
            return Err(format!("catch~ {}: duplicate name", name));
        }
        cx.w.catches.insert(name.clone(), buf.clone());
        ok(Catch { buf, name, nch })
    });
}

pub const COSTABSIZE: usize = 2048;

/// Pd's cosine table (d_osc.c cos_maketable), 2049 points.
pub fn costab() -> &'static [f32] {
    static T: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let n = COSTABSIZE;
        let mut t: Vec<f32> = (0..=n).map(|i| (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos() as f32).collect();
        t[0] = 1.0;
        t[n] = 1.0;
        t[n / 4] = 0.0;
        t[3 * n / 4] = 0.0;
        t[n / 2] = -1.0;
        t
    })
}

/// Linear lookup at a phase measured in table points (wraps), like Pd's tabfudge code.
#[inline]
pub fn costab_lookup(dphase: f64) -> f32 {
    let t = costab();
    let ip = dphase.floor();
    let frac = (dphase - ip) as f32;
    let i = (ip as i64 & (COSTABSIZE as i64 - 1)) as usize;
    let (f1, f2) = (t[i], t[i + 1]);
    f1 + frac * (f2 - f1)
}

/// Helper: slice for signal inlet/outlet `i` in a packed buffer.
#[inline]
pub fn sl(b: &[f32], i: usize, n: usize) -> &[f32] {
    &b[i * n..(i + 1) * n]
}
#[inline]
pub fn slm(b: &mut [f32], i: usize, n: usize) -> &mut [f32] {
    &mut b[i * n..(i + 1) * n]
}

struct Dac {
    ch: Vec<usize>,
}
impl Obj for Dac {
    fn ninlets(&self) -> usize {
        self.ch.len()
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn sig_inlets(&self) -> usize {
        self.ch.len()
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, ins: &[f32], _: &mut [f32], cx: &mut DspCx) {
        // an N-channel input fills N consecutive outputs from its channel number
        let n = cx.n;
        let nout = cx.w.nout;
        // in a reblocked subpatch: Pd won't schedule it ("bad vector size")
        if n * nout != cx.w.dac.len() {
            return;
        }
        let mut at = 0;
        for (i, &c) in self.ch.iter().enumerate() {
            let nch = cx.ich[i];
            for j in 0..nch {
                let ch = c + j;
                if ch >= 1 && ch <= nout {
                    let dst = &mut cx.w.dac[(ch - 1) * n..ch * n];
                    for (d, s) in dst.iter_mut().zip(&ins[at + j * n..at + (j + 1) * n]) {
                        *d += *s;
                    }
                }
            }
            at += nch * n;
        }
    }
}

struct Adc {
    ch: Vec<usize>,
}
impl Obj for Adc {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        self.ch.len()
    }
    fn sig_outlets(&self) -> usize {
        self.ch.len()
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, _: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let ok = n * cx.w.nin <= cx.w.adc.len() && n * cx.w.nout == cx.w.dac.len();
        for (i, &c) in self.ch.iter().enumerate() {
            let o = slm(outs, i, n);
            if ok && c >= 1 && c <= cx.w.nin {
                o.copy_from_slice(&cx.w.adc[(c - 1) * n..c * n]);
            } else {
                o.fill(0.0);
            }
        }
    }
}

/// [osc~] and [phasor~]
struct Osc {
    phase: f64,
    init: f32,
    cos: bool,
}
impl Obj for Osc {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn sig_init(&self, _: usize) -> f32 {
        self.init
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) {
        if inlet == 1 {
            if let Some(f) = m.as_float() {
                // osc~ keeps its phase in table points, phasor~ in cycles
                self.phase = if self.cos { COSTABSIZE as f64 * f as f64 } else { f as f64 };
            }
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        if self.cos {
            let conv = (COSTABSIZE as f64 / cx.w.sr) as f32;
            let mut ph = self.phase;
            for (o, f) in outs.iter_mut().zip(ins) {
                *o = costab_lookup(ph);
                ph += (*f * conv) as f64;
            }
            let size = COSTABSIZE as f64;
            self.phase = ph - (ph / size).floor() * size;
        } else {
            let conv = (1.0 / cx.w.sr) as f32;
            let mut ph = self.phase;
            for (o, f) in outs.iter_mut().zip(ins) {
                *o = (ph - ph.floor()) as f32;
                ph += (*f * conv) as f64;
            }
            self.phase = ph - ph.floor();
        }
    }
}

struct Map1 {
    f: fn(f32) -> f32,
}
impl Obj for Map1 {
    fn mc(&self) -> Mc {
        Mc::Wrap
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], _: &mut DspCx) {
        for (o, i) in outs.iter_mut().zip(ins) {
            *o = (self.f)(*i);
        }
    }
}

struct Bin {
    f: fn(f32, f32) -> f32,
    init: f32,
}
impl Obj for Bin {
    fn mc(&self) -> Mc {
        Mc::Wrap
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        2
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn sig_init(&self, i: usize) -> f32 {
        if i == 1 {
            self.init
        } else {
            0.0
        }
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let (a, b) = (sl(ins, 0, n), sl(ins, 1, n));
        for i in 0..n {
            outs[i] = (self.f)(a[i], b[i]);
        }
    }
}

struct SigConst {
    v: Vec<f32>,
}
impl Obj for SigConst {
    fn ninlets(&self) -> usize {
        self.v.len()
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn out_chans(&self, _: &[usize], _: &World) -> Vec<usize> {
        vec![self.v.len()]
    }
    fn list_method(&self) -> bool {
        false
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) {
        if let Some(f) = m.as_float() {
            self.v[inlet] = f;
        } else if m.is("set") && inlet == 0 {
            self.v[0] = m.arg_f(0);
        }
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        for (c, v) in self.v.iter().enumerate() {
            outs[c * n..(c + 1) * n].fill(*v);
        }
    }
}

fn snake_n(a: &[Atom], i: usize) -> usize {
    let f = argf(a, i, 0.0) as i64;
    if f <= 0 {
        2
    } else {
        f as usize
    }
}

/// [snake~ in N]: N one-channel signals -> one N-channel signal.
struct SnakeIn {
    n: usize,
}
impl Obj for SnakeIn {
    fn ninlets(&self) -> usize {
        self.n
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        self.n
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn out_chans(&self, _: &[usize], _: &World) -> Vec<usize> {
        vec![self.n]
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        // each inlet contributes its first channel (Pd copies s_length samples per inlet)
        let n = cx.n;
        let mut at = 0;
        for i in 0..self.n {
            outs[i * n..(i + 1) * n].copy_from_slice(&ins[at..at + n]);
            at += cx.ich[i] * n;
        }
    }
}

/// [snake~ out N]: an N-channel signal -> N one-channel signals (missing channels silent).
struct SnakeOut {
    n: usize,
}
impl Obj for SnakeOut {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        self.n
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        self.n
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let use_n = self.n.min(cx.ich[0]);
        outs[..use_n * n].copy_from_slice(&ins[..use_n * n]);
        outs[use_n * n..].fill(0.0);
    }
}


#[derive(Default)]
struct LineSig {
    target: f32,
    value: f32,
    inc: f32,
    biginc: f32,
    ticksleft: i32,
    retarget: bool,
    inletvalue: f32,
    inletwas: f32,
}
impl Obj for LineSig {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) {
        if inlet == 1 {
            self.inletvalue = m.arg_f(0);
            return;
        }
        match &*m.sel {
            "stop" => {
                self.target = self.value;
                self.ticksleft = 0;
                self.retarget = false;
            }
            "float" | "list" => {
                if m.is("list") {
                    self.inletvalue = m.arg_f(1);
                }
                let f = m.arg_f(0);
                if self.inletvalue <= 0.0 {
                    self.target = f;
                    self.value = f;
                    self.ticksleft = 0;
                    self.retarget = false;
                } else {
                    self.target = f;
                    self.retarget = true;
                    self.inletwas = self.inletvalue;
                    self.inletvalue = 0.0;
                }
            }
            _ => {}
        }
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        if !self.value.is_finite() {
            self.value = 0.0;
        }
        if self.retarget {
            let ticktoms = cx.w.sr / (1000.0 * n as f64);
            let mut nticks = (self.inletwas as f64 * ticktoms) as i32;
            if nticks == 0 {
                nticks = 1;
            }
            self.ticksleft = nticks;
            self.biginc = (self.target - self.value) / nticks as f32;
            self.inc = (1.0 / n as f32) * self.biginc;
            self.retarget = false;
        }
        if self.ticksleft > 0 {
            let mut f = self.value;
            for o in outs.iter_mut() {
                *o = f;
                f += self.inc;
            }
            self.value += self.biginc;
            self.ticksleft -= 1;
        } else {
            self.value = self.target;
            outs.fill(self.target);
        }
    }
}

struct Seg {
    start: f64,
    end: f64,
    target: f64,
}

struct VLine {
    value: f64,
    inc: f64,
    target: f64,
    targettime: f64,
    in1: f32,
    in2: f32,
    list: Vec<Seg>,
}
impl Default for VLine {
    fn default() -> Self {
        VLine { value: 0.0, inc: 0.0, target: 0.0, targettime: 1e20, in1: 0.0, in2: 0.0, list: vec![] }
    }
}
impl Obj for VLine {
    fn ninlets(&self) -> usize {
        3
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        match inlet {
            1 => {
                self.in1 = m.arg_f(0);
                return;
            }
            2 => {
                self.in2 = m.arg_f(0);
                return;
            }
            _ => {}
        }
        match &*m.sel {
            "stop" => {
                self.list.clear();
                self.inc = 0.0;
                self.in1 = 0.0;
                self.in2 = 0.0;
                self.target = self.value;
                self.targettime = 1e20;
            }
            "float" | "list" => {
                if m.is("list") {
                    if m.args.len() > 2 {
                        self.in2 = m.arg_f(2);
                    }
                    if m.args.len() > 1 {
                        self.in1 = m.arg_f(1);
                    }
                }
                let now = cx.now();
                let in1 = self.in1.max(0.0) as f64;
                let in2 = self.in2.max(0.0) as f64;
                let start = now + in2;
                let pos = self
                    .list
                    .iter()
                    .position(|s| s.start > start || (s.start == start && (s.end > s.start || in1 <= 0.0)))
                    .unwrap_or(self.list.len());
                self.list.truncate(pos);
                self.list.push(Seg { start, end: start + in1, target: m.arg_f(0) as f64 });
                self.in1 = 0.0;
                self.in2 = 0.0;
            }
            _ => {}
        }
    }
    #[allow(unused_assignments)] // the same steps as Pd's vline~ (d_ctl.c)
    fn perform(&mut self, _: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let mspersamp = 1000.0 / cx.w.sr;
        let mut timenow = cx.w.time - n as f64 * mspersamp;
        let mut f = self.value;
        let mut inc = self.inc;
        for o in outs.iter_mut() {
            let timenext = timenow + mspersamp;
            while let Some(s) = self.list.first() {
                if s.start >= timenext {
                    break;
                }
                if self.targettime <= timenext {
                    f = self.target;
                    inc = 0.0;
                }
                if s.end <= s.start {
                    f = s.target;
                    inc = 0.0;
                } else {
                    let incpermsec = (s.target - f) / (s.end - s.start);
                    f += incpermsec * (timenext - s.start);
                    inc = incpermsec * mspersamp;
                }
                self.inc = inc;
                self.target = s.target;
                self.targettime = s.end;
                self.list.remove(0);
            }
            if self.targettime <= timenext {
                f = self.target;
                inc = 0.0;
                self.inc = 0.0;
                self.targettime = 1e20;
            }
            *o = f as f32;
            f += inc;
            timenow = timenext;
        }
        self.value = f;
    }
}

struct Noise {
    val: i32,
}
impl Obj for Noise {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, _: &mut Cx) {
        if m.is("seed") {
            self.val = m.arg_f(0) as i32;
        }
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], _: &mut DspCx) {
        let mut val = self.val;
        for o in outs.iter_mut() {
            *o = ((val & 0x7fffffff) - 0x40000000) as f32 * (1.0 / 0x40000000 as f32);
            val = val.wrapping_mul(435898247).wrapping_add(382842987);
        }
        self.val = val;
    }
}

struct ClipSig {
    lo: f32,
    hi: f32,
}
impl Obj for ClipSig {
    fn mc(&self) -> Mc {
        Mc::Wrap
    }
    fn ninlets(&self) -> usize {
        3
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        3
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn sig_init(&self, i: usize) -> f32 {
        match i {
            1 => self.lo,
            2 => self.hi,
            _ => 0.0,
        }
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let (x, lo, hi) = (sl(ins, 0, n), sl(ins, 1, n), sl(ins, 2, n));
        for i in 0..n {
            outs[i] = if x[i] < lo[i] { lo[i] } else if x[i] > hi[i] { hi[i] } else { x[i] };
        }
    }
}

struct SampHold {
    last_ctl: f32,
    last_val: f32,
}
impl Obj for SampHold {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        2
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, _: &mut Cx) {
        match &*m.sel {
            "reset" => self.last_ctl = if m.args.is_empty() { 1e20 } else { m.arg_f(0) },
            "set" => self.last_val = m.arg_f(0),
            _ => {}
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let (x, c) = (sl(ins, 0, n), sl(ins, 1, n));
        for i in 0..n {
            if c[i] < self.last_ctl {
                self.last_val = x[i];
            }
            outs[i] = self.last_val;
            self.last_ctl = c[i];
        }
    }
}

struct Snapshot {
    v: Vec<f32>,
}
impl Obj for Snapshot {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "bang" => {
                let v = self.v.iter().map(|x| Atom::F(*x)).collect();
                cx.outlist(0, v);
            }
            "set" => {
                if m.args.is_empty() {
                    self.v[0] = 0.0;
                }
                for (d, a) in self.v.iter_mut().zip(&m.args) {
                    *d = a.getf();
                }
            }
            _ => {}
        }
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], cx: &mut DspCx) {
        let (n, nch) = (cx.n, cx.ich[0]);
        self.v.resize(nch, 0.0);
        for c in 0..nch {
            self.v[c] = ins[c * n + n - 1];
        }
    }
}

const MAXOVERLAP: usize = 32;
struct Env {
    buf: Vec<f32>,
    phase: i64,
    period: i64,
    realperiod: i64,
    npoints: i64,
    result: f32,
    sumbuf: [f32; MAXOVERLAP],
}
impl Env {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let mut npoints = argf(a, 0, 0.0) as i64;
        let mut period = argf(a, 1, 0.0) as i64;
        if npoints < 1 {
            npoints = 1024;
        }
        if period < 1 {
            period = npoints / 2;
        }
        if period < npoints / MAXOVERLAP as i64 + 1 {
            period = npoints / MAXOVERLAP as i64 + 1;
        }
        let mut buf = vec![0.0f32; npoints as usize + 64];
        for i in 0..npoints as usize {
            buf[i] = ((1.0 - ((2.0 * 3.14159 * i as f64) / npoints as f64).cos()) / npoints as f64) as f32;
        }
        ok(Env { buf, phase: 0, period, realperiod: period, npoints, result: 0.0, sumbuf: [0.0; MAXOVERLAP] })
    }
}
impl Obj for Env {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn dsp_start(&mut self, w: &mut World) {
        let n = w.n as i64;
        self.realperiod = if self.period % n != 0 { self.period + n - self.period % n } else { self.period };
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let mut count = self.phase;
        let mut sp = 0;
        while count < self.npoints && sp < MAXOVERLAP {
            let hp = &self.buf[count as usize..];
            let mut sum = self.sumbuf[sp];
            for i in 0..n {
                let x = ins[n - 1 - i];
                sum += hp[i] * (x * x);
            }
            self.sumbuf[sp] = sum;
            count += self.realperiod;
            sp += 1;
        }
        if sp < MAXOVERLAP {
            self.sumbuf[sp] = 0.0;
        }
        self.phase -= n as i64;
        if self.phase < 0 {
            self.result = self.sumbuf[0];
            let mut count = self.realperiod;
            let mut sp = 0;
            while count < self.npoints && sp + 1 < MAXOVERLAP {
                self.sumbuf[sp] = self.sumbuf[sp + 1];
                count += self.realperiod;
                sp += 1;
            }
            self.sumbuf[sp] = 0.0;
            self.phase = self.realperiod - n as i64;
            cx.out(0, Msg::float(powtodb(self.result)));
        }
    }
}

struct Threshold {
    hi: f32,
    hi_dead: f64,
    lo: f32,
    lo_dead: f64,
    state: bool,
    dead_until: f64,
}
impl Threshold {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        ok(Threshold { hi: argf(a, 0, 0.0), hi_dead: argf(a, 1, 0.0) as f64, lo: argf(a, 2, 0.0), lo_dead: argf(a, 3, 0.0) as f64, state: false, dead_until: 0.0 })
    }
}
impl Obj for Threshold {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) {
        if inlet == 1 || m.is("set") {
            self.hi = m.arg_f(0);
            self.hi_dead = m.arg_f(1) as f64;
            self.lo = m.arg_f(2);
            self.lo_dead = m.arg_f(3) as f64;
        } else if m.is("state") {
            self.state = m.arg_f(0) != 0.0;
        }
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], cx: &mut DspCx) {
        let block_start = cx.w.time - cx.w.block_ms();
        if block_start < self.dead_until {
            return;
        }
        if self.state {
            if ins.iter().any(|&x| x < self.lo) {
                self.state = false;
                self.dead_until = cx.w.time + self.lo_dead;
                cx.out(1, Msg::bang());
            }
        } else if ins.iter().any(|&x| x >= self.hi) {
            self.state = true;
            self.dead_until = cx.w.time + self.hi_dead;
            cx.out(0, Msg::bang());
        }
    }
}

struct BangSig;
impl Obj for BangSig {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        0
    }
    fn sig_inlets(&self) -> usize {
        0
    }
    fn wants_dsp(&self) -> bool {
        true
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, _: &[f32], _: &mut [f32], cx: &mut DspCx) {
        cx.out(0, Msg::bang());
    }
}
impl BangSig {}

struct SampleRate;
impl Obj for SampleRate {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, _: &Msg, cx: &mut Cx) {
        cx.outf(0, cx.w.sr as f32);
    }
}

struct PrintSig {
    name: String,
    count: i32,
}
impl Obj for PrintSig {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, _: &mut Cx) {
        match &*m.sel {
            "bang" => self.count = 1,
            "float" => self.count = m.arg_f(0) as i32,
            _ => {}
        }
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], cx: &mut DspCx) {
        if self.count > 0 {
            self.count -= 1;
            let (n, nch) = (cx.n, cx.ich[0]);
            let mut lines = vec![format!("{}:", self.name)];
            for c in 0..nch {
                if nch > 1 {
                    lines.push(format!("channel {}:", c + 1));
                }
                let v: Vec<String> = ins[c * n..(c + 1) * n].iter().map(|x| fmt_g(*x)).collect();
                lines.extend(v.chunks(8).map(|c| c.join(" ")));
            }
            cx.w.post(&lines.join("\n"));
        }
    }
}

struct SendSig {
    buf: Array,
    nch: usize,
}
impl SendSig {
    fn new(a: &[Atom], cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let name = args_sym(a, 0).ok_or("needs a name")?;
        let nch = (argf(a, 1, 1.0) as i64).max(1) as usize;
        let n = cx.w.n;
        let buf = cx.w.sig_sends.entry(name).or_insert_with(|| std::rc::Rc::new(std::cell::RefCell::new(vec![]))).clone();
        buf.borrow_mut().resize(nch * n, 0.0);
        ok(SendSig { buf, nch })
    }
}
impl Obj for SendSig {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("channels") {
            self.nch = (m.arg_f(0) as i64).max(1) as usize;
            self.buf.borrow_mut().resize(self.nch * cx.w.n, 0.0);
            cx.w.dsp_dirty = true;
        }
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let use_n = self.nch.min(cx.ich[0]) * n;
        let mut b = self.buf.borrow_mut();
        if b.len() < self.nch * n {
            b.resize(self.nch * n, 0.0);
        }
        b[..use_n].copy_from_slice(&ins[..use_n]);
        b[use_n..].fill(0.0);
    }
}

struct RecvSig {
    name: Option<Sym>,
    buf: Option<Array>,
}
impl Obj for RecvSig {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("set") {
            self.name = m.arg_s(0);
            self.buf = self.name.as_ref().and_then(|n| cx.w.sig_sends.get(n).cloned());
        }
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    /// As many channels as the matching [send~] has.
    fn out_chans(&self, _: &[usize], w: &World) -> Vec<usize> {
        let b = self.name.as_ref().and_then(|nm| w.sig_sends.get(nm));
        vec![b.map(|b| b.borrow().len() / w.n.max(1)).unwrap_or(1).max(1)]
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.buf = self.name.as_ref().and_then(|n| w.sig_sends.get(n).cloned());
        if self.buf.is_none() {
            if let Some(n) = &self.name {
                w.error(&format!("receive~ {}: no matching send", n));
            }
        }
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], _: &mut DspCx) {
        match &self.buf {
            Some(b) => {
                let b = b.borrow();
                let k = outs.len().min(b.len());
                outs[..k].copy_from_slice(&b[..k]);
                outs[k..].fill(0.0);
            }
            None => outs.fill(0.0),
        }
    }
}

struct Throw {
    name: Option<Sym>,
    buf: Option<Array>,
}
impl Obj for Throw {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("set") {
            self.name = m.arg_s(0);
            self.buf = self.name.as_ref().and_then(|n| cx.w.catches.get(n).cloned());
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.buf = self.name.as_ref().and_then(|n| w.catches.get(n).cloned());
        if self.buf.is_none() {
            if let Some(n) = &self.name {
                w.error(&format!("throw~ {}: no matching catch", n));
            }
        }
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], _: &mut DspCx) {
        if let Some(b) = &self.buf {
            for (d, s) in b.borrow_mut().iter_mut().zip(ins) {
                *d += *s;
            }
        }
    }
}

struct Catch {
    buf: Array,
    name: Sym,
    nch: usize,
}
impl Obj for Catch {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn out_chans(&self, _: &[usize], _: &World) -> Vec<usize> {
        vec![self.nch]
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("channels") {
            self.nch = (m.arg_f(0) as i64).max(1) as usize;
            self.buf.borrow_mut().resize(self.nch * cx.w.n, 0.0);
            cx.w.dsp_dirty = true;
        }
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], _: &mut DspCx) {
        let mut b = self.buf.borrow_mut();
        outs.copy_from_slice(&b[..outs.len()]);
        b.iter_mut().for_each(|x| *x = 0.0);
    }
    fn free(&mut self, w: &mut World) {
        w.catches.remove(&self.name);
    }
}
