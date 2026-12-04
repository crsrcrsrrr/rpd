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
    pub(super) fn track_hover(&mut self, hit: Option<usize>) {
        let view = self.docs[self.cur].view.clone();
        match (hit, &self.hover) {
            (Some(i), Some(h)) if h.idx == i && h.view == view => {}
            (Some(i), _) => self.hover = Some(Hover { view, idx: i, since: Instant::now() }),
            (None, _) => self.hover = None,
        }
    }

    /// Is a card due (for the redraw signature)?
    pub(super) fn hover_ready(&self) -> bool {
        self.hover.as_ref().map(|h| h.since.elapsed() >= DELAY).unwrap_or(false)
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
