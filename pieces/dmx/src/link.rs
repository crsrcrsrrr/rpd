//! The I/O thread: owns the serial port or the UDP socket, so the audio thread never waits
//! on either.  The piece writes channel values and requests into [`Shared`]; the thread
//! sends what changed (at most `rate` times a second), reconnects, and reports back.

use crate::proto::{self, Decoder, Node, Status};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Espressif's USB vendor id (the S3's own USB port).
pub const ESPRESSIF_VID: u16 = 0x303A;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// a serial port (None: find the ESP32 by itself)
    Usb(Option<String>),
    /// Art-Net to this node (None: broadcast)
    ArtNet(Option<Ipv4Addr>),
}

impl Target {
    /// From the box's / `open`'s words: nothing or `usb` (find it), a port (`/dev/ttyACM0`,
    /// `COM5`), `artnet [ip]`, or an IP address.
    pub fn parse(words: &[String]) -> Result<Target, String> {
        let w: Vec<&str> = words.iter().map(|s| s.as_str()).collect();
        Ok(match w.as_slice() {
            [] | ["usb"] | ["auto"] => Target::Usb(None),
            ["usb", port] => Target::Usb(Some(port.to_string())),
            ["artnet"] | ["artnet", "broadcast"] => Target::ArtNet(None),
            ["artnet", ip] => Target::ArtNet(Some(ip.parse().map_err(|_| format!("not an IP address: {ip}"))?)),
            [one] => match one.parse::<Ipv4Addr>() {
                Ok(ip) => Target::ArtNet(Some(ip)),
                Err(_) => Target::Usb(Some(one.to_string())),
            },
            _ => return Err(format!("don't know where to send: {}", w.join(" "))),
        })
    }

    pub fn describe(&self) -> String {
        match self {
            Target::Usb(None) => "usb".into(),
            Target::Usb(Some(p)) => format!("usb {p}"),
            Target::ArtNet(None) => "artnet broadcast".into(),
            Target::ArtNet(Some(ip)) => format!("artnet {ip}"),
        }
    }
}

/// Between the piece and the thread.
pub struct Shared {
    // ---- piece -> thread
    pub uni: [u8; 512],
    /// channels changed since the last send: [lo, hi)
    pub lo: usize,
    pub hi: usize,
    /// packets for the device (USB only: settings, WiFi ...)
    pub out: Vec<Vec<u8>>,
    pub target: Target,
    pub retarget: bool,
    /// Art-Net port address sent to
    pub universe: u16,
    /// sends a second, at most
    pub rate: f32,
    pub want_devices: bool,
    pub quit: bool,
    // ---- thread -> piece
    pub connected: bool,
    /// what we're connected to, e.g. "usb /dev/ttyACM0"
    pub desc: String,
    pub status: Option<Status>,
    /// lines for the console
    pub logs: Vec<String>,
    /// answer to `devices`: (kind, address, name)
    pub devices: Option<Vec<(String, String, String)>>,
    /// frames sent (USB packets / Art-Net packets)
    pub sent: u64,
}

impl Shared {
    pub fn touch(&mut self, lo: usize, hi: usize) {
        if lo >= hi {
            return;
        }
        if self.lo >= self.hi {
            (self.lo, self.hi) = (lo, hi);
        } else {
            self.lo = self.lo.min(lo);
            self.hi = self.hi.max(hi);
        }
    }
}

pub struct Link {
    pub sh: Arc<(Mutex<Shared>, Condvar)>,
}

impl Link {
    pub fn start(target: Target, universe: u16, rate: f32, uni: [u8; 512]) -> Link {
        let sh = Arc::new((
            Mutex::new(Shared {
                uni,
                lo: 0,
                hi: 512,
                out: vec![],
                target,
                retarget: false,
                universe,
                rate,
                want_devices: false,
                quit: false,
                connected: false,
                desc: String::new(),
                status: None,
                logs: vec![],
                devices: None,
                sent: 0,
            }),
            Condvar::new(),
        ));
        let s2 = sh.clone();
        let _ = std::thread::Builder::new().name("dmx".into()).spawn(move || run(&s2));
        Link { sh }
    }

    pub fn lock(&self) -> MutexGuard<'_, Shared> {
        self.sh.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn wake(&self) {
        self.sh.1.notify_one();
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        // the thread closes the port and ends by itself (not waited for: never block the editor)
        self.lock().quit = true;
        self.wake();
    }
}

enum Conn {
    Serial { port: Box<dyn serialport::SerialPort>, dec: Decoder, heard: Option<Instant>, since: Instant, warned: bool },
    Udp { sock: UdpSocket, to: SocketAddr, seq: u8, nodes: Vec<(Node, Instant)> },
}

/// Serial ports: (name, is it an ESP32's own USB port, description).
pub fn serial_ports() -> Vec<(String, bool, String)> {
    let mut v: Vec<(String, bool, String)> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| match p.port_type {
            serialport::SerialPortType::UsbPort(u) => {
                let esp = u.vid == ESPRESSIF_VID;
                let what = u.product.unwrap_or_else(|| format!("{:04x}:{:04x}", u.vid, u.pid));
                (p.port_name, esp, what)
            }
            _ => (p.port_name, false, String::new()),
        })
        // plain old motherboard UARTs (ttyS*) are never it
        .filter(|(n, _, what)| !(n.contains("ttyS") && what.is_empty()))
        .collect();
    v.sort();
    v
}

/// The port `[dmx]` / `[dmx usb]` uses: an Espressif USB port, else the only USB modem port.
fn find_port() -> Option<String> {
    let ports = serial_ports();
    if let Some(p) = ports.iter().find(|p| p.1) {
        return Some(p.0.clone());
    }
    let acm: Vec<_> = ports.iter().filter(|p| p.0.contains("ttyACM") || p.0.contains("cu.usbmodem")).collect();
    (acm.len() == 1).then(|| acm[0].0.clone())
}

fn connect(t: &Target) -> Result<(Conn, String), String> {
    match t {
        Target::Usb(p) => {
            let path = match p {
                Some(p) => p.clone(),
                None => find_port().ok_or("no ESP32 found on USB")?,
            };
            let mut port = serialport::new(&path, 115200)
                .timeout(Duration::from_millis(2))
                .open()
                .map_err(|e| format!("can't open {path}: {e}"))?;
            // DTR on, RTS off: the S3's USB port then counts as open and doesn't reset
            let _ = port.write_data_terminal_ready(true);
            let _ = port.write_request_to_send(false);
            let now = Instant::now();
            Ok((Conn::Serial { port, dec: Decoder::default(), heard: None, since: now, warned: false }, format!("usb {path}")))
        }
        Target::ArtNet(ip) => {
            let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("art-net socket: {e}"))?;
            sock.set_broadcast(true).map_err(|e| e.to_string())?;
            sock.set_nonblocking(true).map_err(|e| e.to_string())?;
            let ip = ip.unwrap_or(Ipv4Addr::BROADCAST);
            let to = SocketAddr::V4(SocketAddrV4::new(ip, proto::ARTNET_PORT));
            let desc = if ip == Ipv4Addr::BROADCAST { "artnet broadcast".into() } else { format!("artnet {ip}") };
            Ok((Conn::Udp { sock, to, seq: 0, nodes: vec![] }, desc))
        }
    }
}

fn run(sh: &Arc<(Mutex<Shared>, Condvar)>) {
    let (lk, cv) = &**sh;
    let lock = || lk.lock().unwrap_or_else(|e| e.into_inner());
    let mut conn: Option<Conn> = None;
    let long_ago = Instant::now() - Duration::from_secs(3600);
    let (mut last_try, mut last_send, mut last_ping) = (long_ago, long_ago, long_ago);
    let mut last_err = String::new();
    // `devices`: a poll socket, when to stop listening, what answered
    let mut finding: Option<(Option<UdpSocket>, Instant, Vec<Node>)> = None;
    let mut buf = [0u8; 1024];
    loop {
        let mut s = lock();
        if s.quit {
            return;
        }
        // sleep until something changes, the next send is due, or 5 ms (to read the port)
        let period = Duration::from_secs_f32(1.0 / s.rate.clamp(1.0, 200.0));
        let due = s.lo < s.hi && last_send.elapsed() >= period;
        if !due && s.out.is_empty() && !s.retarget && !s.want_devices {
            s = cv.wait_timeout(s, Duration::from_millis(5)).unwrap_or_else(|e| e.into_inner()).0;
            if s.quit {
                return;
            }
        }
        let now = Instant::now();
        if s.retarget {
            s.retarget = false;
            conn = None;
            s.connected = false;
            s.status = None;
            last_try = long_ago;
            last_err.clear();
        }
        if s.want_devices {
            s.want_devices = false;
            let sock = UdpSocket::bind("0.0.0.0:0").ok().filter(|u| u.set_broadcast(true).is_ok() && u.set_nonblocking(true).is_ok());
            if let Some(u) = &sock {
                let _ = u.send_to(&proto::art_poll(), (Ipv4Addr::BROADCAST, proto::ARTNET_PORT));
            }
            finding = Some((sock, now + Duration::from_millis(800), vec![]));
        }

        // (re)connect, once a second
        if conn.is_none() && now.duration_since(last_try) >= Duration::from_secs(1) {
            last_try = now;
            let target = s.target.clone();
            drop(s);
            let r = connect(&target);
            s = lock();
            match r {
                Ok((c, desc)) => {
                    conn = Some(c);
                    s.connected = true;
                    s.logs.push(format!("sending to {desc}"));
                    s.desc = desc;
                    // a new device (or one that restarted) gets everything
                    s.touch(0, 512);
                    last_ping = long_ago;
                    last_err.clear();
                }
                Err(e) => {
                    if e != last_err {
                        s.logs.push(e.clone());
                        last_err = e;
                    }
                }
            }
        }

        // what to send, taken under the lock
        let out = std::mem::take(&mut s.out);
        let due = s.lo < s.hi && now.duration_since(last_send) >= period;
        let (lo, hi) = if due { (s.lo, s.hi) } else { (0, 0) };
        let uni = s.uni;
        let universe = s.universe;
        if due {
            (s.lo, s.hi) = (0, 0);
        }
        drop(s);

        let mut lost: Option<String> = None;
        let mut status: Option<Status> = None;
        let mut logs: Vec<String> = vec![];
        let mut sent = 0;
        match &mut conn {
            Some(Conn::Serial { port, dec, heard, since, warned }) => {
                let mut w: Vec<u8> = out.concat();
                if due {
                    w.extend(proto::range(lo, &uni[lo..hi]));
                    last_send = now;
                    sent += 1;
                }
                if now.duration_since(last_ping) >= Duration::from_secs(1) {
                    w.extend(proto::encode(b'P', &[]));
                    last_ping = now;
                }
                if !w.is_empty() {
                    if let Err(e) = port.write_all(&w).and_then(|_| port.flush()) {
                        lost = Some(format!("lost the device ({e})"));
                    }
                }
                loop {
                    match port.bytes_to_read() {
                        Ok(0) => break,
                        Ok(n) => {
                            let n = (n as usize).min(buf.len());
                            match port.read(&mut buf[..n]) {
                                Ok(k) => {
                                    for (ty, p) in dec.feed(&buf[..k]) {
                                        *heard = Some(now);
                                        match ty {
                                            b'S' => status = Status::parse(&p),
                                            b'L' => logs.push(String::from_utf8_lossy(&p).into_owned()),
                                            _ => {}
                                        }
                                    }
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => break,
                                Err(e) => {
                                    lost = Some(format!("lost the device ({e})"));
                                    break;
                                }
                            }
                        }
                        Err(e) => {
                            lost = Some(format!("lost the device ({e})"));
                            break;
                        }
                    }
                }
                if heard.is_none() && !*warned && now.duration_since(*since) > Duration::from_secs(4) {
                    *warned = true;
                    logs.push("no answer from the device: is the rpd-dmx firmware on it?".into());
                }
            }
            Some(Conn::Udp { sock, to, seq, nodes }) => {
                // Art-Net: the whole universe each time; at least once a second
                if due || now.duration_since(last_send) >= Duration::from_secs(1) {
                    *seq = if *seq == 255 { 1 } else { *seq + 1 };
                    match sock.send_to(&proto::art_dmx(universe, *seq, &uni), *to) {
                        Ok(_) => sent += 1,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(e) => {
                            // e.g. no network yet: keep trying, say so once
                            let m = format!("art-net: {e}");
                            if m != last_err {
                                logs.push(m.clone());
                                last_err = m;
                            }
                        }
                    }
                    last_send = now;
                }
                // ask who's there every 3 s (the node itself, when sending to one); what node
                // we send to shows in the status
                if now.duration_since(last_ping) >= Duration::from_secs(3) {
                    let _ = sock.send_to(&proto::art_poll(), *to);
                    last_ping = now;
                }
                while let Ok((n, _)) = sock.recv_from(&mut buf) {
                    if let Some(node) = proto::parse_poll_reply(&buf[..n]) {
                        nodes.retain(|(m, _)| m.ip != node.ip);
                        nodes.push((node, now));
                    }
                }
                nodes.retain(|(_, t)| now.duration_since(*t) < Duration::from_secs(10));
                let want = match to {
                    SocketAddr::V4(a) if *a.ip() != Ipv4Addr::BROADCAST => Some(a.ip().octets()),
                    _ => None,
                };
                if let Some((n, _)) = nodes.iter().find(|(n, _)| want.is_none_or(|w| n.ip == w)) {
                    status = Some(Status { ip: n.ip, universe: n.universe, name: n.name.clone(), ..Default::default() });
                }
            }
            None => {}
        }

        // `devices`: collect Art-Net answers, then report
        let mut devices = None;
        if let Some((sock, until, nodes)) = &mut finding {
            if let Some(u) = sock {
                while let Ok((n, _)) = u.recv_from(&mut buf) {
                    if let Some(node) = proto::parse_poll_reply(&buf[..n]) {
                        if !nodes.iter().any(|m| m.ip == node.ip) {
                            nodes.push(node);
                        }
                    }
                }
            }
            if now >= *until {
                let mut v: Vec<(String, String, String)> = serial_ports()
                    .into_iter()
                    .map(|(n, esp, what)| ("usb".into(), n, if esp { "esp32".into() } else { what.replace(' ', "_") }))
                    .collect();
                for n in nodes.iter() {
                    let [a, b, c, d] = n.ip;
                    v.push(("artnet".into(), format!("{a}.{b}.{c}.{d}"), format!("{}_u{}", n.name.replace(' ', "_"), n.universe)));
                }
                devices = Some(v);
                finding = None;
            }
        }

        let mut s = lock();
        s.sent += sent;
        if let Some(st) = status {
            s.status = Some(st);
        }
        s.logs.extend(logs);
        if devices.is_some() {
            s.devices = devices;
        }
        if let Some(e) = lost {
            conn = None;
            s.connected = false;
            s.status = None;
            s.logs.push(e);
            last_try = now;
        }
    }
}
