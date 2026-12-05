//! Patching helpers beyond plain cords, as in Pd 0.51+ ("intelligent patching"):
//!
//! - Shift held when a cord is let go: it's made and the cord stays on the pointer, for
//!   more connections from the same outlet.
//! - Several boxes selected: a cord from one of them into a box outside the selection
//!   comes from every selected box (fan in); a cord from outside into one of them goes
//!   into every selected box (fan out).
//! - Exactly two boxes selected, Shift held, a cord from one into the other: outlets and
//!   inlets are connected in parallel (outlet n+i -> inlet k+i) as far as both go.
//! - Inserting a box into a cord: drop a box with no cords onto a cord, or right-click the
//!   cord and choose Insert object.  The box is wired in by its first inlet and outlet of
//!   the cord's type (signal or control).

use super::*;

impl Gui {
    fn out_is_sig(&self, e: &Engine, i: usize, o: usize) -> Option<bool> {
        self.cv().boxes.get(i)?.inst.outs.get(o).map(|&(id, k)| e.is_sig_out(id, k))
    }

    fn in_is_sig(&self, e: &Engine, i: usize, k: usize) -> Option<bool> {
        self.cv().boxes.get(i)?.inst.ins.get(k).map(|&(id, n)| e.is_sig_in(id, n))
    }

    /// Box `b`'s inlet and outlet to wire it into a cord of type `sig`: the first of the
    /// same type (for a control cord, inlet 0 if no inlet is control only).
    fn insert_ports(&self, e: &Engine, b: usize, sig: bool) -> Option<(usize, usize)> {
        let bx = self.cv().boxes.get(b)?;
        let (nin, nout) = (bx.inst.ins.len(), bx.inst.outs.len());
        let inlet = (0..nin).find(|&k| self.in_is_sig(e, b, k) == Some(sig)).or_else(|| (!sig && nin > 0).then_some(0))?;
        let outlet = (0..nout).find(|&k| self.out_is_sig(e, b, k) == Some(sig))?;
        Some((inlet, outlet))
    }

    /// Can box `b` go into cord `cn`?
    pub(super) fn can_insert(&self, e: &Engine, b: usize, cn: Conn) -> bool {
        if b == cn.0 || b == cn.2 {
            return false;
        }
        let Some(sig) = self.out_is_sig(e, cn.0, cn.1) else { return false };
        self.insert_ports(e, b, sig).is_some()
    }

    /// Put box `b` into cord `cn`: source -> b -> destination.  False (and nothing
    /// changed) if it can't.
    pub(super) fn insert_on_cord(&mut self, e: &mut Engine, b: usize, cn: Conn) -> bool {
        if !self.can_insert(e, b, cn) {
            return false;
        }
        let sig = self.out_is_sig(e, cn.0, cn.1).unwrap_or(false);
        let Some((inlet, outlet)) = self.insert_ports(e, b, sig) else { return false };
        let c = cvm(&mut self.docs, self.cur);
        let Some(k) = c.conns.iter().position(|&x| x == cn) else { return false };
        c.disconnect(e, k);
        let a = c.connect(e, (cn.0, cn.1, b, inlet));
        let d = c.connect(e, (b, outlet, cn.2, cn.3));
        if !(a && d) {
            // undo what was made, put the cord back
            for x in [(cn.0, cn.1, b, inlet), (b, outlet, cn.2, cn.3)] {
                if let Some(k) = c.conns.iter().position(|&y| y == x) {
                    c.disconnect(e, k);
                }
            }
            c.connect(e, cn);
            return false;
        }
        self.docs[self.cur].dirty = true;
        true
    }

    /// The cord a box being dragged would go into: box `b` alone, with no cords of its
    /// own, lying across a cord it can go into.
    pub(super) fn insert_target(&self, e: &Engine, b: usize) -> Option<usize> {
        let c = self.cv();
        if c.conns.iter().any(|cn| cn.0 == b || cn.2 == b) {
            return None;
        }
        let g = self.geo(c, b, e)?;
        let inside = |x: f32, y: f32| x >= g.x as f32 && x <= (g.x + g.w) as f32 && y >= g.y as f32 && y <= (g.y + g.h) as f32;
        for (k, &cn) in c.conns.iter().enumerate() {
            if cn.0 == b || cn.2 == b {
                continue;
            }
            // the cord's straight line (a routed cord would bend away from the box)
            let (Some(gs), Some(gd)) = (self.geo(c, cn.0, e), self.geo(c, cn.2, e)) else { continue };
            let a = (gs.io_x(cn.1, gs.nout) + IOW / 2, gs.y + gs.h);
            let z = (gd.io_x(cn.3, gd.nin) + IOW / 2, gd.y);
            let len = ((z.0 - a.0).abs().max((z.1 - a.1).abs())).max(1);
            let crosses = (0..=len).step_by(2).any(|s| {
                let t = s as f32 / len as f32;
                inside(a.0 as f32 + (z.0 - a.0) as f32 * t, a.1 as f32 + (z.1 - a.1) as f32 * t)
            });
            if crosses && self.can_insert(e, b, cn) {
                return Some(k);
            }
        }
        None
    }

    /// A cord let go on inlet `k` of `dst`: make it, plus the extra connections the
    /// selection and Shift call for.  True if the cord should stay on the pointer.
    pub(super) fn connect_many(&mut self, e: &mut Engine, src: usize, outlet: usize, dst: usize, k: usize) -> bool {
        let sel = self.sel.clone();
        let multi = sel.len() > 1;
        let (src_in, dst_in) = (sel.contains(&src), sel.contains(&dst));
        let mut made = vec![];
        if self.shift && sel.len() == 2 && src_in && dst_in {
            // parallel: outlet n+i -> inlet k+i
            let (nout, nin) = {
                let c = self.cv();
                (c.boxes[src].inst.outs.len(), c.boxes[dst].inst.ins.len())
            };
            let n = (nout - outlet.min(nout)).min(nin - k.min(nin));
            for i in 0..n {
                made.push((src, outlet + i, dst, k + i));
            }
        } else if multi && src_in && !dst_in {
            // fan in: the same outlet of every selected box
            for &s in &sel {
                if self.cv().boxes.get(s).is_some_and(|b| b.inst.outs.len() > outlet) {
                    made.push((s, outlet, dst, k));
                }
            }
        } else if multi && !src_in && dst_in {
            // fan out: into the same inlet of every selected box
            for &t in &sel {
                if self.cv().boxes.get(t).is_some_and(|b| b.inst.ins.len() > k) {
                    made.push((src, outlet, t, k));
                }
            }
        } else {
            made.push((src, outlet, dst, k));
        }
        let c = cvm(&mut self.docs, self.cur);
        let mut any = false;
        for cn in made {
            any |= c.connect(e, cn);
        }
        if any {
            self.docs[self.cur].dirty = true;
        }
        // Shift (outside the parallel case): keep the cord for more connections
        self.shift && !(sel.len() == 2 && src_in && dst_in)
    }

    /// Right-click Insert object on cord `k`: a new object box on the cord, being typed;
    /// it's wired in once its text is done.
    pub(super) fn insert_new_on_cord(&mut self, e: &mut Engine, k: usize) {
        self.finish_edit(e);
        let c = self.cv();
        let Some(&cn) = c.conns.get(k) else { return };
        let paths = self.cord_paths(c, e);
        let Some(path) = paths.get(k) else { return };
        // the middle of the cord's length
        let segs: Vec<f32> = path.windows(2).map(|w| (((w[1].0 - w[0].0).pow(2) + (w[1].1 - w[0].1).pow(2)) as f32).sqrt()).collect();
        let total: f32 = segs.iter().sum();
        let mut left = total / 2.0;
        let mut mid = path.first().copied().unwrap_or((0, 0));
        for (w, l) in path.windows(2).zip(&segs) {
            if left <= *l {
                let t = if *l > 0.0 { left / l } else { 0.0 };
                mid = (w[0].0 + ((w[1].0 - w[0].0) as f32 * t) as i32, w[0].1 + ((w[1].1 - w[0].1) as f32 * t) as i32);
                break;
            }
            left -= l;
        }
        self.edit = true;
        let (x, y) = (mid.0 - 4, mid.1 - LH / 2);
        let i = cvm(&mut self.docs, self.cur).add_box(e, BoxD::new(Kind::Obj, x, y, ""));
        self.docs[self.cur].dirty = true;
        self.sel = vec![i];
        self.sel_conn = None;
        self.autopatch = None;
        self.te = Some(TextEdit { idx: i, text: vec![], cur: 0, fresh: true, anchor: None });
        self.insert_into = Some(cn);
    }
}
