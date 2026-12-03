//! Minimap: an overview of the whole canvas in the bottom left corner, with the visible
//! area outlined.  Clicking or dragging on it moves the view there.

use super::*;

const MAP_W: f32 = 180.0;
const MAP_H: f32 = 130.0;
const MARGIN: i32 = 20;

impl Gui {
    /// The visible part of the canvas, in patch coordinates.
    pub(super) fn view_rect(&self) -> (i32, i32, i32, i32) {
        let s = self.cv().scroll;
        let w = self.fb.w - if self.insp { inspector::PANEL_W } else { 0 };
        let h = self.fb.h - TOP - self.con_h();
        (s.0, s.1, (w / self.z).max(1), (h / self.z).max(1))
    }

    pub(super) fn in_minimap(&self, m: (i32, i32)) -> bool {
        let (x, y, w, h) = self.map_rect;
        self.minimap && w > 0 && m.0 >= x && m.0 < x + w && m.1 >= y && m.1 < y + h
    }

    /// Centre the view on the patch point under minimap position `m`.
    pub(super) fn minimap_jump(&mut self, m: (i32, i32)) {
        let (x, y, ..) = self.map_rect;
        let (s, ox, oy) = self.map_xf;
        if s <= 0.0 {
            return;
        }
        let p = (ox + (m.0 - x) as f32 / s, oy + (m.1 - y) as f32 / s);
        let (_, _, vw, vh) = self.view_rect();
        let c = cvm(&mut self.docs, self.cur);
        c.scroll = ((p.0 - vw as f32 / 2.0).round() as i32, (p.1 - vh as f32 / 2.0).round() as i32);
    }

    pub(super) fn draw_minimap(&mut self, e: &Engine) {
        let c = self.cv();
        let view = self.view_rect();
        let geos: Vec<Option<Geo>> = (0..c.boxes.len()).map(|i| self.geo(c, i, e)).collect();
        let (mut x0, mut y0, mut x1, mut y1) = (view.0, view.1, view.0 + view.2, view.1 + view.3);
        for g in geos.iter().flatten() {
            x0 = x0.min(g.x - MARGIN);
            y0 = y0.min(g.y - MARGIN);
            x1 = x1.max(g.x + g.w + MARGIN);
            y1 = y1.max(g.y + g.h + MARGIN);
        }
        let (bw, bh) = ((x1 - x0).max(1) as f32, (y1 - y0).max(1) as f32);
        let s = (MAP_W / bw).min(MAP_H / bh);
        let (w, h) = ((bw * s).round().max(20.0) as i32, (bh * s).round().max(20.0) as i32);
        let bottom = self.fb.h - self.con_h() - 8;
        let (mx, my) = (self.left() + 8, bottom - h);
        if my < TOP + 8 {
            self.map_rect = (0, 0, 0, 0);
            return;
        }
        let px = |x: f32| mx as f32 + (x - x0 as f32) * s;
        let py = |y: f32| my as f32 + (y - y0 as f32) * s;
        // cords
        let cords: Vec<((i32, i32), (i32, i32))> = c
            .conns
            .iter()
            .filter_map(|&cn| {
                let (Some(Some(ga)), Some(Some(gb))) = (geos.get(cn.0), geos.get(cn.2)) else { return None };
                Some(((ga.io_x(cn.1, ga.nout) + IOW / 2, ga.y + ga.h), (gb.io_x(cn.3, gb.nin) + IOW / 2, gb.y)))
            })
            .collect();
        let sel = self.sel.clone();
        // boxes
        let marks: Vec<(i32, i32, i32, i32, Color)> = geos
            .iter()
            .enumerate()
            .filter_map(|(i, g)| {
                let g = g.as_ref()?;
                let b = &c.boxes[i];
                let col = if sel.contains(&i) {
                    SEL
                } else if !b.inst.ok && b.kind == Kind::Obj && !b.text.is_empty() {
                    BROKEN
                } else if b.kind == Kind::Text {
                    rgb(100, 100, 100)
                } else {
                    rgb(185, 185, 185)
                };
                let (bx, by) = (px(g.x as f32).round() as i32, py(g.y as f32).round() as i32);
                Some((bx, by, ((g.w as f32 * s).round() as i32).max(1), ((g.h as f32 * s).round() as i32).max(1), col))
            })
            .collect();

        self.map_rect = (mx, my, w, h);
        self.map_xf = (s, x0 as f32, y0 as f32);
        self.fb.fill_alpha(mx, my, w, h, rgb(10, 10, 10), 0.9);
        self.fb.set_clip(mx, my, w, h);
        for (a, b) in cords {
            self.fb.line(px(a.0 as f32), py(a.1 as f32), px(b.0 as f32), py(b.1 as f32), rgb(85, 85, 85), 1.0);
        }
        for (bx, by, bw, bh, col) in marks {
            self.fb.fill(bx, by, bw, bh, col);
        }
        // the visible area
        let (vx, vy) = (px(view.0 as f32).round() as i32, py(view.1 as f32).round() as i32);
        let (vw, vh) = (((view.2 as f32 * s).round() as i32).max(2), ((view.3 as f32 * s).round() as i32).max(2));
        self.fb.fill_alpha(vx, vy, vw, vh, SEL, 0.12);
        self.fb.rect(vx, vy, vw, vh, SEL, 1);
        self.fb.no_clip();
        self.fb.rect(mx, my, w, h, BAR_LINE, 1);
    }
}
