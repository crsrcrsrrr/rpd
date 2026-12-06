//! Screenshots and screen recordings of the editor window, from the two buttons left of
//! the save diamond.  A screenshot is a PNG; a recording is an MP4 of the window with
//! rpd's output sound, made with ffmpeg (frames piped in while recording, the sound
//! kept in a WAV beside it, both joined when recording stops).

use super::*;
use std::io::Write as _;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

/// The two capture buttons: width of each and the gap between.
pub(super) const CAP_BTN: i32 = 16;
pub(super) const CAP_W: i32 = 2 * CAP_BTN + 6;
const FPS: u64 = 30;

pub(super) struct Recording {
    start: Instant,
    frames: u64,
    /// the size frames are written at (the window's when recording started)
    w: usize,
    h: usize,
    tx: Option<mpsc::Sender<Vec<u8>>>,
    writer: Option<std::thread::JoinHandle<()>>,
    ffmpeg: Option<Child>,
    wav: Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>>,
    video: PathBuf,
    audio: PathBuf,
    out: PathBuf,
}

/// Where captures go: ~/Pictures or ~/Videos when they exist, else the home folder.
fn capture_dir(sub: &str) -> PathBuf {
    let home = crate::paths::home().unwrap_or_else(|| PathBuf::from("."));
    let d = home.join(sub);
    if d.is_dir() {
        d
    } else {
        home
    }
}

fn stamp() -> String {
    let t = clock::now();
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() % 60).unwrap_or(0);
    format!("{:04}-{:02}-{:02}_{:02}{:02}{:02}", t.year, t.month, t.day, t.hour, t.min, s)
}

/// The window's pixels as RGB rows, `w` x `h` (cropped or padded with black).
fn rgb_rows(fb: &Fb, w: usize, h: usize) -> Vec<u8> {
    let (pw, ph) = (fb.pw as usize, fb.ph as usize);
    let mut out = vec![0u8; w * h * 3];
    for y in 0..h.min(ph) {
        for x in 0..w.min(pw) {
            let p = fb.px[y * pw + x];
            let o = (y * w + x) * 3;
            out[o] = (p >> 16) as u8;
            out[o + 1] = (p >> 8) as u8;
            out[o + 2] = p as u8;
        }
    }
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// A PNG of RGB pixels (deflate's stored blocks: no compression, no dependencies).
pub(super) fn png(rgb: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w * 3 + 1) * h);
    for row in rgb.chunks(w * 3) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(c) = chunks.next() {
        z.push(if chunks.peek().is_none() { 1 } else { 0 });
        let n = c.len() as u16;
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc32(&c).to_be_bytes());
    };
    let mut ihdr = vec![];
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

impl Recording {
    pub(super) fn elapsed_ms(&self) -> u128 {
        self.start.elapsed().as_millis()
    }
}

impl Gui {
    /// The screenshot button's x, then the record button's, left of the diamond at `dx`.
    pub(super) fn cap_xs(dx: i32) -> (i32, i32) {
        let x = dx - BAR_GAP - CAP_W;
        (x, x + CAP_BTN + 6)
    }

    /// Four corner marks (a viewfinder) in a CAP_BTN square at (x, y).
    fn corners(&mut self, x: i32, y: i32, col: u32) {
        let (s, a) = (CAP_BTN - 2, 4);
        let (x1, y1) = (x + s - 1, y + s - 1);
        for (cx, cy, dx, dy) in [(x, y, 1, 1), (x1, y, -1, 1), (x, y1, 1, -1), (x1, y1, -1, -1)] {
            let hx = if dx > 0 { cx } else { cx - a + 1 };
            let vy = if dy > 0 { cy } else { cy - a + 1 };
            self.fb.fill(hx, cy, a, 1, col);
            self.fb.fill(cx, vy, 1, a, col);
        }
    }

    pub(super) fn draw_capture(&mut self, dx: i32) {
        let (sx, rx) = Self::cap_xs(dx);
        let y = (self.bar_h() - CAP_BTN + 2) / 2;
        let hot = |m: (i32, i32), x: i32| m.1 < BAR_H && m.0 >= x - 2 && m.0 < x + CAP_BTN + 2;
        let (hs, hr) = (hot(self.mouse, sx) && self.shot.is_none(), hot(self.mouse, rx) && self.shot.is_none());
        self.corners(sx, y, if hs { FG } else { DIM });
        let rec = self.rec.is_some();
        self.corners(rx, y, if hr || rec { FG } else { DIM });
        let (cx, cy) = (rx as f32 + (CAP_BTN - 2) as f32 / 2.0 - 0.5, y as f32 + (CAP_BTN - 2) as f32 / 2.0 - 0.5);
        if rec {
            // recording: a filled red dot, blinking once a second
            let on = self.rec.as_ref().map(|r| r.start.elapsed().as_millis() % 1000 < 600).unwrap_or(true);
            self.fb.circle(cx, cy, 3.0, if on { BROKEN } else { DIM }, true, 1.0);
        } else {
            self.fb.circle(cx, cy, 3.0, if hr { FG } else { DIM }, false, 1.0);
        }
    }

    /// A click in the top bar on a capture button? Does it.
    pub(super) fn capture_click(&mut self, e: &mut Engine, m: (i32, i32), dx: i32) -> bool {
        let (sx, rx) = Self::cap_xs(dx);
        if m.0 >= sx - 2 && m.0 < sx + CAP_BTN + 2 {
            // taken after the next frame is drawn, without the hint
            self.shot = Some(capture_dir("Pictures").join(format!("rpd_{}.png", stamp())));
            return true;
        }
        if m.0 >= rx - 2 && m.0 < rx + CAP_BTN + 2 {
            if self.rec.is_some() {
                self.rec_stop(e);
            } else {
                self.rec_start(e);
            }
            return true;
        }
        false
    }

    /// After drawing: the pending screenshot, and this moment's frames of a recording.
    pub(super) fn capture_frame(&mut self, e: &mut Engine) {
        // pieces that send the screen (NDI)
        if crate::frametap::due(crate::frametap::EDITOR) {
            crate::frametap::give(crate::frametap::EDITOR, self.fb.pw as usize, self.fb.ph as usize, &self.fb.px);
        }
        if let Some(path) = self.shot.take() {
            let (w, h) = (self.fb.pw as usize, self.fb.ph as usize);
            let data = png(&rgb_rows(&self.fb, w, h), w, h);
            let msg = match std::fs::write(&path, data) {
                Ok(()) => format!("screenshot: {}", path.display()),
                Err(err) => format!("error: screenshot {}: {}", path.display(), err),
            };
            self.toasts.push((msg, Instant::now(), None));
        }
        if let Some(buf) = e.w.rec.as_mut() {
            let samples = std::mem::take(buf);
            if let Some(wav) = self.rec.as_mut().and_then(|r| r.wav.as_mut()) {
                for s in samples {
                    let _ = wav.write_sample(s);
                }
            }
        }
        let Some(r) = self.rec.as_mut() else { return };
        // frames by the clock: repeat the window when nothing changed
        let due = r.start.elapsed().as_millis() as u64 * FPS / 1000 + 1;
        if r.frames < due {
            let frame = rgb_rows(&self.fb, r.w, r.h);
            let mut lost = false;
            while r.frames < due {
                if let Some(tx) = &r.tx {
                    lost |= tx.send(frame.clone()).is_err();
                }
                r.frames += 1;
            }
            if lost {
                self.toasts.push(("error: recording: ffmpeg stopped".into(), Instant::now(), None));
                self.rec_stop(e);
            }
        }
        if let Ok(mut done) = self.rec_done.lock() {
            if let Some(msg) = done.take() {
                self.toasts.push((msg, Instant::now(), None));
            }
        }
    }

    fn rec_start(&mut self, e: &mut Engine) {
        let out = capture_dir("Videos").join(format!("rpd_{}.mp4", stamp()));
        let tmp = crate::paths::cache().unwrap_or_else(std::env::temp_dir).join("rpd");
        let _ = std::fs::create_dir_all(&tmp);
        let video = tmp.join(format!("rec_{}.mp4", std::process::id()));
        let audio = tmp.join(format!("rec_{}.wav", std::process::id()));
        // even sizes for yuv420p
        let (w, h) = ((self.fb.pw as usize) & !1, (self.fb.ph as usize) & !1);
        let child = Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &format!("{}x{}", w, h), "-r", &FPS.to_string(), "-i", "-"])
            .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p"])
            .arg(&video)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(err) => {
                self.toasts.push((format!("error: recording needs ffmpeg ({})", err), Instant::now(), None));
                return;
            }
        };
        let spec = hound::WavSpec { channels: 2, sample_rate: e.w.sr.round() as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
        let wav = match hound::WavWriter::create(&audio, spec) {
            Ok(w) => w,
            Err(err) => {
                let _ = child.kill();
                self.toasts.push((format!("error: recording: {}", err), Instant::now(), None));
                return;
            }
        };
        // a thread feeds ffmpeg, so a slow encoder never holds up the editor
        let mut stdin = child.stdin.take().unwrap();
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let writer = std::thread::spawn(move || {
            for f in rx {
                if stdin.write_all(&f).is_err() {
                    break;
                }
            }
        });
        e.w.rec = Some(vec![]);
        self.rec = Some(Recording { start: Instant::now(), frames: 0, w, h, tx: Some(tx), writer: Some(writer), ffmpeg: Some(child), wav: Some(wav), video, audio, out });
    }

    pub(super) fn rec_stop(&mut self, e: &mut Engine) -> Option<std::thread::JoinHandle<()>> {
        e.w.rec = None;
        let mut r = self.rec.take()?;
        if let Some(wav) = r.wav.take() {
            let _ = wav.finalize();
        }
        drop(r.tx.take());
        let done = self.rec_done.clone();
        let secs = r.start.elapsed().as_secs();
        self.toasts.push((format!("saving the recording ({}:{:02})…", secs / 60, secs % 60), Instant::now(), None));
        // finish encoding and join picture and sound off the editor's thread
        Some(std::thread::spawn(move || {
            if let Some(w) = r.writer.take() {
                let _ = w.join();
            }
            let ok = r.ffmpeg.take().map(|mut c| c.wait().map(|s| s.success()).unwrap_or(false)).unwrap_or(false);
            let msg = if !ok {
                "error: recording: ffmpeg failed to encode".to_string()
            } else {
                let mux = Command::new("ffmpeg")
                    .args(["-y", "-loglevel", "error", "-i"])
                    .arg(&r.video)
                    .arg("-i")
                    .arg(&r.audio)
                    .args(["-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-b:a", "256k", "-shortest"])
                    .arg(&r.out)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                match mux {
                    Ok(s) if s.success() => format!("recording: {}", r.out.display()),
                    _ => "error: recording: ffmpeg failed to add the sound".to_string(),
                }
            };
            let _ = std::fs::remove_file(&r.video);
            let _ = std::fs::remove_file(&r.audio);
            if let Ok(mut d) = done.lock() {
                *d = Some(msg);
            }
        }))
    }

    /// Quitting: a recording in progress is finished and saved first.
    pub(super) fn exit(&mut self, e: &mut Engine) -> bool {
        if let Some(t) = self.rec_stop(e) {
            let _ = t.join();
        }
        false
    }
}

/// A recording's result, posted from its finishing thread.
pub(super) type RecDone = Arc<Mutex<Option<String>>>;

#[test]
fn png_header() {
    let p = png(&[255, 0, 0, 0, 255, 0], 2, 1);
    assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(crc32(b"IEND"), 0xae42_6082);
}
