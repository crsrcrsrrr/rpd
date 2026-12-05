//! bob~, poly, OSC and FUDI formatting, FFTs, lrshift~ and stubs for GUI-only objects.

use super::control::Nop;
use super::*;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("savestate", |_, _| ok(SaveState));
    r.insert("bob~", |_, _| ok(Bob { state: [0.0; 4], derivs: [0.0; 4], sat: 3.0, oversample: 2, sr: 44100.0 }));
    r.insert("poly", |a, _| {
        let n = argf(a, 0, 1.0).max(1.0) as usize;
        ok(Poly { voices: vec![(0.0, false, 0); n], steal: argf(a, 1, 0.0) != 0.0, vel: 0.0, serial: 0 })
    });
    r.insert("oscformat", |a, _| ok(OscFormat { path: osc_path(a), format: String::new() }));
    r.insert("oscparse", |_, _| ok(OscParse));
    r.insert("fudiformat", |a, _| ok(FudiFormat { unterminated: a.iter().any(|x| x.s().map(|s| &**s == "-u").unwrap_or(false)) }));
    r.insert("fudiparse", |_, _| ok(FudiParse));
    r.insert("rfft~", |_, _| ok(Fft { inverse: false, real: true }));
    r.insert("rifft~", |_, _| ok(Fft { inverse: true, real: true }));
    r.insert("fft~", |_, _| ok(Fft { inverse: false, real: false }));
    r.insert("ifft~", |_, _| ok(Fft { inverse: true, real: false }));
    r.insert("lrshift~", |a, _| ok(LrShift { n: argf(a, 0, 0.0) as i64 }));
    // GUI-only objects: accepted so patches load; they never fire
    r.insert("openpanel", |_, _| ok(Nop(2, 1)));
    r.insert("savepanel", |_, _| ok(Nop(2, 1)));
    // keys typed in the editor (or `; pd key ...`) arrive through #key / #keyup / #keyname
    r.insert("key", |_, cx| {
        cx.w.bind(&sym("#key"), cx.id);
        ok(KeyObj(0))
    });
    r.insert("keyup", |_, cx| {
        cx.w.bind(&sym("#keyup"), cx.id);
        ok(KeyObj(1))
    });
    r.insert("keyname", |_, cx| {
        cx.w.bind(&sym("#keyname"), cx.id);
        ok(KeyObj(2))
    });
    r.insert("mouse", |_, _| ok(Nop(0, 3)));
}

// ------------------------------------------------------------------ key, keyup, keyname

/// [key] (0), [keyup] (1), [keyname] (2): no inlets; fed by their #key... receivers.
struct KeyObj(u8);
impl Obj for KeyObj {
    fn ninlets(&self) -> usize {
        0
    }
    fn noutlets(&self) -> usize {
        if self.0 == 2 {
            2
        } else {
            1
        }
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn receive(&mut self, m: &Msg, cx: &mut Cx) {
        if self.0 == 2 {
            // keyname_list: symbol out the right, then the state out the left
            let s = m.args.get(1).and_then(|a| a.s().cloned()).unwrap_or_else(|| sym(""));
            cx.outsym(1, s);
            cx.outf(0, m.arg_f(0));
        } else {
            cx.outf(0, m.arg_f(0));
        }
    }
}

// ------------------------------------------------------------------ bob~

struct Bob {
    state: [f64; 4],
    derivs: [f64; 4],
    sat: f64,
    oversample: usize,
    sr: f64,
}

fn bob_clip(value: f64, sat: f64, satinv: f64) -> f64 {
    // Pd computes this intermediate in single precision
    let v = value * satinv;
    let v2: f32 = if v > 1.0 { 1.0 } else if v < -1.0 { -1.0 } else { v as f32 };
    let v2 = v2 as f64;
    sat * (v2 - (1.0 / 3.0) * v2 * v2 * v2)
}

fn bob_derivs(d: &mut [f64; 4], s: &[f64; 4], input: f64, cutoff: f64, reso: f64, sat: f64) {
    let k = ((2.0 * 3.14159) as f32) as f64 * cutoff;
    let satinv = 1.0 / sat;
    let s0 = bob_clip(s[0], sat, satinv);
    let s1 = bob_clip(s[1], sat, satinv);
    let s2 = bob_clip(s[2], sat, satinv);
    d[0] = k * (bob_clip(input - reso * s[3], sat, satinv) - s0);
    d[1] = k * (s0 - s1);
    d[2] = k * (s1 - s2);
    d[3] = k * (s2 - bob_clip(s[3], sat, satinv));
}

impl Obj for Bob {
    fn ninlets(&self) -> usize {
        3
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        3
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "saturation" => self.sat = (m.arg_f(0) as f64).max(1e-3),
            "oversample" => self.oversample = m.arg_f(0).max(1.0) as usize,
            "clear" => {
                self.state = [0.0; 4];
                self.derivs = [0.0; 4];
            }
            "print" => {
                for (i, s) in self.state.iter().enumerate() {
                    cx.post(&format!("state {}: {:.6}", i, s));
                }
                cx.post(&format!("saturation {:.6}", self.sat));
                cx.post(&format!("oversample {}", self.oversample));
            }
            _ => {}
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.sr = w.sr;
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let h = 1.0 / (self.oversample as f64 * self.sr);
        for i in 0..n {
            let input = ins[i] as f64;
            let cutoff = ins[n + i] as f64;
            let reso = (ins[2 * n + i] as f64).max(0.0);
            for _ in 0..self.oversample {
                let s = self.state;
                let (mut d1, mut d2, mut d3, mut d4) = ([0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4]);
                bob_derivs(&mut d1, &s, input, cutoff, reso, self.sat);
                let t: [f64; 4] = std::array::from_fn(|k| s[k] + 0.5 * h * d1[k]);
                bob_derivs(&mut d2, &t, input, cutoff, reso, self.sat);
                let t: [f64; 4] = std::array::from_fn(|k| s[k] + 0.5 * h * d2[k]);
                bob_derivs(&mut d3, &t, input, cutoff, reso, self.sat);
                let t: [f64; 4] = std::array::from_fn(|k| s[k] + h * d3[k]);
                bob_derivs(&mut d4, &t, input, cutoff, reso, self.sat);
                for k in 0..4 {
                    self.state[k] += (1.0 / 6.0) * h * (d1[k] + 2.0 * d2[k] + 2.0 * d3[k] + d4[k]);
                }
            }
            outs[i] = self.state[3] as f32;
        }
    }
}

// ------------------------------------------------------------------ poly

struct Poly {
    /// pitch, used, serial
    voices: Vec<(f32, bool, u32)>,
    steal: bool,
    vel: f32,
    serial: u32,
}
impl Poly {
    fn flush(&mut self, i: usize, cx: &mut Cx) {
        cx.outf(2, 0.0);
        cx.outf(1, self.voices[i].0);
        cx.outf(0, (i + 1) as f32);
        self.voices[i].1 = false;
        self.voices[i].2 = self.serial;
        self.serial += 1;
    }
}
impl Obj for Poly {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        3
    }
    fn list_method(&self) -> bool {
        false
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 1 {
            self.vel = m.arg_f(0);
            return;
        }
        match &*m.sel {
            "stop" => {
                for i in 0..self.voices.len() {
                    if self.voices[i].1 {
                        self.flush(i, cx);
                    }
                }
            }
            "clear" => {
                for v in self.voices.iter_mut() {
                    *v = (0.0, false, 0);
                }
            }
            "float" => {
                let f = m.arg_f(0);
                if self.vel > 0.0 {
                    let mut on: Option<usize> = None;
                    let mut off: Option<usize> = None;
                    let (mut son, mut soff) = (u32::MAX, u32::MAX);
                    for (i, v) in self.voices.iter().enumerate() {
                        if v.1 && v.2 < son {
                            on = Some(i);
                            son = v.2;
                        } else if !v.1 && v.2 < soff {
                            off = Some(i);
                            soff = v.2;
                        }
                    }
                    let pick = if off.is_some() {
                        off
                    } else if self.steal {
                        if let Some(i) = on {
                            self.flush(i, cx);
                        }
                        on
                    } else {
                        None
                    };
                    if let Some(i) = pick {
                        cx.outf(2, self.vel);
                        self.voices[i].0 = f;
                        cx.outf(1, f);
                        cx.outf(0, (i + 1) as f32);
                        self.voices[i].1 = true;
                        self.voices[i].2 = self.serial;
                        self.serial += 1;
                    }
                } else {
                    let mut best: Option<usize> = None;
                    let mut s = u32::MAX;
                    for (i, v) in self.voices.iter().enumerate() {
                        if v.1 && v.0 == f && v.2 < s {
                            best = Some(i);
                            s = v.2;
                        }
                    }
                    if let Some(i) = best {
                        self.flush(i, cx);
                    }
                }
            }
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ OSC

fn osc_path(a: &[Atom]) -> String {
    let mut s = String::new();
    for x in a {
        s.push('/');
        s.push_str(&x.to_string());
    }
    s
}

fn put_string(v: &mut Vec<Atom>, s: &str) {
    for b in s.bytes() {
        v.push(Atom::F(b as f32));
    }
    v.push(Atom::F(0.0));
    while v.len() % 4 != 0 {
        v.push(Atom::F(0.0));
    }
}

fn put_int(v: &mut Vec<Atom>, i: u32) {
    for b in i.to_be_bytes() {
        v.push(Atom::F(b as f32));
    }
}

struct OscFormat {
    path: String,
    format: String,
}
impl Obj for OscFormat {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "set" => {
                self.path = osc_path(&m.args);
                return;
            }
            "format" => {
                self.format = m.arg_s(0).map(|s| s.to_string()).unwrap_or_default();
                return;
            }
            _ => {}
        }
        let args = m.to_list();
        let mut fmt = self.format.chars();
        let mut types = String::from(",");
        let mut data = vec![];
        let mut j = 0;
        while j < args.len() {
            let t = fmt.next().unwrap_or(if matches!(args[j], Atom::S(_)) { 's' } else { 'f' });
            types.push(t);
            match t {
                'i' => put_int(&mut data, args[j].getf() as i32 as u32),
                's' => match &args[j] {
                    Atom::S(s) => put_string(&mut data, s),
                    _ => {
                        cx.error(&format!("oscformat: expected symbol for argument {}", j + 1));
                        return;
                    }
                },
                'b' => {
                    let mut size = match &args[j] {
                        Atom::F(f) if *f >= 0.0 => *f as usize,
                        _ => usize::MAX,
                    };
                    size = size.min(args.len() - j - 1);
                    put_int(&mut data, size as u32);
                    for k in 0..size {
                        data.push(Atom::F(match &args[j + 1 + k] {
                            Atom::F(f) => *f,
                            Atom::S(s) => s.bytes().next().unwrap_or(0) as f32,
                            Atom::P(_) => 0.0,
                        }));
                    }
                    while data.len() % 4 != 0 {
                        data.push(Atom::F(0.0));
                    }
                    j += size;
                }
                _ => put_int(&mut data, args[j].getf().to_bits()),
            }
            j += 1;
        }
        let mut out = vec![];
        put_string(&mut out, &self.path);
        put_string(&mut out, &types);
        out.extend(data);
        cx.outlist(0, out);
    }
}

struct OscParse;
/// OSC packets (bundles unpacked) as (address, arguments).
pub fn parse_osc(b: &[u8], out: &mut Vec<(String, Vec<Atom>)>) {
    fn get_str(b: &[u8], pos: &mut usize) -> Option<String> {
        let start = *pos;
        let end = start + b.get(start..)?.iter().position(|&c| c == 0)?;
        let s = String::from_utf8_lossy(&b[start..end]).to_string();
        *pos = (end + 4) & !3;
        Some(s)
    }
    fn get_u32(b: &[u8], pos: &mut usize) -> Option<u32> {
        let v = u32::from_be_bytes(b.get(*pos..*pos + 4)?.try_into().ok()?);
        *pos += 4;
        Some(v)
    }
    let mut pos = 0;
    if b.starts_with(b"#bundle\0") {
        pos = 16;
        while pos + 4 <= b.len() {
            let Some(n) = get_u32(b, &mut pos) else { return };
            let end = (pos + n as usize).min(b.len());
            parse_osc(&b[pos..end], out);
            pos = end;
        }
        return;
    }
    let Some(path) = get_str(b, &mut pos) else { return };
    let mut msg: Vec<Atom> = vec![];
    let types = if pos < b.len() { get_str(b, &mut pos).unwrap_or_default() } else { String::new() };
    for t in types.chars().skip(1) {
        match t {
            'f' => match get_u32(b, &mut pos) {
                Some(v) => msg.push(Atom::F(f32::from_bits(v))),
                None => break,
            },
            'i' => match get_u32(b, &mut pos) {
                Some(v) => msg.push(Atom::F(v as i32 as f32)),
                None => break,
            },
            'd' => {
                let Some(hi) = get_u32(b, &mut pos) else { break };
                let Some(lo) = get_u32(b, &mut pos) else { break };
                msg.push(Atom::F(f64::from_bits(((hi as u64) << 32) | lo as u64) as f32));
            }
            'h' | 't' => {
                pos += 8;
                msg.push(Atom::F(0.0));
            }
            's' | 'S' => match get_str(b, &mut pos) {
                Some(s) => msg.push(Atom::S(sym(&s))),
                None => break,
            },
            'c' => match get_u32(b, &mut pos) {
                Some(v) => msg.push(Atom::S(sym(&char::from_u32(v).unwrap_or('?').to_string()))),
                None => break,
            },
            'b' => {
                let Some(n) = get_u32(b, &mut pos) else { break };
                let n = n as usize;
                msg.push(Atom::F(n as f32));
                for k in 0..n {
                    msg.push(Atom::F(*b.get(pos + k).unwrap_or(&0) as f32));
                }
                pos += (n + 3) & !3;
            }
            'T' => msg.push(Atom::F(1.0)),
            'F' | 'N' => msg.push(Atom::F(0.0)),
            'I' => msg.push(Atom::F(1e30)),
            _ => {}
        }
    }
    out.push((path, msg));
}

/// [oscparse]'s output: the address split at '/', numeric parts as floats, then the arguments.
fn osc_atoms(path: &str, args: Vec<Atom>) -> Vec<Atom> {
    let mut msg: Vec<Atom> = path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| match s.parse::<f32>() {
            Ok(f) if !s.contains(|c: char| c.is_alphabetic()) => Atom::F(f),
            _ => Atom::S(sym(s)),
        })
        .collect();
    msg.extend(args);
    msg
}

/// One OSC message as monitor text: "/addr arg arg".
pub fn osc_line(path: &str, args: &[Atom]) -> String {
    let mut t = path.to_string();
    for a in args {
        t.push(' ');
        t.push_str(&a.to_string());
    }
    t
}
impl Obj for OscParse {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let bytes: Vec<u8> = m.to_list().iter().map(|a| a.getf() as i64 as u8).collect();
        let mut msgs = vec![];
        parse_osc(&bytes, &mut msgs);
        for (path, args) in msgs {
            if cx.w.ctl_log.is_some() {
                cx.w.ctl_push("OSC", osc_line(&path, &args));
            }
            cx.outlist(0, osc_atoms(&path, args));
        }
    }
}

// ------------------------------------------------------------------ FUDI

struct FudiFormat {
    unterminated: bool,
}
impl Obj for FudiFormat {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let mut text = crate::objects::net::fudi(m);
        if self.unterminated {
            text.truncate(text.trim_end_matches(['\n', ';']).len());
        }
        cx.outlist(0, text.bytes().map(|b| Atom::F(b as f32)).collect());
    }
}

struct FudiParse;
impl Obj for FudiParse {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let bytes: Vec<u8> = m.to_list().iter().map(|a| a.getf() as i64 as u8).collect();
        let text = String::from_utf8_lossy(&bytes);
        for rec in split_semis(&parse_text(&text)) {
            let atoms = expand(&rec, &[]);
            if !atoms.is_empty() {
                cx.out(0, Msg::from_atoms(atoms));
            }
        }
    }
}

// ------------------------------------------------------------------ FFT (block size 64)

struct Fft {
    inverse: bool,
    real: bool,
}
impl Obj for Fft {
    fn ninlets(&self) -> usize {
        if self.real && !self.inverse {
            1
        } else {
            2
        }
    }
    fn noutlets(&self) -> usize {
        if self.real && self.inverse {
            1
        } else {
            2
        }
    }
    fn sig_inlets(&self) -> usize {
        self.ninlets()
    }
    fn sig_outlets(&self) -> usize {
        self.noutlets()
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let (re, im): (Vec<f64>, Vec<f64>) = if self.real && self.inverse {
            // rifft~: input is the lower half of the spectrum (bins 0..n/2), mirror it
            let mut re = vec![0.0; n];
            let mut im = vec![0.0; n];
            for k in 0..=n / 2 {
                re[k] = ins[k] as f64;
                im[k] = if k == 0 || k == n / 2 { 0.0 } else { ins[n + k] as f64 };
            }
            for k in n / 2 + 1..n {
                re[k] = re[n - k];
                im[k] = -im[n - k];
            }
            (re, im)
        } else if self.real {
            (ins[..n].iter().map(|x| *x as f64).collect(), vec![0.0; n])
        } else {
            (ins[..n].iter().map(|x| *x as f64).collect(), ins[n..2 * n].iter().map(|x| *x as f64).collect())
        };
        let sign = if self.inverse { 1.0 } else { -1.0 };
        let mut ore = vec![0.0f64; n];
        let mut oim = vec![0.0f64; n];
        for k in 0..n {
            let (mut sr, mut si) = (0.0, 0.0);
            for t in 0..n {
                let a = sign * std::f64::consts::TAU * (k * t % n) as f64 / n as f64;
                let (s, c) = a.sin_cos();
                sr += re[t] * c - im[t] * s;
                si += re[t] * s + im[t] * c;
            }
            ore[k] = sr;
            oim[k] = si;
        }
        if self.real && !self.inverse {
            // Pd's rfft~ outputs only the lower half; the upper bins are zero
            for k in 0..n {
                outs[k] = if k <= n / 2 { ore[k] as f32 } else { 0.0 };
                outs[n + k] = if k < n / 2 && k > 0 { oim[k] as f32 } else { 0.0 };
            }
        } else if self.real {
            for k in 0..n {
                outs[k] = ore[k] as f32;
            }
        } else {
            for k in 0..n {
                outs[k] = ore[k] as f32;
                outs[n + k] = oim[k] as f32;
            }
        }
    }
}

struct LrShift {
    n: i64,
}
impl Obj for LrShift {
    fn mc(&self) -> Mc {
        Mc::Wrap
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], _: &mut DspCx) {
        let n = ins.len() as i64;
        for i in 0..n {
            let j = i + self.n;
            outs[i as usize] = if j >= 0 && j < n { ins[j as usize] } else { 0.0 };
        }
    }
}

/// [savestate]: lets an abstraction store a list in its parent patch (see Engine::statesavers).
struct SaveState;
impl Obj for SaveState {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if !matches!(&*m.sel, "list" | "float" | "symbol" | "bang") {
            cx.error(&format!("savestate: no method for '{}'", m.sel));
            return;
        }
        match cx.w.savestate_buf.as_mut() {
            Some(b) => b.push(m.to_list()),
            None => cx.error("savestate: ignoring message sent when not saving parent"),
        }
    }
}
