//! [mediapipe]: tracks hands, a body, a face (and its blendshapes) and hand gestures in a
//! camera picture or a video, and sends the points out as lists.  The box shows the picture
//! with what it found drawn on it.
//!
//! The trackers: MediaPipe Tasks (libmediapipe, its C API), on the GPU where it works well;
//! on macOS hands, body and face come from Apple Vision instead (on the Neural Engine) unless
//! `engine mediapipe`, and MediaPipe on the CPU does the blendshapes and gestures.  Frames come from ffmpeg.

pub mod cam;
pub mod mp;
pub mod track;
#[cfg(target_os = "macos")]
pub mod vision;

use cam::{Cam, Frame, Source};
use rpd_piece::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use track::{Results, Want, BLENDSHAPES, HAND_LINES, POSE_LINES};

const OUT_HANDS: usize = 0;
const OUT_POSE: usize = 1;
const OUT_FACE: usize = 2;
const OUT_BLEND: usize = 3;
const OUT_GESTURE: usize = 4;
const OUT_INFO: usize = 5;

/// the view's width (its height follows the picture)
const VW: usize = 320;

struct Shared {
    want: Mutex<Want>,
    /// the newest tracked frame
    latest: Mutex<Option<(Arc<Frame>, Arc<Results>)>>,
    serial: AtomicU64,
    errs: Mutex<Vec<String>>,
    stop: AtomicBool,
}

pub struct MediaPipe {
    live: bool,
    sh: Arc<Shared>,
    worker: Option<std::thread::JoinHandle<()>>,
    src: Source,
    width: u32,
    mirror: bool,
    seen: u64,
    px: Vec<u32>,
    vh: usize,
    vserial: u64,
    /// when the last frames were tracked (for fps)
    times: Vec<Instant>,
}

impl MediaPipe {
    fn want<F: FnOnce(&mut Want)>(&self, f: F) {
        f(&mut self.sh.want.lock().unwrap());
    }

    /// Start reading `self.src` (stopping what was read before).
    fn start(&mut self) {
        self.stop();
        if !self.live {
            return;
        }
        let cam = matches!(self.src, Source::Camera(_));
        self.want(|w| w.mirrored = self.mirror && cam);
        let sh = self.sh.clone();
        sh.stop.store(false, Ordering::Relaxed);
        let (src, width) = (self.src.clone(), self.width);
        self.worker = Some(std::thread::spawn(move || match cam::open(&src, width) {
            Ok(c) => work(c, &sh),
            Err(e) => sh.errs.lock().unwrap().push(e),
        }));
    }

    fn stop(&mut self) {
        self.sh.stop.store(true, Ordering::Relaxed);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }

    fn restart(&mut self) {
        if self.worker.is_some() {
            self.start();
        }
    }

    fn render(&mut self) {
        let latest = self.sh.latest.lock().unwrap().clone();
        let Some((f, r)) = latest else {
            self.vh = VW * 9 / 16;
            self.px = vec![0x181818; VW * self.vh];
            return;
        };
        let vh = (VW * f.h / f.w.max(1)).max(1);
        if self.vh != vh || self.px.len() != VW * vh {
            self.vh = vh;
            self.px = vec![0; VW * vh];
        }
        let mirrored = self.sh.want.lock().unwrap().mirrored;
        for y in 0..vh {
            let sy = y * f.h / vh;
            for x in 0..VW {
                let sx = x * f.w / VW;
                let sx = if mirrored { f.w - 1 - sx } else { sx };
                let i = (sy * f.w + sx) * 3;
                // dimmed, so the drawing shows
                let c = |k: usize| f.rgb[i + k] as u32 * 3 / 4;
                self.px[y * VW + x] = c(0) << 16 | c(1) << 8 | c(2);
            }
        }
        let (w, h) = (VW as f32, vh as f32);
        let px = &mut self.px;
        for face in &r.faces {
            for p in &face.pts {
                dot(px, VW, vh, p[0] * w, p[1] * h, 0, 0xe0e0e0);
            }
        }
        for pose in &r.poses {
            let ok = |i: usize| pose.pts.get(i).is_some_and(|p| p[3] > 0.3);
            for &(a, b) in POSE_LINES {
                if ok(a) && ok(b) {
                    let (p, q) = (pose.pts[a], pose.pts[b]);
                    line(px, VW, vh, p[0] * w, p[1] * h, q[0] * w, q[1] * h, 0xffa030);
                }
            }
            for (i, p) in pose.pts.iter().enumerate() {
                if ok(i) {
                    dot(px, VW, vh, p[0] * w, p[1] * h, 1, 0xffd080);
                }
            }
        }
        for hand in &r.hands {
            let col = if hand.right { 0x40d0ff } else { 0xff50b0 };
            let ok = |i: usize| hand.pts.get(i).is_some_and(|p| p[0] != 0.0 || p[1] != 0.0);
            for &(a, b) in HAND_LINES {
                if ok(a) && ok(b) {
                    let (p, q) = (hand.pts[a], hand.pts[b]);
                    line(px, VW, vh, p[0] * w, p[1] * h, q[0] * w, q[1] * h, col);
                }
            }
            for (i, p) in hand.pts.iter().enumerate() {
                if ok(i) {
                    dot(px, VW, vh, p[0] * w, p[1] * h, 1, 0xffffff);
                }
            }
        }
        for g in &r.gestures {
            if g.name != "None" {
                // a ring round the hand that made a gesture
                ring(px, VW, vh, g.at[0] * w, g.at[1] * h, 9.0, 0x60ff60);
            }
        }
    }
}

/// The tracking thread: frames from the camera, through the trackers, to `latest`.
/// The trackers get the picture as the camera sees it (on a mirrored one MediaPipe and Apple
/// Vision both take a right hand for a left); a mirror is made after.
fn work(cam: Cam, sh: &Shared) {
    let t0 = Instant::now();
    let mut mpipe = mp::Mp::new();
    #[cfg(target_os = "macos")]
    let mut vis = vision::Vision::new();
    let mut last = Instant::now();
    let mut stalled = false;
    while !sh.stop.load(Ordering::Relaxed) {
        let f = match cam.frames.recv_timeout(Duration::from_millis(100)) {
            Ok(f) => {
                last = Instant::now();
                stalled = false;
                f
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if !stalled && last.elapsed() > Duration::from_secs(5) {
                    stalled = true;
                    sh.errs.lock().unwrap().push("no picture for 5 seconds (the camera stopped? send camera 0 to start it again)".into());
                }
                continue;
            }
            Err(_) => {
                let e = cam.errors.recv_timeout(Duration::from_millis(300)).unwrap_or_else(|_| "the picture stopped".into());
                sh.errs.lock().unwrap().push(e);
                break;
            }
        };
        let want = *sh.want.lock().unwrap();
        let start = Instant::now();
        let mut r = Results::default();
        let mut errs = vec![];
        let rgb: &[u8] = &f.rgb;
        #[allow(unused_mut)]
        let mut vision = false;
        #[cfg(target_os = "macos")]
        if want.vision {
            vision = true;
            if let Err(e) = vis.track(rgb, f.w, f.h, &want, &mut r) {
                errs.push(format!("Vision: {}", e));
            }
        }
        if want.blend || want.gesture || !vision {
            mpipe.track(rgb, f.w, f.h, t0.elapsed().as_millis() as i64, &want, vision, &mut r, &mut errs);
        }
        // the points are in the picture the right way round: mirror them if a mirror is wanted
        if want.mirrored {
            r.mirror();
        }
        r.ms = start.elapsed().as_secs_f32() * 1000.0;
        if !errs.is_empty() {
            sh.errs.lock().unwrap().extend(errs);
        }
        *sh.latest.lock().unwrap() = Some((Arc::new(f), Arc::new(r)));
        sh.serial.fetch_add(1, Ordering::Relaxed);
    }
}

fn flag(args: &[Atom]) -> bool {
    args.first().and_then(|a| a.f()).map(|f| f != 0.0).unwrap_or(true)
}

fn words(args: &[Atom]) -> String {
    args.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" ")
}

impl Piece for MediaPipe {
    const NAME: &'static str = "mediapipe";
    const CATEGORY: &'static str = "multimedia";
    const ABOUT: &'static str = "camera tracking: hands, body, face, blendshapes and gestures as lists (MediaPipe; Apple Vision on the Neural Engine on macOS)";

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut want = Want::default();
        // creation arguments: which trackers (default: all)
        let picks: Vec<&str> = args.iter().filter_map(|a| a.s()).collect();
        if !picks.is_empty() {
            for p in &picks {
                if !["hands", "pose", "face", "blendshapes", "gestures"].contains(p) {
                    return Err(format!("mediapipe: '{}'? (hands pose face blendshapes gestures)", p));
                }
            }
            want.hands = picks.contains(&"hands");
            want.pose = picks.contains(&"pose");
            want.face = picks.contains(&"face");
            want.blend = picks.contains(&"blendshapes");
            want.gesture = picks.contains(&"gestures");
        }
        Ok(MediaPipe {
            live: cx.live,
            sh: Arc::new(Shared {
                want: Mutex::new(want),
                latest: Mutex::new(None),
                serial: AtomicU64::new(0),
                errs: Mutex::new(vec![]),
                stop: AtomicBool::new(false),
            }),
            worker: None,
            src: Source::Camera("0".into()),
            width: 640,
            mirror: true,
            seen: 0,
            px: vec![],
            vh: 0,
            vserial: u64::MAX,
            times: vec![],
        })
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 6, sig_in: 0, sig_out: 0, tick: 1 }
    }

    fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let f0 = args.first().and_then(|a| a.f());
        match sel {
            "bang" | "start" => self.start(),
            "camera" => {
                self.src = Source::Camera(if args.is_empty() { "0".into() } else { words(args) });
                self.start();
            }
            "float" => {
                if f0.unwrap_or(0.0) != 0.0 {
                    self.start();
                } else {
                    self.stop();
                }
            }
            "open" | "symbol" if !args.is_empty() => {
                self.src = Source::File(words(args));
                self.start();
            }
            "stop" | "close" => self.stop(),
            "hands" => self.want(|w| w.hands = flag(args)),
            "pose" => self.want(|w| w.pose = flag(args)),
            "face" => self.want(|w| w.face = flag(args)),
            "blendshapes" => self.want(|w| w.blend = flag(args)),
            "gestures" => self.want(|w| w.gesture = flag(args)),
            "maxhands" => self.want(|w| w.max_hands = f0.unwrap_or(2.0).clamp(1.0, 8.0) as i32),
            "maxposes" => self.want(|w| w.max_poses = f0.unwrap_or(1.0).clamp(1.0, 8.0) as i32),
            "maxfaces" => self.want(|w| w.max_faces = f0.unwrap_or(1.0).clamp(1.0, 8.0) as i32),
            "gpu" => {
                let on = flag(args);
                if on && cfg!(target_os = "macos") {
                    o.post("mediapipe: gpu 1 on macOS: MediaPipe's Metal path leaks memory (about 7 MB a frame); for short runs only");
                }
                self.want(|w| w.gpu = on)
            }
            "engine" => match args.first().and_then(|a| a.s()) {
                Some("vision") if cfg!(target_os = "macos") => self.want(|w| w.vision = true),
                Some("vision") => o.error("mediapipe: Apple Vision is only on macOS"),
                Some("mediapipe") => self.want(|w| w.vision = false),
                _ => o.error("mediapipe: engine vision or engine mediapipe"),
            },
            "mirror" => {
                self.mirror = flag(args);
                let cam = matches!(self.src, Source::Camera(_));
                self.want(|w| w.mirrored = self.mirror && cam);
            }
            "width" => {
                self.width = f0.unwrap_or(640.0).clamp(64.0, 3840.0) as u32;
                self.restart();
            }
            "devices" => devices(o),
            "blendnames" => {
                for (i, n) in BLENDSHAPES.iter().enumerate() {
                    o.send(OUT_INFO, "blendname", &[Atom::F(i as f32), Atom::S(n.to_string())]);
                }
            }
            "print" => {
                let w = *self.sh.want.lock().unwrap();
                let dir = mp::home().map(|d| d.display().to_string()).unwrap_or_default();
                o.post(&format!(
                    "mediapipe: hands {} pose {} face {} blendshapes {} gestures {}; engine {}; gpu {}; mirror {}; width {}; {}; MediaPipe in {}",
                    w.hands as i32,
                    w.pose as i32,
                    w.face as i32,
                    w.blend as i32,
                    w.gesture as i32,
                    if w.vision { "vision" } else { "mediapipe" },
                    w.gpu as i32,
                    self.mirror as i32,
                    self.width,
                    if self.worker.is_some() { "running" } else { "stopped" },
                    dir
                ));
            }
            _ => o.error(&format!("mediapipe: no method for '{}'", sel)),
        }
    }

    fn tick(&mut self, o: &mut Out) {
        for e in std::mem::take(&mut *self.sh.errs.lock().unwrap()) {
            o.error(&format!("mediapipe: {}", e));
        }
        if self.worker.as_ref().is_some_and(|w| w.is_finished()) {
            self.worker = None;
        }
        let s = self.sh.serial.load(Ordering::Relaxed);
        if s == self.seen {
            return;
        }
        self.seen = s;
        let latest = self.sh.latest.lock().unwrap().clone();
        let Some((f, r)) = latest else { return };
        let now = Instant::now();
        self.times.push(now);
        self.times.retain(|t| now.duration_since(*t) < Duration::from_secs(1));

        // right to left, as Pd does
        o.send(OUT_INFO, "size", &[Atom::F(f.w as f32), Atom::F(f.h as f32)]);
        o.send(OUT_INFO, "fps", &[Atom::F(self.times.len() as f32)]);
        o.send(OUT_INFO, "ms", &[Atom::F(r.ms)]);
        o.send(OUT_INFO, "faces", &[Atom::F(r.faces.len().max(r.blends.len()) as f32)]);
        o.send(OUT_INFO, "poses", &[Atom::F(r.poses.len() as f32)]);
        o.send(OUT_INFO, "hands", &[Atom::F(r.hands.len() as f32)]);
        for g in &r.gestures {
            o.send(OUT_GESTURE, &g.name, &[Atom::F(g.score), Atom::F(g.right as i32 as f32), Atom::F(g.at[0]), Atom::F(g.at[1])]);
        }
        for (i, b) in r.blends.iter().enumerate() {
            let mut a = Vec::with_capacity(53);
            a.push(Atom::F(i as f32));
            a.extend(b.iter().map(|s| Atom::F(*s)));
            o.list(OUT_BLEND, &a);
        }
        for (i, face) in r.faces.iter().enumerate() {
            let mut a = Vec::with_capacity(1 + face.pts.len() * 3);
            a.push(Atom::F(i as f32));
            for p in &face.pts {
                a.extend(p.iter().map(|v| Atom::F(*v)));
            }
            o.list(OUT_FACE, &a);
        }
        for (i, pose) in r.poses.iter().enumerate() {
            let mut a = Vec::with_capacity(1 + 33 * 4);
            a.push(Atom::F(i as f32));
            for p in &pose.pts {
                a.extend(p.iter().map(|v| Atom::F(*v)));
            }
            o.list(OUT_POSE, &a);
        }
        for (i, hand) in r.hands.iter().enumerate() {
            let mut a = Vec::with_capacity(3 + 63);
            a.push(Atom::F(i as f32));
            a.push(Atom::F(hand.right as i32 as f32));
            a.push(Atom::F(hand.score));
            for p in &hand.pts {
                a.extend(p.iter().map(|v| Atom::F(*v)));
            }
            o.list(OUT_HANDS, &a);
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        let s = self.sh.serial.load(Ordering::Relaxed);
        if s != self.vserial {
            self.vserial = s;
            self.render();
        }
        Some(View { w: VW as u32, h: self.vh as u32, px: &self.px, serial: self.vserial, bw: 0, bh: 0 })
    }

    fn event(&mut self, ev: &Event) {
        // a click on a stopped box starts the camera
        if matches!(ev.kind, EventKind::Down) && self.worker.is_none() {
            self.start();
        }
    }

    fn save_state(&mut self) -> Option<Vec<Atom>> {
        let w = *self.sh.want.lock().unwrap();
        let b = |x: bool| Atom::F(x as i32 as f32);
        Some(vec![
            b(w.hands),
            b(w.pose),
            b(w.face),
            b(w.blend),
            b(w.gesture),
            Atom::F(w.max_hands as f32),
            Atom::F(w.max_poses as f32),
            Atom::F(w.max_faces as f32),
            b(w.vision),
            b(w.gpu),
            b(self.mirror),
            Atom::F(self.width as f32),
        ])
    }

    fn restore_state(&mut self, s: &[Atom]) {
        let f = |i: usize| s.get(i).and_then(|a| a.f());
        let b = |i: usize, d: bool| f(i).map(|x| x != 0.0).unwrap_or(d);
        let mut w = self.sh.want.lock().unwrap();
        w.hands = b(0, w.hands);
        w.pose = b(1, w.pose);
        w.face = b(2, w.face);
        w.blend = b(3, w.blend);
        w.gesture = b(4, w.gesture);
        w.max_hands = f(5).map(|x| x as i32).unwrap_or(w.max_hands);
        w.max_poses = f(6).map(|x| x as i32).unwrap_or(w.max_poses);
        w.max_faces = f(7).map(|x| x as i32).unwrap_or(w.max_faces);
        w.vision = b(8, w.vision) && cfg!(target_os = "macos");
        w.gpu = b(9, w.gpu);
        drop(w);
        self.mirror = b(10, self.mirror);
        self.width = f(11).map(|x| x as u32).unwrap_or(self.width);
    }
}

impl Drop for MediaPipe {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The cameras ffmpeg can open, to the console.
fn devices(o: &mut Out) {
    let mut c = std::process::Command::new(cam::ffmpeg());
    c.args(["-hide_banner", "-nostdin"]);
    if cfg!(target_os = "macos") {
        c.args(["-f", "avfoundation", "-list_devices", "true", "-i", ""]);
    } else if cfg!(windows) {
        c.args(["-f", "dshow", "-list_devices", "true", "-i", "dummy"]);
    } else {
        c.args(["-f", "v4l2", "-list_devices", "true", "-i", "/dev/video0"]);
    }
    match c.output() {
        Ok(out) => {
            let mut video = !cfg!(target_os = "macos");
            for l in String::from_utf8_lossy(&out.stderr).lines() {
                if l.contains("video devices") {
                    video = true;
                    continue;
                }
                if l.contains("audio devices") {
                    video = false;
                }
                if let (true, Some(i)) = (video, l.find("] ")) {
                    let s = l[i + 2..].trim();
                    if !s.is_empty() && !s.starts_with("Error") && !s.contains("Input/output") {
                        o.post(&format!("mediapipe: camera {}", s));
                    }
                }
            }
        }
        Err(e) => o.error(&format!("mediapipe: can't run ffmpeg ({})", e)),
    }
}

fn put(px: &mut [u32], w: usize, h: usize, x: i32, y: i32, c: u32) {
    if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
        px[y as usize * w + x as usize] = c;
    }
}

fn dot(px: &mut [u32], w: usize, h: usize, x: f32, y: f32, r: i32, c: u32) {
    let (x, y) = (x as i32, y as i32);
    for dy in -r..=r {
        for dx in -r..=r {
            put(px, w, h, x + dx, y + dy, c);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn line(px: &mut [u32], w: usize, h: usize, x0: f32, y0: f32, x1: f32, y1: f32, c: u32) {
    let n = ((x1 - x0).abs().max((y1 - y0).abs()) as i32).clamp(1, 2000);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let (x, y) = ((x0 + (x1 - x0) * t) as i32, (y0 + (y1 - y0) * t) as i32);
        put(px, w, h, x, y, c);
        put(px, w, h, x + 1, y, c);
    }
}

fn ring(px: &mut [u32], w: usize, h: usize, x: f32, y: f32, r: f32, c: u32) {
    for i in 0..64 {
        let a = i as f32 / 64.0 * std::f32::consts::TAU;
        put(px, w, h, (x + r * a.cos()) as i32, (y + r * a.sin()) as i32, c);
    }
}

export!(MediaPipe);
