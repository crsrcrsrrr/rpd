//! Patch history: every edit is a node holding a snapshot of the patch, the nodes form a tree,
//! and named branches point at tips (like git commits and branches, without git).  Undo/redo
//! move the head along the current branch; editing after an undo forks a new branch so no
//! line of work is lost.  Checking out a node morphs the live patch into it (doc::morph), so
//! boxes that didn't change keep their running objects.
//!
//! The history is kept next to the patch as `<name>.pd.rpdhist`, written when the patch is saved.

use super::*;
use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

pub const PANEL_W: i32 = 320;
const ROW_H: i32 = 18;
const LANE_W: i32 = 12;
const MAX_LANES: usize = 8;
/// consecutive moves within this many seconds become one node
const MERGE_SECS: u64 = 2;
const LANE_COLORS: [Color; 6] = [rgb(235, 235, 235), rgb(170, 170, 170), rgb(120, 120, 120), rgb(205, 205, 205), rgb(145, 145, 145), rgb(95, 95, 95)];

pub struct Node {
    pub parent: Option<usize>,
    pub text: String,
    pub label: String,
    /// seconds since the epoch
    pub time: u64,
    /// the subpatch being shown when the node was made
    pub view: Vec<usize>,
}

pub struct History {
    pub nodes: Vec<Node>,
    pub head: usize,
    /// (name, tip) in creation order
    pub branches: Vec<(String, usize)>,
    pub branch: usize,
    /// the node that matches the file on disk
    pub saved: Option<usize>,
    /// first row shown in the panel (0 = newest)
    pub scroll: usize,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl History {
    pub fn new(text: String) -> History {
        History {
            nodes: vec![Node { parent: None, text, label: "open".into(), time: now(), view: vec![] }],
            head: 0,
            branches: vec![("main".into(), 0)],
            branch: 0,
            saved: Some(0),
            scroll: 0,
        }
    }

    pub fn head_text(&self) -> &str {
        &self.nodes[self.head].text
    }

    fn tip(&self) -> usize {
        self.branches[self.branch].1
    }

    fn children(&self, n: usize) -> impl Iterator<Item = usize> + '_ {
        self.nodes.iter().enumerate().filter(move |(_, x)| x.parent == Some(n)).map(|(i, _)| i)
    }

    /// Record a new state.  Editing away from the branch tip starts a new branch there.
    pub fn commit(&mut self, text: String, label: String, view: Vec<usize>) {
        let t = now();
        let h = self.head;
        // merge runs of moves (arrow-key nudges, drags) into one node
        if label.starts_with("move") && h == self.tip() && self.nodes[h].label == label && self.children(h).next().is_none() && t.saturating_sub(self.nodes[h].time) <= MERGE_SECS && self.saved != Some(h) && h != 0 {
            self.nodes[h].text = text;
            self.nodes[h].time = t;
            return;
        }
        self.nodes.push(Node { parent: Some(h), text, label, time: t, view });
        let n = self.nodes.len() - 1;
        if h != self.tip() {
            let name = self.fresh_name();
            self.branches.push((name, n));
            self.branch = self.branches.len() - 1;
        } else {
            self.branches[self.branch].1 = n;
        }
        self.head = n;
        self.scroll = 0;
    }

    fn fresh_name(&self) -> String {
        (1..).map(|k| format!("branch-{}", k)).find(|s| !self.branches.iter().any(|b| &b.0 == s)).unwrap()
    }

    /// Make a branch at the head and switch to it.  Err if the name is taken.
    pub fn new_branch(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err("branch names can't be empty or contain spaces".into());
        }
        if self.branches.iter().any(|b| b.0 == name) {
            return Err(format!("branch {} already exists", name));
        }
        self.branches.push((name.to_string(), self.head));
        self.branch = self.branches.len() - 1;
        Ok(())
    }

    pub fn undo_target(&self) -> Option<usize> {
        self.nodes[self.head].parent
    }

    /// The next node toward the current branch's tip.
    pub fn redo_target(&self) -> Option<usize> {
        let tip = self.tip();
        let mut n = tip;
        while let Some(p) = self.nodes[n].parent {
            if p == self.head {
                return Some(n);
            }
            n = p;
        }
        None
    }

    /// Move the head to node `n`, switching to a branch whose line contains it (the current
    /// branch if it does).
    pub fn set_head(&mut self, n: usize) {
        self.head = n;
        if !self.on_line(self.tip(), n) {
            if let Some(b) = (0..self.branches.len()).find(|&b| self.branches[b].1 == n).or_else(|| (0..self.branches.len()).find(|&b| self.on_line(self.branches[b].1, n))) {
                self.branch = b;
            }
        }
    }

    /// Is `n` the tip or an ancestor of it?
    fn on_line(&self, tip: usize, n: usize) -> bool {
        let mut k = Some(tip);
        while let Some(i) = k {
            if i == n {
                return true;
            }
            k = self.nodes[i].parent;
        }
        false
    }

    /// Lane of each node: the first branch (in creation order) whose line holds it.
    pub fn lanes(&self) -> Vec<usize> {
        let mut lane = vec![usize::MAX; self.nodes.len()];
        for (b, &(_, tip)) in self.branches.iter().enumerate() {
            let mut k = Some(tip);
            while let Some(i) = k {
                if lane[i] != usize::MAX {
                    break;
                }
                lane[i] = b;
                k = self.nodes[i].parent;
            }
        }
        lane.iter().map(|&l| if l == usize::MAX { 0 } else { l }).collect()
    }

    // ------------------------------------------------------------ file

    pub fn path_for(patch: &Path) -> PathBuf {
        let mut s = patch.as_os_str().to_owned();
        s.push(".rpdhist");
        PathBuf::from(s)
    }

    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        let mut o = String::from("rpd-history 1\n");
        let _ = writeln!(o, "head {}", self.head);
        let _ = writeln!(o, "branch {}", self.branch);
        let _ = writeln!(o, "saved {}", self.saved.map(|s| s as i64).unwrap_or(-1));
        for (name, tip) in &self.branches {
            let _ = writeln!(o, "tip {} {}", tip, name);
        }
        for n in &self.nodes {
            let view: Vec<String> = n.view.iter().map(|v| v.to_string()).collect();
            let _ = writeln!(o, "node {} {} {} {} {}", n.parent.map(|p| p as i64).unwrap_or(-1), n.time, n.text.len(), if view.is_empty() { "-".into() } else { view.join(",") }, n.label.replace('\n', " "));
            o.push_str(&n.text);
            o.push('\n');
        }
        std::fs::write(path, o)
    }

    pub fn read(path: &Path) -> Option<History> {
        let data = std::fs::read_to_string(path).ok()?;
        let mut pos = 0;
        let line = |pos: &mut usize| -> Option<String> {
            let rest = data.get(*pos..)?;
            let end = rest.find('\n')?;
            *pos += end + 1;
            Some(rest[..end].to_string())
        };
        if line(&mut pos)? != "rpd-history 1" {
            return None;
        }
        let mut h = History { nodes: vec![], head: 0, branches: vec![], branch: 0, saved: None, scroll: 0 };
        while let Some(l) = line(&mut pos) {
            let (key, args) = l.split_once(' ').unwrap_or((&l, ""));
            match key {
                "head" => h.head = args.parse().ok()?,
                "branch" => h.branch = args.parse().ok()?,
                "saved" => h.saved = args.parse::<i64>().ok().filter(|&s| s >= 0).map(|s| s as usize),
                "tip" => {
                    let (t, name) = args.split_once(' ')?;
                    h.branches.push((name.to_string(), t.parse().ok()?));
                }
                "node" => {
                    let mut f = args.splitn(5, ' ');
                    let parent: i64 = f.next()?.parse().ok()?;
                    let time: u64 = f.next()?.parse().ok()?;
                    let len: usize = f.next()?.parse().ok()?;
                    let view = f.next()?;
                    let label = f.next().unwrap_or("").to_string();
                    let view = if view == "-" { vec![] } else { view.split(',').filter_map(|v| v.parse().ok()).collect() };
                    // the text is `len` bytes, then a newline
                    let text = data.get(pos..pos + len)?.to_string();
                    pos += len + 1;
                    h.nodes.push(Node { parent: (parent >= 0).then_some(parent as usize), text, label, time, view });
                }
                _ => return None,
            }
        }
        let n = h.nodes.len();
        let ok = n > 0 && h.head < n && h.branch < h.branches.len() && h.branches.iter().all(|b| b.1 < n) && h.saved.map(|s| s < n).unwrap_or(true) && h.nodes.iter().enumerate().all(|(i, x)| x.parent.map(|p| p < i).unwrap_or(true));
        ok.then_some(h)
    }
}

/// A short description of what changed between two snapshots.
pub fn describe(old: &str, new: &str) -> String {
    let recs = |t: &str| -> Vec<String> { split_raw(t).into_iter().map(|r| r.trim().to_string()).collect() };
    let (a, b) = (recs(old), recs(new));
    let added: Vec<&String> = b.iter().filter(|r| !a.contains(r)).collect();
    let removed: Vec<&String> = a.iter().filter(|r| !b.contains(r)).collect();
    let body = |r: &str| -> (String, String) {
        let w: Vec<&str> = r.split_whitespace().collect();
        let kind = w.get(1).copied().unwrap_or("").to_string();
        let text = if w.len() > 4 && matches!(kind.as_str(), "obj" | "msg" | "text") { w[4..].join(" ") } else { kind.clone() };
        (kind, text)
    };
    let boxes = |v: &[&String]| v.iter().filter(|r| r.starts_with("#X ") && !r.starts_with("#X connect")).count();
    let cords = |v: &[&String]| v.iter().filter(|r| r.starts_with("#X connect")).count();
    let (ab, rb, ac, rc) = (boxes(&added), boxes(&removed), cords(&added), cords(&removed));
    // same boxes in a different place: a move
    if ab == rb && ab > 0 && ac == rc {
        let strip = |r: &&String| -> String {
            let w: Vec<&str> = r.split_whitespace().collect();
            if w.len() > 4 { format!("{} {}", w[1], w[4..].join(" ")) } else { r.to_string() }
        };
        let mut x: Vec<String> = added.iter().filter(|r| !r.starts_with("#X connect")).map(strip).collect();
        let mut y: Vec<String> = removed.iter().filter(|r| !r.starts_with("#X connect")).map(strip).collect();
        x.sort();
        y.sort();
        if x == y {
            return if ab == 1 { format!("move {}", body(added.iter().find(|r| !r.starts_with("#X connect")).unwrap()).1) } else { format!("move {} boxes", ab) };
        }
        if ab == 1 {
            let (_, t1) = body(removed.iter().find(|r| !r.starts_with("#X connect")).unwrap());
            let (_, t2) = body(added.iter().find(|r| !r.starts_with("#X connect")).unwrap());
            return format!("{} -> {}", t1, t2);
        }
    }
    let mut parts = vec![];
    if ab == 1 {
        parts.push(format!("add {}", body(added.iter().find(|r| !r.starts_with("#X connect")).unwrap()).1));
    } else if ab > 1 {
        parts.push(format!("add {} boxes", ab));
    }
    if rb == 1 {
        parts.push(format!("delete {}", body(removed.iter().find(|r| !r.starts_with("#X connect")).unwrap()).1));
    } else if rb > 1 {
        parts.push(format!("delete {} boxes", rb));
    }
    if ac > 0 && ab == 0 {
        parts.push(if ac == 1 { "connect".into() } else { format!("connect {}", ac) });
    }
    if rc > 0 && rb == 0 {
        parts.push(if rc == 1 { "disconnect".into() } else { format!("disconnect {}", rc) });
    }
    if parts.is_empty() {
        "edit".into()
    } else {
        parts.join(" ")
    }
}

fn ago(t: u64) -> String {
    let d = now().saturating_sub(t);
    match d {
        0..=59 => format!("{}s", d),
        60..=3599 => format!("{}m", d / 60),
        3600..=86399 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86400),
    }
}

impl Gui {
    fn panel_x(&self) -> i32 {
        self.area_right() - PANEL_W
    }

    /// Where the panel ends: clear above the scope when that shows, else the console.
    fn hist_bottom(&self) -> i32 {
        let b = self.fb.h - self.con_h();
        match self.scope_rect() {
            Some((_, y, ..)) => (y - 8).min(b),
            None => b,
        }
    }

    pub(super) fn in_history(&self, m: (i32, i32)) -> bool {
        self.hist && m.0 >= self.panel_x() && m.1 >= self.top() && m.1 < self.hist_bottom()
    }

    fn rows(&self) -> i32 {
        ((self.hist_bottom() - self.top() - 2 * ROW_H - 8) / ROW_H).max(1)
    }

    /// The current patch as history text.
    fn snapshot(&self) -> String {
        let mut t = String::new();
        save_canvas(&self.docs[self.cur].root, &mut t);
        t
    }

    /// After an input event: record the patch if it changed since the head node.
    pub(super) fn hist_check(&mut self) {
        // a box whose text is active but not typed into yet doesn't hold anything back
        // (one click activates it, as in Pd, and a move just before must still be recorded)
        let typing = self.te.as_ref().is_some_and(|t| self.cv().boxes.get(t.idx).map_or(true, |b| t.text.iter().collect::<String>() != b.text));
        if typing || self.atom_type.as_ref().is_some_and(|t| t.active || !t.buf.is_empty()) || !matches!(self.drag, Drag::None) {
            return;
        }
        let text = self.snapshot();
        let d = &mut self.docs[self.cur];
        if text == d.hist.head_text() {
            return;
        }
        let label = describe(d.hist.head_text(), &text);
        let view = d.view.clone();
        d.hist.commit(text, label, view);
        d.dirty = true;
    }

    /// Whether the current patch is in the middle of an edit (a box's text open, a drag):
    /// changes from elsewhere wait until it isn't (applying one closes an open box, and a
    /// new box closed empty is deleted, as in Pd).
    fn mid_edit(&self) -> bool {
        self.te.is_some() || self.atom_type.as_ref().is_some_and(|t| t.active || !t.buf.is_empty()) || !matches!(self.drag, Drag::None)
    }

    /// Patches shared with pieces (src/doctap.rs): take the changes they send, then tell
    /// them about ours.  A change is morphed in and becomes a history node, so an edit it
    /// replaces is still there to go back to.
    pub(super) fn doc_sync(&mut self, e: &mut Engine) {
        for mut c in crate::doctap::incoming() {
            // only the newest change per patch matters, made from the oldest base waiting
            if let Some(k) = self.doc_pending.iter().position(|q| q.path == c.path) {
                let old = self.doc_pending.remove(k);
                c.base = old.base.or(c.base);
            }
            self.doc_pending.push(c);
        }
        let busy = self.mid_edit();
        for c in std::mem::take(&mut self.doc_pending) {
            let p = c.path.clone();
            let Some(i) = self.docs.iter().position(|d| !d.untitled && crate::doctap::canonical(&d.path) == p) else {
                // not open: the file takes it, ready for when it is
                if let Err(err) = std::fs::write(&p, &c.text) {
                    e.w.error(&format!("{}: {err}", p.display()));
                }
                continue;
            };
            if i == self.cur && busy {
                self.doc_pending.push(c);
                continue;
            }
            if i == self.cur {
                self.hist_check();
            }
            // changed here too since their base: keep both
            let body = |t: &str| t.split_once('\n').map_or("", |x| x.1).to_string();
            let head = self.docs[i].hist.head_text().to_string();
            let text = match &c.base {
                Some(b) if body(b) != body(&head) => merge::merge(b, &head, &c.text).unwrap_or_else(|| c.text.clone()),
                _ => c.text.clone(),
            };
            if std::env::var_os("RPD_PEER_DEBUG").is_some() {
                let bx = |t: &str| t.lines().filter(|l| l.starts_with("#X obj") || l.starts_with("#X msg")).map(|l| l.split_whitespace().skip(2).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(", ");
                eprintln!("doctap apply: base [{}]\n  head [{}]\n  result [{}]", c.base.as_deref().map(bx).unwrap_or_default(), bx(&head), bx(&text));
            }
            let Ok(target) = parse(&text) else {
                e.w.error(&format!("{}: a change from a piece couldn't be read", p.display()));
                continue;
            };
            let d = &mut self.docs[i];
            doc::morph(e, &mut d.root, target);
            let mut now = String::new();
            save_canvas(&d.root, &mut now);
            if now == d.hist.head_text() {
                crate::doctap::changed(&d.path, &now, Some(&c.text));
                d.told = now;
                continue;
            }
            let label = format!("peer: {}", describe(d.hist.head_text(), &now));
            // keep the shown subpatch if it's still there
            let mut ok = true;
            let mut cv = &d.root;
            for &k in &d.view {
                match cv.boxes.get(k).and_then(|b| b.sub.as_deref()) {
                    Some(s) => cv = s,
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                d.view.clear();
            }
            d.hist.commit(now.clone(), label, d.view.clone());
            crate::doctap::changed(&d.path, &now, Some(&c.text));
            d.told = now;
            d.dirty = true;
            if i == self.cur {
                self.reset_view_state();
            }
            self.dirty = true;
        }
        for d in self.docs.iter_mut().filter(|d| !d.untitled) {
            if d.hist.head_text() != d.told {
                d.told = d.hist.head_text().to_string();
                crate::doctap::changed(&d.path, &d.told, None);
            }
        }
    }

    /// Show node `n`: morph the live patch into its snapshot.
    pub(super) fn checkout(&mut self, e: &mut Engine, n: usize) {
        self.hist_check();
        self.finish_edit(e);
        let d = &mut self.docs[self.cur];
        if n >= d.hist.nodes.len() || n == d.hist.head {
            return;
        }
        let Ok(target) = parse(&d.hist.nodes[n].text) else {
            e.w.error("history: can't read snapshot");
            return;
        };
        doc::morph(e, &mut d.root, target);
        // keep the shown subpatch if it still exists, else the node's own view
        let valid = |root: &CanvasD, v: &[usize]| {
            let mut c = root;
            for &i in v {
                match c.boxes.get(i).and_then(|b| b.sub.as_deref()) {
                    Some(s) => c = s,
                    None => return false,
                }
            }
            true
        };
        let old_view = d.view.clone();
        let nv = d.hist.nodes[n].view.clone();
        d.view = if valid(&d.root, &nv) { nv } else if valid(&d.root, &old_view) { old_view } else { vec![] };
        d.hist.set_head(n);
        d.dirty = d.hist.saved != Some(n);
        self.reset_view_state();
    }

    pub(super) fn undo(&mut self, e: &mut Engine) {
        self.hist_check();
        if let Some(n) = self.docs[self.cur].hist.undo_target() {
            self.checkout(e, n);
        }
    }

    pub(super) fn redo(&mut self, e: &mut Engine) {
        self.hist_check();
        if let Some(n) = self.docs[self.cur].hist.redo_target() {
            self.checkout(e, n);
        }
    }

    pub(super) fn switch_branch(&mut self, e: &mut Engine, b: usize) {
        let d = &mut self.docs[self.cur];
        if b >= d.hist.branches.len() {
            return;
        }
        let tip = d.hist.branches[b].1;
        if tip == d.hist.head {
            d.hist.branch = b;
            return;
        }
        self.checkout(e, tip);
        self.docs[self.cur].hist.branch = b;
    }

    pub(super) fn history_wheel(&mut self, dy: i32) {
        let rows = self.rows() as usize;
        let h = &mut self.docs[self.cur].hist;
        let max = h.nodes.len().saturating_sub(rows);
        h.scroll = (h.scroll as i64 + dy as i64 * 3).clamp(0, max as i64) as usize;
    }

    /// Click in the panel: the branch button, a branch tag, or a node row.
    pub(super) fn history_click(&mut self, e: &mut Engine, m: (i32, i32)) {
        let x0 = self.panel_x();
        let tags = std::mem::take(&mut self.hist_tags);
        for &(x, y, w, b) in &tags {
            if m.0 >= x && m.0 < x + w && m.1 >= y && m.1 < y + ROW_H {
                self.hist_tags = tags;
                self.switch_branch(e, b);
                return;
            }
        }
        self.hist_tags = tags;
        if m.1 < self.top() + ROW_H + 4 {
            if m.0 >= x0 + PANEL_W - 70 {
                self.hist_check();
                self.start_prompt(PromptKind::Branch);
            }
            return;
        }
        let row = (m.1 - self.top() - ROW_H - 6) / ROW_H;
        let h = &self.docs[self.cur].hist;
        let idx = h.nodes.len() as i64 - 1 - h.scroll as i64 - row as i64;
        if idx >= 0 && (idx as usize) < h.nodes.len() {
            self.checkout(e, idx as usize);
        }
    }

    pub(super) fn draw_history(&mut self) {
        let x0 = self.panel_x();
        let y0 = self.top();
        let h = self.hist_bottom() - self.top();
        self.fb.fill(x0, y0, PANEL_W, h, CON_BG);
        self.fb.fill(x0, y0, 1, h, BAR_LINE);
        let ty = y0 + 3;
        let hist = &self.docs[self.cur].hist;
        let bname = hist.branches[hist.branch].0.clone();
        self.font.text(&mut self.fb, x0 + 8, ty, "HISTORY", DIM, 1);
        self.font.text(&mut self.fb, x0 + 8 + 8 * CW, ty, &format!("on {}", bname), FG, 1);
        self.fb.rect(x0 + PANEL_W - 70, y0 + 3, 62, ROW_H, BAR_LINE, 1);
        self.font.text(&mut self.fb, x0 + PANEL_W - 66, ty + 1, "+branch", DIM, 1);
        let top = y0 + ROW_H + 6;
        self.fb.fill(x0 + 1, top - 2, PANEL_W - 1, 1, BAR_LINE);
        let rows = self.rows() as usize;
        let hist = &self.docs[self.cur].hist;
        let n = hist.nodes.len();
        let lanes = hist.lanes();
        let nl = (hist.branches.len().min(MAX_LANES)) as i32;
        // row r shows node n-1-scroll-r
        let row_of = |i: usize| -> i64 { n as i64 - 1 - hist.scroll as i64 - i as i64 };
        let cy = |r: i64| (top + r as i32 * ROW_H + ROW_H / 2) as f32;
        let lx = |l: usize| (x0 + 10 + (l % MAX_LANES) as i32 * LANE_W) as f32;
        let mut lines = vec![];
        let mut dots = vec![];
        for i in 0..n {
            let r = row_of(i);
            let Some(p) = hist.nodes[i].parent else { continue };
            let rp = row_of(p);
            if (r < 0 && rp < 0) || (r >= rows as i64 && rp >= rows as i64) {
                continue;
            }
            // a fork leaves the parent's lane diagonally, then runs straight up its own
            let (xa, xb) = (lx(lanes[i]), lx(lanes[p]));
            let (ya, yb) = (cy(r), cy(rp));
            let col = LANE_COLORS[lanes[i] % LANE_COLORS.len()];
            if xa == xb {
                lines.push((xa, ya, xb, yb, col));
            } else {
                lines.push((xb, yb, xa, yb - ROW_H as f32, col));
                lines.push((xa, yb - ROW_H as f32, xa, ya, col));
            }
        }
        let text_x = x0 + 26 + nl * LANE_W;
        let mut tags_out = vec![];
        let mut texts = vec![];
        for r in 0..rows {
            let idx = n as i64 - 1 - hist.scroll as i64 - r as i64;
            if idx < 0 {
                break;
            }
            let i = idx as usize;
            let node = &hist.nodes[i];
            let y = top + r as i32 * ROW_H;
            let head = i == hist.head;
            dots.push((lx(lanes[i]), cy(r as i64), LANE_COLORS[lanes[i] % LANE_COLORS.len()], head, hist.saved == Some(i)));
            let mut x = text_x;
            for (b, (name, tip)) in hist.branches.iter().enumerate() {
                if *tip == i {
                    let w = (name.chars().count() as i32 + 1) * CW;
                    let cur = b == hist.branch;
                    texts.push((x, y, format!("{}", name), if cur { BADGE_TEXT } else { DIM }, Some((LANE_COLORS[lanes[i] % LANE_COLORS.len()], cur, w))));
                    tags_out.push((x - 3, y, w + 2, b));
                    x += w + 4;
                }
            }
            let label = format!("{}  {}", node.label, ago(node.time));
            let room = ((x0 + PANEL_W - 6 - x) / CW).max(0) as usize;
            let label: String = if label.chars().count() > room { label.chars().take(room.saturating_sub(1)).chain(std::iter::once('~')).collect() } else { label };
            texts.push((x, y, label, if head { FG } else { DIM }, None));
            if head {
                self.fb.fill_alpha(x0 + 1, y, PANEL_W - 1, ROW_H, SEL, 0.18);
            }
        }
        self.fb.set_clip(x0 + 1, top, PANEL_W - 1, rows as i32 * ROW_H);
        for (xa, ya, xb, yb, c) in lines {
            self.fb.line(xa, ya, xb, yb, c, 2.0);
        }
        self.fb.no_clip();
        for (x, y, c, head, saved) in dots {
            // nodes are 1:2 diamonds like the top bar's save mark; the head gets an outline
            // around it, the saved state a hollow diamond beside it
            let (x, y) = (x + 0.5, y + 0.5);
            if head {
                self.fb.diamond(x, y, 5.5, 11.0 - 2.0, FG, false);
            }
            self.fb.diamond(x, y, 3.5, 7.0, c, true);
            if saved {
                self.fb.diamond(x + 9.0, y, 2.5, 5.0, DIM, false);
            }
        }
        for (x, y, s, c, tag) in texts {
            if let Some((tc, cur, w)) = tag {
                if cur {
                    self.fb.fill(x - 3, y + 1, w + 2, ROW_H - 2, tc);
                } else {
                    self.fb.rect(x - 3, y + 1, w + 2, ROW_H - 2, tc, 1);
                }
            }
            self.font.text(&mut self.fb, x, y + 1, &s, c, 1);
        }
        self.hist_tags = tags_out;
        if n > rows {
            let total = n as f32;
            let bh = (h as f32 * rows as f32 / total).max(10.0);
            let by = top as f32 + (h - ROW_H - 6) as f32 * hist.scroll as f32 / total;
            self.fb.fill(x0 + PANEL_W - 3, by as i32, 2, bh as i32, BAR_LINE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_fork_and_file() {
        let mut h = History::new("a\n".into());
        h.commit("b\n".into(), "b".into(), vec![]);
        h.commit("c\n".into(), "c".into(), vec![1, 2]);
        assert_eq!(h.undo_target(), Some(1));
        h.set_head(1);
        assert_eq!(h.redo_target(), Some(2));
        // editing after an undo forks a branch and keeps main's tip
        h.commit("d;\nwith newline\n".into(), "d".into(), vec![]);
        assert_eq!(h.branches.len(), 2);
        assert_eq!(h.branches[0].1, 2);
        assert_eq!(h.branch, 1);
        assert_eq!(h.lanes(), vec![0, 0, 0, 1]);
        // switching back to main's tip
        h.set_head(2);
        assert_eq!(h.branch, 0);
        let p = std::env::temp_dir().join(format!("rpdhist-test-{}", std::process::id()));
        h.write(&p).unwrap();
        let r = History::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!(r.nodes.len(), 4);
        assert_eq!(r.nodes[3].text, "d;\nwith newline\n");
        assert_eq!(r.nodes[2].view, vec![1, 2]);
        assert_eq!((r.head, r.branch), (2, 0));
        assert_eq!(r.branches, h.branches);
    }

    #[test]
    fn labels() {
        let a = "#N canvas 0 50 450 300 12;\n#X obj 10 10 f;\n";
        let b = "#N canvas 0 50 450 300 12;\n#X obj 30 10 f;\n";
        assert_eq!(describe(a, b), "move f");
        let c = "#N canvas 0 50 450 300 12;\n#X obj 30 10 f;\n#X obj 30 40 + 1;\n#X connect 0 0 1 0;\n";
        assert_eq!(describe(b, c), "add + 1");
        assert_eq!(describe(c, b), "delete + 1");
    }
}
