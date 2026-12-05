//! The Gem objects (ported from ~/Gem/src: Controls, Manips, Geos, Pixes).
//!
//! Most are a `Node` inside `G`: a gemlist on the left inlet calls `render` (recording the
//! GL calls Gem makes), passes the gemlist on, and `post` runs once everything downstream
//! has rendered (Gem's postrender).

use super::media::{self, Film};
use super::*;
use crate::atom::{sym, Atom, Msg};
use crate::engine::{Ctor, Cx, DspCx, NewCx, Obj, ObjId, Out, World};
use std::path::PathBuf;

fn gemlist() -> Msg {
    Msg::new(sym("gemlist"), vec![])
}

fn f(m: &Msg, i: usize) -> f32 {
    m.args.get(i).and_then(|a| a.f()).unwrap_or(0.0)
}

fn fl(a: &[Atom], i: usize) -> f32 {
    a.get(i).and_then(|x| x.f()).unwrap_or(0.0)
}

/// A float or a GL constant's name.
fn glnum(a: &Atom) -> f64 {
    match a {
        Atom::F(x) => *x as f64,
        Atom::S(s) => gl_const(s).map(|v| v as f64).unwrap_or(0.0),
        Atom::P(_) => 0.0,
    }
}

pub trait Node: 'static {
    fn inlets(&self) -> usize {
        1
    }
    fn outlets(&self) -> usize {
        1
    }
    fn sig_in(&self) -> usize {
        0
    }
    fn render(&mut self, _cx: &mut Cx) {}
    fn post(&mut self, _cx: &mut Cx) {}
    /// Anything but a gemlist on the left; false: no such method.
    fn msg(&mut self, _inlet: usize, _m: &Msg, _cx: &mut Cx) -> bool {
        false
    }
    fn perform(&mut self, _ins: &[f32], _n: usize) {}
    fn tick(&mut self, _cx: &mut Cx) {}
    fn wants_tick(&self) -> bool {
        false
    }
    /// Its viewer shows the image it outputs (rather than what's drawn so far).
    fn is_pix(&self) -> bool {
        false
    }
}

pub struct G<T: Node> {
    pub n: T,
    name: &'static str,
    id: ObjId,
}

fn g<T: Node>(name: &'static str, cx: &NewCx, n: T) -> Result<Box<dyn Obj>, String> {
    Ok(Box::new(G { n, name, id: cx.id }))
}

impl<T: Node> Obj for G<T> {
    fn ninlets(&self) -> usize {
        self.n.inlets()
    }
    fn noutlets(&self) -> usize {
        self.n.outlets()
    }
    fn sig_inlets(&self) -> usize {
        self.n.sig_in()
    }
    fn list_method(&self) -> bool {
        true
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) {
        if inlet == 0 && &*m.sel == "gemlist" {
            if !cx.w.gem.in_frame {
                return;
            }
            let own = cx.w.gem.ops.len();
            self.n.render(cx);
            // a viewer shows this stage of the chain: everything up to and including this
            // object, not what the boxes after it do
            let pix = self.n.is_pix();
            cx.w.gem.mark(self.id, pix, own);
            cx.out(0, gemlist());
            cx.repeat();
            return;
        }
        if !self.n.msg(inlet, m, cx) {
            cx.error(&format!("{}: no method for '{}'", self.name, m.sel));
        }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.n.post(cx);
    }
    fn perform(&mut self, ins: &[f32], _outs: &mut [f32], cx: &mut DspCx) {
        self.n.perform(ins, cx.n);
    }
    fn wants_tick(&self) -> bool {
        self.n.wants_tick()
    }
    fn tick(&mut self, cx: &mut Cx) {
        self.n.tick(cx);
    }
    fn free(&mut self, w: &mut World) {
        w.gem.remove(self.id);
    }
}

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("gemwin", |a, cx| Ok(Box::new(GemWin::new(a, cx))));
    r.insert("gemhead", |a, cx| {
        let prio = match (a.first(), a.get(1)) {
            (Some(Atom::F(p)), _) => *p,
            (Some(Atom::S(_)), Some(Atom::F(p))) => *p,
            _ => 50.0,
        };
        let prio = if prio == 0.0 { 50.0 } else { prio };
        cx.w.gem.add_head(cx.id, prio);
        Ok(Box::new(GemHead { on: true, prio, id: cx.id, start: 0 }))
    });
    r.insert("gemlist", |_, cx| g("gemlist", cx, GemList));
    r.insert("separator", |a, cx| {
        let mut act = [a.is_empty(), false, false];
        for x in a {
            match x.to_string().as_str() {
                "model" | "modelview" | "m" => act[0] = true,
                "texture" | "t" => act[1] = true,
                "projection" | "p" => act[2] = true,
                "color" | "c" => {}
                _ => return Err("invalid separator mode".into()),
            }
        }
        g("separator", cx, Separator { act, saved: None })
    });
    r.insert("translateXYZ", |a, cx| g("translateXYZ", cx, Xyz { v: [fl(a, 0), fl(a, 1), fl(a, 2)], k: XyzKind::Translate }));
    r.insert("rotateXYZ", |a, cx| g("rotateXYZ", cx, Xyz { v: [fl(a, 0), fl(a, 1), fl(a, 2)], k: XyzKind::Rotate }));
    r.insert("scaleXYZ", |a, cx| {
        let v = match a.len() {
            3 => [fl(a, 0), fl(a, 1), fl(a, 2)],
            1 => [fl(a, 0); 3],
            0 => [1.0; 3],
            _ => return Err("needs 0, 1, or 3 arguments".into()),
        };
        g("scaleXYZ", cx, Xyz { v, k: XyzKind::Scale })
    });
    r.insert("translate", |a, cx| vec_obj("translate", a, cx, VecKind::Translate));
    r.insert("rotate", |a, cx| vec_obj("rotate", a, cx, VecKind::Rotate));
    r.insert("scale", |a, cx| vec_obj("scale", a, cx, VecKind::Scale));
    r.insert("color", |a, cx| {
        let c = match a.len() {
            4 => [fl(a, 0), fl(a, 1), fl(a, 2), fl(a, 3)],
            3 => [fl(a, 0), fl(a, 1), fl(a, 2), 1.0],
            0 => [1.0; 4],
            _ => return Err("needs 0, 3, or 4 arguments".into()),
        };
        g("color", cx, ColorObj { c, rgb: false })
    });
    r.insert("colorRGB", |a, cx| {
        let c = match a.len() {
            4 => [fl(a, 0), fl(a, 1), fl(a, 2), fl(a, 3)],
            3 => [fl(a, 0), fl(a, 1), fl(a, 2), 1.0],
            0 => [1.0; 4],
            _ => return Err("needs 0, 3 or 4 arguments".into()),
        };
        g("colorRGB", cx, ColorObj { c, rgb: true })
    });
    r.insert("alpha", |a, cx| g("alpha", cx, Alpha { on: true, test: true, depth: true, func: alpha_fn(fl(a, 0) as i32) }));
    r.insert("accumrotate", |a, cx| {
        let mut m = Mat4::identity();
        match a.len() {
            3 => {
                m.rotate_x(fl(a, 0));
                m.rotate_y(fl(a, 1));
                m.rotate_z(fl(a, 2));
            }
            0 => {}
            _ => return Err("needs 0 or 3 arguments".into()),
        }
        g("accumrotate", cx, AccumRotate(m))
    });
    r.insert("ortho", |_, cx| g("ortho", cx, Ortho { on: false, compat: false }));
    r.insert("depth", |a, cx| g("depth", cx, Depth(a.first().map(|x| x.getf() != 0.0).unwrap_or(false))));
    r.insert("square", |a, cx| shape("square", a, cx, ShapeKind::Square));
    r.insert("circle", |a, cx| shape("circle", a, cx, ShapeKind::Circle));
    r.insert("triangle", |a, cx| shape("triangle", a, cx, ShapeKind::Triangle));
    r.insert("cube", |a, cx| shape("cube", a, cx, ShapeKind::Cube));
    r.insert("sphere", |a, cx| shape("sphere", a, cx, ShapeKind::Sphere { slices: fl(a, 1).max(0.0) as usize }));
    r.insert("rectangle", |a, cx| {
        let mut s = Shape::new(1.0);
        s.size = if a.is_empty() { 1.0 } else { fl(a, 0) };
        let h = if a.len() > 1 { fl(a, 1) } else { 1.0 };
        g("rectangle", cx, ShapeObj { s, k: ShapeKind::Rectangle { h }, size_inlet: false })
    });
    r.insert("polygon", |a, cx| {
        let n = fl(a, 0).max(0.0) as usize;
        let mut s = Shape::new(1.0);
        s.draw = DEFAULT_GEM;
        g("polygon", cx, ShapeObj { s, k: ShapeKind::Polygon { verts: vec![[0.0; 3]; n], inputs: n, curve: None }, size_inlet: false })
    });
    r.insert("curve", |a, cx| {
        let n = fl(a, 0).max(0.0) as usize;
        let mut s = Shape::new(1.0);
        s.draw = DEFAULT_GEM;
        g("curve", cx, ShapeObj { s, k: ShapeKind::Polygon { verts: vec![[0.0; 3]; n], inputs: n, curve: Some(30) }, size_inlet: false })
    });
    r.insert("scopeXYZ~", |a, cx| {
        let mut sc = Scope { s: Shape::new(1.0), len: 64, pos: 0, buf: vec![0.0; 2 * 64 * 3], bs: 64 };
        sc.set_len(fl(a, 0) as i64);
        g("scopeXYZ~", cx, sc)
    });
    r.insert("pix_image", |a, cx| {
        let mut p = PixImage { pix: None, loading: None, dir: cx.dir.to_path_buf(), paths: cx.w.paths.clone() };
        if let Some(Atom::S(s)) = a.first() {
            p.open(s, &mut |e| cx.w.error(e));
        }
        g("pix_image", cx, p)
    });
    r.insert("pix_texture", |_, cx| {
        let slot = cx.w.gem.new_slot();
        g("pix_texture", cx, PixTexture::new(slot))
    });
    r.insert("pix_film", |a, cx| film_obj("pix_film", a, cx, false));
    r.insert("pix_filmQT", |a, cx| film_obj("pix_film", a, cx, false));
    r.insert("pix_movie", |a, cx| film_obj("pix_movie", a, cx, true));
    r.insert("glsl_vertex", |a, cx| shader_obj("glsl_vertex", a, cx, VERTEX_SHADER));
    r.insert("glsl_fragment", |a, cx| shader_obj("glsl_fragment", a, cx, FRAGMENT_SHADER));
    r.insert("glsl_geometry", |a, cx| shader_obj("glsl_geometry", a, cx, GEOMETRY_SHADER));
    r.insert("glsl_program", |_, cx| g("glsl_program", cx, Program { shaders: vec![], def: None, uniforms: HashMap::new(), values: vec![], pending: vec![] }));
    r.insert("gemframebuffer", |a, cx| {
        let slot = cx.w.gem.new_slot();
        let mut fb = Fbo { slot, w: 256, h: 256, color: [0.0; 4], perspect: [-1.0, 1.0, -1.0, 1.0, 1.0, 20.0], unit: 0 };
        let nums: Vec<f32> = a.iter().filter_map(|x| x.f()).collect();
        if nums.len() >= 2 {
            fb.w = nums[0] as i32;
            fb.h = nums[1] as i32;
        }
        g("gemframebuffer", cx, fb)
    });
    r.insert("GLdefine", |a, cx| {
        let name = a.first().map(|x| x.to_string()).unwrap_or_default();
        let v = gl_const(&name);
        if v.is_none() && !name.is_empty() {
            cx.w.error(&format!("GLdefine: unknown GL constant '{}'", name));
        }
        Ok(Box::new(GlDefine { v: v.unwrap_or(0) }))
    });
    r.insert("gemmouse", |a, cx| {
        cx.w.gem.listeners.push(cx.id);
        let (sx, sy, mode) = match a.len() {
            0 => (0.0, 0.0, 0),
            1 => (fl(a, 0), fl(a, 0), 2),
            _ => (fl(a, 0), fl(a, 1), 1),
        };
        g("gemmouse", cx, Mouse { sx, sy, mode })
    });
    r.insert("gemkeyboard", |_, cx| {
        cx.w.gem.listeners.push(cx.id);
        g("gemkeyboard", cx, Keys { names: false })
    });
    r.insert("gemkeyname", |_, cx| {
        cx.w.gem.listeners.push(cx.id);
        g("gemkeyname", cx, Keys { names: true })
    });
    register_gemgl(r);
}

// ------------------------------------------------------------------ gemwin / gemhead

pub struct GemWin {
    id: ObjId,
    phase: u8,
}

impl GemWin {
    fn new(a: &[Atom], cx: &mut NewCx) -> GemWin {
        let _ = a;
        cx.w.gem.listeners.push(cx.id);
        GemWin { id: cx.id, phase: 0 }
    }
    fn start(&mut self, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        if !gm.win.open {
            cx.error("GEM: create window first!");
            return;
        }
        gm.rendering = true;
        gm.owner = Some(self.id);
        gm.last_frame_time = cx.w.time;
        cx.clock(0, 0.0);
    }
    fn stop(&mut self, cx: &mut Cx) {
        cx.w.gem.rendering = false;
        cx.unclock(0);
    }
    fn frame(&mut self, cx: &mut Cx) {
        let now = cx.w.time;
        cx.w.gem.begin_frame(now);
        for h in cx.w.gem.heads_in_order(false) {
            cx.out.push(Out::Deliver(h, 0, Msg::new(sym("__gemrender"), vec![])));
        }
        self.phase = 1;
        cx.repeat();
    }
}

impl Obj for GemWin {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        let a = &m.args;
        match &*m.sel {
            "float" => {
                if f(m, 0) != 0.0 {
                    self.start(cx)
                } else {
                    self.stop(cx)
                }
            }
            "bang" | "render" => {
                if gm.win.open {
                    if !gm.in_frame {
                        self.frame(cx);
                    }
                } else {
                    cx.error("gemwin: no window");
                }
            }
            "create" => {
                if gm.win.open {
                    cx.error("GEM: window already made");
                } else {
                    gm.win.open = true;
                    gm.real = (gm.win.w, gm.win.h);
                    gm.win_changed();
                }
            }
            "destroy" => {
                self.stop(cx);
                let gm = &mut cx.w.gem;
                gm.win.open = false;
                gm.win_changed();
            }
            // rpd: show the frames in a pane of the patch editor (1) or a window (0)
            "dock" => {
                let on = if m.args.is_empty() { !gm.win.dock } else { f(m, 0) != 0.0 };
                if on != gm.win.dock {
                    gm.win.dock = on;
                    gm.win_changed();
                }
            }
            "dimen" => {
                gm.win.w = f(m, 0) as i32;
                gm.win.h = f(m, 1) as i32;
                if !gm.win.open {
                    gm.real = (gm.win.w, gm.win.h);
                }
                gm.win_changed();
            }
            "offset" => {
                gm.win.x = f(m, 0) as i32;
                gm.win.y = f(m, 1) as i32;
                gm.win_changed();
            }
            "title" => {
                gm.win.title = a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ");
                gm.win_changed();
            }
            "border" => {
                gm.win.border = f(m, 0) != 0.0;
                gm.win_changed();
            }
            "fullscreen" => {
                gm.win.fullscreen = f(m, 0) != 0.0;
                gm.win_changed();
            }
            "cursor" => {
                gm.win.cursor = f(m, 0) != 0.0;
                gm.win_changed();
            }
            "topmost" => {
                gm.win.topmost = f(m, 0) != 0.0;
                gm.win_changed();
            }
            "FSAA" => {
                gm.win.fsaa = f(m, 0) as i32;
                gm.win_changed();
            }
            "color" => match a.len() {
                3 | 4 => gm.clear = [f(m, 0), f(m, 1), f(m, 2), if a.len() == 4 { f(m, 3) } else { 0.0 }],
                _ => cx.error("\"color\" expects 3 or 4 values"),
            },
            "clearmask" => gm.clear_mask = f(m, 0) as u32,
            "perspec" => {
                if a.len() != 6 {
                    cx.error("perspec message needs 6 arguments");
                } else {
                    for i in 0..6 {
                        gm.perspect[i] = f(m, i) as f64;
                    }
                }
            }
            "view" => {
                let mut l = [0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
                match a.len() {
                    3 | 6 | 9 => {
                        for i in 0..a.len() {
                            l[i] = f(m, i) as f64;
                        }
                        gm.lookat = l;
                    }
                    4 => {
                        // eye x y z and the rotation angle about y
                        let (x, y, z, r) = (f(m, 0) as f64, f(m, 1) as f64, f(m, 2) as f64, (f(m, 3) as f64).to_radians());
                        gm.lookat = [x, y, z, x + r.sin(), y, z - r.cos(), 0.0, 1.0, 0.0];
                    }
                    _ => cx.error("\"view\" expects 3, 4, 6 or 9 values"),
                }
            }
            "lighting" => gm.lighting = f(m, 0) != 0.0,
            "ambient" => gm.ambient = [f(m, 0), f(m, 1), f(m, 2), if a.len() > 3 { f(m, 3) } else { 1.0 }],
            "specular" => gm.specular = [f(m, 0), f(m, 1), f(m, 2), if a.len() > 3 { f(m, 3) } else { 1.0 }],
            "shininess" => gm.shininess = f(m, 0),
            "frame" => {
                let r = f(m, 0);
                gm.fps = if r < 0.0 { 20.0 } else { r };
            }
            "fps" => {
                let v = gm.real_fps;
                cx.outf(0, v);
            }
            "buffer" => gm.buffer = f(m, 0) as i32,
            "reset" => {
                let keep_open = gm.win.open;
                let d = GemWorld::default();
                gm.perspect = d.perspect;
                gm.lookat = d.lookat;
                gm.clear = d.clear;
                gm.lighting = false;
                gm.fps = d.fps;
                let _ = keep_open;
            }
            "print" => {
                let s = format!("gemwin: window {}x{}{}, {} fps, rendering {}", gm.win.w, gm.win.h, if gm.win.open { "" } else { " (closed)" }, gm.fps, if gm.rendering { "on" } else { "off" });
                cx.post(&s);
            }
            "__gemev" => {
                if a.first().map(|x| x.to_string()).as_deref() == Some("close") && cx.w.gem.owner == Some(self.id) {
                    self.stop(cx);
                    let gm = &mut cx.w.gem;
                    gm.win.open = false;
                    gm.win_changed();
                }
            }
            // accepted, nothing to do here
            "menubar" | "secondscreen" | "blur" | "fog" | "fogcolor" | "fogmode" | "stereo" | "stereoSep" | "stereoFoc" | "stereosep" | "stereofoc" | "stereoLine" | "stereoline" | "profile" | "createStereo" | "createstereo" | "context" => {}
            _ => cx.error(&format!("gemwin: no method for '{}'", m.sel)),
        }
    }
    fn clock(&mut self, _tag: u32, cx: &mut Cx) {
        if !cx.w.gem.rendering || cx.w.gem.owner != Some(self.id) || cx.w.gem.in_frame {
            return;
        }
        self.frame(cx);
    }
    fn resume(&mut self, cx: &mut Cx) {
        match self.phase {
            1 => {
                cx.w.gem.begin_osd();
                for h in cx.w.gem.heads_in_order(true) {
                    cx.out.push(Out::Deliver(h, 0, Msg::new(sym("__gemrender"), vec![])));
                }
                self.phase = 2;
                cx.repeat();
            }
            2 => {
                self.phase = 0;
                cx.w.gem.end_frame();
                let gm = &cx.w.gem;
                if gm.rendering && gm.owner == Some(self.id) && gm.fps > 0.0 {
                    let d = 1000.0 / gm.fps as f64;
                    cx.clock(0, d);
                }
            }
            _ => {}
        }
    }
    /// Deleting [gemwin] (or closing its patch) destroys the window, as Gem's destructor does.
    fn free(&mut self, w: &mut World) {
        if w.gem.owner == Some(self.id) {
            w.gem.rendering = false;
        }
        w.gem.remove(self.id);
        if w.gem.win.open {
            w.gem.win.open = false;
            w.gem.win_changed();
        }
    }
}

pub struct GemHead {
    on: bool,
    prio: f32,
    id: ObjId,
    start: usize,
}

impl Obj for GemHead {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "__gemrender" => {
                if !self.on {
                    return;
                }
                let gm = &mut cx.w.gem;
                self.start = gm.ops.len();
                gm.chain_start = self.start;
                gm.op(Op::Color([1.0; 4]));
                gm.op(Op::Material(FRONT_AND_BACK, AMBIENT, [0.2, 0.2, 0.2, 1.0]));
                gm.op(Op::Material(FRONT_AND_BACK, DIFFUSE, [0.8, 0.8, 0.8, 1.0]));
                gm.op(Op::Material(FRONT_AND_BACK, EMISSION, [0.0, 0.0, 0.0, 1.0]));
                gm.op(Op::Material(FRONT_AND_BACK, SPECULAR, [0.0, 0.0, 0.0, 1.0]));
                gm.op(Op::Material(FRONT_AND_BACK, SHININESS, [0.0; 4]));
                let tick = gm.state.tick;
                gm.state = GState { lighting: gm.lighting, tick, ..Default::default() };
                for mode in [TEXTURE, PROJECTION, MODELVIEW] {
                    gm.mode(mode);
                    gm.op(Op::Push);
                }
                cx.out(0, gemlist());
                cx.repeat();
            }
            "float" => self.on = f(m, 0) != 0.0,
            "set" => {
                let p = f(m, 0);
                self.prio = if p == 0.0 { 50.0 } else { p };
                cx.w.gem.add_head(self.id, self.prio);
            }
            "bang" => {
                // render this chain once, now (into the frame being drawn, if any)
                if cx.w.gem.in_frame {
                    cx.out(0, gemlist());
                }
            }
            "context" => {}
            _ => cx.error(&format!("gemhead: no method for '{}'", m.sel)),
        }
    }
    fn resume(&mut self, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        // a gemhead's viewer: the whole chain
        gm.chain_start = self.start;
        gm.mark(self.id, false, self.start);
        for mode in [TEXTURE, PROJECTION, MODELVIEW] {
            gm.mode(mode);
            gm.op(Op::Pop);
        }
    }
    fn free(&mut self, w: &mut World) {
        w.gem.remove(self.id);
    }
}

struct GemList;
impl Node for GemList {
    fn inlets(&self) -> usize {
        2
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        match (inlet, &*m.sel) {
            (1, "gemlist") => true,
            (0, "bang") => {
                if cx.w.gem.in_frame {
                    cx.out(0, gemlist());
                }
                true
            }
            _ => false,
        }
    }
}

struct GlDefine {
    v: u32,
}
impl Obj for GlDefine {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        match &*m.sel {
            "bang" => {}
            "symbol" => match m.arg_s(0).and_then(|s| gl_const(&s)) {
                Some(v) => self.v = v,
                None => {
                    cx.error(&format!("GLdefine: unknown GL constant '{}'", m.arg_s(0).as_deref().unwrap_or("")));
                    return;
                }
            },
            s => match gl_const(s) {
                Some(v) => self.v = v,
                None => {
                    cx.error(&format!("GLdefine: unknown GL constant '{}'", s));
                    return;
                }
            },
        }
        cx.outf(0, self.v as f32);
    }
}

// ------------------------------------------------------------------ manipulators

struct Separator {
    act: [bool; 3],
    saved: Option<GState>,
}
impl Node for Separator {
    fn render(&mut self, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        let modes = [MODELVIEW, TEXTURE, PROJECTION];
        for (k, &on) in self.act.iter().enumerate().rev() {
            if on {
                gm.mode(modes[k]);
                gm.op(Op::Push);
            }
        }
        gm.mode(MODELVIEW);
        self.saved = Some(gm.state.clone());
    }
    fn post(&mut self, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        let modes = [MODELVIEW, TEXTURE, PROJECTION];
        for (k, &on) in self.act.iter().enumerate().rev() {
            if on {
                gm.mode(modes[k]);
                gm.op(Op::Pop);
            }
        }
        gm.mode(MODELVIEW);
        if let Some(s) = self.saved.take() {
            let tick = gm.state.tick;
            let units = gm.state.tex_units;
            gm.state = GState { tick, tex_units: units, ..s };
        }
    }
}

#[derive(Clone, Copy)]
enum XyzKind {
    Translate,
    Rotate,
    Scale,
}
struct Xyz {
    v: [f32; 3],
    k: XyzKind,
}
impl Node for Xyz {
    fn inlets(&self) -> usize {
        4
    }
    fn render(&mut self, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        let v = self.v;
        match self.k {
            XyzKind::Translate => gm.op(Op::Translate(v)),
            XyzKind::Scale => gm.op(Op::Scale(v)),
            XyzKind::Rotate => {
                gm.op(Op::Rotate([v[0], 1.0, 0.0, 0.0]));
                gm.op(Op::Rotate([v[1], 0.0, 1.0, 0.0]));
                gm.op(Op::Rotate([v[2], 0.0, 0.0, 1.0]));
            }
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) -> bool {
        if (1..=3).contains(&inlet) && (m.is("float") || m.is("list")) {
            self.v[inlet - 1] = f(m, 0);
            return true;
        }
        false
    }
}

#[derive(Clone, Copy)]
enum VecKind {
    Translate,
    Rotate,
    Scale,
}
struct VecObj {
    amount: f32,
    v: [f32; 3],
    k: VecKind,
}
fn vec_obj(name: &'static str, a: &[Atom], cx: &mut NewCx, k: VecKind) -> Result<Box<dyn Obj>, String> {
    let (amount, v) = match (a.len(), k) {
        (4, _) => (fl(a, 0), [fl(a, 1), fl(a, 2), fl(a, 3)]),
        (3, VecKind::Scale) => (1.0, [fl(a, 0), fl(a, 1), fl(a, 2)]),
        (3, _) => (0.0, [fl(a, 0), fl(a, 1), fl(a, 2)]),
        (1, VecKind::Scale) => (fl(a, 0), [1.0; 3]),
        (0, VecKind::Scale) => (0.0, [1.0; 3]),
        (0, _) => (0.0, [1.0, 0.0, 0.0]),
        (_, VecKind::Scale) => return Err("needs 0, 1, 3, or 4 arguments".into()),
        _ => return Err("needs 0, 3, or 4 arguments".into()),
    };
    g(name, cx, VecObj { amount, v, k })
}
impl Node for VecObj {
    fn inlets(&self) -> usize {
        3
    }
    fn render(&mut self, cx: &mut Cx) {
        let (d, v) = (self.amount, self.v);
        let gm = &mut cx.w.gem;
        match self.k {
            VecKind::Translate => gm.op(Op::Translate([v[0] * d, v[1] * d, v[2] * d])),
            VecKind::Scale => gm.op(Op::Scale([v[0] * d, v[1] * d, v[2] * d])),
            VecKind::Rotate => gm.op(Op::Rotate([d, v[0], v[1], v[2]])),
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) -> bool {
        match inlet {
            1 if m.is("float") || m.is("list") => self.amount = f(m, 0),
            2 if m.is("list") || m.is("float") => self.v = [f(m, 0), f(m, 1), f(m, 2)],
            _ => return false,
        }
        true
    }
}

struct ColorObj {
    c: [f32; 4],
    rgb: bool,
}
impl Node for ColorObj {
    fn inlets(&self) -> usize {
        if self.rgb {
            5
        } else {
            2
        }
    }
    fn render(&mut self, cx: &mut Cx) {
        cx.w.gem.op(Op::Color(self.c));
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        if self.rgb {
            if (1..=4).contains(&inlet) && (m.is("float") || m.is("list")) {
                self.c[inlet - 1] = f(m, 0);
                return true;
            }
            return false;
        }
        if inlet != 1 || !(m.is("list") || m.is("float")) {
            return false;
        }
        match m.args.len() {
            4 => self.c = [f(m, 0), f(m, 1), f(m, 2), f(m, 3)],
            3 => self.c = [f(m, 0), f(m, 1), f(m, 2), 1.0],
            1 => {
                let a = f(m, 0);
                self.c = [a, a, a, 1.0];
            }
            _ => cx.error("color: need 3 or 4 arguments"),
        }
        true
    }
}

fn alpha_fn(k: i32) -> u32 {
    match k {
        1 => 1,
        2 => 0,
        3 => 0x0300,
        4 => 0x0301,
        5 => 0x0306,
        6 => 0x0307,
        7 => 0x0302,
        8 => 0x0303,
        9 => 0x0304,
        10 => 0x0305,
        11 => 0x8001,
        12 => 0x8002,
        13 => 0x8003,
        14 => 0x8004,
        15 => 0x0308,
        16 => 0x88F9,
        17 => 0x88FA,
        18 => 0x8589,
        19 => 0x88FB,
        _ => ONE_MINUS_SRC_ALPHA,
    }
}

struct Alpha {
    on: bool,
    test: bool,
    depth: bool,
    func: u32,
}
impl Node for Alpha {
    fn inlets(&self) -> usize {
        2
    }
    fn render(&mut self, cx: &mut Cx) {
        if !self.on {
            return;
        }
        let gm = &mut cx.w.gem;
        gm.op(Op::Enable(BLEND));
        gm.op(Op::BlendFunc(SRC_ALPHA, self.func));
        if !self.depth {
            gm.op(Op::DepthMask(false));
        }
        if self.test {
            gm.op(Op::Enable(ALPHA_TEST));
            gm.op(Op::AlphaFunc(GREATER, 0.0));
        }
    }
    fn post(&mut self, cx: &mut Cx) {
        if !self.on {
            return;
        }
        let gm = &mut cx.w.gem;
        gm.op(Op::Disable(BLEND));
        if !self.depth {
            gm.op(Op::DepthMask(true));
        }
        if self.test {
            gm.op(Op::Disable(ALPHA_TEST));
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) -> bool {
        match (inlet, &*m.sel) {
            (0, "float") => self.on = f(m, 0) != 0.0,
            (0, "test") => self.test = f(m, 0) != 0.0,
            (0, "auto") => self.depth = f(m, 0) != 0.0,
            (0, "function") | (1, "float") => self.func = alpha_fn(f(m, 0) as i32),
            _ => return false,
        }
        true
    }
}

struct AccumRotate(Mat4);
impl Node for AccumRotate {
    fn inlets(&self) -> usize {
        4
    }
    fn render(&mut self, cx: &mut Cx) {
        cx.w.gem.op(Op::Mult(self.0.flat()));
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) -> bool {
        match (inlet, &*m.sel) {
            (1, "float") => self.0.rotate_x(f(m, 0)),
            (2, "float") => self.0.rotate_y(f(m, 0)),
            (3, "float") => self.0.rotate_z(f(m, 0)),
            (0, "reset") => self.0 = Mat4::identity(),
            _ => return false,
        }
        true
    }
}

struct Ortho {
    on: bool,
    compat: bool,
}
impl Node for Ortho {
    fn render(&mut self, cx: &mut Cx) {
        if !self.on {
            return;
        }
        let gm = &mut cx.w.gem;
        let (w, h) = gm.real;
        let a = if self.compat || h == 0 { 1.0 } else { w as f64 / h as f64 };
        gm.op(Op::PushViewport);
        gm.op(Op::Viewport([0, 0, w, h]));
        gm.mode(PROJECTION);
        gm.op(Op::Push);
        gm.op(Op::Identity);
        gm.op(Op::Ortho([-4.0 * a, 4.0 * a, -4.0, 4.0, 0.1, 100.0]));
        gm.mode(MODELVIEW);
    }
    fn post(&mut self, cx: &mut Cx) {
        if !self.on {
            return;
        }
        let gm = &mut cx.w.gem;
        gm.mode(PROJECTION);
        gm.op(Op::Pop);
        gm.mode(MODELVIEW);
        gm.op(Op::PopViewport);
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) -> bool {
        match (inlet, &*m.sel) {
            (0, "float") => self.on = f(m, 0) != 0.0,
            (0, "compat") => self.compat = f(m, 0) != 0.0,
            _ => return false,
        }
        true
    }
}

struct Depth(bool);
impl Node for Depth {
    fn render(&mut self, cx: &mut Cx) {
        cx.w.gem.op(if self.0 { Op::Disable(DEPTH_TEST) } else { Op::Enable(DEPTH_TEST) });
    }
    fn post(&mut self, cx: &mut Cx) {
        if self.0 {
            cx.w.gem.op(Op::Enable(DEPTH_TEST));
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) -> bool {
        if inlet == 0 && m.is("float") {
            self.0 = f(m, 0) != 0.0;
            return true;
        }
        false
    }
}

// ------------------------------------------------------------------ shapes

fn draw_type(name: &str) -> Option<u32> {
    Some(match name.to_ascii_lowercase().as_str() {
        "default" => DEFAULT_GEM,
        "point" | "points" => POINTS,
        "line" | "lineloop" => LINE_LOOP,
        "lines" => LINES,
        "linestrip" => LINE_STRIP,
        "linesadj" => 0x000A,
        "linestripadj" => 0x000B,
        "tri" | "triangle" => TRIANGLES,
        "tristrip" | "strip" => TRIANGLE_STRIP,
        "trifan" => TRIANGLE_FAN,
        "triadj" => 0x000C,
        "tristripadj" => 0x000D,
        "quad" | "quads" => QUADS,
        "quadstrip" => QUAD_STRIP,
        "fill" => POLYGON,
        "patch" | "patches" => 0x000E,
        _ => return None,
    })
}

/// GemShape's settings.
struct Shape {
    size: f32,
    width: f32,
    draw: u32,
    blend: bool,
}
impl Shape {
    fn new(size: f32) -> Shape {
        Shape { size: if size == 0.0 { 1.0 } else { size }, width: 1.0, draw: DEFAULT_GEM, blend: false }
    }
    fn is_line(&self) -> bool {
        matches!(self.draw, LINE_LOOP | LINE_STRIP | LINES)
    }
    fn pre(&self, gm: &mut GemWorld) {
        if self.is_line() {
            gm.op(Op::LineWidth(self.width));
        }
        if self.blend {
            gm.op(Op::Enable(POLYGON_SMOOTH));
            gm.op(Op::Enable(BLEND));
            gm.op(Op::BlendFunc(SRC_ALPHA, ONE));
        }
    }
    fn post(&self, gm: &mut GemWorld) {
        if self.blend {
            gm.op(Op::Disable(POLYGON_SMOOTH));
            gm.op(Op::Disable(BLEND));
        }
        if self.is_line() {
            gm.op(Op::LineWidth(1.0));
        }
    }
    fn msg(&mut self, m: &Msg, cx: &mut Cx) -> bool {
        match &*m.sel {
            "width" | "linewidth" => self.width = f(m, 0).max(0.0),
            "draw" => {
                let name = m.args.first().map(|a| a.to_string()).unwrap_or_default();
                match draw_type(&name) {
                    Some(d) => self.draw = d,
                    None => cx.error(&format!("unknown draw style '{}'", name)),
                }
            }
            "blend" => self.blend = f(m, 0) > 0.0,
            _ => return false,
        }
        true
    }
}

enum ShapeKind {
    Square,
    Circle,
    Triangle,
    Cube,
    Sphere { slices: usize },
    Rectangle { h: f32 },
    /// polygon / curve (Some(resolution))
    Polygon { verts: Vec<[f32; 3]>, inputs: usize, curve: Option<usize> },
}

struct ShapeObj {
    s: Shape,
    k: ShapeKind,
    size_inlet: bool,
}

fn shape(name: &'static str, a: &[Atom], cx: &mut NewCx, k: ShapeKind) -> Result<Box<dyn Obj>, String> {
    g(name, cx, ShapeObj { s: Shape::new(fl(a, 0)), k, size_inlet: true })
}

impl Node for ShapeObj {
    fn inlets(&self) -> usize {
        match &self.k {
            ShapeKind::Rectangle { .. } => 3,
            ShapeKind::Polygon { inputs, .. } => 1 + inputs,
            ShapeKind::Sphere { .. } => 3,
            _ => 1 + self.size_inlet as usize,
        }
    }
    fn render(&mut self, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        self.s.pre(gm);
        let s = self.s.size;
        let tex = gm.state.tex_type != 0;
        let coords = gm.state.coords.clone().filter(|c| !c.is_empty());
        let dt = |d: u32, def: u32| if d == DEFAULT_GEM { def } else { d };
        match &mut self.k {
            ShapeKind::Square => {
                let d = dt(self.s.draw, QUADS);
                gm.n(0.0, 0.0, 1.0);
                if d == LINE_LOOP {
                    gm.op(Op::LineWidth(self.s.width));
                }
                gm.begin(d);
                gm.set_vertex(-s, -s, 0.0, 0.0, 0.0, 0);
                gm.set_vertex(s, -s, 0.0, 1.0, 0.0, 1);
                gm.set_vertex(s, s, 0.0, 1.0, 1.0, 2);
                gm.set_vertex(-s, s, 0.0, 0.0, 1.0, 3);
                gm.end();
            }
            ShapeKind::Rectangle { h } => {
                let (w, h) = (s, *h);
                gm.n(0.0, 0.0, 1.0);
                gm.begin(dt(self.s.draw, QUADS));
                if tex && coords.is_some() {
                    gm.set_vertex(-w, -h, 0.0, 0.0, 0.0, 0);
                    gm.set_vertex(w, -h, 0.0, 1.0, 0.0, 1);
                    gm.set_vertex(w, h, 0.0, 1.0, 1.0, 2);
                    gm.set_vertex(-w, h, 0.0, 0.0, 1.0, 3);
                } else {
                    for (x, y, tx, ty) in [(-w, -h, 0.0, 0.0), (w, -h, 1.0, 0.0), (w, h, 1.0, 1.0), (-w, h, 0.0, 1.0)] {
                        gm.t(tx, ty);
                        gm.v(x, y, 0.0);
                    }
                }
                gm.end();
            }
            ShapeKind::Circle => {
                const N: usize = 100;
                gm.n(0.0, 0.0, 1.0);
                gm.op(Op::LineWidth(self.s.width));
                gm.begin(dt(self.s.draw, POLYGON));
                let (mut x0, mut x1, mut y0, mut y1) = (0.0, 1.0, 0.0, 1.0);
                if let Some(c) = &coords {
                    if c.len() >= 3 {
                        x0 = c[0][0];
                        x1 = c[1][0];
                        y0 = c[2][1];
                        y1 = c[1][1];
                    }
                }
                for k in 0..N {
                    let a = std::f32::consts::TAU * k as f32 / N as f32;
                    let (cs, sn) = (a.cos(), a.sin());
                    if tex {
                        gm.t((x1 - x0) * (cs + 1.0) / 2.0 + x0, (y0 - y1) * (sn + 1.0) / 2.0 + y1);
                    }
                    gm.v(cs * s, sn * s, 0.0);
                }
                gm.end();
                gm.op(Op::LineWidth(1.0));
            }
            ShapeKind::Triangle => {
                let d = dt(self.s.draw, TRIANGLES);
                gm.n(0.0, 0.0, 1.0);
                if d == LINE_LOOP {
                    gm.op(Op::LineWidth(self.s.width));
                }
                gm.begin(d);
                match (&coords, tex) {
                    (Some(c), true) => {
                        let n = c.len();
                        let pts = [(-s, -s), (s, -s), (0.0, s)];
                        for (k, (x, y)) in pts.into_iter().enumerate() {
                            let cc = c[if n > k { k } else { n - 1 }.min(n - 1)];
                            gm.t(cc[0], cc[1]);
                            gm.v(x, y, 0.0);
                        }
                    }
                    _ => {
                        for (x, y, tx, ty) in [(-s, -s, 0.0, 0.0), (s, -s, 1.0, 0.0), (0.0, s, 0.5, 1.0)] {
                            gm.t(tx, ty);
                            gm.v(x, y, 0.0);
                        }
                    }
                }
                gm.end();
                if d == LINE_LOOP {
                    gm.op(Op::LineWidth(1.0));
                }
            }
            ShapeKind::Cube => {
                const N: [[f32; 3]; 6] = [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]];
                const V: [[f32; 3]; 8] = [[-1.0, -1.0, 1.0], [1.0, -1.0, 1.0], [1.0, 1.0, 1.0], [-1.0, 1.0, 1.0], [1.0, -1.0, -1.0], [-1.0, -1.0, -1.0], [-1.0, 1.0, -1.0], [1.0, 1.0, -1.0]];
                const F: [[usize; 4]; 6] = [[0, 1, 2, 3], [1, 4, 7, 2], [4, 5, 6, 7], [5, 0, 3, 6], [3, 2, 7, 6], [1, 0, 5, 4]];
                let d = dt(self.s.draw, QUADS);
                if d == LINE_LOOP {
                    for face in F {
                        gm.begin(d);
                        gm.n(0.0, 0.0, 1.0);
                        for &k in &face {
                            gm.v(V[k][0] * s, V[k][1] * s, V[k][2] * s);
                        }
                        gm.end();
                    }
                    gm.op(Op::LineWidth(1.0));
                } else {
                    gm.begin(d);
                    for (i, face) in F.iter().enumerate() {
                        gm.n(N[i][0], N[i][1], N[i][2]);
                        for (j, &k) in face.iter().enumerate() {
                            let (tx, ty) = match (&coords, tex) {
                                (Some(c), true) => (c[j.min(c.len() - 1)][0], c[j.min(c.len() - 1)][1]),
                                _ => [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)][j],
                            };
                            gm.t(tx, ty);
                            gm.v(V[k][0] * s, V[k][1] * s, V[k][2] * s);
                        }
                    }
                    gm.end();
                }
            }
            ShapeKind::Sphere { slices } => {
                let sl = if *slices > 0 { *slices } else { 10 };
                let st = sl;
                let d = dt(self.s.draw, 0xFFFE);
                sphere(gm, s, sl, st, d, tex, &coords);
            }
            ShapeKind::Polygon { verts, curve, .. } => {
                if let Some(res) = curve {
                    if !verts.is_empty() {
                        gm.n(0.0, 0.0, 1.0);
                        gm.op(Op::LineWidth(self.s.width));
                        gm.begin(dt(self.s.draw, LINE_STRIP));
                        let res = (*res).max(1);
                        for k in 0..=res {
                            let p = bezier(verts, k as f32 / res as f32);
                            gm.v(p[0], p[1], p[2]);
                        }
                        gm.end();
                        gm.op(Op::LineWidth(1.0));
                    }
                } else {
                    gm.n(0.0, 0.0, 1.0);
                    gm.begin(dt(self.s.draw, POLYGON));
                    match (&coords, tex) {
                        (Some(c), true) => {
                            for (i, v) in verts.iter().enumerate() {
                                let cc = if c.len() < i { c[c.len() - 1] } else { c[i.min(c.len() - 1)] };
                                gm.t(cc[0], cc[1]);
                                gm.v(v[0], v[1], v[2]);
                            }
                        }
                        _ => {
                            let mut mx = [0f32; 2];
                            if tex {
                                for v in verts.iter() {
                                    mx[0] = mx[0].max(v[0].abs());
                                    mx[1] = mx[1].max(v[1].abs());
                                }
                            }
                            for v in verts.iter() {
                                if tex {
                                    gm.t(v[0] / mx[0], v[1] / mx[1]);
                                }
                                gm.v(v[0], v[1], v[2]);
                            }
                        }
                    }
                    gm.end();
                }
            }
        }
        self.s.post(gm);
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        if inlet == 0 {
            if self.s.msg(m, cx) {
                return true;
            }
            match (&mut self.k, &*m.sel) {
                (ShapeKind::Polygon { verts, .. }, "vertex") => {
                    let i = f(m, 0) as usize;
                    if i < verts.len() {
                        verts[i] = [f(m, 1), f(m, 2), f(m, 3)];
                    } else {
                        cx.error(&format!("cannot set vertex#{} of {}", i, verts.len()));
                    }
                    return true;
                }
                (ShapeKind::Polygon { verts, inputs, .. }, "list") => {
                    let n = m.args.len();
                    if *inputs == 0 {
                        if n % 3 != 0 {
                            cx.error("list must contain 3 elements for each vertex!");
                            return true;
                        }
                        *verts = vec![[0.0; 3]; n / 3];
                    }
                    if verts.len() * 3 == n {
                        for (i, v) in verts.iter_mut().enumerate() {
                            *v = [f(m, i * 3), f(m, i * 3 + 1), f(m, i * 3 + 2)];
                        }
                    } else {
                        cx.error(&format!("vertex-list must have exactly {} numbers", verts.len() * 3));
                    }
                    return true;
                }
                (ShapeKind::Polygon { curve: Some(r), .. }, "res") => {
                    *r = (f(m, 0) as i64).max(1) as usize;
                    return true;
                }
                (ShapeKind::Sphere { slices }, "numslices") => {
                    *slices = f(m, 0).max(0.0) as usize;
                    return true;
                }
                _ => return false,
            }
        }
        let num = m.is("float") || m.is("list");
        match &mut self.k {
            ShapeKind::Rectangle { h } if num => {
                if inlet == 1 {
                    self.s.size = f(m, 0);
                } else {
                    *h = f(m, 0);
                }
                true
            }
            ShapeKind::Polygon { verts, .. } if num => {
                if let Some(v) = verts.get_mut(inlet - 1) {
                    *v = [f(m, 0), f(m, 1), f(m, 2)];
                }
                true
            }
            ShapeKind::Sphere { slices } if num && inlet == 2 => {
                *slices = f(m, 0).max(0.0) as usize;
                true
            }
            _ if num && inlet == 1 => {
                self.s.size = f(m, 0);
                true
            }
            _ => false,
        }
    }
}

/// glMap1f / glEvalCoord1f: a Bezier curve with the vertices as control points.
fn bezier(p: &[[f32; 3]], t: f32) -> [f32; 3] {
    let mut q: Vec<[f32; 3]> = p.to_vec();
    let n = q.len();
    for r in 1..n {
        for i in 0..n - r {
            for k in 0..3 {
                q[i][k] = q[i][k] * (1.0 - t) + q[i + 1][k] * t;
            }
        }
    }
    q[0]
}

/// Gem's [sphere]: Gem's own GLU-style sphere (GLU_INSIDE orientation for the z sign).
fn sphere(gm: &mut GemWorld, r: f32, slices: usize, stacks: usize, draw: u32, tex: bool, coords: &Option<Vec<[f32; 2]>>) {
    use std::f32::consts::PI;
    let nsign = -1.0f32;
    let drho = PI / stacks as f32;
    let dtheta = 2.0 * PI / slices as f32;
    let (xs, ys) = match coords {
        Some(c) if tex && c.len() >= 3 => (c[1][0], c[2][1]),
        _ => (1.0, 1.0),
    };
    let pt = |rho: f32, j: usize| -> [f32; 3] {
        let theta = if j == slices { 0.0 } else { j as f32 * dtheta };
        [-theta.sin() * rho.sin(), theta.cos() * rho.sin(), nsign * rho.cos()]
    };
    let put = |gm: &mut GemWorld, v: [f32; 3], s: f32, t: f32| {
        gm.n(v[0] * nsign, v[1] * nsign, v[2] * nsign);
        if tex {
            gm.t(s * xs, t * ys);
        }
        gm.v(v[0] * r, v[1] * r, v[2] * r);
    };
    let fill = draw == 0xFFFE;
    if !tex {
        gm.begin(if fill { TRIANGLE_FAN } else { draw });
        put(gm, [0.0, 0.0, nsign], 0.0, 0.0);
        for j in 0..=slices {
            put(gm, pt(drho, j), 0.0, 0.0);
        }
        gm.end();
    }
    let (imin, imax) = if tex { (0, stacks) } else { (1, stacks - 1) };
    let ds = 1.0 / slices as f32;
    let dt = 1.0 / stacks as f32;
    let mut t = 1.0 - imin as f32 * dt;
    for i in imin..imax {
        let rho = i as f32 * drho;
        gm.begin(if fill { QUAD_STRIP } else { draw });
        let mut s = 0.0;
        for j in 0..=slices {
            put(gm, pt(rho, j), s, t);
            put(gm, pt(rho + drho, j), s, t - dt);
            s += ds;
        }
        gm.end();
        t -= dt;
    }
    if !tex {
        gm.begin(if fill { TRIANGLE_FAN } else { draw });
        put(gm, [0.0, 0.0, -nsign], 0.0, 0.0);
        let rho = PI - drho;
        for j in (0..=slices).rev() {
            put(gm, pt(rho, j), 0.0, 0.0);
        }
        gm.end();
    }
}

struct Scope {
    s: Shape,
    len: usize,
    pos: usize,
    /// the double array: each point twice, so `pos..pos+len` is always in one piece
    buf: Vec<f32>,
    bs: usize,
}
impl Scope {
    fn set_len(&mut self, l: i64) {
        if l <= 0 {
            return;
        }
        let l = (l as usize).max(self.bs);
        self.len = l;
        self.buf.resize(2 * l * 3, 0.0);
        self.pos %= l;
    }
}
impl Node for Scope {
    fn inlets(&self) -> usize {
        4
    }
    fn sig_in(&self) -> usize {
        4
    }
    fn render(&mut self, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        self.s.pre(gm);
        let d = if self.s.draw == DEFAULT_GEM { LINE_STRIP } else { self.s.draw };
        gm.n(0.0, 0.0, 1.0);
        gm.op(Op::LineWidth(self.s.width));
        gm.begin(d);
        for k in self.pos..self.pos + self.len {
            let v = &self.buf[k * 3..k * 3 + 3];
            gm.v(v[0], v[1], v[2]);
        }
        gm.end();
        gm.op(Op::LineWidth(1.0));
        self.s.post(gm);
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        if inlet != 0 {
            return false;
        }
        if self.s.msg(m, cx) {
            return true;
        }
        match &*m.sel {
            "length" => self.set_len(f(m, 0) as i64),
            "bang" => {
                cx.post("x\ty\tz\t\tx\ty\tz");
                for i in 0..self.len {
                    let a = &self.buf[i * 3..i * 3 + 3];
                    let b = &self.buf[(i + self.len) * 3..(i + self.len) * 3 + 3];
                    cx.post(&format!("{:.6}\t{:.6}\t{:.6}\t\t{:.6}\t{:.6}\t{:.6}", a[0], a[1], a[2], b[0], b[1], b[2]));
                }
            }
            _ => return false,
        }
        true
    }
    fn perform(&mut self, ins: &[f32], n: usize) {
        if self.bs != n {
            self.bs = n;
            let l = self.len as i64;
            self.set_len(l);
        }
        let count = n.min(self.len);
        let (x, y, z) = (&ins[n..2 * n], &ins[2 * n..3 * n], &ins[3 * n..4 * n]);
        let (len, pos) = (self.len, self.pos);
        for i in 0..count {
            let k = (pos + i) % len;
            for (c, v) in [x[i], y[i], z[i]].into_iter().enumerate() {
                self.buf[k * 3 + c] = v;
                self.buf[(k + len) * 3 + c] = v;
            }
        }
        self.pos = (pos + count) % len;
    }
}

// ------------------------------------------------------------------ pixes

struct PixImage {
    pix: Option<Arc<Pix>>,
    loading: Option<std::sync::mpsc::Receiver<Result<Pix, String>>>,
    dir: PathBuf,
    paths: Vec<PathBuf>,
}
impl PixImage {
    fn open(&mut self, name: &str, err: &mut dyn FnMut(&str)) {
        let Some(p) = find_file(name, &self.dir, &self.paths) else {
            err(&format!("pix_image: unable to find file '{}'", name));
            return;
        };
        if crate::engine::bg_load() {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(media::load_image(&p));
            });
            self.loading = Some(rx);
        } else {
            match media::load_image(&p) {
                Ok(px) => self.pix = Some(Arc::new(px)),
                Err(e) => err(&format!("pix_image: {}: {}", p.display(), e)),
            }
        }
    }
}
impl Node for PixImage {
    fn is_pix(&self) -> bool {
        true
    }
    fn render(&mut self, cx: &mut Cx) {
        if let Some(p) = &self.pix {
            cx.w.gem.state.pix = Some(p.clone());
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        match (inlet, &*m.sel) {
            (0, "open") => {
                let name = m.args.first().map(|a| a.to_string()).unwrap_or_default();
                let mut errs = vec![];
                self.open(&name, &mut |e| errs.push(e.to_string()));
                for e in errs {
                    cx.error(&e);
                }
            }
            (0, "thread") | (0, "set") => {}
            _ => return false,
        }
        true
    }
    fn wants_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, cx: &mut Cx) {
        let Some(rx) = &self.loading else { return };
        match rx.try_recv() {
            Ok(Ok(p)) => {
                self.pix = Some(Arc::new(p));
                self.loading = None;
            }
            Ok(Err(e)) => {
                cx.error(&format!("pix_image: {}", e));
                self.loading = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.loading = None,
            Err(_) => {}
        }
    }
}

fn pow2(n: usize) -> usize {
    let mut p = 1;
    while p < n {
        p <<= 1;
    }
    p
}

/// Gem's setTexCoords.
fn tex_coords(xr: f32, yr: f32, upsidedown: bool) -> Vec<[f32; 2]> {
    if !upsidedown {
        vec![[0.0, 0.0], [xr, 0.0], [xr, yr], [0.0, yr]]
    } else {
        vec![[0.0, yr], [xr, yr], [xr, 0.0], [0.0, 0.0]]
    }
}

struct PixTexture {
    slot: u32,
    on: bool,
    min: u32,
    mag: u32,
    mipmap: bool,
    wrap: u32,
    env: u32,
    unit: u32,
    ext: Option<(u32, f32, f32, bool)>,
    old: Option<(Option<Vec<[f32; 2]>>, i32)>,
    did: bool,
}
impl PixTexture {
    fn new(slot: u32) -> PixTexture {
        PixTexture { slot, on: true, min: LINEAR, mag: LINEAR, mipmap: false, wrap: REPEAT, env: MODULATE, unit: 0, ext: None, old: None, did: false }
    }
}
impl Node for PixTexture {
    fn inlets(&self) -> usize {
        2
    }
    fn outlets(&self) -> usize {
        2
    }
    fn render(&mut self, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        self.did = false;
        self.old = Some((gm.state.coords.clone(), gm.state.tex_type));
        if !self.on {
            return;
        }
        let pix = gm.state.pix.clone();
        let (slot, xr, yr, up, upload) = match (&pix, self.ext) {
            (Some(p), _) => {
                let (x2, y2) = (pow2(p.w), pow2(p.h));
                (self.slot, p.w as f32 / x2 as f32, p.h as f32 / y2 as f32, p.upsidedown, Some(p.clone()))
            }
            (None, Some((id, w, h, up))) if id > 0 => (id, w, h, up, None),
            _ => return,
        };
        gm.op(Op::Tex { unit: self.unit, slot, pix: upload, min: self.min, mag: self.mag, wrap: self.wrap, env: self.env, mipmap: self.mipmap });
        gm.state.coords = Some(tex_coords(xr, yr, up));
        gm.state.tex_type = 1;
        self.did = true;
        cx.out(1, Msg::list(vec![Atom::F(slot as f32), Atom::F(xr), Atom::F(yr), Atom::F(TEXTURE_2D as f32), Atom::F(up as i32 as f32)]));
    }
    fn post(&mut self, cx: &mut Cx) {
        let gm = &mut cx.w.gem;
        if let Some((c, t)) = self.old.take() {
            gm.state.coords = c;
            gm.state.tex_type = t;
        }
        if self.did {
            gm.op(Op::TexOff { unit: self.unit });
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) -> bool {
        if inlet == 1 {
            let a = &m.args;
            if let Some(id) = a.first().and_then(|x| x.f()) {
                let w = a.get(1).and_then(|x| x.f()).unwrap_or(1.0);
                let h = a.get(2).and_then(|x| x.f()).unwrap_or(1.0);
                let up = a.get(4).and_then(|x| x.f()).map(|x| x != 0.0).unwrap_or(false);
                self.ext = Some((id as u32, w, h, up));
            }
            return true;
        }
        match &*m.sel {
            "float" => self.on = f(m, 0) != 0.0,
            "quality" => {
                let q = f(m, 0) as i32;
                self.mipmap = q == 2;
                (self.min, self.mag) = match q {
                    2 => (LINEAR_MIPMAP_LINEAR, LINEAR),
                    0 => (NEAREST, NEAREST),
                    _ => (LINEAR, LINEAR),
                };
            }
            "repeat" => self.wrap = if f(m, 0) != 0.0 { REPEAT } else { CLAMP_TO_EDGE },
            "env" => {
                let e = f(m, 0) as u32;
                self.env = match e {
                    0 => 0x1E01,
                    1 => MODULATE,
                    2 => 0x2101,
                    3 => 0x0BE2,
                    4 => 0x0104,
                    5 => 0x8570,
                    x => x,
                };
            }
            "texunit" => self.unit = f(m, 0).max(0.0) as u32,
            "rectangle" | "mode" | "client_storage" | "yuv" | "pbo" => {}
            "extTexture" => {
                if let Some(id) = m.args.first().and_then(|x| x.f()) {
                    self.ext = Some((id as u32, f(m, 1).max(0.0001), f(m, 2).max(0.0001), f(m, 4) != 0.0));
                }
            }
            _ => return false,
        }
        true
    }
}

struct PixFilm {
    film: Option<Film>,
    opening: Option<std::sync::mpsc::Receiver<Result<Film, String>>>,
    req: f32,
    auto: f32,
    dir: PathBuf,
    paths: Vec<PathBuf>,
    tex: Option<PixTexture>,
    end_pending: bool,
}
fn film_obj(name: &'static str, a: &[Atom], cx: &mut NewCx, movie: bool) -> Result<Box<dyn Obj>, String> {
    let tex = movie.then(|| PixTexture::new(cx.w.gem.new_slot()));
    let mut p = PixFilm { film: None, opening: None, req: 0.0, auto: 0.0, dir: cx.dir.to_path_buf(), paths: cx.w.paths.clone(), tex, end_pending: false };
    if let Some(Atom::S(s)) = a.first() {
        let mut errs = vec![];
        let info = p.open(s, &mut |e| errs.push(e.to_string()));
        for e in errs {
            cx.w.error(&e);
        }
        let _ = info;
    }
    g(name, cx, p)
}
impl PixFilm {
    /// Some(info) when opened now (batch runs).
    fn open(&mut self, name: &str, err: &mut dyn FnMut(&str)) -> Option<media::Info> {
        let Some(path) = find_file(name, &self.dir, &self.paths) else {
            err(&format!("pix_film: unable to open file: {}", name));
            return None;
        };
        self.film = None;
        self.req = 0.0;
        if crate::engine::bg_load() {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(Film::open(&path));
            });
            self.opening = Some(rx);
            None
        } else {
            match Film::open(&path) {
                Ok(f) => {
                    let i = f.info;
                    self.film = Some(f);
                    Some(i)
                }
                Err(e) => {
                    err(&format!("pix_film: unable to open file: {}: {}", path.display(), e));
                    None
                }
            }
        }
    }
    fn info_out(cx: &mut Cx, i: media::Info) {
        cx.out(1, Msg::list(vec![Atom::F(i.frames as f32), Atom::F(i.w as f32), Atom::F(i.h as f32), Atom::F(i.fps as f32)]));
    }
    fn change(&mut self, n: f32, cx: &mut Cx) {
        let n = if n < 0.0 {
            cx.error("selection number must be > 0");
            0.0
        } else {
            n
        };
        if let Some(fm) = &self.film {
            if n as usize >= fm.info.frames {
                cx.outb(2);
            }
        }
        self.req = n;
    }
}
impl Node for PixFilm {
    fn is_pix(&self) -> bool {
        self.tex.is_none()
    }
    fn inlets(&self) -> usize {
        2
    }
    fn outlets(&self) -> usize {
        3
    }
    fn render(&mut self, cx: &mut Cx) {
        let block = !crate::engine::bg_load();
        if let Some(fm) = &mut self.film {
            if let Some(p) = fm.frame(self.req.max(0.0) as usize, block) {
                cx.w.gem.state.pix = Some(p);
            }
        }
        if let Some(t) = &mut self.tex {
            t.render(cx);
        }
    }
    fn post(&mut self, cx: &mut Cx) {
        if let Some(t) = &mut self.tex {
            t.post(cx);
        }
        let Some(fm) = &self.film else { return };
        self.req += self.auto;
        if self.auto != 0.0 && self.req as usize >= fm.info.frames {
            cx.outb(2);
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        if inlet == 1 {
            if m.is("float") || m.is("list") {
                self.change(f(m, 0), cx);
                return true;
            }
            return false;
        }
        match &*m.sel {
            "open" => {
                let Some(name) = m.args.first().filter(|a| a.s().is_some()).map(|a| a.to_string()) else {
                    cx.error("open <filename> [<format>] [<preferred backend>]");
                    return true;
                };
                let mut errs = vec![];
                let info = self.open(&name, &mut |e| errs.push(e.to_string()));
                for e in errs {
                    cx.error(&e);
                }
                if let Some(i) = info {
                    Self::info_out(cx, i);
                }
            }
            "auto" => self.auto = f(m, 0),
            "img_num" => self.change(f(m, 0), cx),
            "bang" => {
                if let Some(fm) = &self.film {
                    let i = fm.info;
                    Self::info_out(cx, i);
                }
            }
            "colorspace" | "thread" | "backend" | "loader" | "driver" => {}
            _ => {
                if let Some(t) = &mut self.tex {
                    return t.msg(0, m, cx);
                }
                return false;
            }
        }
        true
    }
    fn wants_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, cx: &mut Cx) {
        let Some(rx) = &self.opening else { return };
        match rx.try_recv() {
            Ok(Ok(fm)) => {
                let i = fm.info;
                self.film = Some(fm);
                self.opening = None;
                Self::info_out(cx, i);
            }
            Ok(Err(e)) => {
                cx.error(&format!("pix_film: unable to open file: {}", e));
                self.opening = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.opening = None,
            Err(_) => {}
        }
        let _ = self.end_pending;
    }
}

// ------------------------------------------------------------------ shaders

struct ShaderObj {
    kind: u32,
    id: Option<u32>,
    announce: bool,
    dir: PathBuf,
    paths: Vec<PathBuf>,
    name: &'static str,
}
fn shader_obj(name: &'static str, a: &[Atom], cx: &mut NewCx, kind: u32) -> Result<Box<dyn Obj>, String> {
    let mut s = ShaderObj { kind, id: None, announce: false, dir: cx.dir.to_path_buf(), paths: cx.w.paths.clone(), name };
    if let Some(Atom::S(f)) = a.first() {
        if let Err(e) = s.open(f, &mut cx.w.gem) {
            cx.w.error(&e);
        }
    }
    g(name, cx, s)
}
impl ShaderObj {
    fn open(&mut self, name: &str, gm: &mut GemWorld) -> Result<(), String> {
        let p = find_file(name, &self.dir, &self.paths).ok_or_else(|| format!("{}: cannot find file '{}'", self.name, name))?;
        let src = std::fs::read_to_string(&p).map_err(|e| format!("{}: {}: {}", self.name, p.display(), e))?;
        self.id = Some(gm.new_shader(self.kind, src));
        self.announce = true;
        Ok(())
    }
}
impl Node for ShaderObj {
    fn outlets(&self) -> usize {
        2
    }
    fn render(&mut self, cx: &mut Cx) {
        if self.announce {
            self.announce = false;
            if let Some(id) = self.id {
                cx.outf(1, id as f32);
            }
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        match (inlet, &*m.sel) {
            (0, "open") => {
                let name = m.args.first().map(|a| a.to_string()).unwrap_or_default();
                if let Err(e) = self.open(&name, &mut cx.w.gem) {
                    cx.error(&e);
                }
            }
            (0, "print") => {
                let s = format!("{}: shader {:?}", self.name, self.id);
                cx.post(&s);
            }
            (0, "bang") => {
                if let Some(id) = self.id {
                    cx.outf(1, id as f32);
                }
            }
            _ => return false,
        }
        true
    }
}

/// Uniform declarations in GLSL source: name -> (kind, number of values).
fn parse_uniforms(src: &str, out: &mut HashMap<String, (UniKind, usize)>) {
    // drop comments
    let mut s = String::new();
    let mut it = src.chars().peekable();
    while let Some(c) = it.next() {
        if c == '/' && it.peek() == Some(&'/') {
            for c in it.by_ref() {
                if c == '\n' {
                    break;
                }
            }
            s.push('\n');
        } else if c == '/' && it.peek() == Some(&'*') {
            it.next();
            let mut prev = ' ';
            for c in it.by_ref() {
                if prev == '*' && c == '/' {
                    break;
                }
                prev = c;
            }
            s.push(' ');
        } else {
            s.push(c);
        }
    }
    for stmt in s.split(';') {
        let toks: Vec<&str> = stmt.split(|c: char| c.is_whitespace()).filter(|t| !t.is_empty()).collect();
        let Some(k) = toks.iter().position(|t| *t == "uniform") else { continue };
        let rest: Vec<&str> = toks[k + 1..].iter().copied().filter(|t| !matches!(*t, "lowp" | "mediump" | "highp" | "const")).collect();
        let Some(ty) = rest.first() else { continue };
        let kind = match *ty {
            "float" => UniKind::Float(1),
            "vec2" => UniKind::Float(2),
            "vec3" => UniKind::Float(3),
            "vec4" => UniKind::Float(4),
            "int" | "bool" | "uint" => UniKind::Int(1),
            "ivec2" | "bvec2" => UniKind::Int(2),
            "ivec3" | "bvec3" => UniKind::Int(3),
            "ivec4" | "bvec4" => UniKind::Int(4),
            "mat2" => UniKind::Mat(2),
            "mat3" => UniKind::Mat(3),
            "mat4" => UniKind::Mat(4),
            t if t.starts_with("sampler") || t.starts_with("isampler") || t.starts_with("usampler") => UniKind::Int(1),
            _ => continue,
        };
        for name in rest[1..].join(" ").split(',') {
            let name = name.split('=').next().unwrap_or("").trim();
            let (base, count) = match name.find('[') {
                Some(i) => (name[..i].trim(), name[i + 1..].trim_end_matches(']').trim().parse::<usize>().unwrap_or(1)),
                None => (name, 1),
            };
            if !base.is_empty() {
                out.insert(base.to_string(), (kind, kind.comps() * count));
            }
        }
    }
}

struct Program {
    shaders: Vec<u32>,
    def: Option<Arc<ProgramDef>>,
    uniforms: HashMap<String, (UniKind, usize)>,
    values: Vec<(Arc<str>, UniKind, Vec<f32>)>,
    /// set before linking
    pending: Vec<(String, Vec<f32>)>,
}
impl Program {
    fn set(&mut self, name: &str, vals: Vec<f32>, cx: &mut Cx) {
        let name = name.split('[').next().unwrap_or(name);
        let Some(&(kind, n)) = self.uniforms.get(name) else {
            cx.error(&format!("glsl_program: no method for '{}' (it's not a uniform variable)", name));
            return;
        };
        let mut v = vals;
        v.truncate(n);
        match self.values.iter_mut().find(|x| &*x.0 == name) {
            Some(x) => {
                // only the values given change (Gem copies argc values)
                let k = v.len();
                x.2.resize(x.2.len().max(k), 0.0);
                x.2[..k].copy_from_slice(&v);
            }
            None => self.values.push((Arc::from(name), kind, v)),
        }
    }
}
impl Node for Program {
    fn outlets(&self) -> usize {
        2
    }
    fn render(&mut self, cx: &mut Cx) {
        let Some(def) = &self.def else { return };
        let gm = &mut cx.w.gem;
        gm.op(Op::Program(Some(def.clone())));
        for (name, kind, vals) in &self.values {
            gm.op(Op::Uniform { name: name.clone(), kind: *kind, vals: vals.clone() });
        }
    }
    fn post(&mut self, cx: &mut Cx) {
        if self.def.is_some() {
            cx.w.gem.op(Op::Program(None));
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        if inlet != 0 {
            return false;
        }
        match &*m.sel {
            "shader" => {
                if m.args.is_empty() {
                    self.shaders.clear();
                } else {
                    self.shaders = m.args.iter().filter_map(|a| a.f()).map(|x| x as u32).collect();
                }
            }
            "link" => {
                let def = cx.w.gem.new_program(&self.shaders);
                let Some(def) = def else {
                    cx.error("glsl_program: no shaders to link");
                    return true;
                };
                self.uniforms.clear();
                for (_, src) in &def.shaders {
                    parse_uniforms(src, &mut self.uniforms);
                }
                // uniforms that are gone are dropped; values given before the link apply now
                let names: Vec<String> = self.uniforms.keys().cloned().collect();
                self.values.retain(|v| names.iter().any(|n| **n == *v.0));
                for (n, v) in std::mem::take(&mut self.pending) {
                    if self.uniforms.contains_key(&n) {
                        self.set(&n, v, cx);
                    }
                }
                let id = def.id;
                self.def = Some(def);
                cx.outf(1, id as f32);
            }
            "print" => {
                let mut names: Vec<&String> = self.uniforms.keys().collect();
                names.sort();
                let s = format!("glsl_program: uniforms: {}", names.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "));
                cx.post(&s);
            }
            "keepuniforms" | "geometry_intype" | "geometry_outtype" | "geometry_type" | "geometry_outvertices" => {}
            name => {
                let vals: Vec<f32> = m.args.iter().map(|a| a.f().unwrap_or(0.0)).collect();
                if self.def.is_none() {
                    self.pending.retain(|p| p.0 != name);
                    self.pending.push((name.to_string(), vals));
                } else {
                    self.set(name, vals, cx);
                }
            }
        }
        true
    }
}

struct Fbo {
    slot: u32,
    w: i32,
    h: i32,
    color: [f32; 4],
    perspect: [f64; 6],
    unit: u32,
}
impl Node for Fbo {
    fn outlets(&self) -> usize {
        2
    }
    fn render(&mut self, cx: &mut Cx) {
        if self.w <= 0 || self.h <= 0 {
            cx.error("width and height must be present!");
            return;
        }
        let gm = &mut cx.w.gem;
        gm.op(Op::FboBegin { slot: self.slot, w: self.w, h: self.h, color: self.color, unit: self.unit });
        gm.mode(PROJECTION);
        gm.op(Op::Push);
        gm.op(Op::Identity);
        gm.op(Op::Frustum(self.perspect));
        gm.mode(MODELVIEW);
        gm.op(Op::Push);
        gm.op(Op::Identity);
    }
    fn post(&mut self, cx: &mut Cx) {
        if self.w <= 0 || self.h <= 0 {
            return;
        }
        let gm = &mut cx.w.gem;
        gm.op(Op::FboEnd { slot: self.slot, unit: self.unit });
        gm.mode(PROJECTION);
        gm.op(Op::Pop);
        gm.mode(MODELVIEW);
        gm.op(Op::Pop);
        cx.out(1, Msg::list(vec![Atom::F(self.slot as f32), Atom::F(1.0), Atom::F(1.0), Atom::F(TEXTURE_2D as f32), Atom::F(0.0)]));
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        if inlet != 0 {
            return false;
        }
        match &*m.sel {
            "dimen" | "dim" => {
                self.w = f(m, 0) as i32;
                self.h = f(m, 1) as i32;
            }
            "color" => {
                let a = m.args.len();
                self.color = [f(m, 0), f(m, 1), f(m, 2), if a > 3 { f(m, 3) } else { 1.0 }];
            }
            "perspec" => {
                if m.args.len() == 6 {
                    for i in 0..6 {
                        self.perspect[i] = f(m, i) as f64;
                    }
                } else {
                    cx.error("perspec message needs 6 arguments");
                }
            }
            "texunit" => self.unit = f(m, 0).max(0.0) as u32,
            "bang" | "format" | "type" | "rectangle" | "mode" => {}
            _ => return false,
        }
        true
    }
}

// ------------------------------------------------------------------ input

struct Mouse {
    sx: f32,
    sy: f32,
    /// 0 none, 1 both, 2 height
    mode: u8,
}
impl Node for Mouse {
    fn outlets(&self) -> usize {
        5
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        if inlet != 0 || &*m.sel != "__gemev" {
            return false;
        }
        let what = m.args.first().map(|a| a.to_string()).unwrap_or_default();
        let (w, h) = cx.w.gem.real;
        let (w, h) = (w.max(1) as f32, h.max(1) as f32);
        match what.as_str() {
            "motion" => {
                let (sx, sy) = match self.mode {
                    1 => (self.sx / w, self.sy / h),
                    2 => (self.sy / h, self.sy / h),
                    _ => (1.0, 1.0),
                };
                cx.outf(1, f(m, 2) * sy);
                cx.outf(0, f(m, 1) * sx);
            }
            "button" => {
                let which = f(m, 1) as usize;
                if which < 3 {
                    cx.outf(2 + which, f(m, 2));
                }
            }
            _ => {}
        }
        true
    }
}

struct Keys {
    names: bool,
}
impl Node for Keys {
    fn outlets(&self) -> usize {
        if self.names {
            2
        } else {
            1
        }
    }
    fn msg(&mut self, inlet: usize, m: &Msg, cx: &mut Cx) -> bool {
        if inlet != 0 || &*m.sel != "__gemev" {
            return false;
        }
        if m.args.first().map(|a| a.to_string()).as_deref() != Some("key") {
            return true;
        }
        let state = f(m, 3);
        if self.names {
            if let Some(Atom::S(n)) = m.args.get(1) {
                cx.outsym(1, n.clone());
            }
            cx.outf(0, state);
        } else if state != 0.0 {
            cx.outf(0, f(m, 2));
        }
        true
    }
}

// ------------------------------------------------------------------ GEMgl

/// [GEMgl...] objects: name, then the arguments: 'f' a number (or GL constant name), 'v' a
/// list (vector arguments, like the matrix of glMultMatrixf).
pub const GEMGL: &[(&str, &str)] = &[
    ("GEMglEnable", "f"),
    ("GEMglDisable", "f"),
    ("GEMglBlendFunc", "ff"),
    ("GEMglBlendEquation", "f"),
    ("GEMglLoadIdentity", ""),
    ("GEMglMatrixMode", "f"),
    ("GEMglPushMatrix", ""),
    ("GEMglPopMatrix", ""),
    ("GEMglClear", "f"),
    ("GEMglClearColor", "ffff"),
    ("GEMglClearDepth", "f"),
    ("GEMglClearStencil", "f"),
    ("GEMglClearAccum", "ffff"),
    ("GEMglAccum", "ff"),
    ("GEMglFrustum", "ffffff"),
    ("GEMglOrtho", "ffffff"),
    ("GEMglViewport", "ffff"),
    ("GEMglScissor", "ffff"),
    ("GEMglBegin", "f"),
    ("GEMglEnd", ""),
    ("GEMglVertex2f", "ff"),
    ("GEMglVertex2d", "ff"),
    ("GEMglVertex2i", "ff"),
    ("GEMglVertex3f", "fff"),
    ("GEMglVertex3d", "fff"),
    ("GEMglVertex3i", "fff"),
    ("GEMglVertex4f", "ffff"),
    ("GEMglColor3f", "fff"),
    ("GEMglColor3d", "fff"),
    ("GEMglColor4f", "ffff"),
    ("GEMglColor4d", "ffff"),
    ("GEMglNormal3f", "fff"),
    ("GEMglTexCoord2f", "ff"),
    ("GEMglTexCoord2d", "ff"),
    ("GEMglTranslatef", "fff"),
    ("GEMglTranslated", "fff"),
    ("GEMglRotatef", "ffff"),
    ("GEMglRotated", "ffff"),
    ("GEMglScalef", "fff"),
    ("GEMglScaled", "fff"),
    ("GEMglLineWidth", "f"),
    ("GEMglPointSize", "f"),
    ("GEMglLineStipple", "ff"),
    ("GEMglShadeModel", "f"),
    ("GEMglLightModeli", "ff"),
    ("GEMglLightModelf", "ff"),
    ("GEMglLightf", "fff"),
    ("GEMglLighti", "fff"),
    ("GEMglLightfv", "ffv"),
    ("GEMglMaterialf", "fff"),
    ("GEMglMaterialfv", "ffv"),
    ("GEMglColorMaterial", "ff"),
    ("GEMglColorMask", "ffff"),
    ("GEMglDepthMask", "f"),
    ("GEMglDepthFunc", "f"),
    ("GEMglDepthRange", "ff"),
    ("GEMglStencilFunc", "fff"),
    ("GEMglStencilOp", "fff"),
    ("GEMglStencilMask", "f"),
    ("GEMglAlphaFunc", "ff"),
    ("GEMglCullFace", "f"),
    ("GEMglFrontFace", "f"),
    ("GEMglPolygonMode", "ff"),
    ("GEMglPolygonOffset", "ff"),
    ("GEMglHint", "ff"),
    ("GEMglFogf", "ff"),
    ("GEMglFogi", "ff"),
    ("GEMglFogfv", "fv"),
    ("GEMglLogicOp", "f"),
    ("GEMglDrawBuffer", "f"),
    ("GEMglReadBuffer", "f"),
    ("GEMglFlush", ""),
    ("GEMglFinish", ""),
    ("GEMglPushAttrib", "f"),
    ("GEMglPopAttrib", ""),
    ("GEMglRectf", "ffff"),
    ("GEMglActiveTexture", "f"),
    ("GEMglBindTexture", "ff"),
    ("GEMglTexParameteri", "fff"),
    ("GEMglTexParameterf", "fff"),
    ("GEMglTexEnvi", "fff"),
    ("GEMglTexEnvf", "fff"),
    ("GEMglMultMatrixf", "v"),
    ("GEMglMultMatrixd", "v"),
    ("GEMglLoadMatrixf", "v"),
    ("GEMglLoadMatrixd", "v"),
    ("GEMglMultTransposeMatrixf", "v"),
    ("GEMglLoadTransposeMatrixf", "v"),
    ("GEMglGetIntegerv", "f"),
    ("GEMgluLookAt", "fffffffff"),
    ("GEMgluPerspective", "ffff"),
    ("GEMgluOrtho2D", "ffff"),
];

struct GemGl {
    func: &'static str,
    spec: &'static str,
    args: Vec<Vec<f64>>,
}
pub fn register_gemgl(r: &mut HashMap<&'static str, Ctor>) {
    macro_rules! reg {
        ($($i:literal),*) => {
            $(
                r.insert(GEMGL[$i].0, |a, cx| new_gemgl($i, a, cx));
            )*
        };
    }
    reg!(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91);
}

fn new_gemgl(k: usize, a: &[Atom], cx: &mut NewCx) -> Result<Box<dyn Obj>, String> {
    let (name, spec) = GEMGL[k];
    let mut args: Vec<Vec<f64>> = vec![];
    let mut i = 0;
    for c in spec.chars() {
        if c == 'v' {
            args.push(a[i.min(a.len())..].iter().map(glnum).collect());
            i = a.len();
        } else {
            args.push(vec![a.get(i).map(glnum).unwrap_or(0.0)]);
            i += 1;
        }
    }
    g(name, cx, GemGl { func: &name[5..], spec, args })
}

impl Node for GemGl {
    fn inlets(&self) -> usize {
        1 + self.spec.len()
    }
    fn render(&mut self, cx: &mut Cx) {
        let flat: Vec<f64> = self.args.iter().flatten().copied().collect();
        let gm = &mut cx.w.gem;
        // a few go through the recorder's own ops (the renderer tracks their state)
        let o = match (self.func, flat.as_slice()) {
            ("glMatrixMode", [m]) => Op::MatrixMode(*m as u32),
            ("glLoadIdentity", _) => Op::Identity,
            ("glPushMatrix", _) => Op::Push,
            ("glPopMatrix", _) => Op::Pop,
            ("glEnable", [c]) => Op::Enable(*c as u32),
            ("glDisable", [c]) => Op::Disable(*c as u32),
            ("glViewport", [x, y, w, h]) => Op::Viewport([*x as i32, *y as i32, *w as i32, *h as i32]),
            _ => Op::Call(self.func, flat),
        };
        gm.op(o);
    }
    fn msg(&mut self, inlet: usize, m: &Msg, _: &mut Cx) -> bool {
        if inlet == 0 {
            return false;
        }
        let Some(c) = self.spec.chars().nth(inlet - 1) else { return false };
        if c == 'v' {
            self.args[inlet - 1] = m.args.iter().map(glnum).collect();
        } else if let Some(a) = m.args.first() {
            self.args[inlet - 1] = vec![glnum(a)];
        } else if m.is("symbol") {
            return false;
        }
        true
    }
}

/// Gem classes whose boxes get a viewer (v) box in the editor: everything that draws or
/// passes a gemlist on.
pub fn has_viewer(class: &str) -> bool {
    !matches!(class, "gemwin" | "gemmouse" | "gemkeyboard" | "gemkeyname" | "GLdefine")
        && (class.starts_with("GEMgl")
            || class.starts_with("GEMglu")
            || matches!(
                class,
                "gemhead" | "gemlist" | "separator" | "translateXYZ" | "rotateXYZ" | "scaleXYZ" | "translate" | "rotate" | "scale" | "color" | "colorRGB" | "alpha" | "accumrotate" | "ortho" | "depth" | "square" | "circle" | "triangle" | "cube" | "sphere" | "rectangle" | "polygon" | "curve" | "scopeXYZ~" | "pix_image" | "pix_texture" | "pix_film" | "pix_filmQT" | "pix_movie" | "glsl_vertex" | "glsl_fragment" | "glsl_geometry" | "glsl_program" | "gemframebuffer"
            ))
}
