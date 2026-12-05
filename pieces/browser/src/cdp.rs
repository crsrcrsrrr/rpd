//! A headless Chromium (or Chrome / Edge / Brave) driven over the DevTools protocol: a
//! minimal WebSocket client, the screencast, input, and the __rpd binding.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the page sent rpd.
pub enum Ev {
    Msg(Vec<Value>),
    Midi(Vec<u8>),
    /// page audio from one of its audio contexts, stereo interleaved
    Audio(u32, Vec<f32>),
    Silence(u32, usize),
    /// that stream ended (not an underrun: nothing more is coming for now)
    AudioEnd(u32),
    Mic,
    /// right-click where the page shows no menu of its own: x, y, link, selection?, editable?
    Menu(f32, f32, String, bool, bool),
    Clip(String),
    Url(String),
    /// can go back, can go forward
    History(bool, bool),
    Loading(bool),
    Title(String),
    Loaded,
    Error(String),
}

/// What rpd asks of the page.
pub enum Cmd {
    Go(String),
    Reload,
    StopLoading,
    Back,
    Forward,
    Eval(String),
    Call(&'static str, Value),
    Input(&'static str, Value),
    Size(u32, u32),
    Stop,
}

pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
    pub serial: u64,
}

pub struct Shared {
    pub frame: Mutex<Frame>,
    pub alive: AtomicBool,
    pub serial: AtomicU64,
}

fn find_browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RPD_BROWSER") {
        return Some(p.into());
    }
    let names = ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "brave-browser", "microsoft-edge", "msedge", "chrome"];
    let path = std::env::var_os("PATH").unwrap_or_default();
    for d in std::env::split_paths(&path) {
        for n in names {
            for ext in ["", ".exe"] {
                let p = d.join(format!("{}{}", n, ext));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let fixed: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        ]
    } else if cfg!(windows) {
        &[
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ]
    } else {
        &["/usr/bin/chromium", "/snap/bin/chromium"]
    };
    let mut v: Vec<PathBuf> = fixed.iter().map(PathBuf::from).collect();
    if cfg!(windows) {
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            v.push(PathBuf::from(l).join(r"Google\Chrome\Application\chrome.exe"));
        }
    }
    v.into_iter().find(|p| p.is_file())
}

// ---------------------------------------------------------------- WebSocket (client side)

struct Ws {
    s: TcpStream,
    seed: u32,
}

impl Ws {
    fn connect(url: &str) -> Result<Ws, String> {
        let rest = url.strip_prefix("ws://").ok_or("not a ws:// url")?;
        let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{}", p))).unwrap_or((rest, "/".into()));
        let mut s = TcpStream::connect(host).map_err(|e| e.to_string())?;
        s.set_nodelay(true).ok();
        write!(
            s,
            "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: cnBkLWJyb3dzZXItcGllY2U=\r\nSec-WebSocket-Version: 13\r\n\r\n",
            path, host
        )
        .map_err(|e| e.to_string())?;
        // the reply's head, byte by byte so no frame data is swallowed
        let mut head = vec![];
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if s.read(&mut b).map_err(|e| e.to_string())? == 0 {
                return Err("connection closed".into());
            }
            head.push(b[0]);
        }
        if !head.starts_with(b"HTTP/1.1 101") {
            return Err(String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string());
        }
        Ok(Ws { s, seed: 0x9e3779b9 })
    }

    fn send(&mut self, text: &str) -> std::io::Result<()> {
        let p = text.as_bytes();
        let mut f = vec![0x81u8];
        match p.len() {
            n if n < 126 => f.push(0x80 | n as u8),
            n if n < 65536 => {
                f.push(0x80 | 126);
                f.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                f.push(0x80 | 127);
                f.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        let mask = self.seed.to_be_bytes();
        f.extend_from_slice(&mask);
        f.extend(p.iter().enumerate().map(|(i, b)| b ^ mask[i & 3]));
        self.s.write_all(&f)
    }
}

/// Reads whole text messages (answers pings through `pong`).
fn ws_read(r: &mut impl Read, pong: &Mutex<Ws>) -> std::io::Result<Option<String>> {
    let mut msg = vec![];
    loop {
        let mut h = [0u8; 2];
        r.read_exact(&mut h)?;
        let (fin, op) = (h[0] & 0x80 != 0, h[0] & 0x0f);
        let mut n = (h[1] & 0x7f) as u64;
        if n == 126 {
            let mut b = [0u8; 2];
            r.read_exact(&mut b)?;
            n = u16::from_be_bytes(b) as u64;
        } else if n == 127 {
            let mut b = [0u8; 8];
            r.read_exact(&mut b)?;
            n = u64::from_be_bytes(b);
        }
        let mask = if h[1] & 0x80 != 0 {
            let mut m = [0u8; 4];
            r.read_exact(&mut m)?;
            Some(m)
        } else {
            None
        };
        let mut data = vec![0u8; n as usize];
        r.read_exact(&mut data)?;
        if let Some(m) = mask {
            data.iter_mut().enumerate().for_each(|(i, b)| *b ^= m[i & 3]);
        }
        match op {
            8 => return Ok(None),
            9 => {
                let mut w = pong.lock().unwrap();
                let mut f = vec![0x8a, 0x80 | data.len().min(125) as u8, 0, 0, 0, 0];
                f.extend_from_slice(&data[..data.len().min(125)]);
                w.s.write_all(&f)?;
            }
            10 => {}
            _ => {
                msg.extend_from_slice(&data);
                if fin {
                    return Ok(Some(String::from_utf8_lossy(&msg).into_owned()));
                }
            }
        }
    }
}

fn http_get(port: u16, path: &str) -> Result<String, String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    write!(s, "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", path, port).map_err(|e| e.to_string())?;
    // the reply, up to its Content-Length (the server may keep the connection open)
    let mut buf = vec![];
    let mut chunk = [0u8; 4096];
    loop {
        let n = s.read(&mut chunk).map_err(|e| e.to_string())?;
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
            if n == 0 || len.is_some_and(|l| body.len() >= l) {
                return Ok(body.to_string());
            }
        } else if n == 0 {
            return Err("no reply".into());
        }
    }
}

// ---------------------------------------------------------------- the browser

/// Every browser running, so they can be ended when rpd exits (rpd's quit doesn't free
/// objects): an atexit handler ends them all.  On Linux the browser also gets SIGTERM if
/// the thread that started it dies (rpd crashing included).
static RUNNING: Mutex<Vec<(u64, Child, PathBuf)>> = Mutex::new(Vec::new());

extern "C" {
    fn atexit(cb: extern "C" fn()) -> std::ffi::c_int;
}

extern "C" fn end_all() {
    let v = std::mem::take(&mut *RUNNING.lock().unwrap_or_else(|e| e.into_inner()));
    for (_, mut c, p) in v {
        let _ = c.kill();
        let _ = c.wait();
        remove_profile(&p);
    }
}

/// The browser's helpers may still be writing as it ends: try a few times.
fn remove_profile(p: &std::path::Path) {
    for _ in 0..10 {
        if std::fs::remove_dir_all(p).is_ok() || !p.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Profiles left by an rpd that died without cleaning up (rpd-browser-<pid>-<n>, that pid gone).
fn sweep_profiles() {
    let Ok(rd) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix("rpd-browser-").and_then(|r| r.split('-').next()).and_then(|p| p.parse::<u32>().ok()) else { continue };
        let gone = if cfg!(target_os = "linux") { !std::path::Path::new(&format!("/proc/{}", pid)).exists() } else { false };
        if gone && pid != std::process::id() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

pub struct Browser {
    key: u64,
}

pub struct Pipes {
    pub stdin: Option<std::process::ChildStdin>,
    pub stdout: Option<std::process::ChildStdout>,
    pub stderr: Option<std::process::ChildStderr>,
}

/// A temp folder for one browser: rpd-browser-<rpd's pid>-<n> (swept if rpd died).
pub fn profile_dir() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!("rpd-browser-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
}

impl Browser {
    /// Start a browser process (killed when this is dropped, when rpd exits, and on Linux
    /// when rpd dies); `profile` is its folder in the temp dir, removed after.
    pub fn start(mut cmd: Command, profile: PathBuf) -> std::io::Result<(Browser, Pipes)> {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            unsafe { atexit(end_all) };
            sweep_profiles();
        });
        #[cfg(target_os = "linux")]
        unsafe {
            use std::os::unix::process::CommandExt;
            extern "C" {
                fn prctl(option: std::ffi::c_int, ...) -> std::ffi::c_int;
            }
            // PR_SET_PDEATHSIG = 1, SIGTERM = 15
            cmd.pre_exec(|| {
                prctl(1, 15 as std::ffi::c_ulong);
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        let pipes = Pipes { stdin: child.stdin.take(), stdout: child.stdout.take(), stderr: child.stderr.take() };
        static N: AtomicU64 = AtomicU64::new(0);
        let key = N.fetch_add(1, Ordering::Relaxed);
        RUNNING.lock().unwrap_or_else(|e| e.into_inner()).push((key, child, profile));
        Ok((Browser { key }, pipes))
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let mut v = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = v.iter().position(|x| x.0 == self.key) {
            let (_, mut c, p) = v.remove(i);
            drop(v);
            let _ = c.kill();
            let _ = c.wait();
            remove_profile(&p);
        }
    }
}

pub fn b64_decode(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        } as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

pub fn b64_encode(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

pub fn floats(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// Start the browser on `url` and run it until `Cmd::Stop` (or the browser goes away).
/// Runs on its own thread.
pub fn run(url: String, w: u32, h: u32, sr: f64, sh: Arc<Shared>, cmds: Receiver<Cmd>, evs: Sender<Ev>) {
    if let Err(e) = session(url, w, h, sr, &sh, cmds, &evs) {
        let _ = evs.send(Ev::Error(e));
    }
    sh.alive.store(false, Ordering::Relaxed);
}

fn session(url: String, w: u32, h: u32, sr: f64, sh: &Arc<Shared>, cmds: Receiver<Cmd>, evs: &Sender<Ev>) -> Result<(), String> {
    let exe = find_browser().ok_or("no Chromium / Chrome / Edge found (set RPD_BROWSER to one)")?;
    let profile = profile_dir();
    let mut cmd = Command::new(&exe);
    cmd
        .args([
            "--headless=new",
            "--remote-debugging-port=0",
            &format!("--user-data-dir={}", profile.display()),
            &format!("--window-size={},{}", w, h),
            "--autoplay-policy=no-user-gesture-required",
            "--mute-audio",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-timer-throttling",
            "--disable-renderer-backgrounding",
            "--disable-backgrounding-occluded-windows",
            "--hide-scrollbars",
            "about:blank",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let (br, pipes) = Browser::start(cmd, profile).map_err(|e| format!("{}: {}", exe.display(), e))?;
    let err = pipes.stderr.ok_or("no stderr")?;
    // "DevTools listening on ws://127.0.0.1:<port>/devtools/browser/<id>"
    let mut lines = BufReader::new(err).lines();
    let port: u16 = loop {
        let l = lines.next().ok_or("the browser quit at start")?.map_err(|e| e.to_string())?;
        if let Some(r) = l.split("ws://127.0.0.1:").nth(1) {
            break r.split('/').next().and_then(|p| p.parse().ok()).ok_or("bad DevTools address")?;
        }
    };
    // keep draining its stderr so it never blocks on a full pipe
    std::thread::spawn(move || for _ in lines {});
    let list: Value = serde_json::from_str(&http_get(port, "/json/list")?).map_err(|e| e.to_string())?;
    let page = list
        .as_array()
        .and_then(|a| a.iter().find(|t| t["type"] == "page"))
        .and_then(|t| t["webSocketDebuggerUrl"].as_str())
        .ok_or("no page target")?
        .to_string();
    let ws = Ws::connect(&page)?;
    let mut rd = ws.s.try_clone().map_err(|e| e.to_string())?;
    let ws = Arc::new(Mutex::new(ws));
    let id = Arc::new(AtomicU64::new(1));
    let send = {
        let ws = ws.clone();
        let id = id.clone();
        move |method: &str, params: Value| {
            let i = id.fetch_add(1, Ordering::Relaxed);
            let m = json!({ "id": i, "method": method, "params": params }).to_string();
            let _ = ws.lock().unwrap().send(&m);
        }
    };
    let script = include_str!("inject.js").replace("__SR__", &format!("{}", sr)).replace("__NATIVE__", "false");
    send("Runtime.addBinding", json!({ "name": "__rpd" }));
    send("Page.enable", json!({}));
    send("Runtime.enable", json!({}));
    send("Page.addScriptToEvaluateOnNewDocument", json!({ "source": script }));
    send("Emulation.setDeviceMetricsOverride", json!({ "width": w, "height": h, "deviceScaleFactor": 1, "mobile": false }));
    send("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }));
    send("Page.startScreencast", json!({ "format": "png", "maxWidth": w, "maxHeight": h, "everyNthFrame": 1 }));
    send("Page.navigate", json!({ "url": url }));

    // reader: screencast frames, binding calls, navigation
    let reader = {
        let ws = ws.clone();
        let evs = evs.clone();
        let sh = sh.clone();
        let send = send.clone();
        // (newest frame, reader gone)
        let pending: Arc<(Mutex<(Option<String>, bool)>, std::sync::Condvar)> = Arc::new((Mutex::new((None, false)), std::sync::Condvar::new()));
        {
            let (pending, sh) = (pending.clone(), sh.clone());
            std::thread::spawn(move || loop {
                let data = {
                    let mut g = pending.0.lock().unwrap();
                    loop {
                        if let Some(d) = g.0.take() {
                            break d;
                        }
                        if g.1 {
                            return;
                        }
                        g = pending.1.wait_timeout(g, std::time::Duration::from_millis(200)).unwrap().0;
                    }
                };
                if let Some((fw, fh, rgb)) = decode_png(&b64_decode(&data)) {
                    let s = sh.serial.fetch_add(1, Ordering::Relaxed) + 1;
                    *sh.frame.lock().unwrap() = Frame { w: fw, h: fh, px: rgb, serial: s };
                }
            });
        }
        std::thread::spawn(move || {
            while let Ok(Some(m)) = ws_read(&mut rd, &ws) {
                let Ok(v) = serde_json::from_str::<Value>(&m) else { continue };
                let p = &v["params"];
                match v["method"].as_str() {
                    Some("Page.screencastFrame") => {
                        send("Page.screencastFrameAck", json!({ "sessionId": p["sessionId"] }));
                        // decoded on its own thread (newest frame only): never holds up audio
                        pending.0.lock().unwrap().0 = Some(p["data"].as_str().unwrap_or("").to_string());
                        pending.1.notify_one();
                    }
                    Some("Runtime.bindingCalled") if p["name"] == "__rpd" => {
                        let Ok(o) = serde_json::from_str::<Value>(p["payload"].as_str().unwrap_or("")) else { continue };
                        let Some(ev) = page_event(&o) else { continue };
                        if evs.send(ev).is_err() {
                            break;
                        }
                    }
                    Some("Page.frameNavigated") if p["frame"]["parentId"].is_null() => {
                        let _ = evs.send(Ev::Url(p["frame"]["url"].as_str().unwrap_or("").to_string()));
                        send("Page.getNavigationHistory", json!({}));
                    }
                    Some("Page.navigatedWithinDocument") => {
                        let _ = evs.send(Ev::Url(p["url"].as_str().unwrap_or("").to_string()));
                        send("Page.getNavigationHistory", json!({}));
                    }
                    Some("Page.frameStartedLoading") => {
                        let _ = evs.send(Ev::Loading(true));
                    }
                    Some("Page.frameStoppedLoading") => {
                        let _ = evs.send(Ev::Loading(false));
                    }
                    Some("Page.loadEventFired") => {
                        let _ = evs.send(Ev::Loaded);
                        send("Runtime.evaluate", json!({ "expression": "document.title", "returnByValue": true }));
                    }
                    Some("Runtime.exceptionThrown") => {
                        let d = &p["exceptionDetails"];
                        let t = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("error");
                        let _ = evs.send(Ev::Error(t.lines().next().unwrap_or("").to_string()));
                    }
                    None => {
                        // answers: the history (back / forward), the title after a load
                        if let (Some(i), Some(n)) = (v["result"]["currentIndex"].as_u64(), v["result"]["entries"].as_array().map(|a| a.len() as u64)) {
                            let _ = evs.send(Ev::History(i > 0, i + 1 < n));
                        } else if let Some(t) = v["result"]["result"]["value"].as_str() {
                            let _ = evs.send(Ev::Title(t.to_string()));
                        }
                    }
                    _ => {}
                }
            }
            pending.0.lock().unwrap().1 = true;
            pending.1.notify_one();
        })
    };

    // commands from rpd, until told to stop
    loop {
        let c = match cmds.recv_timeout(Duration::from_millis(300)) {
            Ok(c) => c,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !reader.is_finished() => continue,
            Err(_) => break,
        };
        match c {
            Cmd::Go(u) => send("Page.navigate", json!({ "url": u })),
            Cmd::Reload => send("Page.reload", json!({})),
            Cmd::StopLoading => send("Page.stopLoading", json!({})),
            Cmd::Back => send("Runtime.evaluate", json!({ "expression": "history.back()" })),
            Cmd::Forward => send("Runtime.evaluate", json!({ "expression": "history.forward()" })),
            Cmd::Eval(js) => send("Runtime.evaluate", json!({ "expression": js })),
            Cmd::Call(f, arg) => send("Runtime.evaluate", json!({ "expression": format!("window.{} && window.{}({})", f, f, arg) })),
            Cmd::Input(m, p) => send(m, p),
            Cmd::Size(w, h) => {
                send("Emulation.setDeviceMetricsOverride", json!({ "width": w, "height": h, "deviceScaleFactor": 1, "mobile": false }));
                send("Page.stopScreencast", json!({}));
                send("Page.startScreencast", json!({ "format": "png", "maxWidth": w, "maxHeight": h, "everyNthFrame": 1 }));
            }
            Cmd::Stop => break,
        }
    }
    let _ = ws.lock().unwrap().s.shutdown(std::net::Shutdown::Both);
    drop(br);
    Ok(())
}

/// A screencast frame (PNG: lossless, so text stays sharp) as 0xRRGGBB pixels.
fn decode_png(b: &[u8]) -> Option<(u32, u32, Vec<u32>)> {
    let mut dec = png::Decoder::new(b);
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    let px = &buf[..info.buffer_size()];
    let rgb = match info.color_type {
        png::ColorType::Rgb => px.chunks_exact(3).map(|c| (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).collect(),
        png::ColorType::Rgba => px.chunks_exact(4).map(|c| (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).collect(),
        png::ColorType::Grayscale => px.iter().map(|&g| (g as u32) * 0x010101).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks_exact(2).map(|c| (c[0] as u32) * 0x010101).collect(),
        _ => return None,
    };
    Some((info.width, info.height, rgb))
}

/// What the inject script posted ({t: ...}) as an event for the piece.
pub fn page_event(o: &Value) -> Option<Ev> {
    Some(match o["t"].as_str() {
        Some("a") => Ev::Audio(o["c"].as_u64().unwrap_or(0) as u32, floats(&b64_decode(o["d"].as_str().unwrap_or("")))),
        Some("a0") => Ev::Silence(o["c"].as_u64().unwrap_or(0) as u32, o["n"].as_u64().unwrap_or(0) as usize),
        Some("m") => Ev::Msg(o["a"].as_array().cloned().unwrap_or_default()),
        Some("midi") => Ev::Midi(o["d"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).map(|x| x as u8).collect()).unwrap_or_default()),
        Some("mic") => Ev::Mic,
        Some("ctx") => Ev::Menu(
            o["x"].as_f64().unwrap_or(0.0) as f32,
            o["y"].as_f64().unwrap_or(0.0) as f32,
            o["link"].as_str().unwrap_or("").to_string(),
            o["sel"].as_bool().unwrap_or(false),
            o["edit"].as_bool().unwrap_or(false),
        ),
        Some("clip") => Ev::Clip(o["s"].as_str().unwrap_or("").to_string()),
        _ => return None,
    })
}
