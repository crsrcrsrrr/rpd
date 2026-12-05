//! The Gem window.  The editor's thread owns SDL, so it creates the window and reads its
//! input (`take_event`) and settings (`sync`, under the engine lock); the drawing happens on
//! a render thread of its own, which owns the GL context: the engine hands it each finished
//! frame directly (`Sink`), so the editor's own drawing never holds Gem frames back.
//!
//! RPD_GEM_SNAP=<file.ppm> writes every drawn frame there (for tests).

use super::gl::Gl;
use super::*;
use sdl2::event::{Event, WindowEvent};
use sdl2::video::{GLProfile, Window};
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_void, CString};
use std::sync::{Condvar, Mutex};
use std::time::Instant;

/// What the engine and the editor share with the render thread.
#[derive(Default)]
pub struct Shared {
    pub frame: Option<Frame>,
    pub size: (i32, i32),
    pub quit: bool,
    pub errors: Vec<String>,
    pub fps: f32,
    /// viewer thumbnails: object -> (w, h, ARGB pixels)
    pub thumbs: HashMap<ObjId, (usize, usize, Vec<u32>)>,
    pub thumb_seq: u64,
    /// docked: frames are drawn offscreen and handed to the editor as ARGB pixels
    pub dock: bool,
    pub dock_px: Option<(usize, usize, Vec<u32>)>,
    pub dock_seq: u64,
}

pub struct Sink {
    pub m: Mutex<Shared>,
    pub cv: Condvar,
}

impl Sink {
    pub fn put(&self, f: Frame) {
        let mut s = self.m.lock().unwrap_or_else(|p| p.into_inner());
        s.frame = Some(f);
        self.cv.notify_one();
    }
}

struct SendPtr(*mut sdl2::sys::SDL_Window);
// SAFETY: the window outlives the render thread (joined before the window is dropped); the
// thread only makes its own context current on it and swaps it.
unsafe impl Send for SendPtr {}

#[derive(Default)]
pub struct Renderer {
    win: Option<Window>,
    sink: Option<Arc<Sink>>,
    thread: Option<std::thread::JoinHandle<()>>,
    gen: u64,
    input: Vec<Ev>,
    errors: Vec<String>,
    size: (i32, i32),
    win_id: Option<u32>,
    /// the open window is a hidden one feeding the editor's dock pane
    docked: bool,
}

impl Renderer {
    /// Docked and running: the editor shows the frames in a pane.
    pub fn docked(&self) -> bool {
        self.docked && self.win.is_some()
    }

    /// The latest docked frame, when it's changed since `seq`.
    pub fn dock_frame(&self, seq: &mut u64) -> Option<(usize, usize, Vec<u32>)> {
        let s = self.sink.as_ref()?;
        let mut sh = s.m.lock().unwrap_or_else(|p| p.into_inner());
        if sh.dock_seq == *seq {
            return None;
        }
        *seq = sh.dock_seq;
        sh.dock_px.take()
    }

    /// Mouse input from the dock pane (coordinates in frame pixels).
    pub fn push_input(&mut self, ev: Ev) {
        self.input.push(ev);
    }

    /// Under the engine lock: hand over input and errors, apply window changes.
    /// `dock_size`: the dock pane's size in pixels, while it's shown.
    pub fn sync(&mut self, video: &sdl2::VideoSubsystem, gm: &mut GemWorld, dock_size: Option<(i32, i32)>) {
        gm.input.append(&mut self.input);
        gm.errors.append(&mut self.errors);
        if let Some(s) = &self.sink {
            let mut sh = s.m.lock().unwrap_or_else(|p| p.into_inner());
            gm.errors.append(&mut sh.errors);
            gm.real_fps = sh.fps;
        }
        if gm.win_gen != self.gen {
            self.gen = gm.win_gen;
            self.apply(video, &gm.win.clone());
            if self.win.is_some() {
                gm.real = self.size;
            }
            gm.sink = self.sink.clone();
        }
        if let (true, Some(sz)) = (self.docked(), dock_size) {
            let sz = (sz.0.max(1), sz.1.max(1));
            if sz != self.size {
                self.set_size(sz);
                self.input.push(Ev::Dimen(sz.0, sz.1));
                gm.real = sz;
            }
        }
    }

    /// The viewer thumbnails, when they've changed since `seq`.
    pub fn thumbs(&self, seq: &mut u64) -> Option<HashMap<ObjId, (usize, usize, Vec<u32>)>> {
        let s = self.sink.as_ref()?;
        let sh = s.m.lock().unwrap_or_else(|p| p.into_inner());
        if sh.thumb_seq == *seq {
            return None;
        }
        *seq = sh.thumb_seq;
        Some(sh.thumbs.clone())
    }

    fn set_size(&mut self, sz: (i32, i32)) {
        self.size = sz;
        if let Some(s) = &self.sink {
            s.m.lock().unwrap_or_else(|p| p.into_inner()).size = sz;
        }
    }

    fn apply(&mut self, video: &sdl2::VideoSubsystem, c: &WinCfg) {
        if !c.open {
            self.close();
            return;
        }
        // docking or undocking: a fresh window of the other kind
        if self.win.is_some() && self.docked != c.dock {
            self.close();
        }
        if self.win.is_none() {
            if let Err(e) = self.open(video, c) {
                self.errors.push(format!("GEM: can't open the window: {}", e));
            }
            return;
        }
        if self.docked {
            return;
        }
        let Some(w) = &mut self.win else { return };
        let _ = w.set_title(&c.title);
        w.set_bordered(c.border);
        if !c.fullscreen {
            let _ = w.set_fullscreen(sdl2::video::FullscreenType::Off);
            if w.size() != (c.w as u32, c.h as u32) {
                let _ = w.set_size(c.w.max(1) as u32, c.h.max(1) as u32);
            }
            if c.x != 0 || c.y != 0 {
                w.set_position(sdl2::video::WindowPos::Positioned(c.x), sdl2::video::WindowPos::Positioned(c.y));
            }
        } else {
            let _ = w.set_fullscreen(sdl2::video::FullscreenType::Desktop);
        }
        video.sdl().mouse().show_cursor(c.cursor);
        let sz = drawable(w);
        self.set_size(sz);
    }

    fn open(&mut self, video: &sdl2::VideoSubsystem, c: &WinCfg) -> Result<(), String> {
        let at = video.gl_attr();
        at.set_context_profile(GLProfile::Compatibility);
        at.set_context_version(2, 1);
        at.set_depth_size(24);
        at.set_stencil_size(8);
        at.set_double_buffer(true);
        if c.fsaa > 0 {
            at.set_multisample_buffers(1);
            at.set_multisample_samples(c.fsaa as u8);
        } else {
            at.set_multisample_buffers(0);
        }
        let mut b = video.window(&c.title, c.w.max(1) as u32, c.h.max(1) as u32);
        b.opengl().resizable().allow_highdpi();
        if c.x != 0 || c.y != 0 {
            b.position(c.x, c.y);
        }
        if !c.border {
            b.borderless();
        }
        if c.fullscreen && !c.dock {
            b.fullscreen_desktop();
        }
        if c.dock {
            b.hidden();
        }
        let w = b.build().map_err(|e| e.to_string())?;
        // the GL functions, looked up here (SDL wants a current context for that on some
        // drivers); the context itself is made on the render thread
        let raw = w.raw();
        let size = drawable(&w);
        let sink = Arc::new(Sink { m: Mutex::new(Shared { size, dock: c.dock, ..Default::default() }), cv: Condvar::new() });
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let ptr = SendPtr(raw);
        let s2 = sink.clone();
        let video2 = video.clone();
        let getp = move |n: &str| video2.gl_get_proc_address(n) as *const c_void;
        // SAFETY: SDL_GL_GetProcAddress is thread-safe; resolve the table up front
        let gl = {
            let ctx = unsafe { sdl2::sys::SDL_GL_CreateContext(raw) };
            if ctx.is_null() {
                return Err(sdl2::get_error());
            }
            let gl = Gl::load(&getp);
            unsafe {
                sdl2::sys::SDL_GL_MakeCurrent(raw, std::ptr::null_mut());
                sdl2::sys::SDL_GL_DeleteContext(ctx);
            }
            gl?
        };
        let th = std::thread::Builder::new()
            .name("rpd gem render".into())
            .spawn(move || {
                let ptr = ptr;
                let ctx = unsafe { sdl2::sys::SDL_GL_CreateContext(ptr.0) };
                if ctx.is_null() {
                    let _ = tx.send(Err(sdl2::get_error()));
                    return;
                }
                unsafe {
                    sdl2::sys::SDL_GL_MakeCurrent(ptr.0, ctx);
                    sdl2::sys::SDL_GL_SetSwapInterval(0);
                }
                let _ = tx.send(Ok(()));
                let mut gpu = Gpu::new(gl);
                gpu.run(&s2, ptr.0);
                gpu.cleanup();
                unsafe {
                    sdl2::sys::SDL_GL_MakeCurrent(ptr.0, std::ptr::null_mut());
                    sdl2::sys::SDL_GL_DeleteContext(ctx);
                }
            })
            .map_err(|e| e.to_string())?;
        match rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = th.join();
                return Err(e);
            }
            Err(_) => return Err("render thread failed".into()),
        }
        self.win_id = Some(w.id());
        self.docked = c.dock;
        if !c.dock {
            video.sdl().mouse().show_cursor(c.cursor);
        }
        self.win = Some(w);
        self.sink = Some(sink);
        self.thread = Some(th);
        self.set_size(size);
        self.input.push(Ev::Dimen(size.0, size.1));
        Ok(())
    }

    fn close(&mut self) {
        if let Some(s) = self.sink.take() {
            s.m.lock().unwrap_or_else(|p| p.into_inner()).quit = true;
            s.cv.notify_one();
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.win = None;
        self.win_id = None;
        self.docked = false;
    }

    /// Input for the Gem window: taken (true) when it's for this window.
    pub fn take_event(&mut self, ev: &Event) -> bool {
        let Some(me) = self.win_id else { return false };
        let ours = |id: u32| id == me;
        match ev {
            Event::MouseMotion { window_id, x, y, .. } if ours(*window_id) => self.input.push(Ev::Motion(*x, *y)),
            Event::MouseButtonDown { window_id, mouse_btn, x, y, .. } if ours(*window_id) => {
                if let Some(b) = button(*mouse_btn) {
                    self.input.push(Ev::Button(b, 1, *x, *y));
                }
            }
            Event::MouseButtonUp { window_id, mouse_btn, x, y, .. } if ours(*window_id) => {
                if let Some(b) = button(*mouse_btn) {
                    self.input.push(Ev::Button(b, 0, *x, *y));
                }
            }
            Event::MouseWheel { window_id, x, y, .. } if ours(*window_id) => {
                if *y != 0 {
                    self.input.push(Ev::Wheel(1, *y));
                }
                if *x != 0 {
                    self.input.push(Ev::Wheel(0, *x));
                }
            }
            Event::KeyDown { window_id, keycode, scancode, keymod, .. } | Event::KeyUp { window_id, keycode, scancode, keymod, .. } if ours(*window_id) => {
                let down = matches!(ev, Event::KeyDown { .. });
                let shift = keymod.intersects(sdl2::keyboard::Mod::LSHIFTMOD | sdl2::keyboard::Mod::RSHIFTMOD);
                let caps = keymod.contains(sdl2::keyboard::Mod::CAPSMOD);
                let name = key_name(*keycode, shift ^ caps);
                let code = scancode.map(x_keycode).unwrap_or(0);
                if let Some(n) = name {
                    self.input.push(Ev::Key(n, code, down as i32));
                }
            }
            Event::TextInput { window_id, .. } | Event::TextEditing { window_id, .. } if ours(*window_id) => {}
            Event::Window { window_id, win_event, .. } if ours(*window_id) => match win_event {
                WindowEvent::Resized(..) | WindowEvent::SizeChanged(..) => {
                    if let Some(w) = &self.win {
                        let sz = drawable(w);
                        self.set_size(sz);
                        self.input.push(Ev::Dimen(sz.0, sz.1));
                    }
                }
                WindowEvent::Close => self.input.push(Ev::Close),
                _ => {}
            },
            _ => return false,
        }
        true
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.close();
    }
}

struct Tex {
    id: u32,
    pix: u64,
    alloc: (usize, usize),
}

struct Prog {
    gl: u32,
    version: u64,
    ok: bool,
    locs: HashMap<Arc<str>, i32>,
}

struct Fb {
    fbo: u32,
    depth: u32,
    w: i32,
    h: i32,
}

/// The render thread's GL state.
struct Gpu {
    gl: Option<Gl>,
    texs: HashMap<u32, Tex>,
    progs: HashMap<u32, Prog>,
    cur: Option<u32>,
    fbos: HashMap<u32, Fb>,
    vp: Vec<([i32; 4], [f32; 4])>,
    errors: Vec<String>,
    times: VecDeque<Instant>,
    fps: f32,
    /// the framebuffer the frame draws into (0, or the thumbnail one while making those)
    base: u32,
    thumb: Option<(u32, u32, u32, i32, i32)>,
    last_thumbs: Option<Instant>,
    /// the framebuffer whole frames draw into: 0 (the window), or the dock one
    home: u32,
    dock: Option<(u32, u32, u32, i32, i32)>,
}

/// Viewer thumbnail width (the height follows the window's / image's aspect).
const TW: usize = 160;

impl Gpu {
    fn new(gl: Gl) -> Gpu {
        let g = Gpu { gl: Some(gl), texs: HashMap::new(), progs: HashMap::new(), cur: None, fbos: HashMap::new(), vp: vec![], errors: vec![], times: VecDeque::new(), fps: 0.0, base: 0, thumb: None, last_thumbs: None, home: 0, dock: None };
        // GemMan::windowInit
        if let Some(gl) = &g.gl {
            unsafe {
                (gl.Disable)(ALPHA_TEST);
                (gl.Disable)(BLEND);
                (gl.Enable)(DEPTH_TEST);
                (gl.DepthFunc)(0x0203);
                (gl.ClearDepth)(1.0);
                (gl.PixelStorei)(0x0CF5, 1);
            }
        }
        g
    }

    fn run(&mut self, sink: &Sink, win: *mut sdl2::sys::SDL_Window) {
        loop {
            let (frame, size, dock) = {
                let mut s = sink.m.lock().unwrap_or_else(|p| p.into_inner());
                while s.frame.is_none() && !s.quit {
                    s = sink.cv.wait(s).unwrap_or_else(|p| p.into_inner());
                }
                if s.quit {
                    return;
                }
                s.errors.append(&mut self.errors);
                s.fps = self.fps;
                (s.frame.take().unwrap(), s.size, s.dock)
            };
            if dock {
                if let Some(gl) = self.gl.take() {
                    let (fbo, ..) = unsafe { Self::make_fbo(&gl, &mut self.dock, size.0, size.1) };
                    self.gl = Some(gl);
                    self.home = fbo;
                }
                self.replay(&frame, size);
                if let Some(gl) = &self.gl {
                    let (w, h) = (size.0.max(1), size.1.max(1));
                    let mut px = vec![0u8; (w * h * 4) as usize];
                    unsafe {
                        (gl.BindFramebuffer)(0x8D40, self.home);
                        (gl.ReadPixels)(0, 0, w, h, 0x1908, 0x1401, px.as_mut_ptr() as *mut c_void);
                    }
                    let data = flip(&px, w as usize, h as usize);
                    let argb = data.chunks(4).map(|c| 0xff00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).collect();
                    let mut s = sink.m.lock().unwrap_or_else(|p| p.into_inner());
                    s.dock_px = Some((w as usize, h as usize, argb));
                    s.dock_seq += 1;
                }
            } else {
                self.home = 0;
                self.replay(&frame, size);
                unsafe { sdl2::sys::SDL_GL_SwapWindow(win) };
            }
            // viewers, a dozen times a second
            let due = self.last_thumbs.map(|t| t.elapsed().as_millis() >= 80).unwrap_or(true);
            if due && frame.ops.iter().any(|o| matches!(o, Op::Mark { .. })) {
                self.last_thumbs = Some(Instant::now());
                let th = self.thumbs(&frame, size);
                let mut s = sink.m.lock().unwrap_or_else(|p| p.into_inner());
                s.thumbs = th;
                s.thumb_seq += 1;
            } else if due && !frame.ops.iter().any(|o| matches!(o, Op::Mark { .. })) {
                let mut s = sink.m.lock().unwrap_or_else(|p| p.into_inner());
                if !s.thumbs.is_empty() {
                    s.thumbs.clear();
                    s.thumb_seq += 1;
                }
            }
            let now = Instant::now();
            self.times.push_back(now);
            while self.times.len() > 30 {
                self.times.pop_front();
            }
            if self.times.len() > 1 {
                let span = (now - self.times[0]).as_secs_f32();
                if span > 0.0 {
                    self.fps = (self.times.len() - 1) as f32 / span;
                }
            }
        }
    }

    fn cleanup(&mut self) {
        let Some(gl) = &self.gl else { return };
        unsafe {
            for t in self.texs.values() {
                (gl.DeleteTextures)(1, &t.id);
            }
            for p in self.progs.values() {
                (gl.DeleteProgram)(p.gl);
            }
            for f in self.fbos.values() {
                (gl.DeleteFramebuffers)(1, &f.fbo);
                (gl.DeleteRenderbuffers)(1, &f.depth);
            }
        }
    }

    fn replay(&mut self, f: &Frame, (w, h): (i32, i32)) {
        let Some(gl) = self.gl.take() else { return };
        unsafe {
            self.base = self.home;
            (gl.BindFramebuffer)(0x8D40, self.home);
            (gl.Viewport)(0, 0, w, h);
            (gl.ClearColor)(f.clear[0], f.clear[1], f.clear[2], f.clear[3]);
            (gl.Clear)(f.clear_mask);
            self.vp.clear();
            for op in &f.ops {
                self.op(&gl, op);
            }
            if self.cur.is_some() {
                (gl.UseProgram)(0);
                self.cur = None;
            }
            if let Some(path) = std::env::var_os("RPD_GEM_SNAP") {
                snapshot(&gl, w, h, std::path::Path::new(&path));
            }
        }
        self.gl = Some(gl);
    }

    unsafe fn op(&mut self, gl: &Gl, op: &Op) {
        match op {
            Op::MatrixMode(m) => (gl.MatrixMode)(*m),
            Op::Push => (gl.PushMatrix)(),
            Op::Pop => (gl.PopMatrix)(),
            Op::Identity => (gl.LoadIdentity)(),
            Op::Translate(v) => (gl.Translatef)(v[0], v[1], v[2]),
            Op::Rotate(v) => (gl.Rotatef)(v[0], v[1], v[2], v[3]),
            Op::Scale(v) => (gl.Scalef)(v[0], v[1], v[2]),
            Op::Mult(m) => (gl.MultMatrixf)(m.as_ptr()),
            Op::Frustum(p) => (gl.Frustum)(p[0], p[1], p[2], p[3], p[4], p[5]),
            Op::Ortho(p) => (gl.Ortho)(p[0], p[1], p[2], p[3], p[4], p[5]),
            Op::LookAt(l) => look_at(gl, l),
            Op::Color(c) => (gl.Color4f)(c[0], c[1], c[2], c[3]),
            Op::Normal(n) => (gl.Normal3f)(n[0], n[1], n[2]),
            Op::TexCoord(t) => (gl.TexCoord2f)(t[0], t[1]),
            Op::Vertex(v) => (gl.Vertex3f)(v[0], v[1], v[2]),
            Op::Begin(m) => (gl.Begin)(*m),
            Op::End => (gl.End)(),
            Op::Enable(c) => (gl.Enable)(*c),
            Op::Disable(c) => (gl.Disable)(*c),
            Op::BlendFunc(s, d) => (gl.BlendFunc)(*s, *d),
            Op::DepthMask(b) => (gl.DepthMask)(*b as u8),
            Op::AlphaFunc(f, r) => (gl.AlphaFunc)(*f, *r),
            Op::LineWidth(w) => (gl.LineWidth)(w.max(0.0)),
            Op::PointSize(s) => (gl.PointSize)(*s),
            Op::ShadeModel(m) => (gl.ShadeModel)(*m),
            Op::Material(f, p, v) => (gl.Materialfv)(*f, *p, v.as_ptr()),
            Op::LightModeli(p, v) => (gl.LightModeli)(*p, *v),
            Op::ColorMaterial(f, m) => (gl.ColorMaterial)(*f, *m),
            Op::Light(l, p, v) => (gl.Lightfv)(*l, *p, v.as_ptr()),
            Op::Viewport(v) => (gl.Viewport)(v[0], v[1], v[2], v[3]),
            Op::PushViewport => {
                let mut v = [0i32; 4];
                let mut c = [0f32; 4];
                (gl.GetIntegerv)(0x0BA2, v.as_mut_ptr());
                (gl.GetFloatv)(0x0C22, c.as_mut_ptr());
                self.vp.push((v, c));
            }
            Op::PopViewport => {
                if let Some((v, _)) = self.vp.pop() {
                    (gl.Viewport)(v[0], v[1], v[2], v[3]);
                }
            }
            Op::ClearColor(c) => (gl.ClearColor)(c[0], c[1], c[2], c[3]),
            Op::Clear(m) => (gl.Clear)(*m),
            Op::Tex { unit, slot, pix, min, mag, wrap, env, mipmap } => {
                (gl.ActiveTexture)(0x84C0 + unit);
                (gl.Enable)(TEXTURE_2D);
                let id = self.texture(gl, *slot, pix.as_deref());
                (gl.BindTexture)(TEXTURE_2D, id);
                if pix.is_some() {
                    if *mipmap {
                        (gl.GenerateMipmap)(TEXTURE_2D);
                    }
                    (gl.TexParameteri)(TEXTURE_2D, 0x2800, *mag as i32);
                    (gl.TexParameteri)(TEXTURE_2D, 0x2801, if *mipmap { *min } else { LINEAR.min(*min) } as i32);
                    (gl.TexParameteri)(TEXTURE_2D, 0x2802, *wrap as i32);
                    (gl.TexParameteri)(TEXTURE_2D, 0x2803, *wrap as i32);
                }
                (gl.TexEnvf)(0x2300, 0x2200, *env as f32);
            }
            Op::TexOff { unit } => {
                (gl.ActiveTexture)(0x84C0 + unit);
                (gl.Disable)(TEXTURE_2D);
                (gl.TexEnvf)(0x2300, 0x2200, MODULATE as f32);
                (gl.ActiveTexture)(0x84C0);
            }
            Op::Program(None) => {
                (gl.UseProgram)(0);
                self.cur = None;
            }
            Op::Program(Some(def)) => {
                if let Some(p) = self.program(gl, def) {
                    (gl.UseProgram)(p);
                    self.cur = Some(def.id);
                }
            }
            Op::Uniform { name, kind, vals } => {
                let Some(pid) = self.cur else { return };
                let Some(p) = self.progs.get_mut(&pid) else { return };
                let loc = *p.locs.entry(name.clone()).or_insert_with(|| {
                    let c = CString::new(name.as_bytes()).unwrap_or_default();
                    (gl.GetUniformLocation)(p.gl, c.as_ptr())
                });
                if loc < 0 || vals.is_empty() {
                    return;
                }
                let n = kind.comps().max(1);
                let count = (vals.len() / n).max(1) as i32;
                let mut v = vals.clone();
                v.resize(count as usize * n, 0.0);
                match kind {
                    UniKind::Float(c) => {
                        let fv = [gl.Uniform1fv, gl.Uniform2fv, gl.Uniform3fv, gl.Uniform4fv];
                        (fv[(*c as usize).clamp(1, 4) - 1])(loc, count, v.as_ptr());
                    }
                    UniKind::Int(c) => {
                        let iv: Vec<i32> = v.iter().map(|x| *x as i32).collect();
                        let fv = [gl.Uniform1iv, gl.Uniform2iv, gl.Uniform3iv, gl.Uniform4iv];
                        (fv[(*c as usize).clamp(1, 4) - 1])(loc, count, iv.as_ptr());
                    }
                    UniKind::Mat(d) => {
                        let fm = [gl.UniformMatrix2fv, gl.UniformMatrix3fv, gl.UniformMatrix4fv];
                        (fm[(*d as usize).clamp(2, 4) - 2])(loc, count, 0, v.as_ptr());
                    }
                }
            }
            Op::FboBegin { slot, w, h, color, unit } => {
                (gl.ActiveTexture)(0x84C0 + unit);
                let mut v = [0i32; 4];
                let mut c = [0f32; 4];
                (gl.GetIntegerv)(0x0BA2, v.as_mut_ptr());
                (gl.GetFloatv)(0x0C22, c.as_mut_ptr());
                self.vp.push((v, c));
                let fbo = self.fbo(gl, *slot, *w, *h);
                (gl.BindTexture)(TEXTURE_2D, 0);
                (gl.BindFramebuffer)(0x8D40, fbo);
                (gl.ClearColor)(color[0], color[1], color[2], color[3]);
                (gl.Clear)(COLOR_BUFFER_BIT | DEPTH_BUFFER_BIT);
                (gl.Viewport)(0, 0, *w, *h);
            }
            Op::FboEnd { slot, unit } => {
                (gl.ActiveTexture)(0x84C0 + unit);
                (gl.BindFramebuffer)(0x8D40, self.base);
                if let Some(t) = self.texs.get(slot) {
                    (gl.BindTexture)(TEXTURE_2D, t.id);
                }
                if let Some((v, c)) = self.vp.pop() {
                    (gl.ClearColor)(c[0], c[1], c[2], c[3]);
                    (gl.Viewport)(v[0], v[1], v[2], v[3]);
                }
                (gl.ActiveTexture)(0x84C0);
            }
            Op::Call(name, a) => self.call(gl, name, a),
            Op::Mark { .. } => {}
        }
    }

    /// Every viewer's thumbnail: the prelude and its chain's ops up to its marker, drawn
    /// small; or its image.
    fn thumbs(&mut self, f: &Frame, (w, h): (i32, i32)) -> HashMap<ObjId, (usize, usize, Vec<u32>)> {
        let mut out = HashMap::new();
        let Some(gl) = self.gl.take() else { return out };
        let tw = TW as i32;
        let th = ((TW as f32 * h.max(1) as f32 / w.max(1) as f32).round() as i32).clamp(16, 400);
        unsafe {
            let (fbo, _, _, _, _) = self.thumb_fbo(&gl, tw, th);
            for (k, op) in f.ops.iter().enumerate() {
                let Op::Mark { id, start, own, pix } = op else { continue };
                if let Some(p) = pix {
                    out.insert(*id, scale_pix(p));
                    continue;
                }
                self.base = fbo;
                (gl.BindFramebuffer)(0x8D40, fbo);
                (gl.Viewport)(0, 0, tw, th);
                (gl.ClearColor)(f.clear[0], f.clear[1], f.clear[2], f.clear[3]);
                (gl.Clear)(COLOR_BUFFER_BIT | DEPTH_BUFFER_BIT);
                self.vp.clear();
                // matrix depth per mode, and gemframebuffers still open at the marker
                let mut depth = [0i32; 3];
                let mut mode = 0usize;
                let mut open: Vec<u32> = vec![];
                let mut drew = false;
                let ops = f.ops[..f.prelude].iter().chain(f.ops[(*start).min(k)..k].iter());
                for o in ops {
                    match o {
                        Op::MatrixMode(m) => mode = match *m {
                            MODELVIEW => 0,
                            PROJECTION => 1,
                            _ => 2,
                        },
                        Op::Push => depth[mode] += 1,
                        Op::Pop => depth[mode] -= 1,
                        Op::FboBegin { slot, .. } => open.push(*slot),
                        Op::FboEnd { .. } => {
                            open.pop();
                        }
                        Op::Mark { .. } => continue,
                        Op::Begin(_) | Op::Call(..) => drew = true,
                        _ => {}
                    }
                    self.op(&gl, o);
                }
                // nothing drawn yet at this stage (a colour, a transform): a flat reference
                // square with an "up" tick, in the chain's colour, moved only by this
                // object's own transform, so a [rotate] shows its rotation and a [color]
                // an upright square
                if !drew && open.is_empty() {
                    let cam = f.ops[..f.prelude].iter().rev().find(|o| matches!(o, Op::LookAt(_))).cloned();
                    let mut r = vec![Op::MatrixMode(MODELVIEW), Op::Identity];
                    r.extend(cam);
                    r.extend(f.ops[(*own).min(k)..k].iter().filter(|o| matches!(o, Op::Translate(_) | Op::Rotate(_) | Op::Scale(_) | Op::Mult(_))).cloned());
                    r.extend([
                        Op::LineWidth(2.0),
                        Op::Begin(0x0002),
                        Op::Vertex([-1.0, -1.0, 0.0]),
                        Op::Vertex([1.0, -1.0, 0.0]),
                        Op::Vertex([1.0, 1.0, 0.0]),
                        Op::Vertex([-1.0, 1.0, 0.0]),
                        Op::End,
                        Op::Begin(0x0001),
                        Op::Vertex([0.0, 0.0, 0.0]),
                        Op::Vertex([0.0, 0.6, 0.0]),
                        Op::End,
                        Op::LineWidth(1.0),
                    ]);
                    for o in &r {
                        self.op(&gl, o);
                    }
                }
                // inside a gemframebuffer: show what it's drawing
                let img = match open.last().and_then(|s| self.fbos.get(s)).map(|b| (b.w, b.h)) {
                    Some((bw, bh)) => {
                        let mut px = vec![0u8; (bw * bh * 4) as usize];
                        (gl.ReadPixels)(0, 0, bw, bh, 0x1908, 0x1401, px.as_mut_ptr() as *mut c_void);
                        let p = Pix { w: bw as usize, h: bh as usize, data: flip(&px, bw as usize, bh as usize), upsidedown: true, id: 0 };
                        scale_pix(&p)
                    }
                    None => {
                        let mut px = vec![0u8; (tw * th * 4) as usize];
                        (gl.ReadPixels)(0, 0, tw, th, 0x1908, 0x1401, px.as_mut_ptr() as *mut c_void);
                        let data = flip(&px, tw as usize, th as usize);
                        (tw as usize, th as usize, data.chunks(4).map(|c| 0xff00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).collect())
                    }
                };
                out.insert(*id, img);
                // undo what the partial chain left behind
                for (m, d) in depth.iter().enumerate() {
                    (gl.MatrixMode)([MODELVIEW, PROJECTION, TEXTURE][m]);
                    for _ in 0..(*d).max(0) {
                        (gl.PopMatrix)();
                    }
                }
                (gl.MatrixMode)(MODELVIEW);
                (gl.UseProgram)(0);
                self.cur = None;
                for u in 0..4 {
                    (gl.ActiveTexture)(0x84C0 + u);
                    (gl.Disable)(TEXTURE_2D);
                }
                (gl.ActiveTexture)(0x84C0);
                (gl.Disable)(BLEND);
                (gl.Disable)(ALPHA_TEST);
                (gl.Disable)(LIGHTING);
                (gl.Enable)(DEPTH_TEST);
                (gl.DepthMask)(1);
                (gl.LineWidth)(1.0);
            }
            self.base = self.home;
            (gl.BindFramebuffer)(0x8D40, self.home);
            (gl.Viewport)(0, 0, w, h);
        }
        self.gl = Some(gl);
        out
    }

    unsafe fn thumb_fbo(&mut self, gl: &Gl, w: i32, h: i32) -> (u32, u32, u32, i32, i32) {
        Self::make_fbo(gl, &mut self.thumb, w, h)
    }

    /// An RGBA + depth framebuffer of `w` x `h` kept in `slot` (remade when the size changes).
    unsafe fn make_fbo(gl: &Gl, slot: &mut Option<(u32, u32, u32, i32, i32)>, w: i32, h: i32) -> (u32, u32, u32, i32, i32) {
        let (w, h) = (w.max(1), h.max(1));
        if let Some(t) = *slot {
            if t.3 == w && t.4 == h {
                return t;
            }
            (gl.DeleteFramebuffers)(1, &t.0);
            (gl.DeleteTextures)(1, &t.1);
            (gl.DeleteRenderbuffers)(1, &t.2);
        }
        let (mut fbo, mut tex, mut rb) = (0, 0, 0);
        (gl.GenTextures)(1, &mut tex);
        (gl.BindTexture)(TEXTURE_2D, tex);
        (gl.TexImage2D)(TEXTURE_2D, 0, 0x1908, w, h, 0, 0x1908, 0x1401, std::ptr::null());
        (gl.GenRenderbuffers)(1, &mut rb);
        (gl.BindRenderbuffer)(0x8D41, rb);
        (gl.RenderbufferStorage)(0x8D41, 0x81A6, w, h);
        (gl.GenFramebuffers)(1, &mut fbo);
        (gl.BindFramebuffer)(0x8D40, fbo);
        (gl.FramebufferTexture2D)(0x8D40, 0x8CE0, TEXTURE_2D, tex, 0);
        (gl.FramebufferRenderbuffer)(0x8D40, 0x8D00, 0x8D41, rb);
        (gl.BindFramebuffer)(0x8D40, 0);
        (gl.BindTexture)(TEXTURE_2D, 0);
        *slot = Some((fbo, tex, rb, w, h));
        slot.unwrap()
    }

    /// The GL texture for `slot`, uploading `pix` when it's a new image (padded to powers
    /// of two, as Gem's GL_TEXTURE_2D path does).
    unsafe fn texture(&mut self, gl: &Gl, slot: u32, pix: Option<&Pix>) -> u32 {
        let t = self.texs.entry(slot).or_insert_with(|| {
            let mut id = 0;
            (gl.GenTextures)(1, &mut id);
            Tex { id, pix: 0, alloc: (0, 0) }
        });
        let Some(p) = pix else { return t.id };
        if t.pix == p.id {
            return t.id;
        }
        (gl.BindTexture)(TEXTURE_2D, t.id);
        let a = (p.w.next_power_of_two(), p.h.next_power_of_two());
        if t.alloc != a {
            (gl.TexImage2D)(TEXTURE_2D, 0, 0x1908, a.0 as i32, a.1 as i32, 0, 0x1908, 0x1401, std::ptr::null());
            t.alloc = a;
        }
        (gl.TexSubImage2D)(TEXTURE_2D, 0, 0, 0, p.w as i32, p.h as i32, 0x1908, 0x1401, p.data.as_ptr() as *const c_void);
        t.pix = p.id;
        t.id
    }

    unsafe fn fbo(&mut self, gl: &Gl, slot: u32, w: i32, h: i32) -> u32 {
        if let Some(f) = self.fbos.get(&slot) {
            if f.w == w && f.h == h {
                return f.fbo;
            }
        }
        if let Some(f) = self.fbos.remove(&slot) {
            (gl.DeleteFramebuffers)(1, &f.fbo);
            (gl.DeleteRenderbuffers)(1, &f.depth);
        }
        let tex = self.texture(gl, slot, None);
        (gl.BindTexture)(TEXTURE_2D, tex);
        (gl.TexImage2D)(TEXTURE_2D, 0, 0x8051, w, h, 0, 0x1907, 0x1401, std::ptr::null());
        (gl.TexParameteri)(TEXTURE_2D, 0x2801, NEAREST as i32);
        (gl.TexParameteri)(TEXTURE_2D, 0x2800, NEAREST as i32);
        (gl.TexParameterf)(TEXTURE_2D, 0x2802, CLAMP_TO_EDGE as f32);
        (gl.TexParameterf)(TEXTURE_2D, 0x2803, CLAMP_TO_EDGE as f32);
        if let Some(t) = self.texs.get_mut(&slot) {
            t.alloc = (w as usize, h as usize);
            t.pix = 0;
        }
        let (mut fbo, mut depth) = (0, 0);
        (gl.GenFramebuffers)(1, &mut fbo);
        (gl.GenRenderbuffers)(1, &mut depth);
        (gl.BindRenderbuffer)(0x8D41, depth);
        (gl.RenderbufferStorage)(0x8D41, 0x81A6, w, h);
        (gl.BindFramebuffer)(0x8D40, fbo);
        (gl.FramebufferTexture2D)(0x8D40, 0x8CE0, TEXTURE_2D, tex, 0);
        (gl.FramebufferRenderbuffer)(0x8D40, 0x8D00, 0x8D41, depth);
        let st = (gl.CheckFramebufferStatus)(0x8D40);
        if st != 0x8CD5 {
            self.errors.push(format!("gemframebuffer: framebuffer incomplete (0x{:x})", st));
        }
        (gl.BindFramebuffer)(0x8D40, 0);
        self.fbos.insert(slot, Fb { fbo, depth, w, h });
        fbo
    }

    unsafe fn program(&mut self, gl: &Gl, def: &ProgramDef) -> Option<u32> {
        if let Some(p) = self.progs.get(&def.id) {
            if p.version == def.version {
                return p.ok.then_some(p.gl);
            }
            (gl.DeleteProgram)(p.gl);
        }
        let prog = (gl.CreateProgram)();
        let mut ok = true;
        for (kind, src) in &def.shaders {
            let s = (gl.CreateShader)(*kind);
            let c = CString::new(src.as_bytes()).unwrap_or_default();
            let ptr = c.as_ptr();
            (gl.ShaderSource)(s, 1, &ptr, std::ptr::null());
            (gl.CompileShader)(s);
            let mut st = 0;
            (gl.GetShaderiv)(s, 0x8B81, &mut st);
            if st == 0 {
                ok = false;
                let log = info_log(|n, l, b| (gl.GetShaderInfoLog)(s, n, l, b));
                let what = match *kind {
                    VERTEX_SHADER => "glsl_vertex",
                    FRAGMENT_SHADER => "glsl_fragment",
                    _ => "glsl_geometry",
                };
                self.errors.push(format!("{}: compile failed: {}", what, log.trim()));
            }
            (gl.AttachShader)(prog, s);
            (gl.DeleteShader)(s);
        }
        (gl.LinkProgram)(prog);
        let mut st = 0;
        (gl.GetProgramiv)(prog, 0x8B82, &mut st);
        if st == 0 && ok {
            ok = false;
            let log = info_log(|n, l, b| (gl.GetProgramInfoLog)(prog, n, l, b));
            self.errors.push(format!("glsl_program: link failed: {}", log.trim()));
        }
        self.progs.insert(def.id, Prog { gl: prog, version: def.version, ok, locs: HashMap::new() });
        ok.then_some(prog)
    }

    /// A [GEMgl...] object's call.
    unsafe fn call(&mut self, gl: &Gl, name: &str, a: &[f64]) {
        let g = |i: usize| a.get(i).copied().unwrap_or(0.0);
        let f = |i: usize| g(i) as f32;
        let e = |i: usize| g(i) as u32;
        let i = |k: usize| g(k) as i32;
        let v4 = |from: usize| -> [f32; 4] {
            let mut v = [0.0; 4];
            for (k, x) in v.iter_mut().enumerate() {
                *x = f(from + k);
            }
            v
        };
        let m16 = || -> [f32; 16] {
            let mut m = [0.0; 16];
            for (k, x) in m.iter_mut().enumerate() {
                *x = f(k);
            }
            m
        };
        match name {
            "glBlendFunc" => (gl.BlendFunc)(e(0), e(1)),
            "glBlendEquation" => (gl.BlendEquation)(e(0)),
            "glClear" => (gl.Clear)(e(0)),
            "glClearColor" => (gl.ClearColor)(f(0), f(1), f(2), f(3)),
            "glClearDepth" => (gl.ClearDepth)(g(0)),
            "glClearStencil" => (gl.ClearStencil)(i(0)),
            "glClearAccum" => (gl.ClearAccum)(f(0), f(1), f(2), f(3)),
            "glAccum" => (gl.Accum)(e(0), f(1)),
            "glFrustum" => (gl.Frustum)(g(0), g(1), g(2), g(3), g(4), g(5)),
            "glOrtho" => (gl.Ortho)(g(0), g(1), g(2), g(3), g(4), g(5)),
            "glScissor" => (gl.Scissor)(i(0), i(1), i(2), i(3)),
            "glBegin" => (gl.Begin)(e(0)),
            "glEnd" => (gl.End)(),
            "glVertex2f" | "glVertex2d" | "glVertex2i" => (gl.Vertex3f)(f(0), f(1), 0.0),
            "glVertex3f" | "glVertex3d" | "glVertex3i" => (gl.Vertex3f)(f(0), f(1), f(2)),
            "glVertex4f" => (gl.Vertex4f)(f(0), f(1), f(2), f(3)),
            "glColor3f" | "glColor3d" => (gl.Color4f)(f(0), f(1), f(2), 1.0),
            "glColor4f" | "glColor4d" => (gl.Color4f)(f(0), f(1), f(2), f(3)),
            "glNormal3f" => (gl.Normal3f)(f(0), f(1), f(2)),
            "glTexCoord2f" | "glTexCoord2d" => (gl.TexCoord2f)(f(0), f(1)),
            "glTranslatef" | "glTranslated" => (gl.Translatef)(f(0), f(1), f(2)),
            "glRotatef" | "glRotated" => (gl.Rotatef)(f(0), f(1), f(2), f(3)),
            "glScalef" | "glScaled" => (gl.Scalef)(f(0), f(1), f(2)),
            "glLineWidth" => (gl.LineWidth)(f(0).max(0.0)),
            "glPointSize" => (gl.PointSize)(f(0)),
            "glLineStipple" => (gl.LineStipple)(i(0), g(1) as u16),
            "glShadeModel" => (gl.ShadeModel)(e(0)),
            "glLightModeli" => (gl.LightModeli)(e(0), i(1)),
            "glLightModelf" => (gl.LightModelf)(e(0), f(1)),
            "glLightf" | "glLighti" => (gl.Lightf)(e(0), e(1), f(2)),
            "glLightfv" => (gl.Lightfv)(e(0), e(1), v4(2).as_ptr()),
            "glMaterialf" => (gl.Materialf)(e(0), e(1), f(2)),
            "glMaterialfv" => (gl.Materialfv)(e(0), e(1), v4(2).as_ptr()),
            "glColorMaterial" => (gl.ColorMaterial)(e(0), e(1)),
            "glColorMask" => (gl.ColorMask)((g(0) != 0.0) as u8, (g(1) != 0.0) as u8, (g(2) != 0.0) as u8, (g(3) != 0.0) as u8),
            "glDepthMask" => (gl.DepthMask)((g(0) != 0.0) as u8),
            "glDepthFunc" => (gl.DepthFunc)(e(0)),
            "glDepthRange" => (gl.DepthRange)(g(0), g(1)),
            "glStencilFunc" => (gl.StencilFunc)(e(0), i(1), g(2) as u32),
            "glStencilOp" => (gl.StencilOp)(e(0), e(1), e(2)),
            "glStencilMask" => (gl.StencilMask)(g(0) as u32),
            "glAlphaFunc" => (gl.AlphaFunc)(e(0), f(1)),
            "glCullFace" => (gl.CullFace)(e(0)),
            "glFrontFace" => (gl.FrontFace)(e(0)),
            "glPolygonMode" => (gl.PolygonMode)(e(0), e(1)),
            "glPolygonOffset" => (gl.PolygonOffset)(f(0), f(1)),
            "glHint" => (gl.Hint)(e(0), e(1)),
            "glFogf" | "glFogi" => (gl.Fogf)(e(0), f(1)),
            "glFogfv" => (gl.Fogfv)(e(0), v4(1).as_ptr()),
            "glLogicOp" => (gl.LogicOp)(e(0)),
            "glDrawBuffer" => (gl.DrawBuffer)(e(0)),
            "glReadBuffer" => (gl.ReadBuffer)(e(0)),
            "glFlush" => (gl.Flush)(),
            "glFinish" => (gl.Finish)(),
            "glPushAttrib" => (gl.PushAttrib)(g(0) as u32),
            "glPopAttrib" => (gl.PopAttrib)(),
            "glRectf" => (gl.Rectf)(f(0), f(1), f(2), f(3)),
            "glActiveTexture" => (gl.ActiveTexture)(e(0)),
            "glBindTexture" => {
                let id = self.texs.get(&e(1)).map(|t| t.id).unwrap_or(0);
                (gl.BindTexture)(e(0), id)
            }
            "glTexParameteri" => (gl.TexParameteri)(e(0), e(1), i(2)),
            "glTexParameterf" => (gl.TexParameterf)(e(0), e(1), f(2)),
            "glTexEnvi" => (gl.TexEnvi)(e(0), e(1), i(2)),
            "glTexEnvf" => (gl.TexEnvf)(e(0), e(1), f(2)),
            "glMultMatrixf" | "glMultMatrixd" if a.len() >= 16 => (gl.MultMatrixf)(m16().as_ptr()),
            "glLoadMatrixf" | "glLoadMatrixd" if a.len() >= 16 => (gl.LoadMatrixf)(m16().as_ptr()),
            "glMultTransposeMatrixf" if a.len() >= 16 => (gl.MultTransposeMatrixf)(m16().as_ptr()),
            "glLoadTransposeMatrixf" if a.len() >= 16 => (gl.LoadTransposeMatrixf)(m16().as_ptr()),
            "gluLookAt" => look_at(gl, &[g(0), g(1), g(2), g(3), g(4), g(5), g(6), g(7), g(8)]),
            "gluPerspective" => {
                let (fovy, aspect, near, far) = (g(0), g(1), g(2), g(3));
                let ymax = near * (fovy.to_radians() / 2.0).tan();
                let xmax = ymax * aspect;
                (gl.Frustum)(-xmax, xmax, -ymax, ymax, near, far);
            }
            "gluOrtho2D" => (gl.Ortho)(g(0), g(1), g(2), g(3), -1.0, 1.0),
            // reads GL state back: nothing to give the patch here
            "glGetIntegerv" => {}
            _ => {}
        }
    }
}

fn drawable(w: &Window) -> (i32, i32) {
    let (a, b) = w.drawable_size();
    (a as i32, b as i32)
}

fn button(b: sdl2::mouse::MouseButton) -> Option<i32> {
    use sdl2::mouse::MouseButton::*;
    match b {
        Left => Some(0),
        Middle => Some(1),
        Right => Some(2),
        _ => None,
    }
}

/// gluLookAt.
unsafe fn look_at(gl: &Gl, l: &[f64; 9]) {
    let norm = |v: [f64; 3]| {
        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if n == 0.0 {
            v
        } else {
            [v[0] / n, v[1] / n, v[2] / n]
        }
    };
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let fw = norm([l[3] - l[0], l[4] - l[1], l[5] - l[2]]);
    let side = norm(cross(fw, [l[6], l[7], l[8]]));
    let up = cross(side, fw);
    let m: [f32; 16] = [
        side[0] as f32, up[0] as f32, -fw[0] as f32, 0.0, //
        side[1] as f32, up[1] as f32, -fw[1] as f32, 0.0, //
        side[2] as f32, up[2] as f32, -fw[2] as f32, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ];
    (gl.MultMatrixf)(m.as_ptr());
    (gl.Translatef)(-l[0] as f32, -l[1] as f32, -l[2] as f32);
}

fn info_log(get: impl Fn(i32, *mut i32, *mut i8)) -> String {
    let mut buf = vec![0u8; 4096];
    let mut len = 0;
    get(buf.len() as i32, &mut len, buf.as_mut_ptr() as *mut i8);
    buf.truncate(len.max(0) as usize);
    String::from_utf8_lossy(&buf).into_owned()
}

unsafe fn snapshot(gl: &Gl, w: i32, h: i32, path: &std::path::Path) {
    let mut px = vec![0u8; (w * h * 3) as usize];
    (gl.ReadPixels)(0, 0, w, h, 0x1907, 0x1401, px.as_mut_ptr() as *mut c_void);
    let mut out = format!("P6\n{} {}\n255\n", w, h).into_bytes();
    for y in (0..h as usize).rev() {
        out.extend_from_slice(&px[y * w as usize * 3..(y + 1) * w as usize * 3]);
    }
    let _ = std::fs::write(path, out);
}

/// X11 key names, as Gem's window gives them (XLookupString text for printable keys,
/// XKeysymToString for the rest).
fn key_name(k: Option<sdl2::keyboard::Keycode>, shift: bool) -> Option<String> {
    use sdl2::keyboard::Keycode as K;
    let k = k?;
    let c = k.into_i32();
    if (0x20..0x7f).contains(&c) {
        let ch = c as u8 as char;
        let ch = if shift { shifted(ch) } else { ch };
        return Some(ch.to_string());
    }
    let n = match k {
        K::Return | K::Return2 => "Return",
        K::Escape => "Escape",
        K::Backspace => "BackSpace",
        K::Tab => "Tab",
        K::Delete => "Delete",
        K::Up => "Up",
        K::Down => "Down",
        K::Left => "Left",
        K::Right => "Right",
        K::Home => "Home",
        K::End => "End",
        K::PageUp => "Prior",
        K::PageDown => "Next",
        K::Insert => "Insert",
        K::LShift => "Shift_L",
        K::RShift => "Shift_R",
        K::LCtrl => "Control_L",
        K::RCtrl => "Control_R",
        K::LAlt => "Alt_L",
        K::RAlt => "Alt_R",
        K::LGui => "Super_L",
        K::RGui => "Super_R",
        K::CapsLock => "Caps_Lock",
        K::NumLockClear => "Num_Lock",
        K::ScrollLock => "Scroll_Lock",
        K::Pause => "Pause",
        K::PrintScreen => "Print",
        K::Menu | K::Application => "Menu",
        K::KpEnter => "KP_Enter",
        K::F1 => "F1",
        K::F2 => "F2",
        K::F3 => "F3",
        K::F4 => "F4",
        K::F5 => "F5",
        K::F6 => "F6",
        K::F7 => "F7",
        K::F8 => "F8",
        K::F9 => "F9",
        K::F10 => "F10",
        K::F11 => "F11",
        K::F12 => "F12",
        _ => return None,
    };
    Some(n.into())
}

/// US layout shift.
fn shifted(c: char) -> char {
    if c.is_ascii_lowercase() {
        return c.to_ascii_uppercase();
    }
    let (a, b) = ("1234567890-=[]\\;',./`", "!@#$%^&*()_+{}|:\"<>?~");
    a.chars().position(|x| x == c).and_then(|i| b.chars().nth(i)).unwrap_or(c)
}

/// The X keycode (evdev + 8) for an SDL scancode, as Gem's X11 window reports keys.
fn x_keycode(s: sdl2::keyboard::Scancode) -> i32 {
    let sc = s as i32;
    const LETTERS: [i32; 26] = [30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44];
    let ev = match sc {
        4..=29 => LETTERS[(sc - 4) as usize],
        30..=38 => sc - 28,
        39 => 11,
        40 => 28,
        41 => 1,
        42 => 14,
        43 => 15,
        44 => 57,
        45 => 12,
        46 => 13,
        47 => 26,
        48 => 27,
        49 => 43,
        51 => 39,
        52 => 40,
        53 => 41,
        54 => 51,
        55 => 52,
        56 => 53,
        57 => 58,
        58..=67 => sc + 1,
        68 => 87,
        69 => 88,
        70 => 99,
        71 => 70,
        72 => 119,
        73 => 110,
        74 => 102,
        75 => 104,
        76 => 111,
        77 => 107,
        78 => 109,
        79 => 106,
        80 => 105,
        81 => 108,
        82 => 103,
        224 => 29,
        225 => 42,
        226 => 56,
        227 => 125,
        228 => 97,
        229 => 54,
        230 => 100,
        231 => 126,
        _ => return 0,
    };
    ev + 8
}

/// GL's bottom-up rows to top-down.
fn flip(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len());
    for y in (0..h).rev() {
        out.extend_from_slice(&px[y * w * 4..(y + 1) * w * 4]);
    }
    out
}

/// An image (top row first) scaled to the thumbnail width, as ARGB.
fn scale_pix(p: &Pix) -> (usize, usize, Vec<u32>) {
    let tw = TW;
    let th = ((TW as f32 * p.h.max(1) as f32 / p.w.max(1) as f32).round() as usize).clamp(8, 400);
    let mut out = Vec::with_capacity(tw * th);
    for y in 0..th {
        let sy = (y * p.h / th).min(p.h.saturating_sub(1));
        for x in 0..tw {
            let sx = (x * p.w / tw).min(p.w.saturating_sub(1));
            let i = (sy * p.w + sx) * 4;
            let c = p.data.get(i..i + 4).unwrap_or(&[0, 0, 0, 255]);
            out.push(0xff00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32);
        }
    }
    (tw, th, out)
}
