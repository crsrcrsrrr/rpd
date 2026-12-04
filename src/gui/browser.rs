//! The file sidebar (FILES / Ctrl+Shift+F): browse folders, open patches, audition sound
//! files and convert them to WAV -- the formats Pd can't read (MP3, FLAC, Ogg, M4A ...),
//! and any sound file to another sample rate.

use super::*;
use crate::sound::{self, Sound};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

pub const SIDE_W: i32 = 250;
const ROW: i32 = LH + 6;
const HEAD: i32 = 2 * ROW + 6;
const CONV_W: i32 = 40;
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

#[derive(Default)]
pub struct Browser {
    pub open: bool,
    dir: PathBuf,
    entries: Vec<Entry>,
    scroll: usize,
    rate: usize,
    /// the file being auditioned (playing or still decoding)
    playing: Option<PathBuf>,
    decoding: Option<(PathBuf, Receiver<Result<Sound, String>>)>,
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

impl Gui {
    pub(super) fn in_browser(&self, m: (i32, i32)) -> bool {
        self.files.open && m.0 < SIDE_W && m.1 >= self.top() && m.1 < self.fb.h - self.con_h()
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
        ((self.fb.h - self.con_h() - self.top() - HEAD) / ROW).max(1) as usize
    }

    pub(super) fn browser_wheel(&mut self, dy: i32) {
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
                    Ok(s) if self.files.playing.as_ref() == Some(&p) => {
                        if !self.io_status.audio {
                            self.toasts.push(("no audio running: nothing to play on".into(), Instant::now()));
                        }
                        let step = s.sr as f64 / e.w.sr;
                        e.w.preview = Some(crate::engine::Preview { data: Arc::new(s.data), ch: s.ch, pos: 0.0, step, gain: 0.7 });
                    }
                    Ok(_) => {}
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

    pub(super) fn browser_click(&mut self, e: &mut Engine, m: (i32, i32)) {
        let y = m.1 - self.top();
        if y < ROW {
            // header: the rate selector cycles
            if m.0 >= SIDE_W / 2 {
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
                } else if self.files.playing.as_ref() == Some(&path) {
                    self.stop_audition(e);
                } else {
                    e.w.preview = None;
                    let (tx, rx) = channel();
                    let p = path.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(sound::load(&p));
                    });
                    self.files.playing = Some(path.clone());
                    self.files.decoding = Some((path, rx));
                }
            }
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

    pub(super) fn draw_browser(&mut self, e: &Engine) {
        let (x0, y0) = (0, self.top());
        let bottom = self.fb.h - self.con_h();
        self.fb.fill(x0, y0, SIDE_W, bottom - y0, rgb(12, 12, 12));
        self.fb.fill(SIDE_W - 1, y0, 1, bottom - y0, BAR_LINE);
        let ty = |row: i32| y0 + row * ROW + (ROW - LH) / 2;
        // header: title, rate; folder
        self.font.text(&mut self.fb, 8, ty(0), "FILES", SEL, 1);
        let rate = match self.files.rate() {
            None => "rate: keep".to_string(),
            Some(r) => format!("rate: {}", r),
        };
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
    }
}
