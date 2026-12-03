//! [netsend] / [netreceive] speaking FUDI over TCP or UDP (and raw bytes with -b).

use super::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("netreceive", NetReceive::new);
    r.insert("netsend", |a, _| {
        let (udp, bin) = flags(a);
        ok(NetSend { udp, bin, tcp: None, udps: None })
    });
}

fn flags(a: &[Atom]) -> (bool, bool) {
    let mut udp = false;
    let mut bin = false;
    for x in a {
        if let Atom::S(s) = x {
            match &**s {
                "-u" => udp = true,
                "-b" => bin = true,
                _ => {}
            }
        }
    }
    // old style: [netsend 1] means udp
    if let Some(Atom::F(f)) = a.first() {
        if a.len() == 1 && *f != 0.0 {
            udp = true;
        }
    }
    (udp, bin)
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

enum NetEv {
    Data(Vec<u8>),
    Conn(isize),
}

struct NetReceive {
    port: u16,
    udp: bool,
    bin: bool,
    rx: Option<Receiver<NetEv>>,
    stop: Arc<AtomicBool>,
    pending: Vec<u8>,
    nconn: isize,
    old: bool,
    from: bool,
}

impl NetReceive {
    fn new(a: &[Atom], _: &mut NewCx) -> Result<Box<dyn Obj>, String> {
        let (mut udp, bin) = flags(a);
        let nums: Vec<f32> = a.iter().filter_map(|x| x.f()).collect();
        let old = matches!(a.first(), Some(Atom::F(_)));
        if old && nums.get(1).copied().unwrap_or(0.0) != 0.0 {
            udp = true;
        }
        let from = a.iter().any(|x| matches!(x, Atom::S(s) if &**s == "-f"));
        let mut o = NetReceive { port: 0, udp, bin, rx: None, stop: Arc::new(AtomicBool::new(false)), pending: vec![], nconn: 0, old, from };
        if let Some(p) = nums.first() {
            if *p > 0.0 {
                o.listen(*p as u16).map_err(|e| format!("port {}: {}", p, e))?;
            }
        }
        ok(o)
    }
    fn listen(&mut self, port: u16) -> std::io::Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::new(AtomicBool::new(false));
        self.port = port;
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let stop = self.stop.clone();
        if self.udp {
            let sock = UdpSocket::bind(("0.0.0.0", port))?;
            sock.set_read_timeout(Some(Duration::from_millis(100)))?;
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 65536];
                while !stop.load(Ordering::Relaxed) {
                    if let Ok((n, _)) = sock.recv_from(&mut buf) {
                        if tx.send(NetEv::Data(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            });
        } else {
            let lst = TcpListener::bind(("0.0.0.0", port))?;
            lst.set_nonblocking(true)?;
            std::thread::spawn(move || {
                let count = Arc::new(AtomicUsize::new(0));
                while !stop.load(Ordering::Relaxed) {
                    match lst.accept() {
                        Ok((mut s, _)) => {
                            let _ = s.set_nonblocking(false);
                            let _ = s.set_read_timeout(Some(Duration::from_millis(100)));
                            let tx = tx.clone();
                            let stop = stop.clone();
                            let count = count.clone();
                            count.fetch_add(1, Ordering::Relaxed);
                            let _ = tx.send(NetEv::Conn(1));
                            std::thread::spawn(move || {
                                let mut buf = vec![0u8; 65536];
                                loop {
                                    if stop.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    match s.read(&mut buf) {
                                        Ok(0) => break,
                                        Ok(n) => {
                                            if tx.send(NetEv::Data(buf[..n].to_vec())).is_err() {
                                                break;
                                            }
                                        }
                                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {}
                                        Err(_) => break,
                                    }
                                }
                                count.fetch_sub(1, Ordering::Relaxed);
                                let _ = tx.send(NetEv::Conn(-1));
                            });
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                }
            });
        }
        Ok(())
    }
}

impl Obj for NetReceive {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1 + (!self.udp) as usize + self.from as usize
    }
    fn wants_tick(&self) -> bool {
        true
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if m.is("listen") {
            let p = m.arg_f(0);
            if p <= 0.0 {
                self.stop.store(true, Ordering::Relaxed);
                self.rx = None;
            } else if let Err(e) = self.listen(p as u16) {
                cx.error(&format!("netreceive: port {}: {}", p, e));
            }
        }
    }
    fn tick(&mut self, cx: &mut Cx) {
        let Some(rx) = &self.rx else { return };
        let mut evs = vec![];
        while let Ok(e) = rx.try_recv() {
            evs.push(e);
        }
        for e in evs {
            match e {
                NetEv::Conn(d) => {
                    self.nconn += d;
                    if !self.udp {
                        cx.outf(1, self.nconn as f32);
                    }
                }
                NetEv::Data(d) => {
                    if self.bin {
                        cx.outlist(0, d.iter().map(|b| Atom::F(*b as f32)).collect());
                        continue;
                    }
                    self.pending.extend_from_slice(&d);
                    // only parse complete messages (up to the last unescaped ';')
                    let mut cut = None;
                    let mut esc = false;
                    for (i, &b) in self.pending.iter().enumerate() {
                        if esc {
                            esc = false;
                        } else if b == b'\\' {
                            esc = true;
                        } else if b == b';' {
                            cut = Some(i + 1);
                        }
                    }
                    if let Some(c) = cut {
                        let chunk: Vec<u8> = self.pending.drain(..c).collect();
                        let text = String::from_utf8_lossy(&chunk);
                        for rec in split_semis(&parse_text(&text)) {
                            let atoms = expand(&rec, &[]);
                            for part in atoms.split(|a| matches!(a, Atom::S(s) if &**s == ",")) {
                                if !part.is_empty() {
                                    cx.out(0, Msg::from_atoms(part.to_vec()));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    fn free(&mut self, _: &mut World) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct NetSend {
    udp: bool,
    bin: bool,
    tcp: Option<TcpStream>,
    udps: Option<UdpSocket>,
}

impl NetSend {
    fn connect(&mut self, host: &str, port: u16) -> std::io::Result<()> {
        let addr = (host, port).to_socket_addrs()?.next().ok_or_else(|| std::io::Error::other("bad address"))?;
        if self.udp {
            let s = UdpSocket::bind("0.0.0.0:0")?;
            s.connect(addr)?;
            self.udps = Some(s);
        } else {
            let s = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
            s.set_nodelay(true)?;
            self.tcp = Some(s);
        }
        Ok(())
    }
    fn connected(&self) -> bool {
        self.tcp.is_some() || self.udps.is_some()
    }
}

impl Obj for NetSend {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "connect" => {
                let host = m.arg_s(0).map(|s| s.to_string()).unwrap_or_else(|| "localhost".into());
                let port = m.arg_f(1) as u16;
                self.tcp = None;
                self.udps = None;
                match self.connect(&host, port) {
                    Ok(()) => cx.outf(0, 1.0),
                    Err(e) => {
                        cx.error(&format!("netsend: {}:{}: {}", host, port, e));
                        cx.outf(0, 0.0);
                    }
                }
            }
            "disconnect" => {
                if self.connected() {
                    self.tcp = None;
                    self.udps = None;
                    cx.outf(0, 0.0);
                }
            }
            "send" => {
                if !self.connected() {
                    cx.error("netsend: not connected");
                    return;
                }
                let bytes: Vec<u8> = if self.bin {
                    m.args.iter().map(|a| a.getf() as i64 as u8).collect()
                } else {
                    fudi(&Msg::from_atoms(m.args.clone())).into_bytes()
                };
                let res = if let Some(s) = &mut self.tcp {
                    s.write_all(&bytes)
                } else if let Some(s) = &self.udps {
                    s.send(&bytes).map(|_| ())
                } else {
                    Ok(())
                };
                if let Err(e) = res {
                    cx.error(&format!("netsend: {}", e));
                    self.tcp = None;
                    self.udps = None;
                    cx.outf(0, 0.0);
                }
            }
            _ => {}
        }
    }
}

#[allow(dead_code)]
fn _unused(_: Sender<NetEv>) {}
