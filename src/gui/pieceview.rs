//! Pieces with a picture ([browser~]): the box is drawn as the piece's view and takes the
//! mouse (moves, clicks, drags, wheel), in run and edit mode alike, unless it is selected
//! (rubber-banded): then it is the editor's (drag moves it, keys edit, right-click menu).
//! Keys follow [term]'s rule: entering the box gives it the keys, and only a click outside
//! it takes them away.  Ctrl+E / S / Q / W / O / N still reach the editor.
//!
//! A piece that has a navigation bar (Piece::bar) gets one above its view: back, forward,
//! reload (stop while loading) and the address, which a click lets you type into (Return
//! goes, Escape gives up).  The bottom-right corner is a resize grip, as on [term]; the box
//! text keeps the size (its last two numbers).
//!
//! Right-click > Open (on a selected box) shows the piece in the split view's right pane,
//! laid out at the pane's size; its box in the patch is then an ordinary object box, as a
//! [term] there is.  The pane's x closes it.  Right-click on the view is the page's (its own
//! menu, or the one the piece asks the editor to show).  Ctrl+V pastes the clipboard.

use super::*;
use crate::piece::PieceObj;

pub(super) fn of<'a>(e: &'a Engine, b: &BoxD) -> Option<&'a PieceObj> {
    if b.kind != Kind::Obj || !b.inst.ok {
        return None;
    }
    b.inst.main.and_then(|id| e.obj_ref(id)).and_then(|o| o.as_any()).and_then(|a| a.downcast_ref::<PieceObj>())
}

fn by_id(e: &Engine, id: ObjId) -> Option<&PieceObj> {
    e.obj_ref(id).and_then(|o| o.as_any()).and_then(|a| a.downcast_ref::<PieceObj>())
}

fn mods(km: Mod) -> u32 {
    km.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD) as u32
        | (km.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD) as u32) << 1
        | (km.intersects(Mod::LALTMOD | Mod::RALTMOD) as u32) << 2
        | (km.intersects(Mod::LGUIMOD | Mod::RGUIMOD) as u32) << 3
}

fn button(b: MouseButton) -> u32 {
    match b {
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
        _ => 1,
    }
}

const MOVE: u32 = 0;
const DOWN: u32 = 1;
const UP: u32 = 2;
const WHEEL: u32 = 3;
const KEY_DOWN: u32 = 4;
const KEY_UP: u32 = 5;
const TEXT: u32 = 6;
const FOCUS: u32 = 7;
const MENU_PICK: u32 = 8;
const PASTE: u32 = 9;
const NAV: u32 = 10;
const VIEWPORT: u32 = 11;
const RESIZE: u32 = 12;
/// box index standing for the split pane
const PANE: usize = usize::MAX;
/// the navigation bar's height (patch pixels in a box, pixels in the pane)
const BAR: i32 = LH + 8;
/// strips at the top and bottom of a box left to the editor, so its inlets and outlets
/// can be patched (patch pixels)
const GAP: i32 = 8;
/// the resize grip: this many patch pixels in from the bottom-right corner
const GRIP: i32 = 10;
/// the smallest view a grip drag makes
const MIN_W: i32 = 120;
const MIN_H: i32 = 60;

/// Typing into a navigation bar's address field.
pub(super) struct UrlEdit {
    id: ObjId,
    text: Vec<char>,
    cur: usize,
    /// all selected (the first key typed replaces it)
    all: bool,
}

/// Where a piece is on screen: its navigation bar (if any) and its view.
#[derive(Clone, Copy)]
struct Surface {
    id: ObjId,
    /// box index, or PANE
    i: usize,
    bar: Option<(i32, i32, i32, i32)>,
    view: (i32, i32, i32, i32),
    /// pixels per bar unit (the zoom for a box, 1 in the pane)
    k: i32,
}

enum BarHit {
    Back,
    Forward,
    Reload,
    Field,
}

impl Gui {
    /// The size of box `b` (index `i`) when it is drawn as its piece's view: the view plus
    /// the navigation bar, or the grip drag in progress.  None: an ordinary box (no view, or
    /// shown in the split pane).
    pub(super) fn piece_size(&self, e: &Engine, b: &BoxD, i: usize) -> Option<(i32, i32)> {
        let p = of(e, b)?;
        if b.inst.main.is_some() && b.inst.main == self.split_piece && self.split {
            return None;
        }
        let (w, h) = p.box_size()?;
        let bar = if p.bar().is_some() { BAR } else { 0 };
        if let Some((gi, _, gw, gh)) = self.piece_grip {
            if gi == i {
                return Some((gw, gh + bar + 2 * GAP));
            }
        }
        Some((w as i32, h as i32 + bar + 2 * GAP))
    }

    pub(super) fn is_piece(e: &Engine, b: &BoxD) -> bool {
        of(e, b).is_some_and(|p| p.view().is_some())
    }

    /// Box `i` on screen as a piece surface.
    fn box_surface(&self, e: &Engine, i: usize) -> Option<Surface> {
        let c = self.cv();
        let b = c.boxes.get(i)?;
        let id = b.inst.main?;
        self.piece_size(e, b, i)?;
        let p = of(e, b)?;
        let g = self.geo(c, i, e)?;
        let z = self.z;
        let (x, y) = (self.left() + (g.x - c.scroll.0) * z, self.top() + (g.y - c.scroll.1) * z);
        let (w, h) = (g.w * z, g.h * z);
        Some(Self::box_rects(id, i, p.bar().is_some(), x, y, w, h, z))
    }

    /// A box's surface from its screen rectangle: the gap strips, then the bar, the view.
    fn box_rects(id: ObjId, i: usize, bar: bool, x: i32, y: i32, w: i32, h: i32, z: i32) -> Surface {
        let gap = GAP * z;
        let bh = if bar { BAR * z } else { 0 };
        let top = y + gap;
        Surface { id, i, bar: bar.then_some((x, top, w, bh)), view: (x, top + bh, w, (h - 2 * gap - bh).max(1)), k: z }
    }

    /// The split pane as a piece surface.
    fn pane_surface(&self, e: &Engine) -> Option<Surface> {
        let id = self.pane_piece(e)?;
        let p = by_id(e, id)?;
        let (x0, x1) = (self.mid() + 1, self.area_right());
        let top = self.top() + LH + 4;
        let bh = if p.bar().is_some() { BAR } else { 0 };
        let vh = (self.fb.h - self.con_h() - top - bh).max(1);
        Some(Surface { id, i: PANE, bar: (bh > 0).then_some((x0, top, x1 - x0, bh)), view: (x0, top + bh, (x1 - x0).max(1), vh), k: 1 })
    }

    fn surface(&self, e: &Engine, i: usize) -> Option<Surface> {
        if i == PANE {
            self.pane_surface(e)
        } else {
            self.box_surface(e, i)
        }
    }

    /// The surface under screen point `m` (any mode; selected boxes too).
    fn surface_under(&self, e: &Engine, m: (i32, i32)) -> Option<Surface> {
        if self.pane_piece(e).is_some() && self.in_other_pane(m) {
            return self.pane_surface(e).filter(|s| m.1 >= s.bar.map_or(s.view.1, |b| b.1));
        }
        if !self.in_canvas(m) {
            return None;
        }
        let c = self.cv();
        let i = self.hit_box(c, self.to_patch(m), e)?;
        self.box_surface(e, i)
    }

    /// Screen point `m` in a surface's view pixels.  The view is drawn unscaled (times the
    /// zoom), from the top-left of its rectangle: never stretched to fit it.
    fn view_point(&self, e: &Engine, s: &Surface, m: (i32, i32)) -> Option<(f32, f32)> {
        by_id(e, s.id)?.view()?;
        let (x, y, _, _) = s.view;
        let k = s.k.max(1) as f32;
        Some(((m.0 - x) as f32 / k, (m.1 - y) as f32 / k))
    }

    /// Draw a view (`vw` x `vh` pixels) into a surface's view rectangle at `k` screen pixels
    /// per view pixel: cropped or padded when the sizes differ (mid-resize), never stretched.
    fn blit_view(&mut self, r: (i32, i32, i32, i32), k: i32, px: &[u32], vw: usize, vh: usize) {
        let (x, y, w, h) = r;
        let k = k.max(1);
        let (dw, dh) = (vw as i32 * k, vh as i32 * k);
        if dw < w || dh < h {
            self.fb.fill(x, y, w, h, rgb(16, 16, 16));
        }
        let old = self.fb.clip_rect();
        self.fb.narrow_clip(x, y, w, h);
        self.fb.blit(x, y, dw, dh, px, vw, vh);
        self.fb.restore_clip(old);
    }

    fn in_view(s: &Surface, m: (i32, i32)) -> bool {
        Self::in_rect(m, s.view)
    }

    fn bar_hit(s: &Surface, m: (i32, i32)) -> Option<BarHit> {
        let (x, y, w, h) = s.bar?;
        if !Self::in_rect(m, (x, y, w, h)) {
            return None;
        }
        let b = h;
        Some(match (m.0 - x) / b {
            0 => BarHit::Back,
            1 => BarHit::Forward,
            2 => BarHit::Reload,
            _ => BarHit::Field,
        })
    }

    /// Is `m` on the resize grip of box surface `s`?
    fn on_grip(&self, s: &Surface, m: (i32, i32)) -> bool {
        if s.i == PANE {
            return false;
        }
        let (x, y, w, h) = s.view;
        let g = GRIP * self.z;
        m.0 >= x + w - g && m.0 < x + w + 2 && m.1 >= y + h - g && m.1 < y + h + 2
    }

    // ------------------------------------------------------------ drawing

    /// Draw box `b` (number `i`, on screen at x, y, w, h) as its piece's view.  (Called while
    /// the editor draws, when the documents are lent out: no cv() here.)
    pub(super) fn draw_piece(&mut self, e: &Engine, b: &BoxD, i: usize, x: i32, y: i32, w: i32, h: i32, col: Color) {
        let (Some(id), Some(p)) = (b.inst.main, of(e, b)) else { return };
        let s = Self::box_rects(id, i, p.bar().is_some(), x, y, w, h, self.z);
        // the gap strips: plain box, where the inlets and outlets are
        self.fb.fill(x, y, w, GAP * self.z, BG);
        self.fb.fill(x, y + h - GAP * self.z, w, GAP * self.z, BG);
        if let Some((vw, vh, px, _)) = of(e, b).and_then(|p| p.view()) {
            self.blit_view(s.view, s.k, px, vw, vh);
        }
        self.draw_nav_bar(e, &s);
        let focused = self.piece_focus == Some(s.id);
        self.fb.rect(x, y, w, h, if focused { SEL } else { col }, self.z);
        // the grip: two short diagonals in the corner
        let (gx, gy, z) = (s.view.0 + s.view.2, s.view.1 + s.view.3, self.z as f32);
        for d in [4.0, 8.0] {
            self.fb.line(gx as f32 - d * z, gy as f32 - 2.0 * z, gx as f32 - 2.0 * z, gy as f32 - d * z, DIM, z);
        }
        if let Some((gi, _, gw, gh)) = self.piece_grip {
            if gi == i {
                let t = format!("{} x {}", gw, gh);
                self.font.text(&mut self.fb, s.view.0 + 4, s.view.1 + s.view.3 - LH * self.z - 2, &t, FG, self.z);
            }
        }
    }

    fn draw_nav_bar(&mut self, e: &Engine, s: &Surface) {
        let Some((x, y, w, h)) = s.bar else { return };
        let Some((url, flags)) = by_id(e, s.id).and_then(|p| p.bar()) else { return };
        let k = s.k;
        self.fb.fill(x, y, w, h, rgb(24, 24, 24));
        self.fb.fill(x, y + h - k, w, k, BAR_LINE);
        let hot = Self::bar_hit(s, self.mouse);
        let b = h;
        let (cy, r) = (y as f32 + h as f32 / 2.0, h as f32 * 0.22);
        // back / forward: triangles, dim when there's nowhere to go
        for (n, on, left) in [(0, flags & 1 != 0, true), (1, flags & 2 != 0, false)] {
            let cx = (x + n * b) as f32 + b as f32 / 2.0;
            if matches!((n, &hot), (0, Some(BarHit::Back)) | (1, Some(BarHit::Forward))) && on {
                self.fb.fill(x + n * b + k, y + k, b - 2 * k, h - 2 * k, rgb(50, 50, 50));
            }
            let c = if on { FG } else { DIM };
            let steps = (2.0 * r) as i32;
            for t in 0..=steps {
                let f = t as f32 / steps.max(1) as f32;
                let half = r * if left { f } else { 1.0 - f };
                let xx = cx - r + t as f32;
                self.fb.fill(xx as i32, (cy - half) as i32, 1, (2.0 * half) as i32 + 1, c);
            }
        }
        // reload (a ring with a gap), or stop (an x) while loading
        let cx = (x + 2 * b) as f32 + b as f32 / 2.0;
        if matches!(hot, Some(BarHit::Reload)) {
            self.fb.fill(x + 2 * b + k, y + k, b - 2 * k, h - 2 * k, rgb(50, 50, 50));
        }
        if flags & 4 != 0 {
            self.fb.line(cx - r, cy - r, cx + r, cy + r, FG, k as f32);
            self.fb.line(cx - r, cy + r, cx + r, cy - r, FG, k as f32);
        } else {
            self.fb.circle(cx, cy, r, FG, false, k as f32);
            // the gap and its arrow head at the top right
            self.fb.fill((cx + 1.0) as i32, (cy - r - k as f32) as i32, (r + k as f32) as i32, (r * 0.8) as i32, rgb(24, 24, 24));
            let (ax, ay) = (cx + 1.0, cy - r);
            for t in 0..(r * 0.8) as i32 {
                self.fb.fill(ax as i32 + t, (ay - r * 0.4 + t as f32 * 0.5) as i32, 1, ((r * 0.8) as i32 - t).max(1), FG);
            }
        }
        // the address field
        let fx = x + 3 * b + 2 * k;
        let fw = (w - 3 * b - 4 * k).max(10);
        let (fy, fh) = (y + 2 * k, h - 4 * k);
        let editing = self.piece_url.as_ref().filter(|u| u.id == s.id);
        self.fb.fill(fx, fy, fw, fh, rgb(8, 8, 8));
        self.fb.rect(fx, fy, fw, fh, if editing.is_some() { SEL } else { BAR_LINE }, k.max(1));
        let cw = CW * k;
        let cols = ((fw - 8 * k) / cw).max(1) as usize;
        let ty = fy + (fh - LH * k) / 2;
        match editing {
            Some(u) => {
                // keep the cursor in sight
                let start = u.cur.saturating_sub(cols.saturating_sub(1));
                let shown: String = u.text.iter().skip(start).take(cols).collect();
                if u.all && !u.text.is_empty() {
                    let n = shown.chars().count() as i32;
                    self.fb.fill(fx + 4 * k, ty, n * cw, LH * k, rgb(70, 70, 70));
                }
                self.font.text(&mut self.fb, fx + 4 * k, ty, &shown, FG, k);
                let cx = fx + 4 * k + (u.cur - start) as i32 * cw;
                self.fb.fill(cx, ty, k.max(1), LH * k, FG);
            }
            None => {
                let shown: String = if url.chars().count() > cols { url.chars().take(cols.saturating_sub(1)).chain(Some('…')).collect() } else { url };
                self.font.text(&mut self.fb, fx + 4 * k, ty, &shown, FG, k);
            }
        }
    }

    /// For redraws: the serials of the views on show, and their bars.
    pub(super) fn piece_serials(&self, e: &Engine) -> u64 {
        if self.docs.is_empty() {
            return 0;
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let mut ids: Vec<ObjId> = self.cv().boxes.iter().filter(|b| of(e, b).is_some()).filter_map(|b| b.inst.main).collect();
        ids.extend(self.pane_piece(e));
        for id in ids {
            if let Some(p) = by_id(e, id) {
                p.view().map(|v| v.3).hash(&mut h);
                p.bar().hash(&mut h);
            }
        }
        if let Some(u) = &self.piece_url {
            (u.id, &u.text, u.cur, u.all).hash(&mut h);
        }
        self.piece_grip.map(|g| (g.2, g.3)).hash(&mut h);
        h.finish()
    }

    /// The split pane's piece, if the pane shows one (and it still exists).
    fn pane_piece(&self, e: &Engine) -> Option<ObjId> {
        match (self.split, self.split_right, self.split_piece) {
            (true, false, Some(id)) if by_id(e, id).is_some() => Some(id),
            _ => None,
        }
    }

    pub(super) fn draw_piece_pane(&mut self, e: &Engine, id: ObjId, x0: i32, x1: i32) {
        let (top, h) = (self.top(), self.fb.h - self.top() - self.con_h());
        self.fb.fill(x0, top, x1 - x0, h, rgb(0, 0, 0));
        self.fb.fill(x0, top, x1 - x0, LH + 4, rgb(22, 22, 22));
        self.font.text(&mut self.fb, x0 + 6, top + 2, e.name(id), SEL, 1);
        self.font.text(&mut self.fb, x1 - 2 * CW - 6, top + 2, "x", FG, 1);
        let Some(s) = self.pane_surface(e) else { return };
        if let Some((vw, vh, px, _)) = by_id(e, id).and_then(|p| p.view()) {
            self.blit_view(s.view, s.k, px, vw, vh);
        }
        self.draw_nav_bar(e, &s);
        if self.piece_focus == Some(id) {
            let (x, y, w, h) = s.view;
            self.fb.rect(x, y, w, h, SEL, 2);
        }
    }

    /// Right-click Open on a piece box with a view: show it in the split view's right pane.
    pub(super) fn piece_open_in_split(&mut self, e: &Engine, i: usize) {
        let Some(id) = self.cv().boxes.get(i).and_then(|b| b.inst.main) else { return };
        if !self.split {
            self.toggle_split();
        }
        if self.split_right {
            // work in the left pane: the main patch
            let d = &mut self.docs[self.cur];
            std::mem::swap(&mut d.view, &mut self.other_view);
            self.split_right = false;
        }
        self.split_term = None;
        self.split_piece = Some(id);
        self.sel.clear();
        self.piece_focus_to(e, Some(id));
    }

    fn piece_send(&self, e: &Engine, id: ObjId, kind: u32, x: f32, y: f32, btn: u32, dx: f32, dy: f32, text: &str) {
        let km = Mod::from_bits_truncate(self.mod_state());
        if let Some(p) = by_id(e, id) {
            p.event(kind, x, y, btn, mods(km), dx, dy, text);
        }
    }

    fn piece_focus_to(&mut self, e: &Engine, id: Option<ObjId>) {
        if self.piece_focus == id {
            return;
        }
        if let Some(old) = self.piece_focus {
            self.piece_send(e, old, FOCUS, 0.0, 0.0, 0, 0.0, 0.0, "");
        }
        self.piece_focus = id;
        if self.piece_url.as_ref().is_some_and(|u| Some(u.id) != id) {
            self.piece_url = None;
        }
        if let Some(new) = id {
            // one box has the keys at a time
            self.term_focus = None;
            self.piece_send(e, new, FOCUS, 1.0, 0.0, 0, 0.0, 0.0, "");
        }
        self.dirty = true;
    }

    /// Is the box of piece `id` selected (then it is the editor's)?
    fn piece_selected(&self, id: ObjId) -> bool {
        self.sel.iter().any(|&i| self.cv().boxes.get(i).is_some_and(|b| b.inst.main == Some(id)))
    }

    /// A menu item the piece asked for was picked.
    pub(super) fn piece_pick(&mut self, e: &Engine, id: ObjId, label: &str) {
        self.piece_send(e, id, MENU_PICK, 0.0, 0.0, 0, 0.0, 0.0, label);
    }

    /// Each frame: requests from the pieces on show (menus, clipboard), and the pane's size
    /// for the piece shown there.  True if something changed.
    pub(super) fn piece_poll(&mut self, e: &Engine) -> bool {
        if self.docs.is_empty() {
            return false;
        }
        if self.split_piece.is_some_and(|id| by_id(e, id).is_none()) {
            self.split_piece = None;
        }
        // the pane's piece is laid out at the pane's size; back to its box's when it leaves.
        // A size still changing (split bar or window being dragged) waits until it rests.
        let want = self.pane_surface(e).map(|s| (s.id, (s.view.2, s.view.3)));
        if Some(want) != self.piece_vp_want.map(|w| w.0) {
            self.piece_vp_want = Some((want, Instant::now()));
        }
        let settled = self.piece_vp_want.is_some_and(|(_, t)| t.elapsed() >= Duration::from_millis(150));
        let same_piece = want.map(|w| w.0) == self.piece_vp.map(|v| v.0);
        if want != self.piece_vp && (settled || !same_piece) {
            if let Some((old, _)) = self.piece_vp {
                if want.map(|w| w.0) != Some(old) {
                    self.piece_send(e, old, VIEWPORT, 0.0, 0.0, 0, 0.0, 0.0, "");
                }
            }
            if let Some((id, (w, h))) = want {
                self.piece_send(e, id, VIEWPORT, w as f32, h as f32, 0, 0.0, 0.0, "");
            }
            self.piece_vp = want;
        }
        let mut shown: Vec<usize> = (0..self.cv().boxes.len()).filter(|&i| self.box_surface(e, i).is_some()).collect();
        if self.pane_piece(e).is_some() {
            shown.push(PANE);
        }
        let mut changed = false;
        for i in shown {
            let Some(s) = self.surface(e, i) else { continue };
            let Some(req) = by_id(e, s.id).and_then(|p| p.ui()) else { continue };
            changed = true;
            match req {
                crate::piece::UiReq::Menu(vx, vy, items) => {
                    let (x, y, _, _) = s.view;
                    let m = (x + (vx * s.k as f32) as i32, y + (vy * s.k as f32) as i32);
                    self.popup_piece(s.id, items, m);
                }
                crate::piece::UiReq::SetClipboard(t) => {
                    let _ = self.video.clipboard().set_clipboard_text(&t);
                }
                crate::piece::UiReq::WantClipboard => {
                    let t = self.video.clipboard().clipboard_text().unwrap_or_default();
                    self.piece_send(e, s.id, PASTE, 0.0, 0.0, 0, 0.0, 0.0, &t);
                }
            }
        }
        changed
    }

    /// Each frame: piece boxes of the shown patch whose inlets/outlets changed get new ports.
    pub(super) fn piece_ports(&mut self, e: &mut Engine) -> bool {
        if self.docs.is_empty() {
            return false;
        }
        let idx: Vec<usize> = (0..self.cv().boxes.len()).filter(|&i| of(e, &self.cv().boxes[i]).is_some()).collect();
        let mut changed = false;
        for i in idx {
            changed |= cvm(&mut self.docs, self.cur).sync_ports(e, i);
        }
        changed
    }

    /// The grip drag reached screen point `m`: the new view size, in patch pixels.
    fn grip_to(&mut self, e: &Engine, m: (i32, i32)) {
        let Some((i, id, _, _)) = self.piece_grip else { return };
        let c = self.cv();
        let Some(g) = self.geo(c, i, e) else { return };
        let bar = if by_id(e, id).and_then(|p| p.bar()).is_some() { BAR } else { 0 };
        let p = self.to_patch(m);
        let w = (p.0 - g.x).max(MIN_W);
        let h = (p.1 - g.y - GAP - bar).max(MIN_H);
        self.piece_grip = Some((i, id, w, h));
        self.dirty = true;
    }

    /// The grip drag ended: the piece takes the size, and the box text keeps it (its last
    /// two numbers replaced, as [term]'s text keeps its size).
    fn grip_done(&mut self, e: &Engine) {
        let Some((i, id, w, h)) = self.piece_grip.take() else { return };
        self.piece_send(e, id, RESIZE, w as f32, h as f32, 0, 0.0, 0.0, "");
        let c = cvm(&mut self.docs, self.cur);
        let Some(b) = c.boxes.get_mut(i) else { return };
        let mut words: Vec<String> = b.text.split_whitespace().map(String::from).collect();
        // drop the trailing numbers (at most two), keep the rest (class, url, ...)
        for _ in 0..2 {
            if words.len() > 1 && words.last().is_some_and(|w| w.parse::<f64>().is_ok()) {
                words.pop();
            }
        }
        words.push(w.to_string());
        words.push(h.to_string());
        let t = words.join(" ");
        if b.text != t {
            b.text = t;
            self.docs[self.cur].dirty = true;
        }
        self.dirty = true;
    }

    // ------------------------------------------------------------ the address field

    fn url_start(&mut self, e: &Engine, id: ObjId) {
        let url = by_id(e, id).and_then(|p| p.bar()).map(|b| b.0).unwrap_or_default();
        let text: Vec<char> = url.chars().collect();
        self.piece_url = Some(UrlEdit { id, cur: text.len(), text, all: true });
        self.dirty = true;
    }

    fn url_insert(&mut self, s: &str) {
        let Some(u) = &mut self.piece_url else { return };
        if u.all {
            u.text.clear();
            u.cur = 0;
            u.all = false;
        }
        for c in s.chars().filter(|c| !c.is_control()) {
            u.text.insert(u.cur, c);
            u.cur += 1;
        }
        self.dirty = true;
    }

    /// A key while the address field is being typed into.  True if taken.
    fn url_key(&mut self, e: &Engine, k: Keycode, ctrl: bool) -> bool {
        let Some(u) = &mut self.piece_url else { return false };
        match k {
            Keycode::Return | Keycode::KpEnter => {
                let (id, t): (ObjId, String) = (u.id, u.text.iter().collect());
                self.piece_url = None;
                self.piece_send(e, id, NAV, 0.0, 0.0, 0, 0.0, 0.0, &format!("go {}", t));
            }
            Keycode::Escape => self.piece_url = None,
            Keycode::Backspace => {
                if u.all {
                    u.text.clear();
                    u.cur = 0;
                } else if u.cur > 0 {
                    u.cur -= 1;
                    u.text.remove(u.cur);
                }
                u.all = false;
            }
            Keycode::Delete => {
                if u.all {
                    u.text.clear();
                    u.cur = 0;
                } else if u.cur < u.text.len() {
                    u.text.remove(u.cur);
                }
                u.all = false;
            }
            Keycode::Left => {
                u.cur = if u.all { 0 } else { u.cur.saturating_sub(1) };
                u.all = false;
            }
            Keycode::Right => {
                u.cur = if u.all { u.text.len() } else { (u.cur + 1).min(u.text.len()) };
                u.all = false;
            }
            Keycode::Home => {
                u.cur = 0;
                u.all = false;
            }
            Keycode::End => {
                u.cur = u.text.len();
                u.all = false;
            }
            Keycode::A if ctrl => u.all = true,
            Keycode::C if ctrl => {
                let t: String = u.text.iter().collect();
                let _ = self.video.clipboard().set_clipboard_text(&t);
            }
            Keycode::V if ctrl => {
                let t = self.video.clipboard().clipboard_text().unwrap_or_default();
                self.url_insert(&t);
            }
            // other shortcuts (Ctrl+S ...) still reach the editor
            _ if ctrl => return false,
            _ => {}
        }
        self.dirty = true;
        true
    }

    // ------------------------------------------------------------ events

    /// Give an event to a piece if it is one for it.  True if it was taken.
    pub(super) fn piece_event(&mut self, e: &mut Engine, ev: &Event) -> bool {
        if self.docs.is_empty() {
            return false;
        }
        if self.piece_focus.is_some_and(|id| by_id(e, id).is_none()) {
            self.piece_focus = None;
        }
        if self.piece_press.is_some_and(|(id, _, _)| by_id(e, id).is_none()) {
            self.piece_press = None;
        }
        if self.piece_url.as_ref().is_some_and(|u| by_id(e, u.id).is_none()) {
            self.piece_url = None;
        }
        if self.split_piece.is_some_and(|id| by_id(e, id).is_none()) {
            self.split_piece = None;
        }
        // a grip drag owns the mouse until it ends
        if self.piece_grip.is_some() {
            match *ev {
                Event::MouseMotion { x, y, .. } => {
                    self.mouse = (x, y);
                    self.grip_to(e, (x, y));
                    return true;
                }
                Event::MouseButtonUp { .. } => {
                    self.grip_done(e);
                    return true;
                }
                _ => {}
            }
        }
        // menus and dialogs over the box get their clicks
        if self.popup.is_some() && matches!(ev, Event::MouseButtonDown { .. } | Event::MouseButtonUp { .. } | Event::MouseWheel { .. }) && self.piece_press.is_none() {
            return false;
        }
        match *ev {
            // the pane's x closes it
            Event::MouseButtonDown { x, y, .. }
                if self.pane_piece(e).is_some() && self.in_other_pane((x, y)) && y < self.top() + LH + 4 && x >= self.area_right() - 3 * CW - 6 =>
            {
                self.split_piece = None;
                self.dirty = true;
                true
            }
            Event::MouseButtonDown { mouse_btn, x, y, .. } => {
                let m = (x, y);
                let s = self.surface_under(e, m);
                // a click outside the address field being typed into gives it up
                if self.piece_url.is_some() && !s.as_ref().is_some_and(|s| matches!(Self::bar_hit(s, m), Some(BarHit::Field)) && self.piece_url.as_ref().is_some_and(|u| u.id == s.id)) {
                    self.piece_url = None;
                    self.dirty = true;
                }
                let Some(s) = s else {
                    // a click outside takes the keys away
                    self.piece_focus_to(e, None);
                    return false;
                };
                // the grip resizes, selected or not
                if mouse_btn == MouseButton::Left && self.on_grip(&s, m) {
                    self.piece_focus_to(e, Some(s.id));
                    let (w, h) = by_id(e, s.id).and_then(|p| p.box_size()).unwrap_or((MIN_W as usize, MIN_H as usize));
                    self.piece_grip = Some((s.i, s.id, w as i32, h as i32));
                    return true;
                }
                // a selected box is the editor's (it keeps the keys for the editor)
                if s.i != PANE && self.sel.contains(&s.i) {
                    self.piece_focus_to(e, Some(s.id));
                    return false;
                }
                self.piece_focus_to(e, Some(s.id));
                if let Some(h) = Self::bar_hit(&s, m) {
                    if mouse_btn == MouseButton::Left {
                        let flags = by_id(e, s.id).and_then(|p| p.bar()).map(|b| b.1).unwrap_or(0);
                        match h {
                            BarHit::Back => self.piece_send(e, s.id, NAV, 0.0, 0.0, 0, 0.0, 0.0, "back"),
                            BarHit::Forward => self.piece_send(e, s.id, NAV, 0.0, 0.0, 0, 0.0, 0.0, "forward"),
                            BarHit::Reload => self.piece_send(e, s.id, NAV, 0.0, 0.0, 0, 0.0, 0.0, if flags & 4 != 0 { "stop" } else { "reload" }),
                            BarHit::Field => {
                                if self.piece_url.as_ref().is_some_and(|u| u.id == s.id) {
                                    // a second click puts the cursor at the end
                                    if let Some(u) = &mut self.piece_url {
                                        u.all = false;
                                        u.cur = u.text.len();
                                    }
                                } else {
                                    self.url_start(e, s.id);
                                }
                            }
                        }
                    }
                    self.dirty = true;
                    return true;
                }
                if !Self::in_view(&s, m) {
                    return false;
                }
                let Some((vx, vy)) = self.view_point(e, &s, m) else { return false };
                self.piece_press = Some((s.id, s.i, button(mouse_btn)));
                self.piece_send(e, s.id, DOWN, vx, vy, button(mouse_btn), 0.0, 0.0, "");
                true
            }
            Event::MouseMotion { x, y, .. } => {
                self.mouse = (x, y);
                let s = self.surface_under(e, (x, y));
                // entering a piece gives it the keys (as [term]); leaving doesn't take them
                let region = s.map(|s| s.id);
                if self.piece_hovered != Some(region) {
                    self.piece_hovered = Some(region);
                    if region.is_some() {
                        self.piece_focus_to(e, region);
                    }
                }
                if s.is_some_and(|s| s.bar.is_some_and(|b| Self::in_rect((x, y), b))) {
                    self.dirty = true;
                }
                if let Some((id, i, _)) = self.piece_press {
                    if let Some(s) = self.surface(e, i) {
                        if let Some((vx, vy)) = self.view_point(e, &s, (x, y)) {
                            self.piece_send(e, id, MOVE, vx, vy, 0, 0.0, 0.0, "");
                        }
                    }
                    return true;
                }
                if let Some(s) = s.filter(|s| (s.i == PANE || !self.sel.contains(&s.i)) && Self::in_view(s, (x, y))) {
                    if let Some((vx, vy)) = self.view_point(e, &s, (x, y)) {
                        self.piece_send(e, s.id, MOVE, vx, vy, 0, 0.0, 0.0, "");
                    }
                }
                false
            }
            Event::MouseButtonUp { mouse_btn, x, y, .. } => {
                let Some((id, i, b)) = self.piece_press else { return false };
                if b != button(mouse_btn) {
                    return true;
                }
                self.piece_press = None;
                let (vx, vy) = self.surface(e, i).and_then(|s| self.view_point(e, &s, (x, y))).unwrap_or((-1.0, -1.0));
                self.piece_send(e, id, UP, vx, vy, b, 0.0, 0.0, "");
                true
            }
            Event::MouseWheel { x, y, .. } => {
                let m = self.mouse;
                let Some(s) = self.surface_under(e, m).filter(|s| (s.i == PANE || !self.sel.contains(&s.i)) && Self::in_view(s, m)) else { return false };
                let Some((vx, vy)) = self.view_point(e, &s, m) else { return false };
                self.piece_send(e, s.id, WHEEL, vx, vy, 0, x as f32, -y as f32, "");
                true
            }
            Event::TextInput { ref text, .. } => {
                if self.piece_url.as_ref().is_some_and(|u| Some(u.id) == self.piece_focus) {
                    self.url_insert(text);
                    return true;
                }
                let Some(id) = self.piece_focus.filter(|&id| !self.piece_selected(id)) else { return false };
                self.piece_send(e, id, TEXT, 0.0, 0.0, 0, 0.0, 0.0, text);
                true
            }
            Event::KeyDown { keycode: Some(k), keymod, .. } | Event::KeyUp { keycode: Some(k), keymod, .. } => {
                let Some(id) = self.piece_focus else { return false };
                if self.piece_selected(id) {
                    return false;
                }
                let ctrl = keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD | Mod::LGUIMOD | Mod::RGUIMOD);
                let down = matches!(ev, Event::KeyDown { .. });
                if self.piece_url.as_ref().is_some_and(|u| u.id == id) {
                    return if down { self.url_key(e, k, ctrl) } else { true };
                }
                if ctrl && matches!(k, Keycode::E | Keycode::S | Keycode::Q | Keycode::W | Keycode::O | Keycode::N) {
                    if k == Keycode::E {
                        self.piece_focus_to(e, None);
                    }
                    return false;
                }
                // Ctrl+L: the address field, as in a browser
                if ctrl && k == Keycode::L && by_id(e, id).and_then(|p| p.bar()).is_some() {
                    if down {
                        self.url_start(e, id);
                    }
                    return true;
                }
                if ctrl && k == Keycode::V {
                    if down {
                        let t = self.video.clipboard().clipboard_text().unwrap_or_default();
                        self.piece_send(e, id, PASTE, 0.0, 0.0, 0, 0.0, 0.0, &t);
                    }
                    return true;
                }
                let kind = if down { KEY_DOWN } else { KEY_UP };
                self.piece_send(e, id, kind, 0.0, 0.0, 0, 0.0, 0.0, &k.name());
                true
            }
            _ => false,
        }
    }
}
