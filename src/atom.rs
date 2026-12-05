//! Atoms, messages and Pd's text format (the "binbuf" syntax used by .pd files and FUDI).

use std::fmt;
use std::rc::Rc;

pub type Sym = Rc<str>;

pub fn sym(s: &str) -> Sym {
    Rc::from(s)
}

/// A runtime atom: what travels between objects.
#[derive(Clone, Debug, PartialEq)]
pub enum Atom {
    F(f32),
    S(Sym),
    /// a pointer to data-structure data (Pd's A_POINTER)
    P(crate::ds::Gptr),
}

impl Atom {
    pub fn f(&self) -> Option<f32> {
        match self {
            Atom::F(f) => Some(*f),
            _ => None,
        }
    }
    pub fn s(&self) -> Option<&Sym> {
        match self {
            Atom::S(s) => Some(s),
            _ => None,
        }
    }
    /// Float value, symbols count as 0 (Pd's atom_getfloat).
    pub fn getf(&self) -> f32 {
        self.f().unwrap_or(0.0)
    }
}

impl fmt::Display for Atom {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Atom::F(x) => write!(f, "{}", fmt_g(*x)),
            Atom::S(s) => write!(f, "{}", s),
            Atom::P(_) => write!(f, "(pointer)"),
        }
    }
}

/// A template atom: what is stored in patch files and message boxes, before $-expansion.
#[derive(Clone, Debug, PartialEq)]
pub enum TAtom {
    F(f32),
    S(Sym),
    Semi,
    Comma,
    /// `$n`
    Dollar(usize),
    /// a symbol containing `$n`, like `$0-foo`
    DollSym(Sym),
}

impl TAtom {
    pub fn to_text(&self) -> String {
        match self {
            TAtom::F(x) => fmt_g(*x),
            TAtom::S(s) => s.to_string(),
            TAtom::Semi => ";".into(),
            TAtom::Comma => ",".into(),
            TAtom::Dollar(n) => format!("${}", n),
            TAtom::DollSym(s) => s.to_string(),
        }
    }
}

/// A message: selector plus arguments.  Floats are `float f`, lists are `list ...`.
#[derive(Clone, Debug, PartialEq)]
pub struct Msg {
    pub sel: Sym,
    pub args: Vec<Atom>,
}

// Cached selectors.  ManuallyDrop: a thread's exit must not touch the reference counts,
// because clones of these live on in the engine, which another thread may be using then.
thread_local! {
    static S_FLOAT: std::mem::ManuallyDrop<Sym> = std::mem::ManuallyDrop::new(sym("float"));
    static S_BANG: std::mem::ManuallyDrop<Sym> = std::mem::ManuallyDrop::new(sym("bang"));
    static S_SYMBOL: std::mem::ManuallyDrop<Sym> = std::mem::ManuallyDrop::new(sym("symbol"));
    static S_LIST: std::mem::ManuallyDrop<Sym> = std::mem::ManuallyDrop::new(sym("list"));
}

pub fn s_float() -> Sym { S_FLOAT.with(|s| Sym::clone(s)) }
pub fn s_bang() -> Sym { S_BANG.with(|s| Sym::clone(s)) }
pub fn s_symbol() -> Sym { S_SYMBOL.with(|s| Sym::clone(s)) }
pub fn s_list() -> Sym { S_LIST.with(|s| Sym::clone(s)) }

impl Msg {
    pub fn new(sel: Sym, args: Vec<Atom>) -> Msg {
        Msg { sel, args }
    }
    pub fn bang() -> Msg {
        Msg { sel: s_bang(), args: vec![] }
    }
    pub fn float(f: f32) -> Msg {
        Msg { sel: s_float(), args: vec![Atom::F(f)] }
    }
    pub fn pointer(p: crate::ds::Gptr) -> Msg {
        Msg { sel: sym("pointer"), args: vec![Atom::P(p)] }
    }
    pub fn symbol(s: Sym) -> Msg {
        Msg { sel: s_symbol(), args: vec![Atom::S(s)] }
    }
    pub fn list(args: Vec<Atom>) -> Msg {
        Msg { sel: s_list(), args }
    }
    pub fn anything(sel: &str, args: Vec<Atom>) -> Msg {
        Msg { sel: sym(sel), args }
    }
    /// Build a message from a list of atoms, the way Pd evaluates a message line:
    /// leading float -> float/list, leading symbol -> that selector, empty -> bang.
    pub fn from_atoms(mut atoms: Vec<Atom>) -> Msg {
        if atoms.is_empty() {
            return Msg::bang();
        }
        match &atoms[0] {
            Atom::F(f) => {
                if atoms.len() == 1 {
                    Msg::float(*f)
                } else {
                    Msg::list(atoms)
                }
            }
            Atom::P(_) => {
                if atoms.len() == 1 {
                    Msg::new(sym("pointer"), atoms)
                } else {
                    Msg::list(atoms)
                }
            }
            Atom::S(s) => {
                let s = s.clone();
                atoms.remove(0);
                Msg { sel: s, args: atoms }
            }
        }
    }
    /// Turn a message into a list of atoms (the "list" view: float 1 -> [1], foo 1 -> [foo 1]).
    pub fn to_list(&self) -> Vec<Atom> {
        match &*self.sel {
            "float" | "list" | "symbol" => self.args.clone(),
            "bang" => vec![],
            _ => {
                let mut v = Vec::with_capacity(self.args.len() + 1);
                v.push(Atom::S(self.sel.clone()));
                v.extend(self.args.iter().cloned());
                v
            }
        }
    }
    pub fn is(&self, s: &str) -> bool {
        &*self.sel == s
    }
    pub fn is_bang(&self) -> bool {
        self.is("bang")
    }
    pub fn as_float(&self) -> Option<f32> {
        if self.is("float") {
            self.args.first().and_then(|a| a.f()).or(Some(0.0))
        } else {
            None
        }
    }
    /// Pd normalisation on delivery: single-element lists become floats/symbols, empty lists bangs.
    pub fn normalize(self) -> Msg {
        if self.is("list") {
            match self.args.len() {
                0 => return Msg::bang(),
                1 => {
                    return match &self.args[0] {
                        Atom::F(f) => Msg::float(*f),
                        Atom::S(s) => Msg::symbol(s.clone()),
                        Atom::P(_) => Msg::new(sym("pointer"), self.args),
                    }
                }
                _ => {}
            }
        }
        if self.is("float") && self.args.is_empty() {
            return Msg::float(0.0);
        }
        self
    }
    pub fn arg_f(&self, i: usize) -> f32 {
        self.args.get(i).map(|a| a.getf()).unwrap_or(0.0)
    }
    pub fn arg_s(&self, i: usize) -> Option<Sym> {
        self.args.get(i).and_then(|a| a.s().cloned())
    }
}

impl fmt::Display for Msg {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut first = true;
        let mut put = |f: &mut fmt::Formatter, s: &str| -> fmt::Result {
            if !first {
                write!(f, " ")?;
            }
            first = false;
            write!(f, "{}", s)
        };
        match &*self.sel {
            "float" | "list" => {}
            _ => put(f, &self.sel)?,
        }
        for a in &self.args {
            match a {
                Atom::S(s) => put(f, &print_sym(s))?,
                _ => put(f, &a.to_string())?,
            }
        }
        Ok(())
    }
}

/// A symbol as Pd's atom_string shows it: `\` and `$` before a digit get a backslash.
/// ";" and "," (also Pd's separator atoms, which print the same way) get one too.
pub fn print_sym(s: &str) -> String {
    if !s.contains(['\\', '$', ' ', ';', ',']) {
        return s.to_string();
    }
    let b: Vec<char> = s.chars().collect();
    let mut o = String::new();
    for (i, &c) in b.iter().enumerate() {
        if c == '\\' || c == ' ' || c == ';' || c == ',' || (c == '$' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// Format a float like C's `%g` (what Pd uses for printing and saving).
pub fn fmt_g(x: f32) -> String {
    let x = x as f64;
    if x == 0.0 {
        return "0".into();
    }
    if x.is_nan() {
        // %g shows the sign bit: x86's default NaN (sqrt(-1) ...) is "-nan"
        return if x.is_sign_negative() { "-nan" } else { "nan" }.into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let exp = x.abs().log10().floor() as i32;
    // %g uses 6 significant digits; pick exponent after rounding
    let s = format!("{:.5e}", x);
    let (mant, e) = s.split_once('e').unwrap();
    let e: i32 = e.parse().unwrap_or(exp);
    if e < -4 || e >= 6 {
        let mant = trim_zeros(mant);
        format!("{}e{}{:02}", mant, if e < 0 { '-' } else { '+' }, e.abs())
    } else {
        let decimals = (5 - e).max(0) as usize;
        trim_zeros(&format!("{:.*}", decimals, x))
    }
}

fn trim_zeros(s: &str) -> String {
    if s.contains('.') {
        let t = s.trim_end_matches('0');
        t.trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

/// Does this token look like a number to Pd?
fn parse_number(s: &str) -> Option<f32> {
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
        i += 1;
    }
    let mut digits = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
            i += 1;
        }
        let mut ed = 0;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            ed += 1;
        }
        if ed == 0 {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    s.parse::<f64>().ok().map(|v| v as f32)
}

fn classify_token(text: String, escaped: bool, dollar_escaped: bool) -> TAtom {
    if !escaped {
        if let Some(f) = parse_number(&text) {
            return TAtom::F(f);
        }
    }
    if dollar_escaped {
        return TAtom::S(sym(&text));
    }
    // dollar detection: '$' followed by a digit
    let b = text.as_bytes();
    let has_dollar = b.windows(2).any(|w| w[0] == b'$' && w[1].is_ascii_digit());
    if has_dollar {
        if b[0] == b'$' && b[1..].iter().all(|c| c.is_ascii_digit()) {
            return TAtom::Dollar(text[1..].parse().unwrap_or(0));
        }
        return TAtom::DollSym(sym(&text));
    }
    TAtom::S(sym(&text))
}

enum Tok {
    A(TAtom),
    Semi(bool),
    Comma(bool),
}

/// `fudi`: text as it arrives over a socket (Pd's plain binbuf_text), where `\$1` is the
/// symbol "$1"; otherwise patch-file text, where `\$1` is how a dollar is saved.
fn tokenize_mode(src: &str, fudi: bool) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut chars = src.chars().peekable();
    let mut cur = String::new();
    let mut have = false;
    let mut escaped = false;
    let mut desc = false;
    let flush = |cur: &mut String, have: &mut bool, escaped: &mut bool, desc: &mut bool, out: &mut Vec<Tok>| {
        if *have {
            out.push(Tok::A(classify_token(std::mem::take(cur), *escaped, *desc)));
        }
        *have = false;
        *escaped = false;
        *desc = false;
    };
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(';') if !have => out.push(Tok::Semi(true)),
                Some(',') if !have => out.push(Tok::Comma(true)),
                Some(n) => {
                    cur.push(n);
                    have = true;
                    if n != '$' {
                        escaped = true;
                    } else if fudi {
                        desc = true;
                    }
                }
                None => {}
            },
            ' ' | '\t' | '\n' | '\r' => flush(&mut cur, &mut have, &mut escaped, &mut desc, &mut out),
            ';' => {
                flush(&mut cur, &mut have, &mut escaped, &mut desc, &mut out);
                out.push(Tok::Semi(false));
            }
            ',' => {
                flush(&mut cur, &mut have, &mut escaped, &mut desc, &mut out);
                out.push(Tok::Comma(false));
            }
            _ => {
                cur.push(c);
                have = true;
            }
        }
    }
    flush(&mut cur, &mut have, &mut escaped, &mut desc, &mut out);
    out
}

fn tokenize(src: &str) -> Vec<Tok> {
    tokenize_mode(src, false)
}

/// Parse text received over a socket: like parse_text, but `\$1` stays the symbol "$1".
pub fn parse_fudi(src: &str) -> Vec<TAtom> {
    tokenize_mode(src, true)
        .into_iter()
        .map(|t| match t {
            Tok::A(a) => a,
            Tok::Semi(_) => TAtom::Semi,
            Tok::Comma(_) => TAtom::Comma,
        })
        .collect()
}

/// Parse FUDI / message text: `;` and `,` (escaped or not) become Semi/Comma atoms.
pub fn parse_text(src: &str) -> Vec<TAtom> {
    tokenize(src)
        .into_iter()
        .map(|t| match t {
            Tok::A(a) => a,
            Tok::Semi(_) => TAtom::Semi,
            Tok::Comma(_) => TAtom::Comma,
        })
        .collect()
}

/// Parse a .pd file into records.  Unescaped `;` ends a record, escaped `\;` and `\,`
/// are Semi/Comma atoms inside it.  A trailing unescaped `, f N` (box width) is dropped.
pub fn parse_records(src: &str) -> Vec<Vec<TAtom>> {
    let mut recs = Vec::new();
    let mut cur: Vec<TAtom> = Vec::new();
    let mut width_at: Option<usize> = None;
    for t in tokenize(src) {
        match t {
            Tok::A(a) => cur.push(a),
            Tok::Semi(true) => cur.push(TAtom::Semi),
            Tok::Comma(true) => cur.push(TAtom::Comma),
            Tok::Comma(false) => {
                width_at = Some(cur.len());
                cur.push(TAtom::Comma);
            }
            Tok::Semi(false) => {
                if let Some(w) = width_at.take() {
                    if cur.len() == w + 3 && cur[w + 1] == TAtom::S(sym("f")) {
                        cur.truncate(w);
                    }
                }
                recs.push(std::mem::take(&mut cur));
            }
        }
    }
    if !cur.is_empty() {
        recs.push(cur);
    }
    recs
}

/// Split template atoms into records separated by semicolons.
pub fn split_semis(atoms: &[TAtom]) -> Vec<Vec<TAtom>> {
    let mut v = Vec::new();
    let mut cur = Vec::new();
    for a in atoms {
        if *a == TAtom::Semi {
            v.push(std::mem::take(&mut cur));
        } else {
            cur.push(a.clone());
        }
    }
    if !cur.is_empty() {
        v.push(cur);
    }
    v
}

/// Expand a `$n`-containing symbol.  `args[0]` is `$0`.
pub fn expand_dollsym(s: &str, args: &[Atom]) -> Sym {
    let mut out = String::new();
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] == '$' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
            let mut j = i + 1;
            let mut n = 0usize;
            while j < b.len() && b[j].is_ascii_digit() {
                n = n * 10 + b[j].to_digit(10).unwrap() as usize;
                j += 1;
            }
            match args.get(n) {
                Some(a) => out.push_str(&a.to_string()),
                None => out.push('0'),
            }
            i = j;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    sym(&out)
}

/// Expand template atoms against an argument vector where `args[0]` is `$0`.
/// Semicolons and commas are kept as the symbols ";" and ",".
pub fn expand(t: &[TAtom], args: &[Atom]) -> Vec<Atom> {
    t.iter().map(|a| expand_one(a, args)).collect()
}

pub fn expand_one(a: &TAtom, args: &[Atom]) -> Atom {
    match a {
        TAtom::F(f) => Atom::F(*f),
        TAtom::S(s) => Atom::S(s.clone()),
        TAtom::Semi => Atom::S(sym(";")),
        TAtom::Comma => Atom::S(sym(",")),
        TAtom::Dollar(n) => args.get(*n).cloned().unwrap_or(Atom::F(0.0)),
        TAtom::DollSym(s) => {
            let e = expand_dollsym(s, args);
            Atom::S(e)
        }
    }
}

/// Convert runtime atoms back to template atoms (used for messages built at runtime).
pub fn to_template(a: &[Atom]) -> Vec<TAtom> {
    a.iter()
        .map(|a| match a {
            Atom::F(f) => TAtom::F(*f),
            Atom::S(s) => match &**s {
                ";" => TAtom::Semi,
                "," => TAtom::Comma,
                _ => classify_token(s.to_string(), true, false),
            },
            Atom::P(_) => TAtom::S(sym("(pointer)")),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn g_format() {
        assert_eq!(fmt_g(0.1), "0.1");
        assert_eq!(fmt_g(100000.0), "100000");
        assert_eq!(fmt_g(1000000.0), "1e+06");
        assert_eq!(fmt_g(1234567.0), "1.23457e+06");
        assert_eq!(fmt_g(-3.5), "-3.5");
        assert_eq!(fmt_g(0.0001), "0.0001");
        assert_eq!(fmt_g(0.00001), "1e-05");
        assert_eq!(fmt_g(440.0), "440");
    }
    #[test]
    fn text() {
        let r = parse_records("#X msg 10 10 \\; pd dsp 1 \\, \\$1 \\$0-foo;\n#X obj 1 2 f, f 10;");
        assert_eq!(r.len(), 2);
        let t = &r[0];
        assert_eq!(t[4], TAtom::Semi);
        assert_eq!(t[8], TAtom::Comma);
        assert_eq!(t[9], TAtom::Dollar(1));
        assert_eq!(t[10], TAtom::DollSym(sym("$0-foo")));
        assert_eq!(t.len(), 11);
        assert_eq!(r[1].len(), 5);
        assert_eq!(parse_text("1e3 -5 - +2 foo")[0], TAtom::F(1000.0));
        assert_eq!(parse_text("-")[0], TAtom::S(sym("-")));
    }
}

/// Atoms as written, without `$` substitution (`$1` stays the symbol "$1").
pub fn literal(a: &[TAtom]) -> Vec<Atom> {
    a.iter()
        .map(|a| match a {
            TAtom::F(f) => Atom::F(*f),
            TAtom::S(s) | TAtom::DollSym(s) => Atom::S(s.clone()),
            TAtom::Semi => Atom::S(sym(";")),
            TAtom::Comma => Atom::S(sym(",")),
            TAtom::Dollar(n) => Atom::S(sym(&format!("${}", n))),
        })
        .collect()
}
