//! [afile~ <name> <dir>]: a sound-file player box (rpd's own, not in Pd).  Reads any format
//! the editor's browser plays (WAV, AIFF, MP3, FLAC, Ogg ...), one signal outlet per
//! channel of the file, and a control outlet on the right.  The editor draws it as a
//! filled waveform, one lane per channel, with a playhead; dropping a sound from the FILES
//! sidebar makes one, its file's name and folder (relative to the patch when inside it)
//! kept as the arguments so the patch saves them.
//!
//! Arguments after the file and folder: `-loop` (loop on) and `-range <start ms> <end ms>`
//! (play between those points; end 0 = the file's end).  The editor writes them when you
//! set the loop button or drag a range on the waveform, so the patch keeps them.
//!
//! Messages: bang / play [ms] (from the range start, or ms in), stop, pause (stop, keep the
//! place), resume, seek <ms>, loop <0|1>, range <start ms> <end ms> (none: the whole
//! file), info.  Right outlet: bang at the end; `info` sends channels, rate, frames, length
//! (ms), range, format, codec, bits and each tag (`title ...`, `artist ...`) as messages
//! for [route].

use super::sig::slm;
use super::*;
use crate::sound;
use std::path::{Path, PathBuf};

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("afile~", |a, cx| ok(AFile::new(a, cx)));
}

/// peak buckets kept per channel for drawing
const BUCKETS: usize = 2048;

pub struct AFile {
    pub path: PathBuf,
    pub data: Vec<f32>,
    /// the file's channels (and the box's signal outlets; 1 when nothing loaded)
    pub ch: usize,
    pub sr: u32,
    pub frames: usize,
    pub peaks: Vec<Vec<(f32, f32)>>,
    pub info: sound::Info,
    pub err: Option<String>,
    /// play position in frames
    pub pos: f64,
    pub on: bool,
    pub looping: bool,
    /// the play range in ms (end 0: the file's end)
    pub start_ms: f64,
    pub end_ms: f64,
    step: f64,
    /// playing from a point past the range end (on to the file's end)
    past: bool,
    /// decoding on its own thread (live runs)
    pub loading: Option<std::sync::mpsc::Receiver<Result<Loaded, String>>>,
}

/// samples, channels, rate, peaks
pub type Loaded = (Vec<f32>, usize, u32, Vec<Vec<(f32, f32)>>);

fn decode(p: &Path) -> Result<Loaded, String> {
    let s = sound::load(p)?;
    let peaks = sound::peaks(&s, BUCKETS);
    Ok((s.data, s.ch.max(1), s.sr, peaks))
}

impl AFile {
    fn new(a: &[Atom], cx: &mut NewCx) -> AFile {
        let name = a.first().map(|x| x.to_string()).unwrap_or_default();
        let dir = a.get(1).map(|x| x.to_string()).unwrap_or_else(|| ".".into());
        let mut o = AFile { path: PathBuf::new(), data: vec![], ch: 1, sr: 0, frames: 0, peaks: vec![], info: Default::default(), err: None, pos: 0.0, on: false, looping: false, start_ms: 0.0, end_ms: 0.0, step: 1.0, past: false, loading: None };
        // -loop, -range a b
        let mut k = 2;
        while k < a.len() {
            match a[k].to_string().as_str() {
                "-loop" => o.looping = true,
                "-range" => {
                    o.start_ms = a.get(k + 1).map(|x| x.getf() as f64).unwrap_or(0.0).max(0.0);
                    o.end_ms = a.get(k + 2).map(|x| x.getf() as f64).unwrap_or(0.0).max(0.0);
                    k += 2;
                }
                x => cx.w.error(&format!("afile~: unknown flag {}", x)),
            }
            k += 1;
        }
        if name.is_empty() {
            o.err = Some("no file: drop one from the FILES sidebar".into());
            return o;
        }
        let d = Path::new(&dir);
        o.path = if d.is_absolute() { d.join(&name) } else { cx.dir.join(d).join(&name) };
        if !o.path.is_file() {
            cx.w.error(&format!("afile~: {}: no such file", o.path.display()));
            o.err = Some(format!("can't find {}", o.path.display()));
            return o;
        }
        // the header gives the channels (the outlets); the samples may come later
        o.info = sound::info(&o.path);
        o.sr = o.info.sr;
        if o.info.ch > 0 && crate::engine::bg_load() {
            o.ch = o.info.ch;
            let (tx, rx) = std::sync::mpsc::channel();
            let p = o.path.clone();
            std::thread::spawn(move || {
                let _ = tx.send(decode(&p));
            });
            o.loading = Some(rx);
        } else {
            let r = decode(&o.path);
            if let Ok(l) = &r {
                o.ch = l.1;
            }
            o.loaded(r, &mut |e| cx.w.error(e));
        }
        o
    }

    fn loaded(&mut self, r: Result<Loaded, String>, err: &mut dyn FnMut(&str)) {
        match r {
            Ok((data, ch, sr, peaks)) => {
                // the outlets were made for the header's channel count: keep to it
                let keep = self.ch;
                let frames = data.len() / ch.max(1);
                self.data = if ch == keep { data } else { (0..frames * keep).map(|k| { let (f, c) = (k / keep, k % keep); if c < ch { data[f * ch + c] } else { 0.0 } }).collect() };
                self.peaks = (0..keep).map(|c| peaks.get(c).cloned().unwrap_or_else(|| vec![(0.0, 0.0); BUCKETS])).collect();
                self.sr = sr;
                self.frames = frames;
                self.err = None;
            }
            Err(e) => {
                err(&format!("afile~: {}", e));
                self.err = Some(format!("can't read {}", self.path.display()));
            }
        }
    }

    fn ms_to_frames(&self, ms: f32) -> f64 {
        (ms.max(0.0) as f64 * self.sr as f64 / 1000.0).min(self.frames as f64)
    }

    /// The range in frames: start, end (end > start; the whole file when unset).
    pub fn range_frames(&self) -> (f64, f64) {
        let lo = self.ms_to_frames(self.start_ms as f32);
        let hi = if self.end_ms > 0.0 { self.ms_to_frames(self.end_ms as f32) } else { self.frames as f64 };
        if hi > lo + 1.0 {
            (lo, hi)
        } else {
            (0.0, self.frames as f64)
        }
    }

    /// Is a range set (narrower than the whole file)?
    pub fn has_range(&self) -> bool {
        let (lo, hi) = self.range_frames();
        lo > 0.0 || hi < self.frames as f64
    }
}

impl Obj for AFile {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        self.ch + 1
    }
    fn sig_outlets(&self) -> usize {
        self.ch
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "bang" | "play" => {
                self.pos = if m.args.is_empty() { self.range_frames().0 } else { self.ms_to_frames(m.arg_f(0)) };
                self.past = self.pos >= self.range_frames().1;
                self.on = self.frames > 0;
            }
            "stop" => {
                self.on = false;
                self.pos = 0.0;
            }
            "range" => {
                self.start_ms = if m.args.is_empty() { 0.0 } else { (m.arg_f(0) as f64).max(0.0) };
                self.end_ms = if m.args.len() < 2 { 0.0 } else { (m.arg_f(1) as f64).max(0.0) };
                if self.end_ms > 0.0 && self.end_ms < self.start_ms {
                    std::mem::swap(&mut self.start_ms, &mut self.end_ms);
                }
                self.past = self.on && self.pos >= self.range_frames().1;
            }
            "pause" => self.on = false,
            "resume" => self.on = self.frames > 0,
            "seek" => {
                self.pos = self.ms_to_frames(m.arg_f(0));
                self.past = self.pos >= self.range_frames().1;
            }
            "loop" => self.looping = m.arg_f(0) != 0.0,
            "float" => self.on = m.arg_f(0) != 0.0 && self.frames > 0,
            "info" => {
                let o = self.ch;
                let f = |cx: &mut Cx, k: &str, v: f32| cx.out(o, Msg::new(sym(k), vec![Atom::F(v)]));
                let s = |cx: &mut Cx, k: &str, v: &str| cx.out(o, Msg::new(sym(k), vec![Atom::S(sym(v))]));
                f(cx, "channels", self.ch as f32);
                f(cx, "rate", self.sr as f32);
                f(cx, "frames", self.frames as f32);
                f(cx, "length", (self.frames as f64 * 1000.0 / self.sr.max(1) as f64) as f32);
                let (lo, hi) = self.range_frames();
                let ms = |x: f64| Atom::F((x * 1000.0 / self.sr.max(1) as f64) as f32);
                cx.out(o, Msg::new(sym("range"), vec![ms(lo), ms(hi)]));
                s(cx, "format", &self.info.format);
                s(cx, "codec", &self.info.codec);
                if let Some(b) = self.info.bits {
                    f(cx, "bits", b as f32);
                }
                for (k, v) in &self.info.tags {
                    s(cx, k, v);
                }
            }
            _ => cx.error(&format!("afile~: no method for '{}'", m.sel)),
        }
    }
    fn wants_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, cx: &mut Cx) {
        let Some(rx) = &self.loading else { return };
        match rx.try_recv() {
            Ok(r) => {
                self.loading = None;
                self.loaded(r, &mut |e| cx.error(e));
                self.step = if self.sr > 0 { self.sr as f64 / cx.w.sr } else { 1.0 };
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.loading = None,
            Err(_) => {}
        }
    }
    fn dsp_start(&mut self, w: &mut World) {
        self.step = if self.sr > 0 { self.sr as f64 / w.sr } else { 1.0 };
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        outs.fill(0.0);
        if !self.on || self.frames == 0 {
            return;
        }
        let ch = self.ch;
        let (lo, hi) = self.range_frames();
        // started past the range end (a click there): play on to the file's end
        let end = if self.past { self.frames as f64 } else { hi };
        for i in 0..n {
            if self.pos >= end {
                if self.looping {
                    self.pos = lo + (self.pos - end).min(hi - lo - 1.0).max(0.0);
                    self.past = false;
                } else {
                    self.on = false;
                    self.pos = 0.0;
                    cx.out(ch, Msg::bang());
                    break;
                }
            }
            let k = self.pos as usize;
            let t = (self.pos - k as f64) as f32;
            let k1 = if k + 1 < (end as usize).min(self.frames) { k + 1 } else if self.looping { lo as usize } else { k };
            for c in 0..ch {
                let a = self.data[k * ch + c];
                let b = self.data[k1 * ch + c];
                slm(outs, c, n)[i] = a + (b - a) * t;
            }
            self.pos += self.step;
        }
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}
