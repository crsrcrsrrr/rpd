//! [netsend] / [netreceive] speaking FUDI over TCP or UDP (and raw bytes with -b), ported
//! from Pd's x_net.c and the socketreceiver in s_inter.c.
//!
//! Sockets are read on their own threads; the engine collects what arrived once per tick
//! (Pd polls its sockets between scheduler ticks too) and parses it the way Pd does:
//! - TCP text: a stream, cut into messages at each `;` not preceded by `\`, per connection;
//! - UDP text: each packet on its own, dropped unless it ends in a newline, and only the
//!   part before its first `;` counts;
//! - binary (-b): UDP packets come out as one list, TCP bytes one float at a time.

use super::*;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Pd's NET_MAXPACKETSIZE
const MAXPACKET: usize = 65536;
/// how often reader threads look at their stop flag
const POLL: Duration = Duration::from_millis(100);

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("netreceive", NetReceive::new);
    r.insert("netsend", NetSend::new);
}

/// Turn a message into FUDI text.
pub fn fudi(m: &Msg) -> String {
    let mut parts: Vec<String> = vec![];
    match &*m.sel {
        "float" | "list" => {}
        s => parts.push(escape(s)),
    }
    for a in &m.args {
        parts.push(match a {
            Atom::F(f) => fmt_g(*f),
            Atom::S(s) => escape(s),
            Atom::P(_) => "(pointer)".to_string(),
        });
    }
    format!("{};\n", parts.join(" "))
}

fn escape(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if matches!(c, ' ' | ';' | ',' | '\\' | '$') {
            o.push('\\');
        }
        o.push(c);
    }
    if o.is_empty() {
        o.push_str("\\ ");
    }
    o
}

/// What `send` puts on the wire: FUDI text with a closing `;`, or the bytes themselves.
fn wire(args: &[Atom], bin: bool) -> Vec<u8> {
    if bin {
        args.iter().map(|a| a.getf() as i64 as u8).collect()
    } else {
        // the atoms as given (Pd's binbuf_gettext): `send list a b` sends "list a b;"
        let parts: Vec<String> = args.iter().map(|a| match a {
            Atom::F(f) => fmt_g(*f),
            Atom::S(s) => escape(s),
            Atom::P(_) => "(pointer)".to_string(),
        }).collect();
        format!("{};\n", parts.join(" ")).into_bytes()
    }
}

/// Pd's sys_sockerror: "what: description (errno)".
fn sockerror(what: &str, e: &std::io::Error) -> String {
    let desc = e.to_string();
    // io::Error prints "Connection refused (os error 111)"; Pd prints "Connection refused (111)"
    let desc = desc.replace("(os error ", "(");
    format!("{}: {}", what, desc)
}

fn addr_list(addr: SocketAddr) -> Vec<Atom> {
    let ip = match addr.ip() {
        // Pd listens dual-stack: IPv4 peers show as ::ffff:a.b.c.d there; it prints the
        // address it got, and so do we
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => v6.to_string(),
    };
    vec![Atom::S(sym(&ip)), Atom::F(addr.port() as f32)]
}

enum NetEv {
    /// connection `id` (0 for UDP) got bytes from `from`
    Data(usize, Vec<u8>, Option<SocketAddr>),
    Open,
    Closed(usize),
}

/// Read a stream until it closes or `stop` is set; report everything to `tx` as `id`.
fn spawn_stream_reader(mut s: TcpStream, id: usize, tx: Sender<NetEv>, stop: Arc<AtomicBool>) {
    let _ = s.set_read_timeout(Some(POLL));
    let peer = s.peer_addr().ok();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; MAXPACKET];
        while !stop.load(Ordering::Relaxed) {
            match s.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(NetEv::Data(id, buf[..n].to_vec(), peer)).is_err() {
                        return;
                    }
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
                Err(_) => break,
            }
        }
        let _ = tx.send(NetEv::Closed(id));
    });
}

fn spawn_udp_reader(sock: UdpSocket, tx: Sender<NetEv>, stop: Arc<AtomicBool>) {
    let _ = sock.set_read_timeout(Some(POLL));
    std::thread::spawn(move || {
        let mut buf = vec![0u8; MAXPACKET];
        while !stop.load(Ordering::Relaxed) {
            if let Ok((n, from)) = sock.recv_from(&mut buf) {
                if tx.send(NetEv::Data(0, buf[..n].to_vec(), Some(from))).is_err() {
                    return;
                }
            }
        }
    });
}

/// The parsing side shared by both objects (Pd's netsend_read / netsend_readbin).
struct Parser {
    udp: bool,
    bin: bool,
    /// incomplete TCP text per connection
    pending: HashMap<usize, Vec<u8>>,
}

/// What a message coming in turns into.
enum Got {
    From(SocketAddr),
    Msg(Vec<Atom>),
    Error(String),
}

impl Parser {
    fn new(udp: bool, bin: bool) -> Parser {
        Parser { udp, bin, pending: HashMap::new() }
    }

    fn data(&mut self, id: usize, d: Vec<u8>, from: Option<SocketAddr>, got: &mut Vec<Got>) {
        if self.bin {
            if let Some(a) = from {
                got.push(Got::From(a));
            }
            let bytes = d.iter().map(|b| Atom::F(*b as f32));
            if self.udp {
                got.push(Got::Msg(bytes.collect()));
            } else {
                got.extend(bytes.map(|a| Got::Msg(vec![a])));
            }
            return;
        }
        if self.udp {
            let mut d = d;
            d.truncate(MAXPACKET - 1);
            if d.last() != Some(&b'\n') {
                return; // Pd drops packets that don't end in a newline
            }
            if let Some(i) = d.iter().position(|&b| b == b';') {
                d.truncate(i);
            }
            if let Some(a) = from {
                got.push(Got::From(a));
            }
            Self::text(&String::from_utf8_lossy(&d), got);
            return;
        }
        let buf = self.pending.entry(id).or_default();
        buf.extend_from_slice(&d);
        loop {
            // a `;` not preceded by `\` ends a message (Pd doesn't look further back either)
            let cut = (0..buf.len()).find(|&i| buf[i] == b';' && (i == 0 || buf[i - 1] != b'\\'));
            let Some(c) = cut else { break };
            let chunk: Vec<u8> = buf.drain(..=c).collect();
            if let Some(a) = from {
                got.push(Got::From(a));
            }
            Self::text(&String::from_utf8_lossy(&chunk), got);
        }
    }

    fn closed(&mut self, id: usize) {
        self.pending.remove(&id);
    }

    fn text(t: &str, got: &mut Vec<Got>) {
        let atoms = parse_fudi(t);
        for part in atoms.split(|a| matches!(a, TAtom::Semi | TAtom::Comma)) {
            if part.is_empty() {
                continue;
            }
            if part.iter().any(|a| matches!(a, TAtom::Dollar(_) | TAtom::DollSym(_))) {
                got.push(Got::Error("netreceive: got dollar sign in message".into()));
                continue;
            }
            got.push(Got::Msg(expand(part, &[])));
        }
    }
}

// ------------------------------------------------------------------ netreceive

struct NetReceive {
    udp: bool,
    bin: bool,
    /// [netreceive port 0 old]: messages go to receivers by name, no message outlet
    old: bool,
    from: bool,
    rx: Option<Receiver<NetEv>>,
    stop: Arc<AtomicBool>,
    parser: Parser,
    /// open TCP connections, for `send`
    conns: Arc<Mutex<Vec<(usize, TcpStream)>>>,
    nconn: usize,
}

impl NetReceive {
    fn new(a: &[Atom], cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let (mut udp, mut bin, mut old, mut from) = (false, false, false, false);
        let mut rest: Vec<Atom> = vec![];
        if let Some(Atom::F(_)) = a.first() {
            // old style: [netreceive port udp old]
            udp = a.get(1).map(|x| x.getf() != 0.0).unwrap_or(false);
            old = matches!(a.get(2), Some(Atom::S(s)) if &**s == "old");
            rest.push(a[0].clone());
        } else {
            let mut i = 0;
            while let Some(Atom::S(s)) = a.get(i) {
                if !s.starts_with('-') {
                    break;
                }
                match &**s {
                    "-b" => bin = true,
                    "-u" => udp = true,
                    "-f" => from = true,
                    _ => cx.w.error(&format!("netreceive: unknown flag ... {}", fmt_atoms(&a[i..]))),
                }
                i += 1;
            }
            rest.extend_from_slice(&a[i..]);
        }
        let mut o = NetReceive { udp, bin, old, from, rx: None, stop: Arc::new(AtomicBool::new(false)), parser: Parser::new(udp, bin), conns: Arc::new(Mutex::new(vec![])), nconn: 0 };
        if let Err(e) = o.listen(&rest, &mut |m| cx.w.error(m)) {
            cx.w.error(&e);
        }
        ok(o)
    }

    fn msg_outlet(&self) -> Option<usize> {
        (!self.old).then_some(0)
    }
    fn conn_outlet(&self) -> Option<usize> {
        (!self.udp).then(|| !self.old as usize)
    }
    fn from_outlet(&self) -> Option<usize> {
        self.from.then(|| !self.old as usize + !self.udp as usize)
    }

    /// Close everything (Pd's netreceive_closeall).
    fn close_all(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::new(AtomicBool::new(false));
        for (_, s) in self.conns.lock().unwrap().drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
        self.rx = None;
        self.parser = Parser::new(self.udp, self.bin);
        self.nconn = 0;
    }

    /// `listen port [host]`: host is an address to listen on, or a multicast group to join.
    fn listen(&mut self, a: &[Atom], warn: &mut dyn FnMut(&str)) -> Result<(), String> {
        self.close_all();
        let mut it = a.iter().peekable();
        let port = match it.peek() {
            Some(Atom::F(f)) => {
                let p = *f as i64;
                it.next();
                p
            }
            _ => 0,
        };
        let host = match it.peek() {
            Some(Atom::S(s)) => {
                let h = s.to_string();
                it.next();
                Some(h)
            }
            _ => None,
        };
        let extra: Vec<Atom> = it.cloned().collect();
        if !extra.is_empty() {
            // reported like Pd, but listening goes ahead
            warn(&format!("netreceive: extra arguments ignored: {}", fmt_atoms(&extra)));
        }
        if port <= 0 || port > 65535 {
            return Ok(());
        }
        let port = port as u16;
        let ip: IpAddr = match &host {
            None => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            Some(h) => (h.as_str(), port).to_socket_addrs().ok().and_then(|mut v| v.find(|a| a.is_ipv4()).or_else(|| (h.as_str(), port).to_socket_addrs().ok()?.next())).map(|a| a.ip()).ok_or_else(|| format!("netreceive: bad host or port? {}", h))?,
        };
        let multicast = ip.is_multicast();
        let (tx, rx) = channel();
        let stop = self.stop.clone();
        let failed = |e: std::io::Error| format!("netreceive: listen failed: {}", sockerror("", &e).trim_start_matches(": "));
        if self.udp {
            let bind_ip = if multicast {
                if ip.is_ipv4() { IpAddr::V4(Ipv4Addr::UNSPECIFIED) } else { IpAddr::V6(Ipv6Addr::UNSPECIFIED) }
            } else {
                ip
            };
            let sock = bind_udp(SocketAddr::new(bind_ip, port)).map_err(failed)?;
            if multicast {
                let r = match ip {
                    IpAddr::V4(g) => sock.join_multicast_v4(&g, &Ipv4Addr::UNSPECIFIED),
                    IpAddr::V6(g) => sock.join_multicast_v6(&g, 0),
                };
                if let Err(e) = r {
                    warn(&format!("netreceive: joining multicast group {} failed: {}", host.as_deref().unwrap_or(""), sockerror("", &e).trim_start_matches(": ")));
                }
            }
            spawn_udp_reader(sock, tx, stop);
        } else {
            let lst = bind_tcp(SocketAddr::new(ip, port)).map_err(failed)?;
            lst.set_nonblocking(true).map_err(failed)?;
            let conns = self.conns.clone();
            std::thread::spawn(move || {
                let mut next = 1usize;
                while !stop.load(Ordering::Relaxed) {
                    match lst.accept() {
                        Ok((s, _)) => {
                            let _ = s.set_nonblocking(false);
                            let _ = s.set_nodelay(true);
                            let id = next;
                            next += 1;
                            if let Ok(w) = s.try_clone() {
                                conns.lock().unwrap().push((id, w));
                            }
                            if tx.send(NetEv::Open).is_err() {
                                break;
                            }
                            spawn_stream_reader(s, id, tx.clone(), stop.clone());
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(1)),
                    }
                }
            });
        }
        self.rx = Some(rx);
        Ok(())
    }
}

/// Like Pd: SO_REUSEADDR, and the "any" address dual-stack (IPv6 socket taking IPv4 too).
fn bind_udp(a: SocketAddr) -> std::io::Result<UdpSocket> {
    match UdpSocket::bind(a) {
        Ok(s) => Ok(s),
        // no IPv6 here: plain IPv4 "any"
        Err(_) if a.ip() == IpAddr::V6(Ipv6Addr::UNSPECIFIED) => UdpSocket::bind((Ipv4Addr::UNSPECIFIED, a.port())),
        Err(e) => Err(e),
    }
}

fn bind_tcp(a: SocketAddr) -> std::io::Result<TcpListener> {
    match TcpListener::bind(a) {
        Ok(s) => Ok(s),
        Err(_) if a.ip() == IpAddr::V6(Ipv6Addr::UNSPECIFIED) => TcpListener::bind((Ipv4Addr::UNSPECIFIED, a.port())),
        Err(e) => Err(e),
    }
}

impl Obj for NetReceive {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        !self.old as usize + !self.udp as usize + self.from as usize
    }
    fn wants_tick(&self) -> bool {
        true
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "listen" => {
                let mut warns = vec![];
                let r = self.listen(&m.args, &mut |w| warns.push(w.to_string()));
                for w in warns {
                    cx.error(&w);
                }
                if let Err(e) = r {
                    cx.error(&e);
                }
                // closeall reports the (now zero) connections
                if let Some(o) = self.conn_outlet() {
                    cx.outf(o, 0.0);
                }
            }
            "send" | "list" | "float" | "symbol" => {
                if self.udp {
                    cx.error("netreceive: 'send' only works for TCP");
                    return;
                }
                let args: Vec<Atom> = if &*m.sel == "send" || &*m.sel == "list" || &*m.sel == "float" { m.args.clone() } else { std::iter::once(Atom::S(m.sel.clone())).chain(m.args.iter().cloned()).collect() };
                let bytes = wire(&args, self.bin);
                for (_, s) in self.conns.lock().unwrap().iter_mut() {
                    if s.write_all(&bytes).is_err() {
                        cx.error("netreceive: send message failed");
                    }
                }
            }
            s => cx.error(&format!("netreceive: no method for '{}'", s)),
        }
    }
    fn tick(&mut self, cx: &mut Cx) {
        let Some(rx) = &self.rx else { return };
        let evs: Vec<NetEv> = rx.try_iter().collect();
        let mut got = vec![];
        for e in evs {
            match e {
                NetEv::Open => {
                    self.nconn += 1;
                    if let Some(o) = self.conn_outlet() {
                        cx.outf(o, self.nconn as f32);
                    }
                }
                NetEv::Closed(id) => {
                    self.parser.closed(id);
                    self.conns.lock().unwrap().retain(|c| c.0 != id);
                    self.nconn = self.nconn.saturating_sub(1);
                    if let Some(o) = self.conn_outlet() {
                        cx.outf(o, self.nconn as f32);
                    }
                }
                NetEv::Data(id, d, from) => {
                    got.clear();
                    self.parser.data(id, d, from, &mut got);
                    for g in got.drain(..) {
                        match g {
                            Got::From(a) => {
                                if let Some(o) = self.from_outlet() {
                                    cx.outlist(o, addr_list(a));
                                }
                            }
                            Got::Error(e) => cx.error(&e),
                            Got::Msg(mut atoms) => match self.msg_outlet() {
                                // a UDP -b packet is always a list, even of one byte
                                Some(o) if self.bin && self.udp => cx.outlist(o, atoms),
                                Some(o) => cx.out(o, Msg::from_atoms(atoms)),
                                None => {
                                    // old style: "name message;" goes to whatever is bound to name
                                    if atoms.is_empty() {
                                        continue;
                                    }
                                    match atoms.remove(0) {
                                        Atom::S(name) => cx.send(name, Msg::from_atoms(atoms)),
                                        _ => {}
                                    }
                                }
                            },
                        }
                    }
                }
            }
        }
    }
    fn free(&mut self, _: &mut World) {
        self.close_all();
    }
}

// --------------------------------------------------------------------- netsend

struct NetSend {
    udp: bool,
    bin: bool,
    tcp: Option<TcpStream>,
    udps: Option<(UdpSocket, SocketAddr)>,
    /// connect timeout, seconds (Pd's default 10)
    timeout: f64,
    rx: Option<Receiver<NetEv>>,
    stop: Arc<AtomicBool>,
    parser: Parser,
}

impl NetSend {
    fn new(a: &[Atom], cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let (mut udp, mut bin) = (false, false);
        let mut i = 0;
        if let Some(Atom::F(f)) = a.first() {
            udp = *f != 0.0;
            i = a.len();
        } else {
            while let Some(Atom::S(s)) = a.get(i) {
                if !s.starts_with('-') {
                    break;
                }
                match &**s {
                    "-b" => bin = true,
                    "-u" => udp = true,
                    _ => cx.w.error(&format!("netsend: unknown flag ... {}", fmt_atoms(&a[i..]))),
                }
                i += 1;
            }
        }
        if i < a.len() {
            cx.w.error(&format!("netsend: extra arguments ignored: {}", fmt_atoms(&a[i..])));
        }
        ok(NetSend { udp, bin, tcp: None, udps: None, timeout: 10.0, rx: None, stop: Arc::new(AtomicBool::new(false)), parser: Parser::new(udp, bin) })
    }

    fn connected(&self) -> bool {
        self.tcp.is_some() || self.udps.is_some()
    }

    fn connect(&mut self, a: &[Atom], cx: &mut Cx) {
        let (Some(Atom::S(host)), Some(Atom::F(port))) = (a.first(), a.get(1)) else {
            cx.error("netsend: bad connect arguments");
            return;
        };
        if a.len() > 2 && !matches!(a[2], Atom::F(_)) {
            cx.error("netsend: bad connect arguments");
            return;
        }
        let sport = a.get(2).map(|x| x.getf() as u16).unwrap_or(0);
        if self.connected() {
            cx.error("netsend: already connected");
            return;
        }
        let port = *port as u16;
        let addrs: Vec<SocketAddr> = match (host.as_ref(), port).to_socket_addrs() {
            Ok(v) => {
                // IPv4 first, as Pd
                let mut v: Vec<SocketAddr> = v.collect();
                v.sort_by_key(|a| !a.is_ipv4());
                v
            }
            Err(e) => {
                cx.error(&format!("netsend: bad host or port? {}", e));
                return;
            }
        };
        let Some(&addr) = addrs.first() else {
            cx.error("netsend: bad host or port? no address");
            return;
        };
        let local = if addr.is_ipv4() { SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), sport) } else { SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), sport) };
        self.stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        if self.udp {
            let s = match UdpSocket::bind(local) {
                Ok(s) => s,
                Err(e) => {
                    cx.error(&sockerror("setting source port", &e));
                    return;
                }
            };
            let _ = s.set_broadcast(true);
            if let Ok(r) = s.try_clone() {
                spawn_udp_reader(r, tx, self.stop.clone());
            }
            self.udps = Some((s, addr));
        } else {
            let t = Duration::from_secs_f64(self.timeout.max(0.001));
            if sport != 0 {
                // a source port needs the socket bound before connecting, which std can't do
                cx.error("netsend: source port is only supported with -u");
            }
            let r = TcpStream::connect_timeout(&addr, t);
            let s = match r {
                Ok(s) => s,
                Err(e) => {
                    cx.error(&sockerror("connecting stream socket", &e));
                    // output 0 on connection failure so the user can easily retry in a loop
                    cx.outf(0, 0.0);
                    return;
                }
            };
            let _ = s.set_nodelay(true);
            if let Ok(r) = s.try_clone() {
                spawn_stream_reader(r, 1, tx, self.stop.clone());
            }
            self.tcp = Some(s);
        }
        self.parser = Parser::new(self.udp, self.bin);
        self.rx = Some(rx);
        cx.outf(0, 1.0);
    }

    fn disconnect(&mut self, cx: &mut Cx) {
        if self.connected() {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(s) = self.tcp.take() {
                let _ = s.shutdown(Shutdown::Both);
            }
            self.udps = None;
            self.rx = None;
            cx.outf(0, 0.0);
        }
    }
}

impl Obj for NetSend {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn wants_tick(&self) -> bool {
        true
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "connect" => self.connect(&m.args, cx),
            "disconnect" => self.disconnect(cx),
            "send" => {
                // not connected: nothing, silently (as Pd)
                let bytes = wire(&m.args, self.bin);
                let res = if let Some(s) = &mut self.tcp {
                    s.write_all(&bytes)
                } else if let Some((s, a)) = &self.udps {
                    s.send_to(&bytes, *a).map(|_| ())
                } else {
                    return;
                };
                if let Err(e) = res {
                    cx.error(&sockerror("send", &e));
                    self.disconnect(cx);
                }
            }
            "timeout" => {
                let t = m.arg_f(0);
                if t >= 0.0 {
                    self.timeout = t as f64 * 0.001;
                }
            }
            s => cx.error(&format!("netsend: no method for '{}'", s)),
        }
    }
    /// replies from the other end come out of the right outlet
    fn tick(&mut self, cx: &mut Cx) {
        let Some(rx) = &self.rx else { return };
        let evs: Vec<NetEv> = rx.try_iter().collect();
        let mut got = vec![];
        for e in evs {
            match e {
                NetEv::Data(id, d, from) => {
                    self.parser.data(id, d, from, &mut got);
                    for g in got.drain(..) {
                        match g {
                            Got::Msg(atoms) if self.bin && self.udp => cx.outlist(1, atoms),
                            Got::Msg(atoms) => cx.out(1, Msg::from_atoms(atoms)),
                            Got::Error(e) => cx.error(&e),
                            Got::From(_) => {}
                        }
                    }
                }
                // the other end hung up
                NetEv::Closed(_) => {
                    self.disconnect(cx);
                    return;
                }
                NetEv::Open => {}
            }
        }
    }
    fn free(&mut self, _: &mut World) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(s) = self.tcp.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn fmt_atoms(a: &[Atom]) -> String {
    a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ")
}
