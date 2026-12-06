//! [browser~ <url> <width> <height>]: a web page in an rpd box (an rpd piece).
//!
//! The page runs in rpd-cef (pieces/cefhost: CEF off-screen, shipped with the piece on
//! Linux and macOS), else in a headless Chromium / Chrome / Edge / Brave (found on the PATH
//! or in the usual install places; RPD_BROWSER overrides), and is drawn as the box; in run mode
//! the box takes the mouse, and the keys after a click on it.
//!
//! Inlets:  1 signal L + messages, 2 signal R, 3 MIDI bytes (like [midiout]; a list = one
//!          MIDI message).  The signals are the page's microphone (getUserMedia).
//! Outlets: 1 signal L, 2 signal R (the page's sound: Web Audio, <audio>, <video>),
//!          3 messages, 4 MIDI bytes (like [midiin]: what the page sends to Web MIDI).
//!
//! Messages: url / open <url>, reload, back, forward, size <w> <h>, js <code>; anything
//! else goes to the page: `window.rpd.on((...args) => ...)` (or rpd.onmessage, or the
//! window's 'rpd' event); the page sends with `rpd.send(...)`.  Out of the message outlet
//! also come `url <url>`, `title ...` and `loaded`.  The page's Web MIDI shows one input
//! and one output, both called "rpd".

mod cdp;
mod cef;

use cdp::{Cmd, Ev, Frame, Shared};
use rpd_piece::{Atom, Bar, Event, EventKind, NewCtx, Out, Piece, Shape, Ui, View};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

const DARK: u32 = 0x101010;
/// frames of page audio buffered before playing starts
const PRIME: usize = 2048;

pub struct Browser {
    /// the patch's folder: pages named relative to it
    dir: std::path::PathBuf,
    url: String,
    w: u32,
    h: u32,
    sr: f64,
    live: bool,
    tx: Option<Sender<Cmd>>,
    rx: Option<Receiver<Ev>>,
    sh: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// page audio, a stream per audio context (mixed), stereo interleaved
    audio: Vec<Stream>,
    mic: bool,
    mic_buf: Vec<f32>,
    /// MIDI bytes from the inlet, until a message is whole
    midi: Vec<u8>,
    px: Vec<u32>,
    pw: u32,
    ph: u32,
    serial: u64,
    buttons: u32,
    /// requests for the editor (menus, clipboard), and the link the menu was opened on
    ui: VecDeque<Ui>,
    link: String,
    /// for the navigation bar
    can_back: bool,
    can_forward: bool,
    loading: bool,
    /// shown elsewhere (the split pane) at this size instead of the box's
    vp: Option<(u32, u32)>,
}

struct Stream {
    id: u32,
    q: VecDeque<f32>,
    primed: bool,
    /// frames to gather before playing: grows by PRIME after each underrun, up to 4 x PRIME
    cushion: usize,
    /// the page stopped this stream: running dry then isn't an underrun
    ended: bool,
}

impl Browser {
    fn stream(&mut self, id: u32) -> &mut Stream {
        match self.audio.iter().position(|s| s.id == id) {
            Some(i) => &mut self.audio[i],
            None => {
                self.audio.push(Stream { id, q: VecDeque::new(), primed: false, cushion: PRIME, ended: false });
                self.audio.last_mut().unwrap()
            }
        }
    }

    fn start(&mut self) {
        let (tx, crx) = channel();
        let (etx, rx) = channel();
        let sh = self.sh.clone();
        let (url, w, h, sr) = (self.url.clone(), self.w, self.h, self.sr);
        // natively through rpd-cef when it's installed, else headless Chromium
        self.thread = Some(match cef::find() {
            Some(exe) => std::thread::spawn(move || cef::run(exe, url, w, h, sr, sh, crx, etx)),
            None => std::thread::spawn(move || cdp::run(url, w, h, sr, sh, crx, etx)),
        });
        self.tx = Some(tx);
        self.rx = Some(rx);
    }

    /// End the browser: its session quits it on Stop (or when the channel closes), on its
    /// own thread, so deleting the box never waits.  rpd exiting ends any still running
    /// (cdp::end_all), and on Linux so does rpd dying.
    fn stop(&mut self) {
        if let Some(t) = self.tx.take() {
            let _ = t.send(Cmd::Stop);
        }
        self.rx = None;
        self.thread = None;
    }

    /// The size the page is laid out at: the pane's while shown there, else the box's.
    fn target(&self) -> (u32, u32) {
        self.vp.unwrap_or((self.w, self.h))
    }

    fn resize(&mut self, w: u32, h: u32) {
        let old = self.target();
        self.w = w;
        self.h = h;
        if self.target() != old {
            let (tw, th) = self.target();
            self.cmd(Cmd::Size(tw, th));
        }
    }

    fn cmd(&self, c: Cmd) {
        if let Some(t) = &self.tx {
            let _ = t.send(c);
        }
    }

    fn input(&self, method: &'static str, p: Value) {
        self.cmd(Cmd::Input(method, p))
    }

    fn midi_byte(&mut self, b: u8, out: &mut Out) {
        let _ = out;
        if b >= 0xf8 {
            return self.cmd(Cmd::Call("__rpdMidi", json!([b])));
        }
        if b >= 0x80 && b != 0xf7 {
            self.midi.clear();
        }
        if self.midi.is_empty() && b < 0x80 {
            return; // running status isn't kept
        }
        self.midi.push(b);
        let s = self.midi[0];
        let whole = match s {
            0xf0 => b == 0xf7,
            0xc0..=0xdf | 0xf1 | 0xf3 => self.midi.len() == 2,
            0xf6 => true,
            _ => self.midi.len() == 3,
        };
        if whole {
            let m = std::mem::take(&mut self.midi);
            self.cmd(Cmd::Call("__rpdMidi", json!(m)));
            // running status: keep the status byte for the next data bytes
            if s < 0xf0 {
                self.midi.push(s);
            }
        }
    }
}

/// A page named relative to the patch's folder (demo.html, pages/x.html) as a file:// URL;
/// anything else as given.
fn local(dir: &std::path::Path, t: &str) -> String {
    let has_scheme = t.split_once(':').is_some_and(|(s, _)| s.len() > 1 && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)));
    if !has_scheme && !t.starts_with('/') && !t.is_empty() {
        let p = dir.join(t);
        if p.is_file() {
            let p = p.canonicalize().unwrap_or(p);
            let p = p.to_string_lossy().replace('\\', "/");
            let p = p.strip_prefix("//?/").unwrap_or(&p).to_string(); // (Windows' long-path prefix)
            return format!("file://{}{}", if p.starts_with('/') { "" } else { "/" }, p);
        }
    }
    t.to_string()
}

/// What was typed in the address field as a URL: as is with a scheme (or about:, data:),
/// a path for a file, https:// for something that looks like a host, else a web search.
fn address(t: &str) -> String {
    let t = t.trim();
    if t.is_empty() {
        return String::new();
    }
    let has_scheme = t.split_once(':').is_some_and(|(s, rest)| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) && (rest.starts_with("//") || matches!(s, "about" | "data" | "javascript" | "blob")));
    if has_scheme {
        t.to_string()
    } else if t.starts_with('/') {
        format!("file://{}", t)
    } else if !t.contains(char::is_whitespace) && (t.contains('.') || t.starts_with("localhost")) {
        format!("https://{}", t)
    } else {
        let q: String = t
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
                b' ' => "+".into(),
                _ => format!("%{:02X}", b),
            })
            .collect();
        format!("https://duckduckgo.com/?q={}", q)
    }
}

fn atom_json(a: &Atom) -> Value {
    match a {
        Atom::F(f) => json!(f),
        Atom::S(s) => json!(s),
    }
}

fn json_atom(v: &Value) -> Atom {
    match v {
        Value::Number(n) => Atom::F(n.as_f64().unwrap_or(0.0) as f32),
        Value::String(s) => Atom::S(s.clone()),
        Value::Bool(b) => Atom::F(*b as u8 as f32),
        v => Atom::S(v.to_string()),
    }
}

fn mods(m: u32) -> u32 {
    // rpd: shift 1, ctrl 2, alt 4, meta 8 -> DevTools: alt 1, ctrl 2, meta 4, shift 8
    (m & 4 != 0) as u32 | ((m & 2 != 0) as u32) << 1 | ((m & 8 != 0) as u32) << 2 | ((m & 1 != 0) as u32) << 3
}

/// A named key as (key, code, Windows key code, text).
fn key(name: &str) -> Option<(String, String, u32, &'static str)> {
    let k = |key: &str, code: &str, vk: u32, t: &'static str| Some((key.to_string(), code.to_string(), vk, t));
    match name {
        "Return" | "Keypad Enter" => k("Enter", "Enter", 13, "\r"),
        "Backspace" => k("Backspace", "Backspace", 8, ""),
        "Tab" => k("Tab", "Tab", 9, ""),
        "Escape" => k("Escape", "Escape", 27, ""),
        "Delete" => k("Delete", "Delete", 46, ""),
        "Left" => k("ArrowLeft", "ArrowLeft", 37, ""),
        "Up" => k("ArrowUp", "ArrowUp", 38, ""),
        "Right" => k("ArrowRight", "ArrowRight", 39, ""),
        "Down" => k("ArrowDown", "ArrowDown", 40, ""),
        "Home" => k("Home", "Home", 36, ""),
        "End" => k("End", "End", 35, ""),
        "PageUp" => k("PageUp", "PageUp", 33, ""),
        "PageDown" => k("PageDown", "PageDown", 34, ""),
        "Space" => k(" ", "Space", 32, ""),
        n if n.len() >= 2 && n.starts_with('F') && n[1..].parse::<u32>().is_ok_and(|f| (1..=12).contains(&f)) => {
            let f: u32 = n[1..].parse().unwrap();
            k(n, n, 111 + f, "")
        }
        n if n.len() == 1 && n.as_bytes()[0].is_ascii_alphabetic() => {
            let c = n.to_ascii_lowercase();
            let code = format!("Key{}", n.to_ascii_uppercase());
            Some((c, code, n.to_ascii_uppercase().as_bytes()[0] as u32, ""))
        }
        n if n.len() == 1 && n.as_bytes()[0].is_ascii_digit() => {
            let code = format!("Digit{}", n);
            Some((n.to_string(), code, n.as_bytes()[0] as u32, ""))
        }
        _ => None,
    }
}

impl Piece for Browser {
    const NAME: &'static str = "browser~";
    const CATEGORY: &'static str = "multimedia";
    const ABOUT: &'static str = "a web page in a box: its audio, mic, messages and Web MIDI";

    /// A globe: a ring, its equator and two meridians.
    fn icon() -> Option<Vec<u32>> {
        let n = rpd_piece::ICON;
        let c = (n as f32 - 1.0) / 2.0;
        let r = c - 1.5;
        let mut v = vec![0u32; n * n];
        for y in 0..n {
            for x in 0..n {
                let (dx, dy) = (x as f32 - c, y as f32 - c);
                let d = (dx * dx + dy * dy).sqrt();
                if d > r + 0.8 {
                    continue;
                }
                let ring = (d - r).abs() < 1.0;
                let equator = dy.abs() < 0.6 || ((dy.abs() - r * 0.5).abs() < 0.6);
                // meridians: ellipses of half width r/2 and the vertical axis
                let ex = r * 0.5 * (1.0 - (dy / r).powi(2)).max(0.0).sqrt();
                let meridian = dx.abs() < 0.6 || (dx.abs() - ex).abs() < 0.7;
                v[y * n + x] = if ring || equator || meridian { 0xe0e0e0 } else { 0x303030 };
            }
        }
        Some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let url = local(&cx.dir, args.iter().find_map(|a| a.s()).unwrap_or("about:blank"));
        let mut nums = args.iter().filter_map(|a| a.f());
        let w = nums.next().unwrap_or(480.0).clamp(16.0, 4096.0) as u32;
        let h = nums.next().unwrap_or(320.0).clamp(16.0, 4096.0) as u32;
        let mut b = Browser {
            dir: cx.dir.clone(),
            url,
            w,
            h,
            sr: if cx.sr > 0.0 { cx.sr } else { 48000.0 },
            live: cx.live,
            tx: None,
            rx: None,
            sh: Arc::new(Shared { frame: Mutex::new(Frame { w: 0, h: 0, px: vec![], serial: 0 }), alive: AtomicBool::new(true), serial: AtomicU64::new(0) }),
            thread: None,
            audio: vec![],
            mic: false,
            mic_buf: vec![],
            midi: vec![],
            px: vec![DARK; (w * h) as usize],
            pw: w,
            ph: h,
            serial: 0,
            buttons: 0,
            ui: VecDeque::new(),
            link: String::new(),
            can_back: false,
            can_forward: false,
            loading: false,
            vp: None,
        };
        if b.live {
            b.start();
        }
        Ok(b)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 3, outlets: 4, sig_in: 2, sig_out: 2, tick: 1 }
    }

    fn msg(&mut self, inlet: usize, sel: &str, args: &[Atom], out: &mut Out) {
        if inlet == 2 {
            match sel {
                "float" | "list" => {
                    for a in args {
                        if let Some(f) = a.f() {
                            self.midi_byte(f.clamp(0.0, 255.0) as u8, out);
                        }
                    }
                    if sel == "list" && !self.midi.is_empty() && self.midi[0] < 0xf0 {
                        self.midi.clear();
                    }
                }
                _ => out.error(&format!("browser~: no method for '{}' on the MIDI inlet", sel)),
            }
            return;
        }
        if inlet != 0 {
            return;
        }
        let text = |a: &[Atom]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ");
        match sel {
            "url" | "open" if !args.is_empty() => {
                self.url = local(&self.dir, &text(args));
                self.cmd(Cmd::Go(self.url.clone()));
            }
            "reload" => self.cmd(Cmd::Reload),
            "back" => self.cmd(Cmd::Back),
            "forward" => self.cmd(Cmd::Forward),
            "js" => self.cmd(Cmd::Eval(text(args))),
            "size" if args.len() >= 2 => {
                let w = args[0].f().unwrap_or(self.w as f32).clamp(16.0, 4096.0) as u32;
                let h = args[1].f().unwrap_or(self.h as f32).clamp(16.0, 4096.0) as u32;
                self.resize(w, h);
            }
            _ => {
                let mut a: Vec<Value> = vec![];
                if !matches!(sel, "float" | "list") {
                    a.push(json!(sel));
                }
                a.extend(args.iter().map(atom_json));
                self.cmd(Cmd::Call("__rpdMsg", Value::Array(a)));
            }
        }
    }

    fn tick(&mut self, out: &mut Out) {
        let Some(rx) = &self.rx else { return };
        let evs: Vec<Ev> = rx.try_iter().collect();
        for e in evs {
            match e {
                Ev::Audio(c, f) => {
                    let s = self.stream(c);
                    s.ended = false;
                    s.q.extend(f)
                }
                Ev::Silence(c, n) => self.stream(c).q.extend(std::iter::repeat_n(0.0, 2 * n)),
                Ev::AudioEnd(c) => self.stream(c).ended = true,
                Ev::Msg(a) => {
                    let atoms: Vec<Atom> = a.iter().map(json_atom).collect();
                    match atoms.first() {
                        Some(Atom::S(s)) => out.send(2, &s.clone(), &atoms[1..]),
                        Some(_) if atoms.len() == 1 => out.send(2, "float", &atoms),
                        Some(_) => out.send(2, "list", &atoms),
                        None => out.send(2, "bang", &[]),
                    }
                }
                Ev::Midi(b) => {
                    for x in b {
                        out.float(3, x as f32);
                    }
                }
                Ev::Mic => self.mic = true,
                Ev::Menu(x, y, link, sel, edit) => {
                    let mut items: Vec<&str> = vec![];
                    if !link.is_empty() {
                        items.extend(["Open link", "Copy link"]);
                    }
                    if edit {
                        items.extend(["Cut", "Copy", "Paste", "Select all"]);
                    } else if sel {
                        items.push("Copy");
                    }
                    items.extend(["Back", "Forward", "Reload", "Copy page address"]);
                    self.link = link;
                    self.ui.push_back(Ui::Menu { x, y, items: items.into_iter().map(String::from).collect() });
                }
                Ev::Clip(t) => self.ui.push_back(Ui::SetClipboard(t)),
                Ev::Url(u) => {
                    // a new document: its audio contexts start again
                    self.audio.clear();
                    self.url = u.clone();
                    out.send(2, "url", &[Atom::S(u)])
                }
                Ev::Title(t) => {
                    let a: Vec<Atom> = t.split_whitespace().map(|w| Atom::S(w.to_string())).collect();
                    out.send(2, "title", &a);
                }
                Ev::Loaded => out.send(2, "loaded", &[]),
                Ev::History(b, f) => {
                    self.can_back = b;
                    self.can_forward = f;
                }
                Ev::Loading(l) => self.loading = l,
                Ev::Error(e) => out.error(&format!("browser~: {}", e)),
            }
        }
        // the page's clock and rpd's drift apart: keep at most a quarter second
        for s in &mut self.audio {
            let max = (self.sr as usize / 4).max(s.cushion * 3) * 2;
            if s.q.len() > max {
                let extra = s.q.len() - s.cushion * 2;
                s.q.drain(..extra & !1);
            }
        }
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        if sr > 0.0 && (sr - self.sr).abs() > 0.5 {
            self.sr = sr;
            if self.live {
                // contexts are made at rpd's rate: reload so the page picks up the new one
                self.stop();
                self.audio.clear();
                self.sh = Arc::new(Shared { frame: Mutex::new(Frame { w: 0, h: 0, px: vec![], serial: 0 }), alive: AtomicBool::new(true), serial: AtomicU64::new(0) });
                self.start();
            }
        }
    }

    fn perform(&mut self, ins: &[f32], outs: &mut [f32], n: usize, _out: &mut Out) {
        let (l, r) = outs.split_at_mut(n);
        l.fill(0.0);
        r.fill(0.0);
        for s in &mut self.audio {
            if !s.primed && s.q.len() >= s.cushion * 2 {
                s.primed = true;
            }
            if !s.primed {
                continue;
            }
            for i in 0..n {
                if s.q.len() < 2 {
                    // ran dry: wait for a new cushion
                    s.primed = false;
                    if !s.ended {
                        s.cushion = (s.cushion + PRIME).min(PRIME * 4);
                    }
                    break;
                }
                l[i] += s.q.pop_front().unwrap();
                r[i] += s.q.pop_front().unwrap();
            }
        }
        if self.mic && ins.len() >= 2 * n {
            for i in 0..n {
                self.mic_buf.push(ins[i]);
                self.mic_buf.push(ins[n + i]);
            }
            if self.mic_buf.len() >= 2048 {
                let bytes: Vec<u8> = self.mic_buf.drain(..).flat_map(|f| f.to_le_bytes()).collect();
                self.cmd(Cmd::Call("__rpdIn", json!(cdp::b64_encode(&bytes))));
            }
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        if self.live {
            let f = self.sh.frame.lock().unwrap();
            if f.serial != self.serial && f.w > 0 && f.px.len() == (f.w * f.h) as usize {
                self.serial = f.serial;
                self.px.clone_from(&f.px);
                self.pw = f.w;
                self.ph = f.h;
            }
        }
        // shown at the target size; a frame of another size (mid-resize, until the page's
        // next frame) is never stretched: it keeps its pixels, cropped or padded
        let (tw, th) = self.target();
        if self.pw != tw || self.ph != th {
            let (sw, sh) = (self.pw as usize, self.ph as usize);
            let (w, h) = (tw as usize, th as usize);
            let src = std::mem::take(&mut self.px);
            let ok = src.len() >= sw * sh;
            self.px = (0..w * h).map(|i| if ok && i / w < sh && i % w < sw { src[(i / w) * sw + i % w] } else { DARK }).collect();
            self.pw = tw;
            self.ph = th;
        }
        Some(View { w: tw, h: th, px: &self.px, serial: self.serial ^ ((tw as u64) << 40) ^ ((th as u64) << 52), bw: self.w, bh: self.h })
    }

    fn bar(&mut self) -> Option<Bar> {
        Some(Bar { text: self.url.clone(), back: self.can_back, forward: self.can_forward, loading: self.loading })
    }

    fn ui(&mut self) -> Option<Ui> {
        self.ui.pop_front()
    }

    fn event(&mut self, ev: &Event) {
        let m = mods(ev.mods);
        let btn = |b: u32| match b {
            2 => "middle",
            3 => "right",
            _ => "left",
        };
        let bit = |b: u32| match b {
            2 => 4,
            3 => 2,
            _ => 1,
        };
        match ev.kind {
            EventKind::Move => self.input(
                "Input.dispatchMouseEvent",
                json!({ "type": "mouseMoved", "x": ev.x, "y": ev.y, "modifiers": m, "buttons": self.buttons,
                        "button": if self.buttons & 1 != 0 { "left" } else { "none" } }),
            ),
            EventKind::Down => {
                self.buttons |= bit(ev.button);
                self.input(
                    "Input.dispatchMouseEvent",
                    json!({ "type": "mousePressed", "x": ev.x, "y": ev.y, "modifiers": m, "button": btn(ev.button), "buttons": self.buttons, "clickCount": 1 }),
                )
            }
            EventKind::Up => {
                self.buttons &= !bit(ev.button);
                self.input(
                    "Input.dispatchMouseEvent",
                    json!({ "type": "mouseReleased", "x": ev.x, "y": ev.y, "modifiers": m, "button": btn(ev.button), "buttons": self.buttons, "clickCount": 1 }),
                )
            }
            EventKind::Wheel => self.input(
                "Input.dispatchMouseEvent",
                json!({ "type": "mouseWheel", "x": ev.x, "y": ev.y, "modifiers": m, "deltaX": ev.dx * 60.0, "deltaY": ev.dy * 60.0 }),
            ),
            EventKind::Text => {
                for c in ev.text.chars() {
                    let t = c.to_string();
                    self.input("Input.dispatchKeyEvent", json!({ "type": "keyDown", "key": t, "text": t, "unmodifiedText": t, "modifiers": m & !8 }));
                    self.input("Input.dispatchKeyEvent", json!({ "type": "keyUp", "key": t, "modifiers": m & !8 }));
                }
            }
            EventKind::KeyDown | EventKind::KeyUp => {
                let Some((k, code, vk, text)) = key(ev.text) else { return };
                // plain characters arrive as Text; here only named keys and shortcuts
                let shortcut = m & (1 | 2 | 4) != 0;
                if k.chars().count() == 1 && !shortcut {
                    return;
                }
                let down = ev.kind == EventKind::KeyDown;
                let mut p = json!({ "type": if down { if text.is_empty() { "rawKeyDown" } else { "keyDown" } } else { "keyUp" },
                                    "key": k, "code": code, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk, "modifiers": m });
                if down && !text.is_empty() {
                    p["text"] = json!(text);
                    p["unmodifiedText"] = json!(text);
                }
                // Ctrl/Cmd+A/C/V/X/Z: the editing command too (headless has no menus)
                if down && m & (2 | 4) != 0 {
                    let cmd = match k.as_str() {
                        "a" => Some("selectAll"),
                        "c" => Some("copy"),
                        "v" => Some("paste"),
                        "x" => Some("cut"),
                        "z" => Some(if m & 8 != 0 { "redo" } else { "undo" }),
                        _ => None,
                    };
                    if let Some(c) = cmd {
                        p["commands"] = json!([c]);
                    }
                }
                self.input("Input.dispatchKeyEvent", p);
            }
            EventKind::Focus => {}
            EventKind::Viewport => {
                let old = self.target();
                self.vp = (ev.x >= 16.0 && ev.y >= 16.0).then(|| (ev.x.min(4096.0) as u32, ev.y.min(4096.0) as u32));
                if self.target() != old {
                    let (tw, th) = self.target();
                    self.cmd(Cmd::Size(tw, th));
                }
            }
            EventKind::Resize => self.resize(ev.x.clamp(16.0, 4096.0) as u32, ev.y.clamp(16.0, 4096.0) as u32),
            EventKind::Nav => match ev.text {
                "back" => self.cmd(Cmd::Back),
                "forward" => self.cmd(Cmd::Forward),
                "reload" => self.cmd(Cmd::Reload),
                "stop" => self.cmd(Cmd::StopLoading),
                t => {
                    if let Some(a) = t.strip_prefix("go ") {
                        let u = if self.dir.join(a.trim()).is_file() { local(&self.dir, a.trim()) } else { address(a) };
                        if !u.is_empty() {
                            self.url = u.clone();
                            self.cmd(Cmd::Go(u));
                        }
                    }
                }
            },
            EventKind::Paste => {
                if !ev.text.is_empty() {
                    self.input("Input.insertText", json!({ "text": ev.text }));
                }
            }
            EventKind::MenuPick => {
                let edit = |b: &Browser, k: &str, code: &str, vk: u32, c: &str| {
                    for t in ["rawKeyDown", "keyUp"] {
                        let mut p = json!({ "type": t, "key": k, "code": code, "windowsVirtualKeyCode": vk, "modifiers": 2 });
                        if t == "rawKeyDown" {
                            p["commands"] = json!([c]);
                        }
                        b.input("Input.dispatchKeyEvent", p);
                    }
                };
                match ev.text {
                    "Open link" if !self.link.is_empty() => self.cmd(Cmd::Go(self.link.clone())),
                    "Copy link" => self.ui.push_back(Ui::SetClipboard(self.link.clone())),
                    "Cut" => edit(self, "x", "KeyX", 88, "cut"),
                    "Copy" => edit(self, "c", "KeyC", 67, "copy"),
                    "Paste" => self.ui.push_back(Ui::WantClipboard),
                    "Select all" => edit(self, "a", "KeyA", 65, "selectAll"),
                    "Back" => self.cmd(Cmd::Back),
                    "Forward" => self.cmd(Cmd::Forward),
                    "Reload" => self.cmd(Cmd::Reload),
                    "Copy page address" => self.ui.push_back(Ui::SetClipboard(self.url.clone())),
                    _ => {}
                }
            }
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.stop();
    }
}

rpd_piece::export!(Browser);
