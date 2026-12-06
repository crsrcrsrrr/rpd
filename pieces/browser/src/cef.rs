//! The native backend: rpd-cef (CEF off-screen) as a child process.  Its pixels and audio
//! arrive raw over its stdout; nothing is encoded.  Same commands and events as cdp.rs.

use crate::cdp::{page_event, profile_dir, Browser, Cmd, Ev, Frame, Shared};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

/// Where rpd-cef is: $RPD_CEF (a path; "off" to never use it), else the user's data folder
/// (rpd/cef/rpd-cef), else a cef folder beside rpd.
pub fn find() -> Option<PathBuf> {
    // macOS: CEF needs rpd-cef inside its app bundle (framework and helper apps beside it)
    let exe = if cfg!(windows) {
        "rpd-cef.exe"
    } else if cfg!(target_os = "macos") {
        "rpd-cef.app/Contents/MacOS/rpd-cef"
    } else {
        "rpd-cef"
    };
    if let Some(p) = std::env::var_os("RPD_CEF").filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return (p.to_str() != Some("off") && p.is_file()).then_some(p);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        if let Some(d) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(d).join("rpd"));
        }
    } else if cfg!(target_os = "macos") {
        if let Some(h) = &home {
            dirs.push(h.join("Library/Application Support/rpd"));
        }
    } else if let Some(d) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".local/share"))) {
        dirs.push(d.join("rpd"));
    }
    // installed with the piece by the pieces manager: <config>/rpd/pieces/cef
    let config = if cfg!(windows) {
        std::env::var_os("XDG_CONFIG_HOME").or_else(|| std::env::var_os("APPDATA")).map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join("Library/Application Support")))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".config")))
    };
    if let Some(c) = config {
        dirs.push(c.join("rpd").join("pieces"));
    }
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        dirs.push(d);
    }
    dirs.into_iter().map(|d| d.join("cef").join(exe)).find(|p| p.is_file())
}

pub fn run(exe: PathBuf, url: String, w: u32, h: u32, sr: f64, sh: Arc<Shared>, cmds: Receiver<Cmd>, evs: Sender<Ev>) {
    if let Err(e) = session(&exe, url, w, h, sr, &sh, cmds, &evs) {
        let _ = evs.send(Ev::Error(e));
    }
    sh.alive.store(false, Ordering::Relaxed);
}

#[allow(clippy::too_many_arguments)]
fn session(exe: &PathBuf, url: String, w: u32, h: u32, sr: f64, sh: &Arc<Shared>, cmds: Receiver<Cmd>, evs: &Sender<Ev>) -> Result<(), String> {
    let script = include_str!("inject.js").replace("__SR__", &format!("{}", sr)).replace("__NATIVE__", "true");
    let profile = profile_dir();
    let mut cmd = Command::new(exe);
    cmd.env("RPD_CEF_SR", format!("{}", sr))
        .env("RPD_CEF_SIZE", format!("{} {}", w, h))
        .env("RPD_CEF_INJECT", script)
        .env("RPD_CEF_CACHE", &profile)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let (br, pipes) = Browser::start(cmd, profile).map_err(|e| format!("{}: {}", exe.display(), e))?;
    let mut stdin = pipes.stdin.ok_or("no stdin")?;
    let mut stdout = pipes.stdout.ok_or("no stdout")?;

    let reader = {
        let (sh, evs) = (sh.clone(), evs.clone());
        std::thread::spawn(move || {
            let mut head = [0u8; 5];
            let mut buf = Vec::new();
            while stdout.read_exact(&mut head).is_ok() {
                let n = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
                buf.resize(n, 0);
                if stdout.read_exact(&mut buf).is_err() {
                    break;
                }
                let ev = match head[0] {
                    b'F' if n >= 8 => {
                        let fw = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                        let fh = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                        // BGRA bytes: a little-endian u32 is 0xAARRGGBB
                        let px: Vec<u32> = buf[8..].chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], 0])).collect();
                        if px.len() < (fw * fh) as usize {
                            continue;
                        }
                        let s = sh.serial.fetch_add(1, Ordering::Relaxed) + 1;
                        *sh.frame.lock().unwrap() = Frame { w: fw, h: fh, px, serial: s };
                        continue;
                    }
                    b'A' if n >= 4 => Ev::Audio(0, crate::cdp::floats(&buf[4..])),
                    b'J' => {
                        let Ok(o) = serde_json::from_slice::<Value>(&buf) else { continue };
                        match o["t"].as_str() {
                            Some("url") => Ev::Url(o["u"].as_str().unwrap_or("").to_string()),
                            Some("title") => Ev::Title(o["s"].as_str().unwrap_or("").to_string()),
                            Some("hist") => Ev::History(o["b"].as_bool().unwrap_or(false), o["f"].as_bool().unwrap_or(false)),
                            Some("loading") => Ev::Loading(o["l"].as_bool().unwrap_or(false)),
                            Some("loaded") => Ev::Loaded,
                            Some("aend") => Ev::AudioEnd(0),
                            Some("err") => Ev::Error(o["s"].as_str().unwrap_or("").to_string()),
                            _ => match page_event(&o) {
                                Some(e) => e,
                                None => continue,
                            },
                        }
                    }
                    _ => continue,
                };
                if evs.send(ev).is_err() {
                    break;
                }
            }
        })
    };

    let mut send = |v: Value| stdin.write_all(format!("{}\n", v).as_bytes()).is_ok();
    send(json!({ "c": "go", "u": url }));
    loop {
        let c = match cmds.recv_timeout(Duration::from_millis(300)) {
            Ok(c) => c,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !reader.is_finished() => continue,
            Err(_) => break,
        };
        let ok = match c {
            Cmd::Go(u) => send(json!({ "c": "go", "u": u })),
            Cmd::Reload => send(json!({ "c": "reload" })),
            Cmd::StopLoading => send(json!({ "c": "stop" })),
            Cmd::Back => send(json!({ "c": "back" })),
            Cmd::Forward => send(json!({ "c": "forward" })),
            Cmd::Eval(js) => send(json!({ "c": "js", "s": js })),
            Cmd::Call(f, arg) => send(json!({ "c": "js", "s": format!("window.{} && window.{}({})", f, f, arg) })),
            Cmd::Input(m, p) => send(json!({ "c": "input", "m": m, "p": p })),
            Cmd::Size(w, h) => send(json!({ "c": "size", "w": w, "h": h })),
            Cmd::Stop => break,
        };
        if !ok {
            break;
        }
    }
    // closing its input ends rpd-cef; dropping `br` makes sure
    drop(send);
    drop(stdin);
    std::thread::sleep(Duration::from_millis(50));
    drop(br);
    Ok(())
}
