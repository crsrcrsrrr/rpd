//! Audio and MIDI settings: what the configurator edits, saved in ~/.config/rpd/io.conf,
//! plus device/port scanning and the live status the editor shows.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct IoSettings {
    /// audio on (off = run on the system clock, like -nosound)
    pub audio: bool,
    /// "jack", "alsa" or None (JACK if available, else the default)
    pub api: Option<String>,
    /// output / input device name (substring match); None = default
    pub outdev: Option<String>,
    pub indev: Option<String>,
    pub sr: Option<f64>,
    /// how far ahead the engine computes, in ms
    pub audiobuf: f64,
    pub nin: usize,
    pub nout: usize,
    pub midi: bool,
    /// hardware MIDI ports to connect (besides the virtual "rpd in"/"rpd out")
    pub midiin: Vec<String>,
    pub midiout: Vec<String>,
}

/// Default output buffer (ms) beyond the device period.  Linux runs the DSP thread at
/// real-time priority, so a small one is safe there; elsewhere that isn't tested yet.
pub const DEFAULT_AUDIOBUF: f64 = if cfg!(target_os = "linux") { 5.0 } else { 20.0 };

impl Default for IoSettings {
    fn default() -> Self {
        IoSettings { audio: true, api: None, outdev: None, indev: None, sr: None, audiobuf: DEFAULT_AUDIOBUF, nin: 2, nout: 2, midi: true, midiin: vec![], midiout: vec![] }
    }
}

impl IoSettings {
    pub fn conf_path() -> Option<PathBuf> {
        let base = crate::paths::config()?;
        Some(base.join("rpd").join("io.conf"))
    }

    /// The saved settings, if any.
    pub fn load() -> Option<IoSettings> {
        let text = std::fs::read_to_string(Self::conf_path()?).ok()?;
        let mut s = IoSettings { midiin: vec![], midiout: vec![], ..Default::default() };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (k, v) = line.split_once(' ').map(|(k, v)| (k, v.trim())).unwrap_or((line, ""));
            let opt = |v: &str| if v.is_empty() || v == "default" { None } else { Some(v.to_string()) };
            match k {
                "audio" => s.audio = v != "off",
                "api" => s.api = opt(v),
                "outdev" => s.outdev = opt(v),
                "indev" => s.indev = opt(v),
                "sr" => s.sr = v.parse().ok(),
                "audiobuf" => s.audiobuf = v.parse().unwrap_or(DEFAULT_AUDIOBUF),
                "inchannels" => s.nin = v.parse().unwrap_or(2),
                "outchannels" => s.nout = v.parse().unwrap_or(2),
                "midi" => s.midi = v != "off",
                "midiin" => s.midiin.push(v.to_string()),
                "midiout" => s.midiout.push(v.to_string()),
                _ => {}
            }
        }
        Some(s)
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let p = Self::conf_path().ok_or("no home directory")?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {}", d.display(), e))?;
        }
        let o = |v: &Option<String>| v.clone().unwrap_or_else(|| "default".into());
        let mut t = String::from("# rpd audio/MIDI settings (written by the editor's I/O panel)\n");
        t += &format!("audio {}\napi {}\noutdev {}\nindev {}\n", if self.audio { "on" } else { "off" }, o(&self.api), o(&self.outdev), o(&self.indev));
        t += &format!("sr {}\naudiobuf {}\ninchannels {}\noutchannels {}\n", self.sr.map(|x| x.to_string()).unwrap_or_else(|| "default".into()), self.audiobuf, self.nin, self.nout);
        t += &format!("midi {}\n", if self.midi { "on" } else { "off" });
        for m in &self.midiin {
            t += &format!("midiin {}\n", m);
        }
        for m in &self.midiout {
            t += &format!("midiout {}\n", m);
        }
        std::fs::write(&p, t).map_err(|e| format!("{}: {}", p.display(), e))?;
        Ok(p)
    }
}

/// Devices and ports found on the system.
#[derive(Clone, Default, Debug)]
pub struct Scan {
    pub apis: Vec<String>,
    pub outs: Vec<String>,
    pub ins: Vec<String>,
    pub midi_ins: Vec<String>,
    pub midi_outs: Vec<String>,
}

/// Counters the audio callback updates, for the status lines.
#[derive(Default)]
pub struct Live {
    /// samples per device callback (all channels)
    pub period: AtomicUsize,
    pub underruns: AtomicUsize,
}

/// What is running now.
#[derive(Clone, Default)]
pub struct IoStatus {
    pub audio: bool,
    pub api: String,
    pub dev: String,
    pub sr: f64,
    pub devch: usize,
    pub error: Option<String>,
    pub midi_ports: Vec<String>,
    pub live: Option<Arc<Live>>,
}

impl IoStatus {
    pub fn period_frames(&self) -> usize {
        self.live.as_ref().map(|l| l.period.load(Ordering::Relaxed)).unwrap_or(0) / self.devch.max(1)
    }
    pub fn underruns(&self) -> usize {
        self.live.as_ref().map(|l| l.underruns.load(Ordering::Relaxed)).unwrap_or(0)
    }
}

/// The audio host for an API choice: JACK when asked for (or by default, if it is running),
/// a host named by the choice (ASIO, WASAPI, ALSA), else the system default (ALSA on Linux,
/// WASAPI on Windows).
pub fn pick_host(api: &Option<String>) -> cpal::Host {
    let want_jack = match api.as_deref() {
        Some("jack") => true,
        Some(_) => false,
        None => true,
    };
    // any other API by name, as the settings list them: "alsa", "wasapi", "asio"...
    if let Some(name) = api.as_deref().filter(|n| *n != "jack") {
        if let Some(id) = cpal::available_hosts().into_iter().find(|id| format!("{:?}", id).eq_ignore_ascii_case(name)) {
            match cpal::host_from_id(id) {
                Ok(h) => return h,
                Err(e) => eprintln!("warning: {}: {}, using the default audio API", name, e),
            }
        } else {
            eprintln!("warning: audio API {} not available, using the default", name);
        }
    }
    if want_jack {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Ok(h) = cpal::host_from_id(cpal::HostId::Jack) {
            use cpal::traits::HostTrait;
            if h.default_output_device().is_some() {
                return h;
            }
        }
        if api.is_some() {
            eprintln!("warning: JACK not available, using the default audio API");
        }
    }
    cpal::default_host()
}

/// Look for devices (for the chosen API) and MIDI ports.
pub fn scan(api: &Option<String>) -> Scan {
    use cpal::traits::{DeviceTrait, HostTrait};
    let mut s = Scan::default();
    for id in cpal::available_hosts() {
        s.apis.push(format!("{:?}", id).to_lowercase());
    }
    let host = pick_host(api);
    if let Ok(d) = host.output_devices() {
        s.outs = d.filter_map(|d| d.name().ok()).collect();
    }
    if let Ok(d) = host.input_devices() {
        s.ins = d.filter_map(|d| d.name().ok()).collect();
    }
    // ALSA sequencer ports, always; on JACK they are listed first, as "alsa: <port>", then
    // JACK's own MIDI ports (rpd's JACK client takes those; ALSA ones connect through ALSA)
    let mut alsa_in: Vec<String> = vec![];
    let mut alsa_out: Vec<String> = vec![];
    if let Ok(mi) = midir::MidiInput::new("rpd-scan") {
        alsa_in = mi.ports().iter().filter_map(|p| mi.port_name(p).ok()).filter(|n| !n.contains("rpd")).map(|n| port_label(&n)).collect();
    }
    if let Ok(mo) = midir::MidiOutput::new("rpd-scan") {
        alsa_out = mo.ports().iter().filter_map(|p| mo.port_name(p).ok()).filter(|n| !n.contains("rpd")).map(|n| port_label(&n)).collect();
    }
    if matches!(api.as_deref(), None | Some("jack")) {
        if let Some((srcs, dsts)) = crate::jackio::midi_ports() {
            s.midi_ins = alsa_in.iter().map(|n| format!("{}{}", ALSA, n)).chain(srcs).collect();
            s.midi_outs = alsa_out.iter().map(|n| format!("{}{}", ALSA, n)).chain(dsts).collect();
            return s;
        }
    }
    s.midi_ins = alsa_in;
    s.midi_outs = alsa_out;
    s
}

/// Marks an ALSA MIDI port in the settings when the audio (and so MIDI) runs on JACK.
pub const ALSA: &str = "alsa: ";

/// A MIDI port's name without ALSA's trailing "client:port" numbers, which can change from
/// one boot to the next (ports are matched by substring, so the rest still finds it).
pub fn port_label(n: &str) -> String {
    if let Some((head, tail)) = n.rsplit_once(' ') {
        if let Some((a, b)) = tail.split_once(':') {
            if !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()) {
                return head.to_string();
            }
        }
    }
    n.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_labels() {
        assert_eq!(port_label("Midi Through:Midi Through Port-0 14:0"), "Midi Through:Midi Through Port-0");
        assert_eq!(port_label("nanoKONTROL2:nanoKONTROL2 MIDI 1 24:0"), "nanoKONTROL2:nanoKONTROL2 MIDI 1");
        assert_eq!(port_label("Some Port"), "Some Port");
        assert_eq!(port_label("ratio 3:2x"), "ratio 3:2x");
    }

    #[test]
    fn settings_round_trip() {
        let dir = std::env::temp_dir().join(format!("rpd-io-test-{}", std::process::id()));
        std::env::set_var("XDG_CONFIG_HOME", &dir);
        let s = IoSettings { audio: false, api: Some("alsa".into()), outdev: Some("hw:1".into()), sr: Some(44100.0), audiobuf: 35.0, nin: 0, nout: 6, midiin: vec!["A b".into(), "C".into()], ..Default::default() };
        s.save().unwrap();
        assert_eq!(IoSettings::load().unwrap(), s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
