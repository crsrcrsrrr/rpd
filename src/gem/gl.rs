//! The OpenGL functions the Gem renderer calls, loaded through SDL (no GL crate needed).
//! Compatibility-profile GL: Gem draws in immediate mode with the fixed-function pipeline.
#![allow(non_snake_case, clippy::too_many_arguments)]

use std::ffi::c_void;

type E = u32;

macro_rules! gl_fns {
    ($($name:ident ( $($a:ident : $t:ty),* ) $(-> $r:ty)? ;)*) => {
        pub struct Gl {
            $(pub $name: unsafe extern "C" fn($($t),*) $(-> $r)?,)*
        }
        impl Gl {
            pub fn load(get: impl Fn(&str) -> *const c_void) -> Result<Gl, String> {
                Ok(Gl {
                    $($name: {
                        let n = concat!("gl", stringify!($name));
                        let p = get(n);
                        if p.is_null() {
                            return Err(format!("OpenGL function {} missing", n));
                        }
                        // SAFETY: the driver's function with this signature
                        unsafe { std::mem::transmute::<*const c_void, unsafe extern "C" fn($($t),*) $(-> $r)?>(p) }
                    },)*
                })
            }
        }
    };
}

gl_fns! {
    ClearColor(r: f32, g: f32, b: f32, a: f32);
    Clear(m: E);
    ClearDepth(d: f64);
    ClearStencil(s: i32);
    ClearAccum(r: f32, g: f32, b: f32, a: f32);
    Accum(op: E, v: f32);
    MatrixMode(m: E);
    LoadIdentity();
    PushMatrix();
    PopMatrix();
    Translatef(x: f32, y: f32, z: f32);
    Rotatef(a: f32, x: f32, y: f32, z: f32);
    Scalef(x: f32, y: f32, z: f32);
    MultMatrixf(m: *const f32);
    LoadMatrixf(m: *const f32);
    MultTransposeMatrixf(m: *const f32);
    LoadTransposeMatrixf(m: *const f32);
    Frustum(l: f64, r: f64, b: f64, t: f64, n: f64, f: f64);
    Ortho(l: f64, r: f64, b: f64, t: f64, n: f64, f: f64);
    Color4f(r: f32, g: f32, b: f32, a: f32);
    Normal3f(x: f32, y: f32, z: f32);
    TexCoord2f(s: f32, t: f32);
    MultiTexCoord2f(u: E, s: f32, t: f32);
    Vertex3f(x: f32, y: f32, z: f32);
    Vertex4f(x: f32, y: f32, z: f32, w: f32);
    Begin(m: E);
    End();
    Rectf(a: f32, b: f32, c: f32, d: f32);
    Enable(c: E);
    Disable(c: E);
    BlendFunc(s: E, d: E);
    BlendEquation(m: E);
    DepthMask(f: u8);
    DepthFunc(f: E);
    DepthRange(n: f64, f: f64);
    AlphaFunc(f: E, r: f32);
    LineWidth(w: f32);
    LineStipple(f: i32, p: u16);
    PointSize(s: f32);
    ShadeModel(m: E);
    Materialfv(f: E, p: E, v: *const f32);
    Materialf(f: E, p: E, v: f32);
    LightModeli(p: E, v: i32);
    LightModelf(p: E, v: f32);
    ColorMaterial(f: E, m: E);
    Lightfv(l: E, p: E, v: *const f32);
    Lightf(l: E, p: E, v: f32);
    Fogf(p: E, v: f32);
    Fogfv(p: E, v: *const f32);
    Viewport(x: i32, y: i32, w: i32, h: i32);
    Scissor(x: i32, y: i32, w: i32, h: i32);
    GetIntegerv(p: E, v: *mut i32);
    GetFloatv(p: E, v: *mut f32);
    ColorMask(r: u8, g: u8, b: u8, a: u8);
    StencilFunc(f: E, r: i32, m: u32);
    StencilOp(a: E, b: E, c: E);
    StencilMask(m: u32);
    CullFace(m: E);
    FrontFace(m: E);
    PolygonMode(f: E, m: E);
    PolygonOffset(f: f32, u: f32);
    Hint(t: E, m: E);
    LogicOp(o: E);
    DrawBuffer(b: E);
    ReadBuffer(b: E);
    Flush();
    Finish();
    PushAttrib(m: u32);
    PopAttrib();
    GenTextures(n: i32, t: *mut u32);
    DeleteTextures(n: i32, t: *const u32);
    BindTexture(t: E, id: u32);
    ActiveTexture(u: E);
    TexImage2D(t: E, l: i32, i: i32, w: i32, h: i32, b: i32, f: E, ty: E, d: *const c_void);
    TexSubImage2D(t: E, l: i32, x: i32, y: i32, w: i32, h: i32, f: E, ty: E, d: *const c_void);
    TexParameteri(t: E, p: E, v: i32);
    TexParameterf(t: E, p: E, v: f32);
    TexEnvi(t: E, p: E, v: i32);
    TexEnvf(t: E, p: E, v: f32);
    GenerateMipmap(t: E);
    PixelStorei(p: E, v: i32);
    ReadPixels(x: i32, y: i32, w: i32, h: i32, f: E, t: E, d: *mut c_void);
    CreateShader(t: E) -> u32;
    ShaderSource(s: u32, n: i32, src: *const *const i8, len: *const i32);
    CompileShader(s: u32);
    GetShaderiv(s: u32, p: E, v: *mut i32);
    GetShaderInfoLog(s: u32, max: i32, len: *mut i32, log: *mut i8);
    DeleteShader(s: u32);
    CreateProgram() -> u32;
    AttachShader(p: u32, s: u32);
    LinkProgram(p: u32);
    GetProgramiv(p: u32, q: E, v: *mut i32);
    GetProgramInfoLog(p: u32, max: i32, len: *mut i32, log: *mut i8);
    DeleteProgram(p: u32);
    UseProgram(p: u32);
    GetUniformLocation(p: u32, n: *const i8) -> i32;
    Uniform1fv(l: i32, n: i32, v: *const f32);
    Uniform2fv(l: i32, n: i32, v: *const f32);
    Uniform3fv(l: i32, n: i32, v: *const f32);
    Uniform4fv(l: i32, n: i32, v: *const f32);
    Uniform1iv(l: i32, n: i32, v: *const i32);
    Uniform2iv(l: i32, n: i32, v: *const i32);
    Uniform3iv(l: i32, n: i32, v: *const i32);
    Uniform4iv(l: i32, n: i32, v: *const i32);
    UniformMatrix2fv(l: i32, n: i32, t: u8, v: *const f32);
    UniformMatrix3fv(l: i32, n: i32, t: u8, v: *const f32);
    UniformMatrix4fv(l: i32, n: i32, t: u8, v: *const f32);
    GenFramebuffers(n: i32, f: *mut u32);
    DeleteFramebuffers(n: i32, f: *const u32);
    BindFramebuffer(t: E, f: u32);
    FramebufferTexture2D(t: E, a: E, tt: E, tex: u32, l: i32);
    GenRenderbuffers(n: i32, r: *mut u32);
    DeleteRenderbuffers(n: i32, r: *const u32);
    BindRenderbuffer(t: E, r: u32);
    RenderbufferStorage(t: E, f: E, w: i32, h: i32);
    FramebufferRenderbuffer(t: E, a: E, rt: E, r: u32);
    CheckFramebufferStatus(t: E) -> E;
    GetError() -> E;
}
