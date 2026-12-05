//! Basic control objects.

use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("bang", |_, _| ok(Bang));
    r.insert("b", |_, _| ok(Bang));
    r.insert("float", |a, _| ok(Float { v: argf(a, 0, 0.0), int: false }));
    r.insert("f", |a, _| ok(Float { v: argf(a, 0, 0.0), int: false }));
    r.insert("int", |a, _| ok(Float { v: argf(a, 0, 0.0).trunc(), int: true }));
    r.insert("i", |a, _| ok(Float { v: argf(a, 0, 0.0).trunc(), int: true }));
    r.insert("symbol", |a, _| ok(Symbol { v: args_sym(a, 0).unwrap_or_else(|| sym("")) }));
    r.insert("trigger", Trigger::new);
    r.insert("t", Trigger::new);
    r.insert("route", Route::new);
    r.insert("select", Select::new);
    r.insert("sel", Select::new);
    r.insert("pack", Pack::new);
    r.insert("unpack", Unpack::new);
    r.insert("spigot", |a, _| ok(Spigot { on: argf(a, 0, 0.0) != 0.0 }));
    r.insert("moses", |a, _| ok(Moses { v: argf(a, 0, 0.0) }));
    r.insert("swap", |a, _| ok(Swap { a: 0.0, b: argf(a, 0, 0.0) }));
    r.insert("change", |a, _| ok(Change { v: argf(a, 0, 0.0) }));
    r.insert("print", Print::new);
    r.insert("loadbang", |_, _| ok(Loadbang));
    r.insert("until", |_, _| ok(Until { running: false, count: 0 }));
    r.insert("value", Value::new);
    r.insert("v", Value::new);
    r.insert("send", Send::new);
    r.insert("s", Send::new);
    r.insert("receive", Receive::new);
    r.insert("r", Receive::new);
    r.insert("makefilename", |a, _| ok(MakeFilename { fmt: args_sym(a, 0).map(|s| s.to_string()).unwrap_or_else(|| "file.%d".into()) }));
    r.insert("random", |a, _| ok(Random { range: argf(a, 0, 1.0), state: 0 }));
    r.insert("inlet", |_, _| ok(Inlet));
    r.insert("outlet", |_, _| ok(Outlet));
    r.insert("inlet~", |a, _| ok(InletSig { method: resample_method(a) }));
    r.insert("outlet~", |a, _| ok(OutletSig { method: resample_method(a) }));
    r.insert("declare", |_, _| ok(Nop(0, 0)));
    r.insert("namecanvas", |_, _| ok(Nop(0, 0)));
    r.insert("pdcontrol", |_, cx| ok(PdControl { dir: cx.dir.to_string_lossy().to_string(), args: vec![] }));
    r.insert("block~", |a, cx| ok(Switch::new(a, false, cx.w)));
    r.insert("switch~", |a, cx| ok(Switch::new(a, true, cx.w)));
    r.insert("realtime", |_, _| ok(Realtime { start: std::time::Instant::now() }));
    r.insert("cputime", |_, _| ok(Realtime { start: std::time::Instant::now() }));
    r.insert("makenote", MakeNote::new);
    r.insert("stripnote", |_, _| ok(StripNote { vel: 0.0 }));
    r.insert("pdcontrol", |_, cx| ok(PdControl { dir: cx.dir.to_string_lossy().to_string(), args: vec![] }));
}

pub struct Nop(pub usize, pub usize);
impl Obj for Nop {
    fn ninlets(&self) -> usize {
        self.0
    }
    fn noutlets(&self) -> usize {
        self.1
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
}

struct Bang;
impl Obj for Bang {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, _: &Msg, cx: &mut Cx) {
        cx.outb(0);
    }
}

struct Float {
    v: f32,
    int: bool,
}
impl Float {
    fn set(&mut self, f: f32) {
        self.v = if self.int { f.trunc() } else { f };
    }
}
impl Obj for Float {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            if let Some(f) = m.as_float() {
                self.set(f);
            }
            return;
        }
        match &*m.sel {
            "bang" => cx.outf(0, self.v),
            "float" => {
                self.set(m.arg_f(0));
                cx.outf(0, self.v)
            }
            "set" => self.set(m.arg_f(0)),
            "list" => {
                if let Some(Atom::F(f)) = m.args.get(1) {
                    self.set(*f);
                }
                self.set(m.arg_f(0));
                cx.outf(0, self.v);
            }
            "symbol" => cx.error("float: no method for 'symbol'"),
            s => cx.error(&format!("float: no method for '{}'", s)),
        }
    }
}

struct Symbol {
    v: Sym,
}
impl Obj for Symbol {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let new = match &*m.sel {
            "bang" => None,
            "symbol" => Some(m.arg_s(0).unwrap_or_else(|| sym(""))),
            "float" | "list" => {
                cx.error("symbol: no method for float");
                return;
            }
            "set" => {
                if let Some(s) = m.arg_s(0) {
                    self.v = s;
                }
                return;
            }
            _ => Some(m.sel.clone()),
        };
        if let Some(s) = new {
            self.v = s;
        }
        if inlet == 0 {
            cx.outsym(0, self.v.clone());
        }
    }
}

#[derive(Clone)]
enum TrigKind {
    F,
    B,
    S,
    L,
    A,
    P,
    ConstF(f32),
    ConstS(Sym),
}

struct Trigger {
    kinds: Vec<TrigKind>,
}
impl Trigger {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let a: Vec<Atom> = if a.is_empty() { vec![Atom::S(sym("a")), Atom::S(sym("a"))] } else { a.to_vec() };
        let kinds = a
            .iter()
            .map(|x| match x {
                Atom::F(f) => TrigKind::ConstF(*f),
                Atom::S(s) => match &**s {
                    "f" | "float" => TrigKind::F,
                    "b" | "bang" => TrigKind::B,
                    "s" | "symbol" => TrigKind::S,
                    "l" | "list" => TrigKind::L,
                    "a" | "anything" => TrigKind::A,
                    "p" | "pointer" => TrigKind::P,
                    _ => TrigKind::ConstS(s.clone()),
                },
                Atom::P(_) => TrigKind::A,
            })
            .collect();
        ok(Trigger { kinds })
    }
}
impl Obj for Trigger {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        self.kinds.len()
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        // Pd: bang/float/symbol/list go through trigger_list, anything through trigger_anything
        let listy = matches!(&*m.sel, "bang" | "float" | "symbol" | "list");
        let argv: &[Atom] = if listy { &m.args } else { &[] };
        for i in (0..self.kinds.len()).rev() {
            if !listy {
                match &self.kinds[i] {
                    TrigKind::B => cx.outb(i),
                    TrigKind::A => cx.out(i, m.clone()),
                    _ => cx.error("trigger: generic messages can only be converted to 'b' or 'a'"),
                }
                continue;
            }
            let o = match &self.kinds[i] {
                TrigKind::B => Msg::bang(),
                TrigKind::F => Msg::float(argv.first().map(|a| a.getf()).unwrap_or(0.0)),
                TrigKind::S => Msg::symbol(match argv.first() {
                    Some(Atom::S(s)) => s.clone(),
                    Some(Atom::F(_)) => sym("float"),
                    Some(Atom::P(_)) => sym(""),
                    None => sym("symbol"),
                }),
                TrigKind::L => Msg::list(argv.to_vec()),
                TrigKind::A | TrigKind::P => m.clone(),
                TrigKind::ConstF(f) => Msg::float(*f),
                TrigKind::ConstS(s) => Msg::symbol(s.clone()),
            };
            cx.out(i, o);
        }
    }
}

struct Route {
    keys: Vec<Atom>,
    float_mode: bool,
}
impl Route {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let keys = if a.is_empty() { vec![Atom::F(0.0)] } else { a.to_vec() };
        let float_mode = matches!(keys[0], Atom::F(_));
        ok(Route { keys, float_mode })
    }
}
impl Obj for Route {
    fn ninlets(&self) -> usize {
        if self.keys.len() == 1 {
            2
        } else {
            1
        }
    }
    fn noutlets(&self) -> usize {
        self.keys.len() + 1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            if let Some(a) = m.to_list().into_iter().next() {
                self.keys[0] = a;
            }
            return;
        }
        let n = self.keys.len();
        let listy = matches!(&*m.sel, "bang" | "float" | "symbol" | "list");
        // emit "rest" the way Pd does: symbol head -> anything, else list
        fn rest(cx: &mut Cx, i: usize, r: &[Atom]) {
            match r.first() {
                Some(Atom::S(s)) => cx.out(i, Msg::new(s.clone(), r[1..].to_vec())),
                _ => cx.outlist(i, r.to_vec()),
            }
        }
        if !listy {
            // route_anything
            if !self.float_mode {
                if let Some(i) = self.keys.iter().position(|k| k.s() == Some(&m.sel)) {
                    rest(cx, i, &m.args);
                    return;
                }
            }
            cx.out(n, m.clone());
            return;
        }
        let argv = &m.args;
        if self.float_mode {
            if let Some(Atom::F(f)) = argv.first() {
                if let Some(i) = self.keys.iter().position(|k| k.f() == Some(*f)) {
                    rest(cx, i, &argv[1..]);
                    return;
                }
            }
        } else {
            let want = match (argv.len(), argv.first()) {
                (0, _) => "bang",
                (1, Some(Atom::F(_))) => "float",
                (1, _) => "symbol",
                _ => "list",
            };
            if let Some(i) = self.keys.iter().position(|k| k.s().map(|s| &**s) == Some(want)) {
                match want {
                    "bang" => cx.outb(i),
                    "float" | "symbol" => cx.out(i, Msg::list(argv.clone())),
                    _ => rest(cx, i, argv),
                }
                return;
            }
        }
        cx.outlist(n, argv.clone());
    }
}

struct Select {
    keys: Vec<Atom>,
}
impl Select {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let keys: Vec<Atom> = if a.is_empty() { vec![Atom::F(0.0)] } else { a.to_vec() };
        // all keys take the type of the first one
        let keys = match keys[0] {
            Atom::F(_) => keys.iter().map(|k| Atom::F(k.getf())).collect(),
            _ => keys.iter().map(|k| match k { Atom::S(s) => Atom::S(s.clone()), _ => Atom::S(sym("")) }).collect(),
        };
        ok(Select { keys })
    }
}
impl Obj for Select {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        if self.keys.len() == 1 {
            2
        } else {
            1
        }
    }
    fn noutlets(&self) -> usize {
        self.keys.len() + 1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let v = match &*m.sel {
            "float" => Atom::F(m.arg_f(0)),
            "symbol" => Atom::S(m.arg_s(0).unwrap_or_else(|| sym(""))),
            "list" => m.args[0].clone(),
            _ => {
                cx.error(&format!("select: no method for '{}'", m.sel));
                return;
            }
        };
        if inlet == 1 {
            self.keys[0] = v;
            return;
        }
        for (i, k) in self.keys.iter().enumerate() {
            if *k == v {
                cx.outb(i);
                return;
            }
        }
        cx.out(self.keys.len(), m.clone());
    }
}

struct Pack {
    v: Vec<Atom>,
}
impl Pack {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let a: Vec<Atom> = if a.is_empty() { vec![Atom::F(0.0), Atom::F(0.0)] } else { a.to_vec() };
        let v = a
            .iter()
            .map(|x| match x {
                Atom::S(s) if &**s == "s" || &**s == "symbol" => Atom::S(sym("symbol")),
                Atom::S(_) => Atom::F(0.0),
                f => f.clone(),
            })
            .collect();
        ok(Pack { v })
    }
}
impl Obj for Pack {
    fn ninlets(&self) -> usize {
        self.v.len()
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "bang" => {}
            "float" | "symbol" => self.v[inlet] = m.args[0].clone(),
            "list" if inlet == 0 => {
                for (i, a) in m.args.iter().enumerate().take(self.v.len()) {
                    self.v[i] = a.clone();
                }
            }
            "set" => {
                for (i, a) in m.args.iter().enumerate().take(self.v.len()) {
                    self.v[i] = a.clone();
                }
                return;
            }
            "list" => self.v[inlet] = m.args[0].clone(),
            s if inlet > 0 => self.v[inlet] = Atom::S(sym(s)),
            _ => {
                // anything into the left inlet: selector becomes first element
                let l = m.to_list();
                for (i, a) in l.iter().enumerate().take(self.v.len()) {
                    self.v[i] = a.clone();
                }
            }
        }
        if inlet == 0 {
            cx.outlist(0, self.v.clone());
        }
    }
}

struct Unpack {
    n: usize,
}
impl Unpack {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        ok(Unpack { n: if a.is_empty() { 2 } else { a.len() } })
    }
}
impl Obj for Unpack {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        self.n
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let l = m.to_list();
        for i in (0..l.len().min(self.n)).rev() {
            match &l[i] {
                Atom::F(f) => cx.outf(i, *f),
                Atom::S(s) => cx.outsym(i, s.clone()),
                Atom::P(p) => cx.out(i, Msg::pointer(p.clone())),
            }
        }
    }
}

struct Spigot {
    on: bool,
}
impl Obj for Spigot {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.on = m.arg_f(0) != 0.0;
        } else if self.on {
            cx.out(0, m.clone());
        }
    }
}

struct Moses {
    v: f32,
}
impl Obj for Moses {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.v = m.arg_f(0);
            return;
        }
        if m.is("list") {
            if let Some(Atom::F(f)) = m.args.get(1) {
                self.v = *f;
            }
        }
        let f = m.arg_f(0);
        cx.outf(if f < self.v { 0 } else { 1 }, f);
    }
}

struct Swap {
    a: f32,
    b: f32,
}
impl Obj for Swap {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.b = m.arg_f(0);
            return;
        }
        if m.is("list") {
            if let Some(Atom::F(f)) = m.args.get(1) {
                self.b = *f;
            }
        }
        if !m.is_bang() {
            self.a = m.arg_f(0);
        }
        cx.outf(1, self.a);
        cx.outf(0, self.b);
    }
}

struct Change {
    v: f32,
}
impl Obj for Change {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "bang" => cx.outf(0, self.v),
            "set" => self.v = m.arg_f(0),
            _ => {
                let f = m.arg_f(0);
                if f != self.v {
                    self.v = f;
                    cx.outf(0, f);
                }
            }
        }
    }
}

pub struct Print {
    pub prefix: String,
}
impl Print {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let prefix = if a.is_empty() {
            "print".to_string()
        } else if a.first().and_then(|x| x.s()).map(|s| &**s == "-n") == Some(true) {
            String::new()
        } else {
            a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ")
        };
        ok(Print { prefix })
    }
}
impl Obj for Print {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let body = match &*m.sel {
            "float" => m.to_string(),
            "list" => {
                if matches!(m.args.first(), Some(Atom::F(_))) {
                    m.to_string()
                } else {
                    format!("list {}", m)
                }
            }
            "symbol" => format!("symbol {}", print_sym(&m.arg_s(0).unwrap_or_else(|| sym("")))),
            "pointer" if matches!(m.args.as_slice(), [Atom::P(_)]) => "(pointer)".to_string(),
            _ => m.to_string(),
        };
        if self.prefix.is_empty() {
            cx.post(&body);
        } else {
            cx.post(&format!("{}: {}", self.prefix, body));
        }
    }
}

struct Loadbang;
impl Obj for Loadbang {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("loadbang") || m.is_bang() {
            cx.outb(0);
        }
    }
    fn loadbang(&mut self, cx: &mut Cx) {
        cx.outb(0);
    }
}

struct Until {
    running: bool,
    count: i64,
}
impl Obj for Until {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.running = false;
            return;
        }
        self.running = true;
        self.count = match m.as_float() {
            Some(f) => f.max(0.0) as i64,
            None => -1,
        };
        self.resume(cx);
    }
    fn resume(&mut self, cx: &mut Cx) {
        if !self.running || self.count == 0 {
            self.running = false;
            return;
        }
        if self.count > 0 {
            self.count -= 1;
        }
        cx.outb(0);
        cx.repeat();
    }
}

struct Value {
    name: Option<Sym>,
    cell: Rc<Cell<f32>>,
}
impl Value {
    fn new(a: &[Atom], cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let name = args_sym(a, 0);
        let cell = match &name {
            Some(n) => cx.w.value(n),
            None => Rc::new(Cell::new(0.0)),
        };
        ok(Value { name, cell })
    }
}
impl Obj for Value {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        if self.name.is_some() {
            1
        } else {
            2
        }
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 || m.is("set") && m.args.first().and_then(|a| a.s()).is_some() {
            if let Some(s) = m.arg_s(0) {
                self.cell = cx.w.value(&s);
                self.name = Some(s);
            }
            return;
        }
        match &*m.sel {
            "bang" => cx.outf(0, self.cell.get()),
            "float" => self.cell.set(m.arg_f(0)),
            "list" => self.cell.set(m.arg_f(0)),
            _ => {}
        }
    }
}

struct Send {
    name: Option<Sym>,
}
impl Send {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        ok(Send { name: args_sym(a, 0) })
    }
}
impl Obj for Send {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.name = m.arg_s(0);
            return;
        }
        if let Some(n) = &self.name {
            if cx.w.receivers.contains_key(n) || &**n == "pd" {
                cx.send(n.clone(), m.clone());
            }
        }
    }
}

struct Receive {
    name: Option<Sym>,
}
impl Receive {
    fn new(a: &[Atom], cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let name = args_sym(a, 0);
        if let Some(n) = &name {
            cx.w.bind(n, cx.id);
        }
        ok(Receive { name })
    }
}
impl Obj for Receive {
    fn ninlets(&self) -> usize {
        if self.name.is_none() {
            1
        } else {
            0
        }
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("set") {
            if let Some(n) = &self.name {
                cx.unbind(n);
            }
            self.name = m.arg_s(0);
            if let Some(n) = &self.name {
                cx.bind(n);
            }
        }
    }
    fn receive(&mut self, m: &Msg, cx: &mut Cx) {
        cx.out(0, m.clone());
    }
}

/// C printf-style formatting of one atom (enough for makefilename).
pub fn format_one(fmt: &str, a: Option<&Atom>) -> String {
    let mut out = String::new();
    let chars: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    let mut used = false;
    while i < chars.len() {
        if chars[i] == '%' && i + 1 < chars.len() {
            if chars[i + 1] == '%' {
                out.push('%');
                i += 2;
                continue;
            }
            let mut j = i + 1;
            let mut flags = String::new();
            while j < chars.len() && "-+ 0#".contains(chars[j]) {
                flags.push(chars[j]);
                j += 1;
            }
            let mut width = String::new();
            while j < chars.len() && chars[j].is_ascii_digit() {
                width.push(chars[j]);
                j += 1;
            }
            let mut prec: Option<usize> = None;
            if j < chars.len() && chars[j] == '.' {
                j += 1;
                let mut p = String::new();
                while j < chars.len() && chars[j].is_ascii_digit() {
                    p.push(chars[j]);
                    j += 1;
                }
                prec = Some(p.parse().unwrap_or(0));
            }
            while j < chars.len() && "lh".contains(chars[j]) {
                j += 1;
            }
            if j >= chars.len() || used {
                out.extend(&chars[i..j.min(chars.len())]);
                i = j;
                continue;
            }
            let conv = chars[j];
            let w: usize = width.parse().unwrap_or(0);
            let f = a.map(|a| a.getf()).unwrap_or(0.0);
            let body = match conv {
                'd' | 'i' | 'u' => format!("{}", f as i64),
                'x' => format!("{:x}", f as i64),
                'X' => format!("{:X}", f as i64),
                'o' => format!("{:o}", f as i64),
                'c' => char::from_u32(f as u32).map(|c| c.to_string()).unwrap_or_default(),
                'f' | 'F' => format!("{:.*}", prec.unwrap_or(6), f),
                'e' => format!("{:.*e}", prec.unwrap_or(6), f),
                'g' => fmt_g(f),
                's' => match a {
                    Some(Atom::S(s)) => s.to_string(),
                    Some(x) => x.to_string(),
                    None => String::new(),
                },
                _ => String::new(),
            };
            used = true;
            let padded = if body.len() >= w {
                body
            } else if flags.contains('-') {
                format!("{:<w$}", body, w = w)
            } else if flags.contains('0') && conv != 's' {
                let (sign, digits) = if let Some(d) = body.strip_prefix('-') { ("-", d.to_string()) } else { ("", body.clone()) };
                format!("{}{:0>w$}", sign, digits, w = w - sign.len())
            } else {
                format!("{:>w$}", body, w = w)
            };
            out.push_str(&padded);
            i = j + 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

struct MakeFilename {
    fmt: String,
}
impl Obj for MakeFilename {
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
            if let Some(s) = m.arg_s(0) {
                self.fmt = s.to_string();
            }
            return;
        }
        let l = m.to_list();
        let s = format_one(&self.fmt, l.first());
        cx.outsym(0, sym(&s));
    }
}

struct Random {
    range: f32,
    state: u32,
}
static RANDOM_SEED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1489853723);
impl Obj for Random {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.range = m.arg_f(0);
            return;
        }
        if self.state == 0 {
            let s = RANDOM_SEED.fetch_add(0, std::sync::atomic::Ordering::Relaxed);
            let s = s.wrapping_mul(435898247).wrapping_add(938284287);
            RANDOM_SEED.store(s, std::sync::atomic::Ordering::Relaxed);
            self.state = s & 0x7fffffff;
            if self.state == 0 {
                self.state = 1;
            }
        }
        match &*m.sel {
            "seed" => self.state = m.arg_f(0) as i32 as u32,
            _ => {
                let n = self.range as i32;
                let nval = if n < 1 {
                    0
                } else {
                    self.state = self.state.wrapping_mul(472940017).wrapping_add(832416023);
                    ((n as f64) * (self.state as f64) * (1.0 / 4294967296.0)) as i32
                };
                cx.outf(0, nval as f32);
            }
        }
    }
}

/// [inlet]: forwards messages from the subpatch box into the subpatch.
pub struct Inlet;
impl Obj for Inlet {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        cx.out(0, m.clone());
    }
}
pub struct Outlet;
impl Obj for Outlet {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        cx.out(0, m.clone());
    }
}
/// [inlet~]: signal passes through; non-float messages go out the right outlet.
/// Up/downsampling method of an inlet~ / outlet~ in a resampled subpatch (Pd's
/// symbol2resamplemethod): 0 pad, 1 hold, 2 linear; -1 the default.
fn resample_method(a: &[Atom]) -> i32 {
    let mut m = -1;
    for x in a {
        if let Atom::S(s) = x {
            match &**s {
                "hold" => m = 1,
                "lin" | "linear" => m = 2,
                "pad" => m = 0,
                _ => {}
            }
        }
    }
    m
}

pub struct InletSig {
    pub method: i32,
}
impl Obj for InletSig {
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn mc(&self) -> Mc {
        Mc::Wrap
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        cx.out(1, m.clone());
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], _: &mut DspCx) {
        outs.copy_from_slice(ins);
    }
}
pub struct OutletSig {
    pub method: i32,
}
impl Obj for OutletSig {
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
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
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        cx.out(0, m.clone());
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], _: &mut DspCx) {
        outs.copy_from_slice(ins);
    }
}

struct PdControl {
    dir: String,
    #[allow(dead_code)]
    args: Vec<Atom>,
}
impl Obj for PdControl {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "dir" => cx.outsym(0, sym(&self.dir)),
            "browse" => {}
            _ => {}
        }
    }
}

/// [switch~] / [block~].  Only on/off switching is supported; block sizes other than 64 are not.
/// [block~] / [switch~]: the block size, overlap, resampling and on/off of its canvas.
/// The engine reads and steps the shared state (Pd's t_block) as it runs the canvas.
struct Switch {
    st: Rc<RefCell<BlockState>>,
}
impl Switch {
    fn new(a: &[Atom], switched: bool, w: &mut World) -> Switch {
        let mut st = BlockState { switched, on: !switched, period: 1, frequency: 1, ..Default::default() };
        st.set(argf(a, 0, 0.0), argf(a, 1, 0.0), argf(a, 2, 0.0), argf(a, 3, 0.0), w);
        Switch { st: Rc::new(RefCell::new(st)) }
    }
}
impl Obj for Switch {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let mut st = self.st.borrow_mut();
        if m.is("set") {
            st.set(m.arg_f(0), m.arg_f(1), m.arg_f(2), m.arg_f(3), cx.w);
            cx.w.dsp_dirty = true;
        } else if m.is_bang() {
            // switch~ off: run the subpatch's DSP once now
            if st.switched && !st.on && cx.w.dsp_on {
                cx.w.switch_bang.push(cx.me);
            } else if !st.switched {
                cx.error("[block~]: bang has no effect");
            } else if st.on {
                cx.error("[switch~]: bang has no effect at on-state");
            } else {
                cx.error("[switch~]: bang has no effect if DSP is off");
            }
        } else if let Some(f) = m.as_float() {
            if st.switched {
                let was = st.on;
                st.on = f != 0.0;
                // back in step with the inlet prolog and outlet epilog
                if !was && st.reblock {
                    st.phase = (cx.w.dsp_phase as i64) & (st.period - 1);
                }
            }
        } else {
            cx.error(&format!("{}: no method for '{}'", if st.switched { "switch~" } else { "block~" }, m.sel));
        }
    }
    fn block_state(&self) -> Option<Rc<RefCell<BlockState>>> {
        Some(self.st.clone())
    }
}

struct Realtime {
    start: std::time::Instant,
}
impl Obj for Realtime {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, _: &Msg, cx: &mut Cx) {
        if inlet == 0 {
            self.start = std::time::Instant::now();
        } else {
            cx.outf(0, self.start.elapsed().as_secs_f64() as f32 * 1000.0);
        }
    }
}

struct MakeNote {
    vel: f32,
    dur: f32,
    pending: Vec<(u32, f32)>,
    next: u32,
}
impl MakeNote {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        ok(MakeNote { vel: argf(a, 0, 0.0), dur: argf(a, 1, 0.0), pending: vec![], next: 0 })
    }
}
impl Obj for MakeNote {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        3
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        match inlet {
            1 => self.vel = m.arg_f(0),
            2 => self.dur = m.arg_f(0),
            _ => match &*m.sel {
                "stop" | "flush" => {
                    for (tag, pitch) in std::mem::take(&mut self.pending) {
                        cx.unclock(tag);
                        cx.outf(1, 0.0);
                        cx.outf(0, pitch);
                    }
                }
                "clear" => {
                    for (tag, _) in std::mem::take(&mut self.pending) {
                        cx.unclock(tag);
                    }
                }
                _ => {
                    if m.is("list") {
                        if let Some(Atom::F(d)) = m.args.get(2) {
                            self.dur = *d;
                        }
                        if let Some(Atom::F(v)) = m.args.get(1) {
                            self.vel = *v;
                        }
                    }
                    let pitch = m.arg_f(0);
                    cx.outf(1, self.vel);
                    cx.outf(0, pitch);
                    if self.vel != 0.0 {
                        self.next = self.next.wrapping_add(1);
                        let tag = self.next;
                        self.pending.push((tag, pitch));
                        cx.clock(tag, self.dur.max(0.0) as f64);
                    }
                }
            },
        }
    }
    fn clock(&mut self, tag: u32, cx: &mut Cx) {
        if let Some(p) = self.pending.iter().position(|x| x.0 == tag) {
            let (_, pitch) = self.pending.remove(p);
            cx.outf(1, 0.0);
            cx.outf(0, pitch);
        }
    }
}

struct StripNote {
    vel: f32,
}
impl Obj for StripNote {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.vel = m.arg_f(0);
            return;
        }
        if m.is("list") {
            self.vel = m.arg_f(1);
        }
        if self.vel != 0.0 {
            cx.outf(1, self.vel);
            cx.outf(0, m.arg_f(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fmt() {
        assert_eq!(format_one("file.%d", Some(&Atom::F(3.0))), "file.3");
        assert_eq!(format_one("%03d.wav", Some(&Atom::F(7.0))), "007.wav");
        assert_eq!(format_one("sym-%s", Some(&Atom::S(sym("x")))), "sym-x");
        assert_eq!(format_one("100%%", None), "100%");
    }
}
