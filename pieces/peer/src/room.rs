//! A relay room: peers who share a code meet on a public MQTT broker.  The code never
//! leaves the machine: the topics are named by a hash of it, and everything sent is sealed
//! (ChaCha20-Poly1305) with a key made from it, so the broker and anyone else listening see
//! only noise.  A longer code is a stronger lock; the made-up ones have 60 random bits.

use crate::mqtt;
use crate::net::RMsg;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub struct Room {
    pub code: String,
    key: [u8; 32],
    base: String,
    out: Mutex<Option<TcpStream>>,
    closed: AtomicBool,
}

/// a new code: 12 letters and digits (no look-alikes), in threes
pub fn new_code() -> String {
    const A: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut b = [0u8; 12];
    getrandom::getrandom(&mut b).unwrap();
    let s: Vec<char> = b.iter().map(|x| A[*x as usize % A.len()] as char).collect();
    s.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("-")
}

fn norm(code: &str) -> String {
    code.trim().to_lowercase()
}

impl Room {
    pub fn new(code: &str) -> Arc<Room> {
        let c = norm(code);
        let key: [u8; 32] = Sha256::digest(format!("rpd-peer key/{c}")).into();
        let t = Sha256::digest(format!("rpd-peer room/{c}"));
        let base = format!("rpdpeer/{}", crate::bundle::hex(&t[..12]));
        Arc::new(Room { code: c, key, base, out: Mutex::new(None), closed: AtomicBool::new(false) })
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(s) = self.out.lock().unwrap().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn topic(&self, to: Option<&str>) -> String {
        format!("{}/{}", self.base, to.unwrap_or("all"))
    }

    /// Connect to the broker and subscribe; the stream to read from.
    pub fn connect(&self, broker: &str, fp: &str) -> Result<TcpStream, String> {
        let mut s = mqtt::open(broker, &format!("rpd-{}", &crate::net::random_hex(6)))?;
        let all = self.topic(None);
        let me = self.topic(Some(fp));
        s.write_all(&mqtt::subscribe_packet(1, &[&all, &me])).map_err(|e| e.to_string())?;
        *self.out.lock().unwrap() = Some(s.try_clone().map_err(|e| e.to_string())?);
        Ok(s)
    }

    pub fn raw(&self, b: &[u8]) -> Result<(), String> {
        let mut g = self.out.lock().unwrap();
        let s = g.as_mut().ok_or("not connected")?;
        s.write_all(b).map_err(|e| e.to_string())
    }

    pub fn seal(&self, m: &RMsg, raw: &[u8]) -> Vec<u8> {
        let j = serde_json::to_vec(m).unwrap();
        let mut plain = (j.len() as u32).to_be_bytes().to_vec();
        plain.extend_from_slice(&j);
        plain.extend_from_slice(raw);
        let mut nonce = [0u8; 12];
        getrandom::getrandom(&mut nonce).unwrap();
        let c = ChaCha20Poly1305::new(Key::from_slice(&self.key));
        let mut out = nonce.to_vec();
        out.extend(c.encrypt(Nonce::from_slice(&nonce), plain.as_slice()).expect("sealing"));
        out
    }

    /// A sealed payload's message and raw part (None: not ours, or tampered with).
    pub fn open(&self, p: &[u8]) -> Option<(RMsg, Vec<u8>)> {
        if p.len() < 12 + 16 + 4 {
            return None;
        }
        let c = ChaCha20Poly1305::new(Key::from_slice(&self.key));
        let plain = c.decrypt(Nonce::from_slice(&p[..12]), &p[12..]).ok()?;
        let n = u32::from_be_bytes(plain[..4].try_into().ok()?) as usize;
        let m: RMsg = serde_json::from_slice(plain.get(4..4 + n)?).ok()?;
        Some((m, plain[4 + n..].to_vec()))
    }

    pub fn send(&self, to: Option<&str>, m: &RMsg, raw: &[u8]) -> Result<(), String> {
        let p = mqtt::publish_packet(&self.topic(to), &self.seal(m, raw));
        self.raw(&p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_only_opens_with_the_code() {
        let a = Room::new("abcd-efgh-jkmn");
        let b = Room::new(" ABCD-efgh-jkmn ");
        let c = Room::new("abcd-efgh-jkmp");
        let m = RMsg { t: "hello".into(), announce: true, ..Default::default() };
        let s = a.seal(&m, b"raw bytes");
        let (m2, raw) = b.open(&s).expect("same code opens");
        assert_eq!((m2.t.as_str(), m2.announce, raw.as_slice()), ("hello", true, &b"raw bytes"[..]));
        assert!(c.open(&s).is_none());
        let mut bad = s.clone();
        bad[20] ^= 1;
        assert!(b.open(&bad).is_none());
        assert_eq!(a.topic(None), b.topic(None));
        assert_ne!(a.topic(None), c.topic(None));
        assert_eq!(new_code().len(), 14);
    }
}
