//! Sound files (WAV): [soundfiler], [readsf~], [writesf~].

use super::sig::slm;
use super::*;
use std::path::{Path, PathBuf};

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("soundfiler", |_, cx| ok(Soundfiler { dir: cx.dir.to_path_buf(), jobs: vec![] }));
    r.insert("writesf~", |a, cx| ok(WriteSf { nch: argf(a, 0, 1.0).max(1.0) as usize, dir: cx.dir.to_path_buf(), w: None, spec: None, on: false }));
    r.insert("readsf~", |a, cx| ok(ReadSf { nch: argf(a, 0, 1.0).max(1.0) as usize, dir: cx.dir.to_path_buf(), data: vec![], fch: 1, pos: 0, on: false }));
}

fn resolve(dir: &Path, f: &str) -> PathBuf {
    let p = PathBuf::from(f);
    if p.is_absolute() {
        p
    } else {
        dir.join(p)
    }
}

/// Read a WAV file into interleaved f32 samples.
pub fn read_wav(path: &Path) -> Result<(Vec<f32>, hound::WavSpec), String> {
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let spec = r.spec();
    let data: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().map(|s| s.unwrap_or(0.0)).collect(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|s| s.unwrap_or(0) as f32 * scale).collect()
        }
    };
    Ok((data, spec))
}

fn wav_spec(nch: usize, sr: u32, bytes: u16) -> hound::WavSpec {
    match bytes {
        4 => hound::WavSpec { channels: nch as u16, sample_rate: sr, bits_per_sample: 32, sample_format: hound::SampleFormat::Float },
        3 => hound::WavSpec { channels: nch as u16, sample_rate: sr, bits_per_sample: 24, sample_format: hound::SampleFormat::Int },
        _ => hound::WavSpec { channels: nch as u16, sample_rate: sr, bits_per_sample: 16, sample_format: hound::SampleFormat::Int },
    }
}

fn write_sample<W: std::io::Write + std::io::Seek>(w: &mut hound::WavWriter<W>, spec: &hound::WavSpec, x: f32) -> Result<(), hound::Error> {
    match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, _) => w.write_sample(x),
        (_, 24) => w.write_sample((x.clamp(-1.0, 1.0) * 8388607.0) as i32),
        _ => w.write_sample((x.clamp(-1.0, 1.0) * 32767.0) as i16),
    }
}

struct Soundfiler {
    dir: PathBuf,
    /// reads decoding on their own threads (live runs): result, then where it goes
    jobs: Vec<(std::sync::mpsc::Receiver<Result<Decoded, String>>, Fill)>,
}

/// interleaved samples, channels, rate, bytes per sample
type Decoded = (Vec<f32>, usize, u32, u16);

/// What a read does with the samples: arrays, -resize, -skip, -maxsize.
struct Fill {
    names: Vec<Sym>,
    resize: bool,
    skip: usize,
    maxsize: usize,
}

/// WAV as Pd does; anything else (AIFF, CAF, and beyond Pd: MP3, FLAC, Ogg ...) through
/// the editor's decoder.
fn decode_any(path: &Path) -> Result<Decoded, String> {
    match read_wav(path) {
        Ok((d, spec)) => Ok((d, spec.channels.max(1) as usize, spec.sample_rate, spec.bits_per_sample / 8)),
        Err(e) => crate::sound::load(path).map(|s| (s.data, s.ch, s.sr, (crate::sound::info(path).bits.unwrap_or(16) / 8) as u16)).map_err(|_| e),
    }
}

impl Fill {
    fn apply(&self, d: Decoded, cx: &mut Cx) {
        let (data, nch, sr, bytes) = d;
        let frames = data.len() / nch.max(1);
        let avail = frames.saturating_sub(self.skip).min(self.maxsize);
        let mut nread = avail;
        for (c, name) in self.names.iter().enumerate() {
            let Some(arr) = cx.w.array(name) else {
                cx.error(&format!("soundfiler: {}: no such array", name));
                continue;
            };
            let mut a = arr.borrow_mut();
            if self.resize {
                a.resize(avail.max(1), 0.0);
            }
            let n = avail.min(a.len());
            nread = n;
            for i in 0..n {
                a[i] = if c < nch { data[(self.skip + i) * nch + c] } else { 0.0 };
            }
            for x in a[n..].iter_mut() {
                *x = 0.0;
            }
        }
        if self.resize {
            cx.w.dsp_dirty = true;
        }
        cx.outlist(1, vec![Atom::F(sr as f32), Atom::F(nch as f32), Atom::F(44.0), Atom::F(bytes as f32), Atom::S(sym("l"))]);
        cx.outf(0, nread as f32);
    }
}

impl Obj for Soundfiler {
    fn wants_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, cx: &mut Cx) {
        let mut k = 0;
        while k < self.jobs.len() {
            match self.jobs[k].0.try_recv() {
                Ok(r) => {
                    let (_, fill) = self.jobs.remove(k);
                    match r {
                        Ok(d) => fill.apply(d, cx),
                        Err(e) => cx.error(&format!("soundfiler read: {}", e)),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.jobs.remove(k);
                }
                Err(_) => k += 1,
            }
        }
    }
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let mut args = m.args.iter().peekable();
        let mut resize = false;
        let mut skip = 0usize;
        let mut maxsize = usize::MAX;
        let mut bytes = 2u16;
        let mut rate: Option<u32> = None;
        let mut normalize = false;
        while let Some(Atom::S(s)) = args.peek() {
            if !s.starts_with('-') {
                break;
            }
            let flag = s.to_string();
            args.next();
            match flag.as_str() {
                "-resize" => resize = true,
                "-skip" => skip = args.next().map(|a| a.getf().max(0.0) as usize).unwrap_or(0),
                "-maxsize" => maxsize = args.next().map(|a| a.getf().max(0.0) as usize).unwrap_or(usize::MAX),
                "-bytes" => bytes = args.next().map(|a| a.getf() as u16).unwrap_or(2),
                "-rate" => rate = args.next().map(|a| a.getf() as u32),
                "-normalize" => normalize = true,
                "-onset" | "-nframes" => {
                    args.next();
                }
                _ => {}
            }
        }
        let rest: Vec<Atom> = args.cloned().collect();
        let Some(file) = rest.first().map(|a| a.to_string()) else {
            cx.error("soundfiler: no file name");
            return;
        };
        let path = resolve(&self.dir, &file);
        let names: Vec<Sym> = rest[1..].iter().filter_map(|a| a.s().cloned()).collect();
        match &*m.sel {
            "read" => {
                let fill = Fill { names, resize, skip, maxsize };
                if crate::engine::bg_load() {
                    let (tx, rx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(decode_any(&path));
                    });
                    self.jobs.push((rx, fill));
                    return;
                }
                match decode_any(&path) {
                    Ok(d) => fill.apply(d, cx),
                    Err(e) => cx.error(&format!("soundfiler read: {}", e)),
                }
            }
            "write" => {
                let arrays: Vec<Vec<f32>> = names.iter().filter_map(|n| cx.w.array(n)).map(|a| a.borrow().clone()).collect();
                if arrays.is_empty() {
                    cx.error("soundfiler write: no arrays");
                    return;
                }
                let len = arrays.iter().map(|a| a.len()).min().unwrap_or(0).saturating_sub(skip).min(maxsize);
                let k = if normalize {
                    let max = arrays.iter().flat_map(|a| a.iter()).fold(0.0f32, |m, x| m.max(x.abs()));
                    if max > 0.0 {
                        1.0 / max
                    } else {
                        1.0
                    }
                } else {
                    1.0
                };
                let spec = wav_spec(arrays.len(), rate.unwrap_or(cx.w.sr as u32), bytes);
                let res = (|| -> Result<(), hound::Error> {
                    let mut w = hound::WavWriter::create(&path, spec)?;
                    for i in 0..len {
                        for a in &arrays {
                            write_sample(&mut w, &spec, a[skip + i] * k)?;
                        }
                    }
                    w.finalize()
                })();
                match res {
                    Ok(()) => cx.outf(0, len as f32),
                    Err(e) => cx.error(&format!("soundfiler write: {}: {}", path.display(), e)),
                }
            }
            s => cx.error(&format!("soundfiler: no method for '{}'", s)),
        }
    }
}

struct WriteSf {
    nch: usize,
    dir: PathBuf,
    w: Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>>,
    spec: Option<hound::WavSpec>,
    on: bool,
}
impl WriteSf {
    fn close(&mut self) {
        self.on = false;
        if let Some(w) = self.w.take() {
            let _ = w.finalize();
        }
    }
}
impl Obj for WriteSf {
    fn ninlets(&self) -> usize {
        self.nch
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn sig_inlets(&self) -> usize {
        self.nch
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "open" => {
                self.close();
                let mut bytes = 2u16;
                let mut rate = cx.w.sr as u32;
                let mut it = m.args.iter();
                let mut file = None;
                while let Some(a) = it.next() {
                    match a.s().map(|s| &**s) {
                        Some("-bytes") => bytes = it.next().map(|x| x.getf() as u16).unwrap_or(2),
                        Some("-rate") => rate = it.next().map(|x| x.getf() as u32).unwrap_or(rate),
                        Some(s) if s.starts_with('-') => {}
                        _ => file = Some(a.to_string()),
                    }
                }
                let Some(file) = file else { return };
                let path = resolve(&self.dir, &file);
                let spec = wav_spec(self.nch, rate, bytes);
                match hound::WavWriter::create(&path, spec) {
                    Ok(w) => {
                        self.w = Some(w);
                        self.spec = Some(spec);
                    }
                    Err(e) => cx.error(&format!("writesf~: {}: {}", path.display(), e)),
                }
            }
            "start" => self.on = self.w.is_some(),
            "stop" => self.close(),
            "print" => cx.post(&format!("writesf~: {} channels, open: {}", self.nch, self.w.is_some())),
            _ => {}
        }
    }
    fn perform(&mut self, ins: &[f32], _: &mut [f32], cx: &mut DspCx) {
        if !self.on {
            return;
        }
        let (Some(w), Some(spec)) = (&mut self.w, &self.spec) else { return };
        let n = cx.n;
        for i in 0..n {
            for c in 0..self.nch {
                if write_sample(w, spec, ins[c * n + i]).is_err() {
                    self.on = false;
                    return;
                }
            }
        }
    }
    fn free(&mut self, _: &mut World) {
        self.close();
    }
}

struct ReadSf {
    nch: usize,
    dir: PathBuf,
    data: Vec<f32>,
    fch: usize,
    pos: usize,
    on: bool,
}
impl Obj for ReadSf {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        self.nch + 1
    }
    fn sig_outlets(&self) -> usize {
        self.nch
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "open" => {
                self.on = false;
                let mut skip = 0usize;
                let mut it = m.args.iter();
                let mut file = None;
                let mut onset = None;
                while let Some(a) = it.next() {
                    match a.s().map(|s| &**s) {
                        Some("-skip") => skip = it.next().map(|x| x.getf().max(0.0) as usize).unwrap_or(0),
                        Some(s) if s.starts_with('-') => {}
                        _ => {
                            if file.is_none() {
                                file = Some(a.to_string());
                            } else if onset.is_none() {
                                onset = Some(a.getf().max(0.0) as usize);
                            }
                        }
                    }
                }
                let Some(file) = file else { return };
                match read_wav(&resolve(&self.dir, &file)) {
                    Ok((d, spec)) => {
                        self.fch = spec.channels.max(1) as usize;
                        self.data = d;
                        self.pos = skip.max(onset.unwrap_or(0)) * self.fch;
                    }
                    Err(e) => {
                        cx.error(&format!("readsf~: {}", e));
                        self.data.clear();
                    }
                }
            }
            "start" => self.on = true,
            "stop" => self.on = false,
            "float" => self.on = m.arg_f(0) != 0.0,
            "print" => cx.post(&format!("readsf~: {} channels, {} frames loaded", self.nch, self.data.len() / self.fch)),
            _ => {}
        }
    }
    fn perform(&mut self, _: &[f32], outs: &mut [f32], cx: &mut DspCx) {
        let n = cx.n;
        outs.fill(0.0);
        if !self.on {
            return;
        }
        for i in 0..n {
            if self.pos + self.fch > self.data.len() {
                self.on = false;
                cx.out(self.nch, Msg::bang());
                break;
            }
            for c in 0..self.nch.min(self.fch) {
                slm(outs, c, n)[i] = self.data[self.pos + c];
            }
            self.pos += self.fch;
        }
    }
}
