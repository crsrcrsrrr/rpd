//! MIDI objects.  Incoming messages are put in `World::midi_in` once per tick (by the
//! audio/main loop); outgoing bytes are queued in `World::midi_out`.
//! Channels are 1-based like Pd; pgmin/pgmout use 1-based program numbers; bendin
//! outputs 0..16383 and bendout takes -8192..8191 (both as in Pd).

use super::*;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("notein", |a, _| ok(MidiIn::new(Kind::Note, a)));
    r.insert("ctlin", |a, _| ok(MidiIn::new(Kind::Ctl, a)));
    r.insert("pgmin", |a, _| ok(MidiIn::new(Kind::Pgm, a)));
    r.insert("bendin", |a, _| ok(MidiIn::new(Kind::Bend, a)));
    r.insert("touchin", |a, _| ok(MidiIn::new(Kind::Touch, a)));
    r.insert("polytouchin", |a, _| ok(MidiIn::new(Kind::PolyTouch, a)));
    r.insert("midiin", |a, _| ok(MidiIn::new(Kind::Raw, a)));
    r.insert("sysexin", |a, _| ok(MidiIn::new(Kind::Sysex, a)));
    r.insert("midirealtimein", |a, _| ok(MidiIn::new(Kind::Realtime, a)));
    r.insert("noteout", |a, _| ok(MidiOut::new(Kind::Note, a)));
    r.insert("ctlout", |a, _| ok(MidiOut::new(Kind::Ctl, a)));
    r.insert("pgmout", |a, _| ok(MidiOut::new(Kind::Pgm, a)));
    r.insert("bendout", |a, _| ok(MidiOut::new(Kind::Bend, a)));
    r.insert("touchout", |a, _| ok(MidiOut::new(Kind::Touch, a)));
    r.insert("polytouchout", |a, _| ok(MidiOut::new(Kind::PolyTouch, a)));
    r.insert("midiout", |a, _| ok(MidiOut::new(Kind::Raw, a)));
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Note,
    Ctl,
    Pgm,
    Bend,
    Touch,
    PolyTouch,
    Raw,
    Sysex,
    Realtime,
}

struct MidiIn {
    kind: Kind,
    /// filter: controller number for ctlin
    ctl: Option<u8>,
    /// filter: channel (1-based)
    chan: Option<u8>,
}

impl MidiIn {
    fn new(kind: Kind, a: &[Atom]) -> MidiIn {
        let f = |i: usize| a.get(i).map(|x| x.getf()).filter(|v| *v > 0.0);
        match kind {
            Kind::Ctl => MidiIn { kind, ctl: a.first().map(|x| x.getf()).filter(|v| *v >= 0.0 && a.len() > 0).map(|v| v as u8), chan: f(1).map(|v| v as u8) },
            _ => MidiIn { kind, ctl: None, chan: f(0).map(|v| v as u8) },
        }
    }
}

impl Obj for MidiIn {
    fn ninlets(&self) -> usize {
        0
    }
    fn noutlets(&self) -> usize {
        let base = match self.kind {
            Kind::Note | Kind::Ctl | Kind::PolyTouch => 3,
            _ => 2,
        };
        let mut n = base;
        if self.chan.is_some() {
            n -= 1;
        }
        if self.kind == Kind::Ctl && self.ctl.is_some() {
            n -= 1;
        }
        n
    }
    fn wants_tick(&self) -> bool {
        true
    }
    fn msg(&mut self, _: usize, _: &Msg, _: &mut Cx) {}
    fn tick(&mut self, cx: &mut Cx) {
        if cx.w.midi_in.is_empty() {
            return;
        }
        let events = cx.w.midi_in.clone();
        for ev in events {
            self.handle(&ev, cx);
        }
    }
}

impl MidiIn {
    fn handle(&mut self, ev: &[u8], cx: &mut Cx) {
        let Some(&status) = ev.first() else { return };
        match self.kind {
            Kind::Raw => {
                for b in ev {
                    cx.outf(1, 1.0);
                    cx.outf(0, *b as f32);
                }
                return;
            }
            Kind::Sysex => {
                if status == 0xF0 {
                    for b in ev {
                        cx.outf(1, 1.0);
                        cx.outf(0, *b as f32);
                    }
                }
                return;
            }
            Kind::Realtime => {
                if status >= 0xF8 {
                    cx.outf(1, 1.0);
                    cx.outf(0, status as f32);
                }
                return;
            }
            _ => {}
        }
        if status < 0x80 || status >= 0xF0 {
            return;
        }
        let ty = status & 0xF0;
        let ch = (status & 0x0F) + 1;
        if let Some(c) = self.chan {
            if c != ch {
                return;
            }
        }
        let d1 = *ev.get(1).unwrap_or(&0) as f32;
        let d2 = *ev.get(2).unwrap_or(&0) as f32;
        let with_ch = self.chan.is_none();
        let chf = ch as f32;
        match (self.kind, ty) {
            (Kind::Note, 0x90) | (Kind::Note, 0x80) => {
                let vel = if ty == 0x80 { 0.0 } else { d2 };
                if with_ch {
                    cx.outf(2, chf);
                }
                cx.outf(1, vel);
                cx.outf(0, d1);
            }
            (Kind::Ctl, 0xB0) => {
                if let Some(n) = self.ctl {
                    if n as f32 != d1 {
                        return;
                    }
                    if with_ch {
                        cx.outf(1, chf);
                    }
                    cx.outf(0, d2);
                } else {
                    if with_ch {
                        cx.outf(2, chf);
                    }
                    cx.outf(1, d1);
                    cx.outf(0, d2);
                }
            }
            (Kind::Pgm, 0xC0) => {
                if with_ch {
                    cx.outf(1, chf);
                }
                cx.outf(0, d1 + 1.0);
            }
            (Kind::Bend, 0xE0) => {
                if with_ch {
                    cx.outf(1, chf);
                }
                cx.outf(0, d1 + d2 * 128.0);
            }
            (Kind::Touch, 0xD0) => {
                if with_ch {
                    cx.outf(1, chf);
                }
                cx.outf(0, d1);
            }
            (Kind::PolyTouch, 0xA0) => {
                if with_ch {
                    cx.outf(2, chf);
                }
                cx.outf(1, d1);
                cx.outf(0, d2);
            }
            _ => {}
        }
    }
}

struct MidiOut {
    kind: Kind,
    /// value stored from inlet 1 (velocity / controller number / note)
    v1: f32,
    chan: f32,
    raw: Vec<u8>,
}

impl MidiOut {
    fn new(kind: Kind, a: &[Atom]) -> MidiOut {
        match kind {
            Kind::Ctl => MidiOut { kind, v1: argf(a, 0, 0.0), chan: argf(a, 1, 1.0), raw: vec![] },
            _ => MidiOut { kind, v1: 0.0, chan: argf(a, 0, 1.0), raw: vec![] },
        }
    }
    fn status(&self, base: u8) -> u8 {
        let ch = (self.chan.max(1.0) as i32 - 1).rem_euclid(16) as u8;
        base | ch
    }
}

fn b7(f: f32) -> u8 {
    (f as i32).clamp(0, 127) as u8
}

impl Obj for MidiOut {
    fn ninlets(&self) -> usize {
        match self.kind {
            Kind::Note | Kind::Ctl | Kind::PolyTouch => 3,
            _ => 2,
        }
    }
    fn noutlets(&self) -> usize {
        0
    }
    fn list_method(&self) -> bool {
        false
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        let f = m.arg_f(0);
        let last = self.ninlets() - 1;
        if inlet > 0 {
            if self.kind == Kind::Raw {
                // port number: only one port is supported
            } else if inlet == last {
                self.chan = f;
            } else {
                self.v1 = f;
            }
            return;
        }
        let bytes: Vec<u8> = match self.kind {
            Kind::Note => vec![self.status(0x90), b7(f), b7(self.v1)],
            Kind::Ctl => vec![self.status(0xB0), b7(self.v1), b7(f)],
            Kind::Pgm => vec![self.status(0xC0), b7(f - 1.0)],
            Kind::Bend => {
                let v = (f as i32 + 8192).clamp(0, 16383);
                vec![self.status(0xE0), (v & 127) as u8, (v >> 7) as u8]
            }
            Kind::Touch => vec![self.status(0xD0), b7(f)],
            Kind::PolyTouch => vec![self.status(0xA0), b7(self.v1), b7(f)],
            _ => {
                // collect raw bytes into complete messages
                let b = (f as i32).clamp(0, 255) as u8;
                if b >= 0xF8 {
                    cx.w.midi_out.push(vec![b]);
                    return;
                }
                if b >= 0x80 && b != 0xF7 {
                    self.raw.clear();
                }
                self.raw.push(b);
                let st = self.raw[0];
                let need = match st & 0xF0 {
                    0xC0 | 0xD0 => 2,
                    0x80..=0xE0 => 3,
                    _ if st == 0xF0 => usize::MAX,
                    _ => 1,
                };
                let done = if st == 0xF0 { b == 0xF7 } else { self.raw.len() >= need };
                if !done || st < 0x80 {
                    if st < 0x80 {
                        self.raw.clear();
                    }
                    return;
                }
                std::mem::take(&mut self.raw)
            }
        };
        cx.w.midi_out.push(bytes);
    }
}
