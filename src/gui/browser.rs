//! The sidebar, two tabs:
//! - FILES (Ctrl+Shift+F): browse folders, open patches, audition sound files and convert
//!   them to WAV -- the formats Pd can't read (MP3, FLAC, Ogg, M4A ...), and any sound
//!   file to another sample rate.  The last sound clicked shows at the foot: a waveform
//!   lane per channel (click to play from there) and its format, length and tags.  The
//!   header's audition toggle turns play-on-click off, to just look at files.
//! - OBJ (Ctrl+Shift+O): every object class rpd has; click to place one, ? for its help.

use super::*;
use crate::sound;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

pub const SIDE_W: i32 = 250;
const ROW: i32 = LH + 6;
const HEAD: i32 = 2 * ROW + 6;
const CONV_W: i32 = 40;
const HELP_W: i32 = 22;
/// the audition toggle in the FILES header: x range
const AUD_X: i32 = 56;
const AUD_W: i32 = 10 + 5 + 8 * CW;
/// peak buckets kept per channel for the waveform
const BUCKETS: usize = 1024;
/// sample rates the converter offers; None = keep the file's
const RATES: &[Option<u32>] = &[None, Some(44100), Some(48000), Some(88200), Some(96000), Some(22050)];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Up,
    Dir,
    Patch,
    Sound,
}

struct Entry {
    name: String,
    path: PathBuf,
    kind: Kind,
}

/// The last sound clicked: shown at the foot of the FILES tab as one waveform lane per
/// channel, with its format, length and tags.  Keeps the samples, so a click on the
/// waveform plays from there without decoding again.
pub struct Wave {
    path: PathBuf,
    data: Arc<Vec<f32>>,
    ch: usize,
    sr: u32,
    frames: usize,
    /// per channel, BUCKETS (min, max) pairs
    peaks: Vec<Vec<(f32, f32)>>,
    info: sound::Info,
}

type Loaded = Result<Wave, String>;

fn analyse(p: &Path) -> Loaded {
    let s = sound::load(p)?;
    let info = sound::info(p);
    let (ch, frames) = (s.ch.max(1), s.frames());
    let peaks = sound::peaks(&s, BUCKETS);
    Ok(Wave { path: p.to_path_buf(), data: Arc::new(s.data), ch, sr: s.sr, frames, peaks, info })
}

fn clock(secs: f64) -> String {
    let ms = (secs * 1000.0).round() as u64;
    let (h, m, s, r) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if h > 0 {
        format!("{}:{:02}:{:02}.{:03}", h, m, s, r)
    } else {
        format!("{}:{:02}.{:03}", m, s, r)
    }
}

fn size(b: u64) -> String {
    match b {
        0..=1023 => format!("{} B", b),
        1024..=1_048_575 => format!("{:.1} KB", b as f64 / 1024.0),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", b as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", b as f64 / 1_073_741_824.0),
    }
}

impl Wave {
    /// the text lines above the lanes
    fn lines(&self) -> Vec<(String, Color)> {
        let i = &self.info;
        let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let secs = self.frames as f64 / self.sr.max(1) as f64;
        let mut fmt = i.format.clone();
        if !i.codec.is_empty() {
            fmt += &format!("  {}", i.codec);
        }
        if i.lossy {
            if secs > 0.0 && i.bytes > 0 {
                fmt += &format!("  {} kb/s", (i.bytes as f64 * 8.0 / secs / 1000.0).round() as u64);
            }
        } else if let Some(b) = i.bits {
            fmt += &format!("  {}-bit{}", b, if i.codec.starts_with("pcm_f") { " float" } else { "" });
        }
        let chs = match self.ch {
            1 => "mono".to_string(),
            2 => "stereo".to_string(),
            n => format!("{} ch", n),
        };
        let mut v = vec![
            (name, FG),
            (fmt, DIM),
            (format!("{}  {} Hz  {}", chs, self.sr, clock(secs)), DIM),
            (format!("{} frames  {}", self.frames, size(i.bytes)), DIM),
        ];
        for (k, t) in i.tags.iter().take(4) {
            v.push((format!("{}: {}", k, t), DIM));
        }
        v
    }
}

#[derive(Default, Clone, Copy, PartialEq, Hash)]
pub enum Tab {
    #[default]
    Files,
    Objects,
}

/// A row of the object list: a group heading, or a class.
enum ORow {
    Head(&'static str),
    Class(String),
}

#[derive(Default)]
pub struct Browser {
    pub open: bool,
    pub tab: Tab,
    objs: Vec<ORow>,
    oscroll: usize,
    dir: PathBuf,
    entries: Vec<Entry>,
    scroll: usize,
    rate: usize,
    /// the file being auditioned (playing or still decoding)
    playing: Option<PathBuf>,
    decoding: Option<(PathBuf, Receiver<Loaded>)>,
    wave: Option<Wave>,
    /// clicking a sound doesn't play it, only shows it (the header's audition toggle off)
    quiet: bool,
    /// conversions running: source, result
    jobs: Vec<(PathBuf, Receiver<Result<PathBuf, String>>)>,
    /// the last file made, to mark it in the list
    made: Option<PathBuf>,
}

impl Browser {
    pub fn busy(&self) -> bool {
        self.decoding.is_some() || !self.jobs.is_empty()
    }

    fn rate(&self) -> Option<u32> {
        RATES[self.rate % RATES.len()]
    }

    fn list(&mut self, dir: &Path) {
        self.dir = dir.to_path_buf();
        self.scroll = 0;
        self.refresh();
    }

    fn refresh(&mut self) {
        let mut v: Vec<Entry> = vec![];
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for d in rd.flatten() {
                let name = d.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let path = d.path();
                let kind = if path.is_dir() {
                    Kind::Dir
                } else if path.extension().map(|x| x == "pd").unwrap_or(false) {
                    Kind::Patch
                } else if sound::is_sound(&path) {
                    Kind::Sound
                } else {
                    continue;
                };
                v.push(Entry { name, path, kind });
            }
        }
        v.sort_by_key(|a| (a.kind != Kind::Dir, a.name.to_lowercase()));
        if let Some(up) = self.dir.parent() {
            v.insert(0, Entry { name: "..".into(), path: up.to_path_buf(), kind: Kind::Up });
        }
        self.entries = v;
    }
}

impl Browser {
    /// Open the FILES tab on `dir` with `file` marked and scrolled into view.
    pub(super) fn show_file(&mut self, dir: &Path, file: &Path) {
        self.open = true;
        self.tab = Tab::Files;
        self.list(dir);
        self.made = Some(file.to_path_buf());
        if let Some(k) = self.entries.iter().position(|en| en.path == file) {
            self.scroll = k.saturating_sub(3);
        }
    }
}

impl Gui {
    pub(super) fn in_browser(&self, m: (i32, i32)) -> bool {
        self.files.open && m.0 < SIDE_W && m.1 >= self.top() && m.1 < self.fb.h - self.con_h()
    }

    /// FILES / OBJ: open the sidebar on that tab, or close it if it's showing it already.
    pub(super) fn sidebar(&mut self, e: &mut Engine, tab: Tab) {
        if self.files.open && self.files.tab != tab {
            self.files.tab = tab;
        } else {
            self.browser_toggle(e);
            self.files.tab = tab;
        }
        if tab == Tab::Objects && self.files.objs.is_empty() {
            self.list_objects(e);
        }
    }

    fn list_objects(&mut self, e: &Engine) {
        const GUIS: &[&str] = &["bng", "tgl", "nbx", "hsl", "vsl", "hradio", "vradio", "hdl", "vdl", "vu", "cnv", "knob", "floatatom", "symbolatom", "listbox", "hslider", "vslider", "toggle", "bang", "my_numbox", "my_canvas"];
        let mut names: Vec<String> = e.registry.keys().map(|k| k.to_string()).collect();
        names.sort_by_key(|n| n.to_lowercase());
        let mut rows = vec![];
        for (head, pick) in [("GUI", 0), ("control", 1), ("signal ~", 2)] {
            rows.push(ORow::Head(head));
            for n in &names {
                let g = if GUIS.contains(&n.as_str()) { 0 } else if n.ends_with('~') { 2 } else { 1 };
                if g == pick {
                    rows.push(ORow::Class(n.clone()));
                }
            }
        }
        self.files.objs = rows;
    }

    pub(super) fn browser_toggle(&mut self, e: &mut Engine) {
        self.files.open = !self.files.open;
        if self.files.open {
            if self.files.dir.as_os_str().is_empty() || !self.files.dir.is_dir() {
                let d = self.docs[self.cur].path.parent().map(|p| p.to_path_buf()).filter(|p| p.is_dir()).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                self.files.list(&d);
            } else {
                self.files.refresh();
            }
        } else {
            self.stop_audition(e);
        }
    }

    fn stop_audition(&mut self, e: &mut Engine) {
        e.w.preview = None;
        self.files.playing = None;
        self.files.decoding = None;
    }

    fn rows_shown(&self) -> usize {
        ((self.fb.h - self.con_h() - self.top() - HEAD - self.wave_h().0) / ROW).max(1) as usize
    }

    pub(super) fn browser_wheel(&mut self, dy: i32) {
        if self.files.tab == Tab::Objects {
            let max = self.files.objs.len().saturating_sub(self.rows_shown());
            self.files.oscroll = (self.files.oscroll as i64 + dy as i64 * 3).clamp(0, max as i64) as usize;
            return;
        }
        let max = self.files.entries.len().saturating_sub(self.rows_shown());
        self.files.scroll = (self.files.scroll as i64 + dy as i64 * 3).clamp(0, max as i64) as usize;
    }

    /// Each frame: pick up decoded sounds and finished conversions; notice playback end.
    pub(super) fn browser_poll(&mut self, e: &mut Engine) {
        if let Some((p, rx)) = &self.files.decoding {
            if let Ok(r) = rx.try_recv() {
                let p = p.clone();
                self.files.decoding = None;
                match r {
                    Ok(w) => {
                        let play = self.files.playing.as_ref() == Some(&p);
                        self.files.wave = Some(w);
                        if play {
                            self.play_wave(e, 0.0);
                        }
                    }
                    Err(x) => {
                        self.files.playing = None;
                        self.toasts.push((x, Instant::now()));
                    }
                }
            }
        } else if self.files.playing.is_some() && e.w.preview.is_none() {
            self.files.playing = None;
        }
        let mut done = vec![];
        for (k, (_, rx)) in self.files.jobs.iter().enumerate() {
            if let Ok(r) = rx.try_recv() {
                done.push((k, r));
            }
        }
        for (k, r) in done.into_iter().rev() {
            self.files.jobs.remove(k);
            match r {
                Ok(p) => {
                    self.toasts.push((format!("converted: {}", p.display()), Instant::now()));
                    self.files.made = Some(p);
                    self.files.refresh();
                }
                Err(x) => self.toasts.push((x, Instant::now())),
            }
        }
    }

    /// Audition the shown waveform's file from `frac` of the way in.
    fn play_wave(&mut self, e: &mut Engine, frac: f64) {
        let Some(w) = &self.files.wave else { return };
        if !self.io_status.audio {
            self.toasts.push(("no audio running: nothing to play on".into(), Instant::now()));
        }
        let step = w.sr as f64 / e.w.sr;
        let pos = (frac.clamp(0.0, 1.0) * w.frames as f64).floor();
        e.w.preview = Some(crate::engine::Preview { data: w.data.clone(), ch: w.ch, pos, step, gain: 0.7 });
        self.files.playing = Some(w.path.clone());
    }

    /// Height of the waveform panel at the foot of the FILES tab (0 when there is none),
    /// and the height of each channel lane in it.
    fn wave_h(&self) -> (i32, i32) {
        if self.files.tab != Tab::Files {
            return (0, 0);
        }
        if let Some((p, _)) = &self.files.decoding {
            if self.files.wave.as_ref().map(|w| &w.path != p).unwrap_or(true) {
                return (2 * ROW, 0);
            }
        }
        let Some(w) = &self.files.wave else { return (0, 0) };
        let lines = w.lines().len() as i32;
        let side = self.fb.h - self.con_h() - self.top();
        let text = lines * LH + 10;
        let room = (side / 2 - text - 8).max(w.ch as i32 * 2);
        let lane = (128 / w.ch as i32).clamp(10, 48).min(room / w.ch as i32).max(2);
        (text + lane * w.ch as i32 + 8, lane)
    }

    pub(super) fn browser_click(&mut self, e: &mut Engine, m: (i32, i32)) {
        let (wh, lane) = self.wave_h();
        let bottom = self.fb.h - self.con_h();
        if wh > 0 && m.1 >= bottom - wh {
            // the waveform: play from where it was clicked
            if lane > 0 && m.1 >= bottom - 8 - lane * self.files.wave.as_ref().map(|w| w.ch as i32).unwrap_or(0) - 2 {
                let frac = (m.0 - 8) as f64 / (SIDE_W - 17).max(1) as f64;
                self.play_wave(e, frac);
            }
            return;
        }
        let y = m.1 - self.top();
        if self.files.tab == Tab::Objects {
            if y < HEAD {
                return;
            }
            let k = ((y - HEAD) / ROW) as usize + self.files.oscroll;
            let Some(ORow::Class(n)) = self.files.objs.get(k) else { return };
            let n = n.clone();
            if m.0 >= SIDE_W - HELP_W - 6 {
                self.open_help(e, &n);
            } else {
                self.place_obj(e, &n);
            }
            return;
        }
        if y < ROW {
            // header: the audition toggle; the rate selector cycles
            if (AUD_X..AUD_X + AUD_W).contains(&m.0) {
                self.files.quiet = !self.files.quiet;
                if self.files.quiet {
                    e.w.preview = None;
                    self.files.playing = None;
                }
            } else if m.0 >= SIDE_W / 2 {
                self.files.rate = (self.files.rate + 1) % RATES.len();
            }
            return;
        }
        if y < HEAD {
            return;
        }
        let k = ((y - HEAD) / ROW) as usize + self.files.scroll;
        let Some(en) = self.files.entries.get(k) else { return };
        let (path, kind) = (en.path.clone(), en.kind);
        match kind {
            Kind::Up | Kind::Dir => self.files.list(&path),
            Kind::Patch => self.open(e, &path),
            Kind::Sound => {
                if m.0 >= SIDE_W - CONV_W - 6 && self.can_convert(&path) {
                    self.convert(path);
                } else {
                    // a click (audition) on release here; dragged out, it's dropped on the patch
                    self.drag = super::Drag::File { path, array: m.0 < SIDE_W / 2 };
                }
            }
        }
    }

    /// A sound row clicked: play it (or stop it if playing); show its waveform.
    pub(super) fn audition(&mut self, e: &mut Engine, path: PathBuf) {
        if self.files.playing.as_ref() == Some(&path) {
            self.stop_audition(e);
        } else if self.files.wave.as_ref().map(|w| w.path == path).unwrap_or(false) {
            if !self.files.quiet {
                self.play_wave(e, 0.0);
            }
        } else if self.files.decoding.as_ref().map(|d| d.0 == path).unwrap_or(false) {
        } else {
            e.w.preview = None;
            let (tx, rx) = channel();
            let p = path.clone();
            std::thread::spawn(move || {
                let _ = tx.send(analyse(&p));
            });
            self.files.playing = if self.files.quiet { None } else { Some(path.clone()) };
            self.files.decoding = Some((path, rx));
        }
    }

    /// Foreign formats always; Pd's own ones when a rate to convert to is chosen.
    fn can_convert(&self, p: &Path) -> bool {
        sound::is_foreign(p) || self.files.rate().is_some()
    }

    fn convert(&mut self, src: PathBuf) {
        if self.files.jobs.iter().any(|j| j.0 == src) {
            return;
        }
        let rate = self.files.rate();
        let (tx, rx) = channel();
        let s = src.clone();
        std::thread::spawn(move || {
            let _ = tx.send(sound::convert(&s, rate));
        });
        self.files.jobs.push((src, rx));
    }

    /// Open the help patch for class `name` from the Pd installation.
    pub(super) fn open_help(&mut self, e: &mut Engine, name: &str) {
        let local = self.docs[self.cur].path.parent().map(|p| p.to_path_buf());
        match super::help::find(name, local.as_deref()) {
            Some(p) => self.open(e, &p),
            None => self.toasts.push((format!("no help for '{}' (is Pd installed? set RPD_PD_DIR)", name), Instant::now())),
        }
    }

    fn draw_objects(&mut self) {
        let y0 = self.top();
        let ty = |row: i32| y0 + row * ROW + (ROW - LH) / 2;
        let n = self.files.objs.iter().filter(|r| matches!(r, ORow::Class(_))).count();
        self.font.text(&mut self.fb, 8, ty(0), "OBJECTS", SEL, 1);
        let c = format!("{}", n);
        self.font.text(&mut self.fb, SIDE_W - 8 - c.len() as i32 * CW, ty(0), &c, DIM, 1);
        self.font.text(&mut self.fb, 8, ty(1), "click: place   ?: help", DIM, 1);
        self.fb.fill(0, y0 + HEAD - 4, SIDE_W - 1, 1, BAR_LINE);
        let rows = self.rows_shown();
        let mouse_row = if self.in_browser(self.mouse) && self.mouse.1 >= y0 + HEAD { Some(((self.mouse.1 - y0 - HEAD) / ROW) as usize + self.files.oscroll) } else { None };
        for (r, k) in (self.files.oscroll..self.files.objs.len()).take(rows).enumerate() {
            let y = y0 + HEAD + r as i32 * ROW;
            let tyy = y + (ROW - LH) / 2;
            match &self.files.objs[k] {
                ORow::Head(h) => {
                    self.font.text(&mut self.fb, 8, tyy, h, DIM, 1);
                    self.fb.fill(8 + (h.chars().count() as i32 + 1) * CW, y + ROW / 2, SIDE_W - 24 - (h.chars().count() as i32 + 1) * CW, 1, BAR_LINE);
                }
                ORow::Class(name) => {
                    let hot = mouse_row == Some(k);
                    if hot {
                        self.fb.fill(0, y, SIDE_W - 1, ROW, rgb(30, 30, 30));
                    }
                    let room = ((SIDE_W - 30 - HELP_W) / CW) as usize;
                    let t: String = name.chars().take(room).collect();
                    self.font.text(&mut self.fb, 20, tyy, &t, FG, 1);
                    if hot {
                        let bx = SIDE_W - HELP_W - 6;
                        let on = self.mouse.0 >= bx;
                        self.fb.fill(bx, y + 3, HELP_W, ROW - 6, if on { SEL } else { rgb(55, 55, 55) });
                        self.font.text(&mut self.fb, bx + (HELP_W - CW) / 2, tyy, "?", if on { BADGE_TEXT } else { FG }, 1);
                    }
                }
            }
        }
    }

    pub(super) fn draw_browser(&mut self, e: &Engine) {
        let (x0, y0) = (0, self.top());
        let bottom = self.fb.h - self.con_h();
        self.fb.fill(x0, y0, SIDE_W, bottom - y0, rgb(12, 12, 12));
        self.fb.fill(SIDE_W - 1, y0, 1, bottom - y0, BAR_LINE);
        if self.files.tab == Tab::Objects {
            return self.draw_objects();
        }
        let ty = |row: i32| y0 + row * ROW + (ROW - LH) / 2;
        // header: title, rate; folder
        self.font.text(&mut self.fb, 8, ty(0), "FILES", SEL, 1);
        let rate = match self.files.rate() {
            None => "rate: keep".to_string(),
            Some(r) => format!("rate: {}", r),
        };
        let on = !self.files.quiet;
        let hot = self.in_browser(self.mouse) && self.mouse.1 < y0 + ROW && (AUD_X..AUD_X + AUD_W).contains(&self.mouse.0);
        let by = y0 + (ROW - 10) / 2;
        if on {
            self.fb.fill(AUD_X, by, 10, 10, if hot { FG } else { SEL });
        } else {
            self.fb.rect(AUD_X, by, 10, 10, if hot { FG } else { DIM }, 1);
        }
        self.font.text(&mut self.fb, AUD_X + 15, ty(0), "audition", if on || hot { FG } else { DIM }, 1);
        let rx = SIDE_W - 8 - rate.chars().count() as i32 * CW;
        self.font.text(&mut self.fb, rx, ty(0), &rate, if self.files.rate().is_some() { FG } else { DIM }, 1);
        let dir = self.files.dir.display().to_string();
        let cols = ((SIDE_W - 16) / CW) as usize;
        let n = dir.chars().count();
        let shown: String = if n > cols { std::iter::once('…').chain(dir.chars().skip(n - cols + 1)).collect() } else { dir };
        self.font.text(&mut self.fb, 8, ty(1), &shown, DIM, 1);
        self.fb.fill(x0, y0 + HEAD - 4, SIDE_W - 1, 1, BAR_LINE);
        // entries
        let rows = self.rows_shown();
        let mouse_row = if self.in_browser(self.mouse) && self.mouse.1 >= y0 + HEAD { Some(((self.mouse.1 - y0 - HEAD) / ROW) as usize + self.files.scroll) } else { None };
        let progress = e.w.preview.as_ref().map(|p| p.pos / (p.data.len() / p.ch.max(1)).max(1) as f64);
        for (r, k) in (self.files.scroll..self.files.entries.len()).take(rows).enumerate() {
            let en = &self.files.entries[k];
            let y = y0 + HEAD + r as i32 * ROW;
            let tyy = y + (ROW - LH) / 2;
            if mouse_row == Some(k) {
                self.fb.fill(x0, y, SIDE_W - 1, ROW, rgb(30, 30, 30));
                if en.kind == Kind::Sound && self.mouse.0 < SIDE_W - CONV_W - 6 {
                    // a drag from this half makes arrays (left) or an afile~ player (right)
                    let left = self.mouse.0 < SIDE_W / 2;
                    let hx = if left { x0 } else { SIDE_W / 2 };
                    self.fb.fill(hx, y + ROW - 2, SIDE_W / 2 - 1, 2, rgb(80, 80, 80));
                }
            }
            let playing = self.files.playing.as_ref() == Some(&en.path);
            if playing {
                if let Some(f) = progress {
                    self.fb.fill(x0, y, ((SIDE_W - 1) as f64 * f.clamp(0.0, 1.0)) as i32, ROW, rgb(45, 45, 45));
                }
            }
            let (mark, col) = match en.kind {
                Kind::Up => ("^", DIM),
                Kind::Dir => (">", FG),
                Kind::Patch => (" ", SEL),
                Kind::Sound if playing => ("#", ON),
                Kind::Sound => ("~", if sound::is_foreign(&en.path) { DIM } else { FG }),
            };
            self.font.text(&mut self.fb, 6, tyy, mark, col, 1);
            let conv = en.kind == Kind::Sound && sound::is_foreign(&en.path) || (en.kind == Kind::Sound && self.files.rate().is_some());
            let room = ((SIDE_W - 26 - if conv { CONV_W + 8 } else { 0 }) / CW) as usize;
            let mut name = en.name.clone();
            if en.kind == Kind::Dir {
                name.push('/');
            }
            if name.chars().count() > room {
                name = name.chars().take(room.saturating_sub(1)).chain(std::iter::once('…')).collect();
            }
            let ncol = if self.files.made.as_ref() == Some(&en.path) { ON } else { col };
            self.font.text(&mut self.fb, 20, tyy, &name, ncol, 1);
            if conv {
                let bx = SIDE_W - CONV_W - 6;
                let busy = self.files.jobs.iter().any(|j| j.0 == en.path);
                let hot = mouse_row == Some(k) && self.mouse.0 >= bx;
                self.fb.fill(bx, y + 3, CONV_W, ROW - 6, if hot { SEL } else { rgb(55, 55, 55) });
                let label = if busy { "..." } else { "WAV" };
                let lx = bx + (CONV_W - label.len() as i32 * CW) / 2;
                self.font.text(&mut self.fb, lx, tyy, label, if hot { BADGE_TEXT } else { FG }, 1);
            }
        }
        if self.files.entries.is_empty() {
            self.font.text(&mut self.fb, 8, y0 + HEAD + 4, "(no patches or sounds)", DIM, 1);
        }
        self.draw_wave(e);
    }

    fn draw_wave(&mut self, e: &Engine) {
        let (wh, lane) = self.wave_h();
        if wh == 0 {
            return;
        }
        let bottom = self.fb.h - self.con_h();
        let top = bottom - wh;
        self.fb.fill(0, top, SIDE_W - 1, wh, rgb(12, 12, 12));
        self.fb.fill(0, top, SIDE_W - 1, 1, BAR_LINE);
        let cols = ((SIDE_W - 16) / CW) as usize;
        let cut = |s: &str| -> String {
            if s.chars().count() > cols {
                s.chars().take(cols - 1).chain(std::iter::once('…')).collect()
            } else {
                s.to_string()
            }
        };
        if lane == 0 {
            self.font.text(&mut self.fb, 8, top + (wh - LH) / 2, "decoding…", DIM, 1);
            return;
        }
        let Some(w) = self.files.wave.take() else { return };
        // while it plays: the time, top right, the name making room for it
        let now = match (&e.w.preview, self.files.playing.as_ref() == Some(&w.path)) {
            (Some(p), true) => Some((p.pos, clock(p.pos / w.sr.max(1) as f64))),
            _ => None,
        };
        let mut y = top + 6;
        for (k, (t, c)) in w.lines().into_iter().enumerate() {
            let mut t = cut(&t);
            if k == 0 {
                if let Some((_, clk)) = &now {
                    let room = cols.saturating_sub(clk.len() + 2);
                    if t.chars().count() > room {
                        t = t.chars().take(room.saturating_sub(1)).chain(std::iter::once('…')).collect();
                    }
                    self.font.text(&mut self.fb, SIDE_W - 8 - clk.len() as i32 * CW, y, clk, ON, 1);
                }
            }
            self.font.text(&mut self.fb, 8, y, &t, c, 1);
            y += LH;
        }
        y += 4;
        let (x0, ww) = (8, SIDE_W - 17);
        let n = w.peaks.first().map(|p| p.len()).unwrap_or(0);
        for (c, peaks) in w.peaks.iter().enumerate() {
            let ly = y + c as i32 * lane;
            let mid = ly + lane / 2;
            self.fb.fill(x0, ly, ww, lane - 1, rgb(22, 22, 22));
            self.fb.fill(x0, mid, ww, 1, rgb(45, 45, 45));
            let half = (lane - 2) as f32 / 2.0;
            for x in 0..ww {
                let (a, z) = (x as usize * n / ww as usize, ((x + 1) as usize * n / ww as usize).max(x as usize * n / ww as usize + 1).min(n));
                let (mut lo, mut hi) = (0f32, 0f32);
                for &(l, h) in &peaks[a..z] {
                    lo = lo.min(l);
                    hi = hi.max(h);
                }
                let y1 = mid - (hi.clamp(-1.0, 1.0) * half).round() as i32;
                let y2 = mid - (lo.clamp(-1.0, 1.0) * half).round() as i32;
                self.fb.fill(x0 + x, y1, 1, (y2 - y1).max(1), SEL);
            }
            if lane >= LH {
                let label = match (w.ch, c) {
                    (2, 0) => "L".to_string(),
                    (2, _) => "R".to_string(),
                    _ => (c + 1).to_string(),
                };
                self.fb.fill(x0, ly, label.len() as i32 * CW + 4, LH, rgb(22, 22, 22));
                self.font.text(&mut self.fb, x0 + 2, ly, &label, DIM, 1);
            }
        }
        // playhead
        if let Some((pos, _)) = now {
            let f = pos / w.frames.max(1) as f64;
            let px = x0 + (ww as f64 * f.clamp(0.0, 1.0)) as i32;
            self.fb.fill(px, y, 1, lane * w.ch as i32 - 1, FG);
        }
        self.files.wave = Some(w);
    }
}
