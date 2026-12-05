//! Arrays and table objects.

use super::sig::sl;
use super::*;
use std::cell::RefCell;
use std::rc::Rc;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("table", |a, cx| {
        let name = args_sym(a, 0).unwrap_or_else(|| sym(&format!("table{}", cx.id)));
        let size = argf(a, 1, 100.0).max(1.0) as usize;
        let (o, _) = ArrayObj::create(&name, size, cx.w, cx.id);
        ok(o)
    });
    r.insert("array", |a, cx| {
        let (sub, rest): (&str, &[Atom]) = match a.first() {
            Some(Atom::S(s)) => (s, &a[1..]),
            _ => ("define", a),
        };
        // skip flags like -k / -yrange
        let mut rest: Vec<Atom> = rest.to_vec();
        while let Some(Atom::S(s)) = rest.first() {
            if s.starts_with('-') {
                let skip = if &**s == "-yrange" { 3 } else if &**s == "-pix" { 3 } else { 1 };
                rest.drain(..skip.min(rest.len()));
            } else {
                break;
            }
        }
        match sub {
            "define" | "d" => {
                let name = args_sym(&rest, 0).unwrap_or_else(|| sym(&format!("array{}", cx.id)));
                let size = argf(&rest, 1, 100.0).max(1.0) as usize;
                let (o, _) = ArrayObj::create(&name, size, cx.w, cx.id);
                ok(o)
            }
            "size" | "get" | "set" | "sum" | "max" | "min" | "quantile" | "random" => ok(ArrayOp {
                op: sub.to_string(),
                name: args_sym(&rest, 0),
                onset: argf(&rest, 1, 0.0),
                n: argf(&rest, 2, -1.0),
            }),
            _ => Err(format!("array {}: unknown function", sub)),
        }
    });
    r.insert("tabread", |a, _| ok(TabRead { name: args_sym(a, 0) }));
    r.insert("tabwrite", |a, _| ok(TabWrite { name: args_sym(a, 0), idx: 0.0 }));
    r.insert("tabread~", |a, _| ok(TabReadSig { name: args_sym(a, 0), arr: None, four: false, onset: 0.0 }));
    r.insert("tabread4~", |a, _| ok(TabReadSig { name: args_sym(a, 0), arr: None, four: true, onset: 0.0 }));
    r.insert("tabwrite~", |a, _| ok(TabWriteSig { name: args_sym(a, 0), arr: None, phase: usize::MAX }));
    r.insert("tabplay~", |a, _| ok(TabPlay { name: args_sym(a, 0), arr: None, phase: usize::MAX, end: 0 }));
    r.insert("tabosc4~", |a, _| ok(TabOsc { name: args_sym(a, 0), arr: None, phase: 0.0, init: 0.0 }));
    r.insert("tabsend~", |a, _| ok(TabSend { name: args_sym(a, 0), arr: None }));
    r.insert("tabreceive~", |a, _| ok(TabRecv { name: args_sym(a, 0), arr: None }));
}

/// An array owner: `#X array`, [table], [array define].  Binds its name for messages.
pub struct ArrayObj {
    name: Sym,
    arr: Array,
}

impl ArrayObj {
    pub fn create(name: &Sym, size: usize, w: &mut World, id: ObjId) -> (ArrayObj, Array) {
        let arr = match w.arrays.get(name) {
            Some(a) => {
                w.error(&format!("warning: {}: multiply defined", name));
                a.clone()
            }
            None => Rc::new(RefCell::new(vec![0.0; size])),
        };
        arr.borrow_mut().resize(size, 0.0);
        w.arrays.insert(name.clone(), arr.clone());
        w.bind(name, id);
        (ArrayObj { name: name.clone(), arr: arr.clone() }, arr)
    }
}

pub fn array_method(arr: &Array, m: &Msg, cx: &mut Cx) -> bool {
    let mut a = arr.borrow_mut();
    match &*m.sel {
        "resize" => {
            let n = m.arg_f(0).max(1.0) as usize;
            a.resize(n, 0.0);
            cx.w.dsp_dirty = true;
        }
        "const" => {
            let v = m.arg_f(0);
            a.iter_mut().for_each(|x| *x = v);
        }
        "list" | "float" => {
            let start = m.arg_f(0).max(0.0) as usize;
            for (i, v) in m.args.iter().skip(1).enumerate() {
                if start + i < a.len() {
                    a[start + i] = v.getf();
                }
            }
        }
        "normalize" => {
            let target = if m.args.is_empty() { 1.0 } else { m.arg_f(0) };
            let max = a.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            if max > 0.0 {
                let k = target / max;
                a.iter_mut().for_each(|x| *x *= k);
            }
        }
        "sinesum" | "cosinesum" => {
            let n = (m.arg_f(0).max(2.0) as usize).next_power_of_two();
            let amps: Vec<f32> = m.args.iter().skip(1).map(|x| x.getf()).collect();
            let sine = m.is("sinesum");
            a.resize(n + 3, 0.0);
            for (i, v) in a.iter_mut().enumerate() {
                let phase = i as f64 * std::f64::consts::TAU / n as f64;
                let mut s = 0.0f64;
                for (k, amp) in amps.iter().enumerate() {
                    let p = phase * if sine { (k + 1) as f64 } else { k as f64 };
                    s += *amp as f64 * if sine { p.sin() } else { p.cos() };
                }
                *v = s as f32;
            }
            cx.w.dsp_dirty = true;
        }
        "bounds" | "xticks" | "yticks" | "xlabel" | "ylabel" | "vis" | "color" | "width" | "style" | "edit" | "rename" | "send" => {}
        _ => return false,
    }
    true
}

impl Obj for ArrayObj {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is_bang() {
            return;
        }
        if !array_method(&self.arr, m, cx) {
            cx.error(&format!("{}: no method for '{}'", self.name, m.sel));
        }
    }
    fn free(&mut self, w: &mut World) {
        if let Some(a) = w.arrays.get(&self.name) {
            if Rc::ptr_eq(a, &self.arr) {
                w.arrays.remove(&self.name);
            }
        }
    }
}

fn lookup(cx: &mut Cx, name: &Option<Sym>, who: &str) -> Option<Array> {
    let n = name.as_ref()?;
    let a = cx.w.array(n);
    if a.is_none() {
        cx.error(&format!("{}: {}: no such array", who, n));
    }
    a
}

struct ArrayOp {
    op: String,
    name: Option<Sym>,
    onset: f32,
    n: f32,
}
impl Obj for ArrayOp {
    fn ninlets(&self) -> usize {
        match self.op.as_str() {
            "size" => 2,
            "set" | "quantile" | "random" => 3,
            _ => 4,
        }
    }
    fn noutlets(&self) -> usize {
        if self.op == "max" || self.op == "min" {
            2
        } else {
            1
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let last = self.ninlets() - 1;
        if inlet == last {
            self.name = m.arg_s(0);
            return;
        }
        if inlet == 1 {
            if self.op == "size" {
                self.name = m.arg_s(0);
            } else {
                self.onset = m.arg_f(0);
            }
            return;
        }
        if inlet == 2 {
            self.n = m.arg_f(0);
            return;
        }
        let Some(arr) = lookup(cx, &self.name, "array") else { return };
        let range = |a: &Vec<f32>, onset: f32, n: f32| {
            let start = (onset.max(0.0) as usize).min(a.len());
            let end = if n < 0.0 { a.len() } else { (start + n as usize).min(a.len()) };
            (start, end)
        };
        match self.op.as_str() {
            "size" => {
                if let Some(f) = m.as_float() {
                    arr.borrow_mut().resize(f.max(1.0) as usize, 0.0);
                    cx.w.dsp_dirty = true;
                } else {
                    let n = arr.borrow().len();
                    cx.outf(0, n as f32);
                }
            }
            "get" => {
                if m.is("list") {
                    self.onset = m.arg_f(0);
                    self.n = m.arg_f(1);
                } else if let Some(f) = m.as_float() {
                    self.onset = f;
                }
                let a = arr.borrow();
                let (s, e) = range(&a, self.onset, self.n);
                let v = a[s..e].iter().map(|x| Atom::F(*x)).collect();
                drop(a);
                cx.outlist(0, v);
            }
            "set" => {
                let mut a = arr.borrow_mut();
                let start = self.onset.max(0.0) as usize;
                for (i, v) in m.to_list().iter().enumerate() {
                    if start + i < a.len() {
                        a[start + i] = v.getf();
                    }
                }
            }
            "sum" | "max" | "min" => {
                if m.is("list") {
                    self.onset = m.arg_f(0);
                    self.n = m.arg_f(1);
                } else if let Some(f) = m.as_float() {
                    self.onset = f;
                }
                let a = arr.borrow();
                let (s, e) = range(&a, self.onset, self.n);
                let sl = &a[s..e];
                if self.op == "sum" {
                    let v = sl.iter().map(|x| *x as f64).sum::<f64>() as f32;
                    drop(a);
                    cx.outf(0, v);
                    return;
                }
                let mut best: Option<(usize, f32)> = None;
                for (i, &x) in sl.iter().enumerate() {
                    let better = match best {
                        None => true,
                        Some((_, b)) => if self.op == "max" { x > b } else { x < b },
                    };
                    if better {
                        best = Some((i, x));
                    }
                }
                drop(a);
                match best {
                    Some((i, v)) => {
                        cx.outf(1, (s + i) as f32);
                        cx.outf(0, v);
                    }
                    None => {
                        cx.outf(1, -1.0);
                        cx.outf(0, if self.op == "max" { -1e30 } else { 1e30 });
                    }
                }
            }
            _ => {}
        }
    }
}

struct TabRead {
    name: Option<Sym>,
}
impl Obj for TabRead {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("set") {
            self.name = m.arg_s(0);
            return;
        }
        let Some(arr) = lookup(cx, &self.name, "tabread") else { return };
        let a = arr.borrow();
        if a.is_empty() {
            return;
        }
        let i = (m.arg_f(0).max(0.0) as usize).min(a.len() - 1);
        let v = a[i];
        drop(a);
        cx.outf(0, v);
    }
}

struct TabWrite {
    name: Option<Sym>,
    idx: f32,
}
impl Obj for TabWrite {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.idx = m.arg_f(0);
            return;
        }
        if m.is("set") {
            self.name = m.arg_s(0);
            return;
        }
        if m.is("list") && m.args.len() > 1 {
            self.idx = m.arg_f(1);
        }
        let Some(arr) = lookup(cx, &self.name, "tabwrite") else { return };
        let mut a = arr.borrow_mut();
        if a.is_empty() {
            return;
        }
        let i = (self.idx.max(0.0) as usize).min(a.len() - 1);
        a[i] = m.arg_f(0);
    }
}

fn dsp_lookup(w: &World, name: &Option<Sym>, who: &str) -> Option<Array> {
    let n = name.as_ref()?;
    let a = w.array(n);
    if a.is_none() {
        w.error(&format!("{}: {}: no such array", who, n));
    }
    a
}

struct TabReadSig {
    name: Option<Sym>,
    arr: Option<Array>,
    four: bool,
    onset: f32,
}
impl Obj for TabReadSig {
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
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.onset = m.arg_f(0);
        } else if m.is("set") {
            self.name = m.arg_s(0);
            self.arr = lookup(cx, &self.name, "tabread~");
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.arr = dsp_lookup(w, &self.name, if self.four { "tabread4~" } else { "tabread~" });
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], _: &mut DspCx) {
        let Some(arr) = &self.arr else {
            outs.fill(0.0);
            return;
        };
        let a = arr.borrow();
        let npoints = a.len();
        if !self.four {
            if npoints == 0 {
                outs.fill(0.0);
                return;
            }
            let max = (npoints - 1) as f64;
            for (o, x) in outs.iter_mut().zip(ins) {
                let idx = ((*x as f64 + self.onset as f64).floor()).clamp(0.0, max);
                *o = a[idx as usize];
            }
            return;
        }
        if npoints < 4 {
            outs.fill(0.0);
            return;
        }
        let maxindex = npoints as i64 - 3;
        for (o, x) in outs.iter_mut().zip(ins) {
            let findex = *x as f64 + self.onset as f64;
            let mut index = findex.floor() as i64;
            let frac: f32;
            if index < 1 {
                index = 1;
                frac = 0.0;
            } else if index > maxindex {
                index = maxindex;
                frac = 1.0;
            } else {
                frac = (findex - index as f64) as f32;
            }
            let i = index as usize;
            let (a0, b, c, d) = (a[i - 1], a[i], a[i + 1], a[i + 2]);
            let cminusb = c - b;
            *o = b + frac * (cminusb - 0.1666667 * (1.0 - frac) * ((d - a0 - 3.0 * cminusb) * frac + (d + 2.0 * a0 - 3.0 * b)));
        }
    }
}

struct TabWriteSig {
    name: Option<Sym>,
    arr: Option<Array>,
    phase: usize,
}
impl Obj for TabWriteSig {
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
        match &*m.sel {
            "bang" => self.phase = 0,
            "start" => self.phase = m.arg_f(0).max(0.0) as usize,
            "stop" => self.phase = usize::MAX,
            "set" => {
                self.name = m.arg_s(0);
                self.arr = lookup(cx, &self.name, "tabwrite~");
            }
            _ => {}
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.arr = dsp_lookup(w, &self.name, "tabwrite~");
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], _: &mut DspCx) {
        let Some(arr) = &self.arr else { return };
        let mut a = arr.borrow_mut();
        if self.phase >= a.len() {
            return;
        }
        let n = ins.len().min(a.len() - self.phase);
        a[self.phase..self.phase + n].copy_from_slice(&ins[..n]);
        self.phase += n;
        if self.phase >= a.len() {
            self.phase = usize::MAX;
        }
    }
}

struct TabPlay {
    name: Option<Sym>,
    arr: Option<Array>,
    phase: usize,
    end: usize,
}
impl Obj for TabPlay {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "bang" => {
                self.phase = 0;
                self.end = usize::MAX;
            }
            "float" | "list" | "start" => {
                self.phase = m.arg_f(0).max(0.0) as usize;
                let n = m.arg_f(1);
                self.end = if n > 0.0 { self.phase + n as usize } else { usize::MAX };
            }
            "stop" => self.phase = usize::MAX,
            "set" => {
                self.name = m.arg_s(0);
                self.arr = lookup(cx, &self.name, "tabplay~");
            }
            _ => {}
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.arr = dsp_lookup(w, &self.name, "tabplay~");
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        outs.fill(0.0);
        let Some(arr) = &self.arr else { return };
        let a = arr.borrow();
        let end = self.end.min(a.len());
        if self.phase >= end {
            return;
        }
        let n = outs.len().min(end - self.phase);
        outs[..n].copy_from_slice(&a[self.phase..self.phase + n]);
        self.phase += n;
        if self.phase >= end {
            self.phase = usize::MAX;
            cx.out(1, Msg::bang());
        }
    }
}

struct TabOsc {
    name: Option<Sym>,
    arr: Option<Array>,
    phase: f64,
    init: f32,
}
impl Obj for TabOsc {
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
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.phase = m.arg_f(0) as f64;
        } else if m.is("set") {
            self.name = m.arg_s(0);
            self.arr = lookup(cx, &self.name, "tabosc4~");
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.arr = dsp_lookup(w, &self.name, "tabosc4~");
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let Some(arr) = &self.arr else {
            outs.fill(0.0);
            return;
        };
        let a = arr.borrow();
        let npoints = a.len();
        let fnpoints = npoints.saturating_sub(3);
        if fnpoints == 0 || !fnpoints.is_power_of_two() {
            outs.fill(0.0);
            return;
        }
        let mask = fnpoints - 1;
        let conv = fnpoints as f64 / cx.w.sr;
        let mut ph = (self.phase - self.phase.floor()) * fnpoints as f64;
        for (o, f) in outs.iter_mut().zip(ins) {
            let i = ph.floor();
            let frac = (ph - i) as f32;
            let idx = (i as i64 as usize) & mask;
            let (a0, b, c, d) = (a[idx], a[idx + 1], a[idx + 2], a[idx + 3]);
            let cminusb = c - b;
            *o = b + frac * (cminusb - 0.1666667 * (1.0 - frac) * ((d - a0 - 3.0 * cminusb) * frac + (d + 2.0 * a0 - 3.0 * b)));
            ph += *f as f64 * conv;
        }
        let p = ph / fnpoints as f64;
        self.phase = p - p.floor();
    }
}

struct TabSend {
    name: Option<Sym>,
    arr: Option<Array>,
}
impl Obj for TabSend {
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
            self.arr = lookup(cx, &self.name, "tabsend~");
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.arr = dsp_lookup(w, &self.name, "tabsend~");
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], _: &mut DspCx) {
        if let Some(arr) = &self.arr {
            let mut a = arr.borrow_mut();
            let n = a.len().min(ins.len());
            a[..n].copy_from_slice(&ins[..n]);
        }
    }
}

struct TabRecv {
    name: Option<Sym>,
    arr: Option<Array>,
}
impl Obj for TabRecv {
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
            self.arr = lookup(cx, &self.name, "tabreceive~");
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.arr = dsp_lookup(w, &self.name, "tabreceive~");
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], _: &mut DspCx) {
        outs.fill(0.0);
        if let Some(arr) = &self.arr {
            let a = arr.borrow();
            let n = a.len().min(outs.len());
            outs[..n].copy_from_slice(&a[..n]);
        }
    }
}

#[allow(dead_code)]
fn unused(_: &[f32]) -> &[f32] {
    sl(&[], 0, 0)
}
