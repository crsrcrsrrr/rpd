//! Control-rate arithmetic.

use super::*;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    macro_rules! bin {
        ($($name:expr => $f:expr),* $(,)?) => {
            $( r.insert($name, |a, _| ok(Binop { a: 0.0, b: argf(a, 0, 0.0), f: $f })); )*
        };
    }
    bin! {
        "+" => |a, b| a + b,
        "-" => |a, b| a - b,
        "*" => |a, b| a * b,
        "/" => |a, b| if b != 0.0 { a / b } else { 0.0 },
        "pow" => pd_pow,
        "max" => |a: f32, b: f32| a.max(b),
        "min" => |a: f32, b: f32| a.min(b),
        "==" => |a, b| (a == b) as i32 as f32,
        "!=" => |a, b| (a != b) as i32 as f32,
        ">" => |a, b| (a > b) as i32 as f32,
        "<" => |a, b| (a < b) as i32 as f32,
        ">=" => |a, b| (a >= b) as i32 as f32,
        "<=" => |a, b| (a <= b) as i32 as f32,
        "&&" => |a, b| ((a as i32 != 0) && (b as i32 != 0)) as i32 as f32,
        "||" => |a, b| ((a as i32 != 0) || (b as i32 != 0)) as i32 as f32,
        "&" => |a, b| ((a as i32) & (b as i32)) as f32,
        "|" => |a, b| ((a as i32) | (b as i32)) as f32,
        "<<" => |a, b| (a as i32).wrapping_shl(b as i32 as u32) as f32,
        ">>" => |a, b| (a as i32).wrapping_shr(b as i32 as u32) as f32,
        "%" => |a, b| { let n = b as i32; if n == 0 { a as i32 as f32 } else { (a as i32).wrapping_rem(n) as f32 } },
        "mod" => |a, b| { let mut n2 = (b as i32).wrapping_abs(); if n2 == 0 { n2 = 1; } let mut r = (a as i32) % n2; if r < 0 { r += n2; } r as f32 },
        "div" => |a, b| { let mut n2 = (b as i32).wrapping_abs(); if n2 == 0 { n2 = 1; } let n1 = a as i32; let r = if n1 < 0 { (n1 + 1) / n2 - 1 } else { n1 / n2 }; (if (b as i32) < 0 { -r } else { r }) as f32 },
        "fmod" => |a: f32, b: f32| if b == 0.0 { 0.0 } else { a % b },
    }
    r.insert("atan2", |_, _| ok(Binop { a: 0.0, b: 0.0, f: |a, b| if a == 0.0 && b == 0.0 { 0.0 } else { a.atan2(b) } }));
    macro_rules! un {
        ($($name:expr => $f:expr),* $(,)?) => {
            $( r.insert($name, |_, _| ok(Unop { f: $f })); )*
        };
    }
    un! {
        "sqrt" => |a: f32| if a > 0.0 { a.sqrt() } else { 0.0 },
        "abs" => |a: f32| a.abs(),
        "exp" => |a: f32| a.min(87.3365).exp(),
        "sin" => |a: f32| a.sin(),
        "cos" => |a: f32| a.cos(),
        "tan" => |a: f32| a.tan(),
        "atan" => |a: f32| a.atan(),
        "wrap" => |a: f32| a - a.floor(),
        "mtof" => mtof,
        "ftom" => ftom,
        "dbtorms" => dbtorms,
        "rmstodb" => rmstodb,
        "dbtopow" => dbtopow,
        "powtodb" => powtodb,
    }
    r.insert("log", |a, _| ok(Binop { a: 0.0, b: argf(a, 0, 0.0), f: |a, b| {
        if a <= 0.0 { -1000.0 } else if b <= 0.0 { a.ln() } else { a.ln() / b.ln() }
    } }));
    r.insert("clip", |a, _| ok(Clip { lo: argf(a, 0, 0.0), hi: argf(a, 1, 0.0) }));
}

pub fn pd_pow(a: f32, b: f32) -> f32 {
    if a == 0.0 && b < 0.0 {
        return 0.0;
    }
    if a < 0.0 && b.fract() != 0.0 {
        return 0.0;
    }
    let r = a.powf(b);
    if r.is_finite() {
        r
    } else {
        0.0
    }
}

pub fn mtof(f: f32) -> f32 {
    if f <= -1500.0 {
        0.0
    } else {
        let f = f.min(1499.0);
        (8.17579891564f64 * (0.0577622650f64 * f as f64).exp()) as f32
    }
}
pub fn ftom(f: f32) -> f32 {
    if f > 0.0 {
        (17.3123405046f64 * (0.12231220585f64 * f as f64).ln()) as f32
    } else {
        -1500.0
    }
}
const LOGTEN: f64 = 2.302585092994;
pub fn dbtorms(f: f32) -> f32 {
    if f <= 0.0 {
        0.0
    } else {
        let f = f.min(485.0) as f64;
        ((LOGTEN * 0.05) * (f - 100.0)).exp() as f32
    }
}
pub fn rmstodb(f: f32) -> f32 {
    if f <= 0.0 {
        0.0
    } else {
        let v = 100.0 + 20.0 / LOGTEN * (f as f64).ln();
        v.max(0.0) as f32
    }
}
pub fn dbtopow(f: f32) -> f32 {
    if f <= 0.0 {
        0.0
    } else {
        let f = f.min(870.0) as f64;
        ((LOGTEN * 0.1) * (f - 100.0)).exp() as f32
    }
}
pub fn powtodb(f: f32) -> f32 {
    if f <= 0.0 {
        0.0
    } else {
        let v = 100.0 + 10.0 / LOGTEN * (f as f64).ln();
        v.max(0.0) as f32
    }
}

struct Binop {
    a: f32,
    b: f32,
    f: fn(f32, f32) -> f32,
}
impl Obj for Binop {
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
            match m.as_float() {
                Some(f) => self.b = f,
                None => cx.error("inlet: expected 'float'"),
            }
            return;
        }
        match &*m.sel {
            "bang" => {}
            "float" => self.a = m.arg_f(0),
            "list" => {
                self.b = m.arg_f(1);
                self.a = m.arg_f(0);
            }
            "set" => {
                self.a = m.arg_f(0);
                return;
            }
            s => {
                cx.error(&format!("no method for '{}'", s));
                return;
            }
        }
        cx.outf(0, (self.f)(self.a, self.b));
    }
}

struct Unop {
    f: fn(f32) -> f32,
}
impl Obj for Unop {
    fn list_method(&self) -> bool {
        false
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("float") || m.is("list") {
            cx.outf(0, (self.f)(m.arg_f(0)));
        }
    }
}

struct Clip {
    lo: f32,
    hi: f32,
}
impl Obj for Clip {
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
            1 => self.lo = m.arg_f(0),
            2 => self.hi = m.arg_f(0),
            _ => {
                if m.is("list") {
                    if m.args.len() > 2 {
                        self.hi = m.arg_f(2);
                    }
                    self.lo = m.arg_f(1);
                }
                let f = m.arg_f(0);
                let (lo, hi) = if self.lo <= self.hi { (self.lo, self.hi) } else { (self.hi, self.lo) };
                cx.outf(0, f.max(lo).min(hi));
            }
        }
    }
}
