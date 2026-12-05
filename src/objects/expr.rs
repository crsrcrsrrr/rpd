//! [expr], [expr~] and [fexpr~], ported from Pd's x_vexp*.c (expr 0.58 in Pd 0.57).
//!
//! Values are ints (C `long`), floats (t_float) or symbols, typed as Pd types them: int op
//! int stays int, anything with a float is float, functions compute in double.  Strings come
//! from "quoted" literals, $s inlets and the string functions.  Several expressions are
//! separated by `;` and evaluated (and output) right to left.  Like Pd, unknown functions,
//! wrong argument counts and syntax errors make the object fail to create.

use super::*;
use std::cell::Cell;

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

#[derive(Clone, Debug, PartialEq)]
enum V {
    I(i64),
    F(f32),
    S(Sym),
}
impl V {
    fn f(&self) -> f32 {
        match self {
            V::I(i) => *i as f32,
            V::F(f) => *f,
            V::S(_) => 0.0,
        }
    }
    fn d(&self) -> f64 {
        match self {
            V::I(i) => *i as f64,
            V::F(f) => *f as f64,
            V::S(_) => 0.0,
        }
    }
    /// C's (long) of the value
    fn l(&self) -> i64 {
        match self {
            V::I(i) => *i,
            V::F(f) => *f as i64,
            V::S(_) => 0,
        }
    }
    /// C's (int) of the value
    fn i(&self) -> i32 {
        match self {
            V::I(i) => *i as i32,
            V::F(f) => *f as i32,
            V::S(_) => 0,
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
    Str(Sym),
    /// $f / $i / $v / $x (current sample), 0-based inlet
    In(char, usize),
    Sym(usize),
    Hist(char, usize, Box<E>),
    Table(TabRef, Box<E>),
    Var(Sym),
    Un(&'static str, Box<E>),
    Bin(&'static str, Box<E>, Box<E>),
    Call(&'static str, Vec<E>),
    /// `name = e` or `table[i] = e`
    Assign(Box<E>, Box<E>),
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(V),
    Str(String),
    Ident(String),
    Dollar(char, usize),
    Op(&'static str),
    LP,
    RP,
    LB,
    RB,
    Comma,
}

/// Pd's function table: name, argument count (-1: any)
const FUNCS: &[(&str, i32)] = &[
    ("min", 2), ("max", 2), ("int", 1), ("rint", 1), ("float", 1), ("fmod", 2), ("floor", 1), ("ceil", 1),
    ("pow", 2), ("sqrt", 1), ("exp", 1), ("log10", 1), ("ln", 1), ("log", 1), ("sin", 1), ("cos", 1),
    ("tan", 1), ("asin", 1), ("acos", 1), ("atan", 1), ("atan2", 2), ("sinh", 1), ("cosh", 1), ("tanh", 1),
    ("fact", 1), ("random", 2), ("abs", 1), ("if", 3), ("ldexp", 2), ("imodf", 1), ("modf", 1), ("mtof", 1),
    ("ftom", 1), ("dbtorms", 1), ("rmstodb", 1), ("dbtopow", 1), ("powtodb", 1), ("asinh", 1), ("acosh", 1),
    ("atanh", 1), ("isnan", 1), ("cbrt", 1), ("round", 1), ("trunc", 1), ("erf", 1), ("erfc", 1),
    ("expm1", 1), ("log1p", 1), ("finite", 1), ("nearbyint", 1), ("copysign", 2), ("isinf", 1),
    ("remainder", 2), ("hypot", 2), ("symbol", -1), ("sym", -1), ("tolower", 1), ("tonlower", 2),
    ("toupper", 1), ("tonupper", 2), ("strlen", 1), ("strcat", -1), ("strncat", 3), ("strcmp", 2),
    ("strncmp", 3), ("strcasecmp", 2), ("strncasecmp", 3), ("strpbrk", 2), ("strspn", 2), ("strcspn", 2),
    ("var", 1), ("size", 1), ("sum", 1), ("Sum", 3), ("avg", 1), ("Avg", 3),
];

const OPS: [&str; 21] = ["<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", "!", "~", "="];

/// C's strtod/strtof prefix of `s` (decimal or 0x hex): value and length.
fn c_number(s: &[char]) -> Option<(f64, usize)> {
    let mut i = 0;
    if s.len() > 1 && s[0] == '0' && (s[1] == 'x' || s[1] == 'X') {
        let st = 2;
        let mut j = st;
        while j < s.len() && s[j].is_ascii_hexdigit() {
            j += 1;
        }
        if j > st {
            let v = i64::from_str_radix(&s[st..j].iter().collect::<String>(), 16).unwrap_or(i64::MAX);
            return Some((v as f64, j));
        }
        return Some((0.0, 1));
    }
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    if i < s.len() && s[i] == '.' {
        i += 1;
        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i == 0 || (i == 1 && s[0] == '.') {
        return None;
    }
    if i < s.len() && (s[i] == 'e' || s[i] == 'E') {
        let mut j = i + 1;
        if j < s.len() && (s[j] == '+' || s[j] == '-') {
            j += 1;
        }
        if j < s.len() && s[j].is_ascii_digit() {
            while j < s.len() && s[j].is_ascii_digit() {
                j += 1;
            }
            i = j;
        }
    }
    s[..i].iter().collect::<String>().parse::<f64>().ok().map(|v| (v, i))
}

/// Pd's atoif: an int unless the text has '.', 'e' or doesn't fit an int.
fn atoif(s: &[char]) -> Option<(V, usize)> {
    let (v, n) = c_number(s)?;
    let lval = v as i64;
    let fval = v as f32;
    if lval != fval as i32 as i64 {
        return Some((V::F(fval), n));
    }
    let txt = &s[..n];
    if !txt.iter().any(|c| *c == 'x' || *c == 'X') && txt.iter().any(|c| matches!(c, '.' | 'e' | 'E')) {
        return Some((V::F(fval), n));
    }
    Some((V::I(lval), n))
}

fn lex(s: &str, mode: Mode) -> Result<Vec<Tok>, String> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = vec![];
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() || ch == '\\' {
            i += 1;
            continue;
        }
        if ch.is_ascii_digit() || ch == '.' {
            let (v, n) = atoif(&c[i..]).ok_or_else(|| format!("syntax error: {}", c[i..].iter().collect::<String>()))?;
            out.push(Tok::Num(v));
            i += n;
            continue;
        }
        if ch == '"' {
            let st = i + 1;
            let mut j = st;
            while j < c.len() && c[j] != '"' {
                j += 1;
            }
            if j >= c.len() {
                return Err("syntax error: missing '\"'".into());
            }
            let body: String = c[st..j].iter().collect();
            i = j + 1;
            // old style func("$s2"): the inlet
            if let Some(n) = body.strip_prefix("$s").and_then(|d| d.parse::<usize>().ok()).filter(|n| *n > 0) {
                out.push(Tok::Dollar('s', n - 1));
            } else {
                out.push(Tok::Str(body));
            }
            continue;
        }
        if ch == '$' {
            i += 1;
            let kind = c.get(i).copied().ok_or("syntax error: $")?.to_ascii_lowercase();
            i += 1;
            match kind {
                'v' if mode != Mode::Sig => return Err("$v? works only for expr~".into()),
                'x' | 'y' if mode != Mode::F => return Err(format!("${}? works only for fexpr~", kind)),
                'i' | 'f' | 's' | 'v' | 'x' | 'y' => {}
                _ => return Err(format!("syntax error: ${}", kind)),
            }
            let st = i;
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
            let n: usize = if i == st && (kind == 'x' || kind == 'y') { 1 } else { c[st..i].iter().collect::<String>().parse().map_err(|_| "syntax error: $")? };
            if n == 0 || n > 100 {
                return Err("syntax error: inlet or outlet out of range".into());
            }
            if n == 1 && mode != Mode::Ctl && matches!(kind, 'i' | 'f' | 's') {
                return Err("first inlet of expr~/fexpr~ can only be a vector".into());
            }
            out.push(Tok::Dollar(kind, n - 1));
            continue;
        }
        if ch.is_alphanumeric() || ch == '_' {
            let st = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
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
                    None => return Err(format!("syntax error: {}", c[i..].iter().collect::<String>())),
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
            Some(Tok::Comma) => Err("syntax error: illegal comma".into()),
            None => Err("syntax error: missing operand".into()),
            _ => Err("syntax error".into()),
        }
    }
    fn expr(&mut self) -> Result<E, String> {
        let c = self.binary(0)?;
        if self.peek() == Some(&Tok::Op("=")) {
            if !matches!(c, E::Var(_) | E::Table(..)) {
                return Err("Bad left value: ".into());
            }
            self.next();
            let rhs = self.expr()?;
            return Ok(E::Assign(Box::new(c), Box::new(rhs)));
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
            Some(Tok::Op(op @ ("-" | "!" | "~"))) => {
                let op = *op;
                self.next();
                Ok(E::Un(op, Box::new(self.unary()?)))
            }
            Some(Tok::Op("+")) => {
                self.next();
                self.unary()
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
                None => return Err("syntax error: missing ')'".into()),
                _ => return Err("syntax error".into()),
            }
        }
        Ok(v)
    }
    fn postfix(&mut self) -> Result<E, String> {
        match self.next() {
            Some(Tok::Num(v)) => Ok(E::Num(v)),
            Some(Tok::Str(s)) => Ok(E::Str(sym(&s))),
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
                _ => Ok(E::In(k, n)),
            },
            Some(Tok::Ident(name)) => {
                if self.peek() == Some(&Tok::LP) {
                    let Some(&(fname, want)) = FUNCS.iter().find(|f| f.0 == name) else {
                        return Err(format!("error: function {} not found", name));
                    };
                    let a = self.args()?;
                    if want >= 0 && a.len() as i32 != want {
                        return Err(format!("syntax error: function '{}' needs {} arguments", fname, want));
                    }
                    Ok(E::Call(fname, a))
                } else if self.peek() == Some(&Tok::LB) {
                    let i = self.index()?;
                    Ok(E::Table(TabRef::Name(sym(&name)), Box::new(i)))
                } else {
                    Ok(E::Var(sym(&name)))
                }
            }
            Some(Tok::Comma) => Err("syntax error: illegal comma".into()),
            None | Some(Tok::Op(_)) => Err("syntax error: missing operand".into()),
            Some(_) => Err("syntax error".into()),
        }
    }
}

struct Ev<'a> {
    w: &'a World,
    mode: Mode,
    /// the expression's text, for messages
    text: &'a str,
    /// divide by zero already reported
    dz: &'a Cell<bool>,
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

/// glibc's rand() from its default seed (Pd never seeds it; expr's random() uses it)
fn c_rand() -> i32 {
    use std::sync::Mutex;
    static S: Mutex<Option<(Vec<i32>, usize)>> = Mutex::new(None);
    let mut g = S.lock().unwrap_or_else(|p| p.into_inner());
    let (r, k) = g.get_or_insert_with(|| {
        let mut r = vec![0i32; 34];
        r[0] = 1;
        for i in 1..31 {
            let v = (16807i64 * r[i - 1] as i64) % 2147483647;
            r[i] = if v < 0 { (v + 2147483647) as i32 } else { v as i32 };
        }
        for i in 31..34 {
            r[i] = r[i - 31];
        }
        // the first 310 outputs are discarded
        let mut st = r;
        for _ in 34..344 {
            let n = st.len();
            let v = st[n - 31].wrapping_add(st[n - 3]);
            st.push(v);
        }
        let len = st.len();
        (st[len - 34..].to_vec(), 0)
    });
    // ring of the last 34 values: next = r[-31] + r[-3]
    let n = r.len();
    let a = r[(*k + n - 31) % n];
    let b = r[(*k + n - 3) % n];
    let v = a.wrapping_add(b);
    r[*k] = v;
    *k = (*k + 1) % n;
    ((v as u32) >> 1) as i32
}

fn c_round_half_even(x: f64) -> f64 {
    x.round_ties_even()
}

fn c_remainder(x: f64, y: f64) -> f64 {
    if y == 0.0 || x.is_infinite() {
        return f64::NAN;
    }
    x - y * (x / y).round_ties_even()
}

fn libm_erf(x: f64) -> f64 {
    // W. J. Cody's rational approximations would match libm closer; this one is good to ~1e-7
    let t = 1.0 / (1.0 + 0.5 * x.abs());
    let y = 1.0
        - t * (-x * x - 1.26551223
            + t * (1.00002368 + t * (0.37409196 + t * (0.09678418 + t * (-0.18628806 + t * (0.27886807 + t * (-1.13520398 + t * (1.48851587 + t * (-0.82215223 + t * 0.17087277)))))))))
            .exp();
    if x >= 0.0 {
        y
    } else {
        -y
    }
}

fn s_of(s: &str) -> V {
    V::S(sym(s))
}

impl<'a> Ev<'a> {
    fn err(&self, msg: &str) {
        self.w.error(&format!("expr: '{}'", self.text));
        self.w.error(msg);
    }
    fn divzero(&self) {
        if !self.dz.get() {
            let et = match self.mode {
                Mode::Ctl => "expr",
                Mode::Sig => "expr~",
                Mode::F => "fexpr~",
            };
            self.w.post(&format!("{} divide by zero detected - '{}'", et, self.text));
            self.dz.set(true);
        }
    }
    fn tabname(&self, t: &TabRef) -> Option<Sym> {
        match t {
            TabRef::Name(s) => Some(s.clone()),
            TabRef::Arg(n) => self.syms.get(*n).cloned().flatten(),
        }
    }
    /// A string argument (a symbol value), or an error and None.
    fn string(&self, v: &V) -> Option<String> {
        match v {
            V::S(s) => Some(s.to_string()),
            _ => {
                self.w.error(&format!("expr: '{}' - argument not a string - type = {}", self.text, if matches!(v, V::I(_)) { 1 } else { 2 }));
                None
            }
        }
    }
    fn var(&self, s: &Sym) -> V {
        if &**s == "sys_idx" {
            return V::I(self.i as i64);
        }
        match self.w.values.get(s) {
            Some(c) => V::F(c.get()),
            None => {
                self.err(&format!("no such var '{}'", s));
                V::I(0)
            }
        }
    }
    /// The table a function argument names.
    fn table_arg(&self, v: &V) -> Option<(Sym, Array)> {
        let V::S(s) = v else {
            self.w.post(&format!("expr:'{}' arg to function needs to be a table name", self.text));
            return None;
        };
        match self.w.array(s) {
            Some(a) => Some((s.clone(), a)),
            None => {
                self.w.error(&format!("expr: '{}':  '{}': no such table ", self.text, s));
                None
            }
        }
    }

    fn eval(&self, e: &E) -> V {
        match e {
            E::Num(v) => v.clone(),
            E::Str(s) => V::S(s.clone()),
            E::In(k, n) => match k {
                'v' | 'x' => {
                    if (n + 1) * self.n <= self.sig.len() {
                        V::F(self.sig[n * self.n + self.i])
                    } else {
                        self.ctl.get(*n).cloned().unwrap_or(V::F(0.0))
                    }
                }
                'i' => V::I(self.ctl.get(*n).map(|v| v.l()).unwrap_or(0)),
                _ => V::F(self.ctl.get(*n).map(|v| v.f()).unwrap_or(0.0)),
            },
            E::Sym(n) => V::S(self.syms.get(*n).cloned().flatten().unwrap_or_else(|| sym(""))),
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
                let iv = self.eval(idx);
                let Some(name) = self.tabname(t) else {
                    self.w.error("no such table '(null)'");
                    return V::F(0.0);
                };
                match self.w.array(&name) {
                    Some(a) => {
                        let a = a.borrow();
                        if a.is_empty() {
                            return V::F(0.0);
                        }
                        if let V::S(_) = iv {
                            self.err(&format!("expr: bad argument for table '{}'", name));
                            return V::I(0);
                        }
                        let i = iv.l().clamp(0, a.len() as i64 - 1) as usize;
                        V::F(a[i])
                    }
                    None => {
                        self.w.error(&format!("no such table '{}'", name));
                        V::F(0.0)
                    }
                }
            }
            E::Var(s) => self.var(s),
            E::Assign(target, rhs) => {
                let v = self.eval(rhs);
                if let V::S(_) = v {
                    self.err(&format!("bad right value - '{}'", self.text));
                    return V::I(0);
                }
                match &**target {
                    E::Var(s) => match self.w.values.get(s) {
                        Some(c) => c.set(v.f()),
                        None => {
                            self.err(&format!("no such var '{}'", s));
                            return V::I(0);
                        }
                    },
                    E::Table(t, idx) => {
                        let i = self.eval(idx).l();
                        match self.tabname(t).and_then(|n| self.w.array(&n).map(|a| (n, a))) {
                            Some((_, a)) => {
                                let mut a = a.borrow_mut();
                                if !a.is_empty() {
                                    let i = i.clamp(0, a.len() as i64 - 1) as usize;
                                    a[i] = v.f();
                                }
                            }
                            None => {
                                self.w.error(&format!("no such table '{}'", self.tabname(t).map(|s| s.to_string()).unwrap_or_else(|| "(null)".into())));
                                return V::I(0);
                            }
                        }
                    }
                    _ => {}
                }
                v
            }
            E::Un(op, a) => {
                let v = self.eval(a);
                match (*op, &v) {
                    ("-", V::I(i)) => V::I(i.wrapping_neg()),
                    ("-", V::F(f)) => V::F(-f),
                    ("!", V::I(i)) => V::I((*i == 0) as i64),
                    ("!", V::F(f)) => V::F((*f == 0.0) as i32 as f32),
                    ("~", V::I(i)) => V::I(!i),
                    ("~", V::F(f)) => V::F(!(*f as i64) as f32),
                    _ => {
                        self.w.error(&format!("expr: ex_eval: bad left type"));
                        V::I(0)
                    }
                }
            }
            E::Bin(op, a, b) => {
                let (x, y) = (self.eval(a), self.eval(b));
                self.arith(op, x, y)
            }
            E::Call(f, args) => self.call(f, args),
        }
    }

    fn arith(&self, op: &str, a: V, b: V) -> V {
        use V::*;
        if matches!(a, S(_)) || matches!(b, S(_)) {
            self.w.error(&format!("expr: ex_eval: bad {} type", if matches!(b, S(_)) { "right" } else { "left" }));
            return I(0);
        }
        // the operators Pd evaluates on (int) casts
        let ints = |f: fn(i32, i32) -> i32| -> V {
            let r = f(a.i(), b.i()) as i64;
            if matches!((&a, &b), (I(_), I(_))) {
                I(r)
            } else {
                F(r as f32)
            }
        };
        match op {
            "<<" => return ints(|x, y| x.wrapping_shl(y as u32)),
            ">>" => return ints(|x, y| x.wrapping_shr(y as u32)),
            "&" => return ints(|x, y| x & y),
            "|" => return ints(|x, y| x | y),
            "^" => return ints(|x, y| x ^ y),
            "&&" => return ints(|x, y| (x != 0 && y != 0) as i32),
            "||" => return ints(|x, y| (x != 0 || y != 0) as i32),
            "%" => {
                if b.i() == 0 {
                    self.divzero();
                    return ints(|_, _| 0);
                }
                return ints(|x, y| x.wrapping_rem(y));
            }
            _ => {}
        }
        match (&a, &b) {
            (I(x), I(y)) => {
                let (x, y) = (*x, *y);
                I(match op {
                    "+" => x.wrapping_add(y),
                    "-" => x.wrapping_sub(y),
                    "*" => x.wrapping_mul(y),
                    "/" => {
                        if y == 0 {
                            self.divzero();
                            0
                        } else {
                            x.wrapping_div(y)
                        }
                    }
                    "<" => (x < y) as i64,
                    ">" => (x > y) as i64,
                    "<=" => (x <= y) as i64,
                    ">=" => (x >= y) as i64,
                    "==" => (x == y) as i64,
                    "!=" => (x != y) as i64,
                    _ => 0,
                })
            }
            _ => {
                let (x, y) = (a.f(), b.f());
                F(match op {
                    "+" => x + y,
                    "-" => x - y,
                    "*" => x * y,
                    "/" => {
                        if y == 0.0 {
                            self.divzero();
                            0.0
                        } else {
                            x / y
                        }
                    }
                    "<" => (x < y) as i32 as f32,
                    ">" => (x > y) as i32 as f32,
                    "<=" => (x <= y) as i32 as f32,
                    ">=" => (x >= y) as i32 as f32,
                    "==" => (x == y) as i32 as f32,
                    "!=" => (x != y) as i32 as f32,
                    _ => 0.0,
                })
            }
        }
    }

    fn call(&self, f: &str, args: &[E]) -> V {
        if f == "if" {
            return if self.eval(&args[0]).f() != 0.0 { self.eval(&args[1]) } else { self.eval(&args[2]) };
        }
        let v: Vec<V> = args.iter().map(|a| self.eval(a)).collect();
        // numeric functions: Pd's FUNC_EVAL in double; `fltret` false keeps int for int input
        let num = |k: usize| -> Option<&V> {
            let x = v.get(k)?;
            if let V::S(_) = x {
                self.w.error(&format!("expr: FUNC_EVAL({}): bad left type 3", 0));
                return None;
            }
            Some(x)
        };
        let un = |func: fn(f64) -> f64, fltret: bool| -> V {
            let Some(x) = num(0) else { return V::I(0) };
            match x {
                V::I(i) if !fltret => V::I(func(*i as f64) as i32 as i64),
                _ => V::F(func(x.d()) as f32),
            }
        };
        let bin = |func: fn(f64, f64) -> f64, fltret: bool| -> V {
            let (Some(x), Some(y)) = (num(0), num(1)) else { return V::I(0) };
            match (x, y) {
                (V::I(a), V::I(b)) if !fltret => V::I(func(*a as f64, *b as f64) as i32 as i64),
                _ => V::F(func(x.d(), y.d()) as f32),
            }
        };
        let s = |k: usize| v.get(k).and_then(|x| self.string(x));
        let n = |k: usize| v.get(k).map(|x| x.i()).unwrap_or(0);
        match f {
            "min" => bin(|a, b| if a > b { b } else { a }, false),
            "max" => bin(|a, b| if a > b { a } else { b }, false),
            "int" => {
                let Some(x) = num(0) else { return V::I(0) };
                V::I(x.d() as i32 as i64)
            }
            "rint" | "nearbyint" => un(c_round_half_even, true),
            "float" => un(|x| x as f32 as f64, true),
            "fmod" => bin(|a, b| a % b, true),
            "floor" => un(f64::floor, true),
            "ceil" => un(f64::ceil, true),
            "pow" => bin(f64::powf, true),
            "sqrt" => un(f64::sqrt, true),
            "exp" => un(f64::exp, true),
            "log10" => un(f64::log10, true),
            "ln" | "log" => un(f64::ln, true),
            "sin" => un(f64::sin, true),
            "cos" => un(f64::cos, true),
            "tan" => un(f64::tan, true),
            "asin" => un(f64::asin, true),
            "acos" => un(f64::acos, true),
            "atan" => un(f64::atan, true),
            "atan2" => bin(f64::atan2, true),
            "sinh" => un(f64::sinh, true),
            "cosh" => un(f64::cosh, true),
            "tanh" => un(f64::tanh, true),
            "asinh" => un(f64::asinh, true),
            "acosh" => un(f64::acosh, true),
            "atanh" => un(f64::atanh, true),
            "fact" => un(
                |x| {
                    let i = x as i32;
                    if i <= 0 {
                        return 1.0;
                    }
                    // Pd multiplies in a float
                    let mut r: f32 = 1.0;
                    for k in 1..=i {
                        r *= k as f32;
                    }
                    r as f64
                },
                true,
            ),
            "random" => {
                let (Some(a), Some(b)) = (num(0), num(1)) else { return V::I(0) };
                let (i1, i2) = (a.i(), b.i());
                let j = c_rand() & 0x7fff;
                let r = i1.wrapping_add((((i2.wrapping_sub(i1)) as f32 * j as f32) as f64 / 32768.0) as i32);
                if matches!((a, b), (V::I(_), V::I(_))) {
                    V::I(r as i64)
                } else {
                    V::F(r as f32)
                }
            }
            "abs" => un(f64::abs, false),
            "ldexp" => {
                let (Some(x), Some(y)) = (num(0), num(1)) else { return V::I(0) };
                V::F((x.d() * 2f64.powi(y.i())) as f32)
            }
            "imodf" => un(f64::trunc, true),
            "modf" => un(f64::fract, true),
            "mtof" => un(|x| crate::objects::math::mtof(x as f32) as f64, true),
            "ftom" => un(|x| crate::objects::math::ftom(x as f32) as f64, true),
            "dbtorms" => un(|x| crate::objects::math::dbtorms(x as f32) as f64, true),
            "rmstodb" => un(|x| crate::objects::math::rmstodb(x as f32) as f64, true),
            "dbtopow" => un(|x| crate::objects::math::dbtopow(x as f32) as f64, true),
            "powtodb" => un(|x| crate::objects::math::powtodb(x as f32) as f64, true),
            "isnan" => un(|x| x.is_nan() as i32 as f64, false),
            "isinf" => un(|x| if x.is_infinite() { x.signum() } else { 0.0 }, false),
            "finite" => un(|x| x.is_finite() as i32 as f64, false),
            "cbrt" => un(f64::cbrt, true),
            "round" => un(f64::round, true),
            "trunc" => un(f64::trunc, true),
            "erf" => un(libm_erf, true),
            "erfc" => un(|x| 1.0 - libm_erf(x), true),
            "expm1" => un(f64::exp_m1, true),
            "log1p" => un(f64::ln_1p, true),
            "copysign" => bin(f64::copysign, true),
            "remainder" => bin(c_remainder, true),
            "hypot" => bin(f64::hypot, true),
            // strings
            "symbol" | "sym" => self.to_symbol(&v),
            "tolower" | "toupper" | "tonlower" | "tonupper" => {
                let Some(t) = s(0) else { return V::I(0) };
                let lim = if f.starts_with("ton") { n(1).max(0) as usize } else { usize::MAX };
                let up = f.ends_with("upper");
                let r: String = t.bytes().enumerate().map(|(k, c)| if k < lim { if up { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() } } else { c } as char).collect();
                s_of(&r)
            }
            "strlen" => s(0).map(|t| V::I(t.len() as i64)).unwrap_or(V::I(0)),
            "strcat" => {
                let mut r = String::new();
                for k in 0..v.len() {
                    match s(k) {
                        Some(t) => r.push_str(&t),
                        None => return V::I(0),
                    }
                }
                s_of(&r)
            }
            "strncat" => {
                let (Some(a), Some(b)) = (s(0), s(1)) else { return V::I(0) };
                let k = n(2).max(0) as usize;
                s_of(&format!("{}{}", a, &b[..k.min(b.len())]))
            }
            "strcmp" | "strncmp" | "strcasecmp" | "strncasecmp" => {
                let (Some(mut a), Some(mut b)) = (s(0), s(1)) else { return V::I(0) };
                if f.contains("case") {
                    a = a.to_ascii_lowercase();
                    b = b.to_ascii_lowercase();
                }
                let (a, b) = (a.into_bytes(), b.into_bytes());
                let lim = if f.contains('n') && f != "strcasecmp" { n(2).max(0) as usize } else { usize::MAX };
                let mut r = 0i64;
                for k in 0..lim {
                    let (x, y) = (a.get(k).copied().unwrap_or(0), b.get(k).copied().unwrap_or(0));
                    if x != y {
                        r = x as i64 - y as i64;
                        break;
                    }
                    if x == 0 {
                        break;
                    }
                }
                V::I(r)
            }
            "strpbrk" => {
                let (Some(a), Some(b)) = (s(0), s(1)) else { return V::I(0) };
                match a.find(|c: char| b.contains(c)) {
                    Some(k) => s_of(&a[k..]),
                    None => s_of(""),
                }
            }
            "strspn" | "strcspn" => {
                let (Some(a), Some(b)) = (s(0), s(1)) else { return V::I(0) };
                let inn = f == "strspn";
                V::I(a.chars().take_while(|c| b.contains(*c) == inn).count() as i64)
            }
            "var" => match &v[0] {
                V::S(s) => self.var(s),
                x => {
                    self.err(&format!("var(): argument not a string - type = {}", if matches!(x, V::I(_)) { 1 } else { 2 }));
                    V::I(0)
                }
            },
            "size" | "sum" | "avg" | "Sum" | "Avg" => {
                let Some((_, a)) = self.table_arg(&v[0]) else { return V::I(0) };
                let a = a.borrow();
                let size = a.len() as i64;
                match f {
                    "size" => V::I(size),
                    "sum" | "avg" => {
                        let mut sum = 0f32;
                        for x in a.iter() {
                            sum += *x;
                        }
                        if self.mode != Mode::Ctl && f == "sum" {
                            // Pd's expr~ outputs the size here (sic)
                            return V::F(size as f32);
                        }
                        V::F(if f == "avg" { sum / size as f32 } else { sum })
                    }
                    _ => {
                        let (n1, n2) = (v[1].l().max(0), v[2].l());
                        let n2 = if f == "Sum" { n2.min(size) } else { n2.min(size - 1) };
                        let mut sum = 0f32;
                        let mut k = n1;
                        while k <= n2 {
                            if k >= 0 && k < size {
                                sum += a[k as usize];
                            }
                            k += 1;
                        }
                        V::F(if f == "Avg" { sum / (n2 - n1 + 1) as f32 } else { sum })
                    }
                }
            }
            _ => V::I(0),
        }
    }

    fn to_symbol(&self, v: &[V]) -> V {
        let fmt_f = |x: f32, prec: Option<i32>, width: Option<i32>| -> String {
            let p = prec.map(|p| p.max(0) as usize).unwrap_or(6);
            let s = format!("{:.*}", p, x);
            match width {
                Some(w) => format!("{:>1$}", s, w.max(0) as usize),
                None => s,
            }
        };
        match v.len() {
            0 => s_of(""),
            1 => match &v[0] {
                V::S(s) => V::S(s.clone()),
                V::I(i) => s_of(&i.to_string()),
                V::F(x) => {
                    // "%.6f", trailing zeros dropped (one is kept after the point)
                    let mut s = format!("{:.6}", x);
                    while s.ends_with('0') && !s.ends_with(".0") {
                        s.pop();
                    }
                    s_of(&s)
                }
            },
            2 | 3 => {
                let num1 = v[1].i();
                let width = if v.len() == 3 { Some(v[2].i()) } else { None };
                match &v[0] {
                    V::S(s) => {
                        let t: String = s.chars().take(num1.max(0) as usize).collect();
                        s_of(&match width {
                            Some(w) => format!("{:>1$}", t, w.max(0) as usize),
                            None => t,
                        })
                    }
                    V::I(i) => {
                        let mut t = i.abs().to_string();
                        while (t.len() as i32) < num1 {
                            t.insert(0, '0');
                        }
                        if *i < 0 {
                            t.insert(0, '-');
                        }
                        s_of(&match width {
                            Some(w) => format!("{:>1$}", t, w.max(0) as usize),
                            None => t,
                        })
                    }
                    V::F(x) => s_of(&fmt_f(*x, Some(num1), width)),
                }
            }
            _ => {
                self.err("expr: symbol/sym takes no more than 3 arguments");
                V::I(0)
            }
        }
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
        E::Un(_, a) => scan(a, f),
        E::Bin(_, a, b) | E::Assign(a, b) => {
            scan(a, f);
            scan(b, f)
        }
        E::Call(_, a) => a.iter().for_each(|x| scan(x, f)),
        _ => {}
    }
}

/// Pd's expression text (its binbuf text): atoms joined by spaces, `,` and `;` escaped.
fn expr_text(a: &[Atom]) -> String {
    a.iter()
        .map(|x| match x.to_string().as_str() {
            "," => "\\,".to_string(),
            ";" => "\\;".to_string(),
            t => t.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

struct Expr {
    mode: Mode,
    text: String,
    exprs: Vec<E>,
    nin: usize,
    nsig: usize,
    ctl: Vec<V>,
    syms: Vec<Option<Sym>>,
    xprev: Vec<Vec<f32>>,
    yprev: Vec<Vec<f32>>,
    dz: Cell<bool>,
}

impl Expr {
    fn new(a: &[Atom], mode: Mode, cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let text = expr_text(a);
        let mut exprs = vec![];
        let fail = |cx: &mut NewCx, part: &str, e: String| -> String {
            if e.starts_with("syntax error: function") {
                cx.w.error(&format!("expr: '{}'", part.trim()));
                cx.w.error(&e);
            } else if e.starts_with("syntax error: illegal comma") || e.starts_with("syntax error: missing operand") || e.starts_with("Bad left") {
                cx.w.post(&format!("expr: '{}' - {}", part.trim(), e));
            } else {
                cx.w.post(&format!("expr: {}", e));
            }
            "syntax error".into()
        };
        for part in text.split("\\;") {
            if part.trim().is_empty() {
                continue;
            }
            let toks = lex(part, mode).map_err(|e| fail(cx, part, e))?;
            let mut p = Parser { t: toks, p: 0 };
            let e = p.expr().map_err(|e| fail(cx, part, e))?;
            if p.p < p.t.len() {
                let e = if p.t[p.p] == Tok::Comma { "syntax error: illegal comma".to_string() } else { "syntax error".to_string() };
                return Err(fail(cx, part, e));
            }
            exprs.push(e);
        }
        if exprs.is_empty() {
            return Err("syntax error".into());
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
        Ok(Box::new(Expr { mode, text, exprs, nin, nsig, ctl, syms: vec![None; nin], xprev: vec![vec![0.0; 64]; nin], yprev: vec![vec![0.0; 64]; nout], dz: Cell::new(false) }))
    }
    fn set_inlet(&mut self, i: usize, a: &Atom) {
        match a {
            Atom::F(f) => {
                self.ctl[i] = match self.ctl[i] {
                    V::I(_) => V::I(*f as i64),
                    _ => V::F(*f),
                }
            }
            Atom::S(s) => self.syms[i] = Some(s.clone()),
            Atom::P(_) => {}
        }
    }
    fn ev<'a>(&'a self, w: &'a World, sig: &'a [f32], n: usize, i: usize, ycur: &'a [f32]) -> Ev<'a> {
        Ev { w, mode: self.mode, text: &self.text, dz: &self.dz, ctl: &self.ctl, syms: &self.syms, sig, n, i, xprev: &self.xprev, yprev: &self.yprev, ycur }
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
        // like Pd, evaluate and output the rightmost expression first
        let nex = self.exprs.len();
        for k in (0..nex).rev() {
            let v = self.ev(cx.w, &[], 1, 0, &[]).eval(&self.exprs[k]);
            match v {
                V::S(s) => cx.out(k, Msg::new(sym("symbol"), vec![Atom::S(s)])),
                v => cx.outf(k, v.f()),
            }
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
            let mut ev = self.ev(cx.w, ins, n, 0, &[]);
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
                    let v = self.ev(cx.w, ins, n, i, &ycur).eval(&self.exprs[k]).f();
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
        let mut p = Parser { t: lex(s, Mode::Ctl).unwrap(), p: 0 };
        let e = p.expr().unwrap();
        let mut w = crate::engine::Engine::new(48000.0, 0, 0);
        w.w.value(&sym("zz"));
        let dz = Cell::new(false);
        let ev = Ev { w: &w.w, mode: Mode::Ctl, text: s, dz: &dz, ctl, syms: &[], sig: &[], n: 1, i: 0, xprev: &[], yprev: &[], ycur: &[] };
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
