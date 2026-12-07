//! [peer alias]: share patches peer to peer, the way LocalSend shares files.
//!
//! On the local network peers find each other by themselves (UDP multicast); anywhere
//! else, `code` makes a room code to give to the others (`join <code>` on their side) and
//! the patches go through a public MQTT broker, sealed with a key made from the code; or
//! `connect ip[:port]` reaches a peer by its address.
//!
//! Sending a patch sends what it uses too: abstractions (beside it, or in its [declare
//! -path] folders) and the files it names (sounds, texts, pictures, models).  The other
//! side sees the offer in its box and accepts or declines; accepted patches land in
//! ~/Documents/Pd/peer/<sender>/<patch>/ and the box says `received <name> <dir> <from>`
//! (into [; pd open $1 $2] to open it).
//!
//! The box: you, the room, the peers (click one: a menu of the patches beside this one, to
//! send), and an offer with ACCEPT / DECLINE.  Messages: `send <peer> [patch]` (a peer by
//! number, alias or fingerprint; the patch by name, beside this one, default: the only one
//! there), `peers` (or bang), `code`, `join <code> [broker host:port]`, `leave`,
//! `connect ip[:port]`, `accept`, `decline`, `auto 0/1` (accept everything), `alias name`.

pub mod bundle;
pub mod mqtt;
pub mod net;
pub mod room;

use net::{Event, Node, Where};
use rpd_piece::{Atom, EventKind, NewCtx, Out, Piece, Shape, Ui, View};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use te_common::Canvas;

const W: usize = 440;
const H: usize = 240;
const ROW: i32 = 22;
const TOP: i32 = 56;
const ROWS: usize = 5;

pub struct PeerBox {
    dir: PathBuf,
    node: Option<Arc<Node>>,
    q: Arc<Mutex<Vec<Event>>>,
    cv: Canvas,
    serial: u64,
    dirty: bool,
    status: String,
    /// the peer whose menu is open
    menu_for: Option<String>,
    want_menu: Option<(f32, f32, Vec<String>)>,
    broker: Option<String>,
    shown: Vec<net::Peer>,
    sig: String,
}

impl PeerBox {
    fn node(&mut self) -> Option<Arc<Node>> {
        self.node.clone()
    }

    fn patches(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.dir)
            .map(|d| d.flatten().filter_map(|e| e.file_name().to_str().map(String::from)).filter(|n| n.ends_with(".pd") && !n.ends_with("-help.pd")).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    fn send(&mut self, who: &str, patch: Option<&str>, o: &mut Out) {
        self.send_as(who, patch, false, o)
    }

    fn send_as(&mut self, who: &str, patch: Option<&str>, live: bool, o: &mut Out) {
        let Some(n) = self.node() else { return o.error("peer: not running (batch mode)") };
        let Some(p) = n.find_peer(who) else { return o.error(&format!("peer: no peer {who} (`peers` lists them)")) };
        let name = match patch {
            Some(p) => p.to_string(),
            None => {
                let v = self.patches();
                if v.len() != 1 {
                    return o.error(&format!("peer: send which patch? ({})", v.join(" ")));
                }
                v[0].clone()
            }
        };
        let path = net::patch_path(&name, &self.dir);
        if !path.is_file() {
            return o.error(&format!("peer: no patch {}", path.display()));
        }
        n.send_as(p, path, live);
    }

    fn list_peers(&mut self, o: &mut Out) {
        let Some(n) = self.node() else { return };
        let v = n.peer_list();
        for (i, p) in v.iter().enumerate() {
            o.send(0, "peer", &[Atom::F(i as f32 + 1.0), Atom::S(p.info.alias.clone()), Atom::S(if p.at == Where::Relay { "net" } else { "lan" }.into())]);
        }
        o.send(0, "peers", &[Atom::F(v.len() as f32)]);
    }

    fn events(&mut self, o: &mut Out) {
        let evs: Vec<Event> = std::mem::take(&mut *self.q.lock().unwrap());
        for e in evs {
            self.dirty = true;
            match e {
                Event::Peers => {
                    let n = self.node.as_ref().map(|n| n.peer_list().len()).unwrap_or(0);
                    o.send(0, "peers", &[Atom::F(n as f32)]);
                }
                Event::Offer { from, main, files, bytes } => {
                    self.status = format!("{from} offers {main}");
                    o.send(0, "offer", &[Atom::S(from), Atom::S(main), Atom::F(files as f32), Atom::F(bytes as f32)]);
                }
                Event::Received { from, file, dir } => {
                    let name = file.strip_prefix(&dir).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                    self.status = format!("got {name} from {from}");
                    o.post(&format!("peer: {from} sent {}", file.display()));
                    o.send(0, "received", &[Atom::S(name), Atom::S(dir.to_string_lossy().into_owned()), Atom::S(from)]);
                }
                Event::Sent { to, main, files } => {
                    self.status = format!("sent {main} to {to}");
                    o.send(0, "sent", &[Atom::S(to), Atom::S(main), Atom::F(files as f32)]);
                }
                Event::Declined { to, main } => {
                    self.status = format!("{to} declined {main}");
                    o.send(0, "declined", &[Atom::S(to), Atom::S(main)]);
                }
                Event::Code(c) => o.send(0, "code", &[Atom::S(c)]),
                Event::Live { main, dir, with } => {
                    self.status = format!("editing {main} with {with}");
                    o.send(0, "live", &[Atom::S(main), Atom::S(dir.to_string_lossy().into_owned()), Atom::S(with)]);
                }
                Event::Status(s) => self.status = s,
                Event::Error(e) => {
                    self.status = e.clone();
                    o.error(&format!("peer: {e}"));
                }
            }
        }
    }

    fn message(&mut self, sel: &str, a: &[Atom], o: &mut Out) {
        let s = |k: usize| a.get(k).map(|x| x.to_string());
        let Some(n) = self.node() else {
            return o.error("peer: not running (batch mode)");
        };
        match sel {
            "bang" | "peers" => self.list_peers(o),
            "send" => match s(0) {
                Some(w) => self.send(&w, s(1).as_deref(), o),
                None => o.error("peer: send <peer> [patch]"),
            },
            "live" => match s(0) {
                Some(w) => self.send_as(&w, s(1).as_deref(), true, o),
                None => o.error("peer: live <peer> [patch]"),
            },
            "unlive" => {
                let v = self.patches();
                let name = s(0).or_else(|| (v.len() == 1).then(|| v[0].clone()));
                match name {
                    Some(f) if n.unshare(&net::patch_path(&f, &self.dir)) => self.status = format!("{f}: no longer shared"),
                    Some(f) => o.error(&format!("peer: {f} isn't shared")),
                    None => o.error(&format!("peer: unlive which patch? ({})", v.join(" "))),
                }
            }
            "code" => {
                let c = room::new_code();
                n.join(&c, self.broker.clone());
                self.status = format!("room {c}: give the others this code");
                o.send(0, "code", &[Atom::S(c)]);
            }
            "join" => match s(0) {
                Some(c) => {
                    if let Some(b) = s(1) {
                        self.broker = Some(b);
                    }
                    n.join(&c, self.broker.clone());
                    self.status = "joining the room".into();
                }
                None => o.error("peer: join <code>"),
            },
            "leave" => {
                n.leave();
                self.status = "left the room".into();
            }
            "relay" => self.broker = s(0),
            "connect" => match s(0) {
                Some(a) => n.connect(&a),
                None => o.error("peer: connect ip[:port]"),
            },
            "accept" | "decline" => {
                if !n.decide(sel == "accept") {
                    o.error("peer: no offer waiting");
                }
                self.status = format!("{sel}ed");
            }
            "auto" => n.st.lock().unwrap().auto = a.first().and_then(|x| x.f()).unwrap_or(1.0) != 0.0,
            "alias" => {
                if let Some(v) = s(0) {
                    n.me.lock().unwrap().alias = v;
                }
            }
            _ => o.error(&format!("peer: no method for '{sel}'")),
        }
        self.dirty = true;
        self.events(o);
    }

    fn draw(&mut self) {
        let c = &mut self.cv;
        if c.w != W {
            c.resize(W, H);
        }
        c.px.fill(0x141414);
        c.rect(0, 0, W as i32, H as i32, 0x505050, false);
        let (fg, dim) = (0xe8e8e8, 0x8a8a8a);
        let Some(n) = self.node.clone() else {
            c.text(12, 12, 2, "PEER (NOT RUNNING IN BATCH MODE)", dim);
            return;
        };
        let me = n.me();
        c.text(12, 10, 3, "PEER", fg);
        c.text(70, 14, 2, &me.alias, fg);
        let (room, offer) = {
            let st = n.st.lock().unwrap();
            (st.room.as_ref().map(|r| r.code.clone()), st.offers.first().map(|o| (o.from.clone(), o.main.clone(), o.files.len())))
        };
        c.text_r(W as i32 - 12, 14, 2, &room.map(|r| format!("ROOM {r}")).unwrap_or_else(|| "LAN ONLY".into()), dim);
        c.rect(8, 40, W as i32 - 8, 41, 0x383838, true);
        self.shown = n.peer_list();
        if self.shown.is_empty() {
            c.text(16, TOP + 4, 2, "NO PEERS YET", dim);
        }
        for (i, p) in self.shown.iter().take(ROWS).enumerate() {
            let y = TOP + i as i32 * ROW;
            c.rect(10, y - 3, W as i32 - 10, y + ROW - 5, 0x1e1e1e, true);
            c.text(16, y + 2, 2, &format!("{}", i + 1), dim);
            c.text(40, y + 2, 2, &p.info.alias, fg);
            c.text_r(W as i32 - 18, y + 2, 2, if p.at == Where::Relay { "NET" } else { "LAN" }, dim);
        }
        let y = H as i32 - 52;
        c.rect(8, y - 6, W as i32 - 8, y - 5, 0x383838, true);
        match offer {
            Some((from, main, k)) => {
                c.text(12, y, 2, &format!("{from}: {main} ({k})"), fg);
                for (x, label) in [(12, "ACCEPT"), (130, "DECLINE")] {
                    c.rect(x, y + 20, x + 104, y + 44, 0xd0d0d0, false);
                    c.text_c(x + 52, y + 27, 2, label, fg);
                }
            }
            None => {
                let s: String = self.status.chars().take(52).collect();
                c.text(12, y + 4, 2, &s, dim);
                let live = n.shares();
                if live.is_empty() {
                    c.text(12, y + 28, 2, "CLICK A PEER TO SEND A PATCH", 0x5a5a5a);
                } else {
                    let t: Vec<String> = live.iter().map(|(f, k)| format!("{f} ({k})")).collect();
                    let t: String = format!("LIVE: {}", t.join(" ")).chars().take(52).collect();
                    c.text(12, y + 28, 2, &t, fg);
                }
            }
        }
    }
}

impl Piece for PeerBox {
    const NAME: &'static str = "peer";
    const CATEGORY: &'static str = "development";
    const ABOUT: &'static str = "share patches peer to peer: local network (LocalSend-style) or a room code over the internet";

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let q = Arc::new(Mutex::new(Vec::new()));
        let node = if cx.live {
            let n = net::node(args.first().and_then(|a| a.s()));
            n.subscribe(&q);
            Some(n)
        } else {
            None
        };
        Ok(PeerBox { dir: cx.dir.clone(), node, q, cv: Canvas::new(), serial: 1, dirty: true, status: String::new(), menu_for: None, want_menu: None, broker: None, shown: vec![], sig: String::new() })
    }
    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 1, sig_in: 0, sig_out: 0, tick: 1 }
    }
    fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        self.message(sel, args, o)
    }
    fn tick(&mut self, o: &mut Out) {
        if !self.q.lock().unwrap().is_empty() {
            self.events(o);
        }
    }
    fn view(&mut self) -> Option<View<'_>> {
        // the peer list changes by itself (peers come and go): redraw now and then
        if let Some(n) = &self.node {
            let sig = {
                let st = n.st.lock().unwrap();
                let mut v: Vec<String> = st.peers.values().map(|p| format!("{}{:?}", p.info.alias, p.at == Where::Relay)).collect();
                v.sort();
                let mut sh: Vec<String> = st.shares.values().map(|s| format!("{}{}", s.path.display(), s.members.len())).collect();
                sh.sort();
                format!("{v:?}{}{:?}{}{sh:?}", st.offers.len(), st.room.as_ref().map(|r| r.code.clone()), n.me().alias)
            };
            if sig != self.sig {
                self.sig = sig;
                self.dirty = true;
            }
        }
        if self.dirty || self.cv.w == 0 {
            self.draw();
            self.serial += 1;
            self.dirty = false;
        }
        Some(View { w: W as u32, h: H as u32, px: &self.cv.px, serial: self.serial, bw: (W / 2) as u32, bh: (H / 2) as u32 })
    }
    fn event(&mut self, ev: &rpd_piece::Event) {
        let Some(n) = self.node.clone() else { return };
        match ev.kind {
            EventKind::Down if ev.button == 1 => {
                let (x, y) = (ev.x as i32, ev.y as i32);
                let by = H as i32 - 52 + 20;
                if (by..by + 24).contains(&y) && !n.st.lock().unwrap().offers.is_empty() {
                    if (12..116).contains(&x) {
                        n.decide(true);
                    } else if (130..234).contains(&x) {
                        n.decide(false);
                    }
                    self.dirty = true;
                    return;
                }
                let row = (y - TOP + 3).div_euclid(ROW);
                if (0..ROWS as i32).contains(&row) {
                    if let Some(p) = self.shown.get(row as usize) {
                        self.menu_for = Some(p.info.fingerprint.clone());
                        let items: Vec<String> = self.patches().into_iter().flat_map(|f| [format!("send {f}"), format!("live {f}")]).collect();
                        let items = if items.is_empty() { vec!["(no patches beside this one)".into()] } else { items };
                        self.want_menu = Some((ev.x, ev.y, items));
                    }
                }
            }
            EventKind::MenuPick => {
                let (live, f) = match (ev.text.strip_prefix("send "), ev.text.strip_prefix("live ")) {
                    (Some(f), _) => (false, f),
                    (_, Some(f)) => (true, f),
                    _ => return,
                };
                if let Some(fp) = self.menu_for.take() {
                    if let Some(p) = n.find_peer(&fp) {
                        n.send_as(p, net::patch_path(f, &self.dir), live);
                    }
                }
            }
            _ => {}
        }
    }
    fn ui(&mut self) -> Option<Ui> {
        self.want_menu.take().map(|(x, y, items)| Ui::Menu { x, y, items })
    }
}

rpd_piece::export!(PeerBox);

// ---------------------------------------------------------------- the editor (rpd's doctap)

use std::ffi::{c_char, c_int, CStr, CString};

/// rpd: the patch at `path` now reads `text` (made by applying `applied`, if not null)
#[no_mangle]
pub unsafe extern "C" fn rpd_piece_doc(path: *const c_char, text: *const c_char, applied: *const c_char) {
    if path.is_null() || text.is_null() {
        return;
    }
    let Some(n) = net::running() else { return };
    let (p, t) = (CStr::from_ptr(path).to_string_lossy(), CStr::from_ptr(text).to_string_lossy());
    let a = (!applied.is_null()).then(|| CStr::from_ptr(applied).to_string_lossy().into_owned());
    n.doc_changed(std::path::Path::new(&*p), &t, a.as_deref());
}

/// what rpd_piece_doc_next handed out last (kept alive until the next call)
static NEXT: Mutex<Option<(CString, CString, Option<CString>)>> = Mutex::new(None);

/// rpd: the next change to make to a shared patch, if any
#[no_mangle]
pub unsafe extern "C" fn rpd_piece_doc_next(path: *mut *const c_char, text: *mut *const c_char, base: *mut *const c_char) -> c_int {
    let mut keep = NEXT.lock().unwrap();
    *keep = None;
    let Some(n) = net::running() else { return 0 };
    let Some((p, t, b)) = n.st.lock().unwrap().to_editor.pop_front() else { return 0 };
    let (Ok(p), Ok(t)) = (CString::new(p.to_string_lossy().as_bytes()), CString::new(t.replace('\0', ""))) else { return 0 };
    let b = b.and_then(|b| CString::new(b.replace('\0', "")).ok());
    *path = p.as_ptr();
    *text = t.as_ptr();
    *base = b.as_ref().map_or(std::ptr::null(), |b| b.as_ptr());
    *keep = Some((p, t, b));
    1
}
