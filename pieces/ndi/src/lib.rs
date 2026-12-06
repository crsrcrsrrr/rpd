//! NDI for rpd: video and sound over the local network, to and from OBS, vMix, Resolume,
//! TouchDesigner, other computers running rpd...
//!
//! [ndi.send~ name channels]  an NDI source called `name` (default "rpd") carrying the
//!     editor's whole window as video and its signal inlets as sound.
//! [ndi.receive~ source channels]  connects to an NDI source (any part of its name), shows
//!     its picture in the box and plays its sound out of the signal outlets.
//!
//! The NDI runtime (NDI Tools, or the SDK's library) is loaded when a box is made; without it
//! the boxes still make, and say so.  The editor's frames come from rpd: a piece library may
//! export `rpd_piece_frames_wanted` / `rpd_piece_frame` (see below), which rpd calls after
//! drawing the window.

mod sys;

use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use sys::{ndi, Inst};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// An NDI instance handle, moved between threads (NDI's calls are thread-safe).
#[derive(Clone, Copy)]
struct H(Inst);
unsafe impl Send for H {}
unsafe impl Sync for H {}

// ---------------------------------------------------------------- the editor's frames

/// The newest frame of the editor window: 0x00RRGGBB, row by row (the bytes NDI calls BGRX).
struct Frame {
    seq: u64,
    w: usize,
    h: usize,
    px: Arc<Vec<u32>>,
}

/// frame sources rpd offers (bit numbers of `rpd_piece_frames_wanted`)
const EDITOR: u32 = 0;

fn frame() -> &'static (Mutex<Frame>, Condvar) {
    static F: OnceLock<(Mutex<Frame>, Condvar)> = OnceLock::new();
    F.get_or_init(|| (Mutex::new(Frame { seq: 0, w: 0, h: 0, px: Arc::new(vec![]) }), Condvar::new()))
}

/// how many senders want the editor's frames
static WANT_EDITOR: AtomicUsize = AtomicUsize::new(0);

/// rpd asks after drawing: bit `s` set = send me source `s`'s frames.
#[no_mangle]
pub extern "C" fn rpd_piece_frames_wanted() -> u32 {
    if WANT_EDITOR.load(Ordering::Relaxed) > 0 {
        1 << EDITOR
    } else {
        0
    }
}

/// rpd hands over a frame: `w` x `h` pixels 0x00RRGGBB, row by row, valid for the call.
///
/// # Safety
/// `px` must point at `w * h` pixels.
#[no_mangle]
pub unsafe extern "C" fn rpd_piece_frame(source: u32, w: u32, h: u32, px: *const u32) {
    if source != EDITOR || px.is_null() || w == 0 || h == 0 {
        return;
    }
    let (w, h) = (w as usize, h as usize);
    let src = std::slice::from_raw_parts(px, w * h);
    let (m, cv) = frame();
    let mut f = lock(m);
    // reuse the buffer when no sender still holds it
    match Arc::get_mut(&mut f.px) {
        Some(v) if v.len() == w * h => v.copy_from_slice(src),
        _ => f.px = Arc::new(src.to_vec()),
    }
    f.w = w;
    f.h = h;
    f.seq += 1;
    cv.notify_all();
}

// ---------------------------------------------------------------- finding sources

fn sources() -> &'static Mutex<Vec<String>> {
    static S: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(vec![]))
}

/// Keep a list of the network's sources (one thread for every box).
fn start_finder() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    let Ok(n) = ndi() else { return };
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("ndi finder".into())
        .spawn(move || unsafe {
            let f = (n.find_create_v2)(&sys::FindCreate { show_local: true, groups: std::ptr::null(), extra_ips: std::ptr::null() });
            if f.is_null() {
                return;
            }
            loop {
                (n.find_wait_for_sources)(f, 1000);
                let mut k = 0u32;
                let p = (n.find_get_current_sources)(f, &mut k);
                let names = if p.is_null() {
                    vec![]
                } else {
                    std::slice::from_raw_parts(p, k as usize)
                        .iter()
                        .filter(|s| !s.name.is_null())
                        .map(|s| std::ffi::CStr::from_ptr(s.name).to_string_lossy().into_owned())
                        .collect()
                };
                *lock(sources()) = names;
            }
        })
        .ok();
}

/// The source a name stands for: a known source containing it (case ignored), else None.
fn match_source(want: &str) -> Option<String> {
    let w = want.to_lowercase();
    let list = lock(sources());
    list.iter().find(|s| s.to_lowercase() == w).or_else(|| list.iter().find(|s| s.to_lowercase().contains(&w))).cloned()
}

fn post_sources(o: &mut Out, outlet: usize) {
    let list = lock(sources()).clone();
    if list.is_empty() {
        o.post("ndi: no sources found");
    }
    for (i, s) in list.iter().enumerate() {
        o.post(&format!("ndi source {}: {}", i, s));
        o.send(outlet, "source", &[Atom::F(i as f32), Atom::S(s.clone())]);
    }
    o.send(outlet, "sources", &[Atom::F(list.len() as f32)]);
}

/// "192.168.1.20:5961": a sender's address and port, not a name
fn is_address(s: &str) -> bool {
    s.rsplit_once(':').is_some_and(|(h, p)| !h.is_empty() && !h.contains(' ') && !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn words(args: &[Atom]) -> String {
    args.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" ")
}

/// A grey "N" over a square: the manager's thumbnail.
fn ndi_icon(arrow_out: bool) -> Vec<u32> {
    let n = ICON;
    let mut v = vec![0u32; n * n];
    for y in 4..n - 4 {
        for x in 4..n - 4 {
            let edge = x == 4 || y == 4 || x == n - 5 || y == n - 5;
            if edge {
                v[y * n + x] = 0x808080;
            }
        }
    }
    // the N
    for y in 9..n - 9 {
        v[y * n + 9] = 0xffffff;
        v[y * n + 10] = 0xffffff;
        v[y * n + n - 11] = 0xffffff;
        v[y * n + n - 10] = 0xffffff;
        let t = (y - 9) as f32 / (n - 19) as f32;
        let x = 10 + (t * (n - 21) as f32) as usize;
        v[y * n + x] = 0xffffff;
        v[y * n + x + 1] = 0xffffff;
    }
    // a dot on the out (send) or in (receive) side
    let x = if arrow_out { n - 4 } else { 1 };
    for y in n / 2 - 2..n / 2 + 2 {
        for d in 0..3 {
            v[y * n + x + d - 1] = 0xffffff;
        }
    }
    v
}

// ---------------------------------------------------------------- [ndi.send~]

/// audio frames are sent this many samples at a time
const AUDIO_FRAME: usize = 512;

struct SendShared {
    inst: H,
    stop: AtomicBool,
    video: AtomicBool,
    conns: AtomicI32,
    sr: AtomicU32,
}

struct NdiSend {
    name: String,
    ch: usize,
    shared: Option<Arc<SendShared>>,
    audio: Option<mpsc::Sender<Vec<f32>>>,
    threads: Vec<JoinHandle<()>>,
    acc: Vec<f32>,
    fill: usize,
    video: bool,
    last_conns: i32,
    polled: Instant,
    err: Option<String>,
}

impl NdiSend {
    fn open(&mut self) {
        self.close();
        let n = match ndi() {
            Ok(n) => n,
            Err(e) => {
                self.err = Some(e);
                return;
            }
        };
        let name = sys::cstr(&self.name);
        let inst = unsafe { (n.send_create)(&sys::SendCreate { name: name.as_ptr(), groups: std::ptr::null(), clock_video: false, clock_audio: false }) };
        if inst.is_null() {
            self.err = Some(format!("ndi.send~: can't make the source {}", self.name));
            return;
        }
        let sh = Arc::new(SendShared {
            inst: H(inst),
            stop: AtomicBool::new(false),
            video: AtomicBool::new(false),
            conns: AtomicI32::new(0),
            sr: AtomicU32::new(48000),
        });
        // sound: blocks from the DSP thread, sent from here
        let (tx, rx) = mpsc::channel::<Vec<f32>>();
        let (s, ch) = (sh.clone(), self.ch);
        self.threads.push(std::thread::spawn(move || {
            for block in rx {
                if s.stop.load(Ordering::Relaxed) {
                    break;
                }
                let samples = block.len() / ch;
                let a = sys::Audio {
                    sr: s.sr.load(Ordering::Relaxed) as i32,
                    channels: ch as i32,
                    samples: samples as i32,
                    timecode: sys::SYNTH_TIMECODE,
                    data: block.as_ptr() as *mut f32,
                    stride: (samples * 4) as i32,
                    metadata: std::ptr::null(),
                    timestamp: 0,
                };
                unsafe { (n.send_send_audio_v2)(s.inst.0, &a) };
            }
        }));
        // pictures: each new editor frame
        let s = sh.clone();
        self.threads.push(std::thread::spawn(move || {
            let (m, cv) = frame();
            let mut seen = 0u64;
            while !s.stop.load(Ordering::Relaxed) {
                let f = {
                    let g = lock(m);
                    let (g, _) = cv.wait_timeout_while(g, Duration::from_millis(200), |f| f.seq == seen && !s.stop.load(Ordering::Relaxed)).unwrap_or_else(|p| p.into_inner());
                    if g.seq == seen || g.w == 0 {
                        continue;
                    }
                    seen = g.seq;
                    (g.w, g.h, g.px.clone())
                };
                if !s.video.load(Ordering::Relaxed) || s.conns.load(Ordering::Relaxed) == 0 {
                    continue;
                }
                let (w, h, px) = f;
                let v = sys::Video {
                    xres: w as i32,
                    yres: h as i32,
                    fourcc: sys::BGRX,
                    rate_n: 30,
                    rate_d: 1,
                    aspect: w as f32 / h as f32,
                    format: 1,
                    timecode: sys::SYNTH_TIMECODE,
                    data: px.as_ptr() as *mut u8,
                    stride: (w * 4) as i32,
                    metadata: std::ptr::null(),
                    timestamp: 0,
                };
                unsafe { (n.send_send_video_v2)(s.inst.0, &v) };
            }
        }));
        self.audio = Some(tx);
        self.shared = Some(sh);
        self.err = None;
        sh_video(&self.shared, self.video);
    }

    fn close(&mut self) {
        if let Some(s) = &self.shared {
            s.stop.store(true, Ordering::SeqCst);
            frame().1.notify_all();
        }
        self.audio = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        if let (Some(s), Ok(n)) = (self.shared.take(), ndi()) {
            unsafe { (n.send_destroy)(s.inst.0) };
        }
        self.last_conns = -1;
    }

    fn set_video(&mut self, on: bool) {
        if on != self.video {
            if on {
                WANT_EDITOR.fetch_add(1, Ordering::SeqCst);
            } else {
                WANT_EDITOR.fetch_sub(1, Ordering::SeqCst);
            }
            self.video = on;
        }
        sh_video(&self.shared, on);
    }
}

fn sh_video(s: &Option<Arc<SendShared>>, on: bool) {
    if let Some(s) = s {
        s.video.store(on, Ordering::Relaxed);
    }
}

impl Drop for NdiSend {
    fn drop(&mut self) {
        self.set_video(false);
        self.close();
    }
}

impl Piece for NdiSend {
    const NAME: &'static str = "ndi.send~";
    const CATEGORY: &'static str = "multimedia";
    const ABOUT: &'static str = "an NDI source on the network: the editor's whole screen as video, the signal inlets as sound";

    fn icon() -> Option<Vec<u32>> {
        Some(ndi_icon(true))
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut name = String::from("rpd");
        let mut ch = 2usize;
        let mut names = vec![];
        for a in args {
            match a {
                Atom::S(s) => names.push(s.clone()),
                Atom::F(f) => ch = (*f as usize).clamp(1, 16),
            }
        }
        if !names.is_empty() {
            name = names.join(" ");
        }
        let mut s = NdiSend {
            name,
            ch,
            shared: None,
            audio: None,
            threads: vec![],
            acc: vec![0.0; ch * AUDIO_FRAME],
            fill: 0,
            video: false,
            last_conns: -1,
            polled: Instant::now(),
            err: None,
        };
        if cx.live {
            s.set_video(true);
            s.open();
        }
        Ok(s)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: self.ch as u32, outlets: 1, sig_in: self.ch as u32, sig_out: 0, tick: 1 }
    }

    fn msg(&mut self, inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        if inlet != 0 {
            return;
        }
        let f0 = args.first().and_then(|a| a.f());
        match sel {
            "video" | "screen" => self.set_video(f0.map(|v| v != 0.0).unwrap_or(true)),
            "name" if !args.is_empty() => {
                self.name = words(args);
                if self.shared.is_some() || self.err.is_some() {
                    self.open();
                }
            }
            "find" => {
                start_finder();
                post_sources(o, 0)
            }
            "print" => {
                let state = match (&self.shared, &self.err) {
                    (Some(_), _) => format!("sending as \"{}\", {} connection(s), video {}", self.name, self.last_conns.max(0), if self.video { "on" } else { "off" }),
                    (None, Some(e)) => e.clone(),
                    _ => "not running (batch run)".into(),
                };
                o.post(&format!("ndi.send~: {}", state));
            }
            _ => {}
        }
    }

    fn tick(&mut self, o: &mut Out) {
        if let Some(e) = self.err.take() {
            o.error(&format!("ndi.send~: {}", e));
        }
        if self.polled.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.polled = Instant::now();
        if let (Some(s), Ok(n)) = (&self.shared, ndi()) {
            let c = unsafe { (n.send_get_no_connections)(s.inst.0, 0) };
            s.conns.store(c, Ordering::Relaxed);
            if c != self.last_conns {
                self.last_conns = c;
                o.send(0, "connections", &[Atom::F(c as f32)]);
            }
        }
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        if let Some(s) = &self.shared {
            s.sr.store(sr as u32, Ordering::Relaxed);
        }
    }

    fn perform(&mut self, ins: &[f32], _outs: &mut [f32], n: usize, _o: &mut Out) {
        let Some(s) = &self.shared else { return };
        if s.conns.load(Ordering::Relaxed) == 0 {
            self.fill = 0;
            return;
        }
        let mut i = 0;
        while i < n {
            let k = (AUDIO_FRAME - self.fill).min(n - i);
            for c in 0..self.ch {
                let src = &ins[c * n + i..c * n + i + k];
                self.acc[c * AUDIO_FRAME + self.fill..c * AUDIO_FRAME + self.fill + k].copy_from_slice(src);
            }
            self.fill += k;
            i += k;
            if self.fill == AUDIO_FRAME {
                self.fill = 0;
                if let Some(tx) = &self.audio {
                    let _ = tx.send(self.acc.clone());
                }
            }
        }
    }
}

// ---------------------------------------------------------------- [ndi.receive~]

/// the box: 16:9
const BW: u32 = 240;
const BH: u32 = 135;
/// the picture kept for the box is at most this wide
const PIC_W: usize = 480;

struct Ring {
    ch: Vec<VecDeque<f32>>,
    sr: f64,
}

struct Pic {
    seq: u64,
    w: usize,
    h: usize,
    px: Vec<u32>,
    /// the source's size and frame rate
    full: (i32, i32, f32),
}

struct RecvShared {
    inst: H,
    stop: AtomicBool,
    ring: Mutex<Ring>,
    pic: Mutex<Pic>,
    audio_fmt: Mutex<(i32, i32)>,
}

struct NdiRecv {
    ch: usize,
    source: String,
    /// asked for but not found yet
    pending: Option<String>,
    shared: Option<Arc<RecvShared>>,
    thread: Option<JoinHandle<()>>,
    sr: f64,
    pos: f64,
    buffering: bool,
    px: Vec<u32>,
    seen: u64,
    serial: u64,
    finding: Option<Instant>,
    info: (i32, (i32, i32, f32), (i32, i32)),
    polled: Instant,
    err: Option<String>,
    live: bool,
}

const VW: usize = 2 * BW as usize;
const VH: usize = 2 * BH as usize;

impl NdiRecv {
    fn open(&mut self) {
        let n = match ndi() {
            Ok(n) => n,
            Err(e) => {
                self.err = Some(e);
                return;
            }
        };
        start_finder();
        let me = sys::cstr("rpd");
        let inst = unsafe {
            (n.recv_create_v3)(&sys::RecvCreate {
                source: sys::Source { name: std::ptr::null(), url: std::ptr::null() },
                color_format: 0,
                bandwidth: 100,
                allow_fields: false,
                name: me.as_ptr(),
            })
        };
        if inst.is_null() {
            self.err = Some("can't make an NDI receiver".into());
            return;
        }
        let sh = Arc::new(RecvShared {
            inst: H(inst),
            stop: AtomicBool::new(false),
            ring: Mutex::new(Ring { ch: vec![VecDeque::new(); self.ch], sr: 48000.0 }),
            pic: Mutex::new(Pic { seq: 0, w: 0, h: 0, px: vec![], full: (0, 0, 0.0) }),
            audio_fmt: Mutex::new((0, 0)),
        });
        let s = sh.clone();
        let outs = self.ch;
        self.thread = Some(std::thread::spawn(move || unsafe {
            let mut v: sys::Video = std::mem::zeroed();
            let mut a: sys::Audio = std::mem::zeroed();
            while !s.stop.load(Ordering::Relaxed) {
                match (n.recv_capture_v2)(s.inst.0, &mut v, &mut a, std::ptr::null_mut(), 100) {
                    sys::FRAME_VIDEO => {
                        take_video(&s, &v);
                        (n.recv_free_video_v2)(s.inst.0, &v);
                    }
                    sys::FRAME_AUDIO => {
                        take_audio(&s, &a, outs);
                        (n.recv_free_audio_v2)(s.inst.0, &a);
                    }
                    sys::FRAME_ERROR => std::thread::sleep(Duration::from_millis(50)),
                    _ => {}
                }
            }
        }));
        self.shared = Some(sh);
        if !self.source.is_empty() {
            let s = self.source.clone();
            self.connect(&s);
        }
    }

    /// Connect to the source `want` names (now if it's known or a full NDI name, else when
    /// it turns up).
    fn connect(&mut self, want: &str) {
        let name = match match_source(want) {
            Some(n) => n,
            // "HOST (name)" is a full name, "ip:port" an address: NDI finds those by itself
            None if want.contains('(') || is_address(want) => want.to_string(),
            None => {
                self.pending = Some(want.to_string());
                return;
            }
        };
        self.pending = None;
        self.source = name.clone();
        if let (Some(s), Ok(n)) = (&self.shared, ndi()) {
            let c = sys::cstr(&name);
            // an address goes in as the URL (for networks where sources can't be seen)
            let url = if is_address(&name) { c.as_ptr() } else { std::ptr::null() };
            unsafe { (n.recv_connect)(s.inst.0, &sys::Source { name: c.as_ptr(), url }) };
            let mut r = lock(&s.ring);
            r.ch.iter_mut().for_each(|c| c.clear());
            self.buffering = true;
        }
    }

    fn disconnect(&mut self) {
        self.pending = None;
        self.source.clear();
        if let (Some(s), Ok(n)) = (&self.shared, ndi()) {
            unsafe { (n.recv_connect)(s.inst.0, std::ptr::null()) };
            let mut p = lock(&s.pic);
            p.w = 0;
            p.seq += 1;
        }
    }

    /// The box's picture: the source's, fitted in with black bars, or a dark "no signal".
    fn render(&mut self) {
        let Some(s) = &self.shared else {
            if self.px.is_empty() {
                self.px = vec![0x181818; VW * VH];
                self.serial += 1;
            }
            return;
        };
        let p = lock(&s.pic);
        if p.seq == self.seen && !self.px.is_empty() {
            return;
        }
        self.seen = p.seq;
        self.serial += 1;
        self.px.clear();
        self.px.resize(VW * VH, 0);
        if p.w == 0 {
            for y in 0..VH {
                for x in 0..VW {
                    // "no signal": grey stripes
                    self.px[y * VW + x] = if (x + y) / 12 % 2 == 0 { 0x202020 } else { 0x181818 };
                }
            }
            return;
        }
        let k = (VW as f32 / p.w as f32).min(VH as f32 / p.h as f32);
        let (dw, dh) = (((p.w as f32 * k) as usize).max(1), ((p.h as f32 * k) as usize).max(1));
        let (ox, oy) = ((VW - dw.min(VW)) / 2, (VH - dh.min(VH)) / 2);
        for y in 0..dh.min(VH) {
            let sy = (y * p.h / dh).min(p.h - 1);
            for x in 0..dw.min(VW) {
                let sx = (x * p.w / dw).min(p.w - 1);
                self.px[(oy + y) * VW + ox + x] = p.px[sy * p.w + sx];
            }
        }
    }

    fn close(&mut self) {
        if let Some(s) = &self.shared {
            s.stop.store(true, Ordering::SeqCst);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if let (Some(s), Ok(n)) = (self.shared.take(), ndi()) {
            unsafe { (n.recv_destroy)(s.inst.0) };
        }
    }
}

/// A received picture, made small for the box (0x00RRGGBB).
fn take_video(s: &RecvShared, v: &sys::Video) {
    if v.data.is_null() || v.xres <= 0 || v.yres <= 0 {
        return;
    }
    let (w, h) = (v.xres as usize, v.yres as usize);
    let step = w.div_ceil(PIC_W).max(1);
    let (pw, ph) = (w / step, h / step);
    let rgb = matches!(v.fourcc, sys::RGBX | sys::RGBA);
    if !rgb && !matches!(v.fourcc, sys::BGRX | sys::BGRA) {
        return;
    }
    let stride = if v.stride > 0 { v.stride as usize } else { w * 4 };
    let mut px = Vec::with_capacity(pw * ph);
    unsafe {
        for y in 0..ph {
            let row = v.data.add(y * step * stride);
            for x in 0..pw {
                let p = row.add(x * step * 4);
                let (b, g, r) = if rgb { (*p.add(2), *p.add(1), *p) } else { (*p, *p.add(1), *p.add(2)) };
                px.push((r as u32) << 16 | (g as u32) << 8 | b as u32);
            }
        }
    }
    let fps = if v.rate_d > 0 { v.rate_n as f32 / v.rate_d as f32 } else { 0.0 };
    let mut p = lock(&s.pic);
    p.w = pw;
    p.h = ph;
    p.px = px;
    p.full = (v.xres, v.yres, fps);
    p.seq += 1;
}

/// Received sound into the outlets' buffers (a mono source plays on all of them).
fn take_audio(s: &RecvShared, a: &sys::Audio, outs: usize) {
    if a.data.is_null() || a.samples <= 0 || a.channels <= 0 {
        return;
    }
    let (n, src_ch) = (a.samples as usize, a.channels as usize);
    let stride = if a.stride > 0 { a.stride as usize / 4 } else { n };
    *lock(&s.audio_fmt) = (a.sr, a.channels);
    let mut r = lock(&s.ring);
    r.sr = a.sr as f64;
    let most = a.sr.max(8000) as usize; // keep at most a second
    for c in 0..outs {
        let from = if c < src_ch {
            Some(c)
        } else if src_ch == 1 {
            Some(0)
        } else {
            None
        };
        let q = &mut r.ch[c];
        match from {
            Some(k) => q.extend(unsafe { std::slice::from_raw_parts(a.data.add(k * stride), n) }),
            None => q.extend(std::iter::repeat(0.0).take(n)),
        }
        while q.len() > most {
            q.pop_front();
        }
    }
}

impl Drop for NdiRecv {
    fn drop(&mut self) {
        self.close();
    }
}

impl Piece for NdiRecv {
    const NAME: &'static str = "ndi.receive~";
    const CATEGORY: &'static str = "multimedia";
    const ABOUT: &'static str = "receives an NDI source from the network: its picture in the box, its sound out of the signal outlets";

    fn icon() -> Option<Vec<u32>> {
        Some(ndi_icon(false))
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut ch = 2usize;
        let mut names = vec![];
        for a in args {
            match a {
                Atom::S(s) => names.push(s.clone()),
                Atom::F(f) => ch = (*f as usize).clamp(1, 16),
            }
        }
        let mut r = NdiRecv {
            ch,
            source: names.join(" "),
            pending: None,
            shared: None,
            thread: None,
            sr: if cx.sr > 0.0 { cx.sr } else { 48000.0 },
            pos: 0.0,
            buffering: true,
            px: vec![],
            seen: u64::MAX,
            serial: 0,
            finding: None,
            info: (-1, (0, 0, 0.0), (0, 0)),
            polled: Instant::now(),
            err: None,
            live: cx.live,
        };
        if cx.live {
            r.open();
        }
        Ok(r)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: self.ch as u32 + 1, sig_in: 0, sig_out: self.ch as u32, tick: 1 }
    }

    fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let out = self.ch;
        match sel {
            "connect" | "symbol" if !args.is_empty() => {
                let w = words(args);
                if self.live {
                    self.connect(&w);
                    if let Some(p) = &self.pending {
                        o.post(&format!("ndi.receive~: waiting for a source called {}", p));
                    }
                } else {
                    self.source = w;
                }
            }
            // a number: the source with that index in `find`'s list
            "float" => {
                let i = args.first().and_then(|a| a.f()).unwrap_or(0.0) as usize;
                let name = lock(sources()).get(i).cloned();
                match name {
                    Some(n) => self.connect(&n),
                    None => o.error(&format!("ndi.receive~: no source {} (send find)", i)),
                }
            }
            "disconnect" | "stop" => self.disconnect(),
            "find" => {
                start_finder();
                // the first search takes a moment
                if lock(sources()).is_empty() {
                    self.finding = Some(Instant::now());
                } else {
                    post_sources(o, out);
                }
            }
            "print" => {
                let state = if let Some(e) = &self.err {
                    e.clone()
                } else if self.source.is_empty() {
                    "not connected".into()
                } else {
                    let (_, (w, h, fps), (sr, ch)) = self.info;
                    format!("{} -- video {}x{} {:.2} fps, sound {} Hz {} ch", self.source, w, h, fps, sr, ch)
                };
                o.post(&format!("ndi.receive~: {}", state));
            }
            _ => {}
        }
    }

    fn tick(&mut self, o: &mut Out) {
        let out = self.ch;
        if let Some(e) = self.err.take() {
            o.error(&format!("ndi.receive~: {}", e));
        }
        if self.finding.is_some_and(|t| t.elapsed() > Duration::from_millis(1500) || !lock(sources()).is_empty()) {
            self.finding = None;
            post_sources(o, out);
        }
        if self.polled.elapsed() < Duration::from_millis(300) {
            return;
        }
        self.polled = Instant::now();
        if let Some(p) = self.pending.clone() {
            if match_source(&p).is_some() {
                self.connect(&p);
            }
        }
        let (Some(s), Ok(n)) = (&self.shared, ndi()) else { return };
        let c = unsafe { (n.recv_get_no_connections)(s.inst.0) }.min(1);
        let full = lock(&s.pic).full;
        let fmt = *lock(&s.audio_fmt);
        if c != self.info.0 {
            o.send(out, "connected", &[Atom::F(c as f32)]);
        }
        if full != self.info.1 && full.0 > 0 {
            o.send(out, "video", &[Atom::F(full.0 as f32), Atom::F(full.1 as f32), Atom::F(full.2)]);
        }
        if fmt != self.info.2 && fmt.0 > 0 {
            o.send(out, "audio", &[Atom::F(fmt.0 as f32), Atom::F(fmt.1 as f32)]);
        }
        self.info = (c, full, fmt);
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        self.sr = sr;
    }

    fn perform(&mut self, _ins: &[f32], outs: &mut [f32], n: usize, _o: &mut Out) {
        outs.iter_mut().for_each(|v| *v = 0.0);
        let Some(s) = &self.shared else { return };
        let Ok(mut r) = s.ring.try_lock() else { return };
        let ratio = r.sr / self.sr;
        let have = r.ch.first().map(|q| q.len()).unwrap_or(0);
        let need = (n as f64 * ratio + self.pos).ceil() as usize + 2;
        // keep about 40 ms in hand: wait for it to fill, drop what piles up beyond
        let target = ((r.sr * 0.04) as usize).max(need * 2);
        if self.buffering {
            if have < target {
                return;
            }
            self.buffering = false;
        }
        if have < need {
            self.buffering = true;
            return;
        }
        if have > target * 4 {
            let drop = have - target;
            r.ch.iter_mut().for_each(|q| {
                q.drain(..drop.min(q.len()));
            });
        }
        let mut pos = self.pos;
        for i in 0..n {
            let k = pos as usize;
            let f = (pos - k as f64) as f32;
            for (c, q) in r.ch.iter().enumerate() {
                let a = q.get(k).copied().unwrap_or(0.0);
                let b = q.get(k + 1).copied().unwrap_or(a);
                outs[c * n + i] = a + (b - a) * f;
            }
            pos += ratio;
        }
        let used = pos as usize;
        r.ch.iter_mut().for_each(|q| {
            q.drain(..used.min(q.len()));
        });
        self.pos = pos - used as f64;
    }

    fn view(&mut self) -> Option<View<'_>> {
        self.render();
        Some(View { w: VW as u32, h: VH as u32, px: &self.px, serial: self.serial, bw: BW, bh: BH })
    }

    fn event(&mut self, ev: &Event) {
        // a click with nothing connected: look for sources
        if matches!(ev.kind, EventKind::Down) && self.source.is_empty() && self.live {
            start_finder();
            self.finding = Some(Instant::now());
        }
    }

    fn save_state(&mut self) -> Option<Vec<Atom>> {
        (!self.source.is_empty()).then(|| vec![Atom::S(self.source.clone())])
    }

    fn restore_state(&mut self, state: &[Atom]) {
        if !state.is_empty() {
            let w = words(state);
            if self.live {
                self.connect(&w);
            } else {
                self.source = w;
            }
        }
    }
}

#[cfg(not(feature = "model-only"))]
rpd_piece::export!(NdiSend, NdiRecv);
