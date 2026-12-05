//! JACK as one client named "rpd" (JACK adds -01, -02... for more instances) holding all of
//! rpd's ports: audio out_1..N and in_1..M, and MIDI midi_in / midi_out.  (cpal would make
//! separate cpal_client_out / cpal_client_in clients, and MIDI would be ALSA ports apart.)
//!
//! The process callback talks to the engine only through lock-free rings and never
//! allocates.  MIDI messages go through byte rings as [len lo, len hi, bytes...].

use crate::io::{IoStatus, Live};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const MIDI_TYPE: &str = "8 bit raw midi";
/// longest MIDI message passed through (sysex longer than this is dropped)
const MIDI_MAX: usize = 4096;

/// The engine's ends of the rings.
pub struct Ends {
    pub prod: rtrb::Producer<f32>,
    pub in_cons: Option<rtrb::Consumer<f32>>,
    pub midi_in: Option<rtrb::Consumer<u8>>,
    pub midi_out: Option<rtrb::Producer<u8>>,
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use jack::{AudioIn, AudioOut, Client, ClientOptions, Control, MidiIn, MidiOut, Port, PortFlags, ProcessScope, RawMidi};

    const AUDIO_TYPE: &str = "32 bit float mono audio";


    /// A client made but not active yet: enough to know the sample rate.
    pub struct Opened {
        client: Client,
        pub sr: f64,
    }

    /// Connect to a running JACK server (never start one).
    pub fn open() -> Result<Opened, String> {
        let (client, _) = Client::new("rpd", ClientOptions::NO_START_SERVER).map_err(|e| format!("JACK: {}", e))?;
        let sr = client.sample_rate() as f64;
        Ok(Opened { client, sr })
    }

    pub struct Running {
        client: Option<jack::AsyncClient<(), Proc>>,
    }

    impl Drop for Running {
        /// Deactivate, unregister our ports one by one, then close.  Closing a client that
        /// still holds ports makes the server notify the closing client of each port's removal
        /// after its notification thread has stopped; past about 30 ports (32 outs...) that fills
        /// the notification socket and jackd blocks on it for good, freezing every JACK client.
        fn drop(&mut self) {
            let Some(a) = self.client.take() else { return };
            if let Ok((client, (), p)) = a.deactivate() {
                let Proc { outs, ins, min, mout, .. } = p;
                for port in outs {
                    let _ = client.unregister_port(port);
                }
                for port in ins {
                    let _ = client.unregister_port(port);
                }
                if let Some(port) = min {
                    let _ = client.unregister_port(port);
                }
                if let Some(port) = mout {
                    let _ = client.unregister_port(port);
                }
            }
        }
    }

    pub struct Proc {
        outs: Vec<Port<AudioOut>>,
        ins: Vec<Port<AudioIn>>,
        min: Option<Port<MidiIn>>,
        mout: Option<Port<MidiOut>>,
        cons: rtrb::Consumer<f32>,
        in_prod: rtrb::Producer<f32>,
        mi_prod: Option<rtrb::Producer<u8>>,
        mo_cons: Option<rtrb::Consumer<u8>>,
        live: Arc<Live>,
        playing: Arc<AtomicBool>,
        mbuf: Box<[u8; MIDI_MAX]>,
    }

    impl jack::ProcessHandler for Proc {
        fn process(&mut self, _: &Client, ps: &ProcessScope) -> Control {
            let n = ps.n_frames() as usize;
            let devch = self.outs.len();
            self.live.period.store(n * devch, Ordering::Relaxed);
            // before playback starts: silence, and leave the ring to fill
            let playing = self.playing.load(Ordering::Relaxed);
            let want = n * devch;
            let avail = if playing { self.cons.slots().min(want) / devch * devch } else { 0 };
            if playing && avail < want {
                self.live.underruns.fetch_add(1, Ordering::Relaxed);
            }
            // the ring is interleaved; JACK has one buffer per channel
            if let Ok(chunk) = self.cons.read_chunk(avail) {
                let (a, b) = chunk.as_slices();
                for (c, port) in self.outs.iter_mut().enumerate() {
                    let out = port.as_mut_slice(ps);
                    for (i, o) in out.iter_mut().enumerate().take(n) {
                        let k = i * devch + c;
                        *o = if k >= avail {
                            0.0
                        } else if k < a.len() {
                            a[k]
                        } else {
                            b[k - a.len()]
                        };
                    }
                }
                chunk.commit_all();
            }
            let nin = self.ins.len();
            if nin > 0 {
                // input the engine hasn't taken is dropped rather than blocking
                if let Ok(mut chunk) = self.in_prod.write_chunk(n * nin) {
                    let (a, b) = chunk.as_mut_slices();
                    let alen = a.len();
                    for (c, port) in self.ins.iter().enumerate() {
                        for (i, &v) in port.as_slice(ps).iter().enumerate().take(n) {
                            let k = i * nin + c;
                            if k < alen {
                                a[k] = v;
                            } else {
                                b[k - alen] = v;
                            }
                        }
                    }
                    chunk.commit_all();
                }
            }
            if let (Some(p), Some(r)) = (&self.min, &mut self.mi_prod) {
                for ev in p.iter(ps) {
                    push_midi(r, ev.bytes);
                }
            }
            if let (Some(p), Some(r)) = (&mut self.mout, &mut self.mo_cons) {
                let mut w = p.writer(ps);
                // messages are written whole (one chunk), so a header means its bytes are there
                while r.slots() >= 2 {
                    let lo = r.pop().unwrap_or(0) as usize;
                    let hi = r.pop().unwrap_or(0) as usize;
                    let len = (lo | hi << 8).min(MIDI_MAX);
                    for k in 0..len {
                        self.mbuf[k] = r.pop().unwrap_or(0);
                    }
                    let _ = w.write(&RawMidi { time: 0, bytes: &self.mbuf[..len] });
                }
            }
            Control::Continue
        }
    }

    /// Register the ports, start the client, connect audio to the physical ports and MIDI to
    /// the ports named in the settings (substring match).
    pub fn start(o: Opened, nin: usize, nout: usize, midi: bool, midi_from: &[String], midi_to: &[String]) -> Result<(Running, Ends, IoStatus, Arc<AtomicBool>, Vec<String>), String> {
        let client = o.client;
        let e = |x: jack::Error| format!("JACK: {}", x);
        let nout = nout.max(1);
        let outs: Vec<Port<AudioOut>> = (1..=nout).map(|k| client.register_port(&format!("out_{}", k), AudioOut::default())).collect::<Result<_, _>>().map_err(e)?;
        let ins: Vec<Port<AudioIn>> = (1..=nin).map(|k| client.register_port(&format!("in_{}", k), AudioIn::default())).collect::<Result<_, _>>().map_err(e)?;
        let (min, mout) = if midi {
            (Some(client.register_port("midi_in", MidiIn::default()).map_err(e)?), Some(client.register_port("midi_out", MidiOut::default()).map_err(e)?))
        } else {
            (None, None)
        };
        let me = client.name().to_string();
        let out_names: Vec<String> = outs.iter().filter_map(|p| p.name().ok()).collect();
        let in_names: Vec<String> = ins.iter().filter_map(|p| p.name().ok()).collect();
        let cap = 32768 * nout;
        let (prod, cons) = rtrb::RingBuffer::<f32>::new(cap);
        let (in_prod, in_cons) = rtrb::RingBuffer::<f32>::new(32768 * nin.max(1) * 2);
        let (mi_prod, mi_cons) = rtrb::RingBuffer::<u8>::new(1 << 16);
        let (mo_prod, mo_cons) = rtrb::RingBuffer::<u8>::new(1 << 16);
        let live = Arc::new(Live::default());
        // known now: the engine sizes its first fill by it, before any callback has run
        live.period.store(client.buffer_size() as usize * nout, Ordering::Relaxed);
        let playing = Arc::new(AtomicBool::new(false));
        let sr = o.sr;
        let proc_ = Proc {
            outs,
            ins,
            min,
            mout,
            cons,
            in_prod,
            mi_prod: midi.then_some(mi_prod),
            mo_cons: midi.then_some(mo_cons),
            live: live.clone(),
            playing: playing.clone(),
            mbuf: Box::new([0; MIDI_MAX]),
        };
        let active = client.activate_async((), proc_).map_err(e)?;
        let c = active.as_client();
        // audio to and from the physical ports, in order
        let phys_play = c.ports(None, Some(AUDIO_TYPE), PortFlags::IS_INPUT | PortFlags::IS_PHYSICAL);
        for (a, b) in out_names.iter().zip(phys_play.iter()) {
            let _ = c.connect_ports_by_name(a, b);
        }
        let phys_cap = c.ports(None, Some(AUDIO_TYPE), PortFlags::IS_OUTPUT | PortFlags::IS_PHYSICAL);
        for (a, b) in phys_cap.iter().zip(in_names.iter()) {
            let _ = c.connect_ports_by_name(a, b);
        }
        let mut names = vec![];
        if midi {
            names.push(format!("{}:midi_in / {}:midi_out (JACK)", me, me));
            let srcs = c.ports(None, Some(MIDI_TYPE), PortFlags::IS_OUTPUT);
            // "alsa: ..." entries are ALSA ports, connected through ALSA, not here
            for want in midi_from.iter().filter(|w| !w.starts_with(crate::io::ALSA)) {
                match srcs.iter().find(|p| p.contains(want.as_str()) && !p.starts_with(&format!("{}:", me))) {
                    Some(p) => match c.connect_ports_by_name(p, &format!("{}:midi_in", me)) {
                        Ok(()) => names.push(format!("in: {}", p)),
                        Err(x) => eprintln!("midi: {}: {}", p, x),
                    },
                    None => eprintln!("midi: no JACK MIDI output matching '{}'", want),
                }
            }
            let dsts = c.ports(None, Some(MIDI_TYPE), PortFlags::IS_INPUT);
            for want in midi_to.iter().filter(|w| !w.starts_with(crate::io::ALSA)) {
                match dsts.iter().find(|p| p.contains(want.as_str()) && !p.starts_with(&format!("{}:", me))) {
                    Some(p) => match c.connect_ports_by_name(&format!("{}:midi_out", me), p) {
                        Ok(()) => names.push(format!("out: {}", p)),
                        Err(x) => eprintln!("midi: {}: {}", p, x),
                    },
                    None => eprintln!("midi: no JACK MIDI input matching '{}'", want),
                }
            }
        }
        let status = IoStatus { audio: true, api: "Jack".into(), dev: format!("{} (JACK client)", me), sr, devch: nout, error: None, midi_ports: vec![], live: Some(live) };
        let ends = Ends { prod, in_cons: (nin > 0).then_some(in_cons), midi_in: midi.then_some(mi_cons), midi_out: midi.then_some(mo_prod) };
        Ok((Running { client: Some(active) }, ends, status, playing, names))
    }

    /// JACK MIDI ports other than rpd's own, for the settings panel: (outputs, inputs) as seen
    /// from the ports' side -- outputs are what rpd can take MIDI in from.
    pub fn midi_ports() -> Option<(Vec<String>, Vec<String>)> {
        let (c, _) = Client::new("rpd-scan", ClientOptions::NO_START_SERVER).ok()?;
        let mine = |p: &String| p.starts_with("rpd:") || p.starts_with("rpd-") || p.starts_with("rpd-scan:");
        let srcs = c.ports(None, Some(MIDI_TYPE), PortFlags::IS_OUTPUT).into_iter().filter(|p| !mine(p)).collect();
        let dsts = c.ports(None, Some(MIDI_TYPE), PortFlags::IS_INPUT).into_iter().filter(|p| !mine(p)).collect();
        Some((srcs, dsts))
    }

}
#[cfg(target_os = "linux")]
pub use imp::*;

/// No JACK here (Windows, macOS): rpd uses cpal's WASAPI / ASIO / CoreAudio instead.
#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;
    pub struct Opened {
        pub sr: f64,
    }
    pub struct Running;
    pub fn open() -> Result<Opened, String> {
        Err("JACK isn't available on this system".into())
    }
    pub fn start(_: Opened, _: usize, _: usize, _: bool, _: &[String], _: &[String]) -> Result<(Running, Ends, IoStatus, Arc<AtomicBool>, Vec<String>), String> {
        Err("JACK isn't available on this system".into())
    }
    pub fn midi_ports() -> Option<(Vec<String>, Vec<String>)> {
        None
    }
    #[allow(dead_code)]
    fn _uses(_: Live, _: Ordering) {}
}
#[cfg(not(target_os = "linux"))]
pub use imp::*;

/// Queue a MIDI message as one chunk (header and bytes appear to the reader together).
/// false if it doesn't fit.  Doesn't allocate: safe in the process callback.
pub fn push_midi(r: &mut rtrb::Producer<u8>, msg: &[u8]) -> bool {
    let len = msg.len();
    if len == 0 || len > MIDI_MAX {
        return false;
    }
    let Ok(mut chunk) = r.write_chunk(len + 2) else { return false };
    let (a, b) = chunk.as_mut_slices();
    let alen = a.len();
    let byte = |k: usize| match k {
        0 => len as u8,
        1 => (len >> 8) as u8,
        _ => msg[k - 2],
    };
    for k in 0..len + 2 {
        if k < alen {
            a[k] = byte(k);
        } else {
            b[k - alen] = byte(k);
        }
    }
    chunk.commit_all();
    true
}

/// Take one MIDI message the process callback queued.
pub fn pop_midi(r: &mut rtrb::Consumer<u8>) -> Option<Vec<u8>> {
    if r.slots() < 2 {
        return None;
    }
    let lo = r.pop().ok()? as usize;
    let hi = r.pop().ok()? as usize;
    let len = lo | hi << 8;
    let mut v = Vec::with_capacity(len);
    for _ in 0..len {
        v.push(r.pop().ok()?);
    }
    Some(v)
}
