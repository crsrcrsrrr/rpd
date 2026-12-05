//! [clone]: N copies of an abstraction, flattened like subpatches.
//! Each clone inlet is a router object with one outlet per instance; each clone outlet
//! is a merger object (control messages get the instance number prepended, signals sum).

use super::*;
use crate::patch::{find_abstraction_by_canvas, load_abstraction};
use std::path::PathBuf;

struct CloneIn {
    n: usize,
    sig: bool,
    cur: usize,
    /// -d / -di: channel k of a multichannel input goes to instance k (wrapping).
    distribute: bool,
}
impl CloneIn {
    fn nsig_out(&self) -> usize {
        match (self.sig, self.distribute) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => self.n,
        }
    }
}
impl Obj for CloneIn {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        self.n + self.nsig_out()
    }
    fn sig_inlets(&self) -> usize {
        self.sig as usize
    }
    fn sig_outlets(&self) -> usize {
        self.nsig_out()
    }
    fn mc(&self) -> Mc {
        Mc::Custom
    }
    fn out_chans(&self, ins: &[usize], _: &World) -> Vec<usize> {
        if self.distribute {
            vec![1; self.n]
        } else {
            vec![ins.first().copied().unwrap_or(1); self.nsig_out()]
        }
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let base = self.nsig_out();
        let l = m.to_list();
        match l.first() {
            Some(Atom::F(f)) => {
                let k = *f as i64;
                if k >= 0 && (k as usize) < self.n {
                    self.cur = k as usize;
                    cx.out(base + k as usize, Msg::from_atoms(l[1..].to_vec()));
                }
            }
            Some(Atom::S(s)) => match &**s {
                "next" => {
                    self.cur = (self.cur + 1) % self.n.max(1);
                    cx.out(base + self.cur, Msg::from_atoms(l[1..].to_vec()));
                }
                "this" => cx.out(base + self.cur, Msg::from_atoms(l[1..].to_vec())),
                "set" => self.cur = (l.get(1).map(|a| a.getf()).unwrap_or(0.0).max(0.0) as usize).min(self.n.saturating_sub(1)),
                "all" => {
                    for k in 0..self.n {
                        cx.out(base + k, Msg::from_atoms(l[1..].to_vec()));
                    }
                }
                "vis" | "resize" => {}
                _ => cx.error("clone: no instance number in message"),
            },
            Some(Atom::P(_)) => {}
            None => {}
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        if self.distribute {
            let (n, nch) = (cx.n, cx.ich[0]);
            for k in 0..self.n {
                let c = k % nch;
                outs[k * n..(k + 1) * n].copy_from_slice(&ins[c * n..(c + 1) * n]);
            }
        } else {
            outs.copy_from_slice(ins);
        }
    }
}

struct CloneOut {
    n: usize,
    start: usize,
    sig: bool,
    /// -d / -do: instance outputs packed into one multichannel signal instead of summed.
    pack: bool,
}
impl Obj for CloneOut {
    fn ninlets(&self) -> usize {
        self.n
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn sig_inlets(&self) -> usize {
        match (self.sig, self.pack) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => self.n,
        }
    }
    fn sig_outlets(&self) -> usize {
        self.sig as usize
    }
    fn mc(&self) -> Mc {
        if self.pack {
            Mc::Custom
        } else {
            Mc::Wrap
        }
    }
    /// Packed: the first instance's channel count, times the number of instances.
    fn out_chans(&self, ins: &[usize], _: &World) -> Vec<usize> {
        vec![ins.first().copied().unwrap_or(1) * self.n]
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let mut l = vec![Atom::F((inlet + self.start) as f32)];
        l.extend(m.to_list());
        cx.outlist(0, l);
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        if !self.pack {
            outs.copy_from_slice(&ins[..outs.len()]);
            return;
        }
        // instance k's channels go to k*per..; extra channels dropped, missing ones silent
        let n = cx.n;
        let per = cx.ich[0];
        let mut at = 0;
        for k in 0..self.n {
            let c = cx.ich[k];
            let take = c.min(per) * n;
            let o = k * per * n;
            outs[o..o + take].copy_from_slice(&ins[at..at + take]);
            outs[o + take..o + per * n].fill(0.0);
            at += c * n;
        }
    }
}

pub fn create_clone(e: &mut Engine, canvas: CanvasId, args: &[Atom], paths: &[PathBuf], depth: usize) -> Result<(Vec<ObjId>, Vec<ObjId>, Vec<CanvasId>), String> {
    let mut i = 0;
    let mut start = 0usize;
    let mut prepend = true;
    let (mut distribute, mut pack) = (false, false);
    while let Some(Atom::S(s)) = args.get(i) {
        match &**s {
            "-s" => {
                start = argf(args, i + 1, 0.0).max(0.0) as usize;
                i += 2;
            }
            "-x" => {
                prepend = false;
                i += 1;
            }
            "-d" | "-di" | "-do" => {
                distribute |= &**s != "-do";
                pack |= &**s != "-di";
                i += 1;
            }
            _ => break,
        }
    }
    // both [clone name N] and [clone N name] are accepted
    let (name, n) = match (args.get(i), args.get(i + 1)) {
        (Some(Atom::F(f)), Some(Atom::S(s))) => (s.clone(), *f),
        (Some(Atom::S(s)), n) => (s.clone(), n.map(|a| a.getf()).unwrap_or(1.0)),
        _ => return Err("no abstraction name".into()),
    };
    let n = n.max(1.0) as usize;
    let rest = &args[(i + 2).min(args.len())..];
    let path = find_abstraction_by_canvas(e, canvas, &name, paths).ok_or_else(|| format!("{}: abstraction not found", name))?;
    let mut insts = vec![];
    let mut inst_canvases = vec![];
    for k in 0..n {
        let mut a = vec![];
        if prepend {
            a.push(Atom::F((start + k) as f32));
        }
        a.extend_from_slice(rest);
        let (c, ins, outs) = load_abstraction(e, canvas, &path, &a, depth)?;
        insts.push((ins, outs));
        inst_canvases.push(c);
    }
    let (ins0, outs0) = insts[0].clone();
    let mut box_ins = vec![];
    for (j, &proto) in ins0.iter().enumerate() {
        let sig = e.name(proto) == "inlet~";
        let ci = CloneIn { n, sig, cur: 0, distribute };
        let nsig = ci.nsig_out();
        let id = e.add(canvas, sym("clone-in"), Box::new(ci));
        for (k, (ins, _)) in insts.iter().enumerate() {
            if let Some(&target) = ins.get(j) {
                if sig {
                    e.connect(id, if distribute { k } else { 0 }, target, 0)?;
                }
                e.connect(id, nsig + k, target, 0).ok();
            }
        }
        box_ins.push(id);
    }
    let mut box_outs = vec![];
    for (j, &proto) in outs0.iter().enumerate() {
        let sig = e.name(proto) == "outlet~";
        let id = e.add(canvas, sym("clone-out"), Box::new(CloneOut { n, start, sig, pack }));
        for (k, (_, outs)) in insts.iter().enumerate() {
            if let Some(&src) = outs.get(j) {
                e.connect(src, 0, id, if sig && !pack { 0 } else { k })?;
            }
        }
        box_outs.push(id);
    }
    Ok((box_ins, box_outs, inst_canvases))
}
