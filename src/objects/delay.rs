//! delwrite~, delread~, delread4~ / vd~ (ported from Pd's d_delay.c).

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

const XTRA: usize = 4;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("delwrite~", |a, cx| {
        let name = args_sym(a, 0).ok_or("needs a name")?;
        if cx.w.dellines.contains_key(&name) {
            cx.w.error(&format!("delwrite~ {}: multiply defined", name));
        }
        let line = Rc::new(RefCell::new(DelLine { buf: vec![0.0; XTRA], phase: XTRA, written_tick: u64::MAX }));
        cx.w.dellines.insert(name.clone(), line.clone());
        ok(DelWrite { name, ms: argf(a, 1, 1000.0), line })
    });
    r.insert("delread~", |a, _| ok(DelRead { name: args_sym(a, 0), ms: argf(a, 1, 0.0), line: None, srms: 44.1 }));
    r.insert("delread4~", |a, _| ok(Vd { name: args_sym(a, 0), line: None }));
    r.insert("vd~", |a, _| ok(Vd { name: args_sym(a, 0), line: None }));
}

fn nsamps(l: &DelLine) -> usize {
    l.buf.len() - XTRA
}

struct DelWrite {
    name: Sym,
    ms: f32,
    line: Rc<RefCell<DelLine>>,
}
impl Obj for DelWrite {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn sig_inlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, _: &mut Cx) {
        if m.is("clear") {
            self.line.borrow_mut().buf.iter_mut().for_each(|x| *x = 0.0);
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        let mut ns = (self.ms as f64 * w.sr * 0.001) as i64;
        if ns < 1 {
            ns = 1;
        }
        ns += (-ns) & 3;
        ns += w.n as i64;
        let mut l = self.line.borrow_mut();
        if nsamps(&l) != ns as usize {
            l.buf = vec![0.0; ns as usize + XTRA];
            l.phase = XTRA;
        }
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], cx: &mut DspCx) {
        let mut l = self.line.borrow_mut();
        let ns = nsamps(&l);
        let end = ns + XTRA;
        let mut bp = l.phase;
        let mut phase = l.phase + ins.len();
        for &x in ins {
            l.buf[bp] = if x.is_finite() && x.abs() < 1e30 { x } else { 0.0 };
            bp += 1;
            if bp == end {
                for k in 0..4 {
                    l.buf[k] = l.buf[end - 4 + k];
                }
                bp = XTRA;
                phase -= ns;
            }
        }
        l.phase = phase;
        l.written_tick = cx.w.ticks;
    }
    fn free(&mut self, w: &mut World) {
        if let Some(l) = w.dellines.get(&self.name) {
            if Rc::ptr_eq(l, &self.line) {
                w.dellines.remove(&self.name);
            }
        }
    }
}

struct DelRead {
    name: Option<Sym>,
    ms: f32,
    line: Option<Rc<RefCell<DelLine>>>,
    srms: f64,
}
impl Obj for DelRead {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_outlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if let Some(f) = m.as_float() {
            self.ms = f;
        } else if m.is("set") {
            self.name = m.arg_s(0);
            self.line = self.name.as_ref().and_then(|n| cx.w.dellines.get(n).cloned());
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.srms = w.sr * 0.001;
        self.line = self.name.as_ref().and_then(|n| w.dellines.get(n).cloned());
        if self.line.is_none() {
            if let Some(n) = &self.name {
                w.error(&format!("delread~: {}: no such delwrite~", n));
            }
        }
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let Some(line) = &self.line else {
            outs.fill(0.0);
            return;
        };
        let l = line.borrow();
        let n = outs.len() as i64;
        let ns = nsamps(&l) as i64;
        if ns <= 0 {
            outs.fill(0.0);
            return;
        }
        let zerodel = if l.written_tick == cx.w.ticks { 0 } else { n };
        let mut delsamps = (0.5 + self.srms * self.ms as f64) as i64 + n - zerodel;
        if delsamps < n {
            delsamps = n;
        } else if delsamps > ns {
            delsamps = ns;
        }
        let mut phase = l.phase as i64 - delsamps;
        if phase < 0 {
            phase += ns;
        }
        let end = (ns + XTRA as i64) as usize;
        let mut bp = phase as usize;
        for o in outs.iter_mut() {
            *o = l.buf[bp];
            bp += 1;
            if bp == end {
                bp -= ns as usize;
            }
        }
    }
}

struct Vd {
    name: Option<Sym>,
    line: Option<Rc<RefCell<DelLine>>>,
}
impl Obj for Vd {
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
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("set") {
            self.name = m.arg_s(0);
            self.line = self.name.as_ref().and_then(|n| cx.w.dellines.get(n).cloned());
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.line = self.name.as_ref().and_then(|n| w.dellines.get(n).cloned());
        if self.line.is_none() {
            if let Some(n) = &self.name {
                w.error(&format!("vd~: {}: no such delwrite~", n));
            }
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let Some(line) = &self.line else {
            outs.fill(0.0);
            return;
        };
        let l = line.borrow();
        let n = outs.len();
        let ns = nsamps(&l);
        let sr = (cx.w.sr * 0.001) as f32;
        let limit = ns as f32 - n as f32;
        if limit < 0.0 {
            outs.fill(0.0);
            return;
        }
        let zerodel = if l.written_tick == cx.w.ticks { 0.0 } else { n as f32 };
        let mut fnn = n as f32 - 1.0;
        let wp = l.phase as i64;
        for (o, x) in outs.iter_mut().zip(ins) {
            let mut delsamps = sr * x - zerodel;
            if !(delsamps >= 1.00001) {
                delsamps = 1.00001;
            }
            if delsamps > limit {
                delsamps = limit;
            }
            delsamps += fnn;
            fnn -= 1.0;
            let idel = delsamps as i64;
            let frac = delsamps - idel as f32;
            let mut bp = wp - idel;
            if bp < XTRA as i64 {
                bp += ns as i64;
            }
            let bp = bp as usize;
            let d = l.buf[bp - 3];
            let c = l.buf[bp - 2];
            let b = l.buf[bp - 1];
            let a = l.buf[bp];
            let cminusb = c - b;
            *o = b + frac * (cminusb - 0.1666667 * (1.0 - frac) * ((d - a - 3.0 * cminusb) * frac + (d + 2.0 * a - 3.0 * b)));
        }
    }
}
