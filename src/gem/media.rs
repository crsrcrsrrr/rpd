//! Images and video for [pix_image] / [pix_film]: decoded by ffmpeg (ffprobe for the size,
//! rate and length), so anything ffmpeg reads opens: PNG, JPEG, TIFF, GIF ... and MP4, MOV,
//! MKV, WebM, AVI, MPEG ... (Gem's own film plugins on this system can't read most of these).
//!
//! Video is streamed: an ffmpeg child decodes from the wanted frame on, as RGBA, on its own
//! thread a couple of frames ahead; asking for a frame out of that run restarts it there.

use super::Pix;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default)]
pub struct Info {
    pub w: usize,
    pub h: usize,
    pub fps: f64,
    pub frames: usize,
}

/// ffprobe the first video stream.
pub fn probe(p: &Path) -> Result<Info, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height,avg_frame_rate,r_frame_rate,nb_frames,duration:format=duration", "-of", "default=nw=1"])
        .arg(p)
        .output()
        .map_err(|e| format!("can't run ffprobe ({}): is ffmpeg installed?", e))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut i = Info::default();
    let (mut dur, mut avg, mut r) = (None, None, None);
    let rate = |v: &str| -> Option<f64> {
        let mut it = v.split('/');
        let a: f64 = it.next()?.parse().ok()?;
        let b: f64 = it.next().map(|b| b.parse().ok()).unwrap_or(Some(1.0))?;
        (b != 0.0 && a > 0.0).then(|| a / b)
    };
    for l in text.lines() {
        let Some((k, v)) = l.split_once('=') else { continue };
        match k {
            "width" => i.w = v.parse().unwrap_or(0),
            "height" => i.h = v.parse().unwrap_or(0),
            "avg_frame_rate" => avg = rate(v),
            "r_frame_rate" => r = rate(v),
            "nb_frames" => i.frames = v.parse().unwrap_or(0),
            "duration" => {
                if let Ok(d) = v.parse::<f64>() {
                    dur = Some(dur.unwrap_or(d));
                }
            }
            _ => {}
        }
    }
    if i.w == 0 || i.h == 0 {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().last().map(|s| s.to_string()).unwrap_or_else(|| "no video in it".into()));
    }
    i.fps = avg.or(r).unwrap_or(0.0);
    if i.frames == 0 {
        i.frames = match (dur, i.fps > 0.0) {
            (Some(d), true) => (d * i.fps).round().max(1.0) as usize,
            _ => 1,
        };
    }
    Ok(i)
}

fn ffmpeg(p: &Path, seek: Option<f64>, frames: Option<usize>) -> Result<Child, String> {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin"]);
    if let Some(t) = seek {
        c.args(["-ss", &format!("{:.6}", t)]);
    }
    c.arg("-i").arg(p);
    if let Some(n) = frames {
        c.args(["-frames:v", &n.to_string()]);
    }
    c.args(["-an", "-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    c.spawn().map_err(|e| format!("can't run ffmpeg ({})", e))
}

/// An image file (the first frame of anything ffmpeg reads).
pub fn load_image(p: &Path) -> Result<Pix, String> {
    let i = probe(p)?;
    let mut child = ffmpeg(p, None, Some(1))?;
    let mut buf = vec![0u8; i.w * i.h * 4];
    let r = child.stdout.take().map(|mut o| o.read_exact(&mut buf));
    let _ = child.wait();
    match r {
        Some(Ok(())) => Ok(Pix::new(i.w, i.h, buf)),
        _ => Err("can't decode it".into()),
    }
}

/// A video being played.
pub struct Film {
    pub path: PathBuf,
    pub info: Info,
    child: Option<Child>,
    rx: Option<Receiver<(usize, Arc<Pix>)>>,
    /// the index of the next frame the decoder will send
    next: usize,
    /// the frame now shown
    pub cur: Option<(usize, Arc<Pix>)>,
}

impl Film {
    pub fn open(p: &Path) -> Result<Film, String> {
        let info = probe(p)?;
        Ok(Film { path: p.to_path_buf(), info, child: None, rx: None, next: 0, cur: None })
    }

    fn start(&mut self, from: usize) {
        self.stop();
        let seek = (from > 0 && self.info.fps > 0.0).then(|| from as f64 / self.info.fps);
        let Ok(mut child) = ffmpeg(&self.path, seek, None) else { return };
        let Some(mut out) = child.stdout.take() else { return };
        let (w, h) = (self.info.w, self.info.h);
        let (tx, rx) = sync_channel(2);
        std::thread::spawn(move || {
            let mut k = from;
            loop {
                let mut buf = vec![0u8; w * h * 4];
                if out.read_exact(&mut buf).is_err() {
                    break;
                }
                if tx.send((k, Arc::new(Pix::new(w, h, buf)))).is_err() {
                    break;
                }
                k += 1;
            }
        });
        self.child = Some(child);
        self.rx = Some(rx);
        self.next = from;
    }

    fn stop(&mut self) {
        self.rx = None;
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// The image for frame `n`: decoded now when `block` (batch runs), else the nearest
    /// frame that's ready (the decoder catches up within a frame or two).
    pub fn frame(&mut self, n: usize, block: bool) -> Option<Arc<Pix>> {
        let n = n.min(self.info.frames.saturating_sub(1));
        if let Some((k, p)) = &self.cur {
            if *k == n {
                return Some(p.clone());
            }
        }
        // out of the decoder's run (behind it, or far ahead): restart it there
        if self.rx.is_none() || n < self.next || n > self.next + 30 {
            self.start(n);
        }
        while let Some(rx) = &self.rx {
            let got = if block {
                rx.recv().map_err(|_| TryRecvError::Disconnected)
            } else {
                rx.try_recv()
            };
            match got {
                Ok((k, p)) => {
                    self.next = k + 1;
                    self.cur = Some((k, p));
                    if k >= n {
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // the end of the stream
                    self.rx = None;
                    break;
                }
            }
        }
        self.cur.as_ref().map(|c| c.1.clone())
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        self.stop();
    }
}
