//! The text dock: an editor for the contents of [text define], [qlist] and [textfile],
//! docked at the right of the window (Pd opens a text window for these).
//!
//! - Open it with the t box right of the object (any mode), a run-mode click on the
//!   object, or a `click` message to it; `close` (or the t box again) closes it.
//! - The contents show as Pd's text window shows them: one `;`-terminated message a line.
//!   Until you edit, the dock follows the buffer live.
//! - Click in the dock to type into it (a click outside gives the keys back to the patch).
//!   Ctrl+S (or the "apply" button) puts the text back into the object; Esc closes, and
//!   asks for a second Esc if there are unapplied edits.

use super::*;
use crate::objects::text::{buf_lines, parse_buf};

pub(super) struct TextDock {
    pub id: ObjId,
    pub title: String,
    /// the text being edited, a String per line
    pub lines: Vec<String>,
    /// cursor: line, character column
    pub cur: (usize, usize),
    /// first line shown, first column shown
    pub scroll: (usize, usize),
    /// edited since the last apply / load
    pub dirty: bool,
    /// has the keys
    pub focus: bool,
    /// Esc was pressed with unapplied edits (a second one discards them)
    pub warn: bool,
    /// the buffer as last loaded (to follow it live)
    pub seen: Vec<Atom>,
    /// bumped on every change (for the redraw hash)
    pub rev: u64,
}

impl TextDock {
    fn chars(&self, l: usize) -> usize {
        self.lines.get(l).map(|s| s.chars().count()).unwrap_or(0)
    }

    fn byte(&self, l: usize, c: usize) -> usize {
        let s = &self.lines[l];
        s.char_indices().nth(c).map(|x| x.0).unwrap_or(s.len())
    }

    fn changed(&mut self) {
        self.dirty = true;
        self.warn = false;
        self.rev += 1;
    }

    fn insert(&mut self, t: &str) {
        for (k, part) in t.split('\n').enumerate() {
            if k > 0 {
                self.newline();
            }
            let part: String = part.chars().filter(|c| *c != '\r').map(|c| if c == '\t' { ' ' } else { c }).collect();
            let (l, c) = self.cur;
            let b = self.byte(l, c);
            self.lines[l].insert_str(b, &part);
            self.cur.1 += part.chars().count();
        }
        self.changed();
    }

    fn newline(&mut self) {
        let (l, c) = self.cur;
        let b = self.byte(l, c);
        let rest = self.lines[l].split_off(b);
        self.lines.insert(l + 1, rest);
        self.cur = (l + 1, 0);
        self.changed();
    }

    fn backspace(&mut self) {
        let (l, c) = self.cur;
        if c > 0 {
            let b0 = self.byte(l, c - 1);
            let b1 = self.byte(l, c);
            self.lines[l].replace_range(b0..b1, "");
            self.cur.1 -= 1;
        } else if l > 0 {
            let s = self.lines.remove(l);
            let n = self.chars(l - 1);
            self.lines[l - 1].push_str(&s);
            self.cur = (l - 1, n);
        } else {
            return;
        }
        self.changed();
    }

    fn delete(&mut self) {
        let (l, c) = self.cur;
        if c < self.chars(l) {
            let b0 = self.byte(l, c);
            let b1 = self.byte(l, c + 1);
            self.lines[l].replace_range(b0..b1, "");
        } else if l + 1 < self.lines.len() {
            let s = self.lines.remove(l + 1);
            self.lines[l].push_str(&s);
        } else {
            return;
        }
        self.changed();
    }

    fn text(&self) -> String {
        self.lines.join("\n")
    }
}

impl Gui {
    /// Open the dock on object `id` (or close it, if it is already showing `id`'s text).
    pub(super) fn tdock_open(&mut self, e: &Engine, id: ObjId, toggle: bool) {
        if self.tdock.as_ref().is_some_and(|d| d.id == id) {
            if toggle {
                self.tdock_close(true);
            } else if let Some(d) = &mut self.tdock {
                d.focus = true;
            }
            return;
        }
        let Some(t) = e.obj_ref(id).and_then(|o| o.text_buf()) else { return };
        let seen = t.borrow().clone();
        let title = self.box_text_of(id).unwrap_or_else(|| "text".into());
        self.tdock = Some(TextDock { id, title, lines: buf_lines(&seen), cur: (0, 0), scroll: (0, 0), dirty: false, focus: true, warn: false, seen, rev: 0 });
        self.dirty = true;
    }

    /// Close the dock; with unapplied edits only when `force` (else warn first).
    pub(super) fn tdock_close(&mut self, force: bool) {
        if let Some(d) = &mut self.tdock {
            if d.dirty && !force && !d.warn {
                d.warn = true;
                d.rev += 1;
                return;
            }
        }
        self.tdock = None;
        self.dirty = true;
    }

    /// The text of the box (in any open patch) whose object is `id`.
    fn box_text_of(&self, id: ObjId) -> Option<String> {
        fn find(c: &CanvasD, id: ObjId) -> Option<String> {
            for b in &c.boxes {
                if b.inst.main == Some(id) {
                    return Some(b.text.clone());
                }
                if let Some(s) = b.sub.as_ref().and_then(|s| find(s, id)) {
                    return Some(s);
                }
            }
            None
        }
        self.docs.iter().find_map(|d| find(&d.root, id))
    }

    /// Put the edited text back into the object.
    fn tdock_apply(&mut self, e: &mut Engine) {
        let Some(d) = &mut self.tdock else { return };
        let Some(t) = e.obj_ref(d.id).and_then(|o| o.text_buf()) else { return };
        let atoms = parse_buf(&d.text());
        *t.borrow_mut() = atoms.clone();
        d.seen = atoms;
        d.dirty = false;
        d.warn = false;
        d.rev += 1;
        self.dirty = true;
    }

    /// Each frame: pick up open / close requests from the patch and follow the buffer.
    pub(super) fn tdock_poll(&mut self, e: &mut Engine) {
        for (id, open) in std::mem::take(&mut e.w.text_edit) {
            if open {
                self.tdock_open(e, id, false);
            } else if self.tdock.as_ref().is_some_and(|d| d.id == id) {
                self.tdock_close(true);
            }
        }
        let Some(d) = &mut self.tdock else { return };
        let Some(t) = e.obj_ref(d.id).and_then(|o| o.text_buf()) else {
            // the object is gone
            self.tdock = None;
            self.dirty = true;
            return;
        };
        if !d.dirty && *t.borrow() != d.seen {
            d.seen = t.borrow().clone();
            d.lines = buf_lines(&d.seen);
            d.cur.0 = d.cur.0.min(d.lines.len() - 1);
            d.cur.1 = d.cur.1.min(d.chars(d.cur.0));
            d.rev += 1;
            self.dirty = true;
        }
    }

    pub(super) fn tdock_hash(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        if let Some(d) = &self.tdock {
            (d.id, d.rev, d.cur, d.scroll, d.focus).hash(h);
        }
    }

    /// The text dock's rectangle (x, y, w, h): the right column, its lower half when the
    /// Gem dock is there too.
    pub(super) fn tdock_rect(&self) -> (i32, i32, i32, i32) {
        let top = self.top();
        let (x, w, h) = (self.area_right(), self.dock_w(), self.fb.h - top - self.con_h());
        if self.gem_dock {
            (x, top + h / 2, w, h - h / 2)
        } else {
            (x, top, w, h)
        }
    }

    fn tdock_buttons(&self) -> [(i32, i32, i32, i32); 2] {
        let (x, y, w, _) = self.tdock_rect();
        let close = (x + w - 5 * CW - 12, y + 2, 5 * CW + 8, LH + 2);
        let apply = (close.0 - 5 * CW - 14, y + 2, 5 * CW + 8, LH + 2);
        [apply, close]
    }

    fn tdock_body(&self) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = self.tdock_rect();
        let hh = LH + 8;
        (x + 8, y + hh, (w - 16).max(CW), (h - hh - 4).max(LH))
    }

    pub(super) fn in_tdock(&self, m: (i32, i32)) -> bool {
        self.tdock.is_some() && Self::in_rect(m, self.tdock_rect())
    }

    pub(super) fn draw_tdock(&mut self) {
        let Some(d) = &self.tdock else { return };
        let (x, y, w, h) = self.tdock_rect();
        let (bx, by, bw, bh) = self.tdock_body();
        let rows = (bh / LH).max(1) as usize;
        let cols = (bw / CW).max(1) as usize;
        // keep the cursor in view
        let mut scroll = d.scroll;
        if d.cur.0 < scroll.0 {
            scroll.0 = d.cur.0;
        } else if d.cur.0 >= scroll.0 + rows {
            scroll.0 = d.cur.0 + 1 - rows;
        }
        if d.cur.1 < scroll.1 {
            scroll.1 = d.cur.1;
        } else if d.cur.1 >= scroll.1 + cols {
            scroll.1 = d.cur.1 + 1 - cols;
        }
        let title = format!("{}{}", d.title, if d.dirty { " *" } else { "" });
        let status = if d.warn { Some("unapplied edits: Esc again discards, Ctrl+S applies") } else { None };
        let lines: Vec<String> = d.lines.iter().skip(scroll.0).take(rows).map(|l| l.chars().skip(scroll.1).take(cols).collect()).collect();
        let (cur, focus, dirty) = (d.cur, d.focus, d.dirty);
        if let Some(d) = &mut self.tdock {
            d.scroll = scroll;
        }
        self.fb.set_clip(x, y, w, h);
        self.fb.fill(x, y, w, h, BG);
        self.fb.fill(x, y, 1, h, BAR_LINE);
        if self.gem_dock {
            self.fb.fill(x, y, w, 1, BAR_LINE);
        }
        if focus {
            self.fb.rect(x + 1, y, w - 1, h, SEL, 2);
        }
        let [apply, close] = self.tdock_buttons();
        self.fb.set_clip(x, y, apply.0 - x - 4, h);
        self.font.text(&mut self.fb, x + 8, y + 3, &title, if dirty { FG } else { DIM }, 1);
        self.fb.set_clip(x, y, w, h);
        for (r, label) in [(apply, "apply"), (close, "close")] {
            let col = if label == "apply" && !dirty { BAR_LINE } else { DIM };
            self.fb.rect(r.0, r.1, r.2, r.3, col, 1);
            self.font.text(&mut self.fb, r.0 + 4, r.1 + 1, label, if col == DIM { FG } else { DIM }, 1);
        }
        self.fb.set_clip(bx, by, bw, bh);
        for (k, l) in lines.iter().enumerate() {
            self.font.text(&mut self.fb, bx, by + k as i32 * LH, l, FG, 1);
        }
        if focus && cur.0 >= scroll.0 && cur.0 < scroll.0 + rows {
            let cx = bx + (cur.1 - scroll.1) as i32 * CW;
            let cy = by + (cur.0 - scroll.0) as i32 * LH;
            self.fb.fill(cx, cy + 1, 2, LH - 2, SEL);
        }
        if let Some(s) = status {
            self.fb.set_clip(x, y, w, h);
            self.fb.fill(x + 2, y + h - LH - 4, w - 4, LH + 2, BAR_LINE);
            self.font.text(&mut self.fb, x + 8, y + h - LH - 3, s, FG, 1);
        }
        self.fb.no_clip();
    }

    /// A click (`what` 0) in the dock.  true if it was the dock's.
    pub(super) fn tdock_down(&mut self, e: &mut Engine, m: (i32, i32)) -> bool {
        if self.tdock.is_none() {
            return false;
        }
        if !self.in_tdock(m) {
            if let Some(d) = &mut self.tdock {
                d.focus = false;
            }
            return false;
        }
        let [apply, close] = self.tdock_buttons();
        if Self::in_rect(m, close) {
            self.tdock_close(false);
            return true;
        }
        if Self::in_rect(m, apply) {
            self.tdock_apply(e);
            return true;
        }
        let (bx, by, ..) = self.tdock_body();
        let d = self.tdock.as_mut().unwrap();
        d.focus = true;
        if m.1 >= by {
            let l = (d.scroll.0 + ((m.1 - by) / LH) as usize).min(d.lines.len() - 1);
            let c = (d.scroll.1 as i32 + ((m.0 - bx + CW / 2) / CW).max(0)) as usize;
            d.cur = (l, c.min(d.chars(l)));
        }
        d.rev += 1;
        self.dirty = true;
        true
    }

    pub(super) fn tdock_wheel(&mut self, dy: i32) {
        let rows = (self.tdock_body().3 / LH).max(1) as usize;
        if let Some(d) = &mut self.tdock {
            let n = d.lines.len();
            let s = (d.scroll.0 as i32 + dy * 3).clamp(0, n.saturating_sub(1) as i32) as usize;
            // the drawing keeps the cursor in view: move it along
            d.scroll.0 = s;
            if d.cur.0 < s {
                d.cur.0 = s;
            } else if d.cur.0 >= s + rows {
                d.cur.0 = s + rows - 1;
            }
            d.cur.1 = d.cur.1.min(d.chars(d.cur.0));
            d.rev += 1;
        }
    }

    pub(super) fn tdock_text(&mut self, s: &str) -> bool {
        match &mut self.tdock {
            Some(d) if d.focus => {
                d.insert(s);
                true
            }
            _ => false,
        }
    }

    pub(super) fn tdock_key(&mut self, e: &mut Engine, k: Keycode, ctrl: bool) -> bool {
        if !self.tdock.as_ref().is_some_and(|d| d.focus) {
            return false;
        }
        let rows = (self.tdock_body().3 / LH).max(1) as usize;
        match (k, ctrl) {
            (Keycode::S, true) | (Keycode::Return, true) => {
                self.tdock_apply(e);
                return true;
            }
            (Keycode::Escape, _) => {
                self.tdock_close(false);
                return true;
            }
            (Keycode::V, true) => {
                if let Ok(s) = self.video.clipboard().clipboard_text() {
                    self.tdock.as_mut().unwrap().insert(&s);
                }
                return true;
            }
            (Keycode::C, true) => {
                // no selection: copies the whole text
                let s = self.tdock.as_ref().unwrap().text();
                let _ = self.video.clipboard().set_clipboard_text(&s);
                return true;
            }
            _ => {}
        }
        let d = self.tdock.as_mut().unwrap();
        let last = d.lines.len() - 1;
        match k {
            Keycode::Return | Keycode::KpEnter => d.newline(),
            Keycode::Backspace => d.backspace(),
            Keycode::Delete => d.delete(),
            Keycode::Left => {
                if d.cur.1 > 0 {
                    d.cur.1 -= 1;
                } else if d.cur.0 > 0 {
                    d.cur.0 -= 1;
                    d.cur.1 = d.chars(d.cur.0);
                }
            }
            Keycode::Right => {
                if d.cur.1 < d.chars(d.cur.0) {
                    d.cur.1 += 1;
                } else if d.cur.0 < last {
                    d.cur = (d.cur.0 + 1, 0);
                }
            }
            Keycode::Up => d.cur.0 = d.cur.0.saturating_sub(1),
            Keycode::Down => d.cur.0 = (d.cur.0 + 1).min(last),
            Keycode::PageUp => d.cur.0 = d.cur.0.saturating_sub(rows),
            Keycode::PageDown => d.cur.0 = (d.cur.0 + rows).min(last),
            Keycode::Home if ctrl => d.cur = (0, 0),
            Keycode::End if ctrl => d.cur = (last, d.chars(last)),
            Keycode::Home => d.cur.1 = 0,
            Keycode::End => d.cur.1 = d.chars(d.cur.0),
            Keycode::Tab => d.insert(" "),
            // other Ctrl shortcuts (save, undo...) stay with the editor
            _ if ctrl => return false,
            _ => {}
        }
        let d = self.tdock.as_mut().unwrap();
        d.cur.1 = d.cur.1.min(d.chars(d.cur.0));
        d.rev += 1;
        true
    }

    /// Is box `b` a text object (it gets a t box)?
    pub(super) fn has_text_buf(e: &Engine, b: &BoxD) -> Option<ObjId> {
        let id = b.inst.main?;
        (b.kind == Kind::Obj && e.obj_ref(id)?.text_buf().is_some()).then_some(id)
    }

    /// The text object whose t box is at patch point `p`.
    pub(super) fn tbox_hit(&self, e: &Engine, p: (i32, i32)) -> Option<ObjId> {
        let c = self.cv();
        (0..c.boxes.len()).rev().find_map(|i| {
            let id = Self::has_text_buf(e, &c.boxes[i])?;
            let g = self.geo(c, i, e)?;
            let x = g.x + g.w + VGAP;
            (p.0 >= x && p.0 < x + VBOX && p.1 >= g.y && p.1 < g.y + VBOX).then_some(id)
        })
    }
}
