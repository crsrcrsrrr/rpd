//! [term] in the editor: a shell on a pseudo-terminal (portable-pty: openpty on Linux and
//! macOS, ConPTY on Windows), its output kept by a VT100/xterm screen model (vt100) and
//! drawn in the box, under a header line with the box's text.
//!
//! - Run mode: click the terminal to type into it (keys go to the shell, Ctrl+C included);
//!   click outside to stop.  The wheel scrolls back.  A shell that has exited restarts on
//!   the next click.
//! - Edit mode: drag the box's bottom-right corner to resize it; the size is kept in the
//!   box's text, [term <cols> <rows>].
//! - Right-click, Open: the terminal fills the split view's right pane (and gets that
//!   pane's size) until the pane's x is clicked.
//! - Each line the shell prints goes out of the object's outlet; messages sent into the
//!   object are typed as lines (objects/term.rs).

use super::*;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::sync::mpsc::{channel, Receiver};

pub(super) const DEF_COLS: u16 = 64;
pub(super) const DEF_ROWS: u16 = 14;
const SCROLLBACK: usize = 2000;
/// the resize handle at the box's bottom-right corner (patch units)
pub(super) const GRIP: i32 = 8;

pub(super) struct TermView {
    parser: vt100::Parser,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    rx: Receiver<Vec<u8>>,
    /// rows, cols the pty has now
    size: (u16, u16),
    /// output since the last newline, escape sequences removed (for the outlet)
    line: Vec<u8>,
    esc: Esc,
    /// a carriage return just came: unless a newline follows, the line starts over
    cr: bool,
    pub(super) exited: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Esc {
    None,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap()
}

/// The shell to run: $SHELL (or /bin/sh); on Windows %COMSPEC% (or cmd.exe).
fn shell() -> CommandBuilder {
    #[cfg(windows)]
    let sh = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
    #[cfg(not(windows))]
    let sh = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
    CommandBuilder::new(sh)
}

/// The box's size in characters, from its text: [term <cols> <rows>].
pub(super) fn dims(b: &BoxD) -> (u16, u16) {
    let mut w = b.text.split_whitespace().skip(1).map(|t| t.parse::<f32>().ok());
    let cols = w.next().flatten().map(|v| v as u16).filter(|&v| v >= 8).unwrap_or(DEF_COLS).min(400);
    let rows = w.next().flatten().map(|v| v as u16).filter(|&v| v >= 2).unwrap_or(DEF_ROWS).min(200);
    (cols, rows)
}

/// Default terminal font size (px): the editor's 12, plus 2 (user's choice).
pub(super) const TERM_PX: f32 = 14.0;

/// A terminal character cell (patch units) at font size `px`: Liberation Mono's advance is
/// 0.6 em; lines a third taller than the font.
pub(super) fn cell(px: f32) -> (i32, i32) {
    (((px * 0.6).round() as i32).max(3), ((px * 4.0 / 3.0).round() as i32).max(6))
}

/// The box's size in patch units: a header line, then the terminal at font size `px`.
pub(super) fn size(b: &BoxD, px: f32) -> (i32, i32) {
    let (c, r) = dims(b);
    let (cw, lh) = cell(px);
    (c as i32 * cw + 6, r as i32 * lh + LH + 6)
}

pub(super) fn is_term(b: &BoxD) -> bool {
    b.kind == Kind::Obj && b.class() == "term"
}

impl TermView {
    pub(super) fn spawn(rows: u16, cols: u16, cwd: Option<&std::path::Path>) -> Result<TermView, String> {
        let pty = native_pty_system();
        let pair = pty.openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }).map_err(|e| e.to_string())?;
        let mut cmd = shell();
        if let Some(d) = cwd.filter(|d| d.is_dir()) {
            cmd.cwd(d);
        }
        cmd.env("TERM", "xterm-256color");
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("rpd term".into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(TermView { parser: vt100::Parser::new(nz(rows), nz(cols), SCROLLBACK), writer, master: pair.master, child, rx, size: (rows, cols), line: vec![], esc: Esc::None, cr: false, exited: false })
    }

    /// Take in the shell's output.  Returns whether anything changed, and the lines
    /// completed since (escape sequences removed).
    pub(super) fn poll(&mut self) -> (bool, Vec<String>) {
        let mut changed = false;
        let mut lines = vec![];
        while let Ok(bytes) = self.rx.try_recv() {
            changed = true;
            self.parser.process(&bytes);
            for &b in &bytes {
                if self.cr && self.esc == Esc::None && b != b'\n' && b != b'\r' {
                    self.line.clear();
                }
                if self.esc == Esc::None {
                    self.cr = b == b'\r';
                }
                self.esc = match (self.esc, b) {
                    (Esc::None, 0x1b) => Esc::Esc,
                    (Esc::None, b'\n') => {
                        lines.push(String::from_utf8_lossy(&self.line).trim_end().to_string());
                        self.line.clear();
                        Esc::None
                    }
                    (Esc::None, b'\r') => Esc::None,
                    (Esc::None, 0x08) => {
                        self.line.pop();
                        Esc::None
                    }
                    (Esc::None, b) => {
                        if (b >= 0x20 || b == b'\t') && self.line.len() < 4096 {
                            self.line.push(b);
                        }
                        Esc::None
                    }
                    (Esc::Esc, b'[') => Esc::Csi,
                    (Esc::Esc, b']') => Esc::Osc,
                    (Esc::Esc, _) => Esc::None,
                    (Esc::Csi, 0x40..=0x7e) => Esc::None,
                    (Esc::Csi, _) => Esc::Csi,
                    (Esc::Osc, 0x07) => Esc::None,
                    (Esc::Osc, 0x1b) => Esc::OscEsc,
                    (Esc::Osc, _) => Esc::Osc,
                    (Esc::OscEsc, _) => Esc::None,
                };
            }
        }
        if !self.exited && matches!(self.child.try_wait(), Ok(Some(_))) {
            self.exited = true;
            changed = true;
        }
        (changed, lines.into_iter().filter(|l| !l.is_empty()).collect())
    }

    pub(super) fn write(&mut self, b: &[u8]) {
        if self.parser.screen().scrollback() > 0 {
            self.parser.screen_mut().set_scrollback(0);
        }
        let _ = self.writer.write_all(b);
        let _ = self.writer.flush();
    }

    pub(super) fn resize(&mut self, rows: u16, cols: u16) {
        let (rows, cols) = (rows.max(2), cols.max(8));
        if self.size == (rows, cols) {
            return;
        }
        self.size = (rows, cols);
        let _ = self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
        self.parser.screen_mut().set_size(nz(rows), nz(cols));
    }

    pub(super) fn scroll(&mut self, dy: i32) {
        let s = self.parser.screen().scrollback() as i64 - dy as i64 * 3;
        self.parser.screen_mut().set_scrollback(s.max(0) as usize);
    }

    fn app_cursor(&self) -> bool {
        self.parser.screen().application_cursor()
    }
}

impl Drop for TermView {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// xterm's 16 colours.
const PALETTE: [Color; 16] = [
    rgb(0, 0, 0),
    rgb(205, 49, 49),
    rgb(13, 188, 121),
    rgb(229, 229, 16),
    rgb(36, 114, 200),
    rgb(188, 63, 188),
    rgb(17, 168, 205),
    rgb(229, 229, 229),
    rgb(102, 102, 102),
    rgb(241, 76, 76),
    rgb(35, 209, 139),
    rgb(245, 245, 67),
    rgb(59, 142, 234),
    rgb(214, 112, 214),
    rgb(41, 184, 219),
    rgb(255, 255, 255),
];
const TBG: Color = rgb(10, 10, 10);
const TFG: Color = rgb(215, 215, 215);

fn color(c: vt100::Color, fg: bool, bold: bool) -> Option<Color> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(i) => Some(match i {
            0..=7 if fg && bold => PALETTE[i as usize + 8],
            0..=15 => PALETTE[i as usize],
            16..=231 => {
                let i = i - 16;
                let v = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
                rgb(v(i / 36), v((i / 6) % 6), v(i % 6))
            }
            _ => {
                let g = 8 + (i - 232) * 10;
                rgb(g, g, g)
            }
        }),
        vt100::Color::Rgb(r, g, b) => Some(rgb(r, g, b)),
    }
}

/// What a key sends to the shell (None: not for the terminal).
fn key_bytes(k: Keycode, ctrl: bool, shift: bool, app_cursor: bool) -> Option<Vec<u8>> {
    let csi = |s: &str| Some(format!("\x1b{}{}", if app_cursor { "O" } else { "[" }, s).into_bytes());
    let tilde = |n: u8| Some(format!("\x1b[{}~", n).into_bytes());
    Some(match k {
        Keycode::Return | Keycode::KpEnter => b"\r".to_vec(),
        Keycode::Backspace => vec![0x7f],
        Keycode::Tab if shift => b"\x1b[Z".to_vec(),
        Keycode::Tab => b"\t".to_vec(),
        Keycode::Escape => vec![0x1b],
        // Shift+Up / Down page (as Page Up / Down)
        Keycode::Up if shift => return tilde(5),
        Keycode::Down if shift => return tilde(6),
        Keycode::Up => return csi("A"),
        Keycode::Down => return csi("B"),
        Keycode::Right => return csi("C"),
        Keycode::Left => return csi("D"),
        Keycode::Home => return csi("H"),
        Keycode::End => return csi("F"),
        Keycode::Insert => return tilde(2),
        Keycode::Delete => return tilde(3),
        Keycode::PageUp => return tilde(5),
        Keycode::PageDown => return tilde(6),
        _ if ctrl => {
            let n = k.into_i32();
            match n {
                0x61..=0x7a => vec![(n - 0x60) as u8],
                0x5b => vec![0x1b],
                0x5c => vec![0x1c],
                0x5d => vec![0x1d],
                0x20 | 0x32 => vec![0],
                _ => return None,
            }
        }
        _ => return None,
    })
}

impl Gui {
    /// The engine object of box `i` of the shown canvas, if it is a [term].
    pub(super) fn term_id(&self, i: usize) -> Option<ObjId> {
        let b = self.cv().boxes.get(i)?;
        is_term(b).then_some(b.inst.main).flatten()
    }

    /// The terminal for [term] object `id`, started if need be (at `rows` x `cols`).
    fn term_view(&mut self, id: ObjId, rows: u16, cols: u16) -> Option<&mut TermView> {
        if !self.terms.contains_key(&id) {
            let cwd = self.docs[self.cur].path.parent().map(|p| p.to_path_buf());
            match TermView::spawn(rows, cols, cwd.as_deref()) {
                Ok(t) => {
                    self.terms.insert(id, t);
                }
                Err(err) => {
                    self.toasts.push((format!("term: {}", err), Instant::now(), None));
                    return None;
                }
            }
        }
        self.terms.get_mut(&id)
    }

    /// Each frame: shells' output in, lines out of the objects, lines sent into the
    /// objects typed; terminals whose object is gone closed.  True if one changed.
    pub(super) fn term_poll(&mut self, e: &mut Engine) -> bool {
        self.term_autostart(e);
        for (id, text) in std::mem::take(&mut e.w.term_in) {
            if let Some(t) = self.terms.get_mut(&id) {
                let mut b = text.into_bytes();
                b.push(b'\r');
                t.write(&b);
            }
        }
        if self.terms.is_empty() {
            return false;
        }
        self.terms.retain(|&id, _| e.obj_ref(id).is_some() && e.name(id) == "term");
        if self.term_focus.is_some_and(|id| !self.terms.contains_key(&id)) {
            self.term_focus = None;
        }
        if self.split_term.is_some_and(|id| e.obj_ref(id).is_none() || e.name(id) != "term") {
            self.split_term = None;
        }
        let mut changed = false;
        let ids: Vec<ObjId> = self.terms.keys().copied().collect();
        for id in ids {
            let (c, lines) = self.terms.get_mut(&id).unwrap().poll();
            changed |= c;
            for l in lines {
                e.deliver(id, 0, Msg::anything("__termline", crate::objects::term::line_atoms(&l)));
            }
        }
        changed
    }

    /// Start the shell of every [term] in the open patches (subpatches included) as soon as
    /// the box exists, so it runs, and takes messages, without being clicked first.
    fn term_autostart(&mut self, e: &Engine) {
        fn walk(c: &CanvasD, cwd: &Option<std::path::PathBuf>, out: &mut Vec<(ObjId, u16, u16, Option<std::path::PathBuf>)>) {
            for b in &c.boxes {
                if let Some(sub) = &b.sub {
                    walk(sub, cwd, out);
                }
                if is_term(b) {
                    if let Some(id) = b.inst.main {
                        let (cols, rows) = dims(b);
                        out.push((id, rows, cols, cwd.clone()));
                    }
                }
            }
        }
        let mut found = vec![];
        for d in &self.docs {
            let cwd = d.path.parent().map(|p| p.to_path_buf());
            walk(&d.root, &cwd, &mut found);
        }
        for (id, rows, cols, cwd) in found {
            if self.term_started.contains(&id) || self.terms.contains_key(&id) || e.obj_ref(id).is_none() {
                continue;
            }
            self.term_started.insert(id);
            match TermView::spawn(rows, cols, cwd.as_deref()) {
                Ok(t) => {
                    self.terms.insert(id, t);
                }
                Err(err) => self.toasts.push((format!("term: {}", err), Instant::now(), None)),
            }
        }
        self.term_started.retain(|&id| e.obj_ref(id).is_some());
    }

    /// Keys while a terminal has the focus.  False: not taken (no terminal focused).
    pub(super) fn term_key(&mut self, k: Keycode, ctrl: bool, shift: bool) -> bool {
        let Some(id) = self.term_focus else { return false };
        let Some(t) = self.terms.get_mut(&id) else {
            self.term_focus = None;
            return false;
        };
        // Ctrl+Shift+V pastes; other Ctrl+Shift keys stay the editor's
        if ctrl && shift {
            if k == Keycode::V {
                if let Ok(s) = self.video.clipboard().clipboard_text() {
                    t.write(s.as_bytes());
                }
                return true;
            }
            return false;
        }
        if let Some(b) = key_bytes(k, ctrl, shift, t.app_cursor()) {
            t.write(&b);
        }
        true
    }

    /// Typed text while a terminal has the focus.
    pub(super) fn term_text(&mut self, s: &str) -> bool {
        let Some(id) = self.term_focus else { return false };
        match self.terms.get_mut(&id) {
            Some(t) => {
                t.write(s.as_bytes());
                true
            }
            None => false,
        }
    }

    /// A run-mode click on [term] box `i`: focus it (restarting an exited shell).
    pub(super) fn term_click(&mut self, i: usize) {
        let Some(id) = self.term_id(i) else { return };
        let (cols, rows) = dims(&self.cv().boxes[i]);
        if self.terms.get(&id).is_some_and(|t| t.exited) {
            self.terms.remove(&id);
        }
        if self.term_view(id, rows, cols).is_some() {
            self.term_focus = Some(id);
        }
    }

    pub(super) fn term_wheel(&mut self, id: ObjId, dy: i32) {
        if let Some(t) = self.terms.get_mut(&id) {
            t.scroll(dy);
        }
    }

    /// The [term] box under patch point `p` and whether `p` is on its resize grip.
    pub(super) fn term_at(&self, e: &Engine, p: (i32, i32)) -> Option<(usize, bool)> {
        let c = self.cv();
        let i = self.hit_box(c, p, e)?;
        // a [term] shown in the split pane is an ordinary box here (no screen, no grip)
        if !is_term(&c.boxes[i]) || self.term_in_pane(&c.boxes[i]) {
            return None;
        }
        let g = self.geo(c, i, e)?;
        let grip = p.0 >= g.x + g.w - GRIP && p.1 >= g.y + g.h - GRIP;
        Some((i, grip))
    }

    /// Resizing [term] box `i` to reach patch point `p`: its text becomes
    /// [term <cols> <rows>] (the object itself stays, so the shell keeps running).
    pub(super) fn term_resize_to(&mut self, e: &Engine, i: usize, p: (i32, i32)) {
        let Some(g) = self.geo(self.cv(), i, e) else { return };
        let (cw, lh) = cell(self.term_px);
        let cols = (((p.0 - g.x - 6) / cw).max(8) as u16).min(400);
        let rows = (((p.1 - g.y - 6 - LH) / lh).max(2) as u16).min(200);
        let c = cvm(&mut self.docs, self.cur);
        let b = &mut c.boxes[i];
        let mut words: Vec<String> = b.text.split_whitespace().map(|s| s.to_string()).collect();
        words.truncate(1);
        words.push(cols.to_string());
        words.push(rows.to_string());
        let t = words.join(" ");
        if b.text != t {
            b.text = t;
            self.docs[self.cur].dirty = true;
        }
    }

    /// Draw a terminal's screen into (x, y, w, h) on screen, `z` pixels per patch unit.
    fn draw_screen(&mut self, id: ObjId, x: i32, y: i32, w: i32, h: i32, z: i32, rows: u16, cols: u16) {
        let focused = self.term_focus == Some(id);
        self.fb.fill(x, y, w, h, TBG);
        let Some(t) = self.terms.get_mut(&id) else {
            let msg = "click to start a shell";
            self.font.text(&mut self.fb, x + 4 * z, y + 2 * z, msg, DIM, z);
            return;
        };
        t.resize(rows, cols);
        let s = t.parser.screen();
        let (tcw, tlh) = cell(self.term_px);
        let (cw, lh) = (tcw * z, tlh * z);
        let size = self.term_px * z as f32;
        let (x0, y0) = (x + 3 * z, y + 2 * z);
        let mut run = String::new();
        let mut cells: Vec<(u16, char)> = vec![];
        for r in 0..rows {
            let ry = y0 + r as i32 * lh;
            if ry + lh > y + h {
                break;
            }
            let mut c = 0u16;
            while c < cols {
                let Some(cell) = s.cell(r, c) else { break };
                let inv = cell.inverse();
                let mut fg = color(cell.fgcolor(), true, cell.bold()).unwrap_or(TFG);
                let mut bg = color(cell.bgcolor(), false, false);
                if inv {
                    let f = fg;
                    fg = bg.unwrap_or(TBG);
                    bg = Some(f);
                }
                if cell.dim() {
                    fg = mix(fg, TBG, 0.4);
                }
                // a run of cells drawn alike
                run.clear();
                let start = c;
                while c < cols {
                    let Some(cl) = s.cell(r, c) else { break };
                    let same = cl.inverse() == inv && cl.fgcolor() == cell.fgcolor() && cl.bgcolor() == cell.bgcolor() && cl.bold() == cell.bold() && cl.dim() == cell.dim();
                    if !same {
                        break;
                    }
                    if !cl.is_wide_continuation() {
                        let ch = cl.contents();
                        // line and block characters are drawn to fill the whole cell, so they
                        // join up with no gaps between rows (as terminals do)
                        let mut it = ch.chars();
                        if let (Some(k), None) = (it.next(), it.next()) {
                            if is_cell_glyph(k) {
                                cells.push((c, k));
                                run.push(' ');
                                c += 1;
                                continue;
                            }
                        }
                        run.push_str(if ch.is_empty() { " " } else { ch });
                    }
                    c += 1;
                }
                let rx = x0 + start as i32 * cw;
                if let Some(bg) = bg {
                    self.fb.fill(rx, ry, (c - start) as i32 * cw, lh, bg);
                }
                if !run.trim().is_empty() {
                    self.font.text_cells(&mut self.fb, rx, ry, &run, fg, size, cw, lh);
                }
                for (k, ch) in cells.drain(..) {
                    cell_glyph(&mut self.fb, ch, x0 + k as i32 * cw, ry, cw, lh, fg, z);
                }
            }
        }
        let (cr, cc) = s.cursor_position();
        let scrolled = s.scrollback() > 0;
        if !s.hide_cursor() && !scrolled && !t.exited {
            let (cx, cy) = (x0 + cc as i32 * cw, y0 + cr as i32 * lh);
            if focused {
                self.fb.fill_alpha(cx, cy, cw, lh, SEL, 0.7);
            } else {
                self.fb.rect(cx, cy, cw, lh, DIM, 1);
            }
        }
        let exited = t.exited;
        if scrolled {
            let tag = format!("scrolled {}", s.scrollback());
            let tw = tag.len() as i32 * cw;
            self.fb.fill(x + w - tw - 6 * z, y + 2 * z, tw + 4 * z, lh, rgb(40, 40, 40));
            self.font.text(&mut self.fb, x + w - tw - 4 * z, y + 2 * z, &tag, FG, z);
        }
        if exited {
            let tag = "[exited: click to restart]";
            self.font.text(&mut self.fb, x0, y + h - lh - 2 * z, tag, DIM, z);
        }
    }

    /// Draw [term] box `b` at (x, y, w, h) on screen.
    pub(super) fn draw_term_box(&mut self, b: &BoxD, x: i32, y: i32, w: i32, h: i32, col: Color) {
        let z = self.z;
        let lh = LH * z;
        let id = b.inst.main;
        let focused = id.is_some() && self.term_focus == id;
        self.fb.fill(x, y, w, lh + 2 * z, rgb(22, 22, 22));
        self.font.text(&mut self.fb, x + 3 * z, y + 2 * z, &b.text, col, z);
        let (cols, rows) = dims(b);
        // (a [term] shown in the split pane is drawn as an ordinary box, not here)
        if let Some(id) = id {
            self.draw_screen(id, x, y + lh + 2 * z, w, h - lh - 2 * z, z, rows, cols);
        }
        if focused {
            // the terminal with the keys: a thick frame round the outside
            let t = 3 * z;
            self.fb.rect(x - t + z, y - t + z, w + 2 * (t - z), h + 2 * (t - z), SEL, t);
        } else {
            self.fb.rect(x, y, w, h, col, z);
        }
        if self.edit {
            // the resize grip
            let g = GRIP * z;
            for k in (2..g).step_by(3) {
                self.fb.line((x + w - k) as f32, (y + h - 1) as f32, (x + w - 1) as f32, (y + h - k) as f32, DIM, 1.0);
            }
        }
    }

    /// The split view's right pane showing a terminal.
    pub(super) fn draw_term_pane(&mut self, id: ObjId, x0: i32, x1: i32) {
        let (top, h) = (self.top(), self.fb.h - self.top() - self.con_h());
        let lh = LH;
        self.fb.fill(x0, top, x1 - x0, lh + 4, rgb(22, 22, 22));
        self.font.text(&mut self.fb, x0 + 6, top + 2, "term", SEL, 1);
        self.font.text(&mut self.fb, x1 - 2 * CW - 6, top + 2, "x", FG, 1);
        let (sy, sh) = (top + lh + 4, h - lh - 4);
        let (cw, clh) = cell(self.term_px);
        let cols = (((x1 - x0 - 6) / cw).max(8) as u16).min(400);
        let rows = (((sh - 4) / clh).max(2) as u16).min(200);
        if self.term_view(id, rows, cols).is_none() {
            return;
        }
        self.draw_screen(id, x0, sy, x1 - x0, sh, 1, rows, cols);
        if self.term_focus == Some(id) {
            self.fb.rect(x0, sy, x1 - x0, sh, SEL, 3);
        }
    }

    /// A click in the right pane while it shows a terminal: its x closes the pane's
    /// terminal, anywhere else focuses it.
    pub(super) fn term_pane_click(&mut self, id: ObjId, m: (i32, i32), x1: i32) {
        if m.1 < self.top() + LH + 4 && m.0 >= x1 - 3 * CW - 6 {
            self.split_term = None;
            self.term_focus = None;
            return;
        }
        if self.terms.get(&id).is_some_and(|t| t.exited) {
            self.terms.remove(&id);
        }
        self.term_focus = Some(id);
    }

    /// The terminal under window point `m`: a [term] box, or the split pane showing one.
    pub(super) fn term_under(&self, e: &Engine, m: (i32, i32)) -> Option<ObjId> {
        if let (true, false, Some(id)) = (self.split, self.split_right, self.split_term) {
            if self.in_other_pane(m) {
                return Some(id);
            }
        }
        if !self.in_canvas(m) {
            return None;
        }
        let (i, _) = self.term_at(e, self.to_patch(m))?;
        self.term_id(i)
    }

    /// Pointer motion: moving into a terminal (a [term] box, or the split pane showing one)
    /// gives it the keys; they stay with it until a click outside it.
    pub(super) fn term_hover(&mut self, e: &Engine, m: (i32, i32)) {
        // entering a terminal gives it the keys (run and edit mode alike); leaving doesn't take
        // them away: only a click outside it does (see down())
        let region = self.term_under(e, m);
        if region == self.term_hovered.flatten() {
            return;
        }
        self.term_hovered = Some(region);
        let Some(id) = region else { return };
        // start the box's shell if it isn't running (the pane starts its own)
        if !self.terms.contains_key(&id) {
            let c = self.cv();
            if let Some(i) = (0..c.boxes.len()).find(|&i| c.boxes[i].inst.main == Some(id)) {
                let (cols, rows) = dims(&c.boxes[i]);
                if self.term_view(id, rows, cols).is_none() {
                    return;
                }
            }
        }
        if self.term_focus != Some(id) {
            self.term_focus = Some(id);
            self.piece_focus = None;
            self.dirty = true;
        }
    }

    /// Is box `b` the [term] shown in the split view's right pane?
    pub(super) fn term_in_pane(&self, b: &BoxD) -> bool {
        self.split && b.inst.main.is_some() && self.split_term == b.inst.main
    }

    /// Ctrl+Shift+= / -: terminal font size up / down a pixel (6..40), saved.
    pub(super) fn term_font(&mut self, d: f32) {
        self.term_px = (self.term_px + d).clamp(6.0, 40.0);
        Self::conf_set("termfont", &format!("{}", self.term_px));
        self.toasts.push((format!("terminal font {} px", self.term_px), Instant::now(), None));
        self.dirty = true;
    }

    /// Ctrl+Shift+\: give the keys to a terminal of the shown patch (the split pane's one
    /// included), the next one each time when there are several.
    pub(super) fn term_cycle(&mut self, e: &Engine) {
        let c = self.cv();
        let mut ids: Vec<(ObjId, u16, u16)> = c.boxes.iter().filter(|b| is_term(b)).filter_map(|b| b.inst.main.map(|id| (id, dims(b).1, dims(b).0))).collect();
        if let (true, Some(id)) = (self.split, self.split_term) {
            if !ids.iter().any(|t| t.0 == id) && e.obj_ref(id).is_some() {
                ids.push((id, DEF_ROWS, DEF_COLS));
            }
        }
        if ids.is_empty() {
            self.toasts.push(("no [term] here".into(), Instant::now(), None));
            return;
        }
        let next = match self.term_focus.and_then(|f| ids.iter().position(|t| t.0 == f)) {
            Some(k) => (k + 1) % ids.len(),
            None => 0,
        };
        let (id, rows, cols) = ids[next];
        if self.terms.get(&id).is_some_and(|t| t.exited) {
            self.terms.remove(&id);
        }
        if self.term_view(id, rows, cols).is_some() {
            self.term_focus = Some(id);
            self.dirty = true;
        }
    }

    /// Right-click Open on a [term]: show it in the split view's right pane.
    pub(super) fn term_open_in_split(&mut self, i: usize) {
        let Some(id) = self.term_id(i) else { return };
        if !self.split {
            self.toggle_split();
        }
        if self.split_right {
            // work in the left pane: the main patch
            let d = &mut self.docs[self.cur];
            std::mem::swap(&mut d.view, &mut self.other_view);
            self.split_right = false;
        }
        self.split_term = Some(id);
        self.split_piece = None;
        self.term_focus = Some(id);
    }
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let ch = |s: u32| -> (f32, f32, f32) { (((s >> 16) & 255) as f32, ((s >> 8) & 255) as f32, (s & 255) as f32) };
    let (ar, ag, ab) = ch(a);
    let (br, bg, bb) = ch(b);
    let m = |x: f32, y: f32| (x + (y - x) * t) as u8;
    rgb(m(ar, br), m(ag, bg), m(ab, bb))
}

/// Box-drawing (U+2500-257F) and block (U+2580-259F) characters, drawn as shapes.
fn is_cell_glyph(c: char) -> bool {
    ('\u{2500}'..='\u{259f}').contains(&c)
}

/// The arms of a box-drawing character: (up, down, left, right), each 0 none, 1 light,
/// 2 heavy, 3 double.  Mixed light/heavy forms are drawn light.
fn box_arms(c: char) -> Option<[u8; 4]> {
    let n = c as u32;
    let w = |heavy: bool| if heavy { 2 } else { 1 };
    let fam = |lo: u32, hi: u32, base: [u8; 4], wt: u8| -> Option<[u8; 4]> { (lo..=hi).contains(&n).then(|| base.map(|a| a * wt)) };
    let (u, d, l, r) = ([1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]);
    let or = |xs: &[[u8; 4]]| xs.iter().fold([0u8; 4], |acc, x| [acc[0] | x[0], acc[1] | x[1], acc[2] | x[2], acc[3] | x[3]]);
    let (h, v) = (or(&[l, r]), or(&[u, d]));
    Some(match n {
        0x2500 | 0x2504 | 0x2508 | 0x254c => h,
        0x2501 | 0x2505 | 0x2509 | 0x254d => h.map(|a| a * 2),
        0x2502 | 0x2506 | 0x250a | 0x254e => v,
        0x2503 | 0x2507 | 0x250b | 0x254f => v.map(|a| a * 2),
        0x250c..=0x250f => fam(0x250c, 0x250f, or(&[d, r]), w(n == 0x250f))?,
        0x2510..=0x2513 => fam(0x2510, 0x2513, or(&[d, l]), w(n == 0x2513))?,
        0x2514..=0x2517 => fam(0x2514, 0x2517, or(&[u, r]), w(n == 0x2517))?,
        0x2518..=0x251b => fam(0x2518, 0x251b, or(&[u, l]), w(n == 0x251b))?,
        0x251c..=0x2523 => fam(0x251c, 0x2523, or(&[u, d, r]), w(n == 0x2523))?,
        0x2524..=0x252b => fam(0x2524, 0x252b, or(&[u, d, l]), w(n == 0x252b))?,
        0x252c..=0x2533 => fam(0x252c, 0x2533, or(&[d, l, r]), w(n == 0x2533))?,
        0x2534..=0x253b => fam(0x2534, 0x253b, or(&[u, l, r]), w(n == 0x253b))?,
        0x253c..=0x254b => fam(0x253c, 0x254b, or(&[u, d, l, r]), w(n == 0x254b))?,
        0x2550 => h.map(|a| a * 3),
        0x2551 => v.map(|a| a * 3),
        0x2552..=0x2554 => or(&[d, r]).map(|a| a * 3),
        0x2555..=0x2557 => or(&[d, l]).map(|a| a * 3),
        0x2558..=0x255a => or(&[u, r]).map(|a| a * 3),
        0x255b..=0x255d => or(&[u, l]).map(|a| a * 3),
        0x255e..=0x2560 => or(&[u, d, r]).map(|a| a * 3),
        0x2561..=0x2563 => or(&[u, d, l]).map(|a| a * 3),
        0x2564..=0x2566 => or(&[d, l, r]).map(|a| a * 3),
        0x2567..=0x2569 => or(&[u, l, r]).map(|a| a * 3),
        0x256a..=0x256c => or(&[u, d, l, r]).map(|a| a * 3),
        0x256d => or(&[d, r]),
        0x256e => or(&[d, l]),
        0x256f => or(&[u, l]),
        0x2570 => or(&[u, r]),
        0x2574 => l,
        0x2575 => u,
        0x2576 => r,
        0x2577 => d,
        0x2578 => l.map(|a| a * 2),
        0x2579 => u.map(|a| a * 2),
        0x257a => r.map(|a| a * 2),
        0x257b => d.map(|a| a * 2),
        0x257c | 0x257e => h,
        0x257d | 0x257f => v,
        _ => return None,
    })
}

/// Draw line / block character `c` filling the cell at (x, y), `cw` x `lh` pixels.
fn cell_glyph(fb: &mut Fb, c: char, x: i32, y: i32, cw: i32, lh: i32, col: Color, z: i32) {
    let n = c as u32;
    let (cx, cy) = (x + cw / 2, y + lh / 2);
    if let Some(arms) = box_arms(c) {
        let thick = |a: u8| if a == 2 { 2 * z } else { z };
        // the band the crossing stroke covers, so arms end flush with it
        let band = |a: u8| (-(thick(a) / 2), thick(a) - thick(a) / 2);
        let wv = arms[0].max(arms[1]);
        let wh = arms[2].max(arms[3]);
        if arms.contains(&3) {
            // double lines: two strokes z either side of the centre; at a corner the outer
            // and inner strokes stop at each other, elsewhere they run to the centre band
            let corner = (arms[0] > 0) != (arms[1] > 0) && (arms[2] > 0) != (arms[3] > 0);
            let sx = if arms[3] > 0 { 1 } else { -1 };
            let sy = if arms[1] > 0 { 1 } else { -1 };
            for o in [-z, z] {
                let (v0, v1) = if corner { (cy + o * sx, cy - o * sx) } else { (cy - z, cy + z + 1) };
                let (h0, h1) = if corner { (cx + o * sy, cx - o * sy) } else { (cx - z, cx + z + 1) };
                if arms[0] > 0 {
                    fb.fill(cx + o, y, z, v1 + if corner { z } else { 0 } - y, col);
                }
                if arms[1] > 0 {
                    fb.fill(cx + o, v0, z, y + lh - v0, col);
                }
                if arms[2] > 0 {
                    fb.fill(x, cy + o, h1 + if corner { z } else { 0 } - x, z, col);
                }
                if arms[3] > 0 {
                    fb.fill(h0, cy + o, x + cw - h0, z, col);
                }
            }
            return;
        }
        let (hb0, hb1) = if wh > 0 { band(wh) } else { (0, 0) };
        let (vb0, vb1) = if wv > 0 { band(wv) } else { (0, 0) };
        for (k, &a) in arms.iter().enumerate() {
            if a == 0 {
                continue;
            }
            let t = thick(a);
            let (o0, _) = band(a);
            match k {
                0 => fb.fill(cx + o0, y, t, cy + hb1.max(t - t / 2) - y, col),
                1 => fb.fill(cx + o0, cy + hb0.min(-(t / 2)), t, y + lh - (cy + hb0.min(-(t / 2))), col),
                2 => fb.fill(x, cy + o0, cx + vb1.max(t - t / 2) - x, t, col),
                _ => fb.fill(cx + vb0.min(-(t / 2)), cy + o0, x + cw - (cx + vb0.min(-(t / 2))), t, col),
            }
        }
        return;
    }
    let frac = |num: i32, den: i32, len: i32| (len * num + den / 2) / den;
    match n {
        0x2571 => fb.line(x as f32, (y + lh) as f32, (x + cw) as f32, y as f32, col, z as f32),
        0x2572 => fb.line(x as f32, y as f32, (x + cw) as f32, (y + lh) as f32, col, z as f32),
        0x2573 => {
            fb.line(x as f32, (y + lh) as f32, (x + cw) as f32, y as f32, col, z as f32);
            fb.line(x as f32, y as f32, (x + cw) as f32, (y + lh) as f32, col, z as f32);
        }
        0x2580 => fb.fill(x, y, cw, lh / 2, col),
        0x2581..=0x2588 => {
            let hh = frac((n - 0x2580) as i32, 8, lh);
            fb.fill(x, y + lh - hh, cw, hh, col)
        }
        0x2589..=0x258f => fb.fill(x, y, frac((0x2590 - n) as i32, 8, cw), lh, col),
        0x2590 => fb.fill(x + cw / 2, y, cw - cw / 2, lh, col),
        0x2591 => fb.fill_alpha(x, y, cw, lh, col, 0.25),
        0x2592 => fb.fill_alpha(x, y, cw, lh, col, 0.5),
        0x2593 => fb.fill_alpha(x, y, cw, lh, col, 0.75),
        0x2594 => fb.fill(x, y, cw, frac(1, 8, lh).max(1), col),
        0x2595 => {
            let ww = frac(1, 8, cw).max(1);
            fb.fill(x + cw - ww, y, ww, lh, col)
        }
        0x2596..=0x259f => {
            // quadrants: upper-left, upper-right, lower-left, lower-right
            let q: [bool; 4] = match n {
                0x2596 => [false, false, true, false],
                0x2597 => [false, false, false, true],
                0x2598 => [true, false, false, false],
                0x2599 => [true, false, true, true],
                0x259a => [true, false, false, true],
                0x259b => [true, true, true, false],
                0x259c => [true, true, false, true],
                0x259d => [false, true, false, false],
                0x259e => [false, true, true, false],
                _ => [false, true, true, true],
            };
            let (hw, hh) = (cw / 2, lh / 2);
            for (k, on) in q.iter().enumerate() {
                if *on {
                    let (qx, qw) = if k % 2 == 0 { (x, hw) } else { (x + hw, cw - hw) };
                    let (qy, qh) = if k < 2 { (y, hh) } else { (y + hh, lh - hh) };
                    fb.fill(qx, qy, qw, qh, col);
                }
            }
        }
        _ => {}
    }
}
