//! Frames in: a camera or a video file, through ffmpeg (raw RGB over a pipe).

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver};
use std::time::Duration;

pub struct Frame {
    pub w: usize,
    pub h: usize,
    /// RGB, 3 bytes a pixel
    pub rgb: Vec<u8>,
}

/// What to read.
#[derive(Clone, PartialEq)]
pub enum Source {
    /// a camera: its number (macOS, Linux) or name (Windows)
    Camera(String),
    /// a file or URL, played in a loop
    File(String),
}

pub struct Cam {
    child: Child,
    pub frames: Receiver<Frame>,
    pub errors: Receiver<String>,
}

impl Drop for Cam {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// ffmpeg: $RPD_FFMPEG, else on the PATH, else where Homebrew and the like put it (an app
/// opened from the Finder doesn't get the shell's PATH).
pub fn ffmpeg() -> PathBuf {
    if let Some(p) = std::env::var_os("RPD_FFMPEG").filter(|p| !p.is_empty()) {
        return p.into();
    }
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    if let Some(path) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&path) {
            if d.join(exe).is_file() {
                return d.join(exe);
            }
        }
    }
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin", "/usr/bin"] {
        let p = PathBuf::from(d).join(exe);
        if p.is_file() {
            return p;
        }
    }
    exe.into()
}

/// Start reading `src`, `width` pixels wide (the height keeps its shape), as it is (the
/// piece mirrors what it shows and sends).
pub fn open(src: &Source, width: u32) -> Result<Cam, String> {
    let mut c = Command::new(ffmpeg());
    c.args(["-hide_banner", "-nostdin", "-nostats", "-loglevel", "info"]);
    match src {
        Source::Camera(dev) => {
            // stamp frames with the clock: a camera's own timestamps can jump, and ffmpeg then
            // drops every frame after
            c.args(["-use_wallclock_as_timestamps", "1", "-fflags", "nobuffer"]);
            if cfg!(target_os = "macos") {
                c.args(["-f", "avfoundation", "-framerate", "30", "-i", &format!("{}:none", dev)]);
            } else if cfg!(windows) {
                c.args(["-f", "dshow", "-i", &format!("video={}", dev)]);
            } else {
                let d = if dev.starts_with('/') { dev.clone() } else { format!("/dev/video{}", dev) };
                c.args(["-f", "v4l2", "-i", &d]);
            }
        }
        Source::File(p) => {
            let ext = p.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            if ["jpg", "jpeg", "png", "bmp", "webp", "tif", "tiff", "gif"].contains(&ext.as_str()) {
                // a still picture, over and over
                c.args(["-re", "-loop", "1", "-framerate", "30", "-i", p]);
            } else {
                c.args(["-re", "-stream_loop", "-1", "-i", p]);
            }
        }
    }
    let vf = format!("scale={}:-2", width.max(16));
    // every frame through as it comes (no frame-rate conversion: it can stall on a camera)
    c.args(["-an", "-vf", &vf, "-fps_mode", "passthrough", "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"]);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("can't run ffmpeg ({}); install it or set RPD_FFMPEG", e))?;
    let mut out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();

    // the frame size, from ffmpeg's report of its output stream
    let (size_tx, size_rx) = sync_channel::<(usize, usize)>(1);
    let (err_tx, errors) = sync_channel::<String>(16);
    std::thread::spawn(move || {
        let mut output = false;
        let mut sent = false;
        let mut last = String::new();
        for line in BufReader::new(err).lines() {
            let Ok(line) = line else { break };
            if line.starts_with("Output #0") {
                output = true;
            }
            if output && !sent && line.contains("Video:") {
                if let Some(s) = size_in(&line) {
                    let _ = size_tx.send(s);
                    sent = true;
                }
            }
            let l = line.trim();
            if !l.is_empty() && !l.starts_with("frame=") {
                last = l.to_string();
            }
        }
        // ffmpeg ended: say why (its last line)
        let _ = err_tx.try_send(if last.is_empty() { "ffmpeg stopped".into() } else { last });
    });
    // a camera may wait for the user to allow it (macOS asks the first time)
    let wait = if matches!(src, Source::Camera(_)) { 60 } else { 15 };
    let (w, h) = match size_rx.recv_timeout(Duration::from_secs(wait)) {
        Ok(s) => s,
        Err(_) if matches!(src, Source::Camera(_)) && child.try_wait().ok().flatten().is_none() => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("no picture from the camera (is camera access allowed for rpd in System Settings > Privacy & Security > Camera? is another app using it?)".into());
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            let why = errors.recv_timeout(Duration::from_millis(500)).unwrap_or_else(|_| "no picture from ffmpeg".into());
            return Err(why);
        }
    };
    // the newest frame wins: a full channel drops the frame
    let (tx, frames) = sync_channel::<Frame>(1);
    std::thread::spawn(move || loop {
        let mut rgb = vec![0u8; w * h * 3];
        if out.read_exact(&mut rgb).is_err() {
            break;
        }
        match tx.try_send(Frame { w, h, rgb }) {
            Ok(()) | Err(std::sync::mpsc::TrySendError::Full(_)) => {}
            Err(_) => break,
        }
    });
    Ok(Cam { child, frames, errors })
}

/// "... rgb24(pc, ...), 640x360 [SAR ...], ..." -> (640, 360)
fn size_in(line: &str) -> Option<(usize, usize)> {
    for part in line.split([',', ' ']) {
        if let Some((a, b)) = part.split_once('x') {
            if let (Ok(w), Ok(h)) = (a.parse::<usize>(), b.parse::<usize>()) {
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn size() {
        let l = "  Stream #0:0: Video: rawvideo (RGB[24] / 0x18424752), rgb24(pc, gbr/unknown/unknown, progressive), 640x360, q=2-31, 165888 kb/s, 30 fps";
        assert_eq!(super::size_in(l), Some((640, 360)));
    }
}
