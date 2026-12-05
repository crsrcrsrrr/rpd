//! The sidebar, two tabs:
//! - FILES (Ctrl+Shift+F): browse folders, open patches, audition sound files and convert
//!   them to WAV -- the formats Pd can't read (MP3, FLAC, Ogg, M4A ...), and any sound
//!   file to another sample rate.  The last sound clicked shows at the foot: a waveform
//!   lane per channel (click to play from there) and its format, length and tags.  The
//!   header's audition toggle turns play-on-click off, to just look at files.
//! - OBJ (Ctrl+Shift+O): every object class rpd has; click to place one, ? for its help.
//!
//! Both tabs have a search field under the header (click it, then type): FILES searches
//! the folder shown and its subfolders for patches, sounds and folders whose path holds
//! every word typed; OBJ filters the classes.  Enter takes the first match, Escape clears.

use super::*;
use crate::sound;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

pub const SIDE_W: i32 = 250;
const ROW: i32 = LH + 6;
const HEAD: i32 = 3 * ROW + 6;
/// the search field: its row in the header
const SEARCH_ROW: i32 = 2;
/// a search looks at no more than this many folder entries, and lists this many matches
const SEARCH_VISIT: usize = 50_000;
const SEARCH_MAX: usize = 500;
/// and goes no deeper than this below the folder shown
const SEARCH_DEPTH: usize = 12;
const CONV_W: i32 = 40;
const HELP_W: i32 = 22;
/// the audition toggle in the FILES header: x range
const AUD_X: i32 = 56;
const AUD_W: i32 = 10 + 5 + 8 * CW;
/// peak buckets kept per channel for the waveform
const BUCKETS: usize = 1024;
/// sample rates the converter offers; None = keep the file's
const RATES: &[Option<u32>] = &[None, Some(44100), Some(48000), Some(88200), Some(96000), Some(22050)];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Up,
    Dir,
    Patch,
    Sound,
}

struct Entry {
    /// the file name; a search result's path below the folder shown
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
    Examples,
}

/// A row of the examples list: a group heading, or a patch (path, label).
#[derive(Clone)]
enum XRow {
    Head(String),
    Patch(PathBuf, String),
}

/// The .pd files in `dir` and its subfolders (labels relative to `dir`), sorted.
fn patches_in(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = vec![];
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for en in rd.flatten() {
            let p = en.path();
            let hidden = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'));
            if hidden {
                continue;
            }
            if p.is_dir() {
                if out.len() < 2000 {
                    todo.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "pd") {
                let rel = p.strip_prefix(dir).unwrap_or(&p).with_extension("");
                out.push((p.clone(), rel.to_string_lossy().replace('\\', "/")));
            }
        }
    }
    out.sort_by_key(|(_, l)| l.to_lowercase());
    out
}

/// rpd's own examples folder: next to the program (Windows zip, Linux tarball), in the
/// app's Resources (macOS), share/rpd/examples (installed), or the source tree it was
/// built from.
fn rpd_examples() -> Option<PathBuf> {
    let mut v = vec![];
    if let Some(d) = crate::paths::exe_dir() {
        v.push(d.join("examples"));
        v.push(d.join("..").join("Resources").join("examples"));
        v.push(d.join("..").join("share").join("rpd").join("examples"));
    }
    v.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples"));
    // the first that holds patches (cargo leaves an empty target/<profile>/examples)
    v.into_iter().find(|d| std::fs::read_dir(d).is_ok_and(|rd| rd.flatten().any(|e| e.path().extension().is_some_and(|x| x == "pd"))))
}

/// Every example: rpd's, then the example folders of an installed Pd.
fn example_rows() -> Vec<XRow> {
    let mut rows = vec![];
    if let Some(d) = rpd_examples() {
        let ps = patches_in(&d);
        if !ps.is_empty() {
            rows.push(XRow::Head("rpd".into()));
            rows.extend(ps.into_iter().map(|(p, l)| XRow::Patch(p, l)));
        }
    }
    if let Some(pd) = super::help::pd_dirs().into_iter().find(|d| d.join("doc").is_dir()) {
        for (folder, head) in [("2.control.examples", "Pd: control"), ("3.audio.examples", "Pd: audio"), ("4.data.structures", "Pd: data structures"), ("7.stuff", "Pd: stuff")] {
            let ps = patches_in(&pd.join("doc").join(folder));
            if !ps.is_empty() {
                rows.push(XRow::Head(head.into()));
                rows.extend(ps.into_iter().map(|(p, l)| XRow::Patch(p, l)));
            }
        }
    }
    rows
}

/// A row of the object list: a group heading, or a class.
#[derive(Clone)]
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
    /// the search field's text: FILES, OBJ
    query: String,
    oquery: String,
    /// keys go to the search field
    pub typing: bool,
    /// FILES search results (shown instead of the folder while there is a query), and
    /// whether the search stopped at SEARCH_VISIT / SEARCH_MAX
    found: Vec<Entry>,
    cut: bool,
    /// the search running: its query, and the results to come
    searching: Option<(String, Receiver<(Vec<Entry>, bool)>)>,
    /// tells a superseded search thread to stop
    search_gen: Arc<std::sync::atomic::AtomicU64>,
    /// OBJ rows matching `oquery`
    ofound: Vec<ORow>,
    /// EXAMPLES: every example, the matches of `xquery`, the scroll
    xrows: Vec<XRow>,
    xfound: Vec<XRow>,
    xquery: String,
    xscroll: usize,
}

/// Every word of `q` (case ignored) appears in `text`.
fn matches_words(text: &str, q: &str) -> bool {
    let t = text.to_lowercase();
    q.to_lowercase().split_whitespace().all(|w| t.contains(w))
}

/// What a file is to the browser, or None for files it doesn't list.
fn kind_of(path: &Path) -> Option<Kind> {
    if path.is_dir() {
        Some(Kind::Dir)
    } else if path.extension().map(|x| x == "pd").unwrap_or(false) {
        Some(Kind::Patch)
    } else if sound::is_sound(path) {
        Some(Kind::Sound)
    } else {
        None
    }
}

/// Search `root` and its subfolders (hidden ones skipped) for entries whose path below
/// `root` holds every word of `q`; breadth first, so nearer matches come first.  Stops
/// early when `gen` moves on from `mine` (a newer search started).
fn search(root: &Path, q: &str, gen: &std::sync::atomic::AtomicU64, mine: u64) -> (Vec<Entry>, bool) {
    use std::sync::atomic::Ordering;
    let mut out = vec![];
    let mut visited = 0;
    let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0usize)]);
    while let Some((dir, depth)) = queue.pop_front() {
        if gen.load(Ordering::Relaxed) != mine {
            return (vec![], false);
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut items: Vec<_> = rd.flatten().collect();
        items.sort_by_key(|d| d.file_name().to_string_lossy().to_lowercase());
        for d in items {
            visited += 1;
            if visited > SEARCH_VISIT || out.len() >= SEARCH_MAX {
                return (out, true);
            }
            let name = d.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = d.path();
            let is_dir = d.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let Some(kind) = (if is_dir { Some(Kind::Dir) } else { kind_of(&path) }) else { continue };
            let rel = path.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or(name);
            if matches_words(&rel, q) {
                out.push(Entry { name: rel, path: path.clone(), kind });
            }
            if is_dir && depth + 1 < SEARCH_DEPTH {
                queue.push_back((path, depth + 1));
            }
        }
    }
    (out, false)
}

impl Browser {
    pub fn busy(&self) -> bool {
        self.decoding.is_some() || !self.jobs.is_empty() || self.searching.is_some()
    }

    /// What the search shows, for the editor's redraw check.
    pub fn search_state(&self) -> (bool, String, String, usize, bool) {
        (self.typing, self.query.clone(), self.oquery.clone() + "\n" + &self.xquery, self.found.len(), self.searching.is_some())
    }

    /// The FILES rows shown: the folder, or the search results while there is a query.
    fn rows(&self) -> &[Entry] {
        if self.query.trim().is_empty() {
            &self.entries
        } else {
            &self.found
        }
    }

    /// The OBJ rows shown: all classes by group, or the matches.
    fn orows(&self) -> &[ORow] {
        if self.oquery.trim().is_empty() {
            &self.objs
        } else {
            &self.ofound
        }
    }

    /// The EXAMPLES rows shown: all, or the matches (with their group headings).
    fn xrows(&self) -> &[XRow] {
        if self.xquery.trim().is_empty() {
            &self.xrows
        } else {
            &self.xfound
        }
    }

    /// The search field's text for the tab shown.
    fn query_mut(&mut self) -> &mut String {
        match self.tab {
            Tab::Objects => &mut self.oquery,
            Tab::Examples => &mut self.xquery,
            Tab::Files => &mut self.query,
        }
    }

    fn query(&self) -> &str {
        match self.tab {
            Tab::Objects => &self.oquery,
            Tab::Examples => &self.xquery,
            Tab::Files => &self.query,
        }
    }

    /// The query changed: start the FILES search (in the background) or filter OBJ.
    fn search_changed(&mut self) {
        if self.tab == Tab::Examples {
            self.xscroll = 0;
            let q = self.xquery.clone();
            let mut out = vec![];
            let mut head: Option<&XRow> = None;
            for r in &self.xrows {
                match r {
                    XRow::Head(_) => head = Some(r),
                    XRow::Patch(_, l) => {
                        let group = match head {
                            Some(XRow::Head(h)) => h.as_str(),
                            _ => "",
                        };
                        if matches_words(&format!("{} {}", group, l), &q) {
                            if let Some(h) = head.take() {
                                out.push(h.clone());
                            }
                            out.push(r.clone());
                        }
                    }
                }
            }
            self.xfound = out;
            return;
        }
        if self.tab == Tab::Objects {
            self.oscroll = 0;
            let q = self.oquery.clone();
            self.ofound = self.objs.iter().filter(|r| matches!(r, ORow::Class(n) if matches_words(n, &q))).cloned().collect();
            // the name itself (or its ~ form) first, then names starting with the query,
            // shorter ones first
            let ql = q.trim().to_lowercase();
            let tl = format!("{}~", ql);
            self.ofound.sort_by_key(|r| match r {
                ORow::Class(n) => {
                    let n = n.to_lowercase();
                    (n != ql && n != tl, !n.starts_with(&ql), n.len(), n)
                }
                ORow::Head(_) => (true, true, 0, String::new()),
            });
            return;
        }
        use std::sync::atomic::Ordering;
        self.scroll = 0;
        let mine = self.search_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let q = self.query.trim().to_string();
        if q.is_empty() {
            self.searching = None;
            self.found.clear();
            self.cut = false;
            return;
        }
        let (tx, rx) = channel();
        let (root, gen, q2) = (self.dir.clone(), self.search_gen.clone(), q.clone());
        std::thread::spawn(move || {
            let r = search(&root, &q2, &gen, mine);
            if gen.load(Ordering::Relaxed) == mine {
                let _ = tx.send(r);
            }
        });
        self.searching = Some((q, rx));
    }

    /// Clear the search field of the tab shown.
    fn clear_search(&mut self) {
        self.query_mut().clear();
        self.search_changed();
    }

    fn rate(&self) -> Option<u32> {
        RATES[self.rate % RATES.len()]
    }

    fn list(&mut self, dir: &Path) {
        self.dir = dir.to_path_buf();
        self.scroll = 0;
        if !self.query.is_empty() {
            self.query.clear();
            let tab = std::mem::replace(&mut self.tab, Tab::Files);
            self.search_changed();
            self.tab = tab;
        }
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
                let Some(kind) = kind_of(&path) else { continue };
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
        // relisted each time: pieces may have been installed meanwhile
        if tab == Tab::Objects {
            self.list_objects(e);
        }
        if tab == Tab::Examples && self.files.xrows.is_empty() {
            self.files.xrows = example_rows();
        }
    }

    fn list_objects(&mut self, e: &Engine) {
        const GUIS: &[&str] = &["bng", "tgl", "nbx", "hsl", "vsl", "hradio", "vradio", "hdl", "vdl", "vu", "cnv", "knob", "floatatom", "symbolatom", "listbox", "hslider", "vslider", "toggle", "bang", "my_numbox", "my_canvas"];
        let mut names: Vec<String> = e.registry.keys().map(|k| k.to_string()).collect();
        names.sort_by_key(|n| n.to_lowercase());
        let mut rows = vec![];
        for (head, pick) in [("GUI", 0), ("control", 1), ("signal ~", 2), ("rpd native", 3)] {
            rows.push(ORow::Head(head));
            for n in &names {
                let g = if crate::objects::RPD_NATIVE.contains(&n.as_str()) {
                    3
                } else if GUIS.contains(&n.as_str()) {
                    0
                } else if n.ends_with('~') {
                    2
                } else {
                    1
                };
                if g == pick {
                    rows.push(ORow::Class(n.clone()));
                }
            }
        }
        // pieces (rpd's externals) installed or beside the patch
        let mut pieces = crate::piece::available(&e.w, self.docs.get(self.cur).and_then(|d| d.path.parent()));
        pieces.retain(|n| !e.registry.contains_key(n.as_str()));
        if !pieces.is_empty() {
            rows.push(ORow::Head("pieces"));
            rows.extend(pieces.into_iter().map(ORow::Class));
        }
        self.files.objs = rows;
        if !self.files.oquery.is_empty() {
            let tab = std::mem::replace(&mut self.files.tab, Tab::Objects);
            self.files.search_changed();
            self.files.tab = tab;
        }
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
        if self.files.tab == Tab::Examples {
            let max = self.files.xrows().len().saturating_sub(self.rows_shown());
            self.files.xscroll = (self.files.xscroll as i64 + dy as i64 * 3).clamp(0, max as i64) as usize;
            return;
        }
        if self.files.tab == Tab::Objects {
            let max = self.files.orows().len().saturating_sub(self.rows_shown());
            self.files.oscroll = (self.files.oscroll as i64 + dy as i64 * 3).clamp(0, max as i64) as usize;
            return;
        }
        let max = self.files.rows().len().saturating_sub(self.rows_shown());
        self.files.scroll = (self.files.scroll as i64 + dy as i64 * 3).clamp(0, max as i64) as usize;
    }

    /// Each frame: pick up decoded sounds and finished conversions; notice playback end.
    pub(super) fn browser_poll(&mut self, e: &mut Engine) {
        if let Some((q, rx)) = &self.files.searching {
            match rx.try_recv() {
                Ok((found, cut)) => {
                    if *q == self.files.query.trim() {
                        self.files.found = found;
                        self.files.cut = cut;
                    }
                    self.files.searching = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.files.searching = None,
                Err(_) => {}
            }
        }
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
                        self.toasts.push((x, Instant::now(), None));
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
                    self.toasts.push((format!("converted: {}", p.display()), Instant::now(), None));
                    self.files.made = Some(p);
                    self.files.refresh();
                }
                Err(x) => self.toasts.push((x, Instant::now(), None)),
            }
        }
    }

    /// Audition the shown waveform's file from `frac` of the way in.
    fn play_wave(&mut self, e: &mut Engine, frac: f64) {
        let Some(w) = &self.files.wave else { return };
        if !self.io_status.audio {
            self.toasts.push(("no audio running: nothing to play on".into(), Instant::now(), None));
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
        // the search field: focus it; its x clears it
        if (SEARCH_ROW * ROW..(SEARCH_ROW + 1) * ROW).contains(&y) {
            if !self.files.query_mut().is_empty() && m.0 >= SIDE_W - 8 - 2 * CW {
                self.files.clear_search();
            }
            self.files.typing = true;
            return;
        }
        self.files.typing = false;
        if self.files.tab == Tab::Examples {
            if y < HEAD {
                return;
            }
            let k = ((y - HEAD) / ROW) as usize + self.files.xscroll;
            let Some(XRow::Patch(p, _)) = self.files.xrows().get(k) else { return };
            let p = p.clone();
            self.open(e, &p);
            return;
        }
        if self.files.tab == Tab::Objects {
            if y < HEAD {
                return;
            }
            let k = ((y - HEAD) / ROW) as usize + self.files.oscroll;
            let Some(ORow::Class(n)) = self.files.orows().get(k) else { return };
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
        let Some(en) = self.files.rows().get(k) else { return };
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
            None if crate::piece::known(name) => self.toasts.push((format!("'{}' has no help patch", name), Instant::now(), None)),
            None => self.toasts.push((format!("no help for '{}' (is Pd installed? set RPD_PD_DIR)", name), Instant::now(), None)),
        }
    }

    fn draw_objects(&mut self) {
        let y0 = self.top();
        let ty = |row: i32| y0 + row * ROW + (ROW - LH) / 2;
        let n = self.files.orows().iter().filter(|r| matches!(r, ORow::Class(_))).count();
        self.font.text(&mut self.fb, 8, ty(0), "OBJECTS", SEL, 1);
        let c = format!("{}", n);
        self.font.text(&mut self.fb, SIDE_W - 8 - c.len() as i32 * CW, ty(0), &c, DIM, 1);
        self.font.text(&mut self.fb, 8, ty(1), "click: place   ?: help", DIM, 1);
        self.draw_search(if self.files.orows().is_empty() { "no match" } else { "" });
        self.fb.fill(0, y0 + HEAD - 4, SIDE_W - 1, 1, BAR_LINE);
        let rows = self.rows_shown();
        let mouse_row = if self.in_browser(self.mouse) && self.mouse.1 >= y0 + HEAD { Some(((self.mouse.1 - y0 - HEAD) / ROW) as usize + self.files.oscroll) } else { None };
        let orows = self.files.orows().to_vec();
        for (r, k) in (self.files.oscroll..orows.len()).take(rows).enumerate() {
            let y = y0 + HEAD + r as i32 * ROW;
            let tyy = y + (ROW - LH) / 2;
            match &orows[k] {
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

    fn draw_examples(&mut self) {
        let y0 = self.top();
        let ty = |row: i32| y0 + row * ROW + (ROW - LH) / 2;
        let n = self.files.xrows().iter().filter(|r| matches!(r, XRow::Patch(..))).count();
        self.font.text(&mut self.fb, 8, ty(0), "EXAMPLES", SEL, 1);
        let c = format!("{}", n);
        self.font.text(&mut self.fb, SIDE_W - 8 - c.len() as i32 * CW, ty(0), &c, DIM, 1);
        self.font.text(&mut self.fb, 8, ty(1), "click: open the patch", DIM, 1);
        let status = if self.files.xrows.is_empty() {
            "none found"
        } else if self.files.xrows().is_empty() {
            "no match"
        } else {
            ""
        };
        self.draw_search(status);
        self.fb.fill(0, y0 + HEAD - 4, SIDE_W - 1, 1, BAR_LINE);
        let rows = self.rows_shown();
        let mouse_row = if self.in_browser(self.mouse) && self.mouse.1 >= y0 + HEAD { Some(((self.mouse.1 - y0 - HEAD) / ROW) as usize + self.files.xscroll) } else { None };
        let xrows = self.files.xrows().to_vec();
        for (r, k) in (self.files.xscroll..xrows.len()).take(rows).enumerate() {
            let y = y0 + HEAD + r as i32 * ROW;
            let tyy = y + (ROW - LH) / 2;
            match &xrows[k] {
                XRow::Head(h) => {
                    let w = h.chars().count() as i32;
                    self.font.text(&mut self.fb, 8, tyy, h, DIM, 1);
                    self.fb.fill(8 + (w + 1) * CW, y + ROW / 2, (SIDE_W - 24 - (w + 1) * CW).max(0), 1, BAR_LINE);
                }
                XRow::Patch(_, label) => {
                    if mouse_row == Some(k) {
                        self.fb.fill(0, y, SIDE_W - 1, ROW, rgb(30, 30, 30));
                    }
                    let room = ((SIDE_W - 28) / CW) as usize;
                    let len = label.chars().count();
                    let t: String = if len > room { label.chars().take(room.saturating_sub(1)).chain(std::iter::once('…')).collect() } else { label.clone() };
                    self.font.text(&mut self.fb, 20, tyy, &t, FG, 1);
                }
            }
        }
        if self.files.xrows.is_empty() {
            self.font.text(&mut self.fb, 8, y0 + HEAD + 4, "(no rpd examples, no Pd found)", DIM, 1);
        }
    }

    /// The search field (header row SEARCH_ROW), with `status` (match count) at its right.
    fn draw_search(&mut self, status: &str) {
        let y = self.top() + SEARCH_ROW * ROW;
        let (bx, bw, bh) = (6, SIDE_W - 13, ROW - 4);
        let typing = self.files.typing;
        let hot = self.in_browser(self.mouse) && (y..y + ROW).contains(&self.mouse.1);
        self.fb.fill(bx, y + 2, bw, bh, rgb(22, 22, 22));
        self.fb.rect(bx, y + 2, bw, bh, if typing { SEL } else if hot { FG } else { rgb(60, 60, 60) }, 1);
        let ty = y + (ROW - LH) / 2;
        let q = self.files.query().to_string();
        let clear = !q.is_empty();
        let right = if clear { 2 * CW + 4 } else { 0 } + if status.is_empty() { 0 } else { (status.chars().count() as i32 + 1) * CW };
        let room = ((bw - 12 - right) / CW).max(1) as usize;
        if q.is_empty() && !typing {
            let hint = match self.files.tab {
                Tab::Objects => "search objects",
                Tab::Examples => "search examples",
                Tab::Files => "search files",
            };
            self.font.text(&mut self.fb, bx + 6, ty, hint, DIM, 1);
        } else {
            let n = q.chars().count();
            let shown: String = if n + 1 > room { q.chars().skip(n + 1 - room).collect() } else { q.clone() };
            self.font.text(&mut self.fb, bx + 6, ty, &shown, FG, 1);
            if typing {
                let cx = bx + 6 + shown.chars().count() as i32 * CW;
                self.fb.fill(cx, y + 5, 2, ROW - 10, SEL);
            }
        }
        let mut rx = bx + bw - 4;
        if clear {
            rx -= 2 * CW;
            self.font.text(&mut self.fb, rx + CW / 2, ty, "x", if hot && self.mouse.0 >= rx { FG } else { DIM }, 1);
            rx -= 4;
        }
        if !status.is_empty() {
            rx -= status.chars().count() as i32 * CW;
            self.font.text(&mut self.fb, rx, ty, status, DIM, 1);
        }
    }

    /// Typed text while the search field has the keys.
    pub(super) fn search_text(&mut self, s: &str) -> bool {
        if !(self.files.open && self.files.typing) {
            return false;
        }
        self.files.query_mut().push_str(s);
        self.files.search_changed();
        true
    }

    /// A key while the search field has the keys: Enter takes the first match, Escape
    /// clears (or, empty, leaves the field), Backspace deletes.  Other keys without Ctrl
    /// are swallowed so they don't edit the patch.
    pub(super) fn search_key(&mut self, e: &mut Engine, k: Keycode, ctrl: bool) -> bool {
        if !(self.files.open && self.files.typing) || ctrl {
            return false;
        }
        match k {
            Keycode::Escape => {
                if self.files.query_mut().is_empty() {
                    self.files.typing = false;
                } else {
                    self.files.clear_search();
                }
            }
            Keycode::Backspace => {
                self.files.query_mut().pop();
                self.files.search_changed();
            }
            Keycode::Return | Keycode::KpEnter => {
                if self.files.tab == Tab::Examples {
                    let first = self.files.xrows().iter().find_map(|r| match r {
                        XRow::Patch(p, _) => Some(p.clone()),
                        _ => None,
                    });
                    if let Some(p) = first {
                        self.files.typing = false;
                        self.open(e, &p);
                    }
                } else if self.files.tab == Tab::Objects {
                    let first = self.files.orows().iter().find_map(|r| match r {
                        ORow::Class(n) => Some(n.clone()),
                        _ => None,
                    });
                    if let Some(n) = first {
                        self.files.typing = false;
                        self.place_obj(e, &n);
                    }
                } else if let Some(en) = self.files.rows().first() {
                    let (path, kind) = (en.path.clone(), en.kind);
                    match kind {
                        Kind::Up | Kind::Dir => self.files.list(&path),
                        Kind::Patch => {
                            self.files.typing = false;
                            self.open(e, &path);
                        }
                        Kind::Sound => self.audition(e, path),
                    }
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn draw_browser(&mut self, e: &Engine) {
        let (x0, y0) = (0, self.top());
        let bottom = self.fb.h - self.con_h();
        self.fb.fill(x0, y0, SIDE_W, bottom - y0, rgb(12, 12, 12));
        self.fb.fill(SIDE_W - 1, y0, 1, bottom - y0, BAR_LINE);
        if self.files.tab == Tab::Objects {
            return self.draw_objects();
        }
        if self.files.tab == Tab::Examples {
            return self.draw_examples();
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
        let status = if self.files.query.trim().is_empty() {
            String::new()
        } else if self.files.searching.is_some() {
            "...".to_string()
        } else if self.files.cut {
            format!("{}+", self.files.found.len())
        } else {
            format!("{}", self.files.found.len())
        };
        self.draw_search(&status);
        self.fb.fill(x0, y0 + HEAD - 4, SIDE_W - 1, 1, BAR_LINE);
        // entries
        let rows = self.rows_shown();
        let mouse_row = if self.in_browser(self.mouse) && self.mouse.1 >= y0 + HEAD { Some(((self.mouse.1 - y0 - HEAD) / ROW) as usize + self.files.scroll) } else { None };
        let progress = e.w.preview.as_ref().map(|p| p.pos / (p.data.len() / p.ch.max(1)).max(1) as f64);
        let searching = !self.files.query.trim().is_empty();
        let n_rows = self.files.rows().len();
        for (r, k) in (self.files.scroll..n_rows).take(rows).enumerate() {
            let en = &self.files.rows()[k];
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
            let len = name.chars().count();
            if len > room {
                name = if searching {
                    // a result's path: keep its end, the file name
                    std::iter::once('…').chain(name.chars().skip(len + 1 - room)).collect()
                } else {
                    name.chars().take(room.saturating_sub(1)).chain(std::iter::once('…')).collect()
                };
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
        if searching {
            if n_rows == 0 && self.files.searching.is_none() {
                self.font.text(&mut self.fb, 8, y0 + HEAD + 4, "(nothing found here or below)", DIM, 1);
            }
        } else if self.files.entries.is_empty() {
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
