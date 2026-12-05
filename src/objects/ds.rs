//! Data-structure objects (Pd's g_traversal.c, g_template.c, x_scalar.c): [struct],
//! [pointer] / [vpointer], [get], [set], [element], [getsize], [setsize], [append],
//! [scalar define] and the drawing instructions ([plot], [drawpolygon], ...).

use super::*;
use crate::ds::{self, bindsym, shown, tmpl_arg, Gptr, Kind, Word};
use std::cell::RefCell;
use std::rc::Rc;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("struct", |a, cx| Struct::new(a, cx, false));
    r.insert("template", |a, cx| Struct::new(a, cx, true));
    r.insert("pointer", |a, cx| Pointer::new(a, cx, false));
    r.insert("vpointer", |a, cx| Pointer::new(a, cx, true));
    r.insert("get", Get::new);
    r.insert("set", Set::new);
    r.insert("element", Element::new);
    r.insert("getsize", GetSize::new);
    r.insert("setsize", SetSize::new);
    r.insert("append", Append::new);
    r.insert("scalar", ScalarDefine::new);
    for n in DRAW_CLASSES {
        r.insert(n, Draw::new);
    }
}

pub const DRAW_CLASSES: [&str; 9] =
    ["drawpolygon", "drawcurve", "filledpolygon", "filledcurve", "plot", "drawnumber", "drawsymbol", "drawtext", "drawarray"];

fn sym_arg(a: &[Atom], i: usize) -> Sym {
    match a.get(i) {
        Some(Atom::S(s)) => s.clone(),
        _ => sym(""),
    }
}

fn ptr_of(m: &Msg) -> Option<Gptr> {
    match m.args.first() {
        Some(Atom::P(p)) if m.is("pointer") => Some(p.clone()),
        _ => None,
    }
}

/// The template a fresh pointer points into, checked against a wanted one (Pd's
/// "%s: got wrong template (%s)"); `want` empty = any.
fn check_tmpl(gp: &Gptr, want: &Sym, what: &str, cx: &mut Cx) -> Option<Sym> {
    let t = gp.template()?;
    if !want.is_empty() && *want != t {
        cx.error(&format!("{} {}: got wrong template ({})", what, want, t));
        return None;
    }
    if !cx.w.ds.templates.contains_key(&t) {
        cx.error(&format!("{}: couldn't find template {}", what, t));
        return None;
    }
    Some(t)
}

// ---------------------------------------------------------------- struct

struct Struct {
    tsym: Sym,
    canvas: crate::engine::CanvasId,
    id: crate::engine::ObjId,
}

impl Struct {
    fn new(a: &[Atom], cx: &mut NewCx, old: bool) -> Result<Box<dyn Obj>, String> {
        let (tsym, fields) = if old {
            // obsolete [template]: named after the containing canvas
            (sym(""), a.to_vec())
        } else {
            let name = sym_arg(a, 0);
            if name.starts_with('-') {
                cx.w.post(&format!("warning: struct '{}' initial '-' may confuse get/set, etc.", name));
            }
            (bindsym(&name), a.get(1..).map(|x| x.to_vec()).unwrap_or_default())
        };
        let mut errs = vec![];
        let post = cx.w.ds.add_struct(&tsym, cx.id, fields, &mut errs);
        for e in errs {
            cx.w.error(&e);
        }
        if let Some(p) = post {
            cx.w.post(&p);
        }
        cx.w.ds.struct_canvas.insert(cx.canvas, tsym.clone());
        ok(Struct { tsym, canvas: cx.canvas, id: cx.id })
    }
}

impl Obj for Struct {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _inlet: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            // Pd's gtemplate_add: "add <canvas> <field> <value> ..."
            "add" => {
                let Some(cname) = m.arg_s(0) else {
                    cx.error("gtemplate_add: needs a symbol argument for canvas");
                    return;
                };
                let Some(c) = cx.w.ds.find_canvas(&cname) else {
                    cx.error(&format!("gtemplate_add: no canvas named '{}'", cname));
                    return;
                };
                let mut errs = vec![];
                // Pd makes the scalar in the struct's own canvas but adds it to the named one
                let Some(sc) = cx.w.ds.new_scalar(&self.tsym, &mut errs) else {
                    for e in errs {
                        cx.error(&e);
                    }
                    return;
                };
                let t = cx.w.ds.templates.get(&self.tsym).cloned();
                if let Some(t) = t {
                    let mut i = 1;
                    while i + 1 < m.args.len() {
                        match &m.args[i] {
                            Atom::S(name) => match t.find(name) {
                                None => cx.error(&format!("gtemplate_add: field {} not found", name)),
                                Some(k) => match (t.fields[k].kind, &m.args[i + 1]) {
                                    (Kind::Float, Atom::F(f)) => sc.borrow_mut().w[k] = Word::F(*f),
                                    (Kind::Float, v) => cx.error(&format!("gtemplate_add: can't set float field {} to {}", name, v)),
                                    (Kind::Symbol, Atom::S(s)) => sc.borrow_mut().w[k] = Word::S(s.clone()),
                                    (Kind::Symbol, v) => {
                                        cx.error(&format!("gtemplate_add: can't set symbol field {} to {}", name, fmt_g(v.getf())))
                                    }
                                    _ => cx.error(&format!("gtemplate_add: can't initialize field {} (float or symbol only)", name)),
                                },
                            },
                            v => cx.error(&format!("gtemplate_add: field name {} not a symbol", fmt_g(v.getf()))),
                        }
                        i += 2;
                    }
                }
                cx.w.ds.glist(c).borrow_mut().items.push(sc);
                cx.w.ds.touch();
            }
            _ => cx.error(&format!("struct: no method for '{}'", m.sel)),
        }
    }
    fn free(&mut self, w: &mut World) {
        w.ds.remove_struct(&self.tsym, self.id);
        if w.ds.struct_canvas.get(&self.canvas) == Some(&self.tsym) {
            w.ds.struct_canvas.remove(&self.canvas);
        }
    }
}

// ---------------------------------------------------------------- pointer

struct Pointer {
    gp: Rc<RefCell<Option<Gptr>>>,
    /// shared name ([vpointer]), None for a private [pointer]
    name: Option<Sym>,
    types: Vec<Sym>,
}

impl Pointer {
    fn new(a: &[Atom], cx: &mut NewCx, shared: bool) -> Result<Box<dyn Obj>, String> {
        let mut a = a;
        let mut name = None;
        if shared {
            name = Some(sym_arg(a, 0));
            if !a.is_empty() {
                a = &a[1..];
            }
        }
        let gp = match &name {
            Some(n) if !n.is_empty() => {
                let e = cx.w.ds.shared.entry(n.clone()).or_insert_with(|| (Rc::new(RefCell::new(None)), 0));
                e.1 += 1;
                e.0.clone()
            }
            _ => Rc::new(RefCell::new(None)),
        };
        let types = a.iter().map(|x| tmpl_arg(&x.s().map(|s| s.to_string()).unwrap_or_default())).collect();
        ok(Pointer { gp, name, types })
    }
    fn nout(&self) -> usize {
        self.types.len() + 2
    }
    fn bang_out(&self) -> usize {
        self.types.len() + 1
    }
    fn output(&self, cx: &mut Cx) {
        let Some(gp) = self.gp.borrow().clone() else { return };
        let t = gp.template().unwrap_or_else(|| sym(""));
        let o = self.types.iter().position(|x| *x == t).unwrap_or(self.types.len());
        cx.out(o, Msg::pointer(gp));
    }
    /// For a [vpointer], an unset/stale pointer bangs the last outlet; [pointer] complains.
    fn fail(&self, what: &str, cx: &mut Cx) {
        if self.name.is_some() {
            cx.outb(self.bang_out());
        } else {
            cx.error(what);
        }
    }
    fn fresh(&self, headok: bool) -> Option<Gptr> {
        self.gp.borrow().clone().filter(|g| g.check(headok))
    }
    fn setandoutput(&self, sc: Option<ds::ScalarRef>, gl: &ds::GlistRef, cx: &mut Cx) {
        match sc {
            Some(sc) => {
                *self.gp.borrow_mut() = Some(Gptr::to(gl, &sc));
                self.output(cx);
            }
            None => {
                *self.gp.borrow_mut() = None;
                cx.outb(self.bang_out());
            }
        }
    }
    fn next(&self, skip: usize, tmpl: Sym, wantselected: bool, cx: &mut Cx) {
        let tmpl = if &*tmpl == "pd--" { sym("") } else { tmpl };
        let Some(gp) = self.gp.borrow().clone() else {
            self.fail("pointer next: no current pointer", cx);
            return;
        };
        let Gptr::Glist { gl, sc, valid } = gp else {
            cx.error("pointer next: lists only, not arrays");
            return;
        };
        if gl.borrow().valid != valid {
            cx.error("pointer next: stale pointer");
            return;
        }
        if wantselected {
            cx.error("pointer vnext: next-selected only works for a visible window");
            return;
        }
        let items = gl.borrow().items.clone();
        let mut pos: Option<usize> = sc.as_ref().and_then(|s| items.iter().position(|x| Rc::ptr_eq(x, s)));
        let mut found = sc.clone();
        for _ in 0..skip {
            let mut i = match pos {
                None => 0,
                Some(p) => p + 1,
            };
            while i < items.len() && !(tmpl.is_empty() || items[i].borrow().tmpl == tmpl) {
                i += 1;
            }
            if i >= items.len() {
                found = None;
                break;
            }
            pos = Some(i);
            found = Some(items[i].clone());
        }
        self.setandoutput(found, &gl, cx);
    }
}

/// Walk a field path `field [index subfield]...` in `words` of template `tmpl` and run `f`
/// on the last field's word.  `room`: atoms the caller needs after an array's subfield name
/// (Pd's get: 0, set: 1).
fn walk<R>(
    d: &ds::Ds,
    tmpl: &Sym,
    words: &mut Vec<Word>,
    args: &[Atom],
    narg: &mut usize,
    what: &str,
    room: usize,
    f: &mut dyn FnMut(&ds::Field, &mut Word, &Sym, usize) -> R,
) -> Result<R, String> {
    let Atom::S(name) = &args[*narg] else {
        let rest: Vec<String> = args[*narg..].iter().map(|a| a.to_string()).collect();
        return Err(format!("{}: non-symbol field name:\n{}", what, rest.join(" ")));
    };
    let t = d.templates.get(tmpl).ok_or_else(|| format!("{}: couldn't find template {}", what, tmpl))?;
    let k = t.find(name).ok_or_else(|| format!("{}: {}.{}: no such field", what, tmpl, name))?;
    let fld = t.fields[k].clone();
    if fld.kind != Kind::Array {
        return Ok(f(&fld, &mut words[k], tmpl, *narg));
    }
    if *narg + 2 + room >= args.len() || !matches!(args[*narg + 1], Atom::F(_)) || !matches!(args[*narg + 2], Atom::S(_)) {
        return Err(format!("{}: array {}.{} needs index and subfield name", what, tmpl, name));
    }
    if !d.templates.contains_key(&fld.arr) {
        return Err(format!("{}: couldn't find template {}", what, fld.arr));
    }
    let Word::A(arr) = &words[k] else { return Err(format!("{}: bad array", what)) };
    let arr = arr.clone();
    let mut a = arr.borrow_mut();
    let n = a.elems.len();
    let idx = (args[*narg + 1].getf() as i64).clamp(0, n as i64 - 1).max(0) as usize;
    *narg += 2;
    let sub = &mut a.elems[idx];
    walk(d, &fld.arr, sub, args, narg, what, room, f)
}

impl Obj for Pointer {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        self.nout()
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            // right inlet: a pointer sets ours (Pd: inlet_new(..., "pointer", "set"))
            match ptr_of(m) {
                Some(p) => *self.gp.borrow_mut() = Some(p),
                None => cx.error(&format!("inlet: expected 'pointer' but got '{}'", m.sel)),
            }
            return;
        }
        match &*m.sel {
            "pointer" => {
                if let Some(p) = ptr_of(m) {
                    *self.gp.borrow_mut() = Some(p);
                    self.bang(cx);
                }
            }
            "bang" => self.bang(cx),
            "traverse" => {
                let s = m.arg_s(0).unwrap_or_else(|| sym(""));
                match cx.w.ds.find_canvas(&s) {
                    Some(c) => {
                        let gl = cx.w.ds.glist(c);
                        *self.gp.borrow_mut() = Some(Gptr::head(&gl));
                    }
                    None => cx.error(&format!("pointer: list '{}' not found", s)),
                }
            }
            "next" => {
                let skip = if m.args.is_empty() { 1 } else { m.arg_f(0) as i64 };
                let t = tmpl_arg(&m.arg_s(1).map(|s| s.to_string()).unwrap_or_default());
                self.next(skip.max(0) as usize, t, m.arg_f(2) != 0.0, cx);
            }
            "vnext" => self.next(1, sym(""), m.arg_f(0) != 0.0, cx),
            "rewind" => {
                let Some(gp) = self.fresh(true) else {
                    self.fail("pointer rewind: empty pointer", cx);
                    return;
                };
                match gp {
                    Gptr::Glist { gl, .. } => {
                        *self.gp.borrow_mut() = Some(Gptr::head(&gl));
                        self.bang(cx);
                    }
                    _ => cx.error("pointer rewind: sorry, unavailable for arrays"),
                }
            }
            "delete" => {
                let Some(gp) = self.gp.borrow().clone() else {
                    cx.error("pointer delete: no current pointer");
                    return;
                };
                let Gptr::Glist { gl, sc, valid } = gp else {
                    cx.error("pointer delete: lists only, not arrays");
                    return;
                };
                if gl.borrow().valid != valid {
                    cx.error("pointer delete: stale pointer");
                    return;
                }
                let Some(sc) = sc else {
                    cx.error("pointer delete: pointing to head");
                    return;
                };
                cx.w.ds.notify_delete(&gl, &sc);
                let nv = ds::next_valid();
                let mut g = gl.borrow_mut();
                // Pd leaves the pointer on the deleted scalar but re-validates it: a "next"
                // then continues from where it was
                let pos = g.items.iter().position(|x| Rc::ptr_eq(x, &sc));
                if let Some(p) = pos {
                    g.items.remove(p);
                }
                g.valid = nv;
                drop(g);
                let prev = pos.and_then(|p| p.checked_sub(1)).and_then(|p| gl.borrow().items.get(p).cloned());
                *self.gp.borrow_mut() = Some(Gptr::Glist { gl: gl.clone(), sc: prev, valid: nv });
                cx.w.ds.touch();
            }
            "equal" => {
                let Some(other) = m.args.first().and_then(|a| if let Atom::P(p) = a { Some(p.clone()) } else { None }) else {
                    cx.error("bad arguments for message 'equal' to object 'pointer'");
                    return;
                };
                let Some(gp) = self.fresh(true) else {
                    self.fail("pointer equal: empty pointer", cx);
                    return;
                };
                if gp == other {
                    self.output(cx);
                } else {
                    cx.outb(self.bang_out());
                }
            }
            "send" => {
                let Some(s) = m.arg_s(0) else { return };
                if !cx.w.receivers.contains_key(&s) {
                    cx.error(&format!("{}: no such object", s));
                } else if let Some(gp) = self.fresh(true) {
                    cx.send(s, Msg::pointer(gp));
                } else {
                    self.fail("pointer send: empty pointer", cx);
                }
            }
            "send-window" => {
                if self.fresh(true).is_none() {
                    self.fail("pointer send-window: empty pointer", cx);
                }
                // window messages (vis etc.) only concern Pd's Tk GUI
            }
            "nearest" => {
                let Some(gp) = self.gp.borrow().clone() else {
                    cx.error("pointer nearest: no current pointer");
                    return;
                };
                let Gptr::Glist { gl, valid, .. } = gp else {
                    cx.error("pointer nearest: initial pointer is an array");
                    return;
                };
                if gl.borrow().valid != valid {
                    cx.error("pointer nearest: stale pointer");
                    return;
                }
                let (x, y) = (m.arg_f(0), m.arg_f(1));
                let mut best: Option<(f32, ds::ScalarRef)> = None;
                for sc in gl.borrow().items.iter() {
                    let (sx, sy) = base_xy(&cx.w.ds, &sc.borrow());
                    let d = (sx - x) * (sx - x) + (sy - y) * (sy - y);
                    if best.as_ref().map(|b| d < b.0).unwrap_or(d < 1e35) {
                        best = Some((d, sc.clone()));
                    }
                }
                if let Some((_, sc)) = best {
                    self.setandoutput(Some(sc), &gl, cx);
                }
            }
            "get" => {
                if m.args.is_empty() {
                    return;
                }
                let Some(gp) = self.fresh(false) else {
                    self.fail("pointer_set: stale or empty pointer", cx);
                    return;
                };
                let t = gp.template().unwrap();
                if !cx.w.ds.templates.contains_key(&t) {
                    cx.error(&format!("pointer_set: couldn't find template {}", t));
                    return;
                }
                let d = &cx.w.ds;
                let res = gp.with_words(|w| {
                    let mut out = vec![];
                    let mut narg = 0;
                    while narg < m.args.len() {
                        let r = walk(d, &t, w, &m.args, &mut narg, "pointer_get", 0, &mut |_, wd, _, _| match wd {
                            Word::F(f) => vec![Atom::F(*f)],
                            Word::S(s) => vec![Atom::S(s.clone())],
                            Word::T(t) => t.clone(),
                            Word::A(_) => vec![],
                        })?;
                        out.extend(r);
                        narg += 1;
                    }
                    Ok::<_, String>(out)
                });
                match res {
                    Some(Ok(v)) => cx.outlist(self.bang_out(), v),
                    Some(Err(e)) => cx.error(&e),
                    None => {}
                }
            }
            "set" => {
                if m.args.len() == 1 {
                    if let Atom::P(p) = &m.args[0] {
                        *self.gp.borrow_mut() = Some(p.clone());
                        return;
                    }
                }
                let Some(gp) = self.fresh(false) else {
                    self.fail("pointer_set: stale or empty pointer", cx);
                    return;
                };
                let t = gp.template().unwrap();
                if !cx.w.ds.templates.contains_key(&t) {
                    cx.error(&format!("pointer_set: couldn't find template {}", t));
                    return;
                }
                let d = &cx.w.ds;
                let args = &m.args;
                let res = gp.with_words(|w| {
                    let mut narg = 0;
                    while narg < args.len() {
                        let done = walk(d, &t, w, args, &mut narg, "pointer_set", 1, &mut |fld, wd, tm, narg| -> Result<bool, String> {
                            Ok(match fld.kind {
                                Kind::Float => match args.get(narg + 1) {
                                    Some(Atom::F(f)) => {
                                        *wd = Word::F(*f);
                                        false
                                    }
                                    _ => return Err(format!("pointer_set: {}.{}: needs float argument", tm, fld.name)),
                                },
                                Kind::Symbol => match args.get(narg + 1) {
                                    // Pd stores the field name here, not the value (a Pd bug, matched)
                                    Some(Atom::S(_)) => {
                                        *wd = Word::S(args[narg].s().cloned().unwrap_or_else(|| sym("")));
                                        false
                                    }
                                    _ => return Err(format!("pointer_set: {}.{}: needs symbol argument", tm, fld.name)),
                                },
                                Kind::Text => {
                                    *wd = Word::T(args[narg + 1..].to_vec());
                                    true
                                }
                                Kind::Array => false,
                            })
                        })??;
                        if done {
                            break;
                        }
                        narg += 2;
                    }
                    Ok::<_, String>(())
                });
                if let Some(Err(e)) = res {
                    cx.error(&e);
                }
                cx.w.ds.touch();
            }
            _ => cx.error(&format!("pointer: no method for '{}'", m.sel)),
        }
    }
    fn free(&mut self, w: &mut World) {
        if let Some(n) = &self.name {
            if let Some(e) = w.ds.shared.get_mut(n) {
                e.1 = e.1.saturating_sub(1);
                if e.1 == 0 {
                    w.ds.shared.remove(n);
                }
            }
        }
    }
}

impl Pointer {
    fn bang(&self, cx: &mut Cx) {
        if self.fresh(true).is_none() {
            self.fail("pointer bang: empty pointer", cx);
            return;
        }
        self.output(cx);
    }
}

/// A scalar's x and y fields (Pd's scalar_getbasexy; 0 when it has none).
pub fn base_xy(d: &ds::Ds, s: &ds::Scalar) -> (f32, f32) {
    let Some(t) = d.templates.get(&s.tmpl) else { return (0.0, 0.0) };
    let get = |n: &str| match t.find(n).map(|i| &s.w[i]) {
        Some(Word::F(f)) if t.fields[t.find(n).unwrap()].kind == Kind::Float => *f,
        _ => 0.0,
    };
    (get("x"), get("y"))
}

// ---------------------------------------------------------------- get

struct Get {
    tmpl: Sym,
    vars: Vec<Sym>,
}

impl Get {
    fn new(a: &[Atom], _cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let tmpl = tmpl_arg(&sym_arg(a, 0));
        let vars = if a.len() < 2 { vec![sym("")] } else { (1..a.len()).map(|i| sym_arg(a, i)).collect() };
        ok(Get { tmpl, vars })
    }
}

impl Obj for Get {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        self.vars.len()
    }
    fn msg(&mut self, _inlet: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "pointer" => {
                let Some(gp) = ptr_of(m) else { return };
                if !gp.check(false) {
                    cx.error("get: stale or empty pointer");
                    return;
                }
                let Some(t) = check_tmpl(&gp, &self.tmpl, "get", cx) else { return };
                let tp = cx.w.ds.templates.get(&t).unwrap().clone();
                let vals = gp.with_words(|w| {
                    let mut out = vec![];
                    for (i, v) in self.vars.iter().enumerate().rev() {
                        match tp.find(v) {
                            Some(k) => match &w[k] {
                                Word::F(f) => out.push((i, Ok(Msg::float(*f)))),
                                Word::S(s) => out.push((i, Ok(Msg::symbol(s.clone())))),
                                _ => out.push((i, Err(format!("get: {}.{} is not a number or symbol", t, v)))),
                            },
                            None => out.push((i, Err(format!("get: {}.{}: no such field", t, v)))),
                        }
                    }
                    out
                });
                for (i, r) in vals.unwrap_or_default() {
                    match r {
                        Ok(msg) => cx.out(i, msg),
                        Err(e) => cx.error(&e),
                    }
                }
            }
            "set" => {
                if self.vars.len() != 1 {
                    cx.error("get: cannot set multiple fields.");
                } else {
                    self.tmpl = tmpl_arg(&m.arg_s(0).unwrap_or_else(|| sym("")));
                    self.vars[0] = m.arg_s(1).unwrap_or_else(|| sym(""));
                }
            }
            _ => cx.error(&format!("get: no method for '{}'", m.sel)),
        }
    }
}

// ---------------------------------------------------------------- set

struct Set {
    tmpl: Sym,
    vars: Vec<Sym>,
    vals: Vec<Atom>,
    issym: bool,
    gp: Option<Gptr>,
}

impl Set {
    fn new(a: &[Atom], _cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let mut a = a;
        let issym = matches!(a.first(), Some(Atom::S(s)) if &**s == "-symbol");
        if issym {
            a = &a[1..];
        }
        let tmpl = tmpl_arg(&sym_arg(a, 0));
        let vars: Vec<Sym> = if a.len() < 2 { vec![sym("")] } else { (1..a.len()).map(|i| sym_arg(a, i)).collect() };
        let vals = vec![if issym { Atom::S(sym("")) } else { Atom::F(0.0) }; vars.len()];
        ok(Set { tmpl, vars, vals, issym, gp: None })
    }
    fn bang(&mut self, cx: &mut Cx) {
        let Some(gp) = self.gp.clone().filter(|g| g.check(false)) else {
            cx.error("set: empty pointer");
            return;
        };
        let Some(t) = check_tmpl(&gp, &self.tmpl, "set", cx) else { return };
        let tp = cx.w.ds.templates.get(&t).unwrap().clone();
        let mut errs = vec![];
        gp.with_words(|w| {
            for (v, val) in self.vars.iter().zip(&self.vals) {
                match tp.find(v) {
                    Some(k) => match (tp.fields[k].kind, val) {
                        (Kind::Float, Atom::F(f)) => w[k] = Word::F(*f),
                        (Kind::Symbol, Atom::S(s)) => w[k] = Word::S(s.clone()),
                        (Kind::Float, _) => errs.push(format!("{}.{}: not a number", t, v)),
                        _ => errs.push(format!("{}.{}: not a symbol", t, v)),
                    },
                    None => errs.push(format!("{}.{}: no such field", t, v)),
                }
            }
        });
        for e in errs {
            cx.w.error(&e);
        }
        cx.w.ds.touch();
    }
}

impl Obj for Set {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        self.vars.len() + 1
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn list_method(&self) -> bool {
        false
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let n = self.vars.len();
        if inlet == n {
            match ptr_of(m) {
                Some(p) => self.gp = Some(p),
                None => cx.error(&format!("inlet: expected 'pointer' but got '{}'", m.sel)),
            }
            return;
        }
        if inlet > 0 {
            match (self.issym, &*m.sel) {
                (false, "float") => self.vals[inlet] = Atom::F(m.arg_f(0)),
                (true, "symbol") => self.vals[inlet] = Atom::S(m.arg_s(0).unwrap_or_else(|| sym(""))),
                _ => cx.error(&format!("inlet: expected '{}' but got '{}'", if self.issym { "symbol" } else { "float" }, m.sel)),
            }
            return;
        }
        match &*m.sel {
            "float" if !self.issym => {
                self.vals[0] = Atom::F(m.arg_f(0));
                self.bang(cx);
            }
            "symbol" if self.issym => {
                self.vals[0] = Atom::S(m.arg_s(0).unwrap_or_else(|| sym("")));
                self.bang(cx);
            }
            "float" | "symbol" => cx.error("set: type mismatch or no field specified"),
            "bang" => self.bang(cx),
            "set" => {
                if n != 1 {
                    cx.error("set: cannot set multiple fields.");
                } else {
                    self.tmpl = tmpl_arg(&m.arg_s(0).unwrap_or_else(|| sym("")));
                    self.vars[0] = m.arg_s(1).unwrap_or_else(|| sym(""));
                    self.vals[0] = if self.issym { Atom::S(sym("")) } else { Atom::F(0.0) };
                }
            }
            _ => cx.error(&format!("set: no method for '{}'", m.sel)),
        }
    }
}

// ---------------------------------------------------------------- element / getsize / setsize

/// Find array field `field` of the data `gp` points to; (array, element template).
fn array_field(gp: &Gptr, want: &Sym, field: &Sym, what: &str, cx: &mut Cx) -> Option<(ds::ArrRef, Sym)> {
    let t = check_tmpl(gp, want, what, cx)?;
    let tp = cx.w.ds.templates.get(&t).unwrap();
    let Some(k) = tp.find(field) else {
        cx.error(&format!("{}: couldn't find array field {}", what, field));
        return None;
    };
    if tp.fields[k].kind != Kind::Array {
        cx.error(&format!("{}: field {} not of type array", what, field));
        return None;
    }
    let et = tp.fields[k].arr.clone();
    let arr = gp.with_words(|w| if let Word::A(a) = &w[k] { Some(a.clone()) } else { None }).flatten()?;
    Some((arr, et))
}

struct Element {
    tmpl: Sym,
    field: Sym,
    parent: Option<Gptr>,
}

impl Element {
    fn new(a: &[Atom], _cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        ok(Element { tmpl: tmpl_arg(&sym_arg(a, 0)), field: sym_arg(a, 1), parent: None })
    }
}

impl Obj for Element {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            match ptr_of(m) {
                Some(p) => self.parent = Some(p),
                None => cx.error(&format!("inlet: expected 'pointer' but got '{}'", m.sel)),
            }
            return;
        }
        match &*m.sel {
            "float" => {
                let Some(gp) = self.parent.clone().filter(|g| g.check(false)) else {
                    cx.error("element: empty pointer");
                    return;
                };
                let Some((arr, et)) = array_field(&gp, &self.tmpl, &self.field, "element", cx) else { return };
                if !cx.w.ds.templates.contains_key(&et) {
                    cx.error(&format!("element: couldn't find field template {}", et));
                    return;
                }
                let n = arr.borrow().elems.len() as i64;
                let idx = (m.arg_f(0) as i64).min(n - 1).max(0) as usize;
                let valid = arr.borrow().valid;
                cx.out(0, Msg::pointer(Gptr::Array { arr, idx, valid }));
            }
            "set" => {
                self.tmpl = tmpl_arg(&m.arg_s(0).unwrap_or_else(|| sym("")));
                self.field = m.arg_s(1).unwrap_or_else(|| sym(""));
            }
            _ => cx.error(&format!("element: no method for '{}'", m.sel)),
        }
    }
}

struct GetSize {
    tmpl: Sym,
    field: Sym,
}

impl GetSize {
    fn new(a: &[Atom], _cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        ok(GetSize { tmpl: tmpl_arg(&sym_arg(a, 0)), field: sym_arg(a, 1) })
    }
}

impl Obj for GetSize {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _inlet: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "pointer" => {
                let Some(gp) = ptr_of(m) else { return };
                if !gp.check(false) {
                    cx.error("getsize: stale or empty pointer");
                    return;
                }
                if let Some((arr, _)) = array_field(&gp, &self.tmpl, &self.field, "getsize", cx) {
                    let n = arr.borrow().elems.len();
                    cx.outf(0, n as f32);
                }
            }
            "set" => {
                self.tmpl = tmpl_arg(&m.arg_s(0).unwrap_or_else(|| sym("")));
                self.field = m.arg_s(1).unwrap_or_else(|| sym(""));
            }
            _ => cx.error(&format!("getsize: no method for '{}'", m.sel)),
        }
    }
}

struct SetSize {
    tmpl: Sym,
    field: Sym,
    gp: Option<Gptr>,
}

impl SetSize {
    fn new(a: &[Atom], _cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        ok(SetSize { tmpl: tmpl_arg(&sym_arg(a, 0)), field: sym_arg(a, 1), gp: None })
    }
}

impl Obj for SetSize {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            match ptr_of(m) {
                Some(p) => self.gp = Some(p),
                None => cx.error(&format!("inlet: expected 'pointer' but got '{}'", m.sel)),
            }
            return;
        }
        match &*m.sel {
            "float" => {
                let Some(gp) = self.gp.clone().filter(|g| g.check(false)) else {
                    cx.error("setsize: empty pointer");
                    return;
                };
                let Some((arr, et)) = array_field(&gp, &self.tmpl, &self.field, "setsize", cx) else { return };
                if !cx.w.ds.templates.contains_key(&et) {
                    cx.error(&format!("setsize: couldn't find field template {}", et));
                    return;
                }
                let newsize = (m.arg_f(0) as i64).max(1) as usize;
                let n = arr.borrow().elems.len();
                if newsize == n {
                    return;
                }
                if newsize < n {
                    arr.borrow_mut().elems.truncate(newsize);
                } else {
                    let more: Vec<Vec<Word>> = (n..newsize).map(|_| cx.w.ds.new_words(&et)).collect();
                    arr.borrow_mut().elems.extend(more);
                }
                arr.borrow_mut().valid = ds::next_valid();
                cx.w.ds.touch();
            }
            "set" => {
                self.tmpl = tmpl_arg(&m.arg_s(0).unwrap_or_else(|| sym("")));
                self.field = m.arg_s(1).unwrap_or_else(|| sym(""));
            }
            _ => cx.error(&format!("setsize: no method for '{}'", m.sel)),
        }
    }
}

// ---------------------------------------------------------------- append

struct Append {
    tmpl: Sym,
    vars: Vec<Sym>,
    vals: Vec<f32>,
    gp: Option<Gptr>,
}

impl Append {
    fn new(a: &[Atom], _cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let tmpl = tmpl_arg(&sym_arg(a, 0));
        let vars: Vec<Sym> = if a.len() < 2 { vec![sym("")] } else { (1..a.len()).map(|i| sym_arg(a, i)).collect() };
        let vals = vec![0.0; vars.len()];
        ok(Append { tmpl, vars, vals, gp: None })
    }
}

impl Obj for Append {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        self.vars.len() + 1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn list_method(&self) -> bool {
        false
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let n = self.vars.len();
        if inlet == n {
            match ptr_of(m) {
                Some(p) => self.gp = Some(p),
                None => cx.error(&format!("inlet: expected 'pointer' but got '{}'", m.sel)),
            }
            return;
        }
        if inlet > 0 {
            match m.as_float() {
                Some(f) => self.vals[inlet] = f,
                None => cx.error(&format!("inlet: expected 'float' but got '{}'", m.sel)),
            }
            return;
        }
        match &*m.sel {
            "float" => {
                if self.tmpl.is_empty() {
                    cx.error("append: no template supplied");
                    return;
                }
                if !cx.w.ds.templates.contains_key(&self.tmpl) {
                    cx.error(&format!("append: couldn't find template {}", self.tmpl));
                    return;
                }
                let Some(gp) = self.gp.clone() else {
                    cx.error("append: no current pointer");
                    return;
                };
                let Gptr::Glist { gl, sc: cur, valid } = gp else {
                    cx.error("append: lists only, not arrays");
                    return;
                };
                if gl.borrow().valid != valid {
                    cx.error("append: stale pointer");
                    return;
                }
                self.vals[0] = m.arg_f(0);
                let mut errs = vec![];
                let Some(sc) = cx.w.ds.new_scalar(&self.tmpl, &mut errs) else {
                    cx.error(&format!("{}: couldn't create scalar", self.tmpl));
                    return;
                };
                {
                    let mut g = gl.borrow_mut();
                    let at = match &cur {
                        Some(c) => g.items.iter().position(|x| Rc::ptr_eq(x, c)).map(|p| p + 1).unwrap_or(g.items.len()),
                        None => 0,
                    };
                    g.items.insert(at, sc.clone());
                }
                let tp = cx.w.ds.templates.get(&self.tmpl).unwrap().clone();
                for (v, f) in self.vars.iter().zip(&self.vals) {
                    match tp.find(v) {
                        Some(k) if tp.fields[k].kind == Kind::Float => sc.borrow_mut().w[k] = Word::F(*f),
                        Some(_) => cx.w.error(&format!("{}.{}: not a number", self.tmpl, v)),
                        None => cx.w.error(&format!("{}.{}: no such field", self.tmpl, v)),
                    }
                }
                let np = Gptr::Glist { gl: gl.clone(), sc: Some(sc), valid };
                self.gp = Some(np.clone());
                cx.w.ds.notify(&self.tmpl, Msg::new(sym("new"), vec![Atom::P(np.clone()), Atom::F(2.0)]));
                cx.w.ds.touch();
                cx.out(0, Msg::pointer(np));
            }
            "set" => {
                if n != 1 {
                    cx.error("append set: cannot set multiple fields.");
                } else {
                    self.tmpl = tmpl_arg(&m.arg_s(0).unwrap_or_else(|| sym("")));
                    self.vars[0] = m.arg_s(1).unwrap_or_else(|| sym(""));
                    self.vals[0] = 0.0;
                }
            }
            _ => cx.error(&format!("append: no method for '{}'", m.sel)),
        }
    }
}

// ---------------------------------------------------------------- scalar define

struct ScalarDefine {
    gl: ds::GlistRef,
    #[allow(dead_code)]
    keep: bool,
}

impl ScalarDefine {
    fn new(a: &[Atom], cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let a = match a.first() {
            None => a,
            Some(Atom::S(s)) if &**s == "d" || &**s == "define" => &a[1..],
            Some(Atom::S(s)) => return Err(format!("scalar {}: unknown function", s)),
            Some(_) => a,
        };
        let mut a = a;
        let mut keep = false;
        while let Some(Atom::S(s)) = a.first() {
            if !s.starts_with('-') {
                break;
            }
            if &**s == "-k" {
                keep = true;
            } else {
                cx.w.error("scalar define: unknown flag ...");
            }
            a = &a[1..];
        }
        let tname = match a.first() {
            Some(Atom::S(s)) => {
                let t = s.clone();
                a = &a[1..];
                t
            }
            _ => sym("float"),
        };
        if !a.is_empty() {
            cx.w.post("warning: scalar define ignoring extra argument: ");
        }
        // the scalar lives in a canvas of its own (not one of the engine's)
        let gl = cx.w.ds.glist(ds::PRIVATE_CANVAS + cx.id);
        let tsym = bindsym(&tname);
        if !cx.w.ds.templates.contains_key(&tsym) {
            cx.w.error(&format!("scalar define: couldn't find template {}", tname));
        } else {
            let mut errs = vec![];
            match cx.w.ds.new_scalar(&tsym, &mut errs) {
                Some(sc) => gl.borrow_mut().items = vec![sc],
                None => cx.w.error(&format!("{}: couldn't create scalar", tname)),
            }
        }
        ok(ScalarDefine { gl, keep })
    }
    fn ptr(&self) -> Option<Gptr> {
        let g = self.gl.borrow();
        g.items.first().map(|sc| Gptr::Glist { gl: self.gl.clone(), sc: Some(sc.clone()), valid: g.valid })
    }
}

impl Obj for ScalarDefine {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _inlet: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "bang" => match self.ptr() {
                Some(p) => cx.out(0, Msg::pointer(p)),
                None => cx.error("bug: scalar_define_bang"),
            },
            "send" => {
                let Some(s) = m.arg_s(0) else { return };
                if !cx.w.receivers.contains_key(&s) {
                    cx.error(&format!("scalar_define_send: {}: no such object", s));
                } else if let Some(p) = self.ptr() {
                    cx.send(s, Msg::pointer(p));
                }
            }
            "set" => {
                if self.gl.borrow().items.is_empty() {
                    return;
                }
                let c = self.gl.borrow().canvas;
                cx.w.ds.clear(c);
                let mut errs = vec![];
                cx.w.ds.read_scalar(c, &m.args, &mut 0, &mut errs);
                for e in errs {
                    cx.error(&e);
                }
            }
            "clear" => {
                let c = self.gl.borrow().canvas;
                cx.w.ds.clear(c);
            }
            "click" | "vis" | "menu-open" | "close" => {}
            _ => cx.error(&format!("scalar define: no method for '{}'", m.sel)),
        }
    }
    fn free(&mut self, w: &mut World) {
        let c = self.gl.borrow().canvas;
        w.ds.canvas_gone(c);
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

#[allow(dead_code)] // for saving [scalar define -k] (not wired into the editor's save yet)
impl ScalarDefine {
    /// What `-k` saves after the box: `#A set <scalar>` (None without -k).
    pub fn saved(&self, d: &ds::Ds) -> Option<Vec<Atom>> {
        if !self.keep {
            return None;
        }
        let g = self.gl.borrow();
        let sc = g.items.first()?.borrow();
        let mut a = vec![Atom::S(sym(shown(&sc.tmpl)))];
        d.write_words(&sc.tmpl, &sc.w, &mut a, false);
        Some(a)
    }
}

// ---------------------------------------------------------------- drawing instructions

/// [plot], [drawpolygon], [filledpolygon], [drawcurve], [filledcurve], [drawnumber],
/// [drawsymbol], [drawtext]: they describe how scalars of the canvas's [struct] look.
/// The engine only keeps them (the editor draws from them); a float turns one on or off.
pub struct Draw {
    pub args: Vec<Atom>,
    pub vis: bool,
}

impl Draw {
    fn new(a: &[Atom], cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let _ = cx;
        ok(Draw { args: a.to_vec(), vis: true })
    }
}

impl Obj for Draw {
    fn pointer_method(&self) -> bool {
        true
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn msg(&mut self, _inlet: usize, m: &Msg, cx: &mut Cx) {
        match m.as_float() {
            Some(f) => {
                self.vis = f != 0.0;
                cx.w.ds.touch();
            }
            None => cx.error(&format!("draw: no method for '{}'", m.sel)),
        }
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}
