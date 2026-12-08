//! rpd — a Pure Data engine in Rust.

// Windows: a GUI program, so no console window opens beside the editor; started from a
// terminal it attaches to that terminal's console instead (win_console)
#![cfg_attr(windows, windows_subsystem = "windows")]

mod atom;
mod ds;
mod engine;
mod frametap;
mod doctap;
mod gem;
mod gui;
mod io;
mod jackio;
mod objects;
mod paths;
mod patch;
mod piece;
mod piecearrays;
mod piece_server;
mod platform;
mod sound;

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
  -audiobuf <ms>       output buffer in milliseconds (default 5 on Linux, else 20)
  -nort                Linux: don't run the DSP thread at real-time priority (by default it
                       asks for SCHED_FIFO 60 while audio is running: below JACK, above
                       ordinary programs; needs rtprio permission, else it carries on)
  -nosound             run in real time without audio devices
  -listdev             list audio devices and exit
  -audiodev <name>     use the output device whose name contains <name>
  -audioindev <name>   use the input device whose name contains <name>
  -midiin <name>       also connect MIDI input from the port whose name contains <name>
                       (repeatable)
  -midiout <name>      send MIDI to the port whose name contains <name> (repeatable)
                       Saved settings from the editor's I/O panel (~/.config/rpd/io.conf)
                       are the defaults; these flags override them.
  -nomidi              no MIDI (by default virtual ports named rpd are created)
  -jack / -alsa        choose the audio API (default: JACK if a server is running).
                       On JACK rpd is one client, \"rpd\", with ports out_N, in_N,
                       midi_in and midi_out (MIDI then goes through JACK, not ALSA)
  -asio / -wasapi      on Windows: ASIO (the device's ASIO driver) or WASAPI (default)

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
  -nogui               no patch editor (by default the patches open in the editor,
                       or a new patch if none is given; -batch/-render/-check never
                       open it, nor does a session without a display)
  -gui                 open the editor (the default; kept for old scripts)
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
    rt: bool,
    listdev: bool,
    audiodev: Option<String>,
    audioindev: Option<String>,
    check: bool,
    api: Option<String>,
    midi: bool,
    midiin: Vec<String>,
    midiout: Vec<String>,
    gui: bool,
    prefs: bool,
    stdpath: bool,
}

fn parse_args() -> Result<Opts, String> {
    let mut o = Opts {
        sr: None,
        nout: 2,
        nin: 2,
        audiobuf: io::DEFAULT_AUDIOBUF,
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
        rt: true,
        listdev: false,
        audiodev: None,
        audioindev: None,
        check: false,
        api: None,
        midi: true,
        midiin: vec![],
        midiout: vec![],
        gui: true,
        prefs: true,
        stdpath: true,
    };
    // the editor's saved audio/MIDI settings are the defaults for live runs; flags override
    let all: Vec<String> = std::env::args().skip(1).collect();
    // `rpd -pieceinfo <file.rpdp>`: its classes as "name<TAB>category<TAB>about" lines (for
    // pieces/publish.sh, which writes the piece server's index)
    if all.first().map(String::as_str) == Some("-pieceinfo") {
        let Some(f) = all.get(1) else { return Err("-pieceinfo needs a .rpdp file".into()) };
        for m in piece::probe_meta(std::path::Path::new(f))? {
            println!("{}\t{}\t{}", m.name, m.category, m.about.replace(['\t', '\n'], " "));
        }
        std::process::exit(0);
    }
    let offline = all.iter().any(|a| matches!(a.as_str(), "-batch" | "-render" | "-check" | "-noprefs" | "-listdev"));
    if !offline {
        if let Some(c) = io::IoSettings::load() {
            o.nosound = !c.audio;
            o.api = c.api;
            o.audiodev = c.outdev;
            o.audioindev = c.indev;
            o.sr = c.sr;
            o.audiobuf = c.audiobuf;
            o.nin = c.nin;
            o.nout = c.nout;
            o.midi = c.midi;
            o.midiin = c.midiin;
            o.midiout = c.midiout;
        }
    }
    let mut args = all.into_iter();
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
            "-nort" => o.rt = false,
            "-listdev" => o.listdev = true,
            "-check" => o.check = true,
            "-jack" => o.api = Some("jack".into()),
            "-alsa" => o.api = Some("alsa".into()),
            "-asio" => o.api = Some("asio".into()),
            "-wasapi" => o.api = Some("wasapi".into()),
            "-audiodev" => o.audiodev = Some(args.next().ok_or("-audiodev needs a name")?),
            "-nomidi" => o.midi = false,
            "-midiin" => o.midiin.push(args.next().ok_or("-midiin needs a name")?),
            "-midiout" => o.midiout.push(args.next().ok_or("-midiout needs a name")?),
            "-audioindev" => o.audioindev = Some(args.next().ok_or("-audioindev needs a name")?),
            "-gui" => o.gui = true,
            "-nogui" => o.gui = false,
            "-noprefs" => o.prefs = false,
            "-nostdpath" => o.stdpath = false,
            "-stdpath" => o.stdpath = true,
            "-nrt" | "-rt" => {}
            "-h" | "-help" | "--help" => {
                print!("{}", USAGE);
                std::process::exit(0);
            }
            s if s.starts_with('-') => return Err(format!("unknown option {}", s)),
            _ => o.patches.push(PathBuf::from(a)),
        }
    }
    // with no display SDL still finds a driver (a DRM render node) and would draw an editor
    // nobody can see: run without it instead
    #[cfg(all(unix, not(target_os = "macos")))]
    if o.gui && !o.batch && !o.check && o.render.is_none() && !o.listdev && ["DISPLAY", "WAYLAND_DISPLAY", "SDL_VIDEODRIVER"].iter().all(|v| std::env::var_os(v).is_none()) {
        eprintln!("gui: no display -- running without the editor (-nogui to say so)");
        o.gui = false;
    }
    Ok(o)
}

/// Search paths and the "standardpath" flag from Pd's preferences file (~/.pdsettings).
fn pd_prefs() -> (Vec<PathBuf>, bool) {
    let Some(home) = paths::home() else { return (vec![], true) };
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
    if let Some(home) = paths::home() {
        v.push(home.join("Documents").join("Pd").join("externals"));
        #[cfg(target_os = "macos")]
        v.push(home.join("Library").join("Pd"));
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            v.push(home.join(".local/lib/pd/extra"));
            v.push(home.join("pd-externals"));
        }
    }
    #[cfg(target_os = "macos")]
    v.push(PathBuf::from("/Library/Pd"));
    #[cfg(windows)]
    {
        // Pd for Windows: %APPDATA%\Pd, %CommonProgramFiles%\Pd, %ProgramFiles%\Pd\extra
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        if let Some(d) = env("APPDATA") {
            v.push(d.join("Pd"));
        }
        if let Some(d) = env("CommonProgramFiles") {
            v.push(d.join("Pd"));
        }
        if let Some(d) = env("ProgramFiles") {
            v.push(d.join("Pd").join("extra"));
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        v.push(PathBuf::from("/usr/local/lib/pd-externals"));
        v.push(PathBuf::from("/usr/lib/pd/extra"));
        v.push(PathBuf::from("/usr/local/lib/pd/extra"));
    }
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
        // set before the patches load, so a loadbang's `pd open` goes to the editor
        e.w.gui = true;
        match gui::Gui::new(&mut e, &o.patches) {
            Ok(x) => g = Some(x),
            Err(err) => eprintln!("gui: {} -- running without it", err),
        }
    }
    if g.is_none() {
        e.w.gui = false;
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
    /// the ports in use, for the editor's status lines
    names: Vec<String>,
    rx: mpsc::Receiver<Vec<u8>>,
    _ins: Vec<midir::MidiInputConnection<()>>,
    outs: Vec<midir::MidiOutputConnection>,
    /// MIDI through rpd's JACK client instead of ALSA
    jin: Option<rtrb::Consumer<u8>>,
    jout: Option<rtrb::Producer<u8>>,
}

impl Midi {
    /// ALSA MIDI: virtual "rpd in" / "rpd out" ports and the ports chosen in the settings.
    /// `jack`: MIDI already runs through rpd's JACK client; then only the settings' "alsa: "
    /// ports are opened here (no virtual ports).
    fn open(o: &io::IoSettings, jack: bool) -> Option<Midi> {
        if !o.midi {
            return None;
        }
        let pick = |v: &[String]| -> Vec<String> {
            if jack {
                v.iter().filter_map(|n| n.strip_prefix(io::ALSA).map(|s| s.to_string())).collect()
            } else {
                v.iter().map(|n| n.strip_prefix(io::ALSA).unwrap_or(n).to_string()).collect()
            }
        };
        let (want_in, want_out) = (pick(&o.midiin), pick(&o.midiout));
        let mut names = vec![];
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let mut ins = vec![];
        let mut outs = vec![];
        let cb = |tx: mpsc::Sender<Vec<u8>>| move |_: u64, msg: &[u8], _: &mut ()| {
            let _ = tx.send(msg.to_vec());
        };
        #[cfg(unix)]
        if !jack {
            use midir::os::unix::{VirtualInput, VirtualOutput};
            if let Ok(mi) = midir::MidiInput::new("rpd") {
                match mi.create_virtual("rpd in", cb(tx.clone()), ()) {
                    Ok(c) => {
                        ins.push(c);
                        names.push("in: rpd in (virtual)".to_string());
                    }
                    Err(e) => eprintln!("midi: can't create input port: {}", e),
                }
            }
            if let Ok(mo) = midir::MidiOutput::new("rpd") {
                match mo.create_virtual("rpd out") {
                    Ok(c) => {
                        outs.push(c);
                        names.push("out: rpd out (virtual)".to_string());
                    }
                    Err(e) => eprintln!("midi: can't create output port: {}", e),
                }
            }
        }
        for name in &want_in {
            if let Ok(mi) = midir::MidiInput::new("rpd-in") {
                let port = mi.ports().into_iter().find(|p| mi.port_name(p).map(|n| n.contains(name.as_str())).unwrap_or(false));
                match port {
                    Some(p) => match mi.connect(&p, "rpd in", cb(tx.clone()), ()) {
                        Ok(c) => {
                            ins.push(c);
                            names.push(format!("in: {}{}", if jack { io::ALSA } else { "" }, name));
                        }
                        Err(e) => eprintln!("midi: {}: {}", name, e),
                    },
                    None => eprintln!("midi: no input port matching '{}'", name),
                }
            }
        }
        for name in &want_out {
            if let Ok(mo) = midir::MidiOutput::new("rpd-out") {
                let port = mo.ports().into_iter().find(|p| mo.port_name(p).map(|n| n.contains(name.as_str())).unwrap_or(false));
                match port {
                    Some(p) => match mo.connect(&p, "rpd out") {
                        Ok(c) => {
                            outs.push(c);
                            names.push(format!("out: {}{}", if jack { io::ALSA } else { "" }, name));
                        }
                        Err(e) => eprintln!("midi: {}: {}", name, e),
                    },
                    None => eprintln!("midi: no output port matching '{}'", name),
                }
            }
        }
        Some(Midi { names, rx, _ins: ins, outs, jin: None, jout: None })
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
        if let Some(r) = &mut m.jin {
            while let Some(msg) = jackio::pop_midi(r) {
                e.w.midi_in.push(msg);
            }
        }
        for msg in e.w.midi_out.drain(..) {
            for c in m.outs.iter_mut() {
                let _ = c.send(&msg);
            }
            if let Some(r) = &mut m.jout {
                jackio::push_midi(r, &msg);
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

/// Batch mode: compute as fast as possible, no editor, no devices.
fn run_batch(o: &Opts, quit: Arc<AtomicBool>) {
    let sr = o.sr.unwrap_or(48000.0);
    let (mut e, _) = setup_gui(o, sr, false);
    let rx = if o.stdin { Some(spawn_stdin()) } else { None };
    let limit = o.time.map(|t| t * 1000.0);
    run_alone(&mut e, |e| {
        drain(e, &rx);
        if e.w.quit || quit.load(Ordering::Relaxed) || limit.map(|l| e.w.time >= l).unwrap_or(false) {
            return None;
        }
        e.tick();
        e.w.midi_out.clear();
        Some(Duration::ZERO)
    });
}

/// Real-time priority for the DSP thread, as Pd's -rt does: SCHED_FIFO 60, under JACK's
/// threads (jackd -P70 here) and the sound card's IRQ thread, above everything ordinary.
/// Without permission (no rtprio limit) it says so once and carries on as before.
#[cfg(target_os = "linux")]
fn realtime_thread(verbose: bool) {
    const PRIO: i32 = 60;
    // SAFETY: plain libc calls on the calling thread with an initialised sched_param
    let r = unsafe {
        let mut p: libc::sched_param = std::mem::zeroed();
        p.sched_priority = PRIO;
        libc::pthread_setschedparam(libc::pthread_self(), libc::SCHED_FIFO, &p)
    };
    if r != 0 {
        eprintln!("audio: no real-time priority for the DSP thread ({}); see -nort", std::io::Error::from_raw_os_error(r));
    } else if verbose {
        eprintln!("audio: DSP thread at real-time priority (SCHED_FIFO {})", PRIO);
    }
}

#[cfg(not(target_os = "linux"))]
fn realtime_thread(_verbose: bool) {}

/// Run the scheduler on this thread until it stops.
/// What a scheduler step returns: None to stop, else how long to sleep before the next
/// (zero: it computed something, go again).
type Nap = Option<Duration>;

/// Sleep until a block is due (between 0.2 and 5 ms; `ms` may be fractional).
fn nap_ms(ms: f64) -> Duration {
    Duration::from_secs_f64((ms / 1000.0).clamp(0.0002, 0.005))
}

fn run_alone(e: &mut Engine, mut step: impl FnMut(&mut Engine) -> Nap) {
    while let Some(nap) = step(e) {
        if !nap.is_zero() {
            std::thread::sleep(nap);
        }
    }
}

/// The engine behind the lock that the engine thread and the editor thread share.
struct Locked(Engine);
// SAFETY: the engine is not thread-safe (it uses Rc and RefCell, and the editor's documents
// hold Rcs into it), so it is only ever touched by the thread holding the mutex: the engine
// thread while it computes blocks, the editor thread while it handles input and draws.  No
// Rc or RefCell is used by both threads at once, and the editor is dropped (or handed back)
// only after the engine thread has finished.
unsafe impl Send for Locked {}

/// Run the scheduler/DSP on its own thread and the editor on this one.  The engine thread
/// takes the lock only while it computes blocks; the editor takes it to handle input and
/// draw a frame, and shows the frame (texture upload, present) without it.  Returns the
/// engine and editor when the editor asks for new audio/MIDI settings.
fn run_split(e: Engine, mut g: gui::Gui, rt: Option<bool>, mut step: impl FnMut(&mut Engine) -> Nap + Send) -> Option<(Engine, gui::Gui)> {
    use std::sync::Mutex;
    let shared = Mutex::new(Locked(e));
    let stop = AtomicBool::new(false);
    // std's mutex isn't fair: an engine that is behind (always has a block to compute) would
    // take the lock straight back every time and the editor would never get a frame in
    let gui_waiting = AtomicBool::new(false);
    let mut restart = false;
    std::thread::scope(|sc| {
        let engine = std::thread::Builder::new()
            .name("rpd engine".into())
            .stack_size(256 << 20)
            .spawn_scoped(sc, || {
                if let Some(verbose) = rt {
                    realtime_thread(verbose);
                }
                while !stop.load(Ordering::Relaxed) {
                    let r = {
                        let mut l = shared.lock().unwrap_or_else(|p| p.into_inner());
                        step(&mut l.0)
                    };
                    match r {
                        None => break,
                        Some(nap) if !nap.is_zero() => std::thread::sleep(nap),
                        Some(_) => {}
                    }
                    // let a waiting editor have its frame (but don't wait on it forever)
                    let mut spins = 0;
                    while gui_waiting.load(Ordering::Acquire) && spins < 200 && !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_micros(50));
                        spins += 1;
                    }
                }
                stop.store(true, Ordering::Relaxed);
            })
            .expect("engine thread");
        while !stop.load(Ordering::Relaxed) {
            let ok = {
                gui_waiting.store(true, Ordering::Release);
                let mut l = shared.lock().unwrap_or_else(|p| p.into_inner());
                gui_waiting.store(false, Ordering::Release);
                g.frame(&mut l.0)
            };
            g.present();
            if !ok {
                break;
            }
            if g.io_request.is_some() {
                restart = true;
                break;
            }
            // sleep until input (or a short while, to see engine-driven changes)
            g.wait_input(Duration::from_millis(12));
        }
        stop.store(true, Ordering::Relaxed);
        let _ = engine.join();
    });
    let e = shared.into_inner().unwrap_or_else(|p| p.into_inner()).0;
    if restart {
        return Some((e, g));
    }
    // the editor's documents hold Rcs into the engine: drop the editor first
    drop(g);
    drop(e);
    None
}

fn find_device(host: &cpal::Host, name: &Option<String>, output: bool) -> Option<cpal::Device> {
    if let Some(n) = name {
        let devs = if output { host.output_devices().ok().map(|d| d.collect::<Vec<_>>()) } else { host.input_devices().ok().map(|d| d.collect::<Vec<_>>()) };
        if let Some(d) = devs.unwrap_or_default().into_iter().find(|d| d.name().map(|s| s.contains(n.as_str())).unwrap_or(false)) {
            return Some(d);
        }
        eprintln!("warning: no {} device matching '{}', using default", if output { "output" } else { "input" }, n);
    }
    if output {
        host.default_output_device()
    } else {
        host.default_input_device()
    }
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
    // no float config at that rate (ASIO drivers mostly give 32-bit ints): any format
    if let Ok(ranges) = dev.supported_output_configs() {
        for r in ranges {
            if r.min_sample_rate().0 <= want && r.max_sample_rate().0 >= want {
                return Ok((r.with_sample_rate(cpal::SampleRate(want)), want as f64));
            }
        }
    }
    let sr = def.sample_rate().0 as f64;
    Ok((def, sr))
}

/// An output device picked (not yet started): enough to know the sample rate.
enum Device {
    Cpal { host: cpal::Host, dev: cpal::Device, cfg: cpal::SupportedStreamConfig, sr: f64 },
    /// rpd's own JACK client
    Jack(jackio::Opened),
}

impl Device {
    fn sr(&self) -> f64 {
        match self {
            Device::Cpal { sr, .. } => *sr,
            Device::Jack(j) => j.sr,
        }
    }
}

fn open_device(io: &io::IoSettings) -> Result<Device, String> {
    // JACK (asked for, or by default when a server is running): one client of our own
    match io.api.as_deref() {
        None | Some("jack") => match jackio::open() {
            Ok(j) => {
                if io.sr.is_some() && io.sr != Some(j.sr) {
                    eprintln!("warning: JACK runs at {} Hz, not {}", j.sr, io.sr.unwrap());
                }
                return Ok(Device::Jack(j));
            }
            Err(e) if io.api.is_some() => return Err(e),
            Err(_) => {}
        },
        _ => {}
    }
    let host = io::pick_host(&io.api);
    let dev = find_device(&host, &io.outdev, true).ok_or("no audio output device")?;
    let (cfg, sr) = pick_rate(&dev, io.sr)?;
    if io.sr.is_some() && io.sr != Some(sr) {
        eprintln!("warning: device can't do {} Hz, using {}", io.sr.unwrap(), sr);
    }
    Ok(Device::Cpal { host, dev, cfg, sr })
}

/// Running streams and the engine's ends of their rings.
/// What keeps the sound going: cpal streams, or the JACK client (held, never read: dropping
/// them stops the sound).
#[allow(dead_code)]
enum Streams {
    Cpal(cpal::Stream, Option<cpal::Stream>),
    Jack(jackio::Running),
}

impl Streams {
    fn play(&self) -> Result<(), String> {
        match self {
            Streams::Cpal(o, _) => o.play().map_err(|e| e.to_string()),
            Streams::Jack(_) => Ok(()), // running already, silent until `playing`
        }
    }
}

struct Audio {
    streams: Streams,
    /// JACK MIDI ends, when the JACK client has MIDI ports
    jmidi: Option<(rtrb::Consumer<u8>, rtrb::Producer<u8>, Vec<String>)>,
    prod: rtrb::Producer<f32>,
    in_cons: Option<rtrb::Consumer<f32>>,
    cap: usize,
    devch: usize,
    in_devch: usize,
    live: Arc<io::Live>,
    playing: Arc<AtomicBool>,
    status: io::IoStatus,
}

/// The output stream in the device's own sample format, pulling float samples from the ring.
fn out_stream<T>(dev: &cpal::Device, config: &cpal::StreamConfig, mut cons: rtrb::Consumer<f32>, live: Arc<io::Live>, playing: Arc<AtomicBool>) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    dev.build_output_stream(
        config,
        move |out: &mut [T], _| {
            live.period.store(out.len(), Ordering::Relaxed);
            if cons.slots() < out.len() && playing.load(Ordering::Relaxed) {
                live.underruns.fetch_add(1, Ordering::Relaxed);
            }
            for s in out.iter_mut() {
                *s = T::from_sample(cons.pop().unwrap_or(0.0).clamp(-1.0, 1.0));
            }
        },
        |err| eprintln!("audio error: {}", err),
        None,
    )
}

/// The input stream in the device's own sample format, pushing float samples to the ring.
fn in_stream<T>(dev: &cpal::Device, config: &cpal::StreamConfig, mut ip: rtrb::Producer<f32>) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    dev.build_input_stream(
        config,
        move |data: &[T], _| {
            for s in data {
                let _ = ip.push(s.to_sample::<f32>());
            }
        },
        |e| eprintln!("audio input error: {}", e),
        None,
    )
}

fn build_audio(d: Device, io: &io::IoSettings) -> Result<Audio, String> {
    let (host, dev, cfg, sr) = match d {
        Device::Cpal { host, dev, cfg, sr } => (host, dev, cfg, sr),
        Device::Jack(j) => {
            let (run, ends, status, playing, names) = jackio::start(j, io.nin, io.nout, io.midi, &io.midiin, &io.midiout)?;
            let jackio::Ends { prod, in_cons, midi_in, midi_out } = ends;
            let devch = status.devch;
            let live = status.live.clone().unwrap();
            let jmidi = match (midi_in, midi_out) {
                (Some(i), Some(o)) => Some((i, o, names)),
                _ => None,
            };
            return Ok(Audio { streams: Streams::Jack(run), jmidi, prod, in_cons, cap: 32768 * devch, devch, in_devch: io.nin, live, playing, status });
        }
    };
    let is_jack = format!("{:?}", host.id()) == "Jack";
    let fmt = cfg.sample_format();
    let mut config: cpal::StreamConfig = cfg.into();
    config.buffer_size = cpal::BufferSize::Default;
    if is_jack {
        // JACK makes as many ports as we ask for
        config.channels = io.nout.max(1) as u16;
    }
    let devch = config.channels as usize;
    // the ring is large; the engine keeps it filled to `audiobuf` plus one device period
    let cap = 32768 * devch;
    let (prod, cons) = rtrb::RingBuffer::<f32>::new(cap);
    let live = Arc::new(io::Live::default());
    // JACK calls back as soon as the stream is built; only count underruns once we've filled
    // the ring and started playing (before that the output is silence anyway)
    let playing = Arc::new(AtomicBool::new(false));
    let ostream = {
        use cpal::SampleFormat as F;
        let (l, p) = (live.clone(), playing.clone());
        match fmt {
            F::F32 => out_stream::<f32>(&dev, &config, cons, l, p),
            F::F64 => out_stream::<f64>(&dev, &config, cons, l, p),
            F::I16 => out_stream::<i16>(&dev, &config, cons, l, p),
            F::I32 => out_stream::<i32>(&dev, &config, cons, l, p),
            F::I8 => out_stream::<i8>(&dev, &config, cons, l, p),
            F::I64 => out_stream::<i64>(&dev, &config, cons, l, p),
            F::U8 => out_stream::<u8>(&dev, &config, cons, l, p),
            F::U16 => out_stream::<u16>(&dev, &config, cons, l, p),
            F::U32 => out_stream::<u32>(&dev, &config, cons, l, p),
            F::U64 => out_stream::<u64>(&dev, &config, cons, l, p),
            f => return Err(format!("unsupported sample format {:?}", f)),
        }
    }
    .map_err(|e| e.to_string())?;

    // optional input
    let nin = io.nin;
    let mut in_cons = None;
    let mut in_devch = 0;
    let mut istream = None;
    if nin > 0 {
        // ASIO: input and output are one driver, and cpal shares its buffers only between
        // clones of one Device; a second Device for input would recreate the driver's
        // buffers without the output's, and the output callback then writes to freed memory
        let is_asio = format!("{:?}", host.id()).eq_ignore_ascii_case("asio");
        let idev = if is_asio { Some(dev.clone()) } else { find_device(&host, &io.indev, false) };
        if let Some(idev) = idev {
            if let Ok(icfg) = idev.default_input_config() {
                let mut ic: cpal::StreamConfig = icfg.clone().into();
                ic.sample_rate = cpal::SampleRate(sr as u32);
                if is_jack {
                    ic.channels = nin as u16;
                }
                in_devch = ic.channels as usize;
                let (ip, ic2) = rtrb::RingBuffer::<f32>::new(cap * 2);
                let st = {
                    use cpal::SampleFormat as F;
                    match icfg.sample_format() {
                        F::F32 => in_stream::<f32>(&idev, &ic, ip),
                        F::F64 => in_stream::<f64>(&idev, &ic, ip),
                        F::I16 => in_stream::<i16>(&idev, &ic, ip),
                        F::I32 => in_stream::<i32>(&idev, &ic, ip),
                        F::I8 => in_stream::<i8>(&idev, &ic, ip),
                        F::U8 => in_stream::<u8>(&idev, &ic, ip),
                        F::U16 => in_stream::<u16>(&idev, &ic, ip),
                        F::U32 => in_stream::<u32>(&idev, &ic, ip),
                        f => Err(cpal::BuildStreamError::BackendSpecific { err: cpal::BackendSpecificError { description: format!("unsupported sample format {:?}", f) } }),
                    }
                };
                match st {
                    Ok(s) => {
                        if s.play().is_ok() {
                            in_cons = Some(ic2);
                            istream = Some(s);
                        }
                    }
                    Err(e) => eprintln!("warning: audio input disabled: {}", e),
                }
            }
        }
    }
    let status = io::IoStatus {
        audio: true,
        api: format!("{:?}", host.id()),
        dev: dev.name().unwrap_or_default(),
        sr,
        devch,
        error: None,
        midi_ports: vec![],
        live: Some(live.clone()),
    };
    Ok(Audio { streams: Streams::Cpal(ostream, istream), jmidi: None, prod, in_cons, cap, devch, in_devch, live, playing, status })
}

/// Everything but batch/render/check: audio (or the system clock), MIDI, the editor if
/// wanted.  The editor can ask for new audio/MIDI settings; then the devices are reopened
/// while the patch keeps running.
fn run_live(o: &Opts, quit: Arc<AtomicBool>) {
    engine::BG_LOAD.store(true, Ordering::Relaxed);
    let mut io = io_from_opts(o);
    let mut dev = None;
    let mut err = None;
    if io.audio {
        match open_device(&io) {
            Ok(d) => dev = Some(d),
            Err(e) => {
                eprintln!("audio: {} -- running without sound", e);
                err = Some(e);
            }
        }
    }
    let sr = dev.as_ref().map(|d| d.sr()).or(o.sr).unwrap_or(48000.0);
    let (mut e, mut gui) = setup_gui(o, sr, o.gui);
    let rx = Arc::new(std::sync::Mutex::new(if o.stdin { Some(spawn_stdin()) } else { None }));
    loop {
        if let Some(g) = &mut gui {
            g.io_settings = io.clone();
        }
        let next = session(o, &io, dev.take(), err.take(), e, gui, &quit, rx.clone());
        let Some((e2, mut g2)) = next else { break };
        io = g2.io_request.take().unwrap();
        if io.audio {
            match open_device(&io) {
                Ok(d) => dev = Some(d),
                Err(x) => {
                    e2.w.error(&format!("audio: {} -- running without sound", x));
                    err = Some(x);
                }
            }
        }
        e = e2;
        gui = Some(g2);
    }
}

fn io_from_opts(o: &Opts) -> io::IoSettings {
    io::IoSettings {
        audio: !o.nosound,
        api: o.api.clone(),
        outdev: o.audiodev.clone(),
        indev: o.audioindev.clone(),
        sr: o.sr,
        audiobuf: o.audiobuf,
        nin: o.nin,
        nout: o.nout,
        midi: o.midi,
        midiin: o.midiin.clone(),
        midiout: o.midiout.clone(),
    }
}

/// One run with fixed devices.  Some((engine, editor)) if the editor asked for new settings.
#[allow(clippy::too_many_arguments)]
fn session(o: &Opts, io: &io::IoSettings, dev: Option<Device>, err: Option<String>, mut e: Engine, mut gui: Option<gui::Gui>, quit: &Arc<AtomicBool>, rx: Arc<std::sync::Mutex<Option<mpsc::Receiver<String>>>>) -> Option<(Engine, gui::Gui)> {
    let limit = o.time.map(|t| t * 1000.0);
    let mut audio = None;
    let mut err = err;
    if let Some(d) = dev {
        if d.sr() != e.w.sr || io.nout != e.w.nout || io.nin != e.w.nin {
            e.set_io(d.sr(), io.nin, io.nout);
        }
        match build_audio(d, io) {
            Ok(a) => audio = Some(a),
            Err(x) => {
                e.w.error(&format!("audio: {} -- running without sound", x));
                err = Some(x);
            }
        }
    } else if gui.is_some() && (io.nout != e.w.nout || io.nin != e.w.nin) {
        // no device: the editor's channel choice still sets the dac~ / adc~ channels
        let sr = e.w.sr;
        e.set_io(sr, io.nin, io.nout);
    }
    // MIDI: the JACK client's ports when the audio runs on JACK, else ALSA
    let jmidi = audio.as_mut().and_then(|a: &mut Audio| a.jmidi.take());
    let mut midi = match jmidi {
        Some((i, o, names)) => {
            // JACK MIDI, plus any ALSA ports chosen alongside
            let mut m = Midi::open(io, true).unwrap_or(Midi { names: vec![], rx: mpsc::channel().1, _ins: vec![], outs: vec![], jin: None, jout: None });
            let mut all = names;
            all.append(&mut m.names);
            m.names = all;
            m.jin = Some(i);
            m.jout = Some(o);
            Some(m)
        }
        None => Midi::open(io, false),
    };
    let midi_ports = midi.as_ref().map(|m| m.names.clone()).unwrap_or_default();
    let mut status = audio.as_ref().map(|a| a.status.clone()).unwrap_or_else(|| io::IoStatus { sr: e.w.sr, error: err.clone(), ..Default::default() });
    status.midi_ports = midi_ports;
    if o.verbose {
        if status.audio {
            eprintln!("audio: {} ({}) @ {} Hz, {} device channels, buffer {} ms", status.dev, status.api, status.sr, status.devch, io.audiobuf);
        } else {
            eprintln!("audio: off (system clock)");
        }
    }
    if let Some(g) = &mut gui {
        g.io_status = status;
    }
    let quit = quit.clone();
    let result = match audio {
        Some(a) => {
            let Audio { streams, mut prod, mut in_cons, cap, devch, in_devch, live, playing, .. } = a;
            let (nin, nout, block) = (io.nin, io.nout, 64usize);
            let target_base = ((io.audiobuf / 1000.0) * e.w.sr) as usize * devch;
            let mut inbuf = vec![0.0f32; block * in_devch.max(1)];
            if in_cons.is_some() {
                // blocks wait for input, so the output latency is queued up front as silence
                while prod.slots() > 0 && cap - prod.slots() < target_base + block * devch {
                    let _ = prod.push(0.0);
                }
            }
            let live2 = live.clone();
            let block_ms = block as f64 * 1000.0 / e.w.sr;
            let mut step = move |e: &mut Engine| -> Nap {
                drain(e, &rx.lock().unwrap_or_else(|p| p.into_inner()));
                if e.w.quit || quit.load(Ordering::Relaxed) || limit.map(|l| e.w.time >= l).unwrap_or(false) {
                    return None;
                }
                // `pd fast-forward`: compute without transferring audio, as Pd does
                if e.w.fast_forward > 0.0 {
                    Midi::pump(&mut midi, e);
                    e.tick();
                    e.w.fast_forward -= block_ms;
                    return Some(Duration::ZERO);
                }
                let mut did = false;
                let period = live2.period.load(Ordering::Relaxed);
                let target = (target_base + period).min(cap - block * devch);
                // with input, a block is computed only once its input has arrived (as Pd's
                // scheduler does): computing ahead with silence for the missing input, then
                // dropping what piles up, glitched input passing through (e.g. Tidal over JACK)
                let in_block = block * in_devch;
                // more input waiting than the output latency can account for means the two
                // sides drifted apart (separate devices): drop the surplus then, never otherwise
                let in_limit = (target / devch.max(1) + 2 * period / devch.max(1) + 4 * block) * in_devch;
                while cap - prod.slots() < target && prod.slots() >= block * devch {
                    if let Some(ic) = &mut in_cons {
                        while ic.slots() > in_limit {
                            let _ = ic.pop();
                        }
                        if ic.slots() >= in_block {
                            for x in inbuf.iter_mut() {
                                *x = ic.pop().unwrap_or(0.0);
                            }
                            for c in 0..nin.min(in_devch) {
                                for i in 0..block {
                                    e.w.adc[c * block + i] = inbuf[i * in_devch + c];
                                }
                            }
                        } else if cap - prod.slots() >= period.max(block * devch) + block * devch {
                            // enough output queued: wait for the input rather than invent it
                            break;
                        } else {
                            // the output is about to run dry and no input came: silence in
                            e.w.adc.iter_mut().for_each(|x| *x = 0.0);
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
                if did {
                    return Some(Duration::ZERO);
                }
                // the ring is full: come back after about half a block has been played
                Some(nap_ms(block_ms / 2.0))
            };
            // fill the ring before the device starts pulling from it (no underruns at startup);
            // with input, the rest of the latency is silence, since blocks wait for input
            if step(&mut e).is_none() {
                return None;
            }
            if let Err(x) = streams.play() {
                e.w.error(&format!("audio: {}", x));
            }
            playing.store(true, Ordering::Relaxed);
            // the DSP thread feeds the device: give it real-time priority so a busy machine
            // can't starve it (the editor thread stays an ordinary one)
            let rt = o.rt.then_some(o.verbose);
            let r = match gui.take() {
                Some(g) => run_split(e, g, rt, step),
                None => {
                    if let Some(verbose) = rt {
                        realtime_thread(verbose);
                    }
                    run_alone(&mut e, step);
                    None
                }
            };
            if o.verbose {
                eprintln!("audio: {} underruns", live.underruns.load(Ordering::Relaxed));
            }
            drop(streams);
            r
        }
        None => {
            // no audio: follow the system clock
            let mut start = Instant::now();
            let mut t0 = e.w.time;
            let step = move |e: &mut Engine| -> Nap {
                drain(e, &rx.lock().unwrap_or_else(|p| p.into_inner()));
                if e.w.quit || quit.load(Ordering::Relaxed) || limit.map(|l| e.w.time >= l).unwrap_or(false) {
                    return None;
                }
                if e.w.fast_forward > 0.0 {
                    // `pd fast-forward`: run ahead, then keep time from here
                    Midi::pump(&mut midi, e);
                    e.tick();
                    e.w.fast_forward -= e.w.block_ms();
                    start = Instant::now();
                    t0 = e.w.time;
                    return Some(Duration::ZERO);
                }
                let mut due = t0 + start.elapsed().as_secs_f64() * 1000.0;
                // more than a second behind (the patch is too heavy for real time): forget the
                // backlog rather than racing to catch up forever, as Pd's scheduler does
                if due - e.w.time > 1000.0 {
                    start = Instant::now();
                    t0 = e.w.time;
                    due = t0;
                }
                if e.w.time <= due {
                    Midi::pump(&mut midi, e);
                    e.tick();
                    Some(Duration::ZERO)
                } else {
                    // sleep until this block is due
                    Some(nap_ms(e.w.time - due))
                }
            };
            match gui.take() {
                Some(g) => run_split(e, g, None, step),
                None => {
                    run_alone(&mut e, step);
                    None
                }
            }
        }
    };
    result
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

/// Panics also go to ~/.cache/rpd/crash.log (time, thread, message, backtrace): the editor is
/// often started without a terminal to show them.
fn crash_log() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let dir = crate::paths::cache().map(|d| d.join("rpd"));
        if let Some(dir) = dir {
            let _ = std::fs::create_dir_all(&dir);
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let th = std::thread::current().name().unwrap_or("?").to_string();
            let bt = std::backtrace::Backtrace::force_capture();
            let text = format!("--- rpd panic, unix time {}, thread '{}'\n{}\n{}\n", t, th, info, bt);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
                use std::io::Write;
                let _ = f.write_all(text.as_bytes());
            }
        }
        prev(info);
    }));
}

/// Windows (a GUI-subsystem exe): print to the console of the terminal rpd was started
/// from, if any. Output redirected to a file or pipe keeps its handles.
#[cfg(windows)]
fn win_console() {
    use std::ffi::c_void;
    extern "system" {
        fn AttachConsole(pid: u32) -> i32;
        fn GetStdHandle(n: u32) -> *mut c_void;
        fn SetStdHandle(n: u32, h: *mut c_void) -> i32;
        fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *mut c_void, disp: u32, flags: u32, tmpl: *mut c_void) -> *mut c_void;
    }
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const STD_INPUT: u32 = -10i32 as u32;
    const STD_OUTPUT: u32 = -11i32 as u32;
    const STD_ERROR: u32 = -12i32 as u32;
    unsafe {
        let had = |n| {
            let h = GetStdHandle(n);
            !h.is_null() && h as isize != -1
        };
        let (i, o, e) = (had(STD_INPUT), had(STD_OUTPUT), had(STD_ERROR));
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        let open = |name: &str, access: u32| {
            let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            // read|write share, OPEN_EXISTING
            CreateFileW(w.as_ptr(), access, 3, std::ptr::null_mut(), 3, 0, std::ptr::null_mut())
        };
        const RW: u32 = 0x8000_0000 | 0x4000_0000;
        if !o || !e {
            let out = open("CONOUT$", RW);
            if !out.is_null() && out as isize != -1 {
                if !o {
                    SetStdHandle(STD_OUTPUT, out);
                }
                if !e {
                    SetStdHandle(STD_ERROR, out);
                }
            }
        }
        if !i {
            let inp = open("CONIN$", RW);
            if !inp.is_null() && inp as isize != -1 {
                SetStdHandle(STD_INPUT, inp);
            }
        }
    }
}

/// Windows: a crash in native code (an ASIO or other driver, a piece's DLL) goes to
/// crash.log too: exception code, address and the module it happened in.
#[cfg(windows)]
fn win_crash_log() {
    use std::ffi::c_void;
    #[repr(C)]
    struct ExceptionRecord {
        code: u32,
        flags: u32,
        next: *mut ExceptionRecord,
        address: *mut c_void,
        nparams: u32,
        info: [usize; 15],
    }
    #[repr(C)]
    struct ExceptionPointers {
        record: *mut ExceptionRecord,
        context: *mut c_void,
    }
    extern "system" {
        fn SetUnhandledExceptionFilter(f: Option<unsafe extern "system" fn(*mut ExceptionPointers) -> i32>) -> *mut c_void;
        fn GetModuleHandleExW(flags: u32, addr: *const c_void, m: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(m: *mut c_void, buf: *mut u16, n: u32) -> u32;
    }
    unsafe extern "system" fn filter(p: *mut ExceptionPointers) -> i32 {
        let r = &*(*p).record;
        let mut m = std::ptr::null_mut();
        let mut module = String::from("?");
        let mut offset = 0usize;
        // FROM_ADDRESS | UNCHANGED_REFCOUNT
        if GetModuleHandleExW(4 | 2, r.address, &mut m) != 0 {
            let mut buf = [0u16; 520];
            let n = GetModuleFileNameW(m, buf.as_mut_ptr(), buf.len() as u32) as usize;
            module = String::from_utf16_lossy(&buf[..n]);
            offset = r.address as usize - m as usize;
        }
        let extra = if r.code == 0xC000_0005 && r.nparams >= 2 {
            format!(" ({} address {:#x})", if r.info[0] == 1 { "writing" } else if r.info[0] == 8 { "executing" } else { "reading" }, r.info[1])
        } else {
            String::new()
        };
        let th = std::thread::current().name().unwrap_or("?").to_string();
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let text = format!("--- rpd crashed, unix time {}, thread '{}'\nexception {:#010x}{} at {:p} = {}+{:#x}\n", t, th, r.code, extra, r.address, module, offset);
        if let Some(dir) = crate::paths::cache().map(|d| d.join("rpd")) {
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
                use std::io::Write;
                let _ = f.write_all(text.as_bytes());
            }
        }
        eprint!("{}", text);
        0 // EXCEPTION_CONTINUE_SEARCH: Windows ends the process as before
    }
    unsafe {
        SetUnhandledExceptionFilter(Some(filter));
    }
}

fn main() {
    #[cfg(windows)]
    win_console();
    crash_log();
    #[cfg(windows)]
    win_crash_log();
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
    let work = move || -> Result<(), String> {
        if o.check {
            let _ = setup(&o, 48000.0);
            return Ok(());
        }
        if let Some((f, s)) = &o.render {
            return render(&o, f, *s);
        }
        if o.batch {
            run_batch(&o, quit);
            return Ok(());
        }
        run_live(&o, quit);
        Ok(())
    };
    // macOS: AppKit only allows windows on the main thread (it throws otherwise, which aborts
    // rpd), so run there; build.rs gives the main thread the same 256 MB stack
    #[cfg(target_os = "macos")]
    let res: std::thread::Result<Result<(), String>> = Ok(work());
    // elsewhere: run the engine on a thread with a big stack: message passing is recursive, like Pd
    #[cfg(not(target_os = "macos"))]
    let res = std::thread::Builder::new().stack_size(256 << 20).spawn(work).expect("thread").join();
    match res {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            eprintln!("error: {}", e);
            std::process::exit(1);
        }
        Err(_) => std::process::exit(101),
    }
}
