//! The pieces manager (PCS+ in the top bar): a window in the middle of the screen listing
//! pieces by category (audio, abstraction, system, multimedia, development, electronics,
//! etc).  Each row: a square thumbnail, the name, a short description, and + to install a
//! catalog piece or - to remove an installed one (click - twice).  Dropping a .rpdp or
//! .zip on the editor window installs it.  At the bottom: a progress bar for the running
//! install and a report of what was done.  Esc, x or a click outside closes it.

use super::*;
use crate::piece::{Entry, Job};

const ROW: i32 = 44;
const THUMB: i32 = 36;
const PAD: i32 = 12;
/// lines of report kept on show
const REPORT: usize = 4;

#[derive(Default)]
pub(super) struct Pieces {
    /// the rows, read when the window opens and after changes (None: read again)
    pub(super) list: Option<Vec<Entry>>,
    scroll: i32,
    job: Option<Job>,
    report: Vec<String>,
    /// a remove waiting for its second click
    confirm: Option<PathBuf>,
    /// the piece server's index, fetched when the window opens
    fetch: Option<crate::piece_server::Fetch>,
    /// the online pieces are in `list`
    merged: bool,
}

enum Hit {
    Close,
    Install(PathBuf),
    Remove(PathBuf),
    /// a piece with no build for this machine (or one that can't load): why
    Unavailable(String),
    Inside,
    Outside,
}

impl Gui {
    fn pcs_box(&self) -> (i32, i32, i32, i32) {
        let top = self.top() + 10;
        let w = (self.fb.w - 40).min(680);
        let h = (self.fb.h - top - 20).min(620);
        ((self.fb.w - w) / 2, top + (self.fb.h - top - h) / 2 - 5, w, h)
    }

    /// The list area (between the hint line and the progress / report block).
    fn pcs_list_area(&self) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = self.pcs_box();
        let top = y + PAD + 2 * LH + 8;
        let bottom = y + h - PAD - (REPORT as i32 + 1) * LH - 14;
        (x + PAD, top, w - 2 * PAD, bottom - top)
    }

    fn pcs_rows(&mut self, e: &Engine) {
        if self.pcs.fetch.is_none() {
            let base = crate::piece_server::base(Self::conf_get("pieceserver"));
            self.pcs.fetch = Some(crate::piece_server::Fetch::start(base));
            self.pcs.merged = false;
        }
        let fetched = self.pcs.fetch.as_ref().is_some_and(|f| f.done());
        if fetched && !self.pcs.merged {
            self.pcs.list = None;
        }
        if self.pcs.list.is_none() {
            let dir = self.docs.get(self.cur).and_then(|d| d.path.parent()).map(Path::to_path_buf);
            let mut list = crate::piece::list(&e.w, dir.as_deref());
            if fetched {
                let f = self.pcs.fetch.clone().unwrap();
                let res = f.result.lock().unwrap().clone().unwrap();
                match res {
                    // online pieces nobody has here yet (installed or in the catalog)
                    Ok(offers) => {
                        for o in offers {
                            let (r, elsewhere) = match o {
                                crate::piece_server::Offer::Here(r) => (r, None),
                                crate::piece_server::Offer::Elsewhere(r, ps) => (r, Some(ps)),
                            };
                            if list.iter().any(|x| x.name == r.name) {
                                continue;
                            }
                            let cat = r.category.to_lowercase();
                            let category = if rpd_piece::CATEGORIES.contains(&cat.as_str()) { cat } else { "etc".into() };
                            let ver = if r.version.is_empty() { String::new() } else { format!(" {}", r.version) };
                            list.push(Entry {
                                name: r.name.clone(),
                                category,
                                about: format!("{} (online{})", r.about, ver),
                                icon: None,
                                path: PathBuf::from(crate::piece_server::url_of(&f.base, &r)),
                                installed: false,
                                // listed, but + only says why it can't be installed
                                error: elsewhere.map(|ps| format!("no build for this machine ({}): built for {}", crate::piece_server::platform(), ps.join(", "))),
                            });
                        }
                    }
                    Err(err) => {
                        if !self.pcs.merged {
                            self.pcs_report(format!("piece server: {}", err));
                        }
                    }
                }
                self.pcs.merged = true;
            }
            self.pcs.list = Some(list);
        }
    }

    /// The list laid out: (y offset from the list top, category heading or row index).
    fn pcs_layout(&self) -> Vec<(i32, Result<usize, &'static str>)> {
        let Some(list) = &self.pcs.list else { return vec![] };
        let mut out = vec![];
        let mut y = 0;
        for &cat in rpd_piece::CATEGORIES {
            let rows: Vec<usize> = (0..list.len()).filter(|&i| list[i].category == cat).collect();
            if rows.is_empty() {
                continue;
            }
            out.push((y, Err(cat)));
            y += LH + 8;
            for i in rows {
                out.push((y, Ok(i)));
                y += ROW;
            }
            y += 6;
        }
        out
    }

    fn pcs_height(&self) -> i32 {
        self.pcs_layout().last().map(|(y, r)| y + if r.is_ok() { ROW } else { LH }).unwrap_or(0)
    }

    /// The +/- button of a row at list y `ry`.
    fn pcs_button(&self, ry: i32) -> (i32, i32, i32, i32) {
        let (lx, ly, lw, _) = self.pcs_list_area();
        let bw = 9 * CW;
        (lx + lw - bw, ly + ry - self.pcs.scroll + (ROW - LH - 8) / 2, bw, LH + 8)
    }

    fn pcs_hit(&self, m: (i32, i32)) -> Hit {
        let (x, y, w, h) = self.pcs_box();
        if !Self::in_rect(m, (x, y, w, h)) {
            return Hit::Outside;
        }
        if Self::in_rect(m, (x + w - 3 * CW - PAD, y + PAD - 4, 3 * CW + PAD, LH + 8)) {
            return Hit::Close;
        }
        let area = self.pcs_list_area();
        if !Self::in_rect(m, area) {
            return Hit::Inside;
        }
        let Some(list) = &self.pcs.list else { return Hit::Inside };
        for (ry, r) in self.pcs_layout() {
            let Ok(i) = r else { continue };
            if Self::in_rect(m, self.pcs_button(ry)) {
                let en = &list[i];
                return match &en.error {
                    Some(e) if !en.installed => Hit::Unavailable(format!("{}: {}", en.name, e)),
                    _ if en.installed => Hit::Remove(en.path.clone()),
                    _ => Hit::Install(en.path.clone()),
                };
            }
        }
        Hit::Inside
    }

    /// A click while the manager is open.
    pub(super) fn pcs_click(&mut self, m: (i32, i32)) {
        self.dirty = true;
        match self.pcs_hit(m) {
            Hit::Close | Hit::Outside => {
                self.pieces = false;
                self.pcs.confirm = None;
                // the server is asked again next time the window opens
                self.pcs.fetch = None;
            }
            Hit::Install(p) => {
                self.pcs.confirm = None;
                self.pcs_install(vec![p]);
            }
            Hit::Unavailable(why) => {
                self.pcs.confirm = None;
                self.pcs_report(format!("error: {}", why));
            }
            Hit::Remove(p) => {
                if self.pcs.confirm.as_ref() == Some(&p) {
                    self.pcs.confirm = None;
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    match crate::piece::remove(&p) {
                        Ok(()) => self.pcs_report(format!("removed {} (a loaded piece stays until rpd restarts)", name)),
                        Err(e) => self.pcs_report(format!("error: {}", e)),
                    }
                    self.pcs.list = None;
                } else {
                    self.pcs.confirm = Some(p);
                }
            }
            Hit::Inside => self.pcs.confirm = None,
        }
    }

    /// The window opened or closed: the piece server is asked again when it opens.
    pub(super) fn pcs_refresh(&mut self) {
        self.pcs.list = None;
        self.pcs.fetch = None;
    }

    fn pcs_report(&mut self, line: String) {
        self.pcs.report.push(line);
        let n = self.pcs.report.len();
        if n > 200 {
            self.pcs.report.drain(..n - 200);
        }
    }

    /// Install files in the background (a drop, or +); opens the manager to show it.
    pub(super) fn pcs_install(&mut self, files: Vec<PathBuf>) {
        self.pieces = true;
        if self.pcs.job.as_ref().is_some_and(|j| !j.done()) {
            self.pcs_report("error: an install is still running".into());
            return;
        }
        self.pcs.job = Some(crate::piece::start_install(files));
        self.dirty = true;
    }

    /// Each frame: collect a finished install's report (true: redraw).
    pub(super) fn pcs_poll(&mut self) -> bool {
        let Some(j) = &self.pcs.job else { return false };
        if !j.done() {
            return self.pieces;
        }
        let lines: Vec<String> = std::mem::take(&mut *j.report.lock().unwrap());
        if lines.is_empty() {
            return false;
        }
        for l in lines {
            self.pcs_report(l);
        }
        self.pcs.list = None;
        true
    }

    pub(super) fn pcs_wheel(&mut self, dy: i32) {
        let (_, _, _, h) = self.pcs_list_area();
        let max = (self.pcs_height() - h).max(0);
        self.pcs.scroll = (self.pcs.scroll + dy * ROW / 2).clamp(0, max);
        self.dirty = true;
    }

    pub(super) fn pcs_in(&self, m: (i32, i32)) -> bool {
        self.pieces && Self::in_rect(m, self.pcs_box())
    }

    /// For redraws while an install runs.
    pub(super) fn pcs_signature(&self) -> u32 {
        let fetched = self.pcs.fetch.as_ref().is_some_and(|f| f.done()) as u32 * 7919;
        self.pcs.job.as_ref().map(|j| (j.progress.lock().unwrap().0 * 1000.0) as u32 + j.done() as u32).unwrap_or(0) + fetched
    }

    /// The full description of the row under the pointer, word-wrapped in a box beside it
    /// (kept inside the manager's window).
    fn pcs_tip(&mut self, name: &str, about: &str, area: (i32, i32, i32, i32)) {
        let (ax, ay, aw, ah) = area;
        let cols = ((aw - 2 * PAD - 16) / CW).clamp(10, 60) as usize;
        let mut lines = vec![name.to_string()];
        let mut cur = String::new();
        for word in about.split_whitespace() {
            if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > cols {
                lines.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        let w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as i32 * CW + 16;
        let h = lines.len() as i32 * LH + 12;
        let (mx, my) = self.mouse;
        let tx = (mx + 14).min(ax + aw - w - 4).max(ax + 4);
        let ty = if my + 18 + h <= ay + ah - 4 { my + 18 } else { (my - h - 8).max(ay + 4) };
        self.fb.fill(tx, ty, w, h, rgb(30, 30, 30));
        self.fb.rect(tx, ty, w, h, DIM, 1);
        for (k, l) in lines.iter().enumerate() {
            self.font.text(&mut self.fb, tx + 8, ty + 6 + k as i32 * LH, l, if k == 0 { FG } else { DIM }, 1);
        }
    }

    fn pcs_thumb(&mut self, en: &Entry, x: i32, y: i32) {
        let s = THUMB;
        self.fb.fill(x, y, s, s, rgb(28, 28, 28));
        self.fb.rect(x, y, s, s, BAR_LINE, 1);
        if let Some(icon) = &en.icon {
            // the editor is greyscale: the icon as luma
            let grey: Vec<u32> = icon
                .iter()
                .map(|&c| {
                    let (r, g, b) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
                    let l = (r * 299 + g * 587 + b * 114) / 1000;
                    l << 16 | l << 8 | l
                })
                .collect();
            let n = rpd_piece::ICON;
            self.fb.blit(x + 2, y + 2, s - 4, s - 4, &grey, n, n);
        } else {
            // the name's first letters
            let t: String = en.name.chars().filter(|c| c.is_alphanumeric()).take(2).collect();
            let tw = t.chars().count() as i32 * CW;
            self.font.text(&mut self.fb, x + (s - tw) / 2, y + (s - LH) / 2, &t, FG, 1);
        }
    }

    pub(super) fn draw_pieces(&mut self, e: &Engine) {
        self.pcs_rows(e);
        let (w, h) = (self.fb.w, self.fb.h);
        let (x, y, bw, bh) = self.pcs_box();
        self.fb.fill_alpha(0, self.top(), w, h - self.top(), rgb(0, 0, 0), 0.6);
        self.fb.fill(x, y, bw, bh, rgb(16, 16, 16));
        self.fb.rect(x, y, bw, bh, DIM, 1);
        self.font.text(&mut self.fb, x + PAD, y + PAD, "Pieces - rpd extensions", FG, 1);
        self.font.text(&mut self.fb, x + bw - 2 * CW - PAD, y + PAD, "x", FG, 1);
        let dest = crate::piece::install_dir().map(|d| d.display().to_string()).unwrap_or_default();
        let server = match &self.pcs.fetch {
            Some(f) if !f.done() => " -- asking the piece server…",
            _ => "",
        };
        let hint = format!("drop a .rpdp or .zip on the window to install it into {}{}", dest, server);
        let max = ((bw - 2 * PAD) / CW).max(4) as usize;
        let hint: String = if hint.chars().count() > max { hint.chars().take(max - 1).chain(Some('…')).collect() } else { hint };
        self.font.text(&mut self.fb, x + PAD, y + PAD + LH + 4, &hint, DIM, 1);

        // the list
        let (lx, ly, lw, lh) = self.pcs_list_area();
        self.fb.set_clip(lx, ly, lw, lh);
        let layout = self.pcs_layout();
        let rows = self.pcs.list.take().unwrap_or_default();
        if rows.is_empty() {
            self.font.text(&mut self.fb, lx, ly + 4, "no pieces yet", DIM, 1);
        }
        let hot = self.mouse;
        // the row under the pointer: its full description, shown after the list
        let mut tip: Option<(String, String)> = None;
        for (ry, r) in &layout {
            let yy = ly + ry - self.pcs.scroll;
            if yy + ROW < ly || yy > ly + lh {
                continue;
            }
            match r {
                Err(cat) => {
                    self.font.text(&mut self.fb, lx, yy + 4, &cat.to_uppercase(), DIM, 1);
                    self.fb.fill(lx, yy + LH + 4, lw, 1, BAR_LINE);
                }
                Ok(i) => {
                    let en = &rows[*i];
                    self.pcs_thumb(en, lx, yy + (ROW - THUMB) / 2);
                    let tx = lx + THUMB + 10;
                    let name_col = if en.installed { FG } else { DIM };
                    self.font.text(&mut self.fb, tx, yy + 4, &en.name, name_col, 1);
                    let about = match &en.error {
                        Some(err) if !en.installed && crate::piece_server::is_url(&en.path) => err.clone(),
                        Some(err) => format!("can't load: {}", err),
                        None if en.installed => en.about.clone(),
                        None if crate::piece_server::is_url(&en.path) => en.about.clone(),
                        None => format!("{} (in the catalog)", en.about),
                    };
                    let max = ((lw - THUMB - 10 - 10 * CW) / CW).max(4) as usize;
                    let b = self.pcs_button(*ry);
                    let over_row = Self::in_rect(hot, (lx, yy.max(ly), lw, (yy + ROW).min(ly + lh) - yy.max(ly))) && !Self::in_rect(hot, b);
                    if over_row && !about.is_empty() {
                        tip = Some((en.name.clone(), about.clone()));
                    }
                    let about: String = if about.chars().count() > max { about.chars().take(max - 1).chain(Some('…')).collect() } else { about };
                    self.font.text(&mut self.fb, tx, yy + 4 + LH + 2, &about, DIM, 1);
                    // + / -
                    let confirm = self.pcs.confirm.as_ref() == Some(&en.path);
                    let unavailable = !en.installed && en.error.is_some();
                    let label = if unavailable { "n/a" } else if !en.installed { "+" } else if confirm { "remove?" } else { "-" };
                    let on = Self::in_rect(hot, b);
                    if on || confirm {
                        self.fb.fill(b.0, b.1, b.2, b.3, if confirm { FG } else { SEL });
                    } else {
                        self.fb.rect(b.0, b.1, b.2, b.3, DIM, 1);
                    }
                    let tw = label.chars().count() as i32 * CW;
                    self.font.text(&mut self.fb, b.0 + (b.2 - tw) / 2, b.1 + 4, label, if on || confirm { BG } else { FG }, 1);
                }
            }
        }
        self.pcs.list = Some(rows);
        self.fb.no_clip();
        if let Some((name, about)) = tip {
            self.pcs_tip(&name, &about, (x, y, bw, bh));
        }

        // progress bar and report
        let py = ly + lh + 8;
        self.fb.fill(lx, py - 4, lw, 1, BAR_LINE);
        let (frac, what, running) = match &self.pcs.job {
            Some(j) => {
                let p = j.progress.lock().unwrap().clone();
                (p.0, p.1, !j.done())
            }
            None => (0.0, String::new(), false),
        };
        let barw = lw / 3;
        self.fb.rect(lx, py + 2, barw, LH - 4, DIM, 1);
        self.fb.fill(lx + 1, py + 3, ((barw - 2) as f32 * frac.clamp(0.0, 1.0)) as i32, LH - 6, if running { FG } else { DIM });
        let status = if running { what } else if self.pcs.job.is_some() { "done".into() } else { "idle".into() };
        self.font.text(&mut self.fb, lx + barw + 10, py, &status, DIM, 1);
        let n = self.pcs.report.len();
        let lines: Vec<String> = self.pcs.report[n.saturating_sub(REPORT)..].to_vec();
        for (k, l) in lines.iter().enumerate() {
            let col = if l.starts_with("error") { FG } else { DIM };
            let max = (lw / CW).max(4) as usize;
            let l: String = l.chars().take(max).collect();
            self.font.text(&mut self.fb, lx, py + (k as i32 + 1) * LH + 2, &l, col, 1);
        }
    }
}
