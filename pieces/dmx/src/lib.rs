//! [dmx] / [dmx.grid]: DMX512 lights from the patch, through an ESP32-S3 running the
//! rpd-dmx firmware (firmware/rpd-dmx) with a MAX485 -- over USB, or over WiFi as Art-Net
//! (which any Art-Net node also understands).
//!
//! `[dmx]` finds the ESP32 on USB; `[dmx /dev/ttyACM0]` / `[dmx COM5]` names the port;
//! `[dmx artnet]` broadcasts Art-Net, `[dmx artnet 192.168.1.50]` / `[dmx 192.168.1.50]`
//! sends to one node; a number after it is the Art-Net universe (0 at first).
//! `[dmx.grid ...]` is the same with the 512 channels drawn as a grid you can drag, and
//! keeps their values in the patch.
//!
//! Channel values are 0..255 (rounded, clipped).  Messages:
//! - `list v v v ...` channels from 1; `ch n v v ...` from channel n; `all v`; `blackout`
//! - `array NAME [n]` follow array NAME every tick (its first value -> channel n, 1 at
//!   first); `array` stops
//! - `open [where]` (the box's words) / `close`; `devices` lists ports and Art-Net nodes
//!   (outlet: `device usb|artnet ADDRESS NAME`); `rate hz` (sends a second, 44 at first);
//!   `universe n`; `print`
//! - the device's settings (over USB; it keeps them): `wifi SSID [PASSWORD]` join a network,
//!   `wifi` access point only; `appass PASSWORD`; `name NAME`; `channels n` (24..512, fewer
//!   = faster frames); `failsafe hold|black [seconds]` (when nothing comes); `pins TX EN`
//!   (restarts it); `universe n` also sets the universe it listens to on Art-Net
//!
//! Outlet: `connected 0|1`, `to WHERE`, `fps f`, `ip a.b.c.d`, `wifi SSID|ap|off`,
//! `device ...` (from `devices`), and from the grid `ch n v` for each change made there.
//! In -batch / -check runs nothing is opened until `open`.

pub mod link;
pub mod proto;

use link::{Link, Target};
use proto::Status;
use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, Ui, View, ICON};
use std::ffi::CString;

fn byte(f: f32) -> u8 {
    if f.is_nan() {
        0
    } else {
        f.round().clamp(0.0, 255.0) as u8
    }
}

fn words(a: &[Atom]) -> Vec<String> {
    a.iter().map(|x| x.to_string()).collect()
}

/// What [dmx] and [dmx.grid] share: the universe, the I/O thread, the messages.
pub struct Core {
    uni: [u8; 512],
    target: Target,
    universe: u16,
    rate: f32,
    link: Option<Link>,
    live: bool,
    array: Option<(CString, usize)>,
    // what was last said on the outlet / shown
    connected: bool,
    desc: String,
    status: Option<Status>,
    /// something the view shows changed
    changed: bool,
}

impl Core {
    fn new(args: &[Atom], cx: &NewCtx) -> Result<Core, String> {
        let mut w = words(args);
        // a trailing number is the Art-Net universe
        let mut universe = 0;
        if let (Some(Atom::F(f)), true) = (args.last(), args.len() >= 2) {
            universe = f.max(0.0) as u16 & 0x7FFF;
            w.pop();
        }
        let target = Target::parse(&w)?;
        let mut c = Core {
            uni: [0; 512],
            target,
            universe,
            rate: 44.0,
            link: None,
            live: cx.live,
            array: None,
            connected: false,
            desc: String::new(),
            status: None,
            changed: true,
        };
        if c.live {
            c.start();
        }
        Ok(c)
    }

    fn start(&mut self) {
        if self.link.is_none() {
            self.link = Some(Link::start(self.target.clone(), self.universe, self.rate, self.uni));
        }
    }

    /// Channels start+1.. (start 0-based) = v.
    pub fn set(&mut self, start: usize, v: impl IntoIterator<Item = u8>) {
        let mut lo = usize::MAX;
        let mut hi = 0;
        for (i, b) in v.into_iter().enumerate() {
            let k = start + i;
            if k >= 512 {
                break;
            }
            if self.uni[k] != b {
                self.uni[k] = b;
                lo = lo.min(k);
                hi = k + 1;
            }
        }
        if lo < hi {
            self.changed = true;
            if let Some(l) = &self.link {
                let mut s = l.lock();
                s.uni[lo..hi].copy_from_slice(&self.uni[lo..hi]);
                s.touch(lo, hi);
                drop(s);
                l.wake();
            }
        }
    }

    pub fn get(&self, ch: usize) -> u8 {
        self.uni[ch]
    }

    /// A packet for the device (USB).
    fn device(&mut self, pk: Vec<u8>, o: &mut Out) {
        if !matches!(self.target, Target::Usb(_)) {
            o.error("dmx: the device's settings go over USB ([dmx] or [dmx usb]), not Art-Net");
            return;
        }
        self.start();
        let l = self.link.as_ref().unwrap();
        l.lock().out.push(pk);
        l.wake();
    }

    /// Change the device's settings (needs its status, which comes a second after connecting).
    fn config(&mut self, o: &mut Out, f: impl FnOnce(&mut Status)) {
        match (&self.target, &self.status) {
            (Target::Usb(_), Some(st)) if st.version > 0 => {
                let mut st = st.clone();
                f(&mut st);
                self.device(st.config(), o);
                // so a second change right after builds on this one, not the old status
                if let Some(l) = &self.link {
                    l.lock().status = Some(st.clone());
                }
                self.status = Some(st);
            }
            (Target::Usb(_), _) => o.error("dmx: the device hasn't answered yet (connected? rpd-dmx firmware on it?)"),
            _ => o.error("dmx: the device's settings go over USB ([dmx] or [dmx usb]), not Art-Net"),
        }
    }

    fn msg(&mut self, sel: &str, a: &[Atom], o: &mut Out) {
        let f = |i: usize| a.get(i).and_then(|x| x.f());
        match sel {
            "float" | "list" => {
                let v: Vec<u8> = a.iter().map(|x| byte(x.f().unwrap_or(0.0))).collect();
                self.set(0, v);
            }
            "ch" => match f(0) {
                Some(n) if n >= 1.0 => {
                    let v: Vec<u8> = a[1..].iter().map(|x| byte(x.f().unwrap_or(0.0))).collect();
                    self.set(n as usize - 1, v);
                }
                _ => o.error("dmx: ch <channel 1..512> <value> ..."),
            },
            "all" => {
                let b = byte(f(0).unwrap_or(0.0));
                self.set(0, [b; 512]);
            }
            "blackout" => self.set(0, [0; 512]),
            "array" => match a.first() {
                Some(Atom::S(name)) => {
                    let ch = f(1).unwrap_or(1.0).max(1.0) as usize - 1;
                    self.array = CString::new(name.as_str()).ok().map(|c| (c, ch));
                    if !rpd_piece::arrays::available() {
                        o.error("dmx: this rpd doesn't hand arrays to pieces (update rpd)");
                    }
                }
                _ => self.array = None,
            },
            "open" => match Target::parse(&words(a)) {
                Ok(t) => {
                    self.target = t.clone();
                    self.status = None;
                    match &self.link {
                        Some(l) => {
                            let mut s = l.lock();
                            s.target = t;
                            s.retarget = true;
                            drop(s);
                            l.wake();
                        }
                        None => self.start(),
                    }
                }
                Err(e) => o.error(&format!("dmx: {e}")),
            },
            "close" => {
                self.link = None;
                self.status = None;
                self.connected = false;
                self.desc.clear();
                self.changed = true;
                o.send(0, "connected", &[Atom::F(0.0)]);
            }
            "devices" => {
                self.start();
                let l = self.link.as_ref().unwrap();
                l.lock().want_devices = true;
                l.wake();
            }
            "rate" => {
                self.rate = f(0).unwrap_or(44.0).clamp(1.0, 200.0);
                if let Some(l) = &self.link {
                    l.lock().rate = self.rate;
                }
            }
            "universe" => {
                let u = f(0).unwrap_or(0.0).max(0.0) as u16 & 0x7FFF;
                self.universe = u;
                if let Some(l) = &self.link {
                    l.lock().universe = u;
                }
                if matches!(self.target, Target::Usb(_)) && self.status.as_ref().is_some_and(|s| s.version > 0) {
                    self.config(o, |s| s.universe = u);
                }
            }
            "channels" => match f(0) {
                Some(n) => self.config(o, |s| s.channels = (n as u16).clamp(24, 512)),
                None => o.error("dmx: channels <24..512>"),
            },
            "failsafe" => {
                let black = match a.first() {
                    Some(Atom::S(s)) if s == "black" => true,
                    Some(Atom::S(s)) if s == "hold" => false,
                    _ => return o.error("dmx: failsafe hold|black [seconds]"),
                };
                let ms = (f(1).unwrap_or(if black { 2.0 } else { 0.0 }) * 1000.0).clamp(0.0, 65535.0) as u16;
                self.config(o, |s| {
                    s.failsafe_black = black;
                    s.timeout_ms = ms;
                });
            }
            "wifi" => {
                let w = words(a);
                let (ssid, pass) = (w.first().cloned().unwrap_or_default(), w.get(1).cloned().unwrap_or_default());
                self.device(proto::strings(b'W', &[&ssid, &pass]), o);
            }
            "appass" => match a.first() {
                Some(p) if p.to_string().len() >= 8 => self.device(proto::strings(b'A', &[&p.to_string()]), o),
                _ => o.error("dmx: appass <password of 8 or more characters>"),
            },
            "name" => match a.first() {
                Some(n) => self.device(proto::strings(b'N', &[&n.to_string()]), o),
                None => o.error("dmx: name <name>"),
            },
            "pins" => match (f(0), f(1)) {
                (Some(tx), Some(en)) if (0.0..49.0).contains(&tx) && (0.0..49.0).contains(&en) && tx != en => {
                    self.device(proto::encode(b'I', &[tx as u8, en as u8]), o)
                }
                _ => o.error("dmx: pins <tx gpio> <enable gpio>"),
            },
            "print" => self.print(o),
            _ => o.error(&format!("dmx: no method for '{sel}'")),
        }
    }

    fn print(&self, o: &mut Out) {
        let to = if self.desc.is_empty() { self.target.describe() } else { self.desc.clone() };
        o.post(&format!("dmx: {} ({}), universe {}, {} sends/s", to, if self.connected { "connected" } else { "not connected" }, self.universe, self.rate));
        if let Some(s) = &self.status {
            if s.version > 0 {
                o.post(&format!(
                    "dmx: device '{}' firmware {}: {:.1} frames/s, {} channels, ip {} ({}), art-net universe {}, failsafe {} {} ms, pins tx {} en {}, packets usb {} bad {} art-net {}",
                    s.name,
                    s.version,
                    s.fps,
                    s.channels,
                    s.ip_str(),
                    wifi_word(s),
                    s.universe,
                    if s.failsafe_black { "black" } else { "hold" },
                    s.timeout_ms,
                    s.tx,
                    s.en,
                    s.usb_packets,
                    s.bad_packets,
                    s.art_packets
                ));
            } else {
                o.post(&format!("dmx: art-net node '{}' at {}, universe {}", s.name, s.ip_str(), s.universe));
            }
        }
        let used = self.uni.iter().rposition(|&b| b != 0).map_or(0, |k| k + 1);
        let v: Vec<String> = self.uni[..used].iter().map(|b| b.to_string()).collect();
        o.post(&format!("dmx: channels 1..{used}: {}", v.join(" ")));
    }

    fn tick(&mut self, o: &mut Out) {
        // follow the array
        if let Some((name, ch)) = &self.array {
            let ch = *ch;
            if let Some(a) = rpd_piece::arrays::find(name) {
                let n = a.len().min(512usize.saturating_sub(ch));
                let v: Vec<u8> = a[..n].iter().map(|&x| byte(x)).collect();
                self.set(ch, v);
            }
        }
        let Some(l) = &self.link else { return };
        let mut s = l.lock();
        let logs = std::mem::take(&mut s.logs);
        let devices = s.devices.take();
        let (conn, desc, status) = (s.connected, s.desc.clone(), s.status.clone());
        drop(s);
        for m in logs {
            o.post(&format!("dmx: {m}"));
        }
        if conn != self.connected {
            self.connected = conn;
            self.changed = true;
            o.send(0, "connected", &[Atom::F(conn as u8 as f32)]);
        }
        if conn && desc != self.desc {
            self.desc = desc.clone();
            self.changed = true;
            let w: Vec<Atom> = desc.split(' ').map(|x| Atom::S(x.into())).collect();
            o.send(0, "to", &w);
        }
        if status != self.status {
            if let Some(st) = &status {
                let old = self.status.clone().unwrap_or_default();
                if st.fps != old.fps && st.version > 0 {
                    o.send(0, "fps", &[Atom::F(st.fps)]);
                }
                if st.ip != old.ip {
                    o.send(0, "ip", &[Atom::S(st.ip_str())]);
                }
                if st.version > 0 && (st.station, st.ap, &st.ssid) != (old.station, old.ap, &old.ssid) {
                    o.send(0, "wifi", &[Atom::S(wifi_word(st))]);
                }
            }
            self.status = status;
            self.changed = true;
        }
        if let Some(v) = devices {
            if v.is_empty() {
                o.post("dmx: no devices found");
            }
            for (kind, addr, name) in v {
                o.post(&format!("dmx: {kind} {addr} {name}"));
                o.send(0, "device", &[Atom::S(kind), Atom::S(addr), Atom::S(name)]);
            }
        }
    }

    /// One line for the grid's foot.
    fn line(&self) -> String {
        if !self.connected {
            return match &self.link {
                None => format!("{}: closed", self.target.describe()),
                Some(_) => format!("{}: not connected", self.target.describe()),
            };
        }
        let mut t = self.desc.clone();
        if let Some(s) = &self.status {
            if s.version > 0 {
                t += &format!("  {:.1} fps", s.fps);
                if s.ip != [0; 4] {
                    t += &format!("  {}", s.ip_str());
                }
            } else {
                t += &format!("  {} {}", s.name, s.ip_str());
            }
        }
        if matches!(self.target, Target::ArtNet(_)) {
            t += &format!("  u{}", self.universe);
        }
        t
    }
}

fn wifi_word(s: &Status) -> String {
    if s.station {
        s.ssid.clone()
    } else if s.ap {
        "ap".into()
    } else {
        "off".into()
    }
}

// ---------------------------------------------------------------- [dmx]

pub struct Dmx(Core);

impl Piece for Dmx {
    const NAME: &'static str = "dmx";
    const CATEGORY: &'static str = "electronics";
    const ABOUT: &'static str = "DMX512 lights through an ESP32-S3 + MAX485 (rpd-dmx firmware), over USB or WiFi (Art-Net)";

    fn icon() -> Option<Vec<u32>> {
        Some(icon(false))
    }
    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        Ok(Dmx(Core::new(args, cx)?))
    }
    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 1, tick: 1, ..Default::default() }
    }
    fn msg(&mut self, _inlet: usize, sel: &str, a: &[Atom], o: &mut Out) {
        self.0.msg(sel, a, o)
    }
    fn tick(&mut self, o: &mut Out) {
        self.0.tick(o)
    }
}

// ---------------------------------------------------------------- [dmx.grid]

const COLS: usize = 32;
const ROWS: usize = 16;
const CELL: usize = 12;
const GW: usize = COLS * CELL;
const GH: usize = ROWS * CELL;
const FOOT: usize = 18;
const W: usize = GW;
const H: usize = GH + FOOT;

pub struct Grid {
    core: Core,
    px: Vec<u32>,
    serial: u64,
    hover: Option<usize>,
    /// dragging: channel, its value at the press, the press's y
    drag: Option<(usize, f32, f32)>,
    /// changes made here, for the outlet
    edits: Vec<(usize, u8)>,
    menu: Option<(f32, f32)>,
    shown: bool,
}

const MENU: &[&str] = &["blackout", "all full", "find devices", "reconnect"];

impl Grid {
    fn cell_at(x: f32, y: f32) -> Option<usize> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (c, r) = (x as usize / CELL, y as usize / CELL);
        (c < COLS && r < ROWS).then_some(r * COLS + c)
    }

    fn edit(&mut self, ch: usize, v: u8) {
        if self.core.get(ch) != v {
            self.core.set(ch, [v]);
            self.edits.retain(|e| e.0 != ch);
            self.edits.push((ch, v));
        }
    }

    fn render(&mut self) {
        self.px.clear();
        self.px.resize(W * H, 0);
        for ch in 0..512 {
            let (c, r) = (ch % COLS, ch / COLS);
            let (x0, y0) = (c * CELL, r * CELL);
            let v = self.core.get(ch) as usize;
            let fill = (v * (CELL - 1) + 254) / 255;
            // every 8th column a touch brighter, to count by
            let bg = if c % 8 == 0 { 0x262626 } else { 0x1a1a1a };
            for y in 0..CELL - 1 {
                let lit = CELL - 1 - y <= fill && v > 0;
                for x in 0..CELL - 1 {
                    self.px[(y0 + y) * W + x0 + x] = if lit { grey(90 + v * 165 / 255) } else { bg };
                }
            }
            if self.hover == Some(ch) || self.drag.is_some_and(|d| d.0 == ch) {
                rect(&mut self.px, x0, y0, x0 + CELL - 1, y0 + CELL - 1, 0xffffff);
            }
        }
        let t = match self.drag.map(|d| d.0).or(self.hover) {
            Some(ch) => format!("ch {}  {}", ch + 1, self.core.get(ch)),
            None => self.core.line(),
        };
        let col = if self.core.connected { 0xd0d0d0 } else { 0x808080 };
        text(&mut self.px, 4, GH + 4, 2, &t, col);
        self.serial += 1;
        self.core.changed = false;
    }
}

fn grey(v: usize) -> u32 {
    let v = v.min(255) as u32;
    v << 16 | v << 8 | v
}

fn rect(px: &mut [u32], x0: usize, y0: usize, x1: usize, y1: usize, col: u32) {
    for x in x0..x1 {
        px[y0 * W + x] = col;
        px[(y1 - 1) * W + x] = col;
    }
    for y in y0..y1 {
        px[y * W + x0] = col;
        px[y * W + x1 - 1] = col;
    }
}

fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 6, 4, 6, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 6, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 2, 2, 2],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        '.' => [0, 0, 0, 0, 2],
        '-' => [0, 0, 7, 0, 0],
        '_' => [0, 0, 0, 0, 7],
        ':' => [0, 2, 0, 2, 0],
        '/' => [1, 1, 2, 4, 4],
        _ => [0; 5],
    }
}

fn text(px: &mut [u32], x: usize, y: usize, sc: usize, t: &str, col: u32) {
    for (j, ch) in t.chars().enumerate() {
        for (r, bits) in glyph(ch).iter().enumerate() {
            for q in 0..3 {
                if bits >> (2 - q) & 1 == 1 {
                    for a in 0..sc {
                        for b in 0..sc {
                            let (xx, yy) = (x + (j * 4 + q) * sc + b, y + r * sc + a);
                            if xx < W && yy < H {
                                px[yy * W + xx] = col;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The manager's thumbnail: a grid of cells at different levels (the plain one: no foot).
fn icon(grid: bool) -> Vec<u32> {
    let n = ICON;
    let mut v = vec![0u32; n * n];
    let levels = [9, 3, 6, 0, 8, 5, 2, 7, 4, 1, 6, 9, 0, 3, 8, 5];
    for k in 0..16 {
        let (c, r) = (k % 4, k / 4);
        let (x0, y0) = (c * 8, r * 8);
        let fill = levels[k] * 7 / 9;
        for y in 0..7 {
            for x in 0..7 {
                let lit = 7 - y <= fill && levels[k] > 0;
                v[(y0 + y) * n + x0 + x] = if lit { 0xffffff } else if grid { 0x404040 } else { 0x202020 };
            }
        }
    }
    v
}

impl Piece for Grid {
    const NAME: &'static str = "dmx.grid";
    const CATEGORY: &'static str = "electronics";
    const ABOUT: &'static str = "[dmx] with its 512 channels as a grid to drag; keeps the values in the patch";

    fn icon() -> Option<Vec<u32>> {
        Some(icon(true))
    }
    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        Ok(Grid { core: Core::new(args, cx)?, px: vec![], serial: 0, hover: None, drag: None, edits: vec![], menu: None, shown: false })
    }
    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 1, tick: 1, ..Default::default() }
    }
    fn msg(&mut self, _inlet: usize, sel: &str, a: &[Atom], o: &mut Out) {
        self.core.msg(sel, a, o)
    }
    fn tick(&mut self, o: &mut Out) {
        self.core.tick(o);
        for (ch, v) in std::mem::take(&mut self.edits) {
            o.send(0, "ch", &[Atom::F(ch as f32 + 1.0), Atom::F(v as f32)]);
        }
    }
    fn view(&mut self) -> Option<View<'_>> {
        if self.core.changed || !self.shown {
            self.shown = true;
            self.render();
        }
        Some(View { w: W as u32, h: H as u32, px: &self.px, serial: self.serial, bw: W as u32, bh: H as u32 })
    }
    fn event(&mut self, ev: &Event) {
        let fine = ev.mods & 1 != 0;
        match ev.kind {
            EventKind::Move => {
                if let Some((ch, v0, y0)) = self.drag {
                    let v = v0 + (y0 - ev.y) * if fine { 0.25 } else { 2.0 };
                    self.edit(ch, byte(v));
                }
                let h = Grid::cell_at(ev.x, ev.y);
                if h != self.hover {
                    self.hover = h;
                    self.core.changed = true;
                }
            }
            EventKind::Down if ev.button == 1 => {
                if let Some(ch) = Grid::cell_at(ev.x, ev.y) {
                    self.drag = Some((ch, self.core.get(ch) as f32, ev.y));
                    self.core.changed = true;
                }
            }
            EventKind::Down if ev.button == 3 => self.menu = Some((ev.x, ev.y)),
            EventKind::Up => {
                if self.drag.take().is_some() {
                    self.core.changed = true;
                }
            }
            EventKind::Wheel => {
                if let Some(ch) = Grid::cell_at(ev.x, ev.y) {
                    let step = if fine { 16.0 } else { 1.0 };
                    let v = self.core.get(ch) as f32 - ev.dy.signum() * step;
                    self.edit(ch, byte(v));
                }
            }
            EventKind::MenuPick => match ev.text {
                "blackout" => {
                    for ch in 0..512 {
                        self.edit(ch, 0)
                    }
                }
                "all full" => {
                    for ch in 0..512 {
                        self.edit(ch, 255)
                    }
                }
                "find devices" => {
                    self.core.start();
                    if let Some(l) = &self.core.link {
                        l.lock().want_devices = true;
                        l.wake();
                    }
                }
                "reconnect" => {
                    self.core.start();
                    if let Some(l) = &self.core.link {
                        l.lock().retarget = true;
                        l.wake();
                    }
                }
                _ => {}
            },
            EventKind::Focus if ev.x == 0.0 => {
                self.hover = None;
                self.core.changed = true;
            }
            _ => {}
        }
    }
    fn ui(&mut self) -> Option<Ui> {
        let (x, y) = self.menu.take()?;
        Some(Ui::Menu { x, y, items: MENU.iter().map(|s| s.to_string()).collect() })
    }
    /// the channels up to the last one that isn't 0
    fn save_state(&mut self) -> Option<Vec<Atom>> {
        let used = (0..512).rposition(|k| self.core.get(k) != 0)? + 1;
        Some((0..used).map(|k| Atom::F(self.core.get(k) as f32)).collect())
    }
    fn restore_state(&mut self, st: &[Atom]) {
        let v: Vec<u8> = st.iter().map(|a| byte(a.f().unwrap_or(0.0))).collect();
        self.core.set(0, v);
    }
}

rpd_piece::export!(Dmx, Grid);
rpd_piece::arrays!();

#[cfg(test)]
mod tests {
    use super::*;

    fn cx() -> NewCtx {
        NewCtx { dir: ".".into(), sr: 48000.0, live: false }
    }

    #[test]
    fn box_words() {
        let t = |w: &[&str]| Core::new(&w.iter().map(|s| Atom::S(s.to_string())).collect::<Vec<_>>(), &cx()).map(|c| (c.target, c.universe));
        assert_eq!(t(&[]).unwrap(), (Target::Usb(None), 0));
        assert_eq!(t(&["/dev/ttyACM1"]).unwrap(), (Target::Usb(Some("/dev/ttyACM1".into())), 0));
        assert_eq!(t(&["10.0.0.7"]).unwrap(), (Target::ArtNet(Some([10, 0, 0, 7].into())), 0));
        assert_eq!(t(&["artnet"]).unwrap(), (Target::ArtNet(None), 0));
        let c = Core::new(&[Atom::S("artnet".into()), Atom::F(3.0)], &cx()).unwrap();
        assert_eq!((c.target, c.universe), (Target::ArtNet(None), 3));
        assert!(t(&["artnet", "nope"]).is_err());
    }

    #[test]
    fn values_round_and_clip() {
        assert_eq!([byte(-3.0), byte(0.4), byte(0.5), byte(254.6), byte(999.0), byte(f32::NAN)], [0, 0, 1, 255, 255, 0]);
    }
}
