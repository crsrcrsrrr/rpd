//! Filters, ported from Pd's d_filter.c / d_osc.c.

use super::sig::{sl, slm};
use super::*;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("lop~", |a, _| ok(Lop { init: argf(a, 0, 0.0), last: 0.0 }));
    r.insert("hip~", |a, _| ok(Hip { hz: argf(a, 0, 0.0).max(0.0), coef: 1.0, last: 0.0, sr: 44100.0 }));
    r.insert("bp~", |a, _| {
        let mut b = Bp { f: argf(a, 0, 0.0), q: argf(a, 1, 0.0), sr: 44100.0, c1: 0.0, c2: 0.0, gain: 0.0, last: 0.0, prev: 0.0 };
        b.coef();
        ok(b)
    });
    r.insert("vcf~", |a, _| ok(Vcf { q: argf(a, 0, 0.0).max(0.0), re: 0.0, im: 0.0 }));
    r.insert("biquad~", |a, _| {
        let mut b = Biquad { c: [0.0; 5], last: 0.0, prev: 0.0 };
        b.set(a);
        ok(b)
    });
    r.insert("rpole~", |a, _| ok(Raw1 { kind: 0, init: argf(a, 0, 0.0), last: 0.0 }));
    r.insert("rzero~", |a, _| ok(Raw1 { kind: 1, init: argf(a, 0, 0.0), last: 0.0 }));
    r.insert("rzero_rev~", |a, _| ok(Raw1 { kind: 2, init: argf(a, 0, 0.0), last: 0.0 }));
    r.insert("cpole~", |a, _| ok(Raw2 { kind: 0, init: [argf(a, 0, 0.0), argf(a, 1, 0.0)], last: (0.0, 0.0) }));
    r.insert("czero~", |a, _| ok(Raw2 { kind: 1, init: [argf(a, 0, 0.0), argf(a, 1, 0.0)], last: (0.0, 0.0) }));
    r.insert("czero_rev~", |a, _| ok(Raw2 { kind: 2, init: [argf(a, 0, 0.0), argf(a, 1, 0.0)], last: (0.0, 0.0) }));
    r.insert("slop~", |_, _| ok(Slop { last: 0.0 }));
}

fn bigorsmall(f: f32) -> bool {
    !f.is_normal() && f != 0.0 || f.abs() > 1e30
}
fn flush(f: f32) -> f32 {
    if bigorsmall(f) {
        0.0
    } else {
        f
    }
}

struct Lop {
    init: f32,
    last: f32,
}
impl Obj for Lop {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        2
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn sig_init(&self, i: usize) -> f32 {
        if i == 1 {
            self.init
        } else {
            0.0
        }
    }
    fn msg(&mut self, _: usize, m: &Msg, _: &mut Cx) {
        if m.is("clear") {
            self.last = 0.0;
        } else if m.is("set") {
            self.last = m.arg_f(0);
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let conv = ((2.0 * 3.14159) / cx.w.sr) as f32;
        let (x, hz) = (sl(ins, 0, n), sl(ins, 1, n));
        let mut last = self.last;
        for i in 0..n {
            let coef = (hz[i] * conv).clamp(0.0, 1.0);
            last = coef * x[i] + (1.0 - coef) * last;
            outs[i] = last;
        }
        self.last = flush(last);
    }
}

struct Hip {
    hz: f32,
    coef: f32,
    last: f32,
    sr: f32,
}
impl Hip {
    fn update(&mut self) {
        self.coef = (1.0 - self.hz * (2.0 * 3.14159) / self.sr).clamp(0.0, 1.0);
    }
}
impl Obj for Hip {
    fn ninlets(&self) -> usize {
        2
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
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) {
        if inlet == 1 {
            self.hz = m.arg_f(0).max(0.0);
            self.update();
        } else if m.is("clear") {
            self.last = 0.0;
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.sr = w.sr as f32;
        self.update();
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], _: &mut DspCx) {
        let coef = self.coef;
        if coef < 1.0 {
            let normal = 0.5 * (1.0 + coef);
            let mut last = self.last;
            for (o, x) in outs.iter_mut().zip(ins) {
                let new = x + coef * last;
                *o = normal * (new - last);
                last = new;
            }
            self.last = flush(last);
        } else {
            outs.copy_from_slice(ins);
            self.last = 0.0;
        }
    }
}

struct Bp {
    f: f32,
    q: f32,
    sr: f32,
    c1: f32,
    c2: f32,
    gain: f32,
    last: f32,
    prev: f32,
}
fn qcos(f: f32) -> f32 {
    if f >= -(0.5 * 3.14159) && f <= 0.5 * 3.14159 {
        let g = f * f;
        ((g * g * g * (-1.0 / 720.0) + g * g * (1.0 / 24.0)) - g * 0.5) + 1.0
    } else {
        0.0
    }
}
impl Bp {
    fn coef(&mut self) {
        let mut f = self.f;
        if f < 0.001 {
            f = 10.0;
        }
        let q = self.q.max(0.0);
        let omega = f * (2.0 * 3.14159) / self.sr;
        let mut oneminusr = if q < 0.001 { 1.0 } else { omega / q };
        if oneminusr > 1.0 {
            oneminusr = 1.0;
        }
        let r = 1.0 - oneminusr;
        self.c1 = 2.0 * qcos(omega) * r;
        self.c2 = -r * r;
        self.gain = 2.0 * oneminusr * (oneminusr + r * omega);
    }
}
impl Obj for Bp {
    fn ninlets(&self) -> usize {
        3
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
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) {
        match inlet {
            1 => {
                self.f = m.arg_f(0);
                self.coef();
            }
            2 => {
                self.q = m.arg_f(0);
                self.coef();
            }
            _ => {
                if m.is("clear") {
                    self.last = 0.0;
                    self.prev = 0.0;
                }
            }
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.sr = w.sr as f32;
        self.coef();
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], _: &mut DspCx) {
        let (mut last, mut prev) = (self.last, self.prev);
        for (o, x) in outs.iter_mut().zip(ins) {
            let out = x + self.c1 * last + self.c2 * prev;
            *o = self.gain * out;
            prev = last;
            last = out;
        }
        self.last = flush(last);
        self.prev = flush(prev);
    }
}

struct Vcf {
    q: f32,
    re: f32,
    im: f32,
}
impl Obj for Vcf {
    fn ninlets(&self) -> usize {
        3
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn sig_inlets(&self) -> usize {
        2
    }
    fn sig_outlets(&self) -> usize {
        2
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) {
        if inlet == 2 {
            self.q = m.arg_f(0).clamp(0.0, 1e18);
        } else if m.is("clear") {
            self.re = 0.0;
            self.im = 0.0;
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let isr = 6.28318f32 / cx.w.sr as f32;
        let q = self.q;
        let qinv = if q > 0.0 { 1.0 / q } else { 0.0 };
        let ampcorrect = 2.0 - 2.0 / (q + 2.0);
        let (mut re, mut im) = (self.re, self.im);
        for i in 0..n {
            let x = ins[i];
            let cf = (ins[n + i] * isr).max(0.0);
            let mut r = if qinv > 0.0 { 1.0 - cf * qinv } else { 0.0 };
            if r < 0.0 {
                r = 0.0;
            }
            let oneminusr = 1.0 - r;
            let cfindx = cf * (super::sig::COSTABSIZE as f32 / 6.28318f32);
            let t = super::sig::costab();
            let ip = (cfindx as f64).floor();
            let frac = (cfindx as f64 - ip) as f32;
            let mask = super::sig::COSTABSIZE as i64 - 1;
            let ti = ip as i64 & mask;
            let (f1, f2) = (t[ti as usize], t[ti as usize + 1]);
            let coefr = r * (f1 + frac * (f2 - f1));
            let si = ((ti - super::sig::COSTABSIZE as i64 / 4) & mask) as usize;
            let (f1, f2) = (t[si], t[si + 1]);
            let coefi = r * (f1 + frac * (f2 - f1));
            let re2 = re;
            re = ampcorrect * oneminusr * x + coefr * re2 - coefi * im;
            im = coefi * re2 + coefr * im;
            outs[i] = re;
            outs[n + i] = im;
        }
        self.re = flush(re);
        self.im = flush(im);
    }
}

struct Biquad {
    c: [f32; 5],
    last: f32,
    prev: f32,
}
impl Biquad {
    fn set(&mut self, a: &[Atom]) {
        let mut c = [0.0f32; 5];
        for (i, v) in c.iter_mut().enumerate() {
            *v = argf(a, i, 0.0);
        }
        let (fb1, fb2) = (c[0], c[1]);
        let disc = fb1 * fb1 + 4.0 * fb2;
        let stable = if disc < 0.0 { fb2 >= -1.0 } else { fb2 <= 1.0 && fb1 <= 2.0 - fb2 && fb1 >= fb2 - 2.0 };
        if !stable {
            c[0] = 0.0;
            c[1] = 0.0;
        }
        self.c = c;
    }
}
impl Obj for Biquad {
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
    fn msg(&mut self, _: usize, m: &Msg, _: &mut Cx) {
        match &*m.sel {
            "list" => self.set(&m.args),
            "set" => {
                self.last = m.arg_f(0);
                self.prev = m.arg_f(1);
            }
            "clear" => {
                self.last = 0.0;
                self.prev = 0.0;
            }
            _ => {}
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], _: &mut DspCx) {
        let [fb1, fb2, ff1, ff2, ff3] = self.c;
        let (mut last, mut prev) = (self.last, self.prev);
        for (o, x) in outs.iter_mut().zip(ins) {
            let out = flush(x + fb1 * last + fb2 * prev);
            *o = ff1 * out + ff2 * last + ff3 * prev;
            prev = last;
            last = out;
        }
        self.last = last;
        self.prev = prev;
    }
}

/// rpole~ (0), rzero~ (1), rzero_rev~ (2)
struct Raw1 {
    kind: u8,
    init: f32,
    last: f32,
}
impl Obj for Raw1 {
    fn ninlets(&self) -> usize {
        2
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        2
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn sig_init(&self, i: usize) -> f32 {
        if i == 1 {
            self.init
        } else {
            0.0
        }
    }
    fn msg(&mut self, _: usize, m: &Msg, _: &mut Cx) {
        match &*m.sel {
            "set" => self.last = m.arg_f(0),
            "clear" => self.last = 0.0,
            _ => {}
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let mut last = self.last;
        for i in 0..n {
            let (x, c) = (ins[i], ins[n + i]);
            outs[i] = match self.kind {
                0 => {
                    last = x + c * last;
                    last
                }
                1 => {
                    let o = x - c * last;
                    last = x;
                    o
                }
                _ => {
                    let o = last - c * x;
                    last = x;
                    o
                }
            };
        }
        self.last = flush(last);
    }
}

/// cpole~ (0), czero~ (1), czero_rev~ (2): inlets re, im, coef re, coef im
struct Raw2 {
    kind: u8,
    init: [f32; 2],
    last: (f32, f32),
}
impl Obj for Raw2 {
    fn ninlets(&self) -> usize {
        4
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn sig_inlets(&self) -> usize {
        4
    }
    fn sig_outlets(&self) -> usize {
        2
    }
    fn sig_init(&self, i: usize) -> f32 {
        match i {
            2 => self.init[0],
            3 => self.init[1],
            _ => 0.0,
        }
    }
    fn msg(&mut self, _: usize, m: &Msg, _: &mut Cx) {
        match &*m.sel {
            "set" => self.last = (m.arg_f(0), m.arg_f(1)),
            "clear" => self.last = (0.0, 0.0),
            _ => {}
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let (mut lr, mut li) = self.last;
        for i in 0..n {
            let (xr, xi, cr, ci) = (ins[i], ins[n + i], ins[2 * n + i], ins[3 * n + i]);
            let (or, oi) = match self.kind {
                0 => {
                    let nr = xr + lr * cr - li * ci;
                    let ni = xi + lr * ci + li * cr;
                    lr = nr;
                    li = ni;
                    (nr, ni)
                }
                1 => {
                    let o = (xr - lr * cr + li * ci, xi - lr * ci - li * cr);
                    lr = xr;
                    li = xi;
                    o
                }
                _ => {
                    let o = (lr - xr * cr - xi * ci, li - xi * cr + xr * ci);
                    lr = xr;
                    li = xi;
                    o
                }
            };
            outs[i] = or;
            outs[n + i] = oi;
        }
        self.last = (flush(lr), flush(li));
    }
}

/// [slop~] (simplified: linear one-pole with slew limits; inlets: in, freq, neg limit, neg freq, pos limit, pos freq)
struct Slop {
    last: f32,
}
impl Obj for Slop {
    fn ninlets(&self) -> usize {
        6
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        6
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, _: &mut Cx) {
        if m.is("set") {
            self.last = m.arg_f(0);
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        let conv = (std::f64::consts::TAU / cx.w.sr) as f32;
        let mut last = self.last;
        for i in 0..n {
            let x = sl(ins, 0, n)[i];
            let k = (sl(ins, 1, n)[i] * conv).clamp(0.0, 1.0);
            let nlim = sl(ins, 2, n)[i].max(0.0);
            let nk = (sl(ins, 3, n)[i] * conv).clamp(0.0, 1.0);
            let plim = sl(ins, 4, n)[i].max(0.0);
            let pk = (sl(ins, 5, n)[i] * conv).clamp(0.0, 1.0);
            let d = x - last;
            let inc = if d > plim {
                k * plim + pk * (d - plim)
            } else if d < -nlim {
                -k * nlim + nk * (d + nlim)
            } else {
                k * d
            };
            last += inc;
            slm(outs, 0, n)[i] = last;
        }
        self.last = flush(last);
    }
}
