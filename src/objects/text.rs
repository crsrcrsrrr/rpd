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
            "search" => ok(TextSearch::new(&a[1..], cx)),
            "sequence" => ok(TextSeq::new(&a[1..], cx)),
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

pub fn resolve(dir: &Path, f: &str) -> PathBuf {
    let p = PathBuf::from(f);
    if p.is_absolute() {
        p
    } else {
        dir.join(p)
    }
}

/// A text's contents as Pd's text window shows them: one `;`-terminated message per line,
/// atoms separated by spaces, `,` and `;` right after the atom before them.
pub fn buf_lines(t: &[Atom]) -> Vec<String> {
    let mut lines = vec![];
    let mut cur = String::new();
    for a in t {
        match a {
            Atom::S(s) if &**s == ";" => {
                cur.push(';');
                lines.push(std::mem::take(&mut cur));
            }
            Atom::S(s) if &**s == "," => cur.push(','),
            _ => {
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(&a.to_string());
            }
        }
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }
    lines
}

/// Text typed in the editor -> a text's atoms (newlines are just spaces, as in Pd).
pub fn parse_buf(s: &str) -> Vec<Atom> {
    to_atoms(parse_text(s))
}

fn to_atoms(v: Vec<TAtom>) -> Vec<Atom> {
    v.into_iter()
        .map(|a| match a {
            TAtom::F(f) => Atom::F(f),
            TAtom::S(s) => Atom::S(s),
            TAtom::Semi => Atom::S(sym(";")),
            TAtom::Comma => Atom::S(sym(",")),
            TAtom::Dollar(n) => Atom::S(sym(&format!("${}", n))),
            TAtom::DollSym(s) => Atom::S(s),
        })
        .collect()
}

pub fn read_file(path: &Path, cr: bool) -> Result<Vec<Atom>, String> {
    let s = std::fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let s = if cr { s.lines().map(|l| format!("{};", l)).collect::<Vec<_>>().join("\n") } else { s };
    Ok(to_atoms(parse_text(&s)))
}

pub fn write_file(path: &Path, t: &[Atom], cr: bool) -> Result<(), String> {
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
        // Pd opens / closes its text editor window; rpd's editor shows it in the text dock
        "click" => cx.w.text_edit.push((cx.me, true)),
        "close" => cx.w.text_edit.push((cx.me, false)),
        _ => return false,
    }
    true
}

struct TextDefine {
    t: Text,
    dir: PathBuf,
}
impl Obj for TextDefine {
    fn text_buf(&self) -> Option<Text> {
        Some(self.t.clone())
    }
    fn ninlets(&self) -> usize {
        1
    }
    /// Pd: pointer outlet (rpd has no pointers, so it stays silent) + "updated" notifications.
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is_bang() {
            return;
        }
        if &*m.sel == "sort" {
            text_sort(&self.t, &m.args, cx);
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
    fn text_buf(&self) -> Option<Text> {
        Some(self.t.clone())
    }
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
    fn text_buf(&self) -> Option<Text> {
        Some(self.t.clone())
    }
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

/// text_client_argparse: an optional leading text name ("-s struct field" isn't supported).
fn client_args<'a>(a: &'a [Atom], what: &str, w: &mut World) -> (Option<Sym>, &'a [Atom]) {
    match a.first() {
        Some(Atom::S(s)) if &**s == "-s" => {
            w.error(&format!("{}: '-s' (data structure fields) isn't supported", what));
            (None, if a.len() >= 3 { &a[3..] } else { &[] })
        }
        Some(Atom::S(s)) => (Some(s.clone()), &a[1..]),
        _ => (None, a),
    }
}

fn get_text(name: &Option<Sym>, what: &str, cx: &mut Cx) -> Option<Text> {
    let name = name.as_ref()?;
    match cx.w.texts.get(name) {
        Some(t) => Some(t.clone()),
        None => {
            cx.error(&format!("{}: {}: no such text", what, name));
            None
        }
    }
}

/// [text define]'s "sort [-u] [-r] [-k n]" (x_text.c text_define_sort).
fn text_sort(t: &Text, args: &[Atom], cx: &mut Cx) {
    let (mut unique, mut fwd, mut onset) = (false, 1i32, 0usize);
    let mut i = 0;
    while let Some(Atom::S(s)) = args.get(i) {
        if !s.starts_with('-') {
            break;
        }
        match &**s {
            "-u" => unique = true,
            "-r" => fwd = -1,
            "-k" if matches!(args.get(i + 1), Some(Atom::F(_))) => {
                onset = args[i + 1].getf().max(0.0) as usize;
                i += 1;
            }
            _ => {
                cx.w.error("text define sort: unknown flag ...");
                let rest: Vec<String> = args[i..].iter().map(|a| a.to_string()).collect();
                cx.w.post(&format!(" {}", rest.join(" ")));
            }
        }
        i += 1;
    }
    if i < args.len() {
        let rest: Vec<String> = args[i..].iter().map(|a| a.to_string()).collect();
        cx.w.post("warning: text define sort ignoring extra argument: ");
        cx.w.post(&format!(" {}", rest.join(" ")));
    }
    let mut v = t.borrow_mut();
    if v.is_empty() {
        return;
    }
    if !is_delim(v.last().unwrap()) {
        v.push(Atom::S(sym(";")));
    }
    // each line including its terminator
    let mut ls: Vec<&[Atom]> = vec![];
    let mut start = 0;
    for (j, a) in v.iter().enumerate() {
        if is_delim(a) {
            ls.push(&v[start..=j]);
            start = j + 1;
        }
    }
    use std::cmp::Ordering::*;
    let ford = |x: i32| if x < 0 { Less } else { Greater };
    // body of a line past the key onset, or None if the line ends first
    let key = |l: &'_ [Atom]| -> Option<usize> { if onset < l.len() && !l[..onset].iter().any(is_delim) { Some(onset) } else { None } };
    let mut ls2 = ls.clone();
    ls2.sort_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        let (ka, kb) = match (ka, kb) {
            (None, None) => return Equal,
            (None, _) => return ford(-fwd),
            (_, None) => return ford(fwd),
            (Some(x), Some(y)) => (x, y),
        };
        let (a, b) = (&a[ka..], &b[kb..]);
        let mut j = 0;
        loop {
            let (x, y) = (&a[j], &b[j]);
            match (is_delim(x), is_delim(y)) {
                (true, true) => return Equal,
                (true, false) => return ford(-fwd),
                (false, true) => return ford(fwd),
                _ => {}
            }
            match (x, y) {
                (Atom::F(p), Atom::F(q)) => {
                    if p < q {
                        return ford(-fwd);
                    } else if p > q {
                        return ford(fwd);
                    }
                }
                (Atom::F(_), _) => return ford(-fwd),
                (Atom::S(p), Atom::S(q)) => match p.as_bytes().cmp(q.as_bytes()) {
                    Equal => {}
                    Less => return ford(-fwd),
                    Greater => return ford(fwd),
                },
                (Atom::S(_), Atom::F(_)) => return ford(fwd),
                (Atom::S(_), Atom::P(_)) => return ford(-fwd),
                (Atom::P(_), Atom::P(_)) => {}
                (Atom::P(_), _) => return ford(fwd),
            }
            j += 1;
        }
    });
    let mut out = Vec::with_capacity(v.len());
    for (k, l) in ls2.iter().enumerate() {
        if unique && k > 0 && ls2[k - 1] == *l {
            continue;
        }
        out.extend_from_slice(l);
    }
    drop(ls);
    drop(ls2);
    *v = out;
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Eq,
    Gt,
    Ge,
    Lt,
    Le,
    Near,
}

/// [text search] (x_text.c text_search_*): index of the best matching line.
struct TextSearch {
    name: Option<Sym>,
    keys: Vec<(usize, Op)>,
    onset: usize,
    range: usize,
}
impl TextSearch {
    fn new(a: &[Atom], cx: &mut NewCx) -> TextSearch {
        let (name, rest) = client_args(a, "text search", cx.w);
        let mut keys = vec![];
        let mut next: Option<Op> = None;
        for x in rest {
            match x {
                Atom::F(f) => {
                    keys.push((f.max(0.0) as usize, next.take().unwrap_or(Op::Eq)));
                }
                Atom::S(s) => {
                    if next.is_some() {
                        cx.w.error(&format!("text search: extra operation argument ignored: {}", s));
                        continue;
                    }
                    next = Some(match &**s {
                        ">" => Op::Gt,
                        ">=" => Op::Ge,
                        "<" => Op::Lt,
                        "<=" => Op::Le,
                        "near" => Op::Near,
                        _ => {
                            cx.w.error(&format!("text search: unknown operation argument: {}", s));
                            continue;
                        }
                    });
                }
                Atom::P(_) => {}
            }
        }
        if keys.is_empty() {
            keys.push((0, Op::Eq));
        }
        TextSearch { name, keys, onset: 0, range: 0x7fffffff }
    }
    /// Field index and op used for list element j.
    fn key(&self, j: usize) -> (usize, Op) {
        let n = self.keys.len();
        if j < n {
            self.keys[j]
        } else {
            (self.keys[n - 1].0 + (j - n + 1), self.keys[n - 1].1)
        }
    }
    fn search(&self, argv: &[Atom], cx: &mut Cx) {
        let Some(t) = get_text(&self.name, "text search", cx) else { return };
        if argv.len() < self.keys.len() {
            cx.error(&format!("need {} keys, only got {} in list", self.keys.len(), argv.len()));
        }
        let vec = t.borrow();
        let n = vec.len();
        let mut failed = false;
        let mut best: Option<(i64, usize)> = None;
        let (mut lineno, mut thisstart) = (0usize, 0usize);
        for i in 0..n {
            if !(is_delim(&vec[i]) || i == n - 1) {
                continue;
            }
            'line: {
                if lineno < self.onset {
                    break 'line;
                }
                if lineno >= self.onset.saturating_add(self.range) {
                    drop(vec);
                    cx.outf(0, best.map(|b| b.0).unwrap_or(-1) as f32);
                    return;
                }
                let thisn = i - thisstart;
                for (j, arg) in argv.iter().enumerate() {
                    let (field, op) = self.key(j);
                    if field >= thisn {
                        break 'line;
                    }
                    let v = &vec[thisstart + field];
                    match (v, arg) {
                        (Atom::F(v), Atom::F(a)) => {
                            let bad = match op {
                                Op::Eq => v != a,
                                Op::Gt => v <= a,
                                Op::Ge => v < a,
                                Op::Lt => v >= a,
                                Op::Le => v > a,
                                Op::Near => false,
                            };
                            if bad {
                                break 'line;
                            }
                        }
                        (Atom::S(v), Atom::S(a)) => {
                            if op != Op::Eq {
                                if !failed {
                                    cx.error(&format!("text search ({}): only exact matches allowed for symbols", a));
                                    failed = true;
                                }
                                break 'line;
                            }
                            if v != a {
                                break 'line;
                            }
                        }
                        _ => break 'line,
                    }
                }
                // matched: better than the previous best?
                if let Some((_, bs)) = best {
                    let mut replace = false;
                    for (j, arg) in argv.iter().enumerate() {
                        let (field, op) = self.key(j);
                        let Atom::F(a) = *arg else { continue };
                        let thisv = vec[thisstart + field].getf();
                        let bestv = vec[bs + field].getf();
                        let d = match op {
                            Op::Gt | Op::Ge => thisv.partial_cmp(&bestv).map(|o| o.reverse()),
                            Op::Lt | Op::Le => thisv.partial_cmp(&bestv),
                            Op::Near => {
                                if thisv >= a && bestv >= a {
                                    thisv.partial_cmp(&bestv).map(|o| o.reverse())
                                } else if thisv <= a && bestv <= a {
                                    thisv.partial_cmp(&bestv)
                                } else {
                                    let (d1, d2) = ((thisv - a).abs(), (bestv - a).abs());
                                    d1.partial_cmp(&d2).map(|o| o.reverse())
                                }
                            }
                            Op::Eq => None,
                        };
                        match d {
                            Some(std::cmp::Ordering::Greater) => {
                                replace = true;
                                break;
                            }
                            Some(std::cmp::Ordering::Less) => break,
                            _ => {}
                        }
                    }
                    if !replace {
                        break 'line;
                    }
                }
                best = Some((lineno as i64, thisstart));
            }
            lineno += 1;
            thisstart = i + 1;
        }
        drop(vec);
        cx.outf(0, best.map(|b| b.0).unwrap_or(-1) as f32);
    }
}
impl Obj for TextSearch {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.name = m.arg_s(0);
            return;
        }
        match &*m.sel {
            "bang" | "float" | "list" | "symbol" => self.search(&m.to_list(), cx),
            "range" => {
                let c = |f: f32| if f >= 2147483647.0 { 0x7ffffff } else if f < 0.0 { 0 } else { f as usize };
                self.onset = c(m.arg_f(0));
                self.range = c(m.arg_f(1));
            }
            _ => cx.error(&format!("text search: no method for '{}'", m.sel)),
        }
    }
}

#[derive(PartialEq)]
enum Run {
    Idle,
    List(Vec<Atom>),
    Tick,
}

/// [text sequence] (x_text.c text_sequence_*).
struct TextSeq {
    name: Option<Sym>,
    global: bool,
    has_wait: bool,
    waitsym: Option<Sym>,
    waitargc: usize,
    onset: usize,
    args: Vec<Atom>,
    nextdelay: f64,
    lastto: Option<Sym>,
    eaten: bool,
    looping: bool,
    auto: bool,
    unit: f64,
    run: Run,
}
impl TextSeq {
    fn new(a: &[Atom], cx: &mut NewCx) -> TextSeq {
        let (name, mut a) = client_args(a, "text sequence", cx.w);
        let mut s = TextSeq {
            name,
            global: false,
            has_wait: false,
            waitsym: None,
            waitargc: 0,
            onset: END,
            args: vec![],
            nextdelay: 0.0,
            lastto: None,
            eaten: false,
            looping: false,
            auto: false,
            unit: 1.0,
            run: Run::Idle,
        };
        while let Some(Atom::S(f)) = a.first() {
            if !f.starts_with('-') {
                break;
            }
            match &**f {
                "-w" if a.len() >= 2 => {
                    match &a[1] {
                        Atom::S(w) => {
                            s.waitsym = Some(w.clone());
                            s.waitargc = 0;
                        }
                        Atom::F(n) => {
                            s.waitsym = None;
                            s.waitargc = n.max(0.0) as usize;
                        }
                        Atom::P(_) => {}
                    }
                    a = &a[1..];
                }
                "-g" => s.global = true,
                "-t" if a.len() >= 3 => {
                    s.unit = super::time::parse_unit(a[1].getf(), &a[2].to_string());
                    a = &a[2..];
                }
                _ => cx.w.error(&format!("text sequence: unknown flag '{}'...", f)),
            }
            a = &a[1..];
        }
        if !a.is_empty() {
            let rest: Vec<String> = a.iter().map(|x| x.to_string()).collect();
            cx.w.post("warning: text sequence ignoring extra argument: ");
            cx.w.post(&format!(" {}", rest.join(" ")));
        }
        s.has_wait = s.global || s.waitsym.is_some() || s.waitargc > 0;
        if s.global {
            if s.waitargc > 0 {
                cx.w.error("warning: text sequence: numeric 'w' argument ignored if '-g' given");
            }
            s.waitargc = 0x40000000;
        }
        s
    }
    fn wait_out(&self) -> usize {
        if self.global {
            0
        } else {
            1
        }
    }
    fn end_out(&self) -> usize {
        self.noutlets() - 1
    }
    fn doit(&mut self, argv: &[Atom], cx: &mut Cx) {
        let t = match &self.name {
            Some(n) => cx.w.texts.get(n).cloned(),
            None => None,
        };
        let vec: Vec<Atom> = match &t {
            Some(t) => t.borrow().clone(),
            None => {
                if let Some(n) = &self.name {
                    cx.error(&format!("text sequence: {}: no such text", n));
                }
                vec![]
            }
        };
        let n = vec.len();
        if self.onset >= n {
            self.onset = END;
            self.looping = false;
            self.auto = false;
            cx.outb(self.end_out());
            return;
        }
        let mut onset = self.onset;
        let mut eatsemi = 1;
        let mut gotcomma = false;
        let i;
        let wait;
        let lead_wait = match &vec[onset] {
            Atom::F(_) => self.waitargc > 0 && !self.eaten,
            Atom::S(s) => !is_delim(&vec[onset]) && Some(s) == self.waitsym.as_ref(),
            Atom::P(_) => false,
        };
        if self.lastto.is_none() && lead_wait {
            if matches!(vec[onset], Atom::F(_)) {
                let mut k = onset;
                while k < n && k < onset + self.waitargc && matches!(vec[k], Atom::F(_)) {
                    k += 1;
                }
                i = k;
                eatsemi = 0;
            } else {
                let mut k = onset;
                while k < n && !is_delim(&vec[k]) {
                    k += 1;
                }
                i = k;
                onset += 1;
            }
            self.eaten = true;
            wait = true;
        } else {
            let mut k = onset;
            while k < n && !is_delim(&vec[k]) {
                k += 1;
            }
            i = k;
            wait = false;
            self.eaten = false;
            if i < n && is_comma(&vec[i]) {
                gotcomma = true;
            }
        }
        let nfield = i.saturating_sub(onset);
        let next = i + eatsemi;
        self.onset = if next >= n { END } else { next };
        // Pd realizes A_DOLLAR atoms here, but "read" stores $1 as a plain symbol (so it
        // never does for texts read from files), and rpd texts only hold floats and symbols.
        let _ = argv;
        let mut out: Vec<Atom> = vec[onset..onset + nfield].to_vec();
        if wait {
            self.looping = false;
            self.lastto = None;
            if self.auto && nfield == 1 && matches!(out[0], Atom::F(_)) {
                self.nextdelay = out[0].getf() as f64;
            } else {
                self.auto = false;
                cx.outlist(self.wait_out(), out);
            }
        } else if !self.global {
            if let Some(to) = &self.lastto {
                out.insert(0, Atom::S(to.clone()));
            }
            if !gotcomma {
                self.lastto = None;
            } else if self.lastto.is_none() && nfield > 0 {
                if let Atom::S(s) = &out[0] {
                    self.lastto = Some(s.clone());
                }
            }
            cx.outlist(0, out);
        } else if nfield > 0 {
            let mut left = &out[..];
            let tosym = match &self.lastto {
                Some(s) => Some(s.clone()),
                None => {
                    left = &out[1..];
                    match &out[0] {
                        Atom::S(s) => Some(s.clone()),
                        _ => None,
                    }
                }
            };
            self.lastto = if gotcomma { tosym.clone() } else { None };
            if let Some(to) = tosym {
                if !cx.w.receivers.get(&to).map(|v| !v.is_empty()).unwrap_or(false) {
                    cx.error(&format!("{}: no such object", to));
                } else {
                    let m = match left.first() {
                        Some(Atom::S(sel)) => Msg { sel: sel.clone(), args: left[1..].to_vec() },
                        _ => Msg::list(left.to_vec()),
                    };
                    cx.send(to, m);
                }
            }
        }
    }
    /// One step of the running loop (Pd's while loops, a doit at a time so that the
    /// messages each line sends are delivered before the next line, as in Pd).
    fn step(&mut self, cx: &mut Cx) {
        match std::mem::replace(&mut self.run, Run::Idle) {
            Run::Idle => {}
            Run::List(a) => {
                if self.looping {
                    let args = if a.is_empty() { self.args.clone() } else { a.clone() };
                    self.run = Run::List(a);
                    self.doit(&args, cx);
                    cx.repeat();
                }
            }
            Run::Tick => {
                if !self.looping {
                    if !self.auto {
                        return;
                    }
                    if self.nextdelay > 0.0 {
                        cx.clock(0, self.nextdelay * self.unit);
                        return;
                    }
                    self.looping = true;
                }
                self.run = Run::Tick;
                let args = self.args.clone();
                self.doit(&args, cx);
                cx.repeat();
            }
        }
    }
    fn tick(&mut self, cx: &mut Cx) {
        self.lastto = None;
        if self.auto {
            self.looping = true;
            self.run = Run::Tick;
            self.step(cx);
        }
    }
    fn stop(&mut self, cx: &mut Cx) {
        self.looping = false;
        if self.auto {
            cx.unclock(0);
            self.auto = false;
        }
    }
}
impl Obj for TextSeq {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        (!self.global) as usize + self.has_wait as usize + 1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.name = m.arg_s(0);
            return;
        }
        match &*m.sel {
            "bang" | "float" | "list" | "symbol" => {
                self.looping = true;
                self.run = Run::List(m.to_list());
                self.step(cx);
            }
            "step" => {
                self.stop(cx);
                let args = self.args.clone();
                self.doit(&args, cx);
            }
            "line" => {
                let Some(t) = get_text(&self.name, "text sequence", cx) else { return };
                self.lastto = None;
                let f = m.arg_f(0);
                let ls = lines(&t.borrow());
                // text_nthline: a line exists only if some atom starts it
                match if f >= 0.0 { ls.get(f as usize) } else { None } {
                    Some(&(s, e)) if s < e || s < t.borrow().len() => self.onset = s,
                    _ => {
                        cx.error(&format!("text sequence: line number {} out of range", f as i64));
                        self.onset = END;
                    }
                }
                self.eaten = false;
            }
            "auto" => {
                self.lastto = None;
                if self.auto {
                    cx.unclock(0);
                }
                self.auto = true;
                self.tick(cx);
            }
            "stop" => self.stop(cx),
            "args" => self.args = m.args.clone(),
            "tempo" => self.unit = super::time::parse_unit(m.arg_f(0), &m.args.get(1).map(|a| a.to_string()).unwrap_or_default()),
            _ => cx.error(&format!("text sequence: no method for '{}'", m.sel)),
        }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.step(cx);
    }
    fn clock(&mut self, _: u32, cx: &mut Cx) {
        self.tick(cx);
    }
}
