//! The shady classes: what each box is, its inlets and its piece of shader.
//!
//! Picture boxes ([`Fam::Src`], [`Fam::Pic`]) are WGSL function bodies, fused into one
//! fragment shader per [shady.out]: each becomes `fn fN(uv: vec2f) -> vec4f`, with
//! `k` its parameters (a vec4f), `t` the time in seconds, `asp` the width / height, and
//! `IN0(uv)` / `IN1(uv)` its inputs.  Point boxes ([`Fam::Pts`]) are compute shaders, one
//! thread a point, reading `pin` (the input's P) and writing `pout` (the attribute they
//! make); every other attribute passes through by reference.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fam {
    /// a picture with no picture inputs
    Src,
    /// a picture from 1 or 2 pictures
    Pic,
    /// points
    Pts,
    /// points in, picture out
    Prender,
    /// the sink: renders and shows
    Out,
}

pub struct Op {
    pub name: &'static str,
    pub fam: Fam,
    /// handle inlets (cords from other shady boxes), before the parameter inlets
    pub handles: usize,
    /// parameter names and defaults (pictures: at most 4, points: at most 8)
    pub params: &'static [(&'static str, f32)],
    pub about: &'static str,
    /// Pts: the attribute it writes ([shady.particle]: P, plus V and Life)
    pub writes: &'static str,
    pub code: &'static str,
}

impl Op {
    pub const fn inlets(&self) -> usize {
        let n = self.handles + self.params.len();
        if n == 0 {
            1
        } else {
            n
        }
    }
}

/// How many points a generator (a points box with no input) makes.
pub fn gen_count(op: &Op, params: &[f32]) -> u64 {
    let p = |k: usize| params.get(k).copied().unwrap_or(0.0).max(1.0) as u64;
    match op.name {
        "shady.pgrid" => p(0) * p(1),
        _ => p(0),
    }
}

pub fn find(name: &str) -> Option<usize> {
    OPS.iter().position(|o| o.name == name)
}

pub const OPS: &[Op] = &[
    // 0
    Op {
        name: "shady.out",
        fam: Fam::Out,
        handles: 1,
        params: &[],
        about: "shady: render a picture (default 1920x1080, up to 8K) and show it",
        writes: "",
        code: "",
    },
    // 1
    Op {
        name: "shady.solid",
        fam: Fam::Src,
        handles: 0,
        params: &[("r", 1.0), ("g", 0.5), ("b", 0.0)],
        about: "shady picture: one colour",
        writes: "",
        code: "return vec4f(k.xyz, 1.0);",
    },
    // 2
    Op {
        name: "shady.osc",
        fam: Fam::Src,
        handles: 0,
        params: &[("freq", 10.0), ("sync", 0.1), ("offset", 0.1)],
        about: "shady picture: sine stripes (freq per width, sync scrolls, offset splits colour)",
        writes: "",
        code: "let a = uv.x * k.x + t * k.y;
    return vec4f(0.5 + 0.5 * sin(6.2831853 * (a + vec3f(0.0, k.z, 2.0 * k.z))), 1.0);",
    },
    // 3
    Op {
        name: "shady.noise",
        fam: Fam::Src,
        handles: 0,
        params: &[("scale", 4.0), ("speed", 0.2)],
        about: "shady picture: smooth noise",
        writes: "",
        code: "let n = fbm(vec3f(ctr(uv, asp) * k.x, t * k.y));
    return vec4f(vec3f(n), 1.0);",
    },
    // 4
    Op {
        name: "shady.shape",
        fam: Fam::Src,
        handles: 0,
        params: &[("sides", 3.0), ("radius", 0.3), ("smooth", 0.01)],
        about: "shady picture: a polygon",
        writes: "",
        code: "let q = ctr(uv, asp);
    let n = max(floor(k.x), 3.0);
    let a = atan2(q.x, q.y) + 3.14159265;
    let r = 6.2831853 / n;
    let d = cos(floor(0.5 + a / r) * r - a) * length(q);
    let v = 1.0 - smoothstep(k.y, k.y + max(k.z, 0.0005), d);
    return vec4f(vec3f(v), 1.0);",
    },
    // 5
    Op {
        name: "shady.gradient",
        fam: Fam::Src,
        handles: 0,
        params: &[("speed", 0.5)],
        about: "shady picture: x red, y green, blue in time",
        writes: "",
        code: "return vec4f(uv.x, uv.y, 0.5 + 0.5 * sin(t * k.x), 1.0);",
    },
    // 6
    Op {
        name: "shady.rotate",
        fam: Fam::Pic,
        handles: 1,
        params: &[("angle", 10.0), ("speed", 0.0)],
        about: "shady picture: turn (degrees, and degrees a second)",
        writes: "",
        code: "let q = ctr(uv, asp);
    let r = radians(k.x + t * k.y);
    let s = sin(r);
    let c = cos(r);
    return IN0(unctr(vec2f(c * q.x + s * q.y, -s * q.x + c * q.y), asp));",
    },
    // 7
    Op {
        name: "shady.scale",
        fam: Fam::Pic,
        handles: 1,
        params: &[("amount", 1.5)],
        about: "shady picture: zoom about the middle",
        writes: "",
        code: "return IN0(unctr(ctr(uv, asp) / k.x, asp));",
    },
    // 8
    Op {
        name: "shady.kaleid",
        fam: Fam::Pic,
        handles: 1,
        params: &[("n", 4.0)],
        about: "shady picture: kaleidoscope, n mirrored slices",
        writes: "",
        code: "let q = ctr(uv, asp);
    let seg = 6.2831853 / max(k.x, 1.0);
    let a = atan2(q.y, q.x);
    let m = a - seg * floor(a / seg);
    let b = min(m, seg - m);
    return IN0(unctr(vec2f(cos(b), sin(b)) * length(q), asp));",
    },
    // 9
    Op {
        name: "shady.color",
        fam: Fam::Pic,
        handles: 1,
        params: &[("r", 1.0), ("g", 1.0), ("b", 1.0)],
        about: "shady picture: multiply the colour",
        writes: "",
        code: "return IN0(uv) * vec4f(k.xyz, 1.0);",
    },
    // 10
    Op {
        name: "shady.invert",
        fam: Fam::Pic,
        handles: 1,
        params: &[("amount", 1.0)],
        about: "shady picture: invert the colour",
        writes: "",
        code: "let c = IN0(uv);
    return vec4f(mix(c.rgb, 1.0 - c.rgb, k.x), c.a);",
    },
    // 11
    Op {
        name: "shady.mix",
        fam: Fam::Pic,
        handles: 2,
        params: &[("amount", 0.5)],
        about: "shady picture: crossfade two pictures",
        writes: "",
        code: "return mix(IN0(uv), IN1(uv), k.x);",
    },
    // 12
    Op {
        name: "shady.add",
        fam: Fam::Pic,
        handles: 2,
        params: &[("amount", 1.0)],
        about: "shady picture: add the right picture to the left",
        writes: "",
        code: "let a = IN0(uv);
    let b = IN1(uv);
    return vec4f(a.rgb + b.rgb * k.x, 1.0);",
    },
    // 13
    Op {
        name: "shady.mult",
        fam: Fam::Pic,
        handles: 2,
        params: &[("amount", 1.0)],
        about: "shady picture: multiply the left picture by the right",
        writes: "",
        code: "let a = IN0(uv);
    let b = IN1(uv);
    return vec4f(a.rgb * mix(vec3f(1.0), b.rgb, k.x), 1.0);",
    },
    // 14
    Op {
        name: "shady.prender",
        fam: Fam::Prender,
        handles: 1,
        params: &[("size", 6.0), ("persp", 0.0), ("solid", 0.0)],
        about: "shady: draw points into a picture (size: dot width in pixels at 1080p; persp: perspective, 0 flat; solid 1: opaque dots, nearest in front, else glowing)",
        writes: "",
        code: "return textureSampleLevel(TEX, smp, vec2f(uv.x, 1.0 - uv.y), 0.0);",
    },
    // 15
    Op {
        name: "shady.pgrid",
        fam: Fam::Pts,
        handles: 0,
        params: &[("cols", 64.0), ("rows", 36.0), ("size", 1.6)],
        about: "shady points: a grid (writes P; the screen is -1..1 high)",
        writes: "P",
        code: "let cols = max(u32(u.k.x), 1u);
    let rows = max(u32(u.k.y), 1u);
    let x = f32(i % cols) / max(f32(cols - 1u), 1.0) - 0.5;
    let y = f32(i / cols) / max(f32(rows - 1u), 1.0) - 0.5;
    pout[i] = vec4f(x * u.k.z * f32(cols) / f32(rows), y * u.k.z, 0.0, 1.0);",
    },
    // 16
    Op {
        name: "shady.pnoise",
        fam: Fam::Pts,
        handles: 1,
        params: &[("amount", 0.1), ("scale", 2.0), ("speed", 0.3)],
        about: "shady points: move P by noise",
        writes: "P",
        code: "let q = pin[i];
    let s = q.xyz * u.k.y + vec3f(0.0, 0.0, u.s.x * u.k.z);
    let n = vec3f(snoise(s), snoise(s + vec3f(17.1, 3.3, 0.0)), snoise(s + vec3f(5.7, 31.7, 0.0)));
    pout[i] = vec4f(q.xyz + n * u.k.x, q.w);",
    },
    // 17
    Op {
        name: "shady.pcolor",
        fam: Fam::Pts,
        handles: 1,
        params: &[("amount", 1.0)],
        about: "shady points: Color from P (amount 0: white)",
        writes: "Color",
        code: "let q = pin[i].xyz;
    pout[i] = vec4f(mix(vec3f(1.0), clamp(q * 0.5 + 0.5, vec3f(0.0), vec3f(1.0)), u.k.x), 1.0);",
    },
    // 18
    Op {
        name: "shady.pcircle",
        fam: Fam::Pts,
        handles: 0,
        params: &[("count", 360.0), ("radius", 0.6)],
        about: "shady points: a circle (writes P)",
        writes: "P",
        code: "let n = max(u32(u.k.x), 1u);
    let a = 6.2831853 * f32(i) / f32(n);
    pout[i] = vec4f(cos(a) * u.k.y, sin(a) * u.k.y, 0.0, 1.0);",
    },
    // 19
    Op {
        name: "shady.particle",
        fam: Fam::Pts,
        handles: 1,
        params: &[("rate", 3000.0), ("life", 3.0), ("speed", 0.4), ("gravity", -0.2), ("drag", 0.3), ("turb", 0.6), ("max", 100000.0)],
        about: "shady points: particles born at the input's points (or the middle) each second, moved by gravity, drag and turbulence (writes P, V, Life)",
        writes: "P",
        code: "",
    },
    // 20
    Op {
        name: "shady.pcloud",
        fam: Fam::Pts,
        handles: 0,
        params: &[],
        about: "shady points: a point cloud from a file (PLY, OBJ, XYZ / PTS / CSV), centred to fit (writes P, Color)",
        writes: "P",
        code: "",
    },
    // 21
    Op {
        name: "shady.ptransform",
        fam: Fam::Pts,
        handles: 1,
        params: &[("rx", 0.0), ("ry", 0.0), ("rz", 0.0), ("scale", 1.0), ("spin", 20.0)],
        about: "shady points: turn (degrees about x, y, z), scale, and spin about y (degrees a second)",
        writes: "P",
        code: "let q = pin[i];
    let ax = radians(u.k.x);
    let ay = radians(u.k.y + u.s.x * u.k2.x);
    let az = radians(u.k.z);
    var p = q.xyz * u.k.w;
    p = vec3f(p.x, p.y * cos(ax) - p.z * sin(ax), p.y * sin(ax) + p.z * cos(ax));
    p = vec3f(p.x * cos(ay) + p.z * sin(ay), p.y, -p.x * sin(ay) + p.z * cos(ay));
    p = vec3f(p.x * cos(az) - p.y * sin(az), p.x * sin(az) + p.y * cos(az), p.z);
    pout[i] = vec4f(p, q.w);",
    },
];

/// Shared WGSL: centring, noise.
pub const PRELUDE: &str = r#"
fn ctr(uv: vec2f, asp: f32) -> vec2f { return (uv - 0.5) * vec2f(asp, 1.0); }
fn unctr(q: vec2f, asp: f32) -> vec2f { return q / vec2f(asp, 1.0) + 0.5; }
fn hash3(p: vec3f) -> vec3f {
    var q = vec3f(dot(p, vec3f(127.1, 311.7, 74.7)), dot(p, vec3f(269.5, 183.3, 246.1)), dot(p, vec3f(113.5, 271.9, 124.6)));
    return -1.0 + 2.0 * fract(sin(q) * 43758.5453123);
}
// gradient noise, about -1..1
fn snoise(p: vec3f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = dot(hash3(i + vec3f(0.0, 0.0, 0.0)), f - vec3f(0.0, 0.0, 0.0));
    let b = dot(hash3(i + vec3f(1.0, 0.0, 0.0)), f - vec3f(1.0, 0.0, 0.0));
    let c = dot(hash3(i + vec3f(0.0, 1.0, 0.0)), f - vec3f(0.0, 1.0, 0.0));
    let d = dot(hash3(i + vec3f(1.0, 1.0, 0.0)), f - vec3f(1.0, 1.0, 0.0));
    let e = dot(hash3(i + vec3f(0.0, 0.0, 1.0)), f - vec3f(0.0, 0.0, 1.0));
    let g = dot(hash3(i + vec3f(1.0, 0.0, 1.0)), f - vec3f(1.0, 0.0, 1.0));
    let h = dot(hash3(i + vec3f(0.0, 1.0, 1.0)), f - vec3f(0.0, 1.0, 1.0));
    let j = dot(hash3(i + vec3f(1.0, 1.0, 1.0)), f - vec3f(1.0, 1.0, 1.0));
    return 1.6 * mix(mix(mix(a, b, u.x), mix(c, d, u.x), u.y), mix(mix(e, g, u.x), mix(h, j, u.x), u.y), u.z);
}
// fractal noise, 0..1
fn fbm(p: vec3f) -> f32 {
    var s = 0.0;
    var a = 0.5;
    var q = p;
    for (var o = 0; o < 4; o++) {
        s += a * snoise(q);
        q = q * 2.03 + vec3f(1.7, 9.2, 0.0);
        a *= 0.5;
    }
    return clamp(0.5 + 0.6 * s, 0.0, 1.0);
}
"#;
