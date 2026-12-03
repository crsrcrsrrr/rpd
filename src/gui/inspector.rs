//! The inspector: a properties panel docked on the left (Pd's "Properties" dialogs).
//! It shows the selected box; values are edited in place and applied to the running patch.

use super::*;

pub const PANEL_W: i32 = 300;
const ROW_H: i32 = LH + 8;
const HEAD_H: i32 = 30;
const LABEL_W: i32 = 112;

#[derive(Clone, Copy, PartialEq)]
pub enum FK {
    Text,
    Num,
    Check,
    Color,
    Info,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ArrF {
    Name,
    Size,
    Save,
    Style,
}

/// What a field changes.
#[derive(Clone, Copy, PartialEq)]
pub enum Tg {
    None,
    X,
    Y,
    Text,
    Width,
    /// atom box parameter (after x y in the record)
    Param(usize),
    /// argument of an object box (IEM GUIs), counting after the class name
    Arg(usize),
    SubName,
    /// array `k` inside a graph
    Arr(usize, ArrF),
    /// graph `#X coords` value
    Coord(usize),
}

pub struct Field {
    pub label: String,
    pub value: String,
    pub kind: FK,
    pub tg: Tg,
}

fn fld(label: &str, value: impl Into<String>, kind: FK, tg: Tg) -> Field {
    Field { label: label.to_string(), value: value.into(), kind, tg }
}

/// Box text split into tokens, keeping backslash escapes (`my\ label` is one token).
pub fn tokens(text: &str) -> Vec<String> {
    let mut v = vec![];
    let mut cur = String::new();
    let mut it = text.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                cur.push(c);
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            }
            c if c.is_ascii_whitespace() => {
                if !cur.is_empty() {
                    v.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        v.push(cur);
    }
    v
}

pub fn unescape(t: &str) -> String {
    let mut o = String::new();
    let mut it = t.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(n) = it.next() {
                o.push(n);
            }
        } else {
            o.push(c);
        }
    }
    o
}

fn escape(v: &str) -> String {
    let mut o = String::new();
    for c in v.chars() {
        if matches!(c, ' ' | ',' | ';' | '\\') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// Shown value of an IEM name argument ("empty" means none).
fn name_value(t: &str) -> String {
    if t == "empty" {
        String::new()
    } else {
        unescape(t)
    }
}

/// The arguments of each IEM GUI, by position after the class name.
pub fn iem_table(class: &str) -> &'static [(&'static str, usize, FK)] {
    use FK::*;
    match class {
        "bng" => &[
            ("size", 0, Num),
            ("hold ms", 1, Num),
            ("interrupt ms", 2, Num),
            ("init", 3, Check),
            ("send", 4, Text),
            ("receive", 5, Text),
            ("label", 6, Text),
            ("label x", 7, Num),
            ("label y", 8, Num),
            ("font size", 10, Num),
            ("background", 11, Color),
            ("foreground", 12, Color),
            ("label color", 13, Color),
        ],
        "tgl" => &[
            ("size", 0, Num),
            ("init", 1, Check),
            ("send", 2, Text),
            ("receive", 3, Text),
            ("label", 4, Text),
            ("label x", 5, Num),
            ("label y", 6, Num),
            ("font size", 8, Num),
            ("background", 9, Color),
            ("foreground", 10, Color),
            ("label color", 11, Color),
            ("init value", 12, Num),
            ("nonzero", 13, Num),
        ],
        "nbx" => &[
            ("digits", 0, Num),
            ("height", 1, Num),
            ("min", 2, Num),
            ("max", 3, Num),
            ("log", 4, Check),
            ("init", 5, Check),
            ("send", 6, Text),
            ("receive", 7, Text),
            ("label", 8, Text),
            ("label x", 9, Num),
            ("label y", 10, Num),
            ("font size", 12, Num),
            ("background", 13, Color),
            ("foreground", 14, Color),
            ("label color", 15, Color),
            ("init value", 16, Num),
            ("log height", 17, Num),
        ],
        "hsl" | "vsl" => &[
            ("width", 0, Num),
            ("height", 1, Num),
            ("min", 2, Num),
            ("max", 3, Num),
            ("log", 4, Check),
            ("init", 5, Check),
            ("send", 6, Text),
            ("receive", 7, Text),
            ("label", 8, Text),
            ("label x", 9, Num),
            ("label y", 10, Num),
            ("font size", 12, Num),
            ("background", 13, Color),
            ("foreground", 14, Color),
            ("label color", 15, Color),
            ("steady on click", 17, Check),
        ],
        "hradio" | "vradio" | "hdl" | "vdl" => &[
            ("size", 0, Num),
            ("init", 2, Check),
            ("number", 3, Num),
            ("send", 4, Text),
            ("receive", 5, Text),
            ("label", 6, Text),
            ("label x", 7, Num),
            ("label y", 8, Num),
            ("font size", 10, Num),
            ("background", 11, Color),
            ("foreground", 12, Color),
            ("label color", 13, Color),
        ],
        "vu" => &[
            ("width", 0, Num),
            ("height", 1, Num),
            ("receive", 2, Text),
            ("label", 3, Text),
            ("label x", 4, Num),
            ("label y", 5, Num),
            ("font size", 7, Num),
            ("background", 8, Color),
            ("label color", 9, Color),
            ("scale", 10, Check),
        ],
        "cnv" | "my_canvas" => &[
            ("select size", 0, Num),
            ("width", 1, Num),
            ("height", 2, Num),
            ("send", 3, Text),
            ("receive", 4, Text),
            ("label", 5, Text),
            ("label x", 6, Num),
            ("label y", 7, Num),
            ("font size", 9, Num),
            ("background", 10, Color),
            ("label color", 11, Color),
        ],
        _ => &[],
    }
}

fn pval(b: &BoxD, k: usize) -> String {
    match b.params.get(k) {
        Some(TAtom::S(s)) if &**s == "-" || &**s == "empty" => String::new(),
        Some(t) => unescape(&t.to_text()),
        None => String::new(),
    }
}

fn flags_of(ab: &BoxD) -> i32 {
    match ab.params.get(3) {
        Some(TAtom::F(f)) => *f as i32,
        _ => 0,
    }
}

impl Gui {
    /// Title and fields for the current selection.
    pub(super) fn insp_fields(&self, e: &Engine) -> (String, Vec<Field>) {
        use FK::*;
        let c = self.cv();
        if self.sel.len() > 1 {
            return (format!("{} boxes", self.sel.len()), vec![fld("selected", self.sel.len().to_string(), Info, Tg::None)]);
        }
        let Some(&i) = self.sel.first().filter(|&&i| i < c.boxes.len()) else {
            let d = &self.docs[self.cur];
            let d0 = c.env.first().map(|a| a.to_string()).unwrap_or_default();
            return (
                "patch".into(),
                vec![
                    fld("file", self.doc_name(self.cur), Info, Tg::None),
                    fld("folder", d.path.parent().map(|p| p.display().to_string()).unwrap_or_default(), Info, Tg::None),
                    fld("$0", d0, Info, Tg::None),
                    fld("boxes", c.boxes.len().to_string(), Info, Tg::None),
                    fld("cords", c.conns.len().to_string(), Info, Tg::None),
                    fld("DSP", if e.w.dsp_on { "on" } else { "off" }, Info, Tg::None),
                ],
            );
        };
        let b = &c.boxes[i];
        let mut v = vec![];
        let kind_name = match b.kind {
            Kind::Obj => "object",
            Kind::Msg => "message",
            Kind::Text => "comment",
            Kind::Float => "number box",
            Kind::Symbol => "symbol box",
            Kind::List => "list box",
            Kind::Sub => "subpatch",
            _ => "box",
        };
        let mut title = kind_name.to_string();
        v.push(fld("x", b.x.to_string(), Num, Tg::X));
        v.push(fld("y", b.y.to_string(), Num, Tg::Y));
        match b.kind {
            Kind::Obj | Kind::Msg | Kind::Text => {
                let class = b.class();
                let table = if b.kind == Kind::Obj { iem_table(&class) } else { &[] };
                if b.kind == Kind::Obj {
                    title = if class.is_empty() { "object".into() } else { format!("[{}]", class) };
                    let status = if !b.inst.ok {
                        "couldn't create"
                    } else if b.inst.abstraction {
                        "abstraction"
                    } else {
                        "ok"
                    };
                    v.push(fld("status", status, Info, Tg::None));
                }
                if table.is_empty() {
                    v.push(fld("text", b.text.replace('\n', " "), Text, Tg::Text));
                    v.push(fld("width (chars)", b.width.map(|w| w.to_string()).unwrap_or_default(), Num, Tg::Width));
                } else {
                    let toks = tokens(&b.text);
                    for &(label, k, fk) in table {
                        let raw = toks.get(k + 1).cloned().unwrap_or_default();
                        let val = match fk {
                            Text => name_value(&raw),
                            Check => if raw.parse::<f32>().map(|x| x != 0.0).unwrap_or(false) { "1".into() } else { "0".into() },
                            _ => raw,
                        };
                        v.push(fld(label, val, fk, Tg::Arg(k)));
                    }
                    v.push(fld("text", b.text.clone(), Text, Tg::Text));
                }
                if b.kind == Kind::Obj && b.inst.ok {
                    v.push(fld("inlets", b.inst.ins.len().to_string(), Info, Tg::None));
                    v.push(fld("outlets", b.inst.outs.len().to_string(), Info, Tg::None));
                }
            }
            Kind::Float | Kind::Symbol | Kind::List => {
                v.push(fld("width (chars)", pval(b, 0), Num, Tg::Param(0)));
                if b.kind == Kind::Float {
                    v.push(fld("min", pval(b, 1), Num, Tg::Param(1)));
                    v.push(fld("max", pval(b, 2), Num, Tg::Param(2)));
                }
                v.push(fld("label", pval(b, 4), Text, Tg::Param(4)));
                v.push(fld("label pos", pval(b, 3), Num, Tg::Param(3)));
                v.push(fld("  (0 left 1 right", "2 top 3 bottom)", Info, Tg::None));
                v.push(fld("receive", pval(b, 5), Text, Tg::Param(5)));
                v.push(fld("send", pval(b, 6), Text, Tg::Param(6)));
            }
            Kind::Sub if b.text.starts_with("pd") => {
                let name = b.text.split_once(' ').map(|x| x.1).unwrap_or("").to_string();
                v.push(fld("name", name, Text, Tg::SubName));
                if let Some(s) = &b.sub {
                    v.push(fld("boxes inside", s.boxes.len().to_string(), Info, Tg::None));
                }
                v.push(fld("inlets", b.inst.ins.len().to_string(), Info, Tg::None));
                v.push(fld("outlets", b.inst.outs.len().to_string(), Info, Tg::None));
            }
            Kind::Sub => {
                title = "array graph".into();
                if let Some(s) = &b.sub {
                    for (ak, ab) in s.boxes.iter().enumerate().filter(|x| x.1.kind == Kind::Array) {
                        let fl = flags_of(ab);
                        v.push(fld("array name", pval(ab, 0), Text, Tg::Arr(ak, ArrF::Name)));
                        v.push(fld("size", pval(ab, 1), Num, Tg::Arr(ak, ArrF::Size)));
                        v.push(fld("save contents", if fl & 1 != 0 { "1" } else { "0" }, Check, Tg::Arr(ak, ArrF::Save)));
                        v.push(fld("style", ((fl >> 1) & 3).to_string(), Num, Tg::Arr(ak, ArrF::Style)));
                        v.push(fld("  (0 points", "1 polygon 2 bezier)", Info, Tg::None));
                    }
                    let k = s.coords().unwrap_or([0.0, 1.0, 100.0, -1.0, 200.0, 140.0]);
                    for (label, idx) in [("x from", 0), ("x to", 2), ("y top", 1), ("y bottom", 3), ("pixel width", 4), ("pixel height", 5)] {
                        v.push(fld(label, fmt_g(k[idx]), Num, Tg::Coord(idx)));
                    }
                }
            }
            _ => {}
        }
        (title, v)
    }

    /// Apply one field's new value to the selected box.
    pub(super) fn insp_apply(&mut self, e: &mut Engine, tg: Tg, kind: FK, v: &str) {
        let v = v.trim();
        let Some(&i) = self.sel.first() else { return };
        if self.sel.len() != 1 || i >= self.cv().boxes.len() {
            return;
        }
        let num = v.parse::<f32>().ok();
        let c = cvm(&mut self.docs, self.cur);
        match tg {
            Tg::None => return,
            Tg::X | Tg::Y => {
                let Some(n) = num else { return };
                if tg == Tg::X {
                    c.boxes[i].x = n as i32;
                } else {
                    c.boxes[i].y = n as i32;
                }
                self.docs[self.cur].dirty = true;
                return;
            }
            Tg::Text => c.retext(e, i, v),
            Tg::Width => {
                c.boxes[i].width = num.map(|w| w as i32).filter(|w| *w > 0);
                self.docs[self.cur].dirty = true;
                return;
            }
            Tg::Param(k) => {
                let b = &mut c.boxes[i];
                while b.params.len() <= k.max(6) {
                    let n = b.params.len();
                    b.params.push(if n < 4 { TAtom::F(0.0) } else { TAtom::S(sym("-")) });
                }
                b.params[k] = if kind == FK::Num {
                    TAtom::F(num.unwrap_or(0.0))
                } else if v.is_empty() {
                    TAtom::S(sym("-"))
                } else {
                    parse_text(&escape(v)).into_iter().next().unwrap_or(TAtom::S(sym("-")))
                };
                c.rebuild(e, i);
            }
            Tg::Arg(k) => {
                let mut t = tokens(&c.boxes[i].text);
                if t.len() <= k + 1 {
                    return;
                }
                t[k + 1] = match kind {
                    FK::Check => (if num.unwrap_or(0.0) != 0.0 { "1" } else { "0" }).to_string(),
                    FK::Text => {
                        if v.is_empty() {
                            "empty".into()
                        } else {
                            escape(v)
                        }
                    }
                    FK::Color => {
                        let h = v.trim_start_matches('#');
                        if h.len() != 6 || u32::from_str_radix(h, 16).is_err() {
                            e.w.error(&format!("color: '{}' is not #rrggbb", v));
                            return;
                        }
                        format!("#{}", h.to_lowercase())
                    }
                    _ => match num {
                        Some(n) => fmt_g(n),
                        None => return,
                    },
                };
                let text = t.join(" ");
                c.retext(e, i, &text);
            }
            Tg::SubName => {
                let text = if v.is_empty() { "pd".to_string() } else { format!("pd {}", v) };
                c.retext(e, i, &text);
            }
            Tg::Arr(ak, f) => {
                let Some(sub) = c.boxes[i].sub.as_mut() else { return };
                if ak >= sub.boxes.len() {
                    return;
                }
                let ab = &mut sub.boxes[ak];
                while ab.params.len() < 4 {
                    let n = ab.params.len();
                    ab.params.push(match n {
                        0 => TAtom::S(sym("array")),
                        1 => TAtom::F(100.0),
                        2 => TAtom::S(sym("float")),
                        _ => TAtom::F(0.0),
                    });
                }
                let fl = flags_of(ab);
                match f {
                    ArrF::Name => {
                        if v.is_empty() {
                            return;
                        }
                        ab.params[0] = parse_text(&escape(v)).into_iter().next().unwrap_or(TAtom::S(sym("array")));
                    }
                    ArrF::Size => {
                        let old = match ab.params[1] {
                            TAtom::F(f) => f,
                            _ => 0.0,
                        };
                        let new = num.unwrap_or(100.0).max(1.0).floor();
                        ab.params[1] = TAtom::F(new);
                        // like Pd's dialog: a graph spanning the old size now spans the new one
                        if let Some(pos) = sub.post.iter().position(|r| rec_atoms(r).get(1) == Some(&TAtom::S(sym("coords")))) {
                            let mut a = rec_atoms(&sub.post[pos]);
                            if a.len() > 4 && a[2] == TAtom::F(0.0) && a[4] == TAtom::F(old) {
                                a[4] = TAtom::F(new);
                                sub.post[pos] = file_atoms(&a);
                            }
                        }
                    }
                    ArrF::Save => ab.params[3] = TAtom::F((fl & !1 | if num.unwrap_or(0.0) != 0.0 { 1 } else { 0 }) as f32),
                    ArrF::Style => ab.params[3] = TAtom::F((fl & 1 | ((num.unwrap_or(0.0) as i32).clamp(0, 2) << 1)) as f32),
                }
                c.rebuild(e, i);
            }
            Tg::Coord(k) => {
                let Some(n) = num else { return };
                let Some(sub) = c.boxes[i].sub.as_mut() else { return };
                let pos = sub.post.iter().position(|r| rec_atoms(r).get(1) == Some(&TAtom::S(sym("coords"))));
                let pos = match pos {
                    Some(p) => p,
                    None => {
                        sub.post.push("#X coords 0 1 100 -1 200 140 1 0 0".into());
                        sub.post.len() - 1
                    }
                };
                let mut a = rec_atoms(&sub.post[pos]);
                if a.len() <= k + 2 {
                    return;
                }
                a[k + 2] = TAtom::F(if k >= 4 { n.max(1.0) } else { n });
                sub.post[pos] = file_atoms(&a);
                self.docs[self.cur].dirty = true;
                return;
            }
        }
        self.touched(e);
    }

    pub(super) fn in_panel(&self, m: (i32, i32)) -> bool {
        self.insp && m.0 < PANEL_W && m.1 >= TOP && m.1 < self.fb.h - self.con_h()
    }

    pub(super) fn insp_click(&mut self, e: &mut Engine, m: (i32, i32)) {
        if m.1 < TOP + HEAD_H && m.0 >= PANEL_W - 30 {
            self.insp_commit(e);
            self.insp = false;
            return;
        }
        let row = (m.1 - TOP - HEAD_H).div_euclid(ROW_H);
        if m.1 < TOP + HEAD_H || row < 0 {
            self.insp_commit(e);
            return;
        }
        let fields = self.insp_fields(e).1;
        let Some(fd) = fields.get(row as usize) else {
            self.insp_commit(e);
            return;
        };
        if self.insp_edit.as_ref().map(|x| x.0) == Some(row as usize) {
            return;
        }
        let (tg, kind, value) = (fd.tg, fd.kind, fd.value.clone());
        self.insp_commit(e);
        match kind {
            FK::Info => {}
            FK::Check => self.insp_apply(e, tg, kind, if value == "1" { "0" } else { "1" }),
            _ => self.insp_edit = Some((row as usize, value)),
        }
    }

    pub(super) fn insp_commit(&mut self, e: &mut Engine) {
        let Some((k, val)) = self.insp_edit.take() else { return };
        let fields = self.insp_fields(e).1;
        if let Some(fd) = fields.get(k) {
            if fd.value != val {
                let (tg, kind) = (fd.tg, fd.kind);
                self.insp_apply(e, tg, kind, &val);
            }
        }
    }

    /// Keys while a field is being edited.  true if handled.
    pub(super) fn insp_key(&mut self, e: &mut Engine, k: Keycode) -> bool {
        let Some((row, text)) = &mut self.insp_edit else { return false };
        match k {
            Keycode::Return | Keycode::KpEnter => self.insp_commit(e),
            Keycode::Escape => self.insp_edit = None,
            Keycode::Backspace => {
                text.pop();
            }
            Keycode::Tab => {
                let row = *row;
                self.insp_commit(e);
                let fields = self.insp_fields(e).1;
                if let Some(n) = (row + 1..fields.len()).find(|&n| matches!(fields[n].kind, FK::Text | FK::Num | FK::Color)) {
                    self.insp_edit = Some((n, fields[n].value.clone()));
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn draw_inspector(&mut self, e: &Engine) {
        let (w, h) = (self.fb.w, self.fb.h);
        let x0 = 0;
        let _ = w;
        let bottom = h - self.con_h();
        self.fb.fill(x0, TOP, PANEL_W, bottom - TOP, rgb(16, 16, 16));
        self.fb.fill(x0 + PANEL_W - 1, TOP, 1, bottom - TOP, BAR_LINE);
        let (title, fields) = self.insp_fields(e);
        self.font.text(&mut self.fb, x0 + 10, TOP + 7, &format!("Inspector  {}", title), SEL, 1);
        // close button
        self.font.text(&mut self.fb, PANEL_W - 22, TOP + 7, "x", DIM, 1);
        self.fb.fill(x0, TOP + HEAD_H - 3, PANEL_W - 1, 1, BAR_LINE);
        let vx = x0 + LABEL_W;
        let vw = PANEL_W - LABEL_W - 10;
        let cols = ((vw - 10) / CW).max(1) as usize;
        for (k, fd) in fields.iter().enumerate() {
            let y = TOP + HEAD_H + k as i32 * ROW_H;
            if y + ROW_H > bottom {
                break;
            }
            if fd.kind == FK::Info && fd.label.starts_with("  (") {
                // a hint line: label and value read as one sentence
                let t = format!("{} {}", fd.label.trim_start(), fd.value);
                self.font.text(&mut self.fb, x0 + 24, y + 4, &t, DIM, 1);
                continue;
            }
            let label: String = fd.label.chars().take(((LABEL_W - 14) / CW) as usize).collect();
            self.font.text(&mut self.fb, x0 + 10, y + 4, &label, DIM, 1);
            let editing = self.insp_edit.as_ref().filter(|x| x.0 == k).map(|x| x.1.clone());
            match fd.kind {
                FK::Info => {
                    let s: String = fd.value.chars().take(cols + 1).collect();
                    self.font.text(&mut self.fb, vx, y + 4, &s, FG, 1);
                }
                FK::Check => {
                    self.fb.rect(vx, y + 4, 15, 15, FG, 1);
                    if fd.value == "1" {
                        self.fb.fill(vx + 4, y + 8, 7, 7, FG);
                    }
                }
                _ => {
                    let col = if editing.is_some() { SEL } else { BAR_LINE };
                    self.fb.fill(vx - 4, y + 2, vw, ROW_H - 4, rgb(8, 8, 8));
                    self.fb.rect(vx - 4, y + 2, vw, ROW_H - 4, col, 1);
                    let mut s = match &editing {
                        Some(t) => format!("{}_", t),
                        None => fd.value.clone(),
                    };
                    let mut room = cols;
                    if fd.kind == FK::Color {
                        room = room.saturating_sub(3);
                        if let Some(c) = parse_color(&fd.value) {
                            self.fb.fill(vx + vw - 22, y + 6, 14, ROW_H - 12, c);
                            self.fb.rect(vx + vw - 22, y + 6, 14, ROW_H - 12, BAR_LINE, 1);
                        }
                    }
                    let n = s.chars().count();
                    if n > room {
                        s = if editing.is_some() { s.chars().skip(n - room).collect() } else { s.chars().take(room.saturating_sub(1)).chain(std::iter::once('…')).collect() };
                    }
                    self.font.text(&mut self.fb, vx, y + 4, &s, if editing.is_some() { SEL } else { FG }, 1);
                }
            }
        }
    }
}
