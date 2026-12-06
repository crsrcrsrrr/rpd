//! Frames from a camera or a file, decoded by an ffmpeg process (as rpd's own media code
//! does) to RGB at most WIDTH pixels wide.  Only the newest frame is kept: the trackers take
//! it when they are ready, so slow models drop frames instead of falling behind.

use crate::geom::Image;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

/// widest frame handed on (camera / video frames are scaled down to it)
pub const WIDTH: usize = 640;

/// The newest frame: (number, picture); the number goes up by one a frame.
pub struct Slot {
    pub frame: Mutex<(u64, Option<Arc<Image>>)>,
    pub cv: Condvar,
    pub stop: AtomicBool,
}

impl Slot {
    pub fn new() -> Arc<Slot> {
        Arc::new(Slot { frame: Mutex::new((0, None)), cv: Condvar::new(), stop: AtomicBool::new(false) })
    }

    /// Wait for a frame newer than `seen` (None: stopping).
    pub fn next(&self, seen: u64) -> Option<(u64, Arc<Image>)> {
        let mut g = self.frame.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return None;
            }
            if g.0 > seen {
                if let Some(f) = &g.1 {
                    return Some((g.0, f.clone()));
                }
            }
            g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }

    pub fn put(&self, img: Image) {
        let mut g = self.frame.lock().unwrap_or_else(|e| e.into_inner());
        g.0 += 1;
        g.1 = Some(Arc::new(img));
        self.cv.notify_all();
    }

    pub fn end(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let _g = self.frame.lock().unwrap_or_else(|e| e.into_inner());
        self.cv.notify_all();
    }
}

/// What to read.
#[derive(Clone, Debug)]
pub enum Input {
    /// a camera: its number (or, on Windows / macOS, its name)
    Camera(String),
    /// a video or picture file (looped)
    File(String),
}

impl Input {
    pub fn still(&self) -> bool {
        match self {
            Input::File(f) => {
                let f = f.to_ascii_lowercase();
                [".png", ".jpg", ".jpeg", ".bmp", ".webp", ".tif", ".tiff", ".gif"].iter().any(|e| f.ends_with(e))
            }
            _ => false,
        }
    }
}

/// The ffmpeg arguments that open `input`.
fn input_args(input: &Input) -> Result<Vec<String>, String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    Ok(match input {
        Input::File(f) if input.still() => [s(&["-loop", "1", "-framerate", "10", "-i"]), vec![f.clone()]].concat(),
        Input::File(f) => [s(&["-re", "-stream_loop", "-1", "-i"]), vec![f.clone()]].concat(),
        Input::Camera(c) => {
            if cfg!(target_os = "linux") {
                let dev = if c.starts_with('/') { c.clone() } else { format!("/dev/video{c}") };
                [s(&["-f", "v4l2", "-i"]), vec![dev]].concat()
            } else if cfg!(target_os = "macos") {
                [s(&["-f", "avfoundation", "-framerate", "30", "-i"]), vec![format!("{c}:none")]].concat()
            } else {
                let name = if c.chars().all(|ch| ch.is_ascii_digit()) {
                    let n: usize = c.parse().unwrap_or(0);
                    dshow_cameras().get(n).cloned().ok_or(format!("no camera {n}"))?
                } else {
                    c.clone()
                };
                [s(&["-f", "dshow", "-i"]), vec![format!("video={name}")]].concat()
            }
        }
    })
}

/// The video devices DirectShow lists (Windows).
fn dshow_cameras() -> Vec<String> {
    let Ok(o) = Command::new("ffmpeg").args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"]).output() else { return vec![] };
    String::from_utf8_lossy(&o.stderr)
        .lines()
        .filter(|l| l.contains("(video)"))
        .filter_map(|l| l.split('"').nth(1).map(String::from))
        .collect()
}

/// A running ffmpeg feeding `slot`.
pub struct Reader {
    child: Child,
    thread: Option<JoinHandle<()>>,
}

impl Reader {
    /// Start reading `input` (flipped left-right if `mirror`) into `slot`; `info` gets the
    /// frame size once known, or what went wrong.
    pub fn start(input: &Input, mirror: bool, slot: Arc<Slot>, info: impl Fn(Result<(usize, usize), String>) + Send + 'static) -> Result<Reader, String> {
        let mut vf = format!("scale='min({WIDTH},iw)':-2");
        if mirror {
            vf.push_str(",hflip");
        }
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-hide_banner", "-nostdin"])
            .args(input_args(input)?)
            .args(["-an", "-vf", &vf, "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().map_err(|e| format!("can't run ffmpeg: {e}"))?;
        let mut out = child.stdout.take().ok_or("no ffmpeg output")?;
        let err = child.stderr.take().ok_or("no ffmpeg output")?;
        let thread = std::thread::Builder::new()
            .name("mediapipe-source".into())
            .spawn(move || {
                // the frame size, from the output stream's line on stderr
                let mut err = BufReader::new(err);
                let mut size = None;
                let mut last = String::new();
                let mut line = String::new();
                let mut output = false;
                while size.is_none() {
                    line.clear();
                    if err.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    output |= line.starts_with("Output #0");
                    if output && line.contains("Video: rawvideo") {
                        size = line
                            .split([',', ' '])
                            .filter_map(|t| t.split_once('x'))
                            .find_map(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)));
                    } else if !line.trim().is_empty() {
                        last = line.trim().to_string();
                    }
                }
                let Some((w, h)) = size else {
                    info(Err(format!("ffmpeg: {last}")));
                    slot.end();
                    return;
                };
                info(Ok((w, h)));
                // keep stderr drained
                std::thread::spawn(move || std::io::copy(&mut err, &mut std::io::sink()));
                let mut buf = vec![0u8; w * h * 3];
                while !slot.stop.load(Ordering::Relaxed) {
                    if out.read_exact(&mut buf).is_err() {
                        break;
                    }
                    slot.put(Image { w, h, px: buf.clone() });
                }
                slot.end();
            })
            .map_err(|e| e.to_string())?;
        Ok(Reader { child, thread: Some(thread) })
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
