//! The peer node: one per rpd, shared by every [peer] box.  Modelled on LocalSend's
//! protocol (v2): on the local network peers announce themselves by UDP multicast and
//! answer with an HTTP `register`; a sender proposes files with `prepare-upload` (each
//! with its size and sha256), the receiver accepts or declines (the request waits for the
//! answer), and an accepted session gets a token per file for `upload`.  Over the internet
//! the same messages go through a relay room (room.rs) on a public MQTT broker, sealed
//! with a key made from the room's code.

use crate::bundle::{self, Item};
use crate::mqtt;
use crate::room::Room;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

pub const VERSION: &str = "1.0";
/// the multicast group and port (LocalSend's are 224.0.0.167:53317: next to them, not on them)
pub const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 168);
pub const PORT: u16 = 53319;
pub const API: &str = "/api/rpd-peer/v1";
/// relay brokers, tried in turn (any MQTT 3.1.1 broker will do: `relay host:port`)
pub const BROKERS: &[&str] = &["broker.emqx.io:1883", "test.mosquitto.org:1883", "broker.hivemq.com:1883"];
/// how long a sender waits for the other side to accept
pub const ANSWER_WAIT: Duration = Duration::from_secs(120);
const CHUNK: usize = 192 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub alias: String,
    pub version: String,
    #[serde(default)]
    pub device_model: Option<String>,
    #[serde(default)]
    pub device_type: Option<String>,
    pub fingerprint: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub protocol: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMeta {
    pub id: String,
    pub file_name: String,
    pub size: u64,
    #[serde(default)]
    pub file_type: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Announce {
    #[serde(flatten)]
    info: Info,
    announce: bool,
}

#[derive(Serialize, Deserialize)]
struct Prepare {
    info: Info,
    files: HashMap<String, FileMeta>,
    /// an invitation to edit the patch together: the share's id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    live: Option<String>,
}

/// A shared patch's new state (LAN: POST /live; relay: t "live", text in the raw part).
#[derive(Serialize, Deserialize)]
struct LiveMsg {
    info: Info,
    share: String,
    seq: u64,
    text: String,
    /// the state it was made from (its hash): the base for merging
    #[serde(default)]
    parent: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Prepared {
    session_id: String,
    files: HashMap<String, String>,
}

/// A message through the relay (the LAN uses HTTP for the same steps).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RMsg {
    pub t: String,
    pub from: Option<Info>,
    #[serde(default)]
    pub announce: bool,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub files: Vec<FileMeta>,
    #[serde(default)]
    pub tokens: HashMap<String, String>,
    #[serde(default)]
    pub accept: bool,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub offset: u64,
    /// offer: an invitation to edit together (the share's id); live: the share
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Where {
    Lan(SocketAddr),
    Relay,
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub info: Info,
    pub at: Where,
    pub seen: Instant,
}

#[derive(Clone, Debug)]
pub enum Event {
    Peers,
    Offer { from: String, main: String, files: usize, bytes: u64 },
    Received { from: String, file: PathBuf, dir: PathBuf },
    Sent { to: String, main: String, files: usize },
    Declined { to: String, main: String },
    Code(String),
    /// a patch is now shared live: (patch, folder, with whom)
    Live { main: String, dir: PathBuf, with: String },
    Status(String),
    Error(String),
}

type Reply = Box<dyn FnOnce(Option<(String, HashMap<String, String>)>) + Send>;

pub struct Offer {
    pub from: String,
    from_fp: String,
    live: Option<String>,
    pub main: String,
    pub files: Vec<FileMeta>,
    reply: Option<Reply>,
}

struct RecvFile {
    meta: FileMeta,
    token: String,
    data: Vec<u8>,
    done: bool,
}

struct Session {
    from: String,
    from_fp: String,
    live: Option<String>,
    files: Vec<RecvFile>,
}

/// A patch edited together: its file here, who else has it, and the newest state seen.
/// States are ordered by (seq, fingerprint of whoever made it), the larger one newer; each
/// names the state it was made from, so the editor can merge it with changes made here
/// meanwhile (rpd's src/gui/merge.rs).
pub struct Share {
    pub path: PathBuf,
    pub members: Vec<String>,
    seq: u64,
    by: String,
    /// the state the editor has here (a whole .pd file): what local changes are made from
    cur: String,
    /// recent states by hash, sent or received: the bases states from others name
    known: std::collections::VecDeque<(String, String)>,
}

impl Share {
    fn new(path: PathBuf, members: Vec<String>, text: String) -> Share {
        let mut s = Share { path, members, seq: 0, by: String::new(), cur: String::new(), known: Default::default() };
        s.keep(&text);
        s.cur = text;
        s
    }
    fn keep(&mut self, text: &str) {
        let h = state_hash(text);
        if !self.known.iter().any(|(k, _)| *k == h) {
            self.known.push_back((h, text.to_string()));
            if self.known.len() > 64 {
                self.known.pop_front();
            }
        }
    }
    fn state(&self, hash: &str) -> Option<&String> {
        self.known.iter().find(|(k, _)| k == hash).map(|(_, t)| t)
    }
}

/// a state's name: the hash of the patch without its first line (each side keeps its own
/// window placement there)
fn state_hash(text: &str) -> String {
    bundle::hex(&<sha2::Sha256 as sha2::Digest>::digest(body_of(text).as_bytes())[..12])
}

#[derive(Default)]
pub struct State {
    pub peers: HashMap<String, Peer>,
    pub offers: Vec<Offer>,
    sessions: HashMap<String, Session>,
    subs: Vec<Weak<Mutex<Vec<Event>>>>,
    pub room: Option<Arc<Room>>,
    /// replies a sender waits for (relay), by session
    waiting: HashMap<String, Sender<RMsg>>,
    pub auto: bool,
    pub status: String,
    /// shared patches by id
    pub shares: HashMap<String, Share>,
    /// changes for the editor: (path, text, the state it was made from)
    pub to_editor: std::collections::VecDeque<(PathBuf, String, Option<String>)>,
}

pub struct Node {
    pub me: Mutex<Info>,
    pub st: Mutex<State>,
    pub inbox: PathBuf,
}

static NODE: OnceLock<Arc<Node>> = OnceLock::new();

pub fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).expect("no random numbers");
    bundle::hex(&b)
}

fn config_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support/rpd"))
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("rpd"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home.map(|h| h.join(".config"))).map(|d| d.join("rpd"))
    }
}

/// this machine's lasting fingerprint (a random id kept in <config>/rpd/peer-id)
fn fingerprint() -> String {
    if let Ok(f) = std::env::var("RPD_PEER_ID") {
        return f;
    }
    let path = config_dir().map(|d| d.join("peer-id"));
    if let Some(p) = &path {
        if let Ok(s) = std::fs::read_to_string(p) {
            let s = s.trim().to_string();
            if s.len() >= 16 {
                return s;
            }
        }
    }
    let f = random_hex(16);
    if let Some(p) = &path {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, &f);
    }
    f
}

pub fn hostname() -> String {
    for v in ["RPD_PEER_ALIAS", "HOSTNAME", "COMPUTERNAME"] {
        if let Ok(h) = std::env::var(v) {
            if !h.is_empty() {
                return h;
            }
        }
    }
    std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "rpd".into())
}

/// The node, started the first time (its threads: multicast, HTTP server).
pub fn node(alias: Option<&str>) -> Arc<Node> {
    NODE.get_or_init(|| {
        let n = Arc::new(Node {
            me: Mutex::new(Info {
                alias: alias.map(String::from).unwrap_or_else(hostname),
                version: VERSION.into(),
                device_model: Some("rpd".into()),
                device_type: Some("desktop".into()),
                fingerprint: fingerprint(),
                port: 0,
                protocol: "http".into(),
            }),
            st: Mutex::new(State::default()),
            inbox: bundle::inbox(),
        });
        n.clone().start_lan();
        n
    })
    .clone()
}

impl Node {
    pub fn me(&self) -> Info {
        self.me.lock().unwrap().clone()
    }

    pub fn subscribe(&self, q: &Arc<Mutex<Vec<Event>>>) {
        let mut st = self.st.lock().unwrap();
        st.subs.retain(|w| w.strong_count() > 0);
        st.subs.push(Arc::downgrade(q));
    }

    pub fn emit(&self, e: Event) {
        let st = self.st.lock().unwrap();
        Self::emit_in(&st, e);
    }
    fn emit_in(st: &State, e: Event) {
        for w in &st.subs {
            if let Some(q) = w.upgrade() {
                q.lock().unwrap().push(e.clone());
            }
        }
    }

    fn saw(&self, info: Info, at: Where) {
        if info.fingerprint == self.me().fingerprint {
            return;
        }
        let mut st = self.st.lock().unwrap();
        let new = match st.peers.get(&info.fingerprint) {
            Some(p) => p.info.alias != info.alias || (p.at != at && !matches!(p.at, Where::Lan(_))),
            None => true,
        };
        // a peer seen on the LAN stays a LAN peer (faster) while it is
        let at = match (st.peers.get(&info.fingerprint), &at) {
            (Some(Peer { at: Where::Lan(a), seen, .. }), Where::Relay) if seen.elapsed() < Duration::from_secs(60) => Where::Lan(*a),
            _ => at,
        };
        st.peers.insert(info.fingerprint.clone(), Peer { info, at, seen: Instant::now() });
        if new {
            Self::emit_in(&st, Event::Peers);
        }
    }

    /// drop peers not heard from lately
    pub fn expire(&self) {
        let mut st = self.st.lock().unwrap();
        let n = st.peers.len();
        st.peers.retain(|_, p| p.seen.elapsed() < Duration::from_secs(if p.at == Where::Relay { 100 } else { 75 }));
        if st.peers.len() != n {
            Self::emit_in(&st, Event::Peers);
        }
    }

    /// peers, in a lasting order (by alias)
    pub fn peer_list(&self) -> Vec<Peer> {
        let st = self.st.lock().unwrap();
        let mut v: Vec<Peer> = st.peers.values().cloned().collect();
        v.sort_by(|a, b| a.info.alias.to_lowercase().cmp(&b.info.alias.to_lowercase()).then(a.info.fingerprint.cmp(&b.info.fingerprint)));
        v
    }

    /// a peer by its number in peer_list (from 1), its alias or its fingerprint
    pub fn find_peer(&self, who: &str) -> Option<Peer> {
        let v = self.peer_list();
        if let Ok(k) = who.parse::<usize>() {
            return v.get(k.wrapping_sub(1)).cloned();
        }
        v.iter().find(|p| p.info.alias == who || p.info.fingerprint == who).cloned().or_else(|| v.into_iter().find(|p| p.info.alias.eq_ignore_ascii_case(who)))
    }

    // ------------------------------------------------------------ LAN

    fn start_lan(self: Arc<Self>) {
        // (tests: only the relay)
        if std::env::var_os("RPD_PEER_NOLAN").is_some() {
            return;
        }
        // the HTTP server: the usual port, or any if it is taken (two rpds on one machine)
        let l = TcpListener::bind(("0.0.0.0", PORT)).or_else(|_| TcpListener::bind(("0.0.0.0", 0)));
        match l {
            Ok(l) => {
                self.me.lock().unwrap().port = l.local_addr().map(|a| a.port()).unwrap_or(PORT);
                let n = self.clone();
                std::thread::Builder::new()
                    .name("peer-http".into())
                    .spawn(move || {
                        for c in l.incoming().flatten() {
                            let n = n.clone();
                            std::thread::spawn(move || n.serve(c));
                        }
                    })
                    .ok();
            }
            Err(e) => self.emit(Event::Error(format!("no HTTP port: {e}"))),
        }
        let n = self.clone();
        std::thread::Builder::new().name("peer-mcast".into()).spawn(move || n.multicast()).ok();
    }

    fn mcast_socket() -> std::io::Result<UdpSocket> {
        use socket2::{Domain, Protocol, Socket, Type};
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        s.set_reuse_address(true)?;
        #[cfg(unix)]
        s.set_reuse_port(true)?;
        s.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT)).into())?;
        s.join_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED)?;
        s.set_multicast_loop_v4(true)?;
        s.set_read_timeout(Some(Duration::from_secs(1)))?;
        Ok(s.into())
    }

    fn announce(&self, sock: &UdpSocket, announce: bool) {
        let a = Announce { info: self.me(), announce };
        if let Ok(j) = serde_json::to_vec(&a) {
            let _ = sock.send_to(&j, SocketAddrV4::new(GROUP, PORT));
        }
    }

    fn multicast(self: Arc<Self>) {
        let sock = match Self::mcast_socket() {
            Ok(s) => s,
            Err(e) => return self.emit(Event::Error(format!("no local network discovery: {e}"))),
        };
        let mut last = Instant::now() - Duration::from_secs(3600);
        let mut buf = vec![0u8; 8192];
        loop {
            if last.elapsed() > Duration::from_secs(20) {
                self.announce(&sock, true);
                last = Instant::now();
                self.expire();
            }
            let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
            let Ok(a) = serde_json::from_slice::<Announce>(&buf[..n]) else { continue };
            if a.info.fingerprint == self.me().fingerprint {
                continue;
            }
            let addr = SocketAddr::new(from.ip(), a.info.port);
            self.saw(a.info.clone(), Where::Lan(addr));
            if a.announce {
                // answer by HTTP (LocalSend's way); by multicast if that fails
                let me = self.clone();
                let s2 = sock.try_clone().ok();
                std::thread::spawn(move || {
                    let body = serde_json::to_vec(&me.me()).unwrap();
                    if http(addr, "POST", &format!("{API}/register"), &body, Duration::from_secs(4)).is_err() {
                        if let Some(s) = s2 {
                            me.announce(&s, false);
                        }
                    }
                });
            }
        }
    }

    /// `connect ip[:port]`: register with a peer by its address (anywhere it can be reached)
    pub fn connect(self: &Arc<Self>, addr: &str) {
        let n = self.clone();
        let addr = addr.to_string();
        std::thread::spawn(move || {
            let a = if addr.contains(':') { addr.clone() } else { format!("{addr}:{PORT}") };
            let Some(sa) = std::net::ToSocketAddrs::to_socket_addrs(&a).ok().and_then(|mut i| i.next()) else {
                return n.emit(Event::Error(format!("{addr}: no such address")));
            };
            let body = serde_json::to_vec(&n.me()).unwrap();
            match http(sa, "POST", &format!("{API}/register"), &body, Duration::from_secs(6)) {
                Ok((200, b)) => match serde_json::from_slice::<Info>(&b) {
                    Ok(mut i) => {
                        i.port = sa.port();
                        n.saw(i, Where::Lan(sa))
                    }
                    Err(_) => n.emit(Event::Error(format!("{addr}: not an rpd peer"))),
                },
                Ok((s, _)) => n.emit(Event::Error(format!("{addr}: answered {s}"))),
                Err(e) => n.emit(Event::Error(format!("{addr}: {e}"))),
            }
        });
    }

    fn serve(self: Arc<Self>, mut c: TcpStream) {
        let peer_ip = c.peer_addr().map(|a| a.ip()).unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        c.set_read_timeout(Some(Duration::from_secs(30))).ok();
        let Ok((method, target, body)) = read_request(&mut c) else { return };
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let q: HashMap<&str, &str> = query.split('&').filter_map(|kv| kv.split_once('=')).collect();
        let Some(route) = path.strip_prefix(API) else { return respond(&mut c, 404, b"") };
        let (status, out): (u16, Vec<u8>) = match (method.as_str(), route) {
            ("GET", "/info") => (200, serde_json::to_vec(&self.me()).unwrap()),
            ("POST", "/register") => match serde_json::from_slice::<Info>(&body) {
                Ok(i) => {
                    let port = i.port;
                    self.saw(i, Where::Lan(SocketAddr::new(peer_ip, port)));
                    (200, serde_json::to_vec(&self.me()).unwrap())
                }
                Err(_) => (400, vec![]),
            },
            ("POST", "/prepare-upload") => match serde_json::from_slice::<Prepare>(&body) {
                Ok(p) => {
                    let port = p.info.port;
                    self.saw(p.info.clone(), Where::Lan(SocketAddr::new(peer_ip, port)));
                    let mut files: Vec<FileMeta> = p.files.into_values().collect();
                    files.sort_by_key(|f| f.id.trim_start_matches(|c: char| !c.is_ascii_digit()).parse::<u64>().unwrap_or(u64::MAX));
                    if files.is_empty() {
                        (204, vec![])
                    } else {
                        let (tx, rx) = channel();
                        self.offer(p.info.alias.clone(), p.info.fingerprint.clone(), p.live.clone(), files, Box::new(move |r| {
                            let _ = tx.send(r);
                        }));
                        match rx.recv_timeout(ANSWER_WAIT) {
                            Ok(Some((sid, tokens))) => (200, serde_json::to_vec(&Prepared { session_id: sid, files: tokens }).unwrap()),
                            _ => (403, vec![]),
                        }
                    }
                }
                Err(_) => (400, vec![]),
            },
            ("POST", "/upload") => {
                let (Some(s), Some(f), Some(t)) = (q.get("sessionId"), q.get("fileId"), q.get("token")) else { return respond(&mut c, 400, b"") };
                (self.chunk(s, f, t, 0, &body, true), vec![])
            }
            ("POST", "/live") => match serde_json::from_slice::<LiveMsg>(&body) {
                Ok(m) => (if self.live_in(&m.info.fingerprint, &m.share, m.seq, m.text, &m.parent) { 200 } else { 403 }, vec![]),
                Err(_) => (400, vec![]),
            },
            ("POST", "/cancel") => {
                if let Some(s) = q.get("sessionId") {
                    self.st.lock().unwrap().sessions.remove(*s);
                }
                (200, vec![])
            }
            _ => (404, vec![]),
        };
        respond(&mut c, status, &out);
    }

    // ------------------------------------------------------------ receiving

    /// An offer came: ask (or take it, with `auto 1`).
    fn offer(&self, from: String, from_fp: String, live: Option<String>, files: Vec<FileMeta>, reply: Reply) {
        let main = files.first().map(|f| f.file_name.clone()).unwrap_or_default();
        let bytes = files.iter().map(|f| f.size).sum();
        let n = files.len();
        let auto = {
            let mut st = self.st.lock().unwrap();
            st.offers.push(Offer { from: from.clone(), from_fp, live, main: main.clone(), files, reply: Some(reply) });
            st.auto
        };
        if auto {
            self.decide(true);
        } else {
            self.emit(Event::Offer { from, main, files: n, bytes });
        }
    }

    /// Accept or decline the oldest offer.
    pub fn decide(&self, yes: bool) -> bool {
        let mut st = self.st.lock().unwrap();
        if st.offers.is_empty() {
            return false;
        }
        let mut o = st.offers.remove(0);
        let reply = o.reply.take().unwrap();
        if !yes {
            drop(st);
            reply(None);
            return true;
        }
        let sid = random_hex(12);
        let mut tokens = HashMap::new();
        let files = o
            .files
            .iter()
            .filter(|f| bundle::safe_rel(&f.file_name).is_some())
            .map(|f| {
                let t = random_hex(12);
                tokens.insert(f.id.clone(), t.clone());
                RecvFile { meta: f.clone(), token: t, data: vec![], done: false }
            })
            .collect();
        st.sessions.insert(sid.clone(), Session { from: o.from.clone(), from_fp: o.from_fp.clone(), live: o.live.clone(), files });
        drop(st);
        reply(Some((sid, tokens)));
        true
    }

    /// Part of a file came (LAN: all of it at offset 0).  The HTTP status to answer.
    fn chunk(&self, sid: &str, fid: &str, token: &str, offset: u64, data: &[u8], last: bool) -> u16 {
        let mut st = self.st.lock().unwrap();
        let Some(s) = st.sessions.get_mut(sid) else { return 403 };
        let Some(f) = s.files.iter_mut().find(|f| f.meta.id == fid) else { return 403 };
        if f.token != token {
            return 403;
        }
        if offset != f.data.len() as u64 || f.data.len() + data.len() > f.meta.size as usize {
            return 400;
        }
        f.data.extend_from_slice(data);
        if !(last || f.data.len() as u64 == f.meta.size) {
            return 200;
        }
        if let Some(h) = &f.meta.sha256 {
            if bundle::hex(&<sha2::Sha256 as sha2::Digest>::digest(&f.data)) != *h {
                f.data.clear();
                return 422;
            }
        }
        f.done = true;
        if s.files.iter().all(|f| f.done) {
            let s = st.sessions.remove(sid).unwrap();
            drop(st);
            self.store(s);
        }
        200
    }

    fn store(&self, s: Session) {
        let main = s.files.first().map(|f| f.meta.file_name.clone()).unwrap_or_default();
        let dir = bundle::destination(&self.inbox, &s.from, &main);
        let r = (|| -> std::io::Result<()> {
            for f in &s.files {
                let p = dir.join(bundle::safe_rel(&f.meta.file_name).unwrap());
                std::fs::create_dir_all(p.parent().unwrap())?;
                std::fs::write(p, &f.data)?;
            }
            Ok(())
        })();
        match r {
            Ok(()) => {
                let file = dir.join(bundle::safe_rel(&main).unwrap_or_default());
                if let Some(id) = &s.live {
                    let text = std::fs::read_to_string(&file).unwrap_or_default();
                    let path = canonical(&file);
                    self.st.lock().unwrap().shares.insert(id.clone(), Share::new(path, vec![s.from_fp.clone()], text));
                    self.emit(Event::Live { main: main.clone(), dir: dir.clone(), with: s.from.clone() });
                }
                self.emit(Event::Received { from: s.from, file, dir })
            }
            Err(e) => self.emit(Event::Error(format!("saving into {}: {e}", dir.display()))),
        }
    }

    // ------------------------------------------------------------ sending

    /// Send the patch `main` (and what it uses) to `to`, on a thread.
    pub fn send(self: &Arc<Self>, to: Peer, main: PathBuf) {
        self.send_as(to, main, false)
    }

    /// `live`: invite `to` to edit the patch together (its share is made or joined).
    pub fn send_as(self: &Arc<Self>, to: Peer, main: PathBuf, live: bool) {
        let n = self.clone();
        let share = live.then(|| self.share_for(&main));
        std::thread::spawn(move || {
            let items = match bundle::gather(&main) {
                Ok(v) => v,
                Err(e) => return n.emit(Event::Error(e)),
            };
            let name = items[0].rel.clone();
            n.emit(Event::Status(format!("offering {name} to {}", to.info.alias)));
            let r = match &to.at {
                Where::Lan(a) => n.send_lan(*a, &items, share.clone()),
                Where::Relay => n.send_relay(&to.info, &items, share.clone()),
            };
            match r {
                Ok(true) => {
                    if let Some(id) = &share {
                        if let Some(sh) = n.st.lock().unwrap().shares.get_mut(id) {
                            if !sh.members.contains(&to.info.fingerprint) {
                                sh.members.push(to.info.fingerprint.clone());
                            }
                        }
                        let dir = main.parent().map(Path::to_path_buf).unwrap_or_default();
                        n.emit(Event::Live { main: name.clone(), dir, with: to.info.alias.clone() });
                    }
                    n.emit(Event::Sent { to: to.info.alias.clone(), main: name, files: items.len() })
                }
                Ok(false) => n.emit(Event::Declined { to: to.info.alias.clone(), main: name }),
                Err(e) => n.emit(Event::Error(format!("sending {name} to {}: {e}", to.info.alias))),
            }
        });
    }

    fn metas(items: &[Item]) -> Vec<FileMeta> {
        items
            .iter()
            .enumerate()
            .map(|(i, it)| FileMeta {
                id: format!("f{i}"),
                file_name: it.rel.clone(),
                size: it.data.len() as u64,
                file_type: if it.rel.ends_with(".pd") { "text/x-puredata".into() } else { "application/octet-stream".into() },
                sha256: Some(it.sha256()),
            })
            .collect()
    }

    fn send_lan(&self, addr: SocketAddr, items: &[Item], live: Option<String>) -> Result<bool, String> {
        let metas = Self::metas(items);
        let p = Prepare { info: self.me(), files: metas.iter().map(|m| (m.id.clone(), m.clone())).collect(), live };
        let (st, body) = http(addr, "POST", &format!("{API}/prepare-upload"), &serde_json::to_vec(&p).unwrap(), ANSWER_WAIT + Duration::from_secs(10))?;
        match st {
            200 => {}
            204 => return Ok(true),
            403 => return Ok(false),
            s => return Err(format!("answered {s}")),
        }
        let r: Prepared = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
        for (m, it) in metas.iter().zip(items) {
            let Some(tok) = r.files.get(&m.id) else { continue };
            let path = format!("{API}/upload?sessionId={}&fileId={}&token={}", r.session_id, m.id, tok);
            let (s, _) = http(addr, "POST", &path, &it.data, Duration::from_secs(120))?;
            if s != 200 {
                return Err(format!("{}: answered {s}", m.file_name));
            }
        }
        Ok(true)
    }

    fn send_relay(&self, to: &Info, items: &[Item], live: Option<String>) -> Result<bool, String> {
        let room = self.st.lock().unwrap().room.clone().ok_or("not in a room")?;
        let metas = Self::metas(items);
        let offer_id = random_hex(8);
        let (tx, rx) = channel();
        self.st.lock().unwrap().waiting.insert(offer_id.clone(), tx);
        let m = RMsg { t: "offer".into(), from: Some(self.me()), session: offer_id.clone(), files: metas.clone(), live, ..Default::default() };
        room.send(Some(&to.fingerprint), &m, &[])?;
        let ans = rx.recv_timeout(ANSWER_WAIT);
        self.st.lock().unwrap().waiting.remove(&offer_id);
        let ans = ans.map_err(|_| "no answer".to_string())?;
        if !ans.accept {
            return Ok(false);
        }
        for (m, it) in metas.iter().zip(items) {
            let Some(tok) = ans.tokens.get(&m.id) else { continue };
            let mut off = 0usize;
            loop {
                let end = (off + CHUNK).min(it.data.len());
                let c = RMsg { t: "chunk".into(), session: ans.session.clone(), file: m.id.clone(), token: tok.clone(), offset: off as u64, ..Default::default() };
                room.send(Some(&to.fingerprint), &c, &it.data[off..end])?;
                off = end;
                if off >= it.data.len() {
                    break;
                }
                // (public brokers limit the rate: don't flood them)
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        Ok(true)
    }

    // ------------------------------------------------------------ editing together

    /// The share of the patch at `main` (made now if there's none).
    fn share_for(&self, main: &Path) -> String {
        let path = canonical(main);
        let mut st = self.st.lock().unwrap();
        if let Some((id, _)) = st.shares.iter().find(|(_, s)| s.path == path) {
            return id.clone();
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let id = random_hex(8);
        st.shares.insert(id.clone(), Share::new(path, vec![], text));
        id
    }

    /// Stop editing the patch at `main` together (here: the others keep their copies).
    pub fn unshare(&self, main: &Path) -> bool {
        let path = canonical(main);
        let mut st = self.st.lock().unwrap();
        let n = st.shares.len();
        st.shares.retain(|_, s| s.path != path);
        st.shares.len() != n
    }

    /// (patch file name, number of others) for each shared patch
    pub fn shares(&self) -> Vec<(String, usize)> {
        let st = self.st.lock().unwrap();
        let mut v: Vec<(String, usize)> = st.shares.values().map(|s| (s.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(), s.members.len())).collect();
        v.sort();
        v
    }

    /// The editor says the patch at `path` now reads `text`, made by applying `applied`
    /// (a state from elsewhere) if it was.  If it's shared and new, it's a state from here,
    /// for the others.
    pub fn doc_changed(self: &Arc<Self>, path: &Path, text: &str, applied: Option<&str>) {
        let me = self.me().fingerprint;
        let out = {
            let mut st = self.st.lock().unwrap();
            let Some((id, sh)) = st.shares.iter_mut().find(|(_, s)| s.path == path) else { return };
            // made from what the editor had, or from the state it just took in
            let from = applied.unwrap_or(&sh.cur).to_string();
            if body_of(&from) == body_of(text) {
                sh.cur = text.to_string();
                return;
            }
            let parent = state_hash(&from);
            dbg_live(&format!("local  seq {} parent {parent} -> {} [{}]", sh.seq + 1, state_hash(text), boxes(text)));
            sh.seq += 1;
            sh.by = me;
            sh.keep(text);
            sh.cur = text.to_string();
            (id.clone(), sh.seq, sh.members.clone(), parent)
        };
        self.live_out(&out.0, out.1, text, &out.3, &out.2, None);
    }

    /// A state of share `id` came from `fp`.  Taken if `fp` is in the share and the state
    /// is newer than ours: then it goes to the editor and on to the share's other members.
    fn live_in(self: &Arc<Self>, fp: &str, id: &str, seq: u64, text: String, parent: &str) -> bool {
        let fwd = {
            let mut st = self.st.lock().unwrap();
            let Some(sh) = st.shares.get_mut(id) else { return false };
            if !sh.members.iter().any(|m| m == fp) {
                return false;
            }
            // an older state can still be the base of a newer one
            sh.keep(&text);
            if (seq, fp) <= (sh.seq, sh.by.as_str()) {
                dbg_live(&format!("old    seq {seq} by {} (have {} by {}) [{}]", &fp[..4], sh.seq, &sh.by[..sh.by.len().min(4)], boxes(&text)));
                return true;
            }
            dbg_live(&format!("take   seq {seq} by {} parent {parent} known {} [{}]", &fp[..4], sh.state(parent).is_some(), boxes(&text)));
            // the base: the state it was made from if we have it, else the editor's
            let base = sh.state(parent).cloned().unwrap_or_else(|| sh.cur.clone());
            sh.seq = seq;
            sh.by = fp.to_string();
            let (path, members) = (sh.path.clone(), sh.members.clone());
            st.to_editor.push_back((path, text.clone(), Some(base)));
            members
        };
        self.live_out(id, seq, &text, parent, &fwd, Some(fp));
        true
    }

    /// Send a share's state to its members (but `skip`), each on its own thread.
    fn live_out(self: &Arc<Self>, id: &str, seq: u64, text: &str, parent: &str, members: &[String], skip: Option<&str>) {
        for fp in members.iter().filter(|m| Some(m.as_str()) != skip) {
            let Some(p) = self.st.lock().unwrap().peers.get(fp).cloned() else { continue };
            let (n, id, text, parent) = (self.clone(), id.to_string(), text.to_string(), parent.to_string());
            std::thread::spawn(move || {
                let r = match p.at {
                    Where::Lan(a) => {
                        let m = LiveMsg { info: n.me(), share: id, seq, text, parent };
                        http(a, "POST", &format!("{API}/live"), &serde_json::to_vec(&m).unwrap(), Duration::from_secs(10)).map(|_| ())
                    }
                    Where::Relay => match n.st.lock().unwrap().room.clone() {
                        Some(room) => room.send(Some(&p.info.fingerprint), &RMsg { t: "live".into(), from: Some(n.me()), session: id, offset: seq, token: parent, ..Default::default() }, text.as_bytes()),
                        None => Err("not in a room".into()),
                    },
                };
                if let Err(e) = r {
                    n.emit(Event::Error(format!("editing together with {}: {e}", p.info.alias)));
                }
            });
        }
    }

    // ------------------------------------------------------------ the relay

    /// A message from the room.
    pub fn relay_msg(self: &Arc<Self>, m: RMsg, raw: &[u8]) {
        let from = m.from.clone();
        match m.t.as_str() {
            "hello" => {
                let Some(i) = from else { return };
                if i.fingerprint == self.me().fingerprint {
                    return;
                }
                self.saw(i.clone(), Where::Relay);
                if m.announce {
                    if let Some(room) = self.st.lock().unwrap().room.clone() {
                        let _ = room.send(Some(&i.fingerprint), &RMsg { t: "hello".into(), from: Some(self.me()), ..Default::default() }, &[]);
                    }
                }
            }
            "offer" => {
                let Some(i) = from else { return };
                self.saw(i.clone(), Where::Relay);
                let n = self.clone();
                let (fp, offer) = (i.fingerprint.clone(), m.session.clone());
                self.offer(i.alias.clone(), i.fingerprint.clone(), m.live.clone(), m.files, Box::new(move |r| {
                    let room = n.st.lock().unwrap().room.clone();
                    let Some(room) = room else { return };
                    let a = match r {
                        Some((sid, tokens)) => RMsg { t: "answer".into(), from: Some(n.me()), session: offer.clone(), accept: true, tokens, file: sid, ..Default::default() },
                        None => RMsg { t: "answer".into(), from: Some(n.me()), session: offer.clone(), ..Default::default() },
                    };
                    let _ = room.send(Some(&fp), &a, &[]);
                }));
            }
            "answer" => {
                // the session the receiver made travels in `file` (`session` is the offer's id)
                let tx = self.st.lock().unwrap().waiting.get(&m.session).cloned();
                if let Some(tx) = tx {
                    let mut a = m.clone();
                    a.session = m.file.clone();
                    let _ = tx.send(a);
                }
            }
            "chunk" => {
                let st = self.chunk(&m.session, &m.file, &m.token, m.offset, raw, false);
                if st != 200 {
                    self.emit(Event::Error(format!("a file through the relay was refused ({st})")));
                }
            }
            "cancel" => {
                self.st.lock().unwrap().sessions.remove(&m.session);
            }
            "live" => {
                if let Some(i) = from {
                    self.saw(i.clone(), Where::Relay);
                    self.live_in(&i.fingerprint, &m.session, m.offset, String::from_utf8_lossy(raw).into_owned(), &m.token);
                }
            }
            _ => {}
        }
    }

    pub fn join(self: &Arc<Self>, code: &str, broker: Option<String>) {
        self.leave();
        let room = Room::new(code);
        self.st.lock().unwrap().room = Some(room.clone());
        let n = self.clone();
        std::thread::Builder::new().name("peer-relay".into()).spawn(move || n.relay_loop(room, broker)).ok();
    }

    pub fn leave(&self) {
        let mut st = self.st.lock().unwrap();
        if let Some(r) = st.room.take() {
            r.close();
        }
        st.peers.retain(|_, p| p.at != Where::Relay);
        Self::emit_in(&st, Event::Peers);
    }

    fn relay_loop(self: Arc<Self>, room: Arc<Room>, broker: Option<String>) {
        let brokers: Vec<String> = broker.map(|b| vec![b]).unwrap_or_else(|| BROKERS.iter().map(|s| s.to_string()).collect());
        let mut tries = 0u32;
        while !room.closed() {
            let mut err = String::new();
            for b in &brokers {
                match room.connect(b, &self.me().fingerprint) {
                    Ok(s) => {
                        tries = 0;
                        self.emit(Event::Status(format!("in the room through {b}")));
                        let hello = RMsg { t: "hello".into(), from: Some(self.me()), announce: true, ..Default::default() };
                        let _ = room.send(None, &hello, &[]);
                        self.read_room(&room, s);
                        if room.closed() {
                            return;
                        }
                        err = format!("{b}: connection lost");
                    }
                    Err(e) => err = e,
                }
                if room.closed() {
                    return;
                }
            }
            tries += 1;
            if tries == 1 || tries % 10 == 0 {
                self.emit(Event::Error(format!("relay: {err}; trying again")));
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    }

    fn read_room(self: &Arc<Self>, room: &Arc<Room>, s: TcpStream) {
        s.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut r = BufReader::new(s);
        let mut last_hello = Instant::now();
        let mut last_ping = Instant::now();
        loop {
            if room.closed() {
                return;
            }
            if last_ping.elapsed() > Duration::from_secs(25) {
                if room.raw(&mqtt::PINGREQ).is_err() {
                    return;
                }
                last_ping = Instant::now();
            }
            if last_hello.elapsed() > Duration::from_secs(30) {
                let hello = RMsg { t: "hello".into(), from: Some(self.me()), announce: false, ..Default::default() };
                let _ = room.send(None, &hello, &[]);
                last_hello = Instant::now();
                self.expire();
            }
            match mqtt::read_packet(&mut r) {
                Ok((t, body)) if t >> 4 == 3 => {
                    if let Some((_, payload)) = mqtt::parse_publish(t & 15, &body) {
                        if let Some((m, raw)) = room.open(payload) {
                            self.relay_msg(m, &raw);
                        }
                    }
                }
                Ok(_) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => return,
            }
        }
    }
}

// ---------------------------------------------------------------- HTTP, by hand

fn read_request(c: &mut TcpStream) -> std::io::Result<(String, String, Vec<u8>)> {
    let mut r = BufReader::new(c);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut it = line.split_whitespace();
    let method = it.next().unwrap_or("").to_string();
    let target = it.next().unwrap_or("").to_string();
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
    }
    if len > 1 << 30 {
        return Err(std::io::Error::other("too big"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Ok((method, target, body))
}

fn respond(c: &mut TcpStream, status: u16, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        422 => "Unprocessable Entity",
        _ => "Error",
    };
    let _ = write!(c, "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = c.write_all(body);
}

/// One request; (status, body).
pub fn http(addr: SocketAddr, method: &str, path: &str, body: &[u8], timeout: Duration) -> Result<(u16, Vec<u8>), String> {
    let mut c = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    c.set_read_timeout(Some(timeout)).ok();
    c.set_write_timeout(Some(Duration::from_secs(60))).ok();
    write!(c, "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).map_err(|e| e.to_string())?;
    c.write_all(body).map_err(|e| e.to_string())?;
    let mut r = BufReader::new(c);
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    let status: u16 = line.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or("not HTTP")?;
    let mut len: Option<usize> = None;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).map_err(|e| e.to_string())? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().ok();
            }
        }
    }
    let mut out = vec![];
    match len {
        Some(n) => {
            out.resize(n, 0);
            r.read_exact(&mut out).map_err(|e| e.to_string())?;
        }
        None => {
            r.read_to_end(&mut out).map_err(|e| e.to_string())?;
        }
    }
    Ok((status, out))
}

/// the patch to send, from a name: as given, or in `dir`
pub fn patch_path(name: &str, dir: &Path) -> PathBuf {
    let p = Path::new(name);
    let p = if p.is_absolute() { p.to_path_buf() } else { dir.join(p) };
    if p.extension().is_none() {
        p.with_extension("pd")
    } else {
        p
    }
}

/// A .pd file without its first line (the window's place and size, which each side keeps).
fn body_of(text: &str) -> &str {
    text.split_once('\n').map_or("", |(_, b)| b)
}

pub fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The node, if a box started it.
pub fn running() -> Option<Arc<Node>> {
    NODE.get().cloned()
}

fn dbg_live(s: &str) {
    if std::env::var_os("RPD_PEER_DEBUG").is_some() {
        eprintln!("peer-live {}: {s}", running().map(|n| n.me().alias).unwrap_or_default());
    }
}

fn boxes(text: &str) -> String {
    text.lines().filter(|l| l.starts_with("#X obj") || l.starts_with("#X msg")).map(|l| l.split_whitespace().skip(4).collect::<Vec<_>>().join(" ").trim_end_matches(';').to_string()).collect::<Vec<_>>().join(", ")
}
