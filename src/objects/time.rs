//! Time objects: metro, delay, pipe, timer, line.

use super::*;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("metro", |a, _| ok(Metro { period: tempo_ms(a, 0, 1.0), on: false, unit: unit_of(a, 1) }));
    r.insert("delay", |a, _| ok(Delay { ms: argf(a, 0, 0.0), unit: unit_of(a, 1) }));
    r.insert("del", |a, _| ok(Delay { ms: argf(a, 0, 0.0), unit: unit_of(a, 1) }));
    r.insert("pipe", Pipe::new);
    r.insert("timer", |a, _| ok(Timer { start: 0.0, unit: unit_of(a, 0) }));
    r.insert("line", |a, _| {
        ok(Line { set: argf(a, 0, 0.0), target: argf(a, 0, 0.0), ramp: 0.0, got_ramp: false, grain: { let g = argf(a, 1, 20.0); if g <= 0.0 { 20.0 } else { g } }, t0: 0.0, t1: 0.0, inv: 0.0 })
    });
}

fn tempo_ms(a: &[Atom], i: usize, def: f32) -> f32 {
    let f = argf(a, i, def);
    if f <= 0.0 {
        def
    } else {
        f
    }
}

/// Unit multiplier from `tempo` style args ("1 msec", "120 permin" ...).  Returns ms per unit.
fn unit_of(a: &[Atom], i: usize) -> f64 {
    if a.len() > i + 1 {
        parse_unit(argf(a, i, 1.0), args_sym(a, i + 1).as_deref().unwrap_or("msec"))
    } else {
        1.0
    }
}

pub(super) fn parse_unit(amount: f32, unit: &str) -> f64 {
    let amount = if amount <= 0.0 { 1.0 } else { amount as f64 };
    let base = match unit {
        u if u.starts_with("ms") || u == "msec" || u == "millisecond" => 1.0,
        u if u.starts_with("s") => 1000.0,
        u if u.starts_with("min") => 60000.0,
        u if u.starts_with("perm") => return 60000.0 / amount,
        u if u.starts_with("pers") => return 1000.0 / amount,
        u if u.starts_with("samp") => return amount * 1000.0 / 48000.0,
        _ => 1.0,
    };
    base * amount
}

struct Metro {
    period: f32,
    on: bool,
    unit: f64,
}
impl Metro {
    fn ms(&self) -> f64 {
        (self.period as f64 * self.unit).max(0.01)
    }
}
impl Obj for Metro {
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
            let f = m.arg_f(0);
            self.period = if f <= 0.0 { 1.0 } else { f };
            return;
        }
        let start = match &*m.sel {
            "bang" => true,
            "stop" => false,
            "float" => m.arg_f(0) != 0.0,
            "tempo" => {
                self.unit = parse_unit(m.arg_f(0), m.arg_s(1).as_deref().unwrap_or("msec"));
                return;
            }
            "list" => {
                let f = m.arg_f(1);
                self.period = if f <= 0.0 { 1.0 } else { f };
                m.arg_f(0) != 0.0
            }
            _ => return,
        };
        if start {
            self.on = true;
            cx.unclock(0);
            self.clock(0, cx);
        } else {
            self.on = false;
            cx.unclock(0);
        }
    }
    fn clock(&mut self, _: u32, cx: &mut Cx) {
        if self.on {
            cx.clock(0, self.ms());
            cx.outb(0);
        }
    }
}

struct Delay {
    ms: f32,
    unit: f64,
}
impl Obj for Delay {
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
            self.ms = m.arg_f(0).max(0.0);
            return;
        }
        match &*m.sel {
            "bang" => cx.clock(0, self.ms as f64 * self.unit),
            "float" | "delay" => {
                self.ms = m.arg_f(0).max(0.0);
                cx.clock(0, self.ms as f64 * self.unit);
            }
            "stop" => cx.unclock(0),
            "tempo" => self.unit = parse_unit(m.arg_f(0), m.arg_s(1).as_deref().unwrap_or("msec")),
            s => cx.error(&format!("delay: no method for '{}'", s)),
        }
    }
    fn clock(&mut self, _: u32, cx: &mut Cx) {
        cx.outb(0);
    }
}

struct Pipe {
    proto: Vec<Atom>,
    delay: f32,
    queue: Vec<(u32, Vec<Atom>)>,
    next: u32,
}
impl Pipe {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let (proto, delay) = if a.is_empty() {
            (vec![Atom::F(0.0)], 0.0)
        } else if a.len() == 1 {
            (vec![Atom::F(0.0)], argf(a, 0, 0.0))
        } else {
            let proto = a[..a.len() - 1]
                .iter()
                .map(|x| match x {
                    Atom::S(s) if &**s == "s" || &**s == "symbol" => Atom::S(sym("symbol")),
                    Atom::S(_) => Atom::F(0.0),
                    f => f.clone(),
                })
                .collect();
            (proto, argf(a, a.len() - 1, 0.0))
        };
        ok(Pipe { proto, delay, queue: vec![], next: 0 })
    }
}
impl Obj for Pipe {
    fn ninlets(&self) -> usize {
        self.proto.len() + 1
    }
    fn noutlets(&self) -> usize {
        self.proto.len()
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let n = self.proto.len();
        if inlet == n {
            self.delay = m.arg_f(0).max(0.0);
            return;
        }
        if inlet > 0 {
            if let Some(a) = m.args.first() {
                self.proto[inlet] = a.clone();
            }
            return;
        }
        match &*m.sel {
            "flush" => {
                for (tag, v) in std::mem::take(&mut self.queue) {
                    cx.unclock(tag);
                    out_all(&v, cx);
                }
                return;
            }
            "clear" => {
                for (tag, _) in std::mem::take(&mut self.queue) {
                    cx.unclock(tag);
                }
                return;
            }
            "bang" => {}
            _ => {
                let l = m.to_list();
                for (i, a) in l.iter().enumerate() {
                    if i < n {
                        self.proto[i] = a.clone();
                    } else if i == n {
                        self.delay = a.getf().max(0.0);
                    }
                }
            }
        }
        self.next = self.next.wrapping_add(1);
        self.queue.push((self.next, self.proto.clone()));
        cx.clock(self.next, self.delay as f64);
    }
    fn clock(&mut self, tag: u32, cx: &mut Cx) {
        if let Some(p) = self.queue.iter().position(|x| x.0 == tag) {
            let (_, v) = self.queue.remove(p);
            out_all(&v, cx);
        }
    }
}
fn out_all(v: &[Atom], cx: &mut Cx) {
    for i in (0..v.len()).rev() {
        match &v[i] {
            Atom::F(f) => cx.outf(i, *f),
            Atom::S(s) => cx.outsym(i, s.clone()),
            Atom::P(p) => cx.out(i, Msg::pointer(p.clone())),
        }
    }
}

struct Timer {
    start: f64,
    unit: f64,
}
impl Obj for Timer {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if m.is("tempo") {
            self.unit = parse_unit(m.arg_f(0), m.arg_s(1).as_deref().unwrap_or("msec"));
            return;
        }
        if inlet == 0 {
            self.start = cx.now();
        } else {
            cx.outf(0, ((cx.now() - self.start) / self.unit) as f32);
        }
    }
}

struct Line {
    set: f32,
    target: f32,
    ramp: f32,
    got_ramp: bool,
    grain: f32,
    t0: f64,
    t1: f64,
    inv: f64,
}
impl Line {
    fn current(&self, now: f64) -> f32 {
        if now >= self.t1 {
            self.target
        } else {
            (self.set as f64 + self.inv * (now - self.t0) * (self.target - self.set) as f64) as f32
        }
    }
}
impl Obj for Line {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        3
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        match inlet {
            1 => {
                self.ramp = m.arg_f(0);
                self.got_ramp = true;
                return;
            }
            2 => {
                let g = m.arg_f(0);
                self.grain = if g <= 0.0 { 20.0 } else { g };
                return;
            }
            _ => {}
        }
        match &*m.sel {
            "stop" => {
                self.set = self.current(cx.now());
                self.target = self.set;
                self.t1 = cx.now();
                cx.unclock(0);
            }
            "set" => {
                cx.unclock(0);
                self.set = m.arg_f(0);
                self.target = self.set;
            }
            "float" | "list" => {
                if m.is("list") {
                    if m.args.len() > 2 {
                        self.grain = m.arg_f(2).max(0.0);
                        if self.grain == 0.0 {
                            self.grain = 20.0;
                        }
                    }
                    self.ramp = m.arg_f(1);
                    self.got_ramp = true;
                }
                let f = m.arg_f(0);
                let now = cx.now();
                if self.got_ramp && self.ramp > 0.0 {
                    self.set = self.current(now);
                    self.t0 = now;
                    self.t1 = now + self.ramp as f64;
                    self.target = f;
                    self.inv = 1.0 / (self.t1 - now);
                    cx.outf(0, self.set);
                    cx.clock(0, (self.grain.min(self.ramp)) as f64);
                } else {
                    cx.unclock(0);
                    self.target = f;
                    self.set = f;
                    self.t1 = now;
                    cx.outf(0, f);
                }
                self.got_ramp = false;
            }
            _ => {}
        }
    }
    fn clock(&mut self, _: u32, cx: &mut Cx) {
        let now = cx.now();
        let togo = self.t1 - now;
        if togo < 1e-9 {
            self.set = self.target;
            cx.outf(0, self.target);
        } else {
            cx.outf(0, self.current(now));
            cx.clock(0, (self.grain as f64).min(togo));
        }
    }
}
