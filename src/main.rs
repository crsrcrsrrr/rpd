//! rpd — a Pure Data engine in Rust.

mod atom;
mod engine;
mod gui;
mod objects;
mod patch;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use engine::Engine;
use std::io::BufRead;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const USAGE: &str = "usage: rpd [options] [patch.pd ...]

audio:
  -r <rate>            sample rate (default: device rate, or 48000)
  -outchannels <n>     dac~ channels (default 2)
  -inchannels <n>      adc~ channels (default 2; 0 disables input)
  -audiobuf <ms>       output buffer in milliseconds (default 20)
  -nosound             run in real time without audio devices
  -listdev             list audio devices and exit
  -audiodev <name>     use the output device whose name contains <name>
  -midiin <name>       also connect MIDI input from the port whose name contains <name>
  -midiout <name>      send MIDI to the port whose name contains <name>
  -nomidi              no MIDI (by default virtual ports named rpd are created)
  -jack / -alsa        choose the audio API (default: JACK if a server is running)

offline:
  -render <file.wav> <seconds>   compute dac~ output into a 32-bit float WAV and exit
                                 (DSP is switched on automatically)
  -batch               run as fast as possible until the patch sends 'pd quit'
  -time <seconds>      stop after this much logical time (with -batch/-nosound)

patches and messages:
  -path <dir>          add an abstraction search path (repeatable); the search
                       order is Pd's: paths from ~/.pdsettings, -path, then the
                       standard folders (~/Documents/Pd/externals, /usr/lib/pd/extra...)
  -noprefs             don't read search paths from Pd's preferences (~/.pdsettings)
  -nostdpath           don't search the standard folders
  -open <patch>        open a patch (same as naming it at the end)
  -send <msg>          send messages after loading, e.g. -send \"pd dsp 1\"
  -dsp                 switch DSP on after loading
  -nostdin             don't read FUDI messages (\"name msg;\") from stdin
  -check               load the patches (no loadbang, no DSP), report errors and exit
  -verbose             print extra information
  -gui                 open the patches in the SDL patch editor (or a new patch)
";

struct Opts {
    sr: Option<f64>,
    nout: usize,
    nin: usize,
    audiobuf: f64,
    nosound: bool,
    render: Option<(PathBuf, f64)>,
    batch: bool,
    time: Option<f64>,
    paths: Vec<PathBuf>,
    patches: Vec<PathBuf>,
    sends: Vec<String>,
    dsp: bool,
    stdin: bool,
    verbose: bool,
    listdev: bool,
    audiodev: Option<String>,
    check: bool,
    api: Option<String>,
    midi: bool,
    midiin: Option<String>,
    midiout: Option<String>,
    gui: bool,
    prefs: bool,
    stdpath: bool,
}

fn parse_args() -> Result<Opts, String> {
    let mut o = Opts {
        sr: None,
        nout: 2,
        nin: 2,
        audiobuf: 20.0,
        nosound: false,
        render: None,
        batch: false,
        time: None,
        paths: vec![],
        patches: vec![],
        sends: vec![],
        dsp: false,
        stdin: true,
        verbose: false,
        listdev: false,
        audiodev: None,
        check: false,
        api: None,
        midi: true,
        midiin: None,
        midiout: None,
        gui: false,
        prefs: true,
        stdpath: true,
    };
    let mut args = std::env::args().skip(1);
    let num = |a: Option<String>, flag: &str| -> Result<f64, String> { a.and_then(|s| s.parse().ok()).ok_or(format!("{} needs a number", flag)) };
    while let Some(a) = args.next() {
        match a.as_str() {
            "-r" => o.sr = Some(num(args.next(), "-r")?),
            "-outchannels" => o.nout = num(args.next(), &a)? as usize,
            "-inchannels" => o.nin = num(args.next(), &a)? as usize,
            "-channels" => {
                let n = num(args.next(), &a)? as usize;
                o.nin = n;
                o.nout = n;
            }
            "-audiobuf" => o.audiobuf = num(args.next(), &a)?,
            "-nosound" | "-noaudio" => o.nosound = true,
            "-render" => {
                let f = args.next().ok_or("-render needs a file")?;
                let s = num(args.next(), "-render")?;
                o.render = Some((PathBuf::from(f), s));
            }
            "-batch" => o.batch = true,
            "-time" => o.time = Some(num(args.next(), &a)?),
            "-path" => o.paths.push(PathBuf::from(args.next().ok_or("-path needs a dir")?)),
            "-open" => o.patches.push(PathBuf::from(args.next().ok_or("-open needs a file")?)),
            "-send" => o.sends.push(args.next().ok_or("-send needs a message")?),
            "-dsp" => o.dsp = true,
            "-nostdin" => o.stdin = false,
            "-stdin" => o.stdin = true,
            "-verbose" => o.verbose = true,
            "-listdev" => o.listdev = true,
            "-check" => o.check = true,
            "-jack" => o.api = Some("jack".into()),
            "-alsa" => o.api = Some("alsa".into()),
            "-audiodev" => o.audiodev = Some(args.next().ok_or("-audiodev needs a name")?),
            "-nomidi" => o.midi = false,
            "-midiin" => o.midiin = Some(args.next().ok_or("-midiin needs a name")?),
            "-midiout" => o.midiout = Some(args.next().ok_or("-midiout needs a name")?),
            "-gui" => o.gui = true,
            "-noprefs" => o.prefs = false,
            "-nostdpath" => o.stdpath = false,
            "-stdpath" => o.stdpath = true,
            "-nogui" | "-nrt" | "-rt" => {}
            "-h" | "-help" | "--help" => {
                print!("{}", USAGE);
                std::process::exit(0);
            }
            s if s.starts_with('-') => return Err(format!("unknown option {}", s)),
            _ => o.patches.push(PathBuf::from(a)),
        }
    }
    Ok(o)
}

/// Search paths and the "standardpath" flag from Pd's preferences file (~/.pdsettings).
fn pd_prefs() -> (Vec<PathBuf>, bool) {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return (vec![], true) };
    let Ok(text) = std::fs::read_to_string(home.join(".pdsettings")) else { return (vec![], true) };
    let mut paths: Vec<(u32, PathBuf)> = vec![];
    let mut npath = None;
    let mut std = true;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        if k == "npath" {
            npath = v.parse::<u32>().ok();
        } else if k == "standardpath" {
            std = v != "0";
        } else if let Some(n) = k.strip_prefix("path").and_then(|n| n.parse::<u32>().ok()) {
            let p = match v.strip_prefix("~/") {
                Some(r) => home.join(r),
                None => PathBuf::from(v),
            };
            paths.push((n, p));
        }
    }
    paths.sort_by_key(|x| x.0);
    if let Some(n) = npath {
        paths.retain(|x| x.0 <= n);
    }
    (paths.into_iter().map(|x| x.1).collect(), std)
}

/// Pd's search order: preference paths, -path arguments, then the standard folders.
fn search_paths(o: &Opts) -> Vec<PathBuf> {
    let (prefs, std) = if o.prefs { pd_prefs() } else { (vec![], true) };
    let mut v: Vec<PathBuf> = prefs;
    v.extend(o.paths.iter().map(|p| std::fs::canonicalize(p).unwrap_or(p.clone())));
    if o.stdpath && std {
        v.extend(default_paths());
    }
    let mut seen = std::collections::HashSet::new();
    v.retain(|p| seen.insert(p.clone()));
    v
}

fn default_paths() -> Vec<PathBuf> {
    let mut v = vec![];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        v.push(home.join("Documents/Pd/externals"));
        v.push(home.join(".local/lib/pd/extra"));
        v.push(home.join("pd-externals"));
    }
    v.push(PathBuf::from("/usr/local/lib/pd-externals"));
    v.push(PathBuf::from("/usr/lib/pd/extra"));
    v.push(PathBuf::from("/usr/local/lib/pd/extra"));
    v
}

fn setup(o: &Opts, sr: f64) -> Engine {
    setup_gui(o, sr, false).0
}

/// Make the engine and load the patches: into the editor if `gui`, else headless.
fn setup_gui(o: &Opts, sr: f64, gui: bool) -> (Engine, Option<gui::Gui>) {
    let mut e = Engine::new(sr, o.nin, o.nout);
    e.w.verbose = o.verbose;
    e.w.no_loadbang = o.check;
    e.w.paths = search_paths(o);
    if o.verbose {
        for p in &e.w.paths {
            eprintln!("search path: {}", p.display());
        }
    }
    let mut g = None;
    if gui {
        match gui::Gui::new(&mut e, &o.patches) {
            Ok(x) => g = Some(x),
            Err(err) => eprintln!("gui: {} -- running without it", err),
        }
    }
    if g.is_none() {
        // RPD_DOCLOAD=1: load through the editor's document model (to test it against Pd)
        let docload = std::env::var_os("RPD_DOCLOAD").is_some();
        for p in &o.patches {
            if docload {
                let p = if p.is_absolute() { p.clone() } else { std::env::current_dir().unwrap_or_default().join(p) };
                if let Err(err) = gui::doc::open(&mut e, &p) {
                    eprintln!("error: {}", err);
                }
                continue;
            }
            if let Err(err) = patch::open_patch(&mut e, p, &[]) {
                eprintln!("error: {}", err);
            }
        }
    }
    for s in &o.sends {
        let s = if s.trim_end().ends_with(';') { s.clone() } else { format!("{};", s) };
        e.eval_text(&s);
    }
    if o.dsp {
        e.set_dsp(true);
    }
    (e, g)
}

fn spawn_stdin() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut buf = String::new();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            buf.push_str(&line);
            buf.push('\n');
            if buf.trim_end().ends_with(';') {
                if tx.send(std::mem::take(&mut buf)).is_err() {
                    break;
                }
            }
        }
    });
    rx
}

/// MIDI I/O through midir: virtual ports named "rpd" plus optional connections.
struct Midi {
    rx: mpsc::Receiver<Vec<u8>>,
    _ins: Vec<midir::MidiInputConnection<()>>,
    outs: Vec<midir::MidiOutputConnection>,
}

impl Midi {
    fn open(o: &Opts) -> Option<Midi> {
        if !o.midi {
            return None;
        }
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let mut ins = vec![];
        let mut outs = vec![];
        let cb = |tx: mpsc::Sender<Vec<u8>>| move |_: u64, msg: &[u8], _: &mut ()| {
            let _ = tx.send(msg.to_vec());
        };
        #[cfg(unix)]
        {
            use midir::os::unix::{VirtualInput, VirtualOutput};
            if let Ok(mi) = midir::MidiInput::new("rpd") {
                match mi.create_virtual("rpd in", cb(tx.clone()), ()) {
                    Ok(c) => ins.push(c),
                    Err(e) => eprintln!("midi: can't create input port: {}", e),
                }
            }
            if let Ok(mo) = midir::MidiOutput::new("rpd") {
                match mo.create_virtual("rpd out") {
                    Ok(c) => outs.push(c),
                    Err(e) => eprintln!("midi: can't create output port: {}", e),
                }
            }
        }
        if let Some(name) = &o.midiin {
            if let Ok(mi) = midir::MidiInput::new("rpd-in") {
                let port = mi.ports().into_iter().find(|p| mi.port_name(p).map(|n| n.contains(name.as_str())).unwrap_or(false));
                match port {
                    Some(p) => match mi.connect(&p, "rpd in", cb(tx.clone()), ()) {
                        Ok(c) => ins.push(c),
                        Err(e) => eprintln!("midi: {}: {}", name, e),
                    },
                    None => eprintln!("midi: no input port matching '{}'", name),
                }
            }
        }
        if let Some(name) = &o.midiout {
            if let Ok(mo) = midir::MidiOutput::new("rpd-out") {
                let port = mo.ports().into_iter().find(|p| mo.port_name(p).map(|n| n.contains(name.as_str())).unwrap_or(false));
                match port {
                    Some(p) => match mo.connect(&p, "rpd out") {
                        Ok(c) => outs.push(c),
                        Err(e) => eprintln!("midi: {}: {}", name, e),
                    },
                    None => eprintln!("midi: no output port matching '{}'", name),
                }
            }
        }
        Some(Midi { rx, _ins: ins, outs })
    }
    /// Move pending input into the engine and send its output.
    fn pump(m: &mut Option<Midi>, e: &mut Engine) {
        let Some(m) = m else {
            e.w.midi_out.clear();
            return;
        };
        while let Ok(msg) = m.rx.try_recv() {
            e.w.midi_in.push(msg);
        }
        for msg in e.w.midi_out.drain(..) {
            for c in m.outs.iter_mut() {
                let _ = c.send(&msg);
            }
        }
    }
}

fn drain(e: &mut Engine, rx: &Option<mpsc::Receiver<String>>) {
    if let Some(rx) = rx {
        while let Ok(t) = rx.try_recv() {
            e.eval_text(&t);
        }
    }
}

fn render(o: &Opts, file: &PathBuf, secs: f64) -> Result<(), String> {
    let sr = o.sr.unwrap_or(48000.0);
    let mut e = setup(o, sr);
    e.set_dsp(true);
    let spec = hound::WavSpec { channels: o.nout.max(1) as u16, sample_rate: sr as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(file, spec).map_err(|err| format!("{}: {}", file.display(), err))?;
    let total = (secs * sr).ceil() as u64;
    let n = e.w.n;
    let mut done = 0u64;
    let t0 = Instant::now();
    while done < total && !e.w.quit {
        e.tick();
        e.w.midi_out.clear();
        let take = ((total - done) as usize).min(n);
        for i in 0..take {
            for c in 0..o.nout {
                w.write_sample(e.w.dac[c * n + i]).map_err(|err| err.to_string())?;
            }
        }
        done += n as u64;
    }
    w.finalize().map_err(|err| err.to_string())?;
    if o.verbose {
        eprintln!("rendered {:.2}s in {:.2}s", secs, t0.elapsed().as_secs_f64());
    }
    Ok(())
}

fn run_nosound(o: &Opts, quit: Arc<AtomicBool>) {
    let sr = o.sr.unwrap_or(48000.0);
    let (mut e, mut gui) = setup_gui(o, sr, o.gui && !o.batch);
    let quit = quit.clone();
    let rx = if o.stdin { Some(spawn_stdin()) } else { None };
    let mut midi = if o.batch { None } else { Midi::open(o) };
    let start = Instant::now();
    let limit = o.time.map(|t| t * 1000.0);
    let batch = o.batch;
    // one scheduler step: Some(did work) or None to stop
    let step = move |e: &mut Engine| -> Option<bool> {
        drain(e, &rx);
        if e.w.quit || quit.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(l) = limit {
            if e.w.time >= l {
                return None;
            }
        }
        if batch {
            e.tick();
            e.w.midi_out.clear();
            return Some(true);
        }
        let due = start.elapsed().as_secs_f64() * 1000.0;
        if e.w.time <= due {
            Midi::pump(&mut midi, e);
            e.tick();
            Some(true)
        } else {
            Some(false)
        }
    };
    match gui.take() {
        Some(g) => run_split(e, g, step),
        None => run_alone(&mut e, step),
    }
}

/// Run the scheduler on this thread until it stops.
fn run_alone(e: &mut Engine, mut step: impl FnMut(&mut Engine) -> Option<bool>) {
    while let Some(did) = step(e) {
        if !did {
            std::thread::sleep(Duration::from_micros(500));
        }
    }
}

/// The engine behind the lock that the engine thread and the editor thread share.
struct Locked(Engine);
// SAFETY: the engine is not thread-safe (it uses Rc and RefCell, and the editor's documents
// hold Rcs into it), so it is only ever touched by the thread holding the mutex: the engine
// thread while it computes blocks, the editor thread while it handles input and draws.  No
// Rc or RefCell is used by both threads at once, and the editor is dropped under the lock
// after the engine thread has finished.
unsafe impl Send for Locked {}

/// Run the scheduler/DSP on its own thread and the editor on this one.  The engine thread
/// takes the lock only while it computes blocks; the editor takes it to handle input and
/// draw a frame, and shows the frame (texture upload, present) without it.
fn run_split(e: Engine, mut g: gui::Gui, mut step: impl FnMut(&mut Engine) -> Option<bool> + Send) {
    use std::sync::Mutex;
    let shared = Mutex::new(Locked(e));
    let stop = AtomicBool::new(false);
    std::thread::scope(|sc| {
        let engine = std::thread::Builder::new()
            .name("rpd engine".into())
            .stack_size(256 << 20)
            .spawn_scoped(sc, || {
                while !stop.load(Ordering::Relaxed) {
                    let r = {
                        let mut l = shared.lock().unwrap_or_else(|p| p.into_inner());
                        step(&mut l.0)
                    };
                    match r {
                        None => break,
                        Some(false) => std::thread::sleep(Duration::from_micros(500)),
                        Some(true) => {}
                    }
                }
                stop.store(true, Ordering::Relaxed);
            })
            .expect("engine thread");
        while !stop.load(Ordering::Relaxed) {
            let ok = {
                let mut l = shared.lock().unwrap_or_else(|p| p.into_inner());
                g.frame(&mut l.0)
            };
            g.present();
            if !ok {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        stop.store(true, Ordering::Relaxed);
        let _ = engine.join();
        // the editor's documents hold Rcs into the engine: drop them under the lock
        let l = shared.lock().unwrap_or_else(|p| p.into_inner());
        drop(g);
        drop(l);
    });
}

fn find_output(host: &cpal::Host, name: &Option<String>) -> Option<cpal::Device> {
    if let Some(n) = name {
        if let Ok(devs) = host.output_devices() {
            for d in devs {
                if d.name().map(|s| s.contains(n.as_str())).unwrap_or(false) {
                    return Some(d);
                }
            }
        }
        eprintln!("warning: no output device matching '{}', using default", n);
    }
    host.default_output_device()
}

fn pick_rate(dev: &cpal::Device, want: Option<f64>) -> Result<(cpal::SupportedStreamConfig, f64), String> {
    let def = dev.default_output_config().map_err(|e| e.to_string())?;
    let want = want.unwrap_or(48000.0) as u32;
    if let Ok(ranges) = dev.supported_output_configs() {
        for r in ranges {
            if r.sample_format() == cpal::SampleFormat::F32 && r.min_sample_rate().0 <= want && r.max_sample_rate().0 >= want {
                let c = r.with_sample_rate(cpal::SampleRate(want));
                let sr = want as f64;
                return Ok((c, sr));
            }
        }
    }
    let sr = def.sample_rate().0 as f64;
    Ok((def, sr))
}

fn pick_host(api: &Option<String>) -> cpal::Host {
    let want_jack = match api.as_deref() {
        Some("jack") => true,
        Some(_) => false,
        None => true,
    };
    if want_jack {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Ok(h) = cpal::host_from_id(cpal::HostId::Jack) {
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

fn run_audio(o: &Opts, quit: Arc<AtomicBool>) -> Result<(), String> {
    let host = pick_host(&o.api);
    let dev = find_output(&host, &o.audiodev).ok_or("no audio output device")?;
    let (cfg, sr) = pick_rate(&dev, o.sr)?;
    if o.sr.is_some() && o.sr != Some(sr) {
        eprintln!("warning: device can't do {} Hz, using {}", o.sr.unwrap(), sr);
    }
    let is_jack = format!("{:?}", host.id()) == "Jack";
    let fmt = cfg.sample_format();
    let mut config: cpal::StreamConfig = cfg.into();
    config.buffer_size = cpal::BufferSize::Default;
    if is_jack {
        // JACK makes as many ports as we ask for
        config.channels = o.nout.max(1) as u16;
    }
    let devch = config.channels as usize;
    let nout = o.nout;
    let block = 64usize;
    // the ring is large; the engine keeps it filled to `audiobuf` plus one device period
    let cap = 32768 * devch;
    let (mut prod, mut cons) = rtrb::RingBuffer::<f32>::new(cap);
    let period = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let underruns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // JACK calls back as soon as the stream is built; only count underruns once we've filled
    // the ring and started playing (before that the output is silence anyway)
    let playing = Arc::new(AtomicBool::new(false));
    let (period_cb, under_cb, play_cb) = (period.clone(), underruns.clone(), playing.clone());
    let (period_cb2, under_cb2, play_cb2) = (period.clone(), underruns.clone(), playing.clone());
    let err_fn = |err| eprintln!("audio error: {}", err);
    // load the patch (and editor) before the stream exists: JACK starts calling back as soon
    // as the stream is built, and it would only find an empty ring while we load
    let (mut e, mut gui) = setup_gui(o, sr, o.gui);
    let ostream = match fmt {
        cpal::SampleFormat::F32 => dev.build_output_stream(
            &config,
            move |out: &mut [f32], _| {
                period_cb.store(out.len(), Ordering::Relaxed);
                if cons.slots() < out.len() && play_cb.load(Ordering::Relaxed) {
                    under_cb.fetch_add(1, Ordering::Relaxed);
                }
                for s in out.iter_mut() {
                    *s = cons.pop().unwrap_or(0.0);
                }
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::I16 => dev.build_output_stream(
            &config,
            move |out: &mut [i16], _| {
                period_cb2.store(out.len(), Ordering::Relaxed);
                if cons.slots() < out.len() && play_cb2.load(Ordering::Relaxed) {
                    under_cb2.fetch_add(1, Ordering::Relaxed);
                }
                for s in out.iter_mut() {
                    *s = (cons.pop().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0) as i16;
                }
            },
            err_fn,
            None,
        ),
        f => return Err(format!("unsupported sample format {:?}", f)),
    }
    .map_err(|e| e.to_string())?;

    // optional input
    let nin = o.nin;
    let mut in_cons = None;
    let mut in_devch = 0;
    let mut _istream = None;
    if nin > 0 {
        if let Some(idev) = host.default_input_device() {
            if let Ok(icfg) = idev.default_input_config() {
                let mut ic: cpal::StreamConfig = icfg.clone().into();
                ic.sample_rate = cpal::SampleRate(sr as u32);
                if is_jack {
                    ic.channels = nin as u16;
                }
                in_devch = ic.channels as usize;
                let (mut ip, ic2) = rtrb::RingBuffer::<f32>::new(cap * 2);
                let st = if icfg.sample_format() == cpal::SampleFormat::F32 {
                    idev.build_input_stream(
                        &ic,
                        move |data: &[f32], _| {
                            for s in data {
                                let _ = ip.push(*s);
                            }
                        },
                        |e| eprintln!("audio input error: {}", e),
                        None,
                    )
                } else {
                    idev.build_input_stream(
                        &ic,
                        move |data: &[i16], _| {
                            for s in data {
                                let _ = ip.push(*s as f32 / 32768.0);
                            }
                        },
                        |e| eprintln!("audio input error: {}", e),
                        None,
                    )
                };
                match st {
                    Ok(s) => {
                        if s.play().is_ok() {
                            in_cons = Some(ic2);
                            _istream = Some(s);
                        }
                    }
                    Err(e) => eprintln!("warning: audio input disabled: {}", e),
                }
            }
        }
    }

    if o.verbose {
        eprintln!("audio: {} @ {} Hz, {} device channels, buffer {} ms", dev.name().unwrap_or_default(), sr, devch, o.audiobuf);
    }
    let rx = if o.stdin { Some(spawn_stdin()) } else { None };
    let mut midi = Midi::open(o);
    let limit = o.time.map(|t| t * 1000.0);
    let mut inbuf = vec![0.0f32; block * in_devch.max(1)];
    let target_base = ((o.audiobuf / 1000.0) * sr) as usize * devch;
    let quit2 = quit.clone();
    let step = move |e: &mut Engine| -> Option<bool> {
        drain(e, &rx);
        if e.w.quit || quit2.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(l) = limit {
            if e.w.time >= l {
                return None;
            }
        }
        let mut did = false;
        let target = (target_base + period.load(Ordering::Relaxed)).min(cap - block * devch);
        while cap - prod.slots() < target && prod.slots() >= block * devch {
            if let Some(ic) = &mut in_cons {
                if ic.slots() >= block * in_devch {
                    for x in inbuf.iter_mut() {
                        *x = ic.pop().unwrap_or(0.0);
                    }
                    for c in 0..nin.min(in_devch) {
                        for i in 0..block {
                            e.w.adc[c * block + i] = inbuf[i * in_devch + c];
                        }
                    }
                } else {
                    e.w.adc.iter_mut().for_each(|x| *x = 0.0);
                }
                // drop excess input to keep latency bounded
                while ic.slots() > block * in_devch * 8 {
                    let _ = ic.pop();
                }
            }
            Midi::pump(&mut midi, e);
            e.tick();
            for i in 0..block {
                for c in 0..devch {
                    let v = if c < nout { e.w.dac[c * block + i] } else { 0.0 };
                    let _ = prod.push(v);
                }
            }
            did = true;
            if e.w.quit {
                break;
            }
        }
        Some(did)
    };
    // fill the ring before the device starts pulling from it (no underruns at startup)
    let mut step = step;
    if step(&mut e).is_none() {
        return Ok(());
    }
    ostream.play().map_err(|e| e.to_string())?;
    playing.store(true, Ordering::Relaxed);
    match gui.take() {
        Some(g) => run_split(e, g, step),
        None => run_alone(&mut e, step),
    }
    if o.verbose {
        eprintln!("audio: {} underruns", underruns.load(Ordering::Relaxed));
    }
    Ok(())
}

fn list_devices() {
    let host = cpal::default_host();
    println!("host: {:?}", host.id());
    if let Ok(devs) = host.output_devices() {
        println!("output devices:");
        for d in devs {
            println!("  {}", d.name().unwrap_or_default());
        }
    }
    if let Ok(devs) = host.input_devices() {
        println!("input devices:");
        for d in devs {
            println!("  {}", d.name().unwrap_or_default());
        }
    }
}

fn main() {
    let o = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{}\n\n{}", e, USAGE);
            std::process::exit(1);
        }
    };
    if o.listdev {
        list_devices();
        return;
    }
    let quit = Arc::new(AtomicBool::new(false));
    {
        let q = quit.clone();
        let _ = ctrlc::set_handler(move || {
            if q.swap(true, Ordering::Relaxed) {
                std::process::exit(130);
            }
        });
    }
    // run the engine on a thread with a big stack: message passing is recursive, like Pd
    let res = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || -> Result<(), String> {
            if o.check {
                let _ = setup(&o, 48000.0);
                return Ok(());
            }
            if let Some((f, s)) = &o.render {
                return render(&o, f, *s);
            }
            if o.nosound || o.batch {
                run_nosound(&o, quit);
                return Ok(());
            }
            match run_audio(&o, quit.clone()) {
                Ok(()) => Ok(()),
                Err(e) => {
                    eprintln!("audio: {} -- running without sound", e);
                    run_nosound(&o, quit);
                    Ok(())
                }
            }
        })
        .expect("thread")
        .join();
    match res {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            eprintln!("error: {}", e);
            std::process::exit(1);
        }
        Err(_) => std::process::exit(101),
    }
}
