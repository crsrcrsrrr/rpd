//! Hover previews: resting the pointer on a box for a moment shows a card beside it: a
//! thumbnail of the contents for subpatches and abstractions, otherwise the box's text,
//! its inlets/outlets (~ signal, • control), cords in and out and current value.

use super::*;

pub const DELAY: Duration = Duration::from_millis(400);
const THUMB_W: f32 = 260.0;
const THUMB_H: f32 = 170.0;
const PAD: i32 = 8;
const CARD_BG: Color = rgb(20, 20, 20);

/// What the pointer rests on: view path, box index, since when.
#[derive(Clone, PartialEq)]
pub struct Hover {
    pub view: Vec<usize>,
    pub idx: usize,
    pub since: Instant,
}

impl Gui {
    /// Called on pointer motion without a drag: start or keep the hover timer.
    pub(super) fn track_hover(&mut self, e: &Engine, hit: Option<usize>) {
        // a [term] or a piece view shows itself: no card over it
        let hit = hit.filter(|&i| !self.cv().boxes.get(i).is_some_and(|b| super::term::is_term(b) || Self::is_piece(e, b)));
        let view = self.docs[self.cur].view.clone();
        match (hit, &self.hover) {
            (Some(i), Some(h)) if h.idx == i && h.view == view => {}
            (Some(i), _) => self.hover = Some(Hover { view, idx: i, since: Instant::now() }),
            (None, _) => self.hover = None,
        }
    }

    /// Is a card due (for the redraw signature)?
    pub(super) fn hover_ready(&self) -> bool {
        self.previews_on && self.hover.as_ref().map(|h| h.since.elapsed() >= DELAY).unwrap_or(false)
    }

    pub(super) fn draw_hover(&mut self, e: &Engine) {
        if !self.hover_ready() || !matches!(self.drag, Drag::None) || self.te.is_some() || self.prompt.is_some() {
            return;
        }
        let h = self.hover.clone().unwrap();
        if h.view != self.docs[self.cur].view {
            return;
        }
        let docs = std::mem::take(&mut self.docs);
        {
            let c = {
                let d = &docs[self.cur];
                let mut c = &d.root;
                for &i in &d.view {
                    c = c.boxes[i].sub.as_deref().unwrap();
                }
                c
            };
            if let Some(b) = c.boxes.get(h.idx) {
                let preview = match (&b.sub, b.kind) {
                    (Some(sub), Kind::Obj) | (Some(sub), Kind::Sub) if b.kind == Kind::Obj || b.text.starts_with("pd") => Some(sub),
                    _ => None,
                };
                match preview {
                    Some(sub) => self.thumb_card(e, b, sub),
                    None => self.info_card(e, c, h.idx),
                }
            }
        }
        self.docs = docs;
    }

    /// Where a card of size w x h goes: below-right of the pointer, kept on screen.
    fn card_pos(&self, w: i32, h: i32) -> (i32, i32) {
        let (mx, my) = self.mouse;
        let mut x = mx + 16;
        let mut y = my + 18;
        if x + w > self.fb.w - 4 {
            x = (mx - 16 - w).max(4);
        }
        let bottom = self.fb.h - self.con_h() - 4;
        if y + h > bottom {
            y = (my - 12 - h).max(self.top() + 4);
        }
        (x, y)
    }

    fn card(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.fb.fill_alpha(x + 3, y + 3, w, h, rgb(0, 0, 0), 0.5);
        self.fb.fill(x, y, w, h, CARD_BG);
        self.fb.rect(x, y, w, h, BAR_LINE, 1);
    }

    /// A subpatch or abstraction: its title and a scaled-down drawing of its boxes and cords.
    fn thumb_card(&mut self, e: &Engine, b: &BoxD, sub: &CanvasD) {
        let geos: Vec<Option<Geo>> = (0..sub.boxes.len()).map(|j| self.geo(sub, j, e)).collect();
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for g in geos.iter().flatten() {
            x0 = x0.min(g.x);
            y0 = y0.min(g.y);
            x1 = x1.max(g.x + g.w);
            y1 = y1.max(g.y + g.h);
        }
        let title = format!("{}  ({} boxes)", b.text, sub.boxes.len());
        let tw = title.chars().count() as i32 * CW + 2 * PAD;
        let empty = x0 > x1;
        let (bw, bh) = if empty { (1, 1) } else { ((x1 - x0).max(1), (y1 - y0).max(1)) };
        let s = (THUMB_W / bw as f32).min(THUMB_H / bh as f32).min(1.0);
        let (iw, ih) = if empty { (120, 20) } else { ((bw as f32 * s).ceil() as i32, (bh as f32 * s).ceil() as i32) };
        let w = (iw + 2 * PAD).max(tw).min(self.fb.w - 8);
        let h = LH + 2 * PAD + ih + PAD;
        let (cx, cy) = self.card_pos(w, h);
        self.card(cx, cy, w, h);
        self.font.text(&mut self.fb, cx + PAD, cy + PAD / 2 + 2, &title, SEL, 1);
        let ox = cx + (w - iw) / 2;
        let oy = cy + LH + PAD + PAD / 2;
        if empty {
            self.font.text(&mut self.fb, ox, oy, "(empty)", DIM, 1);
            return;
        }
        let px = |x: i32| ox as f32 + (x - x0) as f32 * s;
        let py = |y: i32| oy as f32 + (y - y0) as f32 * s;
        for &cn in &sub.conns {
            let (Some(Some(ga)), Some(Some(gb))) = (geos.get(cn.0), geos.get(cn.2)) else { continue };
            let a = (ga.io_x(cn.1, ga.nout) + IOW / 2, ga.y + ga.h);
            let bb = (gb.io_x(cn.3, gb.nin) + IOW / 2, gb.y);
            let sig = Self::is_sig_conn(sub, cn, e);
            self.fb.line(px(a.0), py(a.1), px(bb.0), py(bb.1), DIM, if sig { 1.5 } else { 1.0 });
        }
        for (j, g) in geos.iter().enumerate() {
            let Some(g) = g else { continue };
            let bx = &sub.boxes[j];
            let (rx, ry) = (px(g.x) as i32, py(g.y) as i32);
            let (rw, rh) = (((g.w as f32 * s) as i32).max(2), ((g.h as f32 * s) as i32).max(2));
            match bx.kind {
                Kind::Text => self.fb.fill_alpha(rx, ry + rh / 3, rw, (rh / 3).max(1), DIM, 0.35),
                Kind::Msg => self.fb.rect(rx, ry, rw, rh, SEL, 1),
                _ if iem_args(bx).is_some() => self.fb.fill_alpha(rx, ry, rw, rh, FG, 0.45),
                _ => self.fb.rect(rx, ry, rw, rh, FG, 1),
            }
            // big enough: the box's text too
            if s >= 0.75 && bx.kind != Kind::Text && iem_args(bx).is_none() {
                let cols = ((rw - 2) / CW).max(0) as usize;
                let t: String = bx.text.chars().take(cols).collect();
                self.font.text_alpha(&mut self.fb, rx + 2, ry + (rh - LH) / 2, &t, FG, 1, 0.8);
            }
        }
    }

    /// Any other box: text, inlets/outlets, cords, value.
    fn info_card(&mut self, e: &Engine, c: &CanvasD, i: usize) {
        let b = &c.boxes[i];
        let mut lines: Vec<(String, Color)> = vec![];
        let head = match b.kind {
            Kind::Msg => format!("message  {}", b.text),
            Kind::Text => format!("comment  {}", b.text),
            Kind::Float => "number box".into(),
            Kind::Symbol => "symbol box".into(),
            Kind::List => "list box".into(),
            Kind::Sub => format!("graph  {}", b.text),
            _ => b.text.clone(),
        };
        let head: String = head.chars().take(60).collect();
        lines.push((head, SEL));
        if b.kind == Kind::Text {
            return self.show_lines(lines);
        }
        if !b.inst.ok {
            lines.push(("couldn't create".into(), BROKEN));
        }
        let mark = |sig: bool| if sig { '~' } else { '•' };
        let ins: String = b.inst.ins.iter().map(|&(id, k)| mark(e.obj_ref(id).is_some() && e.is_sig_in(id, k))).collect();
        let outs: String = b.inst.outs.iter().map(|&(id, k)| mark(e.obj_ref(id).is_some() && e.is_sig_out(id, k))).collect();
        let nin = c.conns.iter().filter(|cn| cn.2 == i).count();
        let nout = c.conns.iter().filter(|cn| cn.0 == i).count();
        lines.push((format!("in  {:<10} {} cord{}", if ins.is_empty() { "-".into() } else { ins }, nin, if nin == 1 { "" } else { "s" }), FG));
        lines.push((format!("out {:<10} {} cord{}", if outs.is_empty() { "-".into() } else { outs }, nout, if nout == 1 { "" } else { "s" }), FG));
        if let Some(v) = b.inst.main.and_then(|id| e.obj_ref(id)).and_then(|o| o.gui_value()) {
            let t: String = v.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" ").chars().take(40).collect();
            lines.push((format!("value  {}", t), FG));
        }
        if let Some(arr) = &b.inst.array {
            lines.push((format!("{} points", arr.borrow().len()), FG));
        }
        self.show_lines(lines);
    }

    fn show_lines(&mut self, lines: Vec<(String, Color)>) {
        let w = lines.iter().map(|l| l.0.chars().count() as i32).max().unwrap_or(0) * CW + 2 * PAD;
        let h = lines.len() as i32 * LH + PAD + 4;
        let (x, y) = self.card_pos(w, h);
        self.card(x, y, w, h);
        for (k, (t, col)) in lines.iter().enumerate() {
            self.font.text(&mut self.fb, x + PAD, y + PAD / 2 + 2 + k as i32 * LH, t, *col, 1);
        }
    }
}

/// The cord the pointer rests on: view path, cord index, since when.
#[derive(Clone, PartialEq)]
pub struct CordHover {
    pub view: Vec<usize>,
    pub conn: usize,
    pub since: Instant,
}

const SCOPE_W: i32 = 220;
const SCOPE_H: i32 = 60;

impl Gui {
    /// Pointer motion over the canvas off any box: the cord under it, if any.  A signal
    /// cord's outlet is tapped (the engine keeps its recent samples) while hovered.
    pub(super) fn track_cord_hover(&mut self, e: &mut Engine, hit: Option<usize>) {
        let view = self.docs[self.cur].view.clone();
        match (hit, &self.cord_hover) {
            (Some(k), Some(h)) if h.conn == k && h.view == view => {}
            (Some(k), _) => {
                self.cord_hover = Some(CordHover { view, conn: k, since: Instant::now() });
                let c = self.cv();
                let cn = c.conns[k];
                let src = c.boxes.get(cn.0).and_then(|b| b.inst.outs.get(cn.1)).copied();
                e.w.tap = src.filter(|_| Self::is_sig_conn(c, cn, e));
                e.w.tap_buf.iter_mut().for_each(|x| *x = 0.0);
            }
            (None, _) => {
                self.cord_hover = None;
                e.w.tap = None;
            }
        }
    }

    pub(super) fn cord_hover_ready(&self) -> bool {
        self.previews_on && self.cord_hover.as_ref().is_some_and(|h| h.since.elapsed() >= DELAY && h.view == self.docs[self.cur].view)
    }

    /// For the redraw signature: what the card shows changes.
    pub(super) fn cord_hover_sig(&self, e: &Engine) -> u64 {
        let Some(h) = self.cord_hover.as_ref().filter(|_| self.cord_hover_ready()) else { return 0 };
        if e.w.tap.is_some() {
            // the signal moves: redraw at ~30 Hz
            return 1 + (h.since.elapsed().as_millis() / 33) as u64;
        }
        let c = self.cv();
        let Some(cn) = c.conns.get(h.conn) else { return 0 };
        let src = c.boxes.get(cn.0).and_then(|b| b.inst.outs.get(cn.1)).copied();
        // the "... s ago" text ticks once a second
        2 + src.and_then(|s| e.w.cord_last.get(&s)).map(|x| x.2 * 1000 + (e.w.time / 1000.0) as u64).unwrap_or(0)
    }

    pub(super) fn draw_cord_hover(&mut self, e: &Engine) {
        if !self.cord_hover_ready() || !matches!(self.drag, Drag::None) || self.te.is_some() || self.prompt.is_some() {
            return;
        }
        let h = self.cord_hover.clone().unwrap();
        let c = self.cv();
        let Some(&cn) = c.conns.get(h.conn) else { return };
        let Some(src) = c.boxes.get(cn.0).and_then(|b| b.inst.outs.get(cn.1)).copied() else { return };
        let sig = Self::is_sig_conn(c, cn, e);
        let from = c.boxes[cn.0].text.clone();
        let to = c.boxes.get(cn.2).map(|b| b.text.clone()).unwrap_or_default();
        let head = format!("{} {} -> {} {}", short(&from), cn.1, short(&to), cn.3);
        let (m0, m1) = (self.mouse.0 + 14, self.mouse.1 + 14);
        if sig {
            let w = SCOPE_W + 2 * PAD;
            let hh = SCOPE_H + 2 * LH + 3 * PAD;
            let x = m0.min(self.fb.w - w - 4);
            let y = m1.min(self.fb.h - hh - 4);
            self.fb.fill_alpha(x, y, w, hh, CARD_BG, 0.95);
            self.fb.rect(x, y, w, hh, BAR_LINE, 1);
            self.font.text(&mut self.fb, x + PAD, y + PAD / 2, &format!("~ {}", head), DIM, 1);
            let (px, py) = (x + PAD, y + PAD + LH);
            self.fb.fill(px, py + SCOPE_H / 2, SCOPE_W, 1, rgb(45, 45, 45));
            self.fb.rect(px - 1, py - 1, SCOPE_W + 2, SCOPE_H + 2, rgb(40, 40, 40), 1);
            let buf = &e.w.tap_buf;
            let len = buf.len();
            let pos = e.w.tap_pos;
            let at = |k: usize| buf[(pos + k) % len];
            // newest 1024 samples, from the last rising zero crossing when there is one
            let win = 1024usize;
            let mut start = len - win;
            for t in (1..=len - win).rev() {
                if at(t - 1) <= 0.0 && at(t) > 0.0 {
                    start = t;
                    break;
                }
            }
            let (mut peak, mut sq) = (0f32, 0f64);
            for k in 0..len {
                peak = peak.max(at(k).abs());
                sq += (at(k) as f64).powi(2);
            }
            let rms = (sq / len as f64).sqrt() as f32;
            // scale small signals up so they're visible; say so
            let gain = if peak > 1.0 { 1.0 / peak } else if peak > 1e-6 && peak < 0.25 { 0.25 / peak } else { 1.0 };
            self.fb.set_clip(px, py, SCOPE_W, SCOPE_H);
            let mut prev: Option<(f32, f32)> = None;
            for cx in 0..SCOPE_W {
                let k0 = start + cx as usize * win / SCOPE_W as usize;
                let k1 = (start + (cx as usize + 1) * win / SCOPE_W as usize).max(k0 + 1);
                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                for k in k0..k1.min(len) {
                    lo = lo.min(at(k) * gain);
                    hi = hi.max(at(k) * gain);
                }
                let sy = |v: f32| py as f32 + (0.5 - v.clamp(-1.0, 1.0) * 0.5) * (SCOPE_H - 1) as f32;
                let fx = (px + cx) as f32;
                let mid = (sy(lo) + sy(hi)) / 2.0;
                if let Some(q) = prev {
                    self.fb.line(q.0, q.1, fx, mid, FG, 1.0);
                }
                if sy(lo) - sy(hi) > 1.5 {
                    self.fb.line(fx, sy(hi), fx, sy(lo), FG, 1.0);
                }
                prev = Some((fx, mid));
            }
            self.fb.no_clip();
            let db = |v: f32| if v > 1e-6 { format!("{:.1}", (200.0 * v.log10()).round() / 10.0 + 0.0) } else { "-inf".into() };
            let mut info = if !e.w.dsp_on {
                "DSP off".to_string()
            } else {
                format!("peak {}  rms {} dB", db(peak), db(rms))
            };
            if gain != 1.0 && e.w.dsp_on {
                info.push_str(&format!("  x{}", fmt_g((gain * 10.0).round() / 10.0)));
            }
            self.font.text(&mut self.fb, x + PAD, py + SCOPE_H + PAD / 2, &info, FG, 1);
        } else {
            let last = e.w.cord_last.get(&src);
            let body = match last {
                Some((m, _, _)) => {
                    let mut t = match &*m.sel {
                        "float" | "list" => m.to_string(),
                        "symbol" => format!("symbol {}", m),
                        _ => m.to_string(),
                    };
                    if m.sel.as_ref() == "symbol" {
                        t = format!("symbol {}", m.args.first().map(|a| a.to_string()).unwrap_or_default());
                    }
                    if t.chars().count() > 60 {
                        t = t.chars().take(59).collect::<String>() + "…";
                    }
                    t
                }
                None => "nothing has passed yet".into(),
            };
            let meta = match last {
                Some((_, t, n)) => {
                    let ago = (e.w.time - t) / 1000.0;
                    let ago = if ago < 1.0 { "just now".to_string() } else { format!("{:.0} s ago", ago) };
                    format!("{}  ·  {} message{}", ago, n, if *n == 1 { "" } else { "s" })
                }
                None => String::new(),
            };
            let cols = [head.chars().count() + 2, body.chars().count(), meta.chars().count()].into_iter().max().unwrap_or(10) as i32;
            let w = cols * CW + 2 * PAD;
            let rows = if meta.is_empty() { 2 } else { 3 };
            let hh = rows * LH + PAD;
            let x = m0.min(self.fb.w - w - 4);
            let y = m1.min(self.fb.h - hh - 4);
            self.fb.fill_alpha(x, y, w, hh, CARD_BG, 0.95);
            self.fb.rect(x, y, w, hh, BAR_LINE, 1);
            self.font.text(&mut self.fb, x + PAD, y + PAD / 2, &format!("• {}", head), DIM, 1);
            self.font.text(&mut self.fb, x + PAD, y + PAD / 2 + LH, &body, if last.is_some() { SEL } else { DIM }, 1);
            if !meta.is_empty() {
                self.font.text(&mut self.fb, x + PAD, y + PAD / 2 + 2 * LH, &meta, DIM, 1);
            }
        }
    }
}

/// A box's text, cut for a one-line card.
fn short(s: &str) -> String {
    let s = s.replace('\n', " ");
    if s.chars().count() > 18 {
        s.chars().take(17).collect::<String>() + "…"
    } else {
        s
    }
}
