//! The editor's document model: what a .pd file holds (boxes, positions, text, cords),
//! kept in sync with the engine objects that implement it.
//!
//! Every box remembers which engine objects and canvases it created, so a box can be
//! retyped or deleted without disturbing the rest of the running patch.

use crate::atom::*;
use crate::engine::*;
use crate::objects::{clone, gui as og, tables};
use crate::patch;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Obj,
    Msg,
    Text,
    Float,
    Symbol,
    List,
    /// subpatch or graph: `#N canvas ... #X restore`
    Sub,
    /// `#X array` (inside a graph)
    Array,
    /// a record we keep verbatim but don't display (scalars)
    Raw,
}

/// The engine side of a box.
#[derive(Default, Clone)]
pub struct Inst {
    /// for each box inlet: the engine object and inlet that receive
    pub ins: Vec<(ObjId, usize)>,
    /// for each box outlet: the engine object and outlet that send
    pub outs: Vec<(ObjId, usize)>,
    /// engine objects created directly in this canvas for the box
    pub objs: Vec<ObjId>,
    /// engine canvases created for the box (subpatch, abstraction, clone instances)
    pub canvases: Vec<CanvasId>,
    pub ok: bool,
    /// the object itself (for GUI values and clicks)
    pub main: Option<ObjId>,
    pub array: Option<Array>,
    pub abstraction: bool,
    pub clone: bool,
    /// a `#X scalar` record's scalar, living in the engine's data
    pub scalar: Option<crate::ds::ScalarRef>,
}

pub struct BoxD {
    pub kind: Kind,
    pub x: i32,
    pub y: i32,
    /// obj/msg/comment text as shown; restore text for Sub ("pd foo", "graph"); raw record for Raw
    pub text: String,
    /// explicit box width in characters (", f N")
    pub width: Option<i32>,
    /// the width came as a separate `#X f N` record
    pub width_rec: bool,
    /// records that follow the box in the file (`#A set ...` of [text define -k] etc.)
    pub extra: Vec<String>,
    /// atom boxes: record after x y; arrays: record after "#X array"
    pub params: Vec<TAtom>,
    /// array contents read from the file
    pub data: Vec<f32>,
    /// the file had `#A` data for this array (written back even without the save flag)
    pub had_data: bool,
    pub sub: Option<Box<CanvasD>>,
    pub inst: Inst,
    /// obj / msg boxes read from a file: the shown text and the atoms it came from.  Pd shows
    /// floats with 6 digits ("8.4215e+06") but keeps them exact; until the box is retyped
    /// the object is made from these, not from the (rounded) text.
    pub exact: Option<(String, Vec<TAtom>)>,
}

impl BoxD {
    pub fn new(kind: Kind, x: i32, y: i32, text: &str) -> BoxD {
        BoxD { kind, x, y, text: text.to_string(), width: None, width_rec: false, extra: vec![], params: vec![], data: vec![], had_data: false, sub: None, inst: Inst::default(), exact: None }
    }
    /// The first word of an object box.
    pub fn class(&self) -> String {
        self.text.split_whitespace().next().unwrap_or("").to_string()
    }
}

pub type Conn = (usize, usize, usize, usize);

/// A subpatch or abstraction shown on its parent ("graph on parent"): a w x h box showing the
/// inner area starting at (xm, ym).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gop {
    pub w: i32,
    pub h: i32,
    pub xm: i32,
    pub ym: i32,
    pub hide: bool,
}

impl BoxD {
    /// Graph-on-parent view of a subpatch or abstraction box.
    pub fn gop(&self) -> Option<Gop> {
        match self.kind {
            Kind::Sub if self.text.starts_with("pd") => self.sub.as_ref()?.gop(),
            Kind::Obj if self.inst.abstraction => self.sub.as_ref()?.gop(),
            _ => None,
        }
    }
}

/// Stands for the `#X f N` record in `BoxD::extra`.
const WIDTH_MARK: &str = "\0width";

pub struct CanvasD {
    /// record after "#N canvas"
    pub header: Vec<TAtom>,
    /// records before the root `#N canvas` (`#N struct` declarations)
    pub lead: Vec<String>,
    /// records we don't model, before the first box / after the cords (declare, coords...)
    pub pre: Vec<String>,
    pub post: Vec<String>,
    pub boxes: Vec<BoxD>,
    pub conns: Vec<Conn>,
    pub ec: CanvasId,
    /// $0 followed by the creation arguments
    pub env: Vec<Atom>,
    pub paths: Vec<PathBuf>,
    /// view scroll offset (patch coordinates)
    pub scroll: (i32, i32),
}

impl CanvasD {
    pub fn new(header: Vec<TAtom>) -> CanvasD {
        CanvasD { header, lead: vec![], pre: vec![], post: vec![], boxes: vec![], conns: vec![], ec: 0, env: vec![], paths: vec![], scroll: (0, 0) }
    }
    pub fn new_root() -> CanvasD {
        CanvasD::new(parse_text("0 50 800 600 12"))
    }
    pub fn new_sub(name: &str) -> CanvasD {
        let mut h = parse_text("0 50 450 300");
        h.push(TAtom::S(sym(if name.is_empty() { "subpatch" } else { name })));
        h.push(TAtom::F(0.0));
        CanvasD::new(h)
    }
    /// Graph-on-parent settings from `#X coords x1 y1 x2 y2 w h flag [xmargin ymargin]`, if the
    /// flag is on (1 = graph on parent, 2 = also hide the name).  Graphs (arrays) are drawn
    /// their own way and don't use this.
    pub fn gop(&self) -> Option<Gop> {
        for r in &self.post {
            let a = rec_atoms(r);
            if a.len() >= 9 && a[1] == TAtom::S(sym("coords")) {
                let f = |i: usize| match a.get(i) {
                    Some(TAtom::F(x)) => *x,
                    _ => 0.0,
                };
                let flag = f(8) as i32;
                if flag & 1 == 0 && flag & 2 == 0 {
                    return None;
                }
                let (w, h) = (f(6) as i32, f(7) as i32);
                return Some(Gop { w: if w > 0 { w } else { 200 }, h: if h > 0 { h } else { 140 }, xm: f(9) as i32, ym: f(10) as i32, hide: flag & 2 != 0 });
            }
        }
        None
    }

    /// For a graph: (x1, y1, x2, y2, pixel width, pixel height) from `#X coords`.
    pub fn coords(&self) -> Option<[f32; 6]> {
        for r in &self.post {
            let a = rec_atoms(r);
            if a.len() >= 8 && a[1] == TAtom::S(sym("coords")) {
                let f = |i: usize| match a.get(i) {
                    Some(TAtom::F(x)) => *x,
                    _ => 0.0,
                };
                return Some([f(2), f(3), f(4), f(5), f(6), f(7)]);
            }
        }
        None
    }
}

// ------------------------------------------------------------------ text

/// Split file text into records at unescaped semicolons (raw text, without the `;`).
pub fn split_raw(src: &str) -> Vec<String> {
    // trim, but keep a space that ends in an escape (`symbol \ ;`)
    fn tidy(s: &str) -> String {
        let t = s.trim_matches(|c: char| c.is_ascii_whitespace());
        let bs = t.chars().rev().take_while(|&c| c == '\\').count();
        if bs % 2 == 1 {
            format!("{} ", t)
        } else {
            t.to_string()
        }
    }
    let mut v = vec![];
    let mut cur = String::new();
    let mut esc = false;
    for c in src.chars() {
        if esc {
            cur.push(c);
            esc = false;
            continue;
        }
        match c {
            '\\' => {
                cur.push(c);
                esc = true;
            }
            ';' => {
                let t = tidy(&cur);
                if !t.trim_matches(|c: char| c.is_ascii_whitespace()).is_empty() {
                    v.push(t);
                }
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim_matches(|c: char| c.is_ascii_whitespace()).is_empty() {
        v.push(tidy(&cur));
    }
    v
}

/// A trailing unescaped `, f N` sets the box width.
fn width_of(raw: &str) -> Option<i32> {
    let b: Vec<char> = raw.chars().collect();
    let mut last = None;
    let mut i = 0;
    while i < b.len() {
        if b[i] == '\\' {
            i += 2;
            continue;
        }
        if b[i] == ',' {
            last = Some(i);
        }
        i += 1;
    }
    let tail: String = b[last? + 1..].iter().collect();
    let mut it = tail.split_whitespace();
    if it.next()? != "f" {
        return None;
    }
    let n = it.next()?.parse::<f32>().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some(n as i32)
}

/// A box's atoms: exact as read from the file while its text is unchanged, else its text.
fn box_atoms(b: &BoxD) -> Vec<TAtom> {
    match &b.exact {
        Some((t, a)) if *t == b.text => a.clone(),
        _ => parse_text(&b.text),
    }
}

pub fn rec_atoms(raw: &str) -> Vec<TAtom> {
    parse_records(&format!("{};", raw)).into_iter().next().unwrap_or_default()
}

/// Atoms as shown in a box: `;` ends a line.
pub fn atoms_text(a: &[TAtom]) -> String {
    let mut s = String::new();
    for t in a {
        match t {
            TAtom::Semi => s.push_str(";\n"),
            TAtom::Comma => s.push(','),
            _ => {
                if !s.is_empty() && !s.ends_with('\n') {
                    s.push(' ');
                }
                match t {
                    // keep escaped characters escaped so the text parses back the same
                    TAtom::S(x) | TAtom::DollSym(x) => {
                        for c in x.chars() {
                            if matches!(c, ';' | ',' | ' ' | '\\') {
                                s.push('\\');
                            }
                            s.push(c);
                        }
                    }
                    _ => s.push_str(&t.to_text()),
                }
            }
        }
    }
    s.trim_end_matches(['\n', '\t']).trim_start_matches(|c: char| c.is_ascii_whitespace()).to_string()
}

pub fn escape_sym(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if matches!(c, ';' | ',' | '$' | ' ' | '\\') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// An atom as written in a .pd file.
pub fn file_atom(t: &TAtom) -> String {
    match t {
        TAtom::F(f) => fmt_g(*f),
        TAtom::Semi => "\\;".into(),
        TAtom::Comma => "\\,".into(),
        TAtom::Dollar(n) => format!("\\${}", n),
        TAtom::S(s) | TAtom::DollSym(s) => escape_sym(s),
    }
}

pub fn file_atoms(a: &[TAtom]) -> String {
    a.iter().map(file_atom).collect::<Vec<_>>().join(" ")
}

// ------------------------------------------------------------------ load / save

pub fn parse(src: &str) -> Result<CanvasD, String> {
    let mut stack: Vec<CanvasD> = vec![];
    let mut lead = vec![];
    for raw in split_raw(src) {
        let a = rec_atoms(&raw);
        if a.len() < 2 {
            continue;
        }
        let head = a[0].to_text();
        let kind = a[1].to_text();
        let f = |i: usize| -> i32 {
            match a.get(i) {
                Some(TAtom::F(x)) => *x as i32,
                _ => 0,
            }
        };
        if head == "#N" && kind == "canvas" {
            let mut c = CanvasD::new(a[2..].to_vec());
            if stack.is_empty() {
                c.lead = std::mem::take(&mut lead);
            }
            stack.push(c);
            continue;
        }
        if stack.is_empty() {
            lead.push(raw);
            continue;
        }
        if head == "#A" {
            let numeric = matches!(a.get(1), Some(TAtom::F(_)));
            let last = stack.last_mut().and_then(|c| c.boxes.last_mut());
            match last {
                Some(b) if b.kind == Kind::Array && numeric => {}
                Some(b) => {
                    b.extra.push(raw);
                    continue;
                }
                None => {
                    if let Some(c) = stack.last_mut() {
                        c.pre.push(raw);
                    }
                    continue;
                }
            }
            if let Some(b) = stack.last_mut().and_then(|c| c.boxes.iter_mut().rev().find(|b| b.kind == Kind::Array)) {
                b.had_data = true;
                let start = f(1).max(0) as usize;
                for (k, v) in a[2..].iter().enumerate() {
                    let idx = start + k;
                    if b.data.len() <= idx {
                        b.data.resize(idx + 1, 0.0);
                    }
                    b.data[idx] = match v {
                        TAtom::F(x) => *x,
                        TAtom::S(s) if s.trim_start_matches('-') == "nan" => f32::NAN,
                        TAtom::S(s) if &**s == "inf" => f32::INFINITY,
                        TAtom::S(s) if &**s == "-inf" => f32::NEG_INFINITY,
                        _ => 0.0,
                    };
                }
            }
            continue;
        }
        if head == "#X" && kind == "restore" {
            if stack.len() < 2 {
                break;
            }
            let child = stack.pop().unwrap();
            let mut b = BoxD::new(Kind::Sub, f(2), f(3), &atoms_text(&a[4.min(a.len())..]));
            b.width = width_of(&raw);
            b.sub = Some(Box::new(child));
            stack.last_mut().unwrap().boxes.push(b);
            continue;
        }
        let Some(c) = stack.last_mut() else { continue };
        match (head.as_str(), kind.as_str()) {
            ("#X", "obj") | ("#X", "msg") | ("#X", "text") => {
                let k = match kind.as_str() {
                    "obj" => Kind::Obj,
                    "msg" => Kind::Msg,
                    _ => Kind::Text,
                };
                let body = &a[4.min(a.len())..];
                let mut b = BoxD::new(k, f(2), f(3), &atoms_text(body));
                if body.iter().any(|t| matches!(t, TAtom::F(_))) {
                    b.exact = Some((b.text.clone(), body.to_vec()));
                }
                b.width = width_of(&raw);
                c.boxes.push(b);
            }
            ("#X", "floatatom") | ("#X", "symbolatom") | ("#X", "listbox") => {
                let k = match kind.as_str() {
                    "floatatom" => Kind::Float,
                    "symbolatom" => Kind::Symbol,
                    _ => Kind::List,
                };
                let mut b = BoxD::new(k, f(2), f(3), "");
                b.params = a[4.min(a.len())..].to_vec();
                b.width = width_of(&raw);
                c.boxes.push(b);
            }
            ("#X", "array") => {
                let mut b = BoxD::new(Kind::Array, 0, 0, "");
                b.params = a[2..].to_vec();
                c.boxes.push(b);
            }
            ("#X", "scalar") => c.boxes.push(BoxD::new(Kind::Raw, 0, 0, &raw)),
            ("#X", "f") if a.len() == 3 && !c.boxes.is_empty() => {
                let b = c.boxes.last_mut().unwrap();
                b.width = Some(f(2));
                b.width_rec = true;
                // keep its place among the records that follow the box
                b.extra.push(WIDTH_MARK.into());
            }
            ("#X", "connect") => {
                if a.len() >= 6 && (2..6).all(|i| f(i) >= 0) {
                    c.conns.push((f(2) as usize, f(3) as usize, f(4) as usize, f(5) as usize));
                }
            }
            _ => {
                if c.boxes.is_empty() {
                    c.pre.push(raw)
                } else if head != "#X" && head != "#N" {
                    // e.g. cyclone's `#C restore` belongs to the box before it
                    c.boxes.last_mut().unwrap().extra.push(raw)
                } else {
                    c.post.push(raw)
                }
            }
        }
    }
    if stack.is_empty() {
        return Err("not a Pd patch".into());
    }
    Ok(stack.swap_remove(0))
}

pub fn save_canvas(c: &CanvasD, out: &mut String) {
    for r in &c.lead {
        let _ = writeln!(out, "{};", r);
    }
    let _ = writeln!(out, "#N canvas {};", file_atoms(&c.header));
    for r in &c.pre {
        let _ = writeln!(out, "{};", r);
    }
    for b in &c.boxes {
        save_box(b, out);
    }
    for &(a, o, b, i) in &c.conns {
        let _ = writeln!(out, "#X connect {} {} {} {};", a, o, b, i);
    }
    for r in &c.post {
        let _ = writeln!(out, "{};", r);
    }
}

fn save_box(b: &BoxD, out: &mut String) {
    match b.kind {
        Kind::Obj | Kind::Msg | Kind::Text => {
            let tag = match b.kind {
                Kind::Obj => "obj",
                Kind::Msg => "msg",
                _ => "text",
            };
            let body = file_atoms(&parse_text(&b.text));
            let _ = write!(out, "#X {} {} {}", tag, b.x, b.y);
            if !body.is_empty() {
                let _ = write!(out, " {}", body);
            }
            width_suffix(b, out);
        }
        Kind::Float | Kind::Symbol | Kind::List => {
            let tag = match b.kind {
                Kind::Float => "floatatom",
                Kind::Symbol => "symbolatom",
                _ => "listbox",
            };
            let _ = write!(out, "#X {} {} {} {}", tag, b.x, b.y, file_atoms(&b.params));
            width_suffix(b, out);
        }
        Kind::Sub => {
            if let Some(s) = &b.sub {
                save_canvas(s, out);
            }
            let _ = write!(out, "#X restore {} {} {}", b.x, b.y, file_atoms(&parse_text(&b.text)));
            width_suffix(b, out);
        }
        Kind::Array => {
            let _ = writeln!(out, "#X array {};", file_atoms(&b.params));
            let flags = match b.params.get(3) {
                Some(TAtom::F(f)) => *f as i32,
                _ => 0,
            };
            if flags & 1 != 0 || b.had_data {
                let data: Vec<f32> = match &b.inst.array {
                    Some(a) => a.borrow().clone(),
                    None => b.data.clone(),
                };
                for (k, chunk) in data.chunks(1000).enumerate() {
                    let vals: Vec<String> = chunk.iter().map(|v| fmt_g(*v)).collect();
                    let _ = writeln!(out, "#A {} {};", k * 1000, vals.join(" "));
                }
            }
        }
        Kind::Raw => {
            let _ = writeln!(out, "{};", b.text);
        }
    }
    for r in &b.extra {
        if r == WIDTH_MARK {
            if let Some(w) = b.width {
                let _ = writeln!(out, "#X f {};", w);
            }
        } else {
            let _ = writeln!(out, "{};", r);
        }
    }
}

/// End a box record with its width, inline (`, f N;`) or as Pd's separate `#X f N;`.
fn width_suffix(b: &BoxD, out: &mut String) {
    match b.width {
        Some(_) if b.width_rec => out.push_str(";\n"),
        Some(w) => {
            let _ = writeln!(out, ", f {};", w);
        }
        None => out.push_str(";\n"),
    }
}

/// Load a file into the engine as a new top-level canvas.
pub fn open(e: &mut Engine, path: &Path) -> Result<CanvasD, String> {
    let text = std::fs::read_to_string(path).map_err(|err| format!("{}: {}", path.display(), err))?;
    let mut c = parse(&text)?;
    start_root(e, &mut c, path);
    instantiate(e, &mut c, 0);
    if !e.w.no_loadbang {
        e.loadbang(c.ec);
    }
    Ok(c)
}

/// Give a parsed (or new) root document an engine canvas.
pub fn start_root(e: &mut Engine, c: &mut CanvasD, path: &Path) {
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let d0 = e.w.dollar0();
    c.ec = e.new_canvas(None, dir, &name, d0, false);
    c.env = vec![Atom::F(d0)];
    c.paths = vec![];
}

// ------------------------------------------------------------------ engine sync

/// Create engine objects for every box and cord of `c` (whose `ec`, `env`, `paths` are set).
pub fn instantiate(e: &mut Engine, c: &mut CanvasD, depth: usize) {
    let dir = e.canvases[c.ec].dir.clone();
    for r in &c.lead {
        let a = rec_atoms(r);
        if a.len() >= 2 && a[0] == TAtom::S(sym("#N")) && a[1] == TAtom::S(sym("struct")) {
            let mut errs = vec![];
            e.w.ds.use_template(&expand(&a[2..], &c.env), &mut errs);
            for m in errs {
                e.w.error(&m);
            }
        }
    }
    for r in &c.pre {
        let a = rec_atoms(r);
        if a.len() >= 2 && a[1] == TAtom::S(sym("declare")) {
            let at = expand(&a[2..], &c.env);
            let mut it = at.iter();
            while let Some(x) = it.next() {
                match x.s().map(|s| &**s) {
                    Some("-path") | Some("-stdpath") => {
                        if let Some(p) = it.next() {
                            let p = PathBuf::from(p.to_string());
                            c.paths.push(if p.is_absolute() { p } else { dir.join(p) });
                        }
                    }
                    Some("-lib") | Some("-stdlib") => {
                        it.next();
                    }
                    _ => {}
                }
            }
        }
    }
    for i in 0..c.boxes.len() {
        inst_box(e, c.ec, &c.env, &c.paths, &mut c.boxes[i], depth);
    }
    let conns = std::mem::take(&mut c.conns);
    for cn in conns {
        if connect_engine(e, &c.boxes, cn, false) {
            c.conns.push(cn);
        }
    }
    update_ports(e, c);
}

/// Wire one cord in the engine.  Cords to broken boxes are kept (as Pd does) unless `strict`.
fn connect_engine(e: &mut Engine, boxes: &[BoxD], (a, o, b, i): Conn, strict: bool) -> bool {
    let (Some(ba), Some(bb)) = (boxes.get(a), boxes.get(b)) else { return false };
    match (ba.inst.outs.get(o), bb.inst.ins.get(i)) {
        (Some(&(s, so)), Some(&(d, di))) => match e.connect(s, so, d, di) {
            Ok(()) => true,
            Err(err) => {
                e.w.error(&err);
                false
            }
        },
        _ => {
            if strict || (ba.inst.ok && bb.inst.ok) {
                if !strict {
                    e.w.error(&format!("connection failed ({} {} {} {})", a, o, b, i));
                }
                false
            } else {
                true
            }
        }
    }
}

fn disconnect_engine(e: &mut Engine, boxes: &[BoxD], (a, o, b, i): Conn) {
    let (Some(ba), Some(bb)) = (boxes.get(a), boxes.get(b)) else { return };
    if let (Some(&(s, so)), Some(&(d, di))) = (ba.inst.outs.get(o), bb.inst.ins.get(i)) {
        e.disconnect(s, so, d, di);
    }
}

/// The subpatch's inlet and outlet objects, left to right; also tells the engine.
pub fn update_ports(e: &mut Engine, c: &CanvasD) -> (Vec<ObjId>, Vec<ObjId>) {
    let mut ins = vec![];
    let mut outs = vec![];
    for b in &c.boxes {
        if b.kind != Kind::Obj {
            continue;
        }
        if let Some(id) = b.inst.main {
            match e.name(id) {
                "inlet" | "inlet~" => ins.push((b.x, id)),
                "outlet" | "outlet~" => outs.push((b.x, id)),
                _ => {}
            }
        }
    }
    ins.sort_by_key(|x| x.0);
    outs.sort_by_key(|x| x.0);
    let ins: Vec<ObjId> = ins.into_iter().map(|x| x.1).collect();
    let outs: Vec<ObjId> = outs.into_iter().map(|x| x.1).collect();
    e.canvases[c.ec].outlets = outs.clone();
    (ins, outs)
}

/// Load an abstraction instance as a document (so it can be shown, opened and drawn on its
/// parent), like patch::load_abstraction does for the engine alone.
fn load_abstraction(e: &mut Engine, parent: CanvasId, path: &Path, args: &[Atom], depth: usize) -> Result<(CanvasD, Vec<ObjId>, Vec<ObjId>), String> {
    let text = std::fs::read_to_string(path).map_err(|err| format!("{}: {}", path.display(), err))?;
    if depth + 1 > 100 {
        return Err("abstraction nesting too deep (recursive abstraction?)".into());
    }
    let mut c = parse(&text)?;
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let d0 = e.w.dollar0();
    let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    c.ec = e.new_canvas(Some(parent), dir, &name, d0, true);
    c.env = vec![Atom::F(d0)];
    c.env.extend_from_slice(args);
    c.paths = vec![];
    instantiate(e, &mut c, depth + 1);
    let (ins, outs) = update_ports(e, &c);
    Ok((c, ins, outs))
}

fn sub_name(b: &BoxD) -> String {
    let mut w = b.text.split_whitespace();
    match w.next() {
        Some("pd") => w.collect::<Vec<_>>().join(" "),
        _ => b.sub.as_ref().and_then(|s| s.header.get(4)).map(|a| a.to_text()).unwrap_or_default(),
    }
}

fn inst_box(e: &mut Engine, ec: CanvasId, env: &[Atom], paths: &[PathBuf], b: &mut BoxD, depth: usize) {
    let id0 = e.next_id();
    let c0 = e.canvases.len();
    let mut inst = Inst { ok: true, ..Default::default() };
    let d0 = env.first().map(|a| a.getf()).unwrap_or(0.0);
    let single = |inst: &mut Inst, e: &Engine, id: ObjId| {
        inst.main = Some(id);
        inst.ins = (0..e.ninlets(id)).map(|k| (id, k)).collect();
        inst.outs = (0..e.noutlets(id)).map(|k| (id, k)).collect();
    };
    match b.kind {
        Kind::Obj => {
            let atoms = expand(&box_atoms(b), env);
            if let Some(first) = atoms.first() {
                let name = first.to_string();
                let mut done = false;
                if name == "clone" {
                    done = true;
                    match clone::create_clone(e, ec, &atoms[1..], paths, depth) {
                        Ok((i, o, _)) => {
                            inst.ins = i.into_iter().map(|x| (x, 0)).collect();
                            inst.outs = o.into_iter().map(|x| (x, 0)).collect();
                            inst.clone = true;
                        }
                        Err(err) => {
                            e.w.error(&format!("clone: {}", err));
                            inst.ok = false;
                        }
                    }
                } else if (!e.registry.contains_key(name.as_str()) && !crate::piece::find(&e.w, &e.canvases[ec].dir, paths, &name)) || name.contains('/') {
                    if let Some(p) = patch::locate_abstraction(e, ec, paths, &name) {
                        done = true;
                        match load_abstraction(e, ec, &p, &atoms[1..], depth) {
                            Ok((sub, i, o)) => {
                                inst.ins = i.into_iter().map(|x| (x, 0)).collect();
                                inst.outs = o.into_iter().map(|x| (x, 0)).collect();
                                inst.abstraction = true;
                                b.sub = Some(Box::new(sub));
                            }
                            Err(err) => {
                                e.w.error(&err);
                                inst.ok = false;
                            }
                        }
                    }
                }
                if !done {
                    match e.create(ec, &atoms) {
                        Ok(id) => single(&mut inst, e, id),
                        Err(err) => {
                            e.w.error(&err);
                            inst.ok = false;
                        }
                    }
                }
            }
        }
        Kind::Msg => {
            let obj = og::MsgBox::new(box_atoms(b), d0);
            let id = e.add(ec, sym("msg"), Box::new(obj));
            single(&mut inst, e, id);
        }
        Kind::Float | Kind::Symbol | Kind::List => {
            let kname = match b.kind {
                Kind::Float => "floatatom",
                Kind::Symbol => "symbolatom",
                _ => "listbox",
            };
            let mut rec = vec![TAtom::F(b.x as f32), TAtom::F(b.y as f32)];
            rec.extend(b.params.iter().cloned());
            let atoms = expand(&rec, env);
            let id = e.next_id();
            let obj = og::AtomBox::new(kname, &atoms, &mut e.w, id);
            let id = e.add(ec, sym(kname), Box::new(obj));
            single(&mut inst, e, id);
        }
        Kind::Sub => {
            let name = sub_name(b);
            let sub = b.sub.get_or_insert_with(|| Box::new(CanvasD::new_sub(&name)));
            let dir = e.canvases[ec].dir.clone();
            let c = e.new_canvas(Some(ec), dir, &name, d0, false);
            sub.ec = c;
            sub.env = env.to_vec();
            sub.paths = paths.to_vec();
            if depth < 100 {
                instantiate(e, sub, depth + 1);
            }
            let (i, o) = update_ports(e, sub);
            inst.ins = i.into_iter().map(|x| (x, 0)).collect();
            inst.outs = o.into_iter().map(|x| (x, 0)).collect();
        }
        Kind::Array => {
            let atoms = expand(&b.params, env);
            let name = atoms.first().and_then(|a| a.s().cloned()).unwrap_or_else(|| sym("array"));
            let size = atoms.get(1).map(|a| a.getf()).unwrap_or(100.0).max(1.0) as usize;
            let id = e.next_id();
            let (obj, arr) = tables::ArrayObj::create(&name, size, &mut e.w, id);
            e.add(ec, sym("array"), Box::new(obj));
            {
                let mut a = arr.borrow_mut();
                for (k, v) in b.data.iter().enumerate() {
                    if k < a.len() {
                        a[k] = *v;
                    }
                }
            }
            inst.main = Some(id);
            inst.array = Some(arr);
        }
        Kind::Raw => {
            let a = rec_atoms(&b.text);
            if a.len() > 2 && a[1] == TAtom::S(sym("scalar")) {
                let atoms = expand(&a[2..], env);
                let mut errs = vec![];
                inst.scalar = e.w.ds.read_scalar(ec, &atoms, &mut 0, &mut errs);
                for m in errs {
                    e.w.error(&m);
                }
            }
        }
        Kind::Text => {}
    }
    inst.objs = (id0..e.next_id()).filter(|&i| e.obj_ref(i).is_some() && e.obj_canvas(i) == ec).collect();
    inst.canvases = (c0..e.canvases.len()).filter(|&k| e.canvases[k].parent == Some(ec) && e.canvases[k].alive).collect();
    if inst.abstraction || inst.clone {
        restore_state(e, &inst.canvases, &b.extra);
    }
    // a piece's state kept in the patch (`#A _state ...`, see collect_state)
    if let (Kind::Obj, Some(id)) = (b.kind, inst.main) {
        for r in b.extra.iter().filter(|r| is_piece_state(r)) {
            let a = literal(&parse_text(r)[2..]);
            e.deliver(id, 0, Msg::new(sym(rpd_piece::STATE), a));
            // the state can bring ports (a field's sources and sensors): count them again
            e.fit_ports(id);
            inst.ins = (0..e.ninlets(id)).map(|k| (id, k)).collect();
            inst.outs = (0..e.noutlets(id)).map(|k| (id, k)).collect();
        }
    }
    b.inst = inst;
}

/// a piece's state record (`#A _state ...`)
fn is_piece_state(r: &str) -> bool {
    r.starts_with("#A _state")
}

fn is_state_rec(r: &str) -> bool {
    r.starts_with("#A saved") || r.starts_with("#A set")
}

/// Replay `#A saved` / `#A set n` records to an abstraction's or clone's instances.
fn restore_state(e: &mut Engine, insts: &[CanvasId], extra: &[String]) {
    let mut phase = insts.len().saturating_sub(1);
    for r in extra.iter().filter(|r| is_state_rec(r)) {
        let a = literal(&parse_text(r)[2..]);
        if r.starts_with("#A set") {
            phase = a.first().map(|x| x.getf()).unwrap_or(0.0) as usize;
        } else if let Some(&c) = insts.get(phase) {
            e.canvas_saved(c, &a);
        }
    }
}

/// Ask every abstraction's [savestate] for its state and store it in the boxes' `#A` records.
pub fn collect_state(e: &mut Engine, c: &mut CanvasD) {
    sync_scalars(e, c);
    for b in &mut c.boxes {
        if b.kind == Kind::Sub {
            if let Some(sub) = &mut b.sub {
                collect_state(e, sub);
            }
        }
        // a piece box: the state it keeps (asked anew each save)
        if let (Kind::Obj, Some(id)) = (b.kind, b.inst.main) {
            b.extra.retain(|r| !is_piece_state(r));
            if let Some(st) = e.piece_state(id) {
                let mut t = vec![TAtom::S(sym("#A")), TAtom::S(sym(rpd_piece::STATE))];
                t.extend(st.iter().map(|a| match a {
                    Atom::F(f) => TAtom::F(*f),
                    Atom::S(s) => TAtom::S(s.clone()),
                    Atom::P(_) => TAtom::S(sym("(pointer)")),
                }));
                b.extra.push(file_atoms(&t));
            }
        }
        if !(b.inst.abstraction || b.inst.clone) {
            continue;
        }
        b.extra.retain(|r| !is_state_rec(r));
        for rec in e.state_records(&b.inst.canvases, b.inst.clone) {
            let t: Vec<TAtom> = rec.iter().map(|a| match a {
                Atom::F(f) => TAtom::F(*f),
                Atom::S(s) => TAtom::S(s.clone()),
                Atom::P(_) => TAtom::S(sym("(pointer)")),
            }).collect();
            b.extra.push(file_atoms(&t));
        }
    }
}

/// Make a canvas's `#X scalar` records say what its scalars hold now (Pd saves live data):
/// records of deleted scalars go, scalars made since ([append], `scalar` messages, reading a
/// file) get records at the end.
fn sync_scalars(e: &mut Engine, c: &mut CanvasD) {
    let live: Vec<crate::ds::ScalarRef> = e.w.ds.glists.get(&c.ec).map(|g| g.borrow().items.clone()).unwrap_or_default();
    let mut gone = vec![];
    let mut seen = vec![];
    for (i, b) in c.boxes.iter_mut().enumerate() {
        if b.kind != Kind::Raw || !b.text.starts_with("#X scalar") {
            continue;
        }
        match &b.inst.scalar {
            Some(sc) if live.iter().any(|x| std::rc::Rc::ptr_eq(x, sc)) => {
                b.text = format!("#X scalar {}", e.w.ds.scalar_text(&sc.borrow()));
                seen.push(sc.clone());
            }
            _ => gone.push(i),
        }
    }
    if !gone.is_empty() {
        c.delete(e, &gone);
    }
    for sc in live {
        if !seen.iter().any(|x| std::rc::Rc::ptr_eq(x, &sc)) {
            let mut b = BoxD::new(Kind::Raw, 0, 0, &format!("#X scalar {}", e.w.ds.scalar_text(&sc.borrow())));
            b.inst = Inst { ok: true, scalar: Some(sc), ..Default::default() };
            c.boxes.push(b);
        }
    }
}

/// Copy live array contents back into the document (before a canvas is rebuilt).
fn snapshot_arrays(b: &mut BoxD) {
    if let Some(arr) = &b.inst.array {
        b.data = arr.borrow().clone();
    }
    if let Some(sub) = &mut b.sub {
        for cb in &mut sub.boxes {
            snapshot_arrays(cb);
        }
    }
}

fn uninst_box(e: &mut Engine, b: &mut BoxD) {
    snapshot_arrays(b);
    if let Some(sc) = b.inst.scalar.take() {
        // keep its current data in the record, and take it out of its canvas
        b.text = format!("#X scalar {}", e.w.ds.scalar_text(&sc.borrow()));
        e.w.ds.remove_scalar(&sc);
    }
    if b.kind == Kind::Obj {
        // an abstraction's contents come from its file and go with its instance
        b.sub = None;
    }
    for &id in &b.inst.objs {
        e.delete_obj(id);
    }
    for &c in &b.inst.canvases {
        e.remove_canvas(c);
    }
    b.inst = Inst::default();
}

// ------------------------------------------------------------------ editing

impl CanvasD {
    /// Add a box and create its engine objects.  New canvases get a loadbang (as in Pd).
    pub fn add_box(&mut self, e: &mut Engine, b: BoxD) -> usize {
        self.boxes.push(b);
        let i = self.boxes.len() - 1;
        self.inst_fresh(e, i);
        i
    }

    fn inst_fresh(&mut self, e: &mut Engine, i: usize) {
        inst_box(e, self.ec, &self.env, &self.paths, &mut self.boxes[i], 0);
        for c in self.boxes[i].inst.canvases.clone() {
            e.loadbang(c);
        }
        e.w.dsp_dirty = true;
    }

    /// Change a box's text: the old objects go, new ones are made, cords are kept where they fit.
    pub fn retext(&mut self, e: &mut Engine, i: usize, text: &str) {
        let b = &mut self.boxes[i];
        if b.text == text && (b.inst.ok || b.kind == Kind::Text) {
            return;
        }
        if b.kind == Kind::Sub && text.split_whitespace().next() == Some("pd") && b.text.split_whitespace().next() == Some("pd") {
            // renaming a subpatch keeps its contents
            b.text = text.to_string();
            let name = sub_name(b);
            if let Some(c) = b.sub.as_ref().map(|s| s.ec) {
                e.rename_canvas(c, name);
            }
            return;
        }
        for k in 0..self.conns.len() {
            let cn = self.conns[k];
            if cn.0 == i || cn.2 == i {
                disconnect_engine(e, &self.boxes, cn);
            }
        }
        let b = &mut self.boxes[i];
        uninst_box(e, b);
        b.text = text.to_string();
        let first = text.split_whitespace().next();
        if matches!(b.kind, Kind::Obj | Kind::Sub) {
            if first == Some("pd") {
                if b.kind != Kind::Sub {
                    b.kind = Kind::Sub;
                    b.sub = None;
                }
            } else if b.kind == Kind::Sub {
                b.kind = Kind::Obj;
                b.sub = None;
            }
        }
        self.inst_fresh(e, i);
        self.reconnect(e, i);
    }

    /// Recreate box `i` from its (changed) document state, keeping its cords where they fit.
    /// Used for property changes that aren't in the box text (atom box params, arrays).
    pub fn rebuild(&mut self, e: &mut Engine, i: usize) {
        for k in 0..self.conns.len() {
            let cn = self.conns[k];
            if cn.0 == i || cn.2 == i {
                disconnect_engine(e, &self.boxes, cn);
            }
        }
        uninst_box(e, &mut self.boxes[i]);
        self.inst_fresh(e, i);
        self.reconnect(e, i);
    }

    /// A single-object box whose object changed its inlet/outlet count (a piece): its
    /// ports follow, and cords to ports that went away are dropped.  True if it changed.
    pub fn sync_ports(&mut self, e: &mut Engine, i: usize) -> bool {
        let Some(id) = self.boxes[i].inst.main else { return false };
        let resized = e.fit_ports(id);
        let (ni, no) = (e.ninlets(id), e.noutlets(id));
        let b = &self.boxes[i];
        if !resized && b.inst.ins.len() == ni && b.inst.outs.len() == no {
            return false;
        }
        let conns = std::mem::take(&mut self.conns);
        for cn in conns {
            if (cn.0 == i && cn.1 >= no) || (cn.2 == i && cn.3 >= ni) {
                disconnect_engine(e, &self.boxes, cn);
                continue;
            }
            self.conns.push(cn);
        }
        let b = &mut self.boxes[i];
        b.inst.ins = (0..ni).map(|k| (id, k)).collect();
        b.inst.outs = (0..no).map(|k| (id, k)).collect();
        true
    }

    /// Re-wire the cords of box `i` in the engine, dropping the ones that no longer fit.
    fn reconnect(&mut self, e: &mut Engine, i: usize) {
        let conns = std::mem::take(&mut self.conns);
        for cn in conns {
            if (cn.0 == i || cn.2 == i) && !connect_engine(e, &self.boxes, cn, false) {
                continue;
            }
            self.conns.push(cn);
        }
    }

    /// After editing inside subpatch box `i`: its inlets/outlets may have changed.
    pub fn refresh_ports(&mut self, e: &mut Engine, i: usize) {
        let Some(sub) = self.boxes[i].sub.as_ref() else { return };
        let (ins, outs) = update_ports(e, sub);
        let ins: Vec<(ObjId, usize)> = ins.into_iter().map(|x| (x, 0)).collect();
        let outs: Vec<(ObjId, usize)> = outs.into_iter().map(|x| (x, 0)).collect();
        if ins == self.boxes[i].inst.ins && outs == self.boxes[i].inst.outs {
            return;
        }
        for k in 0..self.conns.len() {
            let cn = self.conns[k];
            if cn.0 == i || cn.2 == i {
                disconnect_engine(e, &self.boxes, cn);
            }
        }
        self.boxes[i].inst.ins = ins;
        self.boxes[i].inst.outs = outs;
        self.reconnect(e, i);
        e.w.dsp_dirty = true;
    }

    pub fn delete(&mut self, e: &mut Engine, sel: &[usize]) {
        let mut sel: Vec<usize> = sel.iter().copied().filter(|&i| i < self.boxes.len()).collect();
        sel.sort_unstable();
        sel.dedup();
        for &i in &sel {
            uninst_box(e, &mut self.boxes[i]);
        }
        let mut map = vec![usize::MAX; self.boxes.len()];
        let mut n = 0;
        for (i, m) in map.iter_mut().enumerate() {
            if sel.binary_search(&i).is_err() {
                *m = n;
                n += 1;
            }
        }
        self.conns = self
            .conns
            .iter()
            .filter(|c| map[c.0] != usize::MAX && map[c.2] != usize::MAX)
            .map(|&(a, o, b, i)| (map[a], o, map[b], i))
            .collect();
        for &i in sel.iter().rev() {
            self.boxes.remove(i);
        }
        e.w.dsp_dirty = true;
    }

    /// Connect two boxes (doc and engine).  False if it can't be made.
    pub fn connect(&mut self, e: &mut Engine, cn: Conn) -> bool {
        if self.conns.contains(&cn) || cn.0 == cn.2 {
            return false;
        }
        if connect_engine(e, &self.boxes, cn, true) {
            self.conns.push(cn);
            true
        } else {
            false
        }
    }

    pub fn disconnect(&mut self, e: &mut Engine, k: usize) {
        if k < self.conns.len() {
            let cn = self.conns.remove(k);
            disconnect_engine(e, &self.boxes, cn);
        }
    }

    /// The selected boxes and the cords between them, as patch text.
    pub fn copy_text(&self, sel: &[usize]) -> String {
        let mut sel: Vec<usize> = sel.to_vec();
        sel.sort_unstable();
        let mut s = String::from("#N canvas 0 50 450 300 12;\n");
        for &i in &sel {
            if let Some(b) = self.boxes.get(i) {
                save_box(b, &mut s);
            }
        }
        for &(a, o, b, i) in &self.conns {
            if let (Ok(na), Ok(nb)) = (sel.binary_search(&a), sel.binary_search(&b)) {
                let _ = writeln!(s, "#X connect {} {} {} {};", na, o, nb, i);
            }
        }
        s
    }

    /// Add the boxes in patch text, moved by (dx, dy).  Returns their indices.
    pub fn paste(&mut self, e: &mut Engine, text: &str, dx: i32, dy: i32) -> Vec<usize> {
        let Ok(tmp) = parse(text) else { return vec![] };
        let base = self.boxes.len();
        for mut b in tmp.boxes {
            b.x += dx;
            b.y += dy;
            self.add_box(e, b);
        }
        for (a, o, b, i) in tmp.conns {
            self.connect(e, (a + base, o, b + base, i));
        }
        (base..self.boxes.len()).collect()
    }
}

/// What a box is, apart from where it is: boxes with equal keys can keep their engine objects.
fn box_key(b: &BoxD) -> String {
    if b.kind == Kind::Sub {
        let name = b.sub.as_ref().and_then(|s| s.header.get(4)).map(|a| a.to_text()).unwrap_or_default();
        return format!("sub {} {}", b.text, name);
    }
    let light = BoxD {
        kind: b.kind,
        x: 0,
        y: 0,
        text: b.text.clone(),
        width: None,
        width_rec: false,
        extra: b.extra.iter().filter(|r| *r != WIDTH_MARK).cloned().collect(),
        params: b.params.clone(),
        data: vec![],
        had_data: false,
        sub: None,
        inst: Inst::default(),
        exact: None,
    };
    let mut out = String::new();
    save_box(&light, &mut out);
    out
}

/// For each item of `b`, the matching item of `a` (longest common subsequence; the common
/// prefix and suffix are matched first so local edits stay cheap).
fn match_lcs(a: &[String], b: &[String]) -> Vec<Option<usize>> {
    let mut m = vec![None; b.len()];
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        m[pre] = Some(pre);
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        m[b.len() - 1 - suf] = Some(a.len() - 1 - suf);
        suf += 1;
    }
    let (a2, b2) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let (n, k) = (a2.len(), b2.len());
    if n == 0 || k == 0 {
        return m;
    }
    // t[i][j] = LCS length of a2[i..], b2[j..]
    let w = k + 1;
    let mut t = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..k).rev() {
            t[i * w + j] = if a2[i] == b2[j] { t[(i + 1) * w + j + 1] + 1 } else { t[(i + 1) * w + j].max(t[i * w + j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < k {
        if a2[i] == b2[j] {
            m[pre + j] = Some(pre + i);
            i += 1;
            j += 1;
        } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    m
}

/// Turn the live canvas `cur` into `tgt` (a parsed snapshot) with as little engine work as
/// possible: boxes that are the same apart from position keep their objects and state;
/// subpatches are morphed recursively; the rest is deleted or created; cords are rewired.
pub fn morph(e: &mut Engine, cur: &mut CanvasD, tgt: CanvasD) {
    for &cn in &cur.conns {
        disconnect_engine(e, &cur.boxes, cn);
    }
    let ka: Vec<String> = cur.boxes.iter().map(box_key).collect();
    let kb: Vec<String> = tgt.boxes.iter().map(box_key).collect();
    let m = match_lcs(&ka, &kb);
    let mut used = vec![false; ka.len()];
    for i in m.iter().flatten() {
        used[*i] = true;
    }
    let mut old: Vec<Option<BoxD>> = std::mem::take(&mut cur.boxes).into_iter().map(Some).collect();
    // delete first, so names (arrays, receives) are free before anything is created
    for (i, o) in old.iter_mut().enumerate() {
        if !used[i] {
            if let Some(mut b) = o.take() {
                uninst_box(e, &mut b);
            }
        }
    }
    let mut boxes: Vec<BoxD> = vec![];
    let mut fresh = vec![];
    for (j, tb) in tgt.boxes.into_iter().enumerate() {
        match m[j].and_then(|i| old[i].take()) {
            Some(mut b) => {
                b.x = tb.x;
                b.y = tb.y;
                b.width = tb.width;
                b.width_rec = tb.width_rec;
                b.extra = tb.extra;
                if let (Some(s), Some(ts)) = (b.sub.as_mut(), tb.sub) {
                    morph(e, s, *ts);
                    let (ins, outs) = update_ports(e, s);
                    b.inst.ins = ins.into_iter().map(|x| (x, 0)).collect();
                    b.inst.outs = outs.into_iter().map(|x| (x, 0)).collect();
                }
                boxes.push(b);
            }
            None => {
                boxes.push(tb);
                fresh.push(boxes.len() - 1);
            }
        }
    }
    cur.boxes = boxes;
    for i in fresh {
        cur.inst_fresh(e, i);
    }
    cur.header = tgt.header;
    cur.pre = tgt.pre;
    cur.post = tgt.post;
    cur.lead = tgt.lead;
    cur.conns.clear();
    for cn in tgt.conns {
        if connect_engine(e, &cur.boxes, cn, false) {
            cur.conns.push(cn);
        }
    }
    update_ports(e, cur);
    e.w.dsp_dirty = true;
}

pub fn canvas_at<'a>(root: &'a mut CanvasD, path: &[usize]) -> &'a mut CanvasD {
    let mut c = root;
    for &i in path {
        c = c.boxes[i].sub.as_deref_mut().expect("view path");
    }
    c
}

/// After an edit in the canvas at `path`, let every enclosing box update its inlets/outlets.
pub fn refresh_up(e: &mut Engine, root: &mut CanvasD, path: &[usize]) {
    for n in (1..=path.len()).rev() {
        let parent = canvas_at(root, &path[..n - 1]);
        parent.refresh_ports(e, path[n - 1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records as text; cords sorted at the end (Pd writes them after the boxes).
    fn norm(src: &str) -> Vec<String> {
        let all: Vec<String> = parse_records(src).iter().filter(|r| !r.is_empty()).map(|r| r.iter().map(|a| a.to_text()).collect::<Vec<_>>().join(" ")).collect();
        let (mut cords, rest): (Vec<String>, Vec<String>) = all.into_iter().partition(|r| r.starts_with("#X connect"));
        cords.sort();
        rest.into_iter().chain(cords).collect()
    }

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().map(|x| x == "pd").unwrap_or(false) {
                out.push(p);
            }
        }
    }

    /// Morphing keeps the objects of unchanged boxes and wires the target's cords.
    #[test]
    fn morph_keeps_objects() {
        let a = "#N canvas 0 50 450 300 12;\n#X obj 10 10 f 3;\n#X obj 10 40 + 1;\n#X obj 10 70 print x;\n#X connect 0 0 1 0;\n";
        let b = "#N canvas 0 50 450 300 12;\n#X obj 50 10 f 3;\n#X obj 10 70 print x;\n#X obj 10 40 * 2;\n#X connect 0 0 2 0;\n#X connect 2 0 1 0;\n";
        let mut e = Engine::new(48000.0, 0, 0);
        let mut c = parse(a).unwrap();
        start_root(&mut e, &mut c, Path::new("/tmp/x.pd"));
        instantiate(&mut e, &mut c, 0);
        let (f_id, print_id) = (c.boxes[0].inst.main, c.boxes[2].inst.main);
        morph(&mut e, &mut c, parse(b).unwrap());
        assert_eq!(c.boxes.len(), 3);
        assert_eq!(c.boxes[0].inst.main, f_id);
        assert_eq!(c.boxes[0].x, 50);
        assert_eq!(c.boxes[1].inst.main, print_id);
        assert_eq!(c.boxes[2].text, "* 2");
        assert_eq!(c.conns, vec![(0, 0, 2, 0), (2, 0, 1, 0)]);
        let mut out = String::new();
        save_canvas(&c, &mut out);
        assert_eq!(out, b);
    }

    /// Every patch under RPD_ROUNDTRIP_DIR (default tests/patches) saves back to the same records.
    #[test]
    fn roundtrip() {
        let dir = std::env::var("RPD_ROUNDTRIP_DIR").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/tests/patches").into());
        let mut files = vec![];
        walk(Path::new(&dir), &mut files);
        let (mut ok, mut bad) = (0, 0);
        for f in &files {
            let Ok(src) = std::fs::read_to_string(f) else { continue };
            let Ok(c) = parse(&src) else { continue };
            let mut out = String::new();
            save_canvas(&c, &mut out);
            if std::env::var_os("RPD_ROUNDTRIP_DUMP").is_some() {
                eprintln!("{}", out);
            }
            let (a, b) = (norm(&src), norm(&out));
            // widths survive too
            let widths = |t: &str| split_raw(t).iter().filter(|r| width_of(r).is_some() || r.starts_with("#X f ")).count();
            let (wa, wb) = (widths(&src), widths(&out));
            if a == b && wa == wb {
                ok += 1;
            } else {
                bad += 1;
                let k = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
                eprintln!("MISMATCH {}: record {}:\n  orig {:?}\n  save {:?} (widths {} vs {})", f.display(), k, a.get(k), b.get(k), wa, wb);
            }
        }
        eprintln!("roundtrip: {} ok, {} mismatched, of {}", ok, bad, files.len());
        assert_eq!(bad, 0);
    }
}
