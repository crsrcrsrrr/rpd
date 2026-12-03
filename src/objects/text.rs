//! [text define/get/set/size/insert/delete/fromlist/tolist], [qlist], [textfile].
//! A text is a flat atom list where the symbols ";" and "," separate messages.

use super::*;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub type Text = Rc<RefCell<Vec<Atom>>>;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("text", |a, cx| {
        let (sub, rest): (&str, &[Atom]) = match a.first() {
            Some(Atom::S(s)) => (s, &a[1..]),
            _ => ("define", a),
        };
        let rest: Vec<Atom> = rest.iter().filter(|x| !matches!(x, Atom::S(s) if s.starts_with('-'))).cloned().collect();
        let name = args_sym(&rest, 0);
        match sub {
            "define" => {
                let name = name.unwrap_or_else(|| sym(&format!("text{}", cx.id)));
                let t: Text = cx.w.texts.entry(name.clone()).or_default().clone();
                cx.w.bind(&name, cx.id);
                ok(TextDefine { t, dir: cx.dir.to_path_buf() })
            }
            "get" | "set" | "size" | "insert" | "delete" | "fromlist" | "tolist" => {
                // get: start field (-1 = whole line), field count; set: line, field (-1 = whole line);
                // insert: line
                let (d1, d2) = match sub {
                    "get" => (-1.0, 1.0),
                    "set" => (0.0, -1.0),
                    _ => (0.0, 0.0),
                };
                ok(TextOp { op: sub.to_string(), name, n: argf(&rest, 1, d1), field: argf(&rest, 2, d2) })
            },
            "sequence" | "search" => Err(format!("text {}: not implemented", sub)),
            _ => Err(format!("text {}: unknown function", sub)),
        }
    });
    r.insert("qlist", |_, cx| ok(QList { t: Rc::new(RefCell::new(vec![])), onset: END, dir: cx.dir.to_path_buf(), tempo: 1.0, rewound: false, innext: false }));
    r.insert("textfile", |_, cx| ok(TextFile { t: Rc::new(RefCell::new(vec![])), onset: END, dir: cx.dir.to_path_buf() }));
}

fn is_sep(a: &Atom) -> bool {
    matches!(a, Atom::S(s) if &**s == ";")
}

/// Line boundaries: (start, end) of each ';'-terminated message.
fn lines(t: &[Atom]) -> Vec<(usize, usize)> {
    let mut v = vec![];
    let mut start = 0;
    for (i, a) in t.iter().enumerate() {
        if is_sep(a) || matches!(a, Atom::S(s) if &**s == ",") {
            v.push((start, i));
            start = i + 1;
        }
    }
    if start < t.len() {
        v.push((start, t.len()));
    }
    v
}

fn resolve(dir: &Path, f: &str) -> PathBuf {
    let p = PathBuf::from(f);
    if p.is_absolute() {
        p
    } else {
        dir.join(p)
    }
}

fn read_file(path: &Path, cr: bool) -> Result<Vec<Atom>, String> {
    let s = std::fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let s = if cr { s.lines().map(|l| format!("{};", l)).collect::<Vec<_>>().join("\n") } else { s };
    Ok(parse_text(&s)
        .into_iter()
        .map(|a| match a {
            TAtom::F(f) => Atom::F(f),
            TAtom::S(s) => Atom::S(s),
            TAtom::Semi => Atom::S(sym(";")),
            TAtom::Comma => Atom::S(sym(",")),
            TAtom::Dollar(n) => Atom::S(sym(&format!("${}", n))),
            TAtom::DollSym(s) => Atom::S(s),
        })
        .collect())
}

fn write_file(path: &Path, t: &[Atom], cr: bool) -> Result<(), String> {
    let mut out = String::new();
    let mut first = true;
    for a in t {
        if is_sep(a) {
            out.push_str(if cr { "\n" } else { ";\n" });
            first = true;
            continue;
        }
        if !first {
            out.push(' ');
        }
        first = false;
        out.push_str(&a.to_string());
    }
    std::fs::write(path, out).map_err(|e| format!("{}: {}", path.display(), e))
}

/// Shared methods for anything holding a text buffer.
fn text_method(t: &Text, dir: &Path, m: &Msg, cx: &mut Cx) -> bool {
    let cr = m.args.iter().any(|a| matches!(a, Atom::S(s) if &**s == "-c" || &**s == "cr"));
    let file = m.args.iter().find(|a| !matches!(a, Atom::S(s) if s.starts_with('-') || &**s == "cr")).map(|a| a.to_string());
    match &*m.sel {
        "clear" => t.borrow_mut().clear(),
        "set" => *t.borrow_mut() = m.args.clone(),
        "add" => {
            let mut v = t.borrow_mut();
            v.extend(m.args.iter().cloned());
            v.push(Atom::S(sym(";")));
        }
        "add2" | "addline" => t.borrow_mut().extend(m.args.iter().cloned()),
        "read" => {
            if let Some(f) = file {
                match read_file(&resolve(dir, &f), cr) {
                    Ok(v) => *t.borrow_mut() = v,
                    Err(e) => cx.error(&e),
                }
            }
        }
        "write" => {
            if let Some(f) = file {
                if let Err(e) = write_file(&resolve(dir, &f), &t.borrow(), cr) {
                    cx.error(&e);
                }
            }
        }
        "click" | "close" => {}
        _ => return false,
    }
    true
}

struct TextDefine {
    t: Text,
    dir: PathBuf,
}
impl Obj for TextDefine {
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
        if !text_method(&self.t, &self.dir, m, cx) {
            cx.error(&format!("text define: no method for '{}'", m.sel));
        }
    }
}

struct TextOp {
    op: String,
    name: Option<Sym>,
    n: f32,
    field: f32,
}
impl Obj for TextOp {
    fn ninlets(&self) -> usize {
        match self.op.as_str() {
            "get" | "set" => 4,
            "insert" => 3,
            "size" | "tolist" | "fromlist" => 2,
            _ => 2,
        }
    }
    fn noutlets(&self) -> usize {
        match self.op.as_str() {
            "get" => 2,
            "size" | "tolist" => 1,
            _ => 0,
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let last = self.ninlets() - 1;
        if inlet == last {
            self.name = m.arg_s(0);
            return;
        }
        if inlet > 0 {
            match (self.op.as_str(), inlet) {
                (_, 1) => self.n = m.arg_f(0),
                ("get", 2) | ("set", 2) => self.field = m.arg_f(0),
                _ => {}
            }
            return;
        }
        if matches!(self.op.as_str(), "set" | "insert" | "fromlist") && !matches!(&*m.sel, "list" | "float" | "bang" | "symbol") {
            cx.error(&format!("text {}: no method for '{}'", self.op, m.sel));
            return;
        }
        let Some(name) = &self.name else { return };
        let Some(t) = cx.w.texts.get(name).cloned() else {
            cx.error(&format!("text {}: {}: no such text", self.op, name));
            return;
        };
        let ls = lines(&t.borrow());
        match self.op.as_str() {
            "size" => cx.outf(0, ls.len() as f32),
            "get" => {
                let i = m.arg_f(0);
                let line = if i >= 0.0 { ls.get(i as usize).copied() } else { None };
                let (start_f, nfield) = (self.n as i64, self.field as i64);
                match line {
                    Some((s, e)) => {
                        let tb = t.borrow();
                        if start_f < 0 {
                            let comma = matches!(tb.get(e), Some(Atom::S(x)) if &**x == ",");
                            let v = tb[s..e].to_vec();
                            drop(tb);
                            cx.outf(1, comma as i32 as f32);
                            cx.outlist(0, v);
                        } else if start_f + nfield > (e - s) as i64 {
                            drop(tb);
                            cx.error(&format!("text get: field request ({} {}) out of range", start_f, nfield));
                        } else if nfield < 0 {
                            drop(tb);
                            cx.error(&format!("text get: bad field count ({})", nfield));
                        } else {
                            let a = s + start_f as usize;
                            let v = tb[a..a + nfield as usize].to_vec();
                            drop(tb);
                            cx.outlist(0, v);
                        }
                    }
                    None if start_f < 0 => {
                        cx.outf(1, 2.0);
                        cx.outlist(0, vec![]);
                    }
                    None => {}
                }
            }
            "set" => {
                let line = self.n;
                let field = self.field as i64;
                let mut args = m.to_list();
                if line < 0.0 {
                    cx.error(&format!("text set: line number ({}) < 0", line as i64));
                    return;
                }
                match ls.get(line as usize) {
                    Some(&(s, e)) if field < 0 => {
                        t.borrow_mut().splice(s..e, args);
                    }
                    Some(&(s, e)) => {
                        let len = (e - s) as i64;
                        if field >= len {
                            cx.error(&format!("text set: field number ({}) past end of line", field));
                            return;
                        }
                        args.truncate((len - field) as usize);
                        let a = s + field as usize;
                        t.borrow_mut().splice(a..a + args.len(), args);
                    }
                    None if field < 0 => {
                        let mut tb = t.borrow_mut();
                        if !tb.is_empty() && !matches!(tb.last(), Some(Atom::S(x)) if &**x == ";" || &**x == ",") {
                            tb.push(Atom::S(sym(";")));
                        }
                        tb.extend(args);
                        tb.push(Atom::S(sym(";")));
                    }
                    None => {}
                }
            }
            "insert" => {
                let i = (self.n.max(0.0) as usize).min(ls.len());
                let at = if i < ls.len() { ls[i].0 } else { t.borrow().len() };
                let mut v = m.to_list();
                v.push(Atom::S(sym(";")));
                t.borrow_mut().splice(at..at, v);
            }
            "delete" => {
                let i = m.arg_f(0);
                if i < 0.0 {
                    t.borrow_mut().clear();
                } else if (i as usize) < ls.len() {
                    let (s, e) = ls[i as usize];
                    let end = (e + 1).min(t.borrow().len());
                    t.borrow_mut().drain(s..end);
                }
            }
            "fromlist" => *t.borrow_mut() = m.to_list(),
            "tolist" => {
                let v = t.borrow().clone();
                cx.outlist(0, v);
            }
            _ => {}
        }
    }
}

fn is_semi(a: &Atom) -> bool {
    matches!(a, Atom::S(s) if &**s == ";")
}
fn is_comma(a: &Atom) -> bool {
    matches!(a, Atom::S(s) if &**s == ",")
}
fn is_delim(a: &Atom) -> bool {
    is_semi(a) || is_comma(a)
}

const END: usize = usize::MAX;

/// A port of Pd's qlist: plays a flat atom buffer from `onset`.
struct QList {
    t: Text,
    onset: usize,
    dir: PathBuf,
    tempo: f64,
    rewound: bool,
    innext: bool,
}
impl QList {
    fn rewind(&mut self, cx: &mut Cx) {
        self.onset = 0;
        cx.unclock(0);
        self.rewound = true;
    }
    fn donext(&mut self, drop: bool, automatic: bool, cx: &mut Cx) {
        if self.innext {
            cx.error("qlist sent 'next' from within itself");
            return;
        }
        self.innext = true;
        let mut target: Option<Sym> = None;
        loop {
            let t = self.t.borrow().clone();
            let argc = t.len();
            let mut onset = self.onset;
            if onset >= argc {
                break;
            }
            while is_delim(&t[onset]) {
                if is_semi(&t[onset]) {
                    target = None;
                }
                onset += 1;
                if onset >= argc {
                    self.onset = END;
                    self.innext = false;
                    cx.outb(1);
                    return;
                }
            }
            if target.is_none() && matches!(t[onset], Atom::F(_)) {
                let mut onset2 = onset + 1;
                while onset2 < argc && matches!(t[onset2], Atom::F(_)) {
                    onset2 += 1;
                }
                self.onset = onset2;
                if automatic {
                    cx.clock(0, t[onset].getf() as f64 * self.tempo);
                } else {
                    cx.outlist(0, t[onset..onset2].to_vec());
                }
                self.innext = false;
                return;
            }
            let mut onset2 = onset + 1;
            while onset2 < argc && !is_delim(&t[onset2]) {
                onset2 += 1;
            }
            self.onset = onset2;
            let mut ap = onset;
            if target.is_none() {
                let Atom::S(name) = &t[onset] else { continue };
                if !cx.w.receivers.get(name).map(|v| !v.is_empty()).unwrap_or(false) {
                    cx.error(&format!("qlist: {}: no such object", name));
                    continue;
                }
                target = Some(name.clone());
                ap += 1;
                if ap == onset2 {
                    continue;
                }
            }
            let was = self.rewound;
            self.rewound = false;
            if !drop {
                cx.send(target.clone().unwrap(), Msg::from_atoms(t[ap..onset2].to_vec()));
            }
            if self.rewound {
                self.innext = false;
                return;
            }
            self.rewound = was;
        }
        self.onset = END;
        self.innext = false;
        cx.outb(1);
    }
}
impl Obj for QList {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "rewind" => self.rewind(cx),
            "bang" => {
                self.rewind(cx);
                if self.innext {
                    cx.clock(0, 0.0);
                } else {
                    self.donext(false, true, cx);
                }
            }
            "next" => self.donext(m.arg_f(0) != 0.0, false, cx),
            "stop" => cx.unclock(0),
            "tempo" => self.tempo = 1.0 / (m.arg_f(0) as f64).clamp(1e-20, 1e20),
            "clear" => {
                self.rewind(cx);
                self.t.borrow_mut().clear();
            }
            "set" => {
                self.rewind(cx);
                let mut v = m.args.clone();
                v.push(Atom::S(sym(";")));
                *self.t.borrow_mut() = v;
            }
            "append" => {
                text_method(&self.t, &self.dir, &Msg { sel: sym("add"), args: m.args.clone() }, cx);
            }
            "print" => cx.post(&format!("qlist: {} lines", lines(&self.t.borrow()).len())),
            "read" => {
                text_method(&self.t, &self.dir, m, cx);
                self.onset = END;
                self.rewound = true;
            }
            _ => {
                if !text_method(&self.t, &self.dir, m, cx) {
                    cx.error(&format!("qlist: no method for '{}'", m.sel));
                }
            }
        }
    }
    fn clock(&mut self, _: u32, cx: &mut Cx) {
        self.donext(false, true, cx);
    }
}

struct TextFile {
    t: Text,
    onset: usize,
    dir: PathBuf,
}
impl Obj for TextFile {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "rewind" => self.onset = 0,
            "clear" => {
                self.onset = 0;
                self.t.borrow_mut().clear();
            }
            "set" => {
                self.onset = 0;
                let mut v = m.args.clone();
                v.push(Atom::S(sym(";")));
                *self.t.borrow_mut() = v;
            }
            "bang" => {
                let t = self.t.borrow().clone();
                let mut onset = self.onset;
                while onset < t.len() && is_delim(&t[onset]) {
                    onset += 1;
                }
                let mut onset2 = onset;
                while onset2 < t.len() && !is_delim(&t[onset2]) {
                    onset2 += 1;
                }
                if onset2 > onset {
                    self.onset = onset2;
                    cx.out(0, Msg::from_atoms(t[onset..onset2].to_vec()));
                } else {
                    self.onset = END;
                    cx.outb(1);
                }
            }
            "read" => {
                text_method(&self.t, &self.dir, m, cx);
                self.onset = END;
            }
            "print" => cx.post(&format!("textfile: {} lines", lines(&self.t.borrow()).len())),
            _ => {
                if !text_method(&self.t, &self.dir, m, cx) {
                    cx.error(&format!("textfile: no method for '{}'", m.sel));
                }
            }
        }
    }
}
