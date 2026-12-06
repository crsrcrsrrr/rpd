//! The two wire formats: rpd-dmx's USB packets (see firmware/rpd-dmx/rpd-dmx.ino) and Art-Net.

pub const FLAG: u8 = 0x7E;
pub const ESC: u8 = 0x7D;
pub const ARTNET_PORT: u16 = 6454;

/// CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF), as the firmware computes it.
pub fn crc16(p: &[u8]) -> u16 {
    let mut c: u16 = 0xFFFF;
    for &b in p {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
        }
    }
    c
}

/// One framed packet: FLAG, escaped (type, payload, crc lo, crc hi), FLAG.
pub fn encode(ty: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(payload.len() + 3);
    body.push(ty);
    body.extend_from_slice(payload);
    let c = crc16(&body);
    body.extend_from_slice(&c.to_le_bytes());
    let mut out = Vec::with_capacity(body.len() * 2 + 2);
    out.push(FLAG);
    for b in body {
        if b == FLAG || b == ESC {
            out.push(ESC);
            out.push(b ^ 0x20);
        } else {
            out.push(b);
        }
    }
    out.push(FLAG);
    out
}

/// Channels `start+1 ..` (start 0-based) set to `v`.
pub fn range(start: usize, v: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(v.len() + 2);
    p.extend_from_slice(&(start as u16).to_le_bytes());
    p.extend_from_slice(v);
    encode(b'R', &p)
}

/// Packets out of a byte stream; bad ones (CRC) are counted and dropped.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
    esc: bool,
    pub bad: u32,
}

impl Decoder {
    /// Feed bytes; complete packets come back as (type, payload).
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<(u8, Vec<u8>)> {
        let mut out = vec![];
        for &b in bytes {
            match b {
                FLAG => {
                    if self.buf.len() >= 3 {
                        let n = self.buf.len();
                        let c = u16::from_le_bytes([self.buf[n - 2], self.buf[n - 1]]);
                        if crc16(&self.buf[..n - 2]) == c {
                            out.push((self.buf[0], self.buf[1..n - 2].to_vec()));
                        } else {
                            self.bad += 1;
                        }
                    } else if !self.buf.is_empty() {
                        self.bad += 1;
                    }
                    self.buf.clear();
                    self.esc = false;
                }
                ESC => self.esc = true,
                _ => {
                    if self.buf.len() < 2048 {
                        self.buf.push(if self.esc { b ^ 0x20 } else { b });
                    }
                    self.esc = false;
                }
            }
        }
        out
    }
}

/// The device's 'S' packet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub version: u8,
    pub station: bool,
    pub ap: bool,
    pub fps: f32,
    pub frames: u32,
    pub usb_packets: u32,
    pub bad_packets: u32,
    pub art_packets: u32,
    pub ip: [u8; 4],
    pub universe: u16,
    pub channels: u16,
    pub failsafe_black: bool,
    pub timeout_ms: u16,
    pub tx: u8,
    pub en: u8,
    pub name: String,
    pub ssid: String,
}

impl Status {
    pub fn parse(p: &[u8]) -> Option<Status> {
        if p.len() < 33 {
            return None;
        }
        let u16_ = |i: usize| u16::from_le_bytes([p[i], p[i + 1]]);
        let u32_ = |i: usize| u32::from_le_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]);
        let mut strs = p[33..].split(|&b| b == 0).map(|s| String::from_utf8_lossy(s).into_owned());
        Some(Status {
            version: p[0],
            station: p[1] & 1 != 0,
            ap: p[1] & 2 != 0,
            fps: u16_(2) as f32 / 10.0,
            frames: u32_(4),
            usb_packets: u32_(8),
            bad_packets: u32_(12),
            art_packets: u32_(16),
            ip: [p[20], p[21], p[22], p[23]],
            universe: u16_(24),
            channels: u16_(26),
            failsafe_black: p[28] != 0,
            timeout_ms: u16_(29),
            tx: p[31],
            en: p[32],
            name: strs.next().unwrap_or_default(),
            ssid: strs.next().unwrap_or_default(),
        })
    }

    /// The device's settings packet ('C') with these values.
    pub fn config(&self) -> Vec<u8> {
        let mut p = vec![];
        p.extend_from_slice(&self.universe.to_le_bytes());
        p.extend_from_slice(&self.channels.to_le_bytes());
        p.push(self.failsafe_black as u8);
        p.extend_from_slice(&self.timeout_ms.to_le_bytes());
        encode(b'C', &p)
    }

    pub fn ip_str(&self) -> String {
        let [a, b, c, d] = self.ip;
        format!("{a}.{b}.{c}.{d}")
    }
}

/// Strings for 'W' / 'A' / 'N': each followed by a NUL.
pub fn strings(ty: u8, s: &[&str]) -> Vec<u8> {
    let mut p = vec![];
    for x in s {
        p.extend_from_slice(x.as_bytes());
        p.push(0);
    }
    encode(ty, &p)
}

// ---------------------------------------------------------------- Art-Net

/// ArtDmx for 15-bit port address `universe` (data padded to an even length, at least 2).
pub fn art_dmx(universe: u16, seq: u8, data: &[u8]) -> Vec<u8> {
    let mut n = data.len().min(512);
    n += n & 1;
    n = n.max(2);
    let mut p = Vec::with_capacity(18 + n);
    p.extend_from_slice(b"Art-Net\0");
    p.extend_from_slice(&0x5000u16.to_le_bytes());
    p.extend_from_slice(&[0, 14, seq, 0, (universe & 0xFF) as u8, ((universe >> 8) & 0x7F) as u8]);
    p.extend_from_slice(&(n as u16).to_be_bytes());
    p.extend_from_slice(&data[..data.len().min(512)]);
    p.resize(18 + n, 0);
    p
}

/// ArtPoll (ask nodes to answer).
pub fn art_poll() -> Vec<u8> {
    let mut p = Vec::with_capacity(14);
    p.extend_from_slice(b"Art-Net\0");
    p.extend_from_slice(&0x2000u16.to_le_bytes());
    p.extend_from_slice(&[0, 14, 0, 0]);
    p
}

/// A node from an ArtPollReply: its address, short name and first output's port address.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub ip: [u8; 4],
    pub name: String,
    pub universe: u16,
}

pub fn parse_poll_reply(p: &[u8]) -> Option<Node> {
    if p.len() < 207 || &p[..8] != b"Art-Net\0" || u16::from_le_bytes([p[8], p[9]]) != 0x2100 {
        return None;
    }
    let name = p[26..44].split(|&b| b == 0).next().unwrap_or(&[]);
    let universe = ((p[18] as u16 & 0x7F) << 8) | ((p[19] as u16 & 0x0F) << 4) | (p[190] as u16 & 0x0F);
    Some(Node { ip: [p[10], p[11], p[12], p[13]], name: String::from_utf8_lossy(name).into_owned(), universe })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_known_value() {
        assert_eq!(crc16(b"123456789"), 0x29B1);
    }

    #[test]
    fn round_trip_with_awkward_bytes() {
        // every byte value, including the old '\n' terminator, FLAG and ESC
        let v: Vec<u8> = (0..=255u8).chain([FLAG, ESC, 10, FLAG]).collect();
        let pk = range(3, &v);
        // no raw FLAG inside the packet
        assert!(!pk[1..pk.len() - 1].contains(&FLAG));
        let mut d = Decoder::default();
        // fed in odd pieces
        let mut got = vec![];
        for c in pk.chunks(7) {
            got.extend(d.feed(c));
        }
        assert_eq!(got.len(), 1);
        let (ty, p) = &got[0];
        assert_eq!(*ty, b'R');
        assert_eq!(u16::from_le_bytes([p[0], p[1]]), 3);
        assert_eq!(&p[2..], &v[..]);
        assert_eq!(d.bad, 0);
    }

    #[test]
    fn corrupt_packet_dropped() {
        let mut pk = encode(b'P', &[]);
        pk[1] ^= 1;
        let mut d = Decoder::default();
        assert!(d.feed(&pk).is_empty());
        assert_eq!(d.bad, 1);
        // and the next good one still arrives
        assert_eq!(d.feed(&encode(b'P', &[])).len(), 1);
    }

    #[test]
    fn status_parses() {
        let mut p = vec![0u8; 33];
        p[0] = 1;
        p[1] = 3;
        p[2..4].copy_from_slice(&439u16.to_le_bytes());
        p[20..24].copy_from_slice(&[192, 168, 4, 1]);
        p[24..26].copy_from_slice(&5u16.to_le_bytes());
        p[26..28].copy_from_slice(&512u16.to_le_bytes());
        p[31] = 17;
        p[32] = 18;
        p.extend_from_slice(b"rpd-dmx\0home\0");
        let s = Status::parse(&p).unwrap();
        assert!(s.station && s.ap);
        assert_eq!(s.fps, 43.9);
        assert_eq!(s.ip_str(), "192.168.4.1");
        assert_eq!((s.universe, s.channels, s.tx, s.en), (5, 512, 17, 18));
        assert_eq!((s.name.as_str(), s.ssid.as_str()), ("rpd-dmx", "home"));
        // the settings packet decodes to the same numbers
        let mut d = Decoder::default();
        let (ty, c) = d.feed(&s.config()).remove(0);
        assert_eq!(ty, b'C');
        assert_eq!(c, vec![5, 0, 0, 2, 0, 0, 0]);
    }

    #[test]
    fn artnet_layout() {
        let p = art_dmx(0x123, 7, &[1, 2, 3]);
        assert_eq!(&p[..8], b"Art-Net\0");
        assert_eq!((p[8], p[9], p[10], p[11], p[12]), (0x00, 0x50, 0, 14, 7));
        assert_eq!((p[14], p[15]), (0x23, 0x01));
        assert_eq!((p[16], p[17]), (0, 4));
        assert_eq!(&p[18..], &[1, 2, 3, 0]);
        let mut r = vec![0u8; 239];
        r[..8].copy_from_slice(b"Art-Net\0");
        r[8] = 0x00;
        r[9] = 0x21;
        r[10..14].copy_from_slice(&[10, 0, 0, 9]);
        r[18] = 1;
        r[19] = 2;
        r[190] = 3;
        r[26..33].copy_from_slice(b"rpd-dmx");
        let n = parse_poll_reply(&r).unwrap();
        assert_eq!(n, Node { ip: [10, 0, 0, 9], name: "rpd-dmx".into(), universe: 0x123 });
    }
}
