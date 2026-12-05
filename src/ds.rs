//! Pd's data structures (g_template.c, g_scalar.c, g_array.c, g_traversal.c): templates
//! defined by [struct], scalars living in canvases, arrays of scalars inside them, and
//! "gpointers" that point at a scalar in a canvas or at an element of an array.
//!
//! Pointers are atoms (`Atom::P`).  Like Pd's they carry a validity stamp: deleting a
//! scalar or clearing a canvas bumps the canvas's stamp, resizing an array bumps the
//! array's, and a pointer whose stamp no longer matches is stale.

use crate::atom::*;
use crate::engine::CanvasId;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

thread_local! {
    /// Pd's glist_valid: one counter for every canvas and array.
    static VALID: Cell<u64> = const { Cell::new(0) };
}

pub fn next_valid() -> u64 {
    VALID.with(|v| {
        v.set(v.get() + 1);
        v.get()
    })
}

/// Pd's canvas_makebindsym: templates and canvases are bound as "pd-<name>".
pub fn bindsym(s: &str) -> Sym {
    sym(&format!("pd-{}", s))
}

/// Pd's template_getbindsym: "" and "-" mean "any template" (the empty symbol).
pub fn tmpl_arg(s: &str) -> Sym {
    if s.is_empty() || s == "-" {
        sym("")
    } else {
        bindsym(s)
    }
}

/// A template name without its "pd-" (for messages).
pub fn shown(s: &str) -> &str {
    s.strip_prefix("pd-").unwrap_or(s)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Float,
    Symbol,
    Text,
    Array,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Field {
    pub name: Sym,
    pub kind: Kind,
    /// element template (bound name) of an array field
    pub arr: Sym,
    pub deflen: usize,
}

#[derive(Clone, Debug)]
pub struct Template {
    #[allow(dead_code)]
    pub sym: Sym,
    pub fields: Vec<Field>,
    /// the [struct] objects upholding this template, first one in charge (Pd's t_list)
    pub structs: Vec<(crate::engine::ObjId, Vec<Atom>)>,
}

impl Template {
    pub fn find(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| &*f.name == name)
    }
}

pub enum Word {
    F(f32),
    S(Sym),
    A(ArrRef),
    /// a text field (Pd keeps a binbuf; ";" and "," are kept as symbols)
    T(Vec<Atom>),
}

pub struct Scalar {
    pub tmpl: Sym,
    pub w: Vec<Word>,
}

pub struct DsArray {
    pub tmpl: Sym,
    pub elems: Vec<Vec<Word>>,
    pub valid: u64,
}

pub struct Glist {
    pub canvas: CanvasId,
    pub items: Vec<ScalarRef>,
    pub valid: u64,
}

pub type ScalarRef = Rc<RefCell<Scalar>>;
pub type ArrRef = Rc<RefCell<DsArray>>;
pub type GlistRef = Rc<RefCell<Glist>>;

/// A gpointer: a scalar in a canvas (None = the head of its list) or an array element.
#[derive(Clone)]
pub enum Gptr {
    Glist { gl: GlistRef, sc: Option<ScalarRef>, valid: u64 },
    Array { arr: ArrRef, idx: usize, valid: u64 },
}

impl fmt::Debug for Gptr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "(pointer)")
    }
}

impl PartialEq for Gptr {
    fn eq(&self, o: &Gptr) -> bool {
        match (self, o) {
            (Gptr::Glist { gl: a, sc: x, .. }, Gptr::Glist { gl: b, sc: y, .. }) => {
                Rc::ptr_eq(a, b)
                    && match (x, y) {
                        (None, None) => true,
                        (Some(x), Some(y)) => Rc::ptr_eq(x, y),
                        _ => false,
                    }
            }
            (Gptr::Array { arr: a, idx: i, .. }, Gptr::Array { arr: b, idx: j, .. }) => Rc::ptr_eq(a, b) && i == j,
            _ => false,
        }
    }
}

impl Gptr {
    pub fn head(gl: &GlistRef) -> Gptr {
        Gptr::Glist { gl: gl.clone(), sc: None, valid: gl.borrow().valid }
    }
    pub fn to(gl: &GlistRef, sc: &ScalarRef) -> Gptr {
        Gptr::Glist { gl: gl.clone(), sc: Some(sc.clone()), valid: gl.borrow().valid }
    }
    /// Pd's gpointer_check: fresh, and (unless `headok`) not the head of a list.
    pub fn check(&self, headok: bool) -> bool {
        match self {
            Gptr::Glist { gl, sc, valid } => (headok || sc.is_some()) && gl.borrow().valid == *valid,
            Gptr::Array { arr, valid, .. } => arr.borrow().valid == *valid,
        }
    }
    pub fn template(&self) -> Option<Sym> {
        match self {
            Gptr::Glist { sc, .. } => sc.as_ref().map(|s| s.borrow().tmpl.clone()),
            Gptr::Array { arr, .. } => Some(arr.borrow().tmpl.clone()),
        }
    }
    /// Run `f` on the words this pointer points to (None for a list head).
    pub fn with_words<R>(&self, f: impl FnOnce(&mut Vec<Word>) -> R) -> Option<R> {
        match self {
            Gptr::Glist { sc: Some(sc), .. } => Some(f(&mut sc.borrow_mut().w)),
            Gptr::Glist { sc: None, .. } => None,
            Gptr::Array { arr, idx, .. } => {
                let mut a = arr.borrow_mut();
                let i = (*idx).min(a.elems.len().saturating_sub(1));
                a.elems.get_mut(i).map(f)
            }
        }
    }
}

/// Everything the data-structure objects share (lives in World).
pub struct Ds {
    pub templates: HashMap<Sym, Template>,
    pub glists: HashMap<CanvasId, GlistRef>,
    /// canvas bind names ("pd-foo") to canvases, newest last
    pub names: HashMap<Sym, Vec<CanvasId>>,
    /// [vpointer] shared pointers (Pd's pcommon), with reference counts
    pub shared: HashMap<Sym, (Rc<RefCell<Option<Gptr>>>, usize)>,
    /// bumped when data changes, so the editor knows to redraw
    pub gen: u64,
    /// the template a canvas's [struct] defines (drawing instructions there draw it)
    pub struct_canvas: HashMap<CanvasId, Sym>,
    /// notifications for templates' [struct] outlets (Pd 0.57's "new" / "delete"), sent by
    /// the engine as soon as the current object returns
    pub notes: Vec<(Sym, Msg)>,
}

/// Canvas ids from here up are private lists ([scalar define]'s), not engine canvases.
pub const PRIVATE_CANVAS: CanvasId = 1 << 40;

impl Default for Ds {
    fn default() -> Ds {
        let mut d = Ds { templates: HashMap::new(), glists: HashMap::new(), names: HashMap::new(), shared: HashMap::new(), gen: 0, struct_canvas: HashMap::new(), notes: vec![] };
        // Pd's built-in templates (used by garrays): "float" and "float-array"
        let f = |n: &str, k: Kind, arr: &str| Field { name: sym(n), kind: k, arr: sym(arr), deflen: 1 };
        d.templates.insert(sym("pd-float"), Template { sym: sym("pd-float"), fields: vec![f("y", Kind::Float, "")], structs: vec![] });
        d.templates.insert(
            sym("pd-float-array"),
            Template { sym: sym("pd-float-array"), fields: vec![f("z", Kind::Array, "pd-float")], structs: vec![] },
        );
        d
    }
}

/// Parse a struct's field list (Pd's template_new).  Errors are returned for posting.
pub fn parse_fields(args: &[Atom], errs: &mut Vec<String>) -> Vec<Field> {
    let mut out = vec![];
    let mut i = 0;
    while i < args.len() {
        let (Some(t), Some(n)) = (args.get(i).and_then(|a| a.s()), args.get(i + 1).and_then(|a| a.s())) else {
            i += 2;
            continue;
        };
        let kind = match &**t {
            "float" => Kind::Float,
            "symbol" => Kind::Symbol,
            "text" | "list" => Kind::Text,
            "array" => Kind::Array,
            _ => {
                errs.push(format!("{}: no such type", t));
                i += 2;
                continue;
            }
        };
        let mut f = Field { name: n.clone(), kind, arr: sym(""), deflen: 1 };
        if kind == Kind::Array {
            match args.get(i + 2).and_then(|a| a.s()) {
                Some(e) => f.arr = bindsym(e),
                None => {
                    errs.push("array lacks element template or name".into());
                    i += 2;
                    continue;
                }
            }
            if let Some(Atom::F(len)) = args.get(i + 3) {
                f.deflen = if *len < 1.0 { 1 } else { *len as usize };
                i += 2;
            } else {
                i += 1;
            }
        }
        out.push(f);
        i += 2;
    }
    out
}

fn slot_matches(a: &Field, b: &Field, nametoo: bool) -> bool {
    (!nametoo || a.name == b.name) && a.kind == b.kind && (a.kind != Kind::Array || (a.arr == b.arr && a.deflen == b.deflen))
}

/// Pd's template_match: `x1` holds all of `x2` (and maybe more non-array fields).
pub fn fields_match(x1: &[Field], x2: &[Field]) -> bool {
    if x1.len() < x2.len() {
        return false;
    }
    if x1[x2.len()..].iter().any(|f| f.kind == Kind::Array) {
        return false;
    }
    x1.iter().zip(x2).all(|(a, b)| slot_matches(a, b, true))
}

impl Ds {
    /// Queue a message out of the [struct] of `tmpl` (if it has one).
    pub fn notify(&mut self, tmpl: &Sym, m: Msg) {
        if self.templates.get(tmpl).is_some_and(|t| !t.structs.is_empty()) {
            self.notes.push((tmpl.clone(), m));
        }
    }

    /// "delete <pointer>" for a scalar about to go.
    pub fn notify_delete(&mut self, gl: &GlistRef, sc: &ScalarRef) {
        let t = sc.borrow().tmpl.clone();
        self.notify(&t, Msg::new(sym("delete"), vec![Atom::P(Gptr::to(gl, sc))]));
    }

    pub fn touch(&mut self) {
        self.gen = self.gen.wrapping_add(1);
    }

    pub fn glist(&mut self, c: CanvasId) -> GlistRef {
        self.glists.entry(c).or_insert_with(|| Rc::new(RefCell::new(Glist { canvas: c, items: vec![], valid: next_valid() }))).clone()
    }

    pub fn name_canvas(&mut self, c: CanvasId, old: Option<&str>, new: &str) {
        if let Some(o) = old {
            if let Some(v) = self.names.get_mut(&*bindsym(o)) {
                v.retain(|x| *x != c);
            }
        }
        self.names.entry(bindsym(new)).or_default().push(c);
    }

    pub fn find_canvas(&self, bound: &str) -> Option<CanvasId> {
        self.names.get(bound).and_then(|v| v.last().copied())
    }

    /// A canvas went away: its scalars go too and pointers into it go stale.
    pub fn canvas_gone(&mut self, c: CanvasId) {
        if let Some(g) = self.glists.remove(&c) {
            let mut g = g.borrow_mut();
            g.items.clear();
            g.valid = next_valid();
        }
        for v in self.names.values_mut() {
            v.retain(|x| *x != c);
        }
        self.touch();
    }

    /// Delete every scalar of a canvas (part of Pd's glist_clear).
    pub fn clear(&mut self, c: CanvasId) {
        if let Some(gl) = self.glists.get(&c).cloned() {
            let items = gl.borrow().items.clone();
            for sc in &items {
                self.notify_delete(&gl, sc);
            }
        }
        if let Some(g) = self.glists.get(&c) {
            let mut g = g.borrow_mut();
            if !g.items.is_empty() {
                g.items.clear();
                g.valid = next_valid();
            }
        }
        self.touch();
    }

    /// Pd's word_init.
    pub fn new_words(&self, tmpl: &Sym) -> Vec<Word> {
        let Some(t) = self.templates.get(tmpl) else { return vec![] };
        t.fields
            .iter()
            .map(|f| match f.kind {
                Kind::Float => Word::F(0.0),
                Kind::Symbol => Word::S(s_symbol()),
                Kind::Text => Word::T(vec![Atom::S(sym("..."))]),
                Kind::Array => Word::A(self.new_array(&f.arr, f.deflen)),
            })
            .collect()
    }

    pub fn new_array(&self, tmpl: &Sym, n: usize) -> ArrRef {
        let elems = (0..n).map(|_| self.new_words(tmpl)).collect();
        Rc::new(RefCell::new(DsArray { tmpl: tmpl.clone(), elems, valid: next_valid() }))
    }

    /// Pd's template_cancreate: every array element template exists.
    pub fn can_create(&self, tmpl: &Sym, errs: &mut Vec<String>) -> bool {
        let Some(t) = self.templates.get(tmpl) else {
            errs.push(format!("scalar: couldn't find template {}", tmpl));
            return false;
        };
        for f in &t.fields {
            if f.kind == Kind::Array && (!self.templates.contains_key(&f.arr) || !self.can_create(&f.arr, &mut vec![])) {
                errs.push(format!("{}: no such template", f.arr));
                return false;
            }
        }
        true
    }

    /// Pd's scalar_new (not yet added to any list).
    pub fn new_scalar(&self, tmpl: &Sym, errs: &mut Vec<String>) -> Option<ScalarRef> {
        if !self.can_create(tmpl, errs) {
            return None;
        }
        Some(Rc::new(RefCell::new(Scalar { tmpl: tmpl.clone(), w: self.new_words(tmpl) })))
    }

    /// Pd's template_usetemplate (a `#N struct` record in a file).
    pub fn use_template(&mut self, args: &[Atom], errs: &mut Vec<String>) {
        let Some(name) = args.first().and_then(|a| a.s()) else { return };
        let tsym = bindsym(name);
        let fields = parse_fields(&args[1..], errs);
        if let Some(t) = self.templates.get(&tsym) {
            if !fields_match(&t.fields, &fields) {
                if !t.structs.is_empty() {
                    errs.push(format!("{}: template mismatch", tsym));
                } else {
                    let old = t.fields.clone();
                    self.conform(&tsym, &old, &fields);
                    self.templates.get_mut(&tsym).unwrap().fields = fields;
                }
            }
        } else {
            self.templates.insert(tsym.clone(), Template { sym: tsym, fields, structs: vec![] });
        }
    }

    /// A [struct] object is created (Pd's gtemplate_donew).  Returns a post for "already exists".
    pub fn add_struct(&mut self, tsym: &Sym, id: crate::engine::ObjId, args: Vec<Atom>, errs: &mut Vec<String>) -> Option<String> {
        let fields = parse_fields(&args, errs);
        if let Some(t) = self.templates.get_mut(tsym) {
            if !t.structs.is_empty() {
                t.structs.push((id, args));
                return Some(format!("template {}: warning: already exists.", tsym));
            }
            if !fields_match(&t.fields, &fields) {
                let old = t.fields.clone();
                self.conform(tsym, &old, &fields);
                self.templates.get_mut(tsym).unwrap().fields = fields;
            }
            self.templates.get_mut(tsym).unwrap().structs.push((id, args));
        } else {
            self.templates.insert(tsym.clone(), Template { sym: tsym.clone(), fields, structs: vec![(id, args)] });
        }
        self.touch();
        None
    }

    /// A [struct] object is deleted (Pd's gtemplate_free).
    pub fn remove_struct(&mut self, tsym: &Sym, id: crate::engine::ObjId) {
        let Some(t) = self.templates.get_mut(tsym) else { return };
        let Some(pos) = t.structs.iter().position(|s| s.0 == id) else { return };
        t.structs.remove(pos);
        if pos == 0 {
            if let Some((_, args)) = t.structs.first().cloned() {
                let fields = parse_fields(&args, &mut vec![]);
                let old = t.fields.clone();
                self.conform(tsym, &old, &fields);
                self.templates.get_mut(tsym).unwrap().fields = fields;
            }
        }
        self.touch();
    }

    /// Pd's template_conform: every scalar and array element of template `tsym` changes
    /// from fields `from` to fields `to`, keeping the values of matching fields.
    pub fn conform(&mut self, tsym: &Sym, from: &[Field], to: &[Field]) {
        let nto = to.len();
        let mut action = vec![None; nto];
        let mut used = vec![false; from.len()];
        for (i, a) in to.iter().enumerate() {
            for (j, b) in from.iter().enumerate() {
                if slot_matches(a, b, true) {
                    action[i] = Some(j);
                    used[j] = true;
                }
            }
        }
        for (i, a) in to.iter().enumerate() {
            if action[i].is_none() {
                if let Some(j) = (0..from.len()).find(|&j| !used[j] && slot_matches(a, &from[j], false)) {
                    action[i] = Some(j);
                    used[j] = true;
                }
            }
        }
        if nto == from.len() && action.iter().enumerate().all(|(i, a)| *a == Some(i)) {
            return;
        }
        // new words for the new fields (array templates of new fields must exist)
        let fresh = |me: &Ds, old: &mut Vec<Word>| -> Vec<Word> {
            let mut taken: Vec<Option<Word>> = std::mem::take(old).into_iter().map(Some).collect();
            to.iter()
                .enumerate()
                .map(|(i, f)| match action[i].and_then(|j| taken.get_mut(j).and_then(|w| w.take())) {
                    Some(w) => w,
                    None => match f.kind {
                        Kind::Float => Word::F(0.0),
                        Kind::Symbol => Word::S(s_symbol()),
                        Kind::Text => Word::T(vec![Atom::S(sym("..."))]),
                        Kind::Array => Word::A(me.new_array(&f.arr, f.deflen)),
                    },
                })
                .collect()
        };
        fn walk_words(w: &mut [Word], f: &mut dyn FnMut(&ArrRef)) {
            for x in w.iter() {
                if let Word::A(a) = x {
                    f(a);
                }
            }
        }
        fn walk_array(me: &Ds, a: &ArrRef, tsym: &Sym, fresh: &dyn Fn(&Ds, &mut Vec<Word>) -> Vec<Word>) {
            let mut arr = a.borrow_mut();
            if &arr.tmpl == tsym {
                for e in arr.elems.iter_mut() {
                    *e = fresh(me, e);
                }
            }
            for e in arr.elems.iter_mut() {
                walk_words(e, &mut |sub| walk_array(me, sub, tsym, fresh));
            }
        }
        for g in self.glists.values() {
            for sc in g.borrow().items.iter() {
                let mut s = sc.borrow_mut();
                if &s.tmpl == tsym {
                    s.w = fresh(self, &mut s.w);
                }
                walk_words(&mut s.w, &mut |a| walk_array(self, a, tsym, &fresh));
            }
        }
    }

    /// Fill words from a flat atom list with ";" separators (Pd's glist_readatoms).
    /// `pos` is the index of the next line in `vec`.
    pub fn read_atoms(&self, vec: &[Atom], pos: &mut usize, tmpl: &Sym, line: &[Atom], errs: &mut Vec<String>) -> Vec<Word> {
        let Some(t) = self.templates.get(tmpl) else {
            errs.push(format!("{}: no such template", tmpl));
            *pos = vec.len();
            return vec![];
        };
        let mut w = self.new_words(tmpl);
        // word_restore: floats and symbols in order from the line
        let mut it = line.iter();
        for (f, wd) in t.fields.iter().zip(w.iter_mut()) {
            match f.kind {
                Kind::Float => *wd = Word::F(it.next().map(|a| a.getf()).unwrap_or(0.0)),
                Kind::Symbol => {
                    *wd = Word::S(match it.next() {
                        Some(Atom::S(s)) => s.clone(),
                        Some(Atom::F(x)) => sym(&fmt_g(*x)),
                        Some(Atom::P(_)) => sym(""),
                        None => sym(""),
                    })
                }
                _ => {}
            }
        }
        if it.next().is_some() {
            errs.push("warning: word_restore: extra arguments".into());
        }
        for (i, f) in t.fields.iter().enumerate() {
            match f.kind {
                Kind::Array => {
                    if !self.templates.contains_key(&f.arr) {
                        errs.push(format!("{}: no such template", f.arr));
                        continue;
                    }
                    let mut elems = vec![];
                    loop {
                        let (start, n) = scan_line(vec, pos);
                        if n == 0 {
                            break;
                        }
                        let line: Vec<Atom> = vec[start..start + n].to_vec();
                        elems.push(self.read_atoms(vec, pos, &f.arr, &line, errs));
                    }
                    if let Word::A(a) = &w[i] {
                        let mut a = a.borrow_mut();
                        a.elems = elems;
                        if a.elems.is_empty() {
                            // Pd's array keeps its default length when nothing was saved
                            a.elems = (0..f.deflen).map(|_| self.new_words(&f.arr)).collect();
                        }
                    }
                }
                Kind::Text => {
                    let first = *pos;
                    let mut last = first;
                    while last < vec.len() && !is_semi(&vec[last]) {
                        last += 1;
                    }
                    if last > first {
                        w[i] = Word::T(vec[first..last].to_vec());
                    }
                    *pos = (last + 1).min(vec.len());
                }
                _ => {}
            }
        }
        w
    }

    /// Pd's canvas_readscalar: read one scalar from `vec` at `pos` into canvas `c`.
    pub fn read_scalar(&mut self, c: CanvasId, vec: &[Atom], pos: &mut usize, errs: &mut Vec<String>) -> Option<ScalarRef> {
        let name = match vec.get(*pos) {
            Some(Atom::S(s)) => s.clone(),
            _ => {
                *pos = vec.len();
                return None;
            }
        };
        let tsym = bindsym(&name);
        *pos += 1;
        if !self.templates.contains_key(&tsym) {
            errs.push(format!("canvas_read: {}: no such template", tsym));
            *pos = vec.len();
            return None;
        }
        let Some(sc) = self.new_scalar(&tsym, errs) else {
            *pos = vec.len();
            return None;
        };
        let (start, n) = scan_line(vec, pos);
        let line: Vec<Atom> = vec[start..start + n].to_vec();
        let w = self.read_atoms(vec, pos, &tsym, &line, errs);
        sc.borrow_mut().w = w;
        let g = self.glist(c);
        g.borrow_mut().items.push(sc.clone());
        self.touch();
        Some(sc)
    }

    /// Pd's canvas_writescalar: a scalar's words as atoms (";" between lines).
    pub fn write_words(&self, tmpl: &Sym, w: &[Word], out: &mut Vec<Atom>, elem: bool) {
        let Some(t) = self.templates.get(tmpl) else { return };
        let n0 = out.len();
        for (f, wd) in t.fields.iter().zip(w) {
            match (f.kind, wd) {
                (Kind::Float, Word::F(x)) => out.push(Atom::F(*x)),
                (Kind::Symbol, Word::S(s)) => out.push(Atom::S(s.clone())),
                _ => {}
            }
        }
        // array elements have to have at least something
        if elem && out.len() == n0 {
            out.push(Atom::S(s_bang()));
        }
        out.push(Atom::S(sym(";")));
        for (f, wd) in t.fields.iter().zip(w) {
            match (f.kind, wd) {
                (Kind::Array, Word::A(a)) => {
                    let a = a.borrow();
                    for e in &a.elems {
                        self.write_words(&f.arr, e, out, true);
                    }
                    out.push(Atom::S(sym(";")));
                }
                (Kind::Text, Word::T(t)) => {
                    out.extend(t.iter().cloned());
                    out.push(Atom::S(sym(";")));
                }
                _ => {}
            }
        }
    }

    /// A scalar as the body of its `#X scalar` record (after "#X scalar").
    pub fn scalar_text(&self, s: &Scalar) -> String {
        let mut a = vec![Atom::S(sym(shown(&s.tmpl)))];
        self.write_words(&s.tmpl, &s.w, &mut a, false);
        let body: Vec<String> = a
            .iter()
            .map(|x| match x {
                Atom::S(s) if &**s == ";" => "\\;".to_string(),
                Atom::S(s) if &**s == "," => "\\,".to_string(),
                Atom::S(s) => crate::gui::doc::escape_sym(s),
                _ => x.to_string(),
            })
            .collect();
        body.join(" ")
    }

    /// Take a scalar out of whatever canvas holds it (pointers into that canvas go stale).
    pub fn remove_scalar(&mut self, sc: &ScalarRef) {
        for g in self.glists.values() {
            let mut g = g.borrow_mut();
            if let Some(p) = g.items.iter().position(|x| Rc::ptr_eq(x, sc)) {
                g.items.remove(p);
                g.valid = next_valid();
                break;
            }
        }
        self.touch();
    }
}

pub fn is_semi(a: &Atom) -> bool {
    matches!(a, Atom::S(s) if &**s == ";")
}

/// Pd's canvas_scanbinbuf: the line starting at `pos` (start, length), `pos` moved past
/// its semicolon.
pub fn scan_line(vec: &[Atom], pos: &mut usize) -> (usize, usize) {
    let start = *pos;
    if start >= vec.len() {
        return (start, 0);
    }
    let mut i = start;
    while i < vec.len() && !is_semi(&vec[i]) {
        i += 1;
    }
    *pos = if i >= vec.len() { i } else { i + 1 };
    (start, i - start)
}


/// Every template a scalar uses, in Pd's order (canvas_addtemplatesforscalar).
fn templates_for(ds: &Ds, tmpl: &Sym, w: &[Word], out: &mut Vec<Sym>) {
    if !out.contains(tmpl) {
        out.push(tmpl.clone());
    }
    let Some(t) = ds.templates.get(tmpl) else { return };
    for (f, wd) in t.fields.iter().zip(w) {
        if let (Kind::Array, Word::A(a)) = (f.kind, wd) {
            if !out.contains(&f.arr) {
                out.push(f.arr.clone());
            }
            for e in a.borrow().elems.iter() {
                templates_for(ds, &f.arr, e, out);
            }
        }
    }
}

/// Pd's glist_writetobinbuf: "data;", the templates, an empty line, then the scalars.
pub fn write_data(ds: &Ds, c: CanvasId) -> Vec<Atom> {
    let semi = || Atom::S(sym(";"));
    let items: Vec<ScalarRef> = ds.glists.get(&c).map(|g| g.borrow().items.clone()).unwrap_or_default();
    let mut tv = vec![];
    for sc in &items {
        let s = sc.borrow();
        templates_for(ds, &s.tmpl, &s.w, &mut tv);
    }
    let mut b = vec![Atom::S(sym("data")), semi()];
    for t in &tv {
        let Some(tp) = ds.templates.get(t) else { continue };
        b.extend([Atom::S(sym("template")), Atom::S(sym(shown(t))), semi()]);
        for f in &tp.fields {
            let ty = match f.kind {
                Kind::Float => "float",
                Kind::Symbol => "symbol",
                Kind::Array => "array",
                Kind::Text => "list",
            };
            b.extend([Atom::S(sym(ty)), Atom::S(f.name.clone())]);
            if f.kind == Kind::Array {
                b.push(Atom::S(sym(shown(&f.arr))));
            }
            b.push(semi());
        }
        b.push(semi());
    }
    b.push(semi());
    for sc in &items {
        let s = sc.borrow();
        b.push(Atom::S(sym(shown(&s.tmpl))));
        ds.write_words(&s.tmpl, &s.w, &mut b, false);
    }
    b
}

/// Pd's glist_readfrombinbuf: check the templates in a data file, then read its scalars.
pub fn read_data(ds: &mut Ds, c: CanvasId, vec: &[Atom], fname: &str, errs: &mut Vec<String>) {
    let mut pos = 0;
    let (m, n) = scan_line(vec, &mut pos);
    if n != 1 && !matches!(vec.get(m), Some(Atom::S(s)) if &**s == "data") {
        errs.push(format!("{}: file apparently of wrong type", fname));
        return;
    }
    loop {
        let (m, n) = scan_line(vec, &mut pos);
        if n < 2 {
            break;
        }
        let (Some(Atom::S(kw)), Some(Atom::S(name))) = (vec.get(m), vec.get(m + 1)) else {
            errs.push("bad template header".into());
            continue;
        };
        if &**kw != "template" {
            errs.push("bad template header".into());
            continue;
        }
        let tsym = bindsym(name);
        let mut targs = vec![];
        loop {
            let (m, n) = scan_line(vec, &mut pos);
            if n != 2 && n != 3 {
                break;
            }
            targs.extend_from_slice(&vec[m..m + n]);
        }
        let Some(exist) = ds.templates.get(&tsym) else {
            errs.push(format!("{}: template not found in current patch", tsym));
            return;
        };
        let nf = parse_fields(&targs, errs);
        if !fields_match(&exist.fields, &nf) {
            errs.push(format!("{}: template doesn't match current one", tsym));
            return;
        }
    }
    while pos < vec.len() {
        ds.read_scalar(c, vec, &mut pos, errs);
    }
}

/// A canvas's `read`, `mergefile` and `write` methods (data files).
pub fn canvas_file(w: &mut crate::engine::World, dir: &std::path::Path, c: CanvasId, m: &Msg) {
    let Some(f) = m.arg_s(0) else {
        w.error(&format!("canvas {}: needs a file name", m.sel));
        return;
    };
    let fmt = m.arg_s(1);
    let cr = match fmt.as_deref() {
        Some("cr") => true,
        None | Some("") => false,
        Some(o) => {
            w.error(&format!("qlist_read: unknown flag: {}", o));
            false
        }
    };
    let path = crate::objects::text::resolve(dir, &f);
    if m.is("write") {
        let b = write_data(&w.ds, c);
        if let Err(e) = crate::objects::text::write_file(&path, &b, cr) {
            w.error(&format!("{}: write failed ({})", f, e));
        }
        return;
    }
    match crate::objects::text::read_file(&path, cr) {
        Err(_) => w.error("read failed"),
        Ok(v) => {
            if m.is("read") {
                w.ds.clear(c);
            }
            let mut errs = vec![];
            read_data(&mut w.ds, c, &v, &f, &mut errs);
            for e in errs {
                w.error(&e);
            }
        }
    }
}
