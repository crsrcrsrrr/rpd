//! The right-click menu, as in Pd: Properties, Open, Help for the box under the pointer
//! (Open where there is something to open: a subpatch, graph or abstraction; for [afile~],
//! its file in the FILES sidebar).

use super::*;

const ROW: i32 = LH + 6;
const W: i32 = 120;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Act {
    Props,
    Open,
    Help,
    /// on a cord
    Insert,
    DeleteCord,
}

pub(super) struct Popup {
    x: i32,
    y: i32,
    /// the box it's for (or the cord, when `cord`)
    idx: usize,
    cord: bool,
    items: Vec<(&'static str, Act)>,
}

impl Gui {
    pub(super) fn popup_open(&mut self, e: &Engine, i: usize, m: (i32, i32)) {
        let b = &self.cv().boxes[i];
        let openable = match b.kind {
            Kind::Sub => true,
            Kind::Obj => (b.inst.abstraction && b.sub.is_some()) || afile::of(e, b).is_some() || super::term::is_term(b),
            _ => false,
        };
        let mut items = vec![("Properties", Act::Props)];
        if openable {
            items.push(("Open", Act::Open));
        }
        items.push(("Help", Act::Help));
        let h = items.len() as i32 * ROW + 4;
        let x = m.0.min(self.fb.w - W - 2);
        let y = m.1.min(self.fb.h - h - 2);
        self.popup = Some(Popup { x, y, idx: i, cord: false, items });
    }

    /// The menu for cord `k`: Insert object, Delete.
    pub(super) fn popup_cord(&mut self, k: usize, m: (i32, i32)) {
        let items = vec![("Insert object", Act::Insert), ("Delete", Act::DeleteCord)];
        let h = items.len() as i32 * ROW + 4;
        let x = m.0.min(self.fb.w - W - 2);
        let y = m.1.min(self.fb.h - h - 2);
        self.popup = Some(Popup { x, y, idx: k, cord: true, items });
    }

    fn popup_hit(&self, m: (i32, i32)) -> Option<Act> {
        let p = self.popup.as_ref()?;
        if m.0 < p.x || m.0 >= p.x + W || m.1 < p.y + 2 {
            return None;
        }
        p.items.get(((m.1 - p.y - 2) / ROW) as usize).map(|it| it.1)
    }

    /// A click while the menu is up: run the item under it (if any) and close the menu.
    pub(super) fn popup_click(&mut self, e: &mut Engine, m: (i32, i32)) {
        let act = self.popup_hit(m);
        let Some(p) = self.popup.take() else { return };
        let Some(act) = act else { return };
        let i = p.idx;
        if p.cord {
            match act {
                Act::Insert => self.insert_new_on_cord(e, i),
                Act::DeleteCord => {
                    if i < self.cv().conns.len() {
                        cvm(&mut self.docs, self.cur).disconnect(e, i);
                        self.docs[self.cur].dirty = true;
                    }
                    self.sel_conn = None;
                }
                _ => {}
            }
            return;
        }
        let Some(b) = self.cv().boxes.get(i) else { return };
        match act {
            Act::Props => {
                self.sel = vec![i];
                self.sel_conn = None;
                self.insp = true;
            }
            Act::Open => {
                if super::term::is_term(b) {
                    self.term_open_in_split(i);
                } else if let Some(a) = afile::of(e, b) {
                    let path = a.path.clone();
                    if let Some(dir) = path.parent() {
                        self.files.show_file(dir, &path);
                    }
                } else if b.sub.is_some() {
                    self.docs[self.cur].view.push(i);
                    self.reset_view_state();
                }
            }
            Act::Help => {
                let name = match b.kind {
                    Kind::Msg => "message".to_string(),
                    Kind::Float => "floatatom".to_string(),
                    Kind::Symbol => "symbolatom".to_string(),
                    Kind::List => "listbox".to_string(),
                    Kind::Text => "text".to_string(),
                    Kind::Sub if b.text.starts_with("pd") => "pd".to_string(),
                    Kind::Sub => "array".to_string(),
                    _ => b.class(),
                };
                self.open_help(e, &name);
            }
            Act::Insert | Act::DeleteCord => {}
        }
    }

    pub(super) fn draw_popup(&mut self) {
        let Some(p) = &self.popup else { return };
        let (x, y) = (p.x, p.y);
        let h = p.items.len() as i32 * ROW + 4;
        let hot = self.popup_hit(self.mouse);
        let items = p.items.clone();
        self.fb.fill(x, y, W, h, rgb(20, 20, 20));
        self.fb.rect(x, y, W, h, BAR_LINE, 1);
        for (k, (label, act)) in items.iter().enumerate() {
            let ry = y + 2 + k as i32 * ROW;
            let on = hot == Some(*act);
            if on {
                self.fb.fill(x + 1, ry, W - 2, ROW, SEL);
            }
            self.font.text(&mut self.fb, x + 10, ry + (ROW - LH) / 2, label, if on { BADGE_TEXT } else { FG }, 1);
        }
    }
}
