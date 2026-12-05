//! [list ...] family.

use super::*;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("list", |a, cx| {
        let (sub, rest): (&str, &[Atom]) = match a.first() {
            Some(Atom::S(s)) => (s, &a[1..]),
            _ => ("append", a),
        };
        match sub {
            "append" | "prepend" => ok(ListAp { prepend: sub == "prepend", right: rest.to_vec() }),
            "split" => ok(ListSplit { n: argf(rest, 0, 0.0) }),
            "trim" => ok(ListTrim),
            "length" => ok(ListLength),
            "fromsymbol" => ok(ListFromSym),
            "tosymbol" => ok(ListToSym),
            "store" => ok(ListStore { v: rest.to_vec() }),
            _ => {
                let _ = cx;
                Err(format!("list {}: unknown function", sub))
            }
        }
    });
}

struct ListAp {
    prepend: bool,
    right: Vec<Atom>,
}
impl Obj for ListAp {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let l = m.to_list();
        if inlet == 1 {
            self.right = l;
            return;
        }
        let v = if self.prepend {
            let mut v = self.right.clone();
            v.extend(l);
            v
        } else {
            let mut v = l;
            v.extend(self.right.iter().cloned());
            v
        };
        cx.outlist(0, v);
    }
}

struct ListSplit {
    n: f32,
}
impl Obj for ListSplit {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        3
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.n = m.arg_f(0);
            return;
        }
        let l = m.to_list();
        let n = self.n.max(0.0) as usize;
        if l.len() >= n {
            cx.outlist(1, l[n..].to_vec());
            cx.outlist(0, l[..n].to_vec());
        } else {
            cx.outlist(2, l);
        }
    }
}

struct ListTrim;
impl Obj for ListTrim {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let l = m.to_list();
        match l.first() {
            Some(Atom::S(s)) => cx.out(0, Msg::new(s.clone(), l[1..].to_vec())),
            Some(Atom::F(_)) | Some(Atom::P(_)) => cx.outlist(0, l),
            None => cx.outb(0),
        }
    }
}

struct ListLength;
impl Obj for ListLength {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        cx.outf(0, m.to_list().len() as f32);
    }
}

struct ListFromSym;
impl Obj for ListFromSym {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if let Some(s) = m.arg_s(0) {
            cx.outlist(0, s.chars().map(|c| Atom::F(c as u32 as f32)).collect());
        }
    }
}

struct ListToSym;
impl Obj for ListToSym {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let s: String = m.to_list().iter().filter_map(|a| a.f()).filter_map(|f| char::from_u32(f as u32)).collect();
        cx.outsym(0, sym(&s));
    }
}

struct ListStore {
    v: Vec<Atom>,
}
impl Obj for ListStore {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.v = m.to_list();
            return;
        }
        match &*m.sel {
            "append" => self.v.extend(m.args.iter().cloned()),
            "prepend" => {
                let mut v = m.args.clone();
                v.extend(self.v.drain(..));
                self.v = v;
            }
            "get" => {
                let start = m.arg_f(0).max(0.0) as usize;
                let n = m.arg_f(1);
                let end = if n < 0.0 { self.v.len() } else { start + n.max(0.0) as usize };
                if start <= self.v.len() && end <= self.v.len() && start <= end {
                    cx.outlist(0, self.v[start..end].to_vec());
                } else {
                    cx.outb(1);
                }
            }
            "set" => {
                let start = m.arg_f(0).max(0.0) as usize;
                for (i, a) in m.args[1.min(m.args.len())..].iter().enumerate() {
                    if start + i < self.v.len() {
                        self.v[start + i] = a.clone();
                    }
                }
            }
            "insert" => {
                let at = (m.arg_f(0).max(0.0) as usize).min(self.v.len());
                let ins: Vec<Atom> = m.args[1.min(m.args.len())..].to_vec();
                self.v.splice(at..at, ins);
            }
            "delete" => {
                let start = m.arg_f(0).max(0.0) as usize;
                let n = if m.args.len() > 1 { m.arg_f(1) } else { 1.0 };
                let end = if n < 0.0 { self.v.len() } else { (start + n as usize).min(self.v.len()) };
                if start < self.v.len() {
                    self.v.drain(start..end);
                }
            }
            "send" => {
                if let Some(s) = m.arg_s(0) {
                    cx.send(s, Msg::list(self.v.clone()));
                }
            }
            _ => {
                let mut v = m.to_list();
                v.extend(self.v.iter().cloned());
                cx.outlist(0, v);
            }
        }
    }
}
