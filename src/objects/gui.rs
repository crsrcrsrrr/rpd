//! Message boxes, atom boxes and IEM GUIs.  There is no display, so GUIs behave as
//! value holders that pass messages through (and honour send/receive names and init).

use super::*;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("bng", |a, cx| Iem::new(IemKind::Bng, a, cx));
    r.insert("tgl", |a, cx| Iem::new(IemKind::Tgl, a, cx));
    r.insert("nbx", |a, cx| Iem::new(IemKind::Nbx, a, cx));
    r.insert("hsl", |a, cx| Iem::new(IemKind::Slider, a, cx));
    r.insert("vsl", |a, cx| Iem::new(IemKind::Slider, a, cx));
    r.insert("hradio", |a, cx| Iem::new(IemKind::Radio, a, cx));
    r.insert("vradio", |a, cx| Iem::new(IemKind::Radio, a, cx));
    r.insert("hdl", |a, cx| Iem::new(IemKind::Radio, a, cx));
    r.insert("vdl", |a, cx| Iem::new(IemKind::Radio, a, cx));
    r.insert("vu", |a, cx| Iem::new(IemKind::Vu, a, cx));
    r.insert("cnv", |a, cx| Iem::new(IemKind::Cnv, a, cx));
    r.insert("my_canvas", |a, cx| Iem::new(IemKind::Cnv, a, cx));
    r.insert("knob", |a, cx| Iem::new(IemKind::Knob, a, cx));
}

pub struct MsgBox {
    t: Vec<TAtom>,
    d0: f32,
}

impl MsgBox {
    pub fn new(t: Vec<TAtom>, d0: f32) -> MsgBox {
        MsgBox { t, d0 }
    }
    fn eval(&self, args: &[Atom], cx: &mut Cx) {
        let mut env = Vec::with_capacity(args.len() + 1);
        env.push(Atom::F(self.d0));
        env.extend_from_slice(args);
        let mut target: Option<Option<Sym>> = None; // None = outlet; Some(name) after a semicolon
        let mut cur: Vec<Atom> = vec![];
        let mut need_target = false;
        let flush = |cur: &mut Vec<Atom>, target: &Option<Option<Sym>>, cx: &mut Cx| {
            if cur.is_empty() {
                return;
            }
            let m = Msg::from_atoms(std::mem::take(cur));
            match target {
                None => cx.out(0, m),
                Some(Some(name)) => cx.send(name.clone(), m),
                Some(None) => {}
            }
        };
        for a in &self.t {
            match a {
                TAtom::Semi => {
                    flush(&mut cur, &target, cx);
                    need_target = true;
                }
                TAtom::Comma => flush(&mut cur, &target, cx),
                _ => {
                    if let TAtom::Dollar(n) = a {
                        if *n > args.len() {
                            cx.error(&format!("${}: argument number out of range", n));
                        }
                    }
                    let v = expand_one(a, &env);
                    if need_target {
                        need_target = false;
                        target = Some(match v {
                            Atom::S(s) => Some(s),
                            _ => None,
                        });
                    } else {
                        cur.push(v);
                    }
                }
            }
        }
        flush(&mut cur, &target, cx);
    }
}

impl Obj for MsgBox {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "set" => self.t = to_template(&m.args),
            "add" => {
                self.t.extend(to_template(&m.args));
                self.t.push(TAtom::Semi);
            }
            "add2" => self.t.extend(to_template(&m.args)),
            "addcomma" => self.t.push(TAtom::Comma),
            "addsemi" => self.t.push(TAtom::Semi),
            "adddollar" => self.t.push(TAtom::Dollar(m.arg_f(0) as usize)),
            "adddollsym" => {
                if let Some(s) = m.arg_s(0) {
                    self.t.push(TAtom::DollSym(sym(&format!("${}", s))));
                }
            }
            "click" | "bang" => self.eval(&[], cx),
            "float" | "symbol" | "list" => self.eval(&m.args, cx),
            _ => self.eval(&m.args, cx),
        }
    }
}

/// [floatatom], [symbolatom], [listbox]
pub struct AtomBox {
    kind: u8, // 0 float, 1 symbol, 2 list
    v: Vec<A>,
    min: f32,
    max: f32,
    snd: Option<Sym>,
    rcv: Option<Sym>,
}

use crate::atom::Atom as A;

impl AtomBox {
    /// `a` holds the record after "#X floatatom": x y width min max flag label rcv snd ...
    pub fn new(kind: &str, a: &[A], w: &mut World, id: ObjId) -> AtomBox {
        let kind = match kind {
            "floatatom" => 0,
            "symbolatom" => 1,
            _ => 2,
        };
        let rcv = gui_name(a.get(7));
        let snd = gui_name(a.get(8));
        if let Some(r) = &rcv {
            w.bind(r, id);
        }
        AtomBox {
            kind,
            v: match kind {
                0 => vec![A::F(0.0)],
                1 => vec![A::S(sym(""))],
                _ => vec![],
            },
            min: argf(a, 3, 0.0),
            max: argf(a, 4, 0.0),
            snd,
            rcv,
        }
    }
    fn output(&self, cx: &mut Cx) {
        let m = match self.kind {
            0 => Msg::float(self.v[0].getf()),
            1 => Msg::symbol(self.v[0].s().cloned().unwrap_or_else(|| sym(""))),
            _ => Msg::list(self.v.clone()),
        };
        cx.out(0, m.clone());
        if let Some(s) = &self.snd {
            if Some(s) != self.rcv.as_ref() {
                cx.send(s.clone(), m);
            }
        }
    }
    fn set(&mut self, m: &Msg) {
        match self.kind {
            0 => {
                self.v = vec![A::F(m.arg_f(0))];
            }
            1 => {
                let s = match &*m.sel {
                    "symbol" | "set" | "list" => m.args.first().cloned().unwrap_or(A::S(sym(""))),
                    _ => A::S(m.sel.clone()),
                };
                self.v = vec![s];
            }
            _ => self.v = m.to_list(),
        }
    }
}

impl Obj for AtomBox {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "bang" => self.output(cx),
            "set" => {
                let mm = Msg::from_atoms(m.args.clone());
                self.set(&mm)
            }
            _ => {
                self.set(m);
                self.output(cx);
            }
        }
    }
    fn gui_value(&self) -> Option<Vec<A>> {
        Some(self.v.clone())
    }
}

#[derive(PartialEq, Clone, Copy)]
enum IemKind {
    Bng,
    Tgl,
    Nbx,
    Slider,
    Radio,
    Vu,
    Cnv,
    Knob,
}

struct Iem {
    kind: IemKind,
    val: f32,
    min: f32,
    max: f32,
    n: f32,
    nonzero: f32,
    init: bool,
    snd: Option<Sym>,
    rcv: Option<Sym>,
    /// number of times a [bng] fired (the editor flashes on change)
    bangs: u32,
    /// [cnv]: background set by a `color` message (0xRRGGBB), for the editor
    bg: Option<u32>,
}

impl Iem {
    fn new(kind: IemKind, a: &[A], cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let mut o = Iem { kind, val: 0.0, min: 0.0, max: 127.0, n: 8.0, nonzero: 1.0, init: false, snd: None, rcv: None, bangs: 0, bg: None };
        if !a.is_empty() {
            match kind {
                IemKind::Bng => {
                    o.init = argf(a, 3, 0.0) != 0.0;
                    o.snd = gui_name(a.get(4));
                    o.rcv = gui_name(a.get(5));
                }
                IemKind::Tgl => {
                    o.init = argf(a, 1, 0.0) != 0.0;
                    o.snd = gui_name(a.get(2));
                    o.rcv = gui_name(a.get(3));
                    o.nonzero = argf(a, 13, 1.0);
                    if o.nonzero == 0.0 {
                        o.nonzero = 1.0;
                    }
                    if o.init && argf(a, 12, 0.0) != 0.0 {
                        o.val = o.nonzero;
                    }
                }
                IemKind::Nbx => {
                    o.min = argf(a, 2, -1e37);
                    o.max = argf(a, 3, 1e37);
                    o.init = argf(a, 5, 0.0) != 0.0;
                    o.snd = gui_name(a.get(6));
                    o.rcv = gui_name(a.get(7));
                    if o.init {
                        o.val = argf(a, 16, 0.0);
                    }
                }
                IemKind::Slider => {
                    let w = argf(a, 0, 128.0);
                    o.min = argf(a, 2, 0.0);
                    o.max = argf(a, 3, 127.0);
                    o.init = argf(a, 5, 0.0) != 0.0;
                    o.snd = gui_name(a.get(6));
                    o.rcv = gui_name(a.get(7));
                    if o.init {
                        // Pd rounds the saved position (in 1/100 pixel) down to whole pixels
                        let pos = ((argf(a, 16, 0.0) as i32) / 100) as f64;
                        let span = (w as f64 - 1.0).max(1.0);
                        let log = argf(a, 4, 0.0) != 0.0;
                        let (min, max) = (o.min as f64, o.max as f64);
                        let v = if log && min > 0.0 && max > 0.0 {
                            min * ((max / min).ln() / span * pos).exp()
                        } else {
                            pos * (max - min) / span + min
                        };
                        o.val = if v.abs() < 1e-10 { 0.0 } else { v as f32 };
                    }
                }
                IemKind::Radio => {
                    o.init = argf(a, 2, 0.0) != 0.0;
                    o.n = argf(a, 3, 8.0).max(1.0);
                    o.snd = gui_name(a.get(4));
                    o.rcv = gui_name(a.get(5));
                    if o.init {
                        o.val = argf(a, 14, 0.0);
                    }
                }
                IemKind::Vu => o.rcv = gui_name(a.get(2)),
                IemKind::Cnv => {
                    o.snd = gui_name(a.get(3));
                    o.rcv = gui_name(a.get(4));
                }
                IemKind::Knob => {
                    o.min = argf(a, 1, 0.0);
                    o.max = argf(a, 2, 127.0);
                    o.init = argf(a, 3, 0.0) != 0.0;
                    o.snd = gui_name(a.get(4));
                    o.rcv = gui_name(a.get(5));
                }
            }
        }
        if kind == IemKind::Vu {
            o.val = -101.0; // meter starts empty, as in Pd
        }
        if let Some(r) = &o.rcv {
            cx.w.bind(r, cx.id);
        }
        ok(o)
    }
    fn clip(&self, f: f32) -> f32 {
        match self.kind {
            // [hsl]/[vsl] pass values on unclipped (Pd 0.46+); only the knob's drawn position is clipped
            IemKind::Nbx | IemKind::Knob => {
                let (lo, hi) = if self.min <= self.max { (self.min, self.max) } else { (self.max, self.min) };
                f.max(lo).min(hi)
            }
            IemKind::Radio => f,
            _ => f,
        }
    }
    fn output(&mut self, cx: &mut Cx) {
        if self.kind == IemKind::Bng {
            self.bangs = self.bangs.wrapping_add(1);
        }
        let m = if self.kind == IemKind::Bng { Msg::bang() } else { Msg::float(self.val) };
        cx.out(0, m.clone());
        if let Some(s) = &self.snd {
            if Some(s) != self.rcv.as_ref() {
                cx.send(s.clone(), m);
            }
        }
    }
}

impl Obj for Iem {
    fn ninlets(&self) -> usize {
        match self.kind {
            IemKind::Cnv => 0,
            IemKind::Vu => 2,
            _ => 1,
        }
    }
    fn noutlets(&self) -> usize {
        match self.kind {
            IemKind::Cnv => 0,
            IemKind::Vu => 2,
            _ => 1,
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        match self.kind {
            // [cnv] has no inlets: messages come through its receive name
            IemKind::Cnv => {
                match &*m.sel {
                    "color" => {
                        if let Some(c) = m.args.first().and_then(crate::gui::iem_msg_color) {
                            self.bg = Some(c);
                        }
                    }
                    "receive" => {
                        if let Some(r) = &self.rcv {
                            cx.unbind(r);
                        }
                        self.rcv = gui_name(m.args.first());
                        if let Some(r) = &self.rcv {
                            cx.bind(r);
                        }
                    }
                    _ => {}
                }
                return;
            }
            IemKind::Vu => {
                if let Some(f) = m.as_float() {
                    if inlet == 0 {
                        self.val = f;
                    }
                    cx.outf(inlet, f);
                }
                return;
            }
            IemKind::Bng => {
                match &*m.sel {
                    "init" => self.init = m.arg_f(0) != 0.0,
                    "send" => self.snd = gui_name(m.args.first()),
                    "receive" => {}
                    "set" | "size" | "flashtime" | "color" | "label" | "label_pos" | "label_font" | "pos" | "delta" | "vis_size" | "get_pos" => {}
                    _ => self.output(cx),
                }
                return;
            }
            _ => {}
        }
        match &*m.sel {
            // the editor: a number typed into [nbx] (Pd doesn't clip it, compatibility >= 0.53)
            "__typed" => {
                self.val = m.arg_f(0);
                self.output(cx);
            }
            "bang" => {
                if self.kind == IemKind::Tgl {
                    self.val = if self.val != 0.0 { 0.0 } else { self.nonzero };
                }
                self.output(cx);
            }
            "float" | "list" => {
                let f = m.arg_f(0);
                if self.kind == IemKind::Tgl && f != 0.0 {
                    self.nonzero = f;
                }
                self.val = self.clip(f);
                self.output(cx);
            }
            "set" => {
                let f = m.arg_f(0);
                if self.kind == IemKind::Tgl && f != 0.0 {
                    self.nonzero = f;
                }
                self.val = self.clip(f);
            }
            "nonzero" => self.nonzero = m.arg_f(0),
            "range" => {
                self.min = m.arg_f(0);
                self.max = m.arg_f(1);
            }
            "number" => self.n = m.arg_f(0).max(1.0),
            "init" => self.init = m.arg_f(0) != 0.0,
            "send" => self.snd = gui_name(m.args.first()),
            "receive" => {
                if let Some(r) = &self.rcv {
                    cx.unbind(r);
                }
                self.rcv = gui_name(m.args.first());
                if let Some(r) = &self.rcv {
                    cx.bind(r);
                }
            }
            _ => {}
        }
    }
    fn gui_value(&self) -> Option<Vec<A>> {
        let v = A::F(if self.kind == IemKind::Bng { self.bangs as f32 } else { self.val });
        match (self.kind, self.bg) {
            // 24-bit colours are exact in an f32
            (IemKind::Cnv, Some(c)) => Some(vec![v, A::F(c as f32)]),
            _ => Some(vec![v]),
        }
    }
    fn loadbang(&mut self, cx: &mut Cx) {
        if self.init && !matches!(self.kind, IemKind::Cnv | IemKind::Vu) {
            self.output(cx);
        }
    }
}
