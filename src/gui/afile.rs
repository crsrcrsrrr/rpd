//! [afile~] in the editor: drawn as a filled waveform, a lane per channel, with a playhead
//! (the played part brighter), under two lines of name / time and format / rate (the rate
//! red when it differs from the engine's).  Buttons: play / pause, stop, loop.  Click a lane
//! to play from there; drag across the lanes to set the play range (drag its edge markers to
//! move them, double-click a lane to clear it).  Loop and range are kept in the box's
//! arguments (`-loop`, `-range <start ms> <end ms>`).  Sounds dragged from the FILES sidebar are dropped as an [afile~]
//! player (grabbed by the right half of the row) or loaded into arrays (left half): graphs
//! plus [loadbang] -> [read -resize ...( -> [soundfiler], so the patch keeps the file's
//! name and folder and reloads it when opened, in Pd too.

use super::*;
use crate::objects::afile::AFile;
use std::path::{Component, Path, PathBuf};

const W: i32 = 260;
const HEAD: i32 = 2 * LH + 4;
const RED: Color = rgb(230, 60, 60);
/// the play / pause and stop buttons at the left of the top line: each this wide
const BTN: i32 = 14;

pub(super) fn of<'a>(e: &'a Engine, b: &BoxD) -> Option<&'a AFile> {
    if b.kind != Kind::Obj || b.class() != "afile~" {
        return None;
    }
    b.inst.main.and_then(|id| e.obj_ref(id)).and_then(|o| o.as_any()).and_then(|a| a.downcast_ref::<AFile>())
}

fn lane(ch: usize) -> i32 {
    (96 / ch.max(1) as i32).clamp(6, 40)
}

pub(super) fn size(a: &AFile) -> (i32, i32) {
    if a.frames == 0 && a.loading.is_none() {
        return (W, HEAD + 20);
    }
    (W, HEAD + lane(a.ch) * a.ch as i32 + 2)
}

fn clock(secs: f64) -> String {
    let t = (secs * 10.0).round() as u64;
    format!("{}:{:02}.{}", t / 600, t / 10 % 60, t % 10)
}

/// `dir` written relative to `base` when it lies under it or near it (so the patch and its
/// sounds can move together), absolute when they share nothing but the root.
pub(super) fn rel_dir(base: Option<&Path>, dir: &Path) -> String {
    let Some(base) = base else { return dir.display().to_string() };
    let b: Vec<Component> = base.components().collect();
    let d: Vec<Component> = dir.components().collect();
    let common = b.iter().zip(&d).take_while(|(x, y)| x == y).count();
    if common <= 1 {
        return dir.display().to_string();
    }
    let mut r = PathBuf::new();
    for _ in common..b.len() {
        r.push("..");
    }
    for c in &d[common..] {
        r.push(c);
    }
    if r.as_os_str().is_empty() {
        ".".into()
    } else {
        r.display().to_string()
    }
}

/// An array name from a file name: Pd-safe characters only.
fn array_base(stem: &str) -> String {
    let s: String = stem.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect();
    if s.is_empty() || s.chars().next().unwrap().is_ascii_digit() {
        format!("snd_{}", s)
    } else {
        s
    }
}

impl Gui {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_afile(&mut self, e: &Engine, a: &AFile, x: i32, y: i32, w: i32, h: i32, col: Color) {
        let z = self.z;
        self.fb.fill(x, y, w, h, rgb(8, 8, 8));
        self.fb.rect(x, y, w, h, col, z);
        let cols = ((w - 8 * z) / (CW * z)).max(4) as usize;
        let secs = a.frames as f64 / a.sr.max(1) as f64;
        let name = a.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "afile~".into());
        let moving = a.on || a.pos > 0.0;
        let time = if moving { format!("{}/{}", clock(a.pos / a.sr.max(1) as f64), clock(secs)) } else { clock(secs) };
        // play / pause, stop
        let (bs, by) = (BTN * z, y + 2 * z);
        let bx = x + 3 * z;
        let (pc, sc) = (if a.on { FG } else { SEL }, SEL);
        let (s, cy) = (8 * z, by + LH * z / 2);
        if a.on {
            self.fb.fill(bx + 2 * z, cy - s / 2, 3 * z, s, pc);
            self.fb.fill(bx + 7 * z, cy - s / 2, 3 * z, s, pc);
        } else {
            let tw = 8 * z;
            for c in 0..tw {
                let hh = (s / 2) * (tw - c) / tw;
                self.fb.fill(bx + 2 * z + c, cy - hh, 1, 2 * hh + 1, pc);
            }
        }
        self.fb.fill(bx + bs + 2 * z, cy - s / 2 + z, s - z, s - z, sc);
        // loop: a loop of arrow, lit when on
        let lx0 = bx + 2 * bs + z;
        if a.looping {
            self.fb.fill(lx0, by, bs - z, LH * z - 2 * z, rgb(70, 70, 70));
        }
        let lc = if a.looping { FG } else { DIM };
        let (l0, l1) = (lx0 + 2 * z, lx0 + bs - 3 * z);
        let (t0, t1) = (cy - 3 * z, cy + 3 * z);
        self.fb.fill(l0, t0, l1 - l0, z, lc);
        self.fb.fill(l0, t1, l1 - l0, z, lc);
        self.fb.fill(l0, t0, z, t1 - t0 + z, lc);
        self.fb.fill(l1, t0, z, t1 - t0 - 2 * z, lc);
        // arrow head on the right side, pointing down
        for k in 0..3 * z {
            self.fb.fill(l1 - 2 * z + k / 2, t1 - 3 * z + k / 2, 2 * z + 1 - k, 1, lc);
        }
        let cols = cols.saturating_sub((3 * BTN / CW + 1) as usize);
        let room = cols.saturating_sub(time.len() + 1);
        let name: String = if name.chars().count() > room { name.chars().take(room.saturating_sub(1)).chain(std::iter::once('…')).collect() } else { name };
        let ty = y + 2 * z;
        self.font.text(&mut self.fb, bx + 3 * bs + 3 * z, ty, &name, FG, z);
        self.font.text(&mut self.fb, x + w - 4 * z - time.len() as i32 * CW * z, ty, &time, if a.on { ON } else { DIM }, z);
        let ty2 = ty + LH * z;
        if a.frames == 0 {
            let msg = if a.loading.is_some() { "loading…".to_string() } else { a.err.clone().unwrap_or_else(|| "empty file".into()) };
            let msg: String = msg.chars().take(cols).collect();
            self.font.text(&mut self.fb, x + 4 * z, ty2, &msg, DIM, z);
            return;
        }
        // format line; the rate red when it isn't the engine's (it plays resampled)
        let i = &a.info;
        let mut fmt = i.format.clone();
        if i.lossy {
            if secs > 0.0 && i.bytes > 0 {
                fmt += &format!(" {}k", (i.bytes as f64 * 8.0 / secs / 1000.0).round() as u64);
            }
        } else if let Some(b) = i.bits {
            fmt += &format!(" {}{}", b, if i.codec.starts_with("pcm_f") { "f" } else { "b" });
        }
        fmt += &format!(" {}ch ", a.ch);
        let rate = format!("{}Hz", a.sr);
        let mut fx = x + 4 * z;
        self.font.text(&mut self.fb, fx, ty2, &fmt, DIM, z);
        fx += fmt.chars().count() as i32 * CW * z;
        let off = (a.sr as f64 - e.w.sr).abs() > 0.5;
        self.font.text(&mut self.fb, fx, ty2, &rate, if off { RED } else { DIM }, z);
        if a.has_range() {
            let (lo, hi) = a.range_frames();
            let r = format!("{}–{}", clock(lo / a.sr.max(1) as f64), clock(hi / a.sr.max(1) as f64));
            let rx = x + w - 4 * z - r.chars().count() as i32 * CW * z;
            if rx > fx + rate.len() as i32 * CW * z + CW * z {
                self.font.text(&mut self.fb, rx, ty2, &r, SEL, z);
            }
        }
        // lanes
        let l = lane(a.ch) * z;
        let (lx, lw) = (x + z, w - 2 * z);
        let y0 = y + HEAD * z;
        let n = a.peaks.first().map(|p| p.len()).unwrap_or(0);
        let ph = if moving { Some(((a.pos / a.frames.max(1) as f64) * lw as f64) as i32) } else { None };
        // the play range: outside it dimmer
        let (rlo, rhi) = a.range_frames();
        let ranged = a.has_range();
        let fx_of = |f: f64| ((f / a.frames.max(1) as f64) * lw as f64) as i32;
        let (rx0, rx1) = (fx_of(rlo), fx_of(rhi));
        for (c, peaks) in a.peaks.iter().enumerate() {
            let ly = y0 + c as i32 * l;
            let mid = ly + l / 2;
            self.fb.fill(lx, ly, lw, l - if l > 4 { 1 } else { 0 }, rgb(18, 18, 18));
            let half = (l - 2).max(1) as f32 / 2.0;
            for px in 0..lw {
                let s0 = px as usize * n / lw as usize;
                let s1 = ((px + 1) as usize * n / lw as usize).max(s0 + 1).min(n);
                let (mut lo, mut hi) = (0f32, 0f32);
                for &(a, b) in &peaks[s0..s1] {
                    lo = lo.min(a);
                    hi = hi.max(b);
                }
                let y1 = mid - (hi.clamp(-1.0, 1.0) * half).round() as i32;
                let y2 = mid - (lo.clamp(-1.0, 1.0) * half).round() as i32;
                let played = ph.map(|p| px < p).unwrap_or(false);
                let inside = !ranged || (px >= rx0 && px < rx1);
                let wc = match (played, inside) {
                    (true, true) => FG,
                    (false, true) => rgb(140, 140, 140),
                    (true, false) => rgb(110, 110, 110),
                    (false, false) => rgb(60, 60, 60),
                };
                self.fb.fill(lx + px, y1, 1, (y2 - y1).max(1), wc);
            }
            if l >= LH * z {
                self.font.text(&mut self.fb, lx + 2 * z, ly, &(c + 1).to_string(), DIM, z);
            }
        }
        if ranged {
            // start / end markers with a small flag at the top
            let lh = l * a.ch as i32;
            for (k, mx) in [rx0, rx1.min(lw - 1)].into_iter().enumerate() {
                self.fb.fill(lx + mx, y0, z.max(1), lh, SEL);
                let dir = if k == 0 { 1 } else { -1 };
                for r in 0..4 * z {
                    let len = 4 * z - r;
                    let sx = if dir > 0 { lx + mx } else { lx + mx - len + 1 };
                    self.fb.fill(sx, y0 + r, len, 1, SEL);
                }
            }
        }
        if let Some(p) = ph {
            self.fb.fill(lx + p.min(lw - 1), y0, z.max(1), l * a.ch as i32, FG);
        }
    }

    /// The waveform's x span (patch coordinates) of afile~ box `i`.
    fn afile_lanes(&self, e: &Engine, i: usize) -> Option<(i32, i32)> {
        let g = self.geo(self.cv(), i, e)?;
        Some((g.x + 1, (g.w - 2).max(1)))
    }

    /// ms at patch x on box `i`'s waveform.
    fn afile_ms_at(&self, e: &Engine, i: usize, px: i32) -> Option<f64> {
        let a = of(e, &self.cv().boxes[i])?;
        let (lx, lw) = self.afile_lanes(e, i)?;
        let f = ((px - lx) as f64 / lw as f64).clamp(0.0, 1.0);
        Some(f * a.frames as f64 * 1000.0 / a.sr.max(1) as f64)
    }

    pub(super) fn afile_play_at(&mut self, e: &mut Engine, i: usize, px: i32) {
        let Some(ms) = self.afile_ms_at(e, i, px) else { return };
        let Some(id) = self.cv().boxes[i].inst.main else { return };
        e.deliver(id, 0, Msg::new(sym("play"), vec![Atom::F(ms as f32)]));
        if !e.w.dsp_on {
            self.toasts.push(("DSP is off: afile~ plays once it's on".into(), Instant::now(), None));
        }
    }

    /// Dragging on the waveform: a new range from `x0`, or move the grabbed marker.
    pub(super) fn afile_range_drag(&mut self, e: &mut Engine, i: usize, x0: i32, p: (i32, i32), grab: u8) {
        let Some(id) = self.cv().boxes[i].inst.main else { return };
        let Some(a) = of(e, &self.cv().boxes[i]) else { return };
        let sr = a.sr.max(1) as f64;
        let (lo, hi) = a.range_frames();
        let (lo, hi) = (lo * 1000.0 / sr, hi * 1000.0 / sr);
        let Some(here) = self.afile_ms_at(e, i, p.0) else { return };
        let (s, t) = match grab {
            1 => (here, hi),
            2 => (lo, here),
            _ => {
                let Some(from) = self.afile_ms_at(e, i, x0) else { return };
                (from, here)
            }
        };
        let (s, t) = (s.min(t), s.max(t));
        e.deliver(id, 0, Msg::new(sym("range"), vec![Atom::F(s as f32), Atom::F(t as f32)]));
    }

    /// Write the object's loop and range into the box's arguments (so the patch saves them)
    /// without re-creating it.
    pub(super) fn afile_save_args(&mut self, e: &mut Engine, i: usize) {
        let Some(a) = of(e, &self.cv().boxes[i]) else { return };
        let (looping, ranged) = (a.looping, a.has_range());
        let (lo, hi) = a.range_frames();
        let sr = a.sr.max(1) as f64;
        let ms = |f: f64| fmt_g(((f * 1000.0 / sr) * 10.0).round() as f32 / 10.0);
        let tok = inspector::tokens(&self.cv().boxes[i].text);
        let mut t: Vec<String> = tok.into_iter().take(3).collect();
        if looping {
            t.push("-loop".into());
        }
        if ranged {
            t.push("-range".into());
            t.push(ms(lo));
            t.push(ms(hi));
        }
        let text = t.join(" ");
        let c = cvm(&mut self.docs, self.cur);
        if c.boxes[i].text != text {
            c.boxes[i].text = text;
            c.boxes[i].exact = None;
            self.touched(e);
        }
    }

    /// Run mode click at patch point `p` on afile~ box `i`.
    pub(super) fn afile_click(&mut self, e: &mut Engine, i: usize, g: &Geo, p: (i32, i32)) {
        let b = &self.cv().boxes[i];
        let Some(id) = b.inst.main else { return };
        let Some(a) = of(e, b) else { return };
        let (on, frames, looping, ranged) = (a.on, a.frames, a.looping, a.has_range());
        let (rlo, rhi) = a.range_frames();
        let top = p.1 < g.y + 2 + LH;
        if top && p.0 >= g.x + 3 + BTN && p.0 < g.x + 3 + 2 * BTN {
            e.deliver(id, 0, Msg::new(sym("stop"), vec![]));
            return;
        } else if top && p.0 >= g.x + 3 + 2 * BTN && p.0 < g.x + 3 + 3 * BTN {
            e.deliver(id, 0, Msg::new(sym("loop"), vec![Atom::F(if looping { 0.0 } else { 1.0 })]));
            self.afile_save_args(e, i);
            return;
        } else if p.1 < g.y + HEAD {
            // the play / pause button, or anywhere else on the top lines
            e.deliver(id, 0, Msg::new(sym(if on { "pause" } else { "resume" }), vec![]));
        } else if frames > 0 {
            if self.clicks >= 2 && ranged {
                // double click: the whole file again
                e.deliver(id, 0, Msg::new(sym("range"), vec![]));
                self.afile_save_args(e, i);
                return;
            }
            // near a marker: move it; elsewhere: a click plays, a drag makes a new range
            let (lx, lw) = (g.x + 1, (g.w - 2).max(1));
            let mx = |f: f64| lx + ((f / frames as f64) * lw as f64) as i32;
            let grab = if ranged && (p.0 - mx(rlo)).abs() <= 4 {
                1
            } else if ranged && (p.0 - mx(rhi)).abs() <= 4 {
                2
            } else {
                0
            };
            self.drag = Drag::ARange { idx: i, x0: p.0, moved: grab != 0, grab };
            return;
        }
        if !e.w.dsp_on {
            self.toasts.push(("DSP is off: afile~ plays once it's on".into(), Instant::now(), None));
        }
    }

    /// While a sound is dragged out of the sidebar: what the drop will make, at the pointer.
    pub(super) fn draw_drop_ghost(&mut self) {
        let Drag::File { path, array } = &self.drag else { return };
        if self.in_browser(self.mouse) {
            return;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let t = format!("{} {}", if *array { "arrays:" } else { "afile~" }, name);
        let (x, y) = (self.mouse.0 + 12, self.mouse.1 + 10);
        let w = t.chars().count() as i32 * CW + 10;
        let ok = self.in_canvas(self.mouse);
        self.fb.fill_alpha(x, y, w, LH + 6, rgb(20, 20, 20), 0.9);
        self.fb.rect(x, y, w, LH + 6, if ok { SEL } else { BAR_LINE }, 1);
        self.font.text(&mut self.fb, x + 5, y + 3, &t, if ok { FG } else { DIM }, 1);
    }

    /// A sound dropped from the FILES sidebar at screen point `m`.
    pub(super) fn drop_sound(&mut self, e: &mut Engine, path: &Path, array: bool, m: (i32, i32)) {
        self.finish_edit(e);
        self.edit = true;
        let (x, y) = self.to_patch(m);
        let d = &self.docs[self.cur];
        let base = if d.untitled { None } else { d.path.parent().map(|p| p.to_path_buf()) };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let dir = rel_dir(base.as_deref(), path.parent().unwrap_or(Path::new(".")));
        let esc = doc::escape_sym;
        if !array {
            let text = format!("afile~ {} {}", esc(&name), esc(&dir));
            let i = cvm(&mut self.docs, self.cur).add_box(e, BoxD::new(Kind::Obj, x, y, &text));
            self.finish_place(e, i);
            return;
        }
        // arrays: the file's channel count and length decide the graphs
        // the header's channels and length size the graphs (decoding waits for the loadbang
        // read, on its own thread in a live run); decode only when the header doesn't say
        let inf = crate::sound::info(path);
        let (ch, frames) = match (inf.ch, inf.frames) {
            (c, Some(f)) if c > 0 && f > 0 => (c, f as usize),
            _ => match crate::sound::load(path) {
                Ok(s) => (s.ch.max(1), s.frames().max(1)),
                Err(x) => {
                    self.toasts.push((x, Instant::now(), None));
                    return;
                }
            },
        };
        let stem = array_base(&path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let names_for = |b: &str| -> Vec<String> { if ch == 1 { vec![b.to_string()] } else { (1..=ch).map(|k| format!("{}-{}", b, k)).collect() } };
        let taken = |v: &[String]| v.iter().any(|n| e.w.arrays.contains_key(n.as_str()));
        let mut names = names_for(&stem);
        let mut k = 2;
        while taken(&names) {
            names = names_for(&format!("{}{}", stem, k));
            k += 1;
        }
        let file = if dir == "." { name.clone() } else { format!("{}/{}", dir, name) };
        let gh = if ch == 1 { 100 } else { (200 / ch as i32).clamp(40, 80) };
        let mut t = String::from("#N canvas 0 50 450 300 (subpatch) 0;\n");
        t += &format!("#X obj {} {} loadbang;\n", x, y);
        t += &format!("#X msg {} {} read -resize {} {};\n", x, y + 25, esc(&file), names.join(" "));
        t += &format!("#X obj {} {} soundfiler;\n", x, y + 50);
        for (c, n) in names.iter().enumerate() {
            let gy = y + 85 + c as i32 * (gh + 25);
            // flags 0: points (drawn as a filled min/max per pixel), contents not saved in the patch
            t += &format!("#N canvas 0 50 450 250 (subpatch) 0;\n#X array {} {} float 0;\n#X coords 0 1 {} -1 240 {} 1 0 0;\n#X restore {} {} graph;\n", n, frames, frames, gh, x, gy);
        }
        t += "#X connect 0 0 1 0;\n#X connect 1 0 2 0;\n";
        let new = cvm(&mut self.docs, self.cur).paste(e, &t, 0, 0);
        // load it now, as the loadbang will when the patch opens
        if let Some(id) = new.get(1).and_then(|&k| self.cv().boxes.get(k)).and_then(|b| b.inst.main) {
            e.deliver(id, 0, Msg::bang());
        }
        self.sel = new;
        self.sel_conn = None;
        self.touched(e);
    }
}
