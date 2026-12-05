//! Drawing data-structure scalars in the editor, ported from Pd's g_template.c (curve_vis,
//! plot_vis, drawtext_vis) and g_scalar.c (scalar_vis).
//!
//! Colours: Pd's 3-digit colour numbers become grey (greyscale editor).  Pd draws on white,
//! rpd on black, so the grey is the colour's luma turned upside down: Pd's default black
//! outline shows white, and filled shapes keep their light/dark contrast.

use super::draw::*;
use super::*;
use crate::ds::{self, Kind, Word};
use crate::objects::ds::Draw;

/// A Pd field descriptor: a constant or a field of the template, maybe with a
/// `name(v1:v2)(s1:s2)(q)` range mapping.
#[derive(Clone)]
enum Fd {
    F(f32),
    S(Sym),
    Var { name: Sym, v1: f32, v2: f32, s1: f32, s2: f32 },
}

impl Fd {
    fn float_arg(a: Option<&Atom>, def: f32) -> Fd {
        match a {
            None => Fd::F(def),
            Some(Atom::S(s)) => Fd::var(s),
            Some(a) => Fd::F(a.getf()),
        }
    }
    /// Pd's fielddesc_setfloat_var.
    fn var(s: &str) -> Fd {
        let (Some(p1), Some(p2)) = (s.find('('), s.find(')')) else { return Fd::Var { name: sym(s), v1: 0.0, v2: 0.0, s1: 0.0, s2: 0.0 } };
        if p1 > p2 {
            return Fd::Var { name: sym(s), v1: 0.0, v2: 0.0, s1: 0.0, s2: 0.0 };
        }
        let name = sym(&s[..p1]);
        let nums: Vec<f32> = s[p1..]
            .split(['(', ')', ':'])
            .filter(|x| !x.is_empty())
            .map_while(|x| x.trim().parse::<f32>().ok())
            .collect();
        match nums.len() {
            2 => Fd::Var { name, v1: nums[0], v2: nums[1], s1: nums[0], s2: nums[1] },
            n if n >= 4 => Fd::Var { name, v1: nums[0], v2: nums[1], s1: nums[2], s2: nums[3] },
            _ => Fd::Var { name, v1: 0.0, v2: 0.0, s1: 0.0, s2: 0.0 },
        }
    }
    fn get(&self, t: &ds::Template, w: &[Word]) -> f32 {
        match self {
            Fd::F(f) => *f,
            Fd::S(_) => 0.0,
            Fd::Var { name, .. } => getf(t, w, name),
        }
    }
    /// Pd's fielddesc_cvttocoord.
    fn cvt(&self, val: f32) -> f32 {
        match self {
            Fd::Var { v1, v2, s1, s2, .. } if v1 != v2 => {
                let c = s1 + (val - v1) * (s2 - s1) / (v2 - v1);
                c.clamp(s1.min(*s2), s1.max(*s2))
            }
            _ => val,
        }
    }
    /// Pd's fielddesc_getcoord.
    fn coord(&self, t: &ds::Template, w: &[Word]) -> f32 {
        match self {
            Fd::Var { .. } => self.cvt(self.get(t, w)),
            _ => self.get(t, w),
        }
    }
    fn name(&self) -> Option<&Sym> {
        match self {
            Fd::Var { name, .. } => Some(name),
            Fd::S(s) => Some(s),
            _ => None,
        }
    }
}

fn getf(t: &ds::Template, w: &[Word], name: &str) -> f32 {
    match t.find(name).map(|i| (&t.fields[i], &w[i])) {
        Some((f, Word::F(x))) if f.kind == Kind::Float => *x,
        _ => 0.0,
    }
}

/// Pd's numbertocolor, as grey for the dark editor.
fn pd_grey(n: f32) -> Color {
    let n = (n as i32).max(0);
    let range = |d: i32| ((if d == 9 { 8 } else { d }) << 5).min(255) as f32;
    let (r, g, b) = (range(n / 100), range(n % 10), range((n / 10) % 10));
    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
    let v = (255.0 - luma).round().clamp(0.0, 255.0) as u8;
    rgb(v, v, v)
}

enum Instr {
    /// drawpolygon / drawcurve / filledpolygon / filledcurve
    Curve { closed: bool, bez: bool, fill: Fd, outline: Fd, width: Fd, vis: Fd, pts: Vec<(Fd, Fd)> },
    Plot { data: Option<Sym>, outline: Fd, width: Fd, xloc: Fd, yloc: Fd, xinc: Fd, style: Fd, vis: Fd, scalarvis: Fd, xf: Fd, yf: Fd, wf: Fd },
    Text { field: Sym, x: Fd, y: Fd, color: Fd, vis: Fd, label: Sym },
}

fn parse_instr(class: &str, args: &[Atom], on: bool) -> Option<Instr> {
    let mut a = args;
    let flag = |a: &[Atom]| a.first().and_then(|x| x.s()).filter(|s| s.starts_with('-')).cloned();
    let mut vis = Fd::F(if on { 1.0 } else { 0.0 });
    match class {
        "drawpolygon" | "drawcurve" | "filledpolygon" | "filledcurve" => {
            let closed = class.starts_with('f');
            let bez = class.ends_with("curve");
            while let Some(f) = flag(a) {
                match &*f {
                    "-n" => vis = Fd::F(0.0),
                    "-v" if a.len() > 1 => {
                        vis = Fd::float_arg(a.get(1), 1.0);
                        a = &a[1..];
                    }
                    _ => {}
                }
                a = &a[1..];
            }
            let mut it = a.iter();
            let fill = if closed { Fd::float_arg(it.next(), 0.0) } else { Fd::F(0.0) };
            let outline = Fd::float_arg(it.next(), 0.0);
            let width = Fd::float_arg(it.next(), 1.0);
            let rest: Vec<&Atom> = it.collect();
            let pts = rest.chunks(2).map(|c| (Fd::float_arg(c.first().copied(), 0.0), Fd::float_arg(c.get(1).copied(), 0.0))).collect();
            Some(Instr::Curve { closed, bez, fill, outline, width, vis, pts })
        }
        "plot" => {
            let mut bez = false;
            let (mut scalarvis, mut xf, mut yf, mut wf) = (Fd::F(1.0), Fd::var("x"), Fd::var("y"), Fd::var("w"));
            loop {
                let first = a.first().and_then(|x| x.s()).map(|s| s.to_string()).unwrap_or_default();
                match first.as_str() {
                    "curve" | "-c" => {
                        bez = true;
                        a = &a[1..];
                    }
                    "-v" | "-vs" | "-x" | "-y" | "-w" | "-e" if a.len() > 1 => {
                        let fd = Fd::float_arg(a.get(1), 1.0);
                        match first.as_str() {
                            "-v" => vis = fd,
                            "-vs" => scalarvis = fd,
                            "-x" => xf = fd,
                            "-y" => yf = fd,
                            "-w" => wf = fd,
                            _ => {}
                        }
                        a = &a[2..];
                    }
                    "-n" => {
                        vis = Fd::F(0.0);
                        a = &a[1..];
                    }
                    f if f.starts_with('-') => a = &a[1..],
                    _ => break,
                }
            }
            let mut it = a.iter();
            let data = match it.next() {
                Some(Atom::S(s)) => Some(s.clone()),
                _ => None,
            };
            let outline = Fd::float_arg(it.next(), 0.0);
            let width = Fd::float_arg(it.next(), 1.0);
            let xloc = Fd::float_arg(it.next(), 1.0);
            let yloc = Fd::float_arg(it.next(), 1.0);
            let xinc = Fd::float_arg(it.next(), 1.0);
            let style = Fd::float_arg(it.next(), if bez { 2.0 } else { 0.0 });
            Some(Instr::Plot { data, outline, width, xloc, yloc, xinc, style, vis, scalarvis, xf, yf, wf })
        }
        "drawnumber" | "drawsymbol" | "drawtext" => {
            loop {
                match flag(a).as_deref() {
                    Some("-v") if a.len() > 1 => {
                        vis = Fd::float_arg(a.get(1), 1.0);
                        a = &a[2..];
                    }
                    Some("-n") => {
                        vis = Fd::F(0.0);
                        a = &a[1..];
                    }
                    Some(_) => a = &a[1..],
                    None => break,
                }
            }
            let field = match a.first() {
                Some(Atom::S(s)) => s.clone(),
                _ => sym(""),
            };
            let mut it = a.iter().skip(1);
            let x = Fd::float_arg(it.next(), 0.0);
            let y = Fd::float_arg(it.next(), 0.0);
            let color = Fd::float_arg(it.next(), 0.0);
            let label = match it.next() {
                Some(Atom::S(s)) => s.clone(),
                _ => sym(""),
            };
            if !on {
                vis = Fd::F(0.0);
            }
            let _ = Fd::S(sym(""));
            Some(Instr::Text { field, x, y, color, vis, label })
        }
        _ => None,
    }
}

/// Patch coordinates of a canvas's data: Pd's glist_xtopixels / ytopixels for the canvas
/// shown in its own window.
#[derive(Clone, Copy)]
pub struct Units {
    x1: f32,
    y1: f32,
    sx: f32,
    sy: f32,
}

impl Units {
    pub fn of(c: &CanvasD) -> Units {
        let mut u = Units { x1: 0.0, y1: 0.0, sx: 1.0, sy: 1.0 };
        for r in &c.post {
            let a = doc::rec_atoms(r);
            if a.len() >= 8 && a[1] == TAtom::S(sym("coords")) {
                let f = |i: usize| match a.get(i) {
                    Some(TAtom::F(x)) => *x,
                    _ => 0.0,
                };
                let (x1, y1, x2, y2) = (f(2), f(3), f(4), f(5));
                let gop = f(8) as i32 & 1 != 0;
                // a graph opened in its own window spans its graph rectangle's size
                let (pw, ph) = if gop { (f(6), f(7)) } else { (1.0, 1.0) };
                if x2 != x1 {
                    u.x1 = x1;
                    u.sx = pw / (x2 - x1);
                }
                if y2 != y1 {
                    u.y1 = y1;
                    u.sy = ph / (y2 - y1);
                }
            }
        }
        u
    }
    fn px(&self, x: f32) -> f32 {
        (x - self.x1) * self.sx
    }
    fn py(&self, y: f32) -> f32 {
        (y - self.y1) * self.sy
    }
}

/// Tk's "-smooth 1": a quadratic B-spline through the midpoints of the edges.
fn smooth(p: &[(f32, f32)], closed: bool) -> Vec<(f32, f32)> {
    if p.len() < 3 {
        return p.to_vec();
    }
    let n = p.len();
    let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let mut out = vec![];
    let segs: Vec<(usize, usize, usize)> = if closed {
        (0..n).map(|i| ((i + n - 1) % n, i, (i + 1) % n)).collect()
    } else {
        (1..n - 1).map(|i| (i - 1, i, i + 1)).collect()
    };
    if !closed {
        out.push(p[0]);
    }
    for (a, b, c) in segs {
        let s = if !closed && a == 0 { p[0] } else { mid(p[a], p[b]) };
        let e = if !closed && c == n - 1 { p[n - 1] } else { mid(p[b], p[c]) };
        for k in 0..=8 {
            let t = k as f32 / 8.0;
            let u = 1.0 - t;
            out.push((u * u * s.0 + 2.0 * u * t * p[b].0 + t * t * e.0, u * u * s.1 + 2.0 * u * t * p[b].1 + t * t * e.1));
        }
    }
    out
}

impl Gui {
    /// Draw the scalars of canvas `c` (before its boxes, like Pd).
    pub(super) fn draw_scalars(&mut self, e: &Engine, c: &CanvasD, tx: &dyn Fn(i32) -> i32, ty: &dyn Fn(i32) -> i32) {
        let Some(gl) = e.w.ds.glists.get(&c.ec) else { return };
        let items = gl.borrow().items.clone();
        if items.is_empty() {
            return;
        }
        let u = Units::of(c);
        let (ox, oy, z) = (tx(0) as f32, ty(0) as f32, self.z as f32);
        let to = move |x: f32, y: f32| (ox + u.px(x) * z, oy + u.py(y) * z);
        let mut cache: HashMap<Sym, Vec<Instr>> = HashMap::new();
        for sc in items {
            let s = sc.borrow();
            let Some(t) = e.w.ds.templates.get(&s.tmpl) else { continue };
            let (bx, by) = (getf(t, &s.w, "x"), getf(t, &s.w, "y"));
            if !cache.contains_key(&s.tmpl) {
                cache.insert(s.tmpl.clone(), Self::instrs(e, &s.tmpl));
            }
            if t.structs.is_empty() {
                // no struct to say how: a small square (Pd's scalar_vis)
                let (x, y) = to(bx, by);
                self.fb.rect(x as i32 - 1, y as i32 - 1, 3, 3, FG, 1);
                continue;
            }
            let ins = cache.remove(&s.tmpl).unwrap_or_default();
            self.draw_words(e, t, &s.w, &ins, bx, by, &to, &mut cache, 0);
            cache.insert(s.tmpl.clone(), ins);
        }
    }

    /// The drawing instructions of a template: the drawing objects in its [struct]'s canvas.
    fn instrs(e: &Engine, tmpl: &Sym) -> Vec<Instr> {
        let Some(t) = e.w.ds.templates.get(tmpl) else { return vec![] };
        let Some(&(sid, _)) = t.structs.first() else { return vec![] };
        let c = e.obj_canvas(sid);
        let mut v = vec![];
        for &id in &e.canvases[c].objs {
            let name = e.name(id);
            if !crate::objects::ds::DRAW_CLASSES.contains(&name) {
                continue;
            }
            let Some(d) = e.obj_ref(id).and_then(|o| o.as_any()).and_then(|a| a.downcast_ref::<Draw>()) else { continue };
            if let Some(i) = parse_instr(name, &d.args, d.vis) {
                v.push(i);
            }
        }
        v
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_words(
        &mut self,
        e: &Engine,
        t: &ds::Template,
        w: &[Word],
        ins: &[Instr],
        bx: f32,
        by: f32,
        to: &dyn Fn(f32, f32) -> (f32, f32),
        cache: &mut HashMap<Sym, Vec<Instr>>,
        depth: usize,
    ) {
        let z = self.z as f32;
        for ins in ins {
            match ins {
                Instr::Curve { closed, bez, fill, outline, width, vis, pts } => {
                    if vis.get(t, w) == 0.0 || pts.len() < 2 {
                        continue;
                    }
                    let p: Vec<(f32, f32)> = pts.iter().take(100).map(|(fx, fy)| to(bx + fx.coord(t, w), by + fy.coord(t, w))).collect();
                    let p = if *bez { smooth(&p, *closed) } else { p };
                    let oc = pd_grey(outline.get(t, w));
                    let wd = width.get(t, w).max(1.0) * z;
                    if *closed {
                        self.fill_poly(&p, pd_grey(fill.get(t, w)));
                        for k in 0..p.len() {
                            let (a, b) = (p[k], p[(k + 1) % p.len()]);
                            self.fb.line(a.0, a.1, b.0, b.1, oc, z);
                        }
                    } else {
                        for s in p.windows(2) {
                            self.fb.line(s[0].0, s[0].1, s[1].0, s[1].1, oc, wd);
                        }
                    }
                }
                Instr::Text { field, x, y, color, vis, label } => {
                    if vis.get(t, w) == 0.0 {
                        continue;
                    }
                    let (px, py) = to(bx + x.coord(t, w), by + y.coord(t, w));
                    let col = pd_grey(color.get(t, w));
                    let text = match t.find(field).map(|i| (t.fields[i].kind, &w[i])) {
                        Some((Kind::Float, Word::F(f))) => fmt_g(*f),
                        Some((Kind::Symbol, Word::S(s))) => s.to_string(),
                        Some((Kind::Text, Word::T(a))) => crate::objects::text::buf_lines(a).join("\n"),
                        _ => String::new(),
                    };
                    let shown = format!("{}{}", label, text);
                    for (k, line) in shown.lines().enumerate() {
                        self.font.text(&mut self.fb, px as i32, py as i32 + k as i32 * LH * self.z, line, col, self.z);
                    }
                }
                Instr::Plot { data, outline, width, xloc, yloc, xinc, style, vis, scalarvis, xf, yf, wf } => {
                    if vis.get(t, w) == 0.0 {
                        continue;
                    }
                    let Some(k) = data.as_ref().and_then(|d| t.find(d)) else { continue };
                    if t.fields[k].kind != Kind::Array {
                        continue;
                    }
                    let Word::A(arr) = &w[k] else { continue };
                    let et_sym = t.fields[k].arr.clone();
                    let Some(et) = e.w.ds.templates.get(&et_sym) else { continue };
                    let fnd = |fd: &Fd, def: &str| -> Option<usize> {
                        let n = fd.name().map(|s| s.to_string()).unwrap_or_else(|| def.to_string());
                        et.find(&n).filter(|&i| et.fields[i].kind == Kind::Float)
                    };
                    let (xo, yo, wo) = (fnd(xf, "x"), fnd(yf, "y"), fnd(wf, "w"));
                    let (lw, xl, yl, xi, st) = (width.get(t, w), xloc.get(t, w), yloc.get(t, w), xinc.get(t, w), style.get(t, w) as i32);
                    let col = pd_grey(outline.get(t, w));
                    let a = arr.borrow();
                    let val = |el: &[Word], o: Option<usize>| match o.map(|i| &el[i]) {
                        Some(Word::F(f)) => f.clamp(-1e20, 1e20),
                        _ => 0.0,
                    };
                    let n = a.elems.len();
                    let xs: Vec<f32> = {
                        let mut sum = xl;
                        a.elems
                            .iter()
                            .map(|el| match xo {
                                Some(_) => xl + val(el, xo),
                                None => {
                                    let v = sum;
                                    sum += xi;
                                    v
                                }
                            })
                            .collect()
                    };
                    if st == 1 {
                        // points: a short bar per pixel column
                        let (mut lo, mut hi) = (1e20f32, -1e20f32);
                        for i in 0..n {
                            let yv = yl + val(&a.elems[i], yo);
                            lo = lo.min(yv);
                            hi = hi.max(yv);
                            let x0 = to(bx + xf.cvt(xs[i]), 0.0).0;
                            let x1 = if i + 1 < n && xo.is_none() { to(bx + xf.cvt(xs[i + 1]), 0.0).0 } else { x0 + 2.0 * z };
                            if i == n - 1 || x1 as i32 != x0 as i32 {
                                let ya = to(0.0, by + yf.cvt(lo)).1;
                                let yb = to(0.0, by + yf.cvt(hi)).1 + lw * z;
                                let (y0, y1) = (ya.min(yb), ya.max(yb));
                                self.fb.fill(x0 as i32, y0 as i32, ((x1 - x0) as i32).max(1), ((y1 - y0) as i32).max(1), col);
                                lo = 1e20;
                                hi = -1e20;
                            }
                        }
                    } else if let Some(wo) = wo {
                        // a w field: the trace is a filled band
                        let mut poly = vec![];
                        for i in 0..n {
                            let (yv, wv) = (val(&a.elems[i], yo), val(&a.elems[i], Some(wo)));
                            poly.push(to(bx + xf.cvt(xs[i]), by + yl + yf.cvt(yv) - wf.cvt(wv)));
                        }
                        for i in (0..n).rev() {
                            let (yv, wv) = (val(&a.elems[i], yo), val(&a.elems[i], Some(wo)));
                            poly.push(to(bx + xf.cvt(xs[i]), by + yl + yf.cvt(yv) + wf.cvt(wv)));
                        }
                        let poly = if st == 2 { smooth(&poly, true) } else { poly };
                        self.fill_poly(&poly, col);
                    } else if lw > 0.0 {
                        let mut pts: Vec<(f32, f32)> = vec![];
                        let mut last = i32::MIN;
                        for i in 0..n {
                            let p = to(bx + xf.cvt(xs[i]), by + yl + yf.cvt(val(&a.elems[i], yo)));
                            if xo.is_some() || p.0 as i32 != last {
                                pts.push(p);
                            }
                            last = p.0 as i32;
                        }
                        if pts.len() == 1 {
                            pts.push((pts[0].0 + 10.0 * z, pts[0].1));
                        }
                        let pts = if st == 2 { smooth(&pts, false) } else { pts };
                        for s in pts.windows(2) {
                            self.fb.line(s[0].0, s[0].1, s[1].0, s[1].1, col, lw * z);
                        }
                    }
                    // the elements themselves, drawn by their own template
                    if scalarvis.get(t, w) != 0.0 && depth < 8 {
                        if !cache.contains_key(&et_sym) {
                            cache.insert(et_sym.clone(), Self::instrs(e, &et_sym));
                        }
                        let eins = std::mem::take(cache.get_mut(&et_sym).unwrap());
                        if !eins.is_empty() {
                            for i in 0..n {
                                let ux = bx + xs[i];
                                let uy = by + yl + yf.cvt(val(&a.elems[i], yo));
                                self.draw_words(e, et, &a.elems[i], &eins, ux, uy, to, cache, depth + 1);
                            }
                        }
                        cache.insert(et_sym, eins);
                    }
                }
            }
        }
    }

    /// Fill a polygon (even-odd scanlines).
    fn fill_poly(&mut self, p: &[(f32, f32)], c: Color) {
        if p.len() < 3 {
            return;
        }
        let y0 = p.iter().map(|q| q.1).fold(f32::MAX, f32::min).floor() as i32;
        let y1 = p.iter().map(|q| q.1).fold(f32::MIN, f32::max).ceil() as i32;
        let mut xs = vec![];
        for y in y0..=y1 {
            let fy = y as f32 + 0.5;
            xs.clear();
            for k in 0..p.len() {
                let (a, b) = (p[k], p[(k + 1) % p.len()]);
                if (a.1 <= fy && b.1 > fy) || (b.1 <= fy && a.1 > fy) {
                    xs.push(a.0 + (fy - a.1) * (b.0 - a.0) / (b.1 - a.1));
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            for pair in xs.chunks(2) {
                if let [a, b] = pair {
                    let (xa, xb) = (a.round() as i32, b.round() as i32);
                    if xb > xa {
                        self.fb.fill(xa, y, xb - xa, 1, c);
                    }
                }
            }
        }
    }
}
