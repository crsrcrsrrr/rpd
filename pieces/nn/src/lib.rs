//! [nn~ model method bufsize]: neural audio models in a patch, as IRCAM's nn~ (acids-ircam
//! /nn_tilde) does in Pd -- RAVE timbre transfer, encoders and decoders, vschaos2, any
//! TorchScript model exported for nn~ (`.ts`), run by libtorch.
//!
//! - model: a path or a name (`.ts` may be left out), looked for beside the patch, in
//!   ~/Documents/Pd, and in `<data>/rpd/nn/models`.
//! - method: forward (default), encode, decode, or any the model has.  Its signal inlets
//!   and outlets are the method's input and output channels (a RAVE encode: 1 in, 16 latent
//!   out; decode: 16 in, 1 or 2 out).  The last outlet is for information.
//! - bufsize: samples per run of the model (default 4096; 0: no thread, the smallest
//!   buffer, the model's ratio, run in the audio thread -- less latency, more risk of
//!   dropouts).  With a thread the latency is two buffers.
//! - leading flags: `-d` start disabled, `-g` GPU (not here: CPU libtorch), `-m`
//!   (nn~'s multichannel mode: rpd's signals have one channel, so ignored).
//!
//! Messages: `enable 0/1`, `reload`, `load <model>`, `method <name>` (one with the same
//! channels), `bufsize n`, `set <attribute> args..`, `get <attribute>`, `methods`,
//! `attributes`, `threads n` (libtorch's), `bang` (the state, on the info outlet).
//!
//! The backend (backend/backend.cc, a C interface over libtorch) is built into the piece and
//! written out beside libtorch, in `<data>/rpd/nn`; the first [nn~] downloads libtorch there
//! (CPU, about 200 MB) if it isn't yet.

use rpd_piece::{Atom, NewCtx, Out, Piece, Shape};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};

/// libtorch, as fetch-libtorch.sh gets it
pub const LIBTORCH_VERSION: &str = "2.5.1";
static BACKEND_SO: &[u8] = include_bytes!(env!("NN_BACKEND"));

// ---------------------------------------------------------------- the backend

type LoadFn = unsafe extern "C" fn(*const c_char, *mut c_char, c_int) -> *mut c_void;
type FreeFn = unsafe extern "C" fn(*mut c_void);
type ThreadsFn = unsafe extern "C" fn(c_int);
type ListFn = unsafe extern "C" fn(*mut c_void, *mut c_char, c_int) -> c_int;
type ParamsFn = unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_int) -> c_int;
type GetFn = unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_char, c_int) -> c_int;
type SetFn = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const *const c_char, *mut c_char, c_int) -> c_int;
type PerformFn = unsafe extern "C" fn(*mut c_void, *const c_char, *const f32, *mut f32, c_int, *mut c_char, c_int) -> c_int;

pub struct Backend {
    _lib: libloading::Library,
    load: LoadFn,
    free: FreeFn,
    threads: ThreadsFn,
    methods: ListFn,
    params: ParamsFn,
    attributes: ListFn,
    get: GetFn,
    set: SetFn,
    perform: PerformFn,
}

/// `<data>/rpd/nn`: libtorch, the backend, downloaded models
pub fn home() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("RPD_NN_HOME") {
        return Some(PathBuf::from(d));
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let data = if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.map(|h| h.join(".local/share")))
    };
    data.map(|d| d.join("rpd").join("nn"))
}

fn libtorch_ready(home: &Path) -> bool {
    let lib = home.join("libtorch").join("lib");
    lib.join(if cfg!(target_os = "macos") { "libtorch_cpu.dylib" } else if cfg!(windows) { "torch_cpu.dll" } else { "libtorch_cpu.so" }).exists()
}

/// the download state: 0 none, 1 running, 2 done, 3 failed
static FETCH: AtomicU8 = AtomicU8::new(0);
static FETCH_MSG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static BACKEND: OnceLock<Backend> = OnceLock::new();

fn note(s: String) {
    FETCH_MSG.lock().unwrap().push(s);
}

fn libtorch_url() -> String {
    let v = LIBTORCH_VERSION;
    if cfg!(target_os = "macos") {
        format!("https://download.pytorch.org/libtorch/cpu/libtorch-macos-arm64-{v}.zip")
    } else if cfg!(windows) {
        format!("https://download.pytorch.org/libtorch/cpu/libtorch-win-shared-with-deps-{v}%2Bcpu.zip")
    } else {
        format!("https://download.pytorch.org/libtorch/cpu/libtorch-cxx11-abi-shared-with-deps-{v}%2Bcpu.zip")
    }
}

/// Download libtorch into `home`/libtorch (only its lib folder), on a thread.
fn fetch(home: PathBuf) {
    if FETCH.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    std::thread::spawn(move || {
        let r = (|| -> Result<(), String> {
            std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
            let zip = home.join("libtorch.zip.part");
            let o = std::process::Command::new("curl")
                // resumes a download that broke off (the .part stays); gives up on a stalled one
                .args(["-fsSL", "--retry", "5", "--retry-delay", "3", "-C", "-", "--speed-limit", "1000", "--speed-time", "60", "-o"])
                .arg(&zip)
                .arg(std::env::var("RPD_NN_LIBTORCH_URL").unwrap_or_else(|_| libtorch_url()))
                .output()
                .map_err(|e| format!("can't run curl ({e})"))?;
            if !o.status.success() {
                return Err(format!("downloading libtorch failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
            }
            let f = std::fs::File::open(&zip).map_err(|e| e.to_string())?;
            let mut a = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
            let tmp = home.join("libtorch.part");
            let _ = std::fs::remove_dir_all(&tmp);
            for i in 0..a.len() {
                let mut e = a.by_index(i).map_err(|e| e.to_string())?;
                let Some(name) = e.enclosed_name() else { continue };
                // libtorch/lib/...: the libraries are all the piece needs
                let Ok(rel) = name.strip_prefix("libtorch/lib") else { continue };
                if e.is_dir() || rel.as_os_str().is_empty() {
                    continue;
                }
                let to = tmp.join("lib").join(rel);
                std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| e.to_string())?;
                let mut w = std::fs::File::create(&to).map_err(|e| e.to_string())?;
                std::io::copy(&mut e, &mut w).map_err(|e| e.to_string())?;
                #[cfg(unix)]
                if let Some(m) = e.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(m));
                }
            }
            let _ = std::fs::remove_file(&zip);
            let _ = std::fs::remove_dir_all(home.join("libtorch"));
            std::fs::rename(&tmp, home.join("libtorch")).map_err(|e| e.to_string())?;
            Ok(())
        })();
        match r {
            Ok(()) => {
                FETCH.store(2, Ordering::SeqCst);
                note(format!("nn~: libtorch {LIBTORCH_VERSION} is ready: retype the [nn~] boxes (or open the patch again)"));
            }
            Err(e) => {
                FETCH.store(3, Ordering::SeqCst);
                note(format!("nn~: {e}"));
            }
        }
    });
}

/// The backend, loaded once.  Err: why not (libtorch missing: `fetching` says a download started).
pub fn backend(download: bool) -> Result<&'static Backend, String> {
    if let Some(b) = BACKEND.get() {
        return Ok(b);
    }
    // one box at a time sets it up
    static INIT: Mutex<()> = Mutex::new(());
    let _g = INIT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = BACKEND.get() {
        return Ok(b);
    }
    let home = home().ok_or("no home folder")?;
    if !libtorch_ready(&home) {
        if !download {
            return Err(format!("libtorch isn't installed (in {})", home.join("libtorch").display()));
        }
        return Err(match FETCH.load(Ordering::SeqCst) {
            0 => {
                fetch(home.clone());
                format!("downloading libtorch {LIBTORCH_VERSION} (CPU, about 200 MB) into {}; the box works once it's done", home.display())
            }
            1 => "libtorch is still downloading".into(),
            _ => "libtorch couldn't be downloaded (see above)".into(),
        });
    }
    // the backend, written out beside libtorch (named by its contents: a new build gets a new file)
    let mut h: u64 = 0xcbf29ce484222325;
    for b in BACKEND_SO {
        h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
    }
    let ext = if cfg!(target_os = "macos") { "dylib" } else if cfg!(windows) { "dll" } else { "so" };
    let path = home.join(format!("backend-{:016x}.{ext}", h));
    if !path.exists() {
        // (another rpd may be writing it too)
        let tmp = home.join(format!("backend-{:016x}.{}.part", h, std::process::id()));
        std::fs::write(&tmp, BACKEND_SO).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    unsafe {
        let lib = libloading::Library::new(&path).map_err(|e| format!("loading the backend: {e}"))?;
        macro_rules! f {
            ($n:literal) => {
                *lib.get($n).map_err(|e| format!("the backend: {e}"))?
            };
        }
        let b = Backend {
            load: f!(b"nnb_load"),
            free: f!(b"nnb_free"),
            threads: f!(b"nnb_threads"),
            methods: f!(b"nnb_methods"),
            params: f!(b"nnb_params"),
            attributes: f!(b"nnb_attributes"),
            get: f!(b"nnb_get"),
            set: f!(b"nnb_set"),
            perform: f!(b"nnb_perform"),
            _lib: lib,
        };
        Ok(BACKEND.get_or_init(|| b))
    }
}

fn errbuf() -> Vec<u8> {
    vec![0u8; 1024]
}
fn errstr(b: &[u8]) -> String {
    CStr::from_bytes_until_nul(b).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A loaded model.
pub struct Model {
    b: &'static Backend,
    p: *mut c_void,
}

// the backend locks the model around each call
unsafe impl Send for Model {}
unsafe impl Sync for Model {}

impl Drop for Model {
    fn drop(&mut self) {
        unsafe { (self.b.free)(self.p) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub in_dim: usize,
    pub in_ratio: usize,
    pub out_dim: usize,
    pub out_ratio: usize,
}

impl Model {
    pub fn load(b: &'static Backend, path: &Path) -> Result<Model, String> {
        let c = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let mut e = errbuf();
        let p = unsafe { (b.load)(c.as_ptr(), e.as_mut_ptr() as *mut c_char, e.len() as c_int) };
        if p.is_null() {
            return Err(errstr(&e));
        }
        Ok(Model { b, p })
    }
    fn list(&self, f: ListFn) -> Vec<String> {
        let mut buf = vec![0u8; 8192];
        unsafe { f(self.p, buf.as_mut_ptr() as *mut c_char, buf.len() as c_int) };
        errstr(&buf).lines().map(String::from).collect()
    }
    pub fn methods(&self) -> Vec<String> {
        self.list(self.b.methods)
    }
    pub fn attributes(&self) -> Vec<String> {
        self.list(self.b.attributes)
    }
    pub fn params(&self, method: &str) -> Option<Params> {
        let c = CString::new(method).ok()?;
        let mut v = [0 as c_int; 4];
        if unsafe { (self.b.params)(self.p, c.as_ptr(), v.as_mut_ptr()) } == 0 {
            return None;
        }
        Some(Params { in_dim: v[0] as usize, in_ratio: v[1].max(1) as usize, out_dim: v[2] as usize, out_ratio: v[3].max(1) as usize })
    }
    /// the largest ratio of any method (the smallest buffer)
    pub fn higher_ratio(&self) -> usize {
        self.methods().iter().filter_map(|m| self.params(m)).map(|p| p.in_ratio.max(p.out_ratio)).max().unwrap_or(1)
    }
    pub fn get(&self, name: &str) -> Option<String> {
        let c = CString::new(name).ok()?;
        let mut buf = vec![0u8; 4096];
        let ok = unsafe { (self.b.get)(self.p, c.as_ptr(), buf.as_mut_ptr() as *mut c_char, buf.len() as c_int) };
        (ok != 0).then(|| errstr(&buf))
    }
    pub fn set(&self, name: &str, args: &[String]) -> Result<(), String> {
        let c = CString::new(name).map_err(|e| e.to_string())?;
        let cs: Vec<CString> = args.iter().map(|a| CString::new(a.as_str()).unwrap_or_default()).collect();
        let ptrs: Vec<*const c_char> = cs.iter().map(|c| c.as_ptr()).collect();
        let mut e = errbuf();
        let ok = unsafe { (self.b.set)(self.p, c.as_ptr(), ptrs.len() as c_int, ptrs.as_ptr(), e.as_mut_ptr() as *mut c_char, e.len() as c_int) };
        if ok != 0 {
            Ok(())
        } else {
            Err(errstr(&e))
        }
    }
    /// Run `method` on n samples: `input` in_dim channels of n, `output` out_dim channels of n.
    pub fn perform(&self, method: &str, input: &[f32], output: &mut [f32], n: usize) -> Result<(), String> {
        let c = CString::new(method).map_err(|e| e.to_string())?;
        let mut e = errbuf();
        let ok = unsafe { (self.b.perform)(self.p, c.as_ptr(), input.as_ptr(), output.as_mut_ptr(), n as c_int, e.as_mut_ptr() as *mut c_char, e.len() as c_int) };
        if ok != 0 {
            Ok(())
        } else {
            Err(errstr(&e))
        }
    }
}

// ---------------------------------------------------------------- finding models

/// Where a model named `name` is: as given, then with `.ts`, beside the patch, in
/// ~/Documents/Pd, in `<data>/rpd/nn/models`.
pub fn find_model(name: &str, dir: &Path) -> Option<PathBuf> {
    let names: Vec<String> = if name.ends_with(".ts") { vec![name.into()] } else { vec![format!("{name}.ts"), name.into()] };
    let p = Path::new(name);
    let mut dirs: Vec<PathBuf> = vec![];
    if p.is_absolute() {
        dirs.push(PathBuf::new());
    } else {
        dirs.push(dir.to_path_buf());
        if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from) {
            dirs.push(h.join("Documents").join("Pd"));
        }
        if let Some(h) = home() {
            dirs.push(h.join("models"));
        }
        dirs.push(PathBuf::from("."));
    }
    for d in &dirs {
        for n in &names {
            let f = d.join(n);
            if f.is_file() {
                return Some(f);
            }
        }
    }
    None
}

// ---------------------------------------------------------------- the box

struct Job {
    model: Arc<Model>,
    method: String,
    input: Vec<f32>,
    output: Vec<f32>,
    n: usize,
    err: Option<String>,
}

struct Worker {
    to: Option<Sender<Job>>,
    from: Receiver<Job>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // close the channel: the thread ends after the job it has
        self.to = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Worker {
    fn start() -> Worker {
        let (to, rx) = channel::<Job>();
        let (tx, from) = channel::<Job>();
        let thread = std::thread::Builder::new()
            .name("nn~".into())
            .spawn(move || {
                while let Ok(mut j) = rx.recv() {
                    let n = j.n;
                    j.err = j.model.perform(&j.method, &j.input, &mut j.output, n).err();
                    if tx.send(j).is_err() {
                        break;
                    }
                }
            })
            .expect("nn~: no thread");
        Worker { to: Some(to), from, thread: Some(thread) }
    }
}

pub struct Nn {
    dir: PathBuf,
    name: String,
    path: Option<PathBuf>,
    model: Option<Arc<Model>>,
    method: String,
    ins: usize,
    outs: usize,
    ratio: usize,
    /// asked for (0: no thread)
    asked: usize,
    /// the buffer: a multiple of the ratio
    buf: usize,
    enabled: bool,
    inb: Vec<f32>,
    outb: Vec<f32>,
    pos: usize,
    worker: Option<Worker>,
    /// a job is out with the worker
    out_job: bool,
    /// the spare buffers of the job (kept to send again)
    spare: Option<(Vec<f32>, Vec<f32>)>,
    errors: Vec<String>,
    last_err: String,
}

impl Nn {
    fn make(args: &[Atom], cx: &NewCtx) -> Result<Nn, String> {
        let mut enabled = true;
        let mut rest = vec![];
        let mut notes = vec![];
        for a in args {
            match a.s() {
                Some("-d") => enabled = false,
                Some("-g") => notes.push("nn~: -g: this libtorch runs on the CPU".to_string()),
                Some("-m") => notes.push("nn~: -m: rpd's signals have one channel each: one inlet / outlet per channel".to_string()),
                _ => rest.push(a.clone()),
            }
        }
        let name = rest.first().map(|a| a.to_string()).unwrap_or_default();
        let method = rest.get(1).and_then(|a| a.s()).unwrap_or("forward").to_string();
        let asked = rest.get(2).and_then(|a| a.f()).map(|f| f.max(0.0) as usize).unwrap_or(4096);
        let mut nn = Nn {
            dir: cx.dir.clone(),
            name: name.clone(),
            path: None,
            model: None,
            method,
            ins: 1,
            outs: 1,
            ratio: 1,
            asked,
            buf: 1,
            enabled,
            inb: vec![],
            outb: vec![],
            pos: 0,
            worker: None,
            out_job: false,
            spare: None,
            errors: notes,
            last_err: String::new(),
        };
        if !name.is_empty() {
            match nn.open(&name, cx.live) {
                Ok(m) => {
                    let p = m.params(&nn.method).ok_or_else(|| {
                        format!("{name}: no method {} (it has: {})", nn.method, m.methods().join(" "))
                    })?;
                    nn.ins = p.in_dim.max(1);
                    nn.outs = p.out_dim.max(1);
                    nn.use_model(Arc::new(m));
                }
                Err(e) => nn.errors.push(format!("nn~: {e}")),
            }
        }
        nn.size();
        Ok(nn)
    }

    fn open(&mut self, name: &str, live: bool) -> Result<Model, String> {
        let path = find_model(name, &self.dir).ok_or_else(|| format!("{name}: no such model (.ts beside the patch, in ~/Documents/Pd or {})", home().map(|h| h.join("models").display().to_string()).unwrap_or_default()))?;
        let b = backend(live)?;
        let m = Model::load(b, &path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.path = Some(path);
        Ok(m)
    }

    fn use_model(&mut self, m: Arc<Model>) {
        self.ratio = m.higher_ratio().max(1);
        self.model = Some(m);
        self.size();
        // a first run: libtorch's first call is the slow one
        if let Some(m) = &self.model {
            let i = vec![0.0; self.ins * self.buf];
            let mut o = vec![0.0; self.outs * self.buf];
            let _ = m.perform(&self.method, &i, &mut o, self.buf);
        }
    }

    /// The buffer from the size asked for and the model's ratio; restart the thread.
    fn size(&mut self) {
        self.finish();
        let r = self.ratio.max(1);
        self.buf = if self.asked == 0 { r } else { self.asked.max(r).div_ceil(r) * r };
        self.inb = vec![0.0; self.ins * self.buf];
        self.outb = vec![0.0; self.outs * self.buf];
        self.pos = 0;
        self.spare = Some((vec![0.0; self.ins * self.buf], vec![0.0; self.outs * self.buf]));
        if self.asked > 0 && self.model.is_some() && self.worker.is_none() {
            self.worker = Some(Worker::start());
        }
        if self.asked == 0 {
            self.worker = None;
        }
    }

    /// wait for the job that's out
    fn finish(&mut self) {
        if self.out_job {
            if let Some(w) = &self.worker {
                if let Ok(j) = w.from.recv() {
                    self.spare = Some((j.input, j.output));
                }
            }
            self.out_job = false;
        }
    }

    fn fail(&mut self, e: String) {
        if e != self.last_err {
            self.errors.push(format!("nn~: {e}"));
            self.last_err = e;
        }
    }

    /// a buffer is in: run the model on it
    fn run(&mut self) {
        let Some(m) = self.model.clone().filter(|_| self.enabled) else {
            self.outb.fill(0.0);
            return;
        };
        let n = self.buf;
        if self.worker.is_none() {
            let (i, mut o) = (std::mem::take(&mut self.inb), std::mem::take(&mut self.outb));
            if let Err(e) = m.perform(&self.method, &i, &mut o, n) {
                o.fill(0.0);
                self.fail(e);
            }
            self.inb = i;
            self.outb = o;
            return;
        }
        // with the thread: take the last result (waiting for it, as nn~ does), send this buffer
        let w = self.worker.as_ref().unwrap();
        if self.out_job {
            match w.from.recv() {
                Ok(j) => {
                    let (mut i, o) = (j.input, j.output);
                    if let Some(e) = j.err {
                        self.outb.fill(0.0);
                        self.fail(e);
                    } else {
                        // the result plays next; the old output buffer goes back out
                        let old = std::mem::replace(&mut self.outb, o);
                        std::mem::swap(&mut i, &mut self.inb);
                        self.spare = Some((i, old));
                    }
                }
                Err(_) => self.outb.fill(0.0),
            }
            self.out_job = false;
        } else {
            self.outb.fill(0.0);
        }
        let (mut i, o) = self.spare.take().unwrap_or_else(|| (vec![0.0; self.ins * n], vec![0.0; self.outs * n]));
        i.copy_from_slice(&self.inb);
        let w = self.worker.as_ref().unwrap();
        if w.to.as_ref().unwrap().send(Job { model: m, method: self.method.clone(), input: i, output: o, n, err: None }).is_ok() {
            self.out_job = true;
        }
    }

    fn info(&mut self, o: &mut Out) {
        let k = self.outs;
        o.send(k, "model", &[Atom::S(self.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "none".into()))]);
        o.send(k, "method", &[Atom::S(self.method.clone())]);
        o.send(k, "enabled", &[Atom::F(self.enabled as i32 as f32)]);
        o.send(k, "bufsize", &[Atom::F(self.asked as f32)]);
        o.send(k, "buffer", &[Atom::F(self.buf as f32)]);
        o.send(k, "ratio", &[Atom::F(self.ratio as f32)]);
        o.send(k, "channels", &[Atom::F(self.ins as f32), Atom::F(self.outs as f32)]);
        if let Some(m) = &self.model {
            let ms: Vec<Atom> = m.methods().into_iter().map(Atom::S).collect();
            o.send(k, "methods", &ms);
            let at: Vec<Atom> = m.attributes().into_iter().map(Atom::S).collect();
            o.send(k, "attributes", &at);
        }
    }

    fn flush(&mut self, o: &mut Out) {
        for e in self.errors.drain(..) {
            if e.contains("ready") {
                o.post(&e)
            } else {
                o.error(&e)
            }
        }
        let mut g = FETCH_MSG.lock().unwrap();
        for e in g.drain(..) {
            if FETCH.load(Ordering::SeqCst) == 2 {
                o.post(&e)
            } else {
                o.error(&e)
            }
        }
    }

    fn message(&mut self, sel: &str, a: &[Atom], o: &mut Out) {
        let k = self.outs;
        match sel {
            "enable" => self.enabled = a.first().and_then(|x| x.f()).unwrap_or(1.0) != 0.0,
            "bang" => self.info(o),
            "gpu" => o.post("nn~: this libtorch runs on the CPU"),
            "threads" => {
                if let (Some(n), Ok(b)) = (a.first().and_then(|x| x.f()), backend(false)) {
                    unsafe { (b.threads)(n as c_int) }
                }
            }
            "bufsize" => {
                self.asked = a.first().and_then(|x| x.f()).unwrap_or(4096.0).max(0.0) as usize;
                self.size();
            }
            "reload" | "load" => {
                let name = if sel == "load" { a.first().map(|x| x.to_string()).unwrap_or_default() } else { self.name.clone() };
                if name.is_empty() {
                    return o.error("nn~: load what?");
                }
                self.finish();
                // reload: the same file, read again (load: found again)
                let name = if sel == "reload" { self.path.as_ref().map(|p| p.display().to_string()).unwrap_or(name) } else { name };
                match self.open(&name, true) {
                    Ok(m) => match m.params(&self.method) {
                        Some(p) if p.in_dim.max(1) == self.ins && p.out_dim.max(1) == self.outs => {
                            self.name = name;
                            self.use_model(Arc::new(m));
                            o.post(&format!("nn~: loaded {}", self.path.as_ref().unwrap().display()));
                        }
                        Some(p) => o.error(&format!("nn~: {name}'s {} has {} in, {} out; this box has {} and {}: make a new box", self.method, p.in_dim, p.out_dim, self.ins, self.outs)),
                        None => o.error(&format!("nn~: {name} has no method {}", self.method)),
                    },
                    Err(e) => o.error(&format!("nn~: {e}")),
                }
            }
            "method" => {
                let Some(name) = a.first().and_then(|x| x.s()) else { return };
                let Some(m) = self.model.clone() else { return o.error("nn~: no model") };
                match m.params(name) {
                    Some(p) if p.in_dim.max(1) == self.ins && p.out_dim.max(1) == self.outs => {
                        self.finish();
                        self.method = name.to_string();
                        self.last_err.clear();
                    }
                    Some(p) => o.error(&format!("nn~: {name} has {} in, {} out; this box has {} and {}: make a new box", p.in_dim, p.out_dim, self.ins, self.outs)),
                    None => o.error(&format!("nn~: no method {name} (there are: {})", m.methods().join(" "))),
                }
            }
            "methods" => {
                let v: Vec<Atom> = self.model.as_ref().map(|m| m.methods()).unwrap_or_default().into_iter().map(Atom::S).collect();
                o.send(k, "methods", &v);
            }
            "attributes" | "get_attributes" => {
                let v: Vec<Atom> = self.model.as_ref().map(|m| m.attributes()).unwrap_or_default().into_iter().map(Atom::S).collect();
                o.send(k, "attributes", &v);
            }
            "get" => {
                let (Some(n), Some(m)) = (a.first().and_then(|x| x.s()), &self.model) else { return };
                match m.get(n) {
                    Some(v) => {
                        let vs: Vec<Atom> = v.split_whitespace().map(|w| w.parse::<f32>().map(Atom::F).unwrap_or(Atom::S(w.into()))).collect();
                        o.send(k, n, &vs);
                    }
                    None => o.error(&format!("nn~: no attribute {n}")),
                }
            }
            "set" => {
                let (Some(n), Some(m)) = (a.first().and_then(|x| x.s()), self.model.clone()) else { return };
                let args: Vec<String> = a[1..].iter().map(|x| x.to_string()).collect();
                if let Err(e) = m.set(n, &args) {
                    o.error(&format!("nn~: {e}"));
                }
            }
            _ => o.error(&format!("nn~: no method for '{sel}'")),
        }
        self.flush(o);
    }
}

impl Drop for Nn {
    fn drop(&mut self) {
        // the worker's channel closes and the thread ends after its job
        self.worker = None;
    }
}

impl Piece for Nn {
    const NAME: &'static str = "nn~";
    const CATEGORY: &'static str = "audio";
    const ABOUT: &'static str = "neural audio models (RAVE, vschaos2: nn~'s TorchScript .ts) through libtorch";
    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        Nn::make(args, cx)
    }
    fn shape(&self) -> Shape {
        Shape { inlets: self.ins as u32, outlets: self.outs as u32 + 1, sig_in: self.ins as u32, sig_out: self.outs as u32, tick: 1 }
    }
    fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        self.message(sel, args, o)
    }
    fn tick(&mut self, o: &mut Out) {
        if !self.errors.is_empty() || !FETCH_MSG.lock().map(|g| g.is_empty()).unwrap_or(true) {
            self.flush(o);
        }
    }
    fn perform(&mut self, ins: &[f32], outs: &mut [f32], n: usize, _o: &mut Out) {
        self.process(ins, outs, n)
    }
}

impl Nn {
    fn process(&mut self, ins: &[f32], outs: &mut [f32], n: usize) {
        let (ni, no, b) = (self.ins, self.outs, self.buf);
        let mut i = 0;
        while i < n {
            // up to the end of the buffer or of this block
            let k = (b - self.pos).min(n - i);
            for c in 0..ni {
                self.inb[c * b + self.pos..c * b + self.pos + k].copy_from_slice(&ins[c * n + i..c * n + i + k]);
            }
            for c in 0..no {
                outs[c * n + i..c * n + i + k].copy_from_slice(&self.outb[c * b + self.pos..c * b + self.pos + k]);
            }
            self.pos += k;
            i += k;
            if self.pos == b {
                self.pos = 0;
                self.run();
            }
        }
    }
}

rpd_piece::export!(Nn);

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str) -> Option<PathBuf> {
        let p = find_model(name, Path::new("."))?;
        backend(false).ok()?;
        Some(p)
    }

    fn ctx() -> NewCtx {
        NewCtx { dir: PathBuf::from("."), sr: 48000.0, live: false }
    }

    /// run a box on a 220 Hz saw for `secs`, the output's peak after the first second
    fn play(nn: &mut Nn, secs: f32) -> f32 {
        let n = 64;
        let mut ph = 0f32;
        let mut pk = 0f32;
        let blocks = (secs * 48000.0 / n as f32) as usize;
        for b in 0..blocks {
            let mut ins = vec![0.0; nn.ins * n];
            for v in ins.iter_mut().take(n) {
                ph = (ph + 220.0 / 48000.0).fract();
                *v = 0.5 * (2.0 * ph - 1.0);
            }
            let mut outs = vec![0.0; nn.outs * n];
            nn.process(&ins, &mut outs, n);
            assert!(outs.iter().all(|v| v.is_finite()));
            if b * n > 48000 {
                pk = outs.iter().fold(pk, |a, v| a.max(v.abs()));
            }
        }
        pk
    }

    #[test]
    fn timbre_transfer() {
        // a RAVE model (~/Documents/Pd/percussion.ts): forward turns a saw into its sounds
        let Some(_) = model("percussion") else { return eprintln!("skipped: no libtorch or no percussion.ts") };
        for bufsize in [0.0, 4096.0] {
            let mut nn = Nn::make(&[Atom::S("percussion".into()), Atom::S("forward".into()), Atom::F(bufsize)], &ctx()).unwrap();
            assert!(nn.model.is_some(), "{:?}", nn.errors);
            assert_eq!((nn.ins, nn.outs), (1, nn.model.as_ref().unwrap().params("forward").unwrap().out_dim));
            let pk = play(&mut nn, 3.0);
            assert!(pk > 0.001 && pk < 10.0, "bufsize {bufsize}: peak {pk}, {:?}", nn.errors);
        }
    }

    #[test]
    fn encode_decode_shapes() {
        let Some(_) = model("percussion") else { return eprintln!("skipped") };
        let e = Nn::make(&[Atom::S("percussion".into()), Atom::S("encode".into())], &ctx()).unwrap();
        let m = e.model.as_ref().unwrap();
        let p = m.params("encode").unwrap();
        assert_eq!((e.ins, e.outs), (1, p.out_dim));
        assert!(p.out_dim > 1 && p.out_ratio >= 512, "{p:?}");
        let mut d = Nn::make(&[Atom::S("percussion".into()), Atom::S("decode".into()), Atom::F(0.0)], &ctx()).unwrap();
        assert_eq!(d.ins, p.out_dim);
        // a latent of zeros decodes to something finite
        play(&mut d, 1.0);
        assert!(d.errors.is_empty(), "{:?}", d.errors);
    }
}
