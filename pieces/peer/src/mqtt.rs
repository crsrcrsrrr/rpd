//! A small MQTT 3.1.1 client (QoS 0 only): enough to use a public broker as a relay between
//! peers that can't reach each other directly.  What goes through it is sealed with the
//! room's key (see room.rs): the broker sees only noise and topic names made from hashes.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

fn remaining(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let mut b = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            b |= 0x80;
        }
        out.push(b);
        if n == 0 {
            break;
        }
    }
}

fn string(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn packet(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut p = vec![kind];
    remaining(body.len(), &mut p);
    p.extend_from_slice(body);
    p
}

pub fn connect_packet(client_id: &str, keepalive: u16) -> Vec<u8> {
    let mut b = vec![];
    string("MQTT", &mut b);
    b.push(4); // 3.1.1
    b.push(0x02); // clean session
    b.extend_from_slice(&keepalive.to_be_bytes());
    string(client_id, &mut b);
    packet(0x10, &b)
}

pub fn subscribe_packet(id: u16, topics: &[&str]) -> Vec<u8> {
    let mut b = id.to_be_bytes().to_vec();
    for t in topics {
        string(t, &mut b);
        b.push(0);
    }
    packet(0x82, &b)
}

pub fn publish_packet(topic: &str, payload: &[u8]) -> Vec<u8> {
    let mut b = vec![];
    string(topic, &mut b);
    b.extend_from_slice(payload);
    packet(0x30, &b)
}

pub const PINGREQ: [u8; 2] = [0xc0, 0];

/// A packet read from the broker: (type and flags, body).
pub fn read_packet(r: &mut impl Read) -> std::io::Result<(u8, Vec<u8>)> {
    let mut h = [0u8; 1];
    r.read_exact(&mut h)?;
    let mut n = 0usize;
    let mut mul = 1usize;
    for _ in 0..4 {
        let mut b = [0u8; 1];
        r.read_exact(&mut b)?;
        n += (b[0] & 0x7f) as usize * mul;
        mul *= 128;
        if b[0] & 0x80 == 0 {
            break;
        }
    }
    if n > 64 << 20 {
        return Err(std::io::Error::other("packet too big"));
    }
    let mut body = vec![0u8; n];
    r.read_exact(&mut body)?;
    Ok((h[0], body))
}

/// A PUBLISH's topic and payload.
pub fn parse_publish(flags: u8, body: &[u8]) -> Option<(String, &[u8])> {
    if body.len() < 2 {
        return None;
    }
    let n = u16::from_be_bytes([body[0], body[1]]) as usize;
    let topic = String::from_utf8(body.get(2..2 + n)?.to_vec()).ok()?;
    // QoS > 0 has a packet id after the topic
    let skip = if (flags >> 1) & 3 > 0 { 2 } else { 0 };
    Some((topic, body.get(2 + n + skip..)?))
}

/// Connect to `host:port` and say hello; the stream is ready to subscribe.
pub fn open(host: &str, client_id: &str) -> Result<TcpStream, String> {
    let addr = host.to_socket_addrs().map_err(|e| format!("{host}: {e}"))?.next().ok_or(format!("{host}: no address"))?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(8)).map_err(|e| format!("{host}: {e}"))?;
    s.set_nodelay(true).ok();
    s.set_read_timeout(Some(Duration::from_secs(10))).ok();
    s.write_all(&connect_packet(client_id, 60)).map_err(|e| e.to_string())?;
    let (t, b) = read_packet(&mut s).map_err(|e| format!("{host}: {e}"))?;
    if t >> 4 != 2 || b.len() < 2 || b[1] != 0 {
        return Err(format!("{host}: the broker refused (code {})", b.get(1).copied().unwrap_or(255)));
    }
    s.set_read_timeout(None).ok();
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_round_trip() {
        let p = publish_packet("a/b", &[1, 2, 3]);
        let (t, b) = read_packet(&mut &p[..]).unwrap();
        assert_eq!(t >> 4, 3);
        let (topic, pay) = parse_publish(t & 15, &b).unwrap();
        assert_eq!((topic.as_str(), pay), ("a/b", &[1u8, 2, 3][..]));
        // a long one: the length takes more than a byte
        let big = vec![7u8; 300_000];
        let p = publish_packet("t", &big);
        let (_, b) = read_packet(&mut &p[..]).unwrap();
        assert_eq!(parse_publish(0, &b).unwrap().1.len(), 300_000);
    }
}
