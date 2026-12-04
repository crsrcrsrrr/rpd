//! [expr], [expr~] and [fexpr~].

use super::*;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("expr", |a, cx| Expr::new(a, Mode::Ctl, cx));
    r.insert("expr~", |a, cx| Expr::new(a, Mode::Sig, cx));
    r.insert("fexpr~", |a, cx| Expr::new(a, Mode::F, cx));
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Ctl,
    Sig,
    F,
}

#[derive(Clone, Copy, Debug)]
enum V {
    I(i32),
    F(f32),
}
impl V {
    fn f(self) -> f32 {
        match self {
            V::I(i) => i as f32,
            V::F(f) => f,
        }
    }
    fn i(self) -> i32 {
        match self {
            V::I(i) => i,
            V::F(f) => f as i32,
        }
    }
    fn truth(self) -> bool {
        match self {
            V::I(i) => i != 0,
            V::F(f) => f != 0.0,
        }
    }
}

#[derive(Debug, Clone)]
enum TabRef {
    Name(Sym),
    Arg(usize),
}

#[derive(Debug, Clone)]
enum E {
    Num(V),
    /// $f / $i / $v / $x (current sample), 0-based inlet
    In(char, usize),
    Sym(usize),
    Hist(char, usize, Box<E>),
    Table(TabRef, Box<E>),
    Var(Sym),
    Un(&'static str, Box<E>),
    Bin(&'static str, Box<E>, Box<E>),
    Call(String, Vec<E>),
    TabFn(String, TabRef, Vec<E>),
    /// `name = e` or `table[i] = e`
    Assign(Box<E>, Box<E>),
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(String),
    Ident(String),
    Dollar(char, usize),
    Op(&'static str),
    LP,
    RP,
    LB,
    RB,
    Comma,
}

const OPS: [&str; 24] = ["<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", "!", "~", "=", "?", ":", "**"];

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = vec![];
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch.is_ascii_digit() || (ch == '.' && i + 1 < c.len() && c[i + 1].is_ascii_digit()) {
            let st = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
            if i < c.len() && (c[i] == 'e' || c[i] == 'E') {
                let save = i;
                i += 1;
                if i < c.len() && (c[i] == '+' || c[i] == '-') {
                    i += 1;
                }
                if i < c.len() && c[i].is_ascii_digit() {
                    while i < c.len() && c[i].is_ascii_digit() {
                        i += 1;
                    }
                } else {
                    i = save;
                }
            }
            out.push(Tok::Num(c[st..i].iter().collect()));
            continue;
        }
        if ch == '$' {
            i += 1;
            let kind = c.get(i).copied().ok_or("bad $")?.to_ascii_lowercase();
            i += 1;
            let st = i;
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
            let n: usize = c[st..i].iter().collect::<String>().parse().map_err(|_| "bad $ variable")?;
            if n == 0 {
                return Err("$ variables start at 1".into());
            }
            out.push(Tok::Dollar(kind, n - 1));
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let st = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '-' && false) {
                i += 1;
            }
            out.push(Tok::Ident(c[st..i].iter().collect()));
            continue;
        }
        match ch {
            '(' => out.push(Tok::LP),
            ')' => out.push(Tok::RP),
            '[' => out.push(Tok::LB),
            ']' => out.push(Tok::RB),
            ',' => out.push(Tok::Comma),
            _ => {
                let two: String = c[i..(i + 2).min(c.len())].iter().collect();
                if let Some(op) = OPS.iter().find(|o| o.len() == 2 && **o == two) {
                    out.push(Tok::Op(op));
                    i += 2;
                    continue;
                }
                let one = ch.to_string();
                match OPS.iter().find(|o| o.len() == 1 && **o == one) {
                    Some(op) => out.push(Tok::Op(op)),
                    None => return Err(format!("syntax error at '{}'", ch)),
                }
            }
        }
        i += 1;
    }
    Ok(out)
}

struct Parser {
    t: Vec<Tok>,
    p: usize,
}

const PREC: [&[&str]; 10] = [&["||"], &["&&"], &["|"], &["^"], &["&"], &["==", "!="], &["<", "<=", ">", ">="], &["<<", ">>"], &["+", "-"], &["*", "/", "%"]];

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.p)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.t.get(self.p).cloned();
        self.p += 1;
        t
    }
    fn expect(&mut self, t: Tok) -> Result<(), String> {
        match self.next() {
            Some(x) if x == t => Ok(()),
            x => Err(format!("expected {:?}, got {:?}", t, x)),
        }
    }
    fn expr(&mut self) -> Result<E, String> {
        let c = self.binary(0)?;
        if self.peek() == Some(&Tok::Op("=")) && matches!(c, E::Var(_) | E::Table(..)) {
            self.next();
            let rhs = self.expr()?;
            return Ok(E::Assign(Box::new(c), Box::new(rhs)));
        }
        if self.peek() == Some(&Tok::Op("?")) {
            self.next();
            let a = self.expr()?;
            self.expect(Tok::Op(":"))?;
            let b = self.expr()?;
            return Ok(E::Call("if".into(), vec![c, a, b]));
        }
        Ok(c)
    }
    fn binary(&mut self, level: usize) -> Result<E, String> {
        if level == PREC.len() {
            return self.unary();
        }
        let mut l = self.binary(level + 1)?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(o)) if PREC[level].contains(o) => *o,
                _ => break,
            };
            self.next();
            let r = self.binary(level + 1)?;
            l = E::Bin(op, Box::new(l), Box::new(r));
        }
        Ok(l)
    }
    fn unary(&mut self) -> Result<E, String> {
        match self.peek() {
            Some(Tok::Op("-")) => {
                self.next();
                Ok(E::Un("-", Box::new(self.unary()?)))
            }
            Some(Tok::Op("+")) => {
                self.next();
                self.unary()
            }
            Some(Tok::Op("!")) => {
                self.next();
                Ok(E::Un("!", Box::new(self.unary()?)))
            }
            Some(Tok::Op("~")) => {
                self.next();
                Ok(E::Un("~", Box::new(self.unary()?)))
            }
            _ => self.postfix(),
        }
    }
    fn index(&mut self) -> Result<E, String> {
        self.expect(Tok::LB)?;
        let e = self.expr()?;
        self.expect(Tok::RB)?;
        Ok(e)
    }
    fn args(&mut self) -> Result<Vec<E>, String> {
        self.expect(Tok::LP)?;
        let mut v = vec![];
        if self.peek() == Some(&Tok::RP) {
            self.next();
            return Ok(v);
        }
        loop {
            v.push(self.expr()?);
            match self.next() {
                Some(Tok::Comma) => continue,
                Some(Tok::RP) => break,
                x => return Err(format!("expected , or ) got {:?}", x)),
            }
        }
        Ok(v)
    }
    fn tabref(&mut self) -> Result<TabRef, String> {
        match self.next() {
            Some(Tok::Ident(s)) => Ok(TabRef::Name(sym(&s))),
            Some(Tok::Dollar('s', n)) => Ok(TabRef::Arg(n)),
            x => Err(format!("expected table name, got {:?}", x)),
        }
    }
    fn postfix(&mut self) -> Result<E, String> {
        match self.next() {
            Some(Tok::Num(s)) => {
                if s.contains('.') || s.contains('e') || s.contains('E') {
                    Ok(E::Num(V::F(s.parse::<f32>().map_err(|e| e.to_string())?)))
                } else {
                    Ok(E::Num(match s.parse::<i32>() {
                        Ok(i) => V::I(i),
                        Err(_) => V::F(s.parse::<f32>().unwrap_or(0.0)),
                    }))
                }
            }
            Some(Tok::LP) => {
                let e = self.expr()?;
                self.expect(Tok::RP)?;
                Ok(e)
            }
            Some(Tok::Dollar(k, n)) => match k {
                's' => {
                    if self.peek() == Some(&Tok::LB) {
                        let i = self.index()?;
                        Ok(E::Table(TabRef::Arg(n), Box::new(i)))
                    } else {
                        Ok(E::Sym(n))
                    }
                }
                'x' | 'y' => {
                    if self.peek() == Some(&Tok::LB) {
                        let i = self.index()?;
                        Ok(E::Hist(k, n, Box::new(i)))
                    } else if k == 'x' {
                        Ok(E::In('x', n))
                    } else {
                        Ok(E::Hist('y', n, Box::new(E::Num(V::I(-1)))))
                    }
                }
                'f' | 'i' | 'v' => Ok(E::In(k, n)),
                _ => Err(format!("bad variable ${}", k)),
            },
            Some(Tok::Ident(name)) => {
                if self.peek() == Some(&Tok::LP) {
                    if matches!(name.as_str(), "size" | "sum" | "Sum" | "avg" | "Avg") {
                        self.expect(Tok::LP)?;
                        let t = self.tabref()?;
                        let mut rest = vec![];
                        while self.peek() == Some(&Tok::Comma) {
                            self.next();
                            rest.push(self.expr()?);
                        }
                        self.expect(Tok::RP)?;
                        return Ok(E::TabFn(name, t, rest));
                    }
                    let a = self.args()?;
                    Ok(E::Call(name, a))
                } else if self.peek() == Some(&Tok::LB) {
                    let i = self.index()?;
                    Ok(E::Table(TabRef::Name(sym(&name)), Box::new(i)))
                } else {
                    match name.as_str() {
                        "pi" | "M_PI" => Ok(E::Num(V::F(std::f32::consts::PI))),
                        "e" | "M_E" => Ok(E::Num(V::F(std::f32::consts::E))),
                        _ => Ok(E::Var(sym(&name))),
                    }
                }
            }
            x => Err(format!("unexpected {:?}", x)),
        }
    }
}

struct Ev<'a> {
    w: &'a World,
    ctl: &'a [V],
    syms: &'a [Option<Sym>],
    /// packed signal inputs for this block
    sig: &'a [f32],
    n: usize,
    i: usize,
    xprev: &'a [Vec<f32>],
    yprev: &'a [Vec<f32>],
    ycur: &'a [f32],
}

fn arith(op: &str, a: V, b: V) -> V {
    use V::*;
    match (a, b) {
        (I(x), I(y)) => match op {
            "+" => I(x.wrapping_add(y)),
            "-" => I(x.wrapping_sub(y)),
            "*" => I(x.wrapping_mul(y)),
            "/" => I(if y == 0 { 0 } else { x.wrapping_div(y) }),
            "%" => I(if y == 0 { 0 } else { x.wrapping_rem(y) }),
            _ => cmp_logic(op, a, b),
        },
        _ => {
            let (x, y) = (a.f(), b.f());
            match op {
                "+" => F(x + y),
                "-" => F(x - y),
                "*" => F(x * y),
                "/" => F(if y == 0.0 { 0.0 } else { x / y }),
                "%" => {
                    let (xi, yi) = (x as i32, y as i32);
                    I(if yi == 0 { 0 } else { xi.wrapping_rem(yi) })
                }
                _ => cmp_logic(op, a, b),
            }
        }
    }
}
fn cmp_logic(op: &str, a: V, b: V) -> V {
    let (x, y) = (a.f(), b.f());
    V::I(match op {
        "<" => (x < y) as i32,
        ">" => (x > y) as i32,
        "<=" => (x <= y) as i32,
        ">=" => (x >= y) as i32,
        "==" => (x == y) as i32,
        "!=" => (x != y) as i32,
        "&&" => (a.truth() && b.truth()) as i32,
        "||" => (a.truth() || b.truth()) as i32,
        "&" => a.i() & b.i(),
        "|" => a.i() | b.i(),
        "^" => a.i() ^ b.i(),
        "<<" => a.i().wrapping_shl(b.i() as u32),
        ">>" => a.i().wrapping_shr(b.i() as u32),
        _ => 0,
    })
}

impl<'a> Ev<'a> {
    fn table(&self, t: &TabRef) -> Option<Array> {
        let name = match t {
            TabRef::Name(s) => s.clone(),
            TabRef::Arg(n) => self.syms.get(*n).cloned().flatten()?,
        };
        self.w.array(&name)
    }
    fn eval(&self, e: &E) -> V {
        match e {
            E::Num(v) => *v,
            E::In(k, n) => match k {
                'v' | 'x' => {
                    if (n + 1) * self.n <= self.sig.len() {
                        V::F(self.sig[n * self.n + self.i])
                    } else {
                        self.ctl.get(*n).copied().unwrap_or(V::F(0.0))
                    }
                }
                'i' => V::I(self.ctl.get(*n).copied().unwrap_or(V::I(0)).i()),
                _ => {
                    if (n + 1) * self.n <= self.sig.len() {
                        V::F(self.sig[n * self.n + self.i])
                    } else {
                        V::F(self.ctl.get(*n).copied().unwrap_or(V::F(0.0)).f())
                    }
                }
            },
            E::Sym(_) => V::F(0.0),
            E::Hist(k, n, idx) => {
                let off = self.eval(idx).f().round() as i64;
                let off = off.min(0);
                let pos = self.i as i64 + off;
                let v = if *k == 'x' {
                    if pos >= 0 {
                        self.sig.get(n * self.n + pos as usize).copied().unwrap_or(0.0)
                    } else {
                        self.xprev.get(*n).and_then(|b| b.get((self.n as i64 + pos).max(0) as usize)).copied().unwrap_or(0.0)
                    }
                } else if off >= 0 {
                    0.0
                } else if pos >= 0 {
                    self.ycur.get(n * self.n + pos as usize).copied().unwrap_or(0.0)
                } else {
                    self.yprev.get(*n).and_then(|b| b.get((self.n as i64 + pos).max(0) as usize)).copied().unwrap_or(0.0)
                };
                V::F(v)
            }
            E::Table(t, idx) => {
                let i = self.eval(idx).f();
                match self.table(t) {
                    Some(a) => {
                        let a = a.borrow();
                        if a.is_empty() {
                            V::F(0.0)
                        } else {
                            let i = (i.max(0.0) as usize).min(a.len() - 1);
                            V::F(a[i])
                        }
                    }
                    None => V::F(0.0),
                }
            }
            E::Var(s) => V::F(self.w.values.get(s).map(|c| c.get()).unwrap_or(0.0)),
            E::Assign(target, rhs) => {
                let v = self.eval(rhs);
                match &**target {
                    E::Var(s) => {
                        if let Some(c) = self.w.values.get(s) {
                            c.set(v.f());
                        }
                    }
                    E::Table(t, idx) => {
                        let i = self.eval(idx).f();
                        if let Some(a) = self.table(t) {
                            let mut a = a.borrow_mut();
                            if !a.is_empty() {
                                let i = (i.max(0.0) as usize).min(a.len() - 1);
                                a[i] = v.f();
                            }
                        }
                    }
                    _ => {}
                }
                v
            }
            E::Un(op, a) => {
                let v = self.eval(a);
                match *op {
                    "-" => match v {
                        V::I(i) => V::I(-i),
                        V::F(f) => V::F(-f),
                    },
                    "!" => V::I(!v.truth() as i32),
                    _ => V::I(!v.i()),
                }
            }
            E::Bin(op, a, b) => {
                let (x, y) = (self.eval(a), self.eval(b));
                arith(op, x, y)
            }
            E::TabFn(f, t, rest) => {
                let Some(a) = self.table(t) else { return V::F(0.0) };
                let a = a.borrow();
                match f.as_str() {
                    "size" => V::I(a.len() as i32),
                    "sum" => V::F(a.iter().sum()),
                    "avg" => V::F(if a.is_empty() { 0.0 } else { a.iter().sum::<f32>() / a.len() as f32 }),
                    _ => {
                        let lo = rest.first().map(|e| self.eval(e).f().max(0.0) as usize).unwrap_or(0).min(a.len());
                        let hi = rest.get(1).map(|e| self.eval(e).f().max(0.0) as usize + 1).unwrap_or(a.len()).min(a.len()).max(lo);
                        let s: f32 = a[lo..hi].iter().sum();
                        V::F(if f == "Avg" && hi > lo { s / (hi - lo) as f32 } else { s })
                    }
                }
            }
            E::Call(f, args) => {
                if f == "if" && args.len() == 3 {
                    return if self.eval(&args[0]).truth() { self.eval(&args[1]) } else { self.eval(&args[2]) };
                }
                let v: Vec<V> = args.iter().map(|a| self.eval(a)).collect();
                let x = v.first().map(|v| v.f()).unwrap_or(0.0);
                let y = v.get(1).map(|v| v.f()).unwrap_or(0.0);
                let fl = |r: f32| V::F(r);
                match f.as_str() {
                    "min" => match (v.first(), v.get(1)) {
                        (Some(V::I(a)), Some(V::I(b))) => V::I(*a.min(b)),
                        _ => fl(x.min(y)),
                    },
                    "max" => match (v.first(), v.get(1)) {
                        (Some(V::I(a)), Some(V::I(b))) => V::I(*a.max(b)),
                        _ => fl(x.max(y)),
                    },
                    "int" | "trunc" => V::I(x as i32),
                    "rint" | "round" => fl(x.round()),
                    "floor" => fl(x.floor()),
                    "ceil" => fl(x.ceil()),
                    "abs" => match v.first() {
                        Some(V::I(i)) => V::I(i.abs()),
                        _ => fl(x.abs()),
                    },
                    "fabs" => fl(x.abs()),
                    "sqrt" => fl(if x > 0.0 { x.sqrt() } else { 0.0 }),
                    "cbrt" => fl(x.cbrt()),
                    "exp" => fl(x.exp()),
                    "expm1" => fl(x.exp_m1()),
                    "log" | "ln" => fl(if x > 0.0 { x.ln() } else { -1000.0 }),
                    "log10" => fl(if x > 0.0 { x.log10() } else { -1000.0 }),
                    "log1p" => fl(x.ln_1p()),
                    "pow" => fl(crate::objects::math::pd_pow(x, y)),
                    "sin" => fl(x.sin()),
                    "cos" => fl(x.cos()),
                    "tan" => fl(x.tan()),
                    "asin" => fl(x.asin()),
                    "acos" => fl(x.acos()),
                    "atan" => fl(x.atan()),
                    "atan2" => fl(x.atan2(y)),
                    "sinh" => fl(x.sinh()),
                    "cosh" => fl(x.cosh()),
                    "tanh" => fl(x.tanh()),
                    "asinh" => fl(x.asinh()),
                    "acosh" => fl(x.acosh()),
                    "atanh" => fl(x.atanh()),
                    "fmod" => fl(if y == 0.0 { 0.0 } else { x % y }),
                    "hypot" => fl(x.hypot(y)),
                    "copysign" => fl(x.copysign(y)),
                    "ldexp" => fl(x * 2f32.powi(y as i32)),
                    "fact" => {
                        let mut r = 1.0f64;
                        for k in 2..=(x.max(0.0) as i64).min(170) {
                            r *= k as f64;
                        }
                        fl(r as f32)
                    }
                    "random" => {
                        let lo = v.first().map(|v| v.i()).unwrap_or(0);
                        let hi = v.get(1).map(|v| v.i()).unwrap_or(1);
                        let span = (hi - lo).max(1) as f64;
                        V::I(lo + (rand01() * span) as i32)
                    }
                    "isnan" => V::I(x.is_nan() as i32),
                    "isinf" => V::I(x.is_infinite() as i32),
                    "finite" => V::I(x.is_finite() as i32),
                    "imodf" => V::I(x.trunc() as i32),
                    "modf" => fl(x.fract()),
                    "erf" => fl(erf(x as f64) as f32),
                    "erfc" => fl(1.0 - erf(x as f64) as f32),
                    "drem" => fl(x - y * (x / y).round()),
                    _ => V::F(0.0),
                }
            }
        }
    }
}

fn rand01() -> f64 {
    use std::sync::atomic::{AtomicU32, Ordering};
    // one sequence for the whole program (the engine runs on whichever thread holds its lock)
    static S: AtomicU32 = AtomicU32::new(1489853723);
    let v = S.load(Ordering::Relaxed).wrapping_mul(1103515245).wrapping_add(12345);
    S.store(v, Ordering::Relaxed);
    (v >> 1) as f64 / (1u64 << 31) as f64
}

fn erf(x: f64) -> f64 {
    // Abramowitz-Stegun 7.1.26
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    if x >= 0.0 {
        y
    } else {
        -y
    }
}

fn scan(e: &E, f: &mut dyn FnMut(char, usize)) {
    match e {
        E::In(k, n) => f(*k, *n),
        E::Sym(n) => f('s', *n),
        E::Hist(k, n, i) => {
            if *k == 'x' {
                f('x', *n);
            }
            scan(i, f)
        }
        E::Table(t, i) => {
            if let TabRef::Arg(n) = t {
                f('s', *n);
            }
            scan(i, f)
        }
        E::TabFn(_, t, r) => {
            if let TabRef::Arg(n) = t {
                f('s', *n);
            }
            r.iter().for_each(|x| scan(x, f))
        }
        E::Un(_, a) => scan(a, f),
        E::Bin(_, a, b) => {
            scan(a, f);
            scan(b, f)
        }
        E::Call(_, a) => a.iter().for_each(|x| scan(x, f)),
        E::Assign(t, r) => {
            scan(t, f);
            scan(r, f)
        }
        _ => {}
    }
}

fn vars(e: &E, out: &mut Vec<Sym>) {
    match e {
        E::Var(s) => out.push(s.clone()),
        E::Hist(_, _, a) | E::Table(_, a) | E::Un(_, a) => vars(a, out),
        E::Bin(_, a, b) | E::Assign(a, b) => {
            vars(a, out);
            vars(b, out)
        }
        E::Call(_, v) | E::TabFn(_, _, v) => v.iter().for_each(|x| vars(x, out)),
        _ => {}
    }
}

struct Expr {
    mode: Mode,
    exprs: Vec<E>,
    nin: usize,
    nsig: usize,
    ctl: Vec<V>,
    syms: Vec<Option<Sym>>,
    xprev: Vec<Vec<f32>>,
    yprev: Vec<Vec<f32>>,
}

impl Expr {
    fn new(a: &[Atom], mode: Mode, cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let text: String = a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ");
        let mut exprs = vec![];
        for part in text.split(';') {
            if part.trim().is_empty() {
                continue;
            }
            let toks = lex(part)?;
            let mut p = Parser { t: toks, p: 0 };
            let e = p.expr()?;
            if p.p < p.t.len() {
                return Err(format!("syntax error in '{}'", part.trim()));
            }
            exprs.push(e);
        }
        if exprs.is_empty() {
            return Err("empty expression".into());
        }
        // variables are [value]s; make sure they exist so assignments can store
        let mut vs = vec![];
        for e in &exprs {
            vars(e, &mut vs);
        }
        for v in vs {
            cx.w.value(&v);
        }
        let mut nin = 1;
        let mut nsig = if mode == Mode::Ctl { 0 } else { 1 };
        let mut kinds: HashMap<usize, char> = HashMap::new();
        for e in &exprs {
            scan(e, &mut |k, n| {
                nin = nin.max(n + 1);
                if k == 'v' || k == 'x' {
                    nsig = nsig.max(n + 1);
                }
                kinds.insert(n, k);
            });
        }
        if mode == Mode::Ctl {
            nsig = 0;
        }
        let ctl = (0..nin).map(|i| if kinds.get(&i) == Some(&'i') { V::I(0) } else { V::F(0.0) }).collect();
        let nout = exprs.len();
        Ok(Box::new(Expr { mode, exprs, nin, nsig, ctl, syms: vec![None; nin], xprev: vec![vec![0.0; 64]; nin], yprev: vec![vec![0.0; 64]; nout] }))
    }
    fn set_inlet(&mut self, i: usize, a: &Atom) {
        match a {
            Atom::F(f) => {
                self.ctl[i] = match self.ctl[i] {
                    V::I(_) => V::I(*f as i32),
                    V::F(_) => V::F(*f),
                }
            }
            Atom::S(s) => self.syms[i] = Some(s.clone()),
        }
    }
}

impl Obj for Expr {
    fn ninlets(&self) -> usize {
        self.nin
    }
    fn noutlets(&self) -> usize {
        self.exprs.len()
    }
    fn sig_inlets(&self) -> usize {
        self.nsig
    }
    fn sig_outlets(&self) -> usize {
        if self.mode == Mode::Ctl {
            0
        } else {
            self.exprs.len()
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if self.mode != Mode::Ctl {
            match &*m.sel {
                "clear" => {
                    self.xprev.iter_mut().for_each(|b| b.fill(0.0));
                    self.yprev.iter_mut().for_each(|b| b.fill(0.0));
                }
                "float" if inlet >= self.nsig => self.set_inlet(inlet, &m.args[0]),
                "symbol" if inlet >= self.nsig => self.set_inlet(inlet, &m.args[0]),
                _ => {}
            }
            return;
        }
        match &*m.sel {
            "bang" => {}
            "float" | "symbol" => self.set_inlet(inlet, &m.args[0]),
            "list" => {
                for (i, a) in m.args.iter().enumerate() {
                    if inlet + i < self.nin {
                        self.set_inlet(inlet + i, a);
                    }
                }
            }
            "set" => {
                for (i, a) in m.args.iter().enumerate() {
                    if inlet + i < self.nin {
                        self.set_inlet(inlet + i, a);
                    }
                }
                return;
            }
            _ => return,
        }
        if inlet != 0 {
            return;
        }
        // like Pd, evaluate (and output) the rightmost expression first
        let vals: Vec<f32> = {
            let ev = Ev { w: cx.w, ctl: &self.ctl, syms: &self.syms, sig: &[], n: 1, i: 0, xprev: &[], yprev: &[], ycur: &[] };
            self.exprs.iter().rev().map(|e| ev.eval(e).f()).collect()
        };
        let nex = vals.len();
        for (k, v) in vals.iter().enumerate() {
            cx.outf(nex - 1 - k, *v);
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        for b in self.xprev.iter_mut().chain(self.yprev.iter_mut()) {
            if b.len() != n {
                b.resize(n, 0.0);
            }
        }
        let nex = self.exprs.len();
        if self.mode == Mode::Sig {
            let ev = Ev { w: cx.w, ctl: &self.ctl, syms: &self.syms, sig: ins, n, i: 0, xprev: &[], yprev: &[], ycur: &[] };
            let mut ev = ev;
            for i in 0..n {
                ev.i = i;
                for k in 0..nex {
                    outs[k * n + i] = ev.eval(&self.exprs[k]).f();
                }
            }
        } else {
            let mut ycur = vec![0.0f32; nex * n];
            for i in 0..n {
                for k in 0..nex {
                    let v = {
                        let ev = Ev { w: cx.w, ctl: &self.ctl, syms: &self.syms, sig: ins, n, i, xprev: &self.xprev, yprev: &self.yprev, ycur: &ycur };
                        ev.eval(&self.exprs[k]).f()
                    };
                    ycur[k * n + i] = v;
                }
            }
            outs[..nex * n].copy_from_slice(&ycur);
            for k in 0..nex {
                self.yprev[k].copy_from_slice(&ycur[k * n..(k + 1) * n]);
            }
            for j in 0..self.nsig {
                self.xprev[j].copy_from_slice(&ins[j * n..(j + 1) * n]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ev(s: &str, ctl: &[V]) -> V {
        let mut p = Parser { t: lex(s).unwrap(), p: 0 };
        let e = p.expr().unwrap();
        let mut w = crate::engine::Engine::new(48000.0, 0, 0);
        let ev = Ev { w: &mut w.w, ctl, syms: &[], sig: &[], n: 1, i: 0, xprev: &[], yprev: &[], ycur: &[] };
        ev.eval(&e)
    }
    #[test]
    fn exprs() {
        assert_eq!(ev("1/2", &[]).f(), 0.0);
        assert_eq!(ev("1./2", &[]).f(), 0.5);
        assert_eq!(ev("$f1*2+1", &[V::F(3.5)]).f(), 8.0);
        assert_eq!(ev("if($f1 > 1, 10, 20)", &[V::F(3.0)]).f(), 10.0);
        assert_eq!(ev("-2*-3", &[]).f(), 6.0);
        assert_eq!(ev("7 % 3 + (1 << 4)", &[]).f(), 17.0);
        assert_eq!(ev("pow(2, 10)", &[]).f(), 1024.0);
        assert_eq!(ev("min(3, 4) == 3 && 1", &[]).f(), 1.0);
        assert_eq!(ev("zz = 5", &[]).f(), 5.0);
    }
}
