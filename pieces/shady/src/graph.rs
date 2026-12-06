//! The registry every shady box is in, and the fusing of a picture network into one WGSL
//! shader.  A cord between shady boxes carries `shady <id>` a few times a second; the box
//! downstream notes the id per inlet, and an id not heard from for a while counts as
//! unplugged.

use crate::ops::{Fam, OPS, PRELUDE};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// an input not refreshed for this long is unplugged
pub const STALE: Duration = Duration::from_millis(450);
/// how often a box sends its handle
pub const BEAT: Duration = Duration::from_millis(100);
/// the most pixels a side ([shady.out] up to 8K, 7680 x 4320)
pub const MAX_SIDE: u32 = 8192;
/// at most this many [shady.prender] in one picture
pub const MAX_TEX: usize = 4;
/// at most this many points
pub const MAX_POINTS: u32 = 65535 * 64;

/// What a [shady.out] gets back from the render thread.
#[derive(Default)]
pub struct Frame {
    /// the preview, 0x00RRGGBB
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
    pub serial: u64,
    /// the latest GPU / shader error ("" when fine)
    pub err: String,
    /// ms the last frame took
    pub ms: f32,
    /// a full-size PNG to write
    pub save: Option<String>,
    /// what came of the last save
    pub saved: Option<Result<String, String>>,
}

pub struct Node {
    pub op: usize,
    pub params: Vec<f32>,
    pub inputs: Vec<Option<(u64, Instant)>>,
    /// what the box did last frame (points: which attributes are its own)
    pub info: String,
    /// [shady.out]: its size and frame
    pub size: (u32, u32),
    /// [shady.out]: the box's width (the preview is made that wide)
    pub view: u32,
    pub frame: Option<Arc<Mutex<Frame>>>,
    /// [shady.pcloud]: the loaded cloud, numbered so the GPU knows when it changes
    pub cloud: Option<Arc<(u64, crate::cloud::Cloud)>>,
}

#[derive(Clone, Debug)]
pub struct Snap {
    pub op: usize,
    pub params: Vec<f32>,
    pub inputs: Vec<Option<u64>>,
    pub size: (u32, u32),
    pub view: u32,
    pub cloud: Option<Arc<(u64, crate::cloud::Cloud)>>,
}

fn reg() -> MutexGuard<'static, HashMap<u64, Node>> {
    static R: OnceLock<Mutex<HashMap<u64, Node>>> = OnceLock::new();
    R.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

pub fn add(op: usize, params: Vec<f32>) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let o = &OPS[op];
    let frame = (o.fam == Fam::Out).then(|| Arc::new(Mutex::new(Frame::default())));
    reg().insert(id, Node { op, params, inputs: vec![None; o.handles], info: String::new(), size: (1920, 1080), view: 320, frame, cloud: None });
    id
}

pub fn remove(id: u64) {
    reg().remove(&id);
}

pub fn with<R>(id: u64, f: impl FnOnce(&mut Node) -> R) -> Option<R> {
    reg().get_mut(&id).map(f)
}

pub fn set_input(id: u64, k: usize, src: Option<u64>) {
    with(id, |n| {
        if let Some(s) = n.inputs.get_mut(k) {
            *s = src.filter(|&s| s != id).map(|s| (s, Instant::now()));
        }
    });
}

pub fn set_info(id: u64, s: &str) {
    with(id, |n| {
        if n.info != s {
            n.info = s.to_string();
        }
    });
}

/// Every box as it is now, with stale inputs dropped.
pub fn snapshot() -> HashMap<u64, Snap> {
    let now = Instant::now();
    reg()
        .iter()
        .map(|(&id, n)| {
            let inputs = n.inputs.iter().map(|i| i.filter(|(_, t)| now.duration_since(*t) < STALE).map(|(s, _)| s)).collect();
            (id, Snap { op: n.op, params: n.params.clone(), inputs, size: n.size, view: n.view, cloud: n.cloud.clone() })
        })
        .collect()
}

/// The frames of every [shady.out].
pub fn outs() -> Vec<(u64, Arc<Mutex<Frame>>)> {
    reg().iter().filter_map(|(&id, n)| n.frame.clone().map(|f| (id, f))).collect()
}

/// One fused picture shader.
#[derive(Debug)]
pub struct Gen {
    pub src: String,
    /// the node of each parameter slot (slot k is p[k + 1])
    pub slots: Vec<u64>,
    /// the [shady.prender] bound to t0, t1, ...
    pub tex: Vec<u64>,
}

/// The shader for the picture network ending at `root` (None: nothing plugged in).
pub fn gen(snap: &HashMap<u64, Snap>, root: Option<u64>) -> Result<Gen, String> {
    let mut g = Gen { src: String::new(), slots: vec![], tex: vec![] };
    let mut fns = String::new();
    let mut done: HashMap<u64, usize> = HashMap::new();
    let top = match root {
        Some(r) if snap.contains_key(&r) => {
            let mut stack = vec![];
            func(snap, r, &mut g, &mut fns, &mut done, &mut stack)?
        }
        _ => "none".to_string(),
    };
    let mut s = String::new();
    s.push_str("@group(0) @binding(0) var<storage, read> p: array<vec4f>;\n");
    s.push_str("@group(0) @binding(1) var smp: sampler;\n");
    for k in 0..MAX_TEX {
        s.push_str(&format!("@group(0) @binding({}) var t{}: texture_2d<f32>;\n", k + 2, k));
    }
    s.push_str(PRELUDE);
    s.push_str("fn none(uv: vec2f) -> vec4f { return vec4f(0.0, 0.0, 0.0, 1.0); }\n");
    s.push_str(&fns);
    s.push_str(&format!(
        r#"
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {{
    let x = f32(i32(i & 1u) * 4 - 1);
    let y = f32(i32(i >> 1u) * 4 - 1);
    return vec4f(x, y, 0.0, 1.0);
}}
@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {{
    let uv = vec2f(pos.x / p[0].z, 1.0 - pos.y / p[0].w);
    let c = {}(uv);
    return vec4f(clamp(c.rgb, vec3f(0.0), vec3f(1.0)), 1.0);
}}
"#,
        top
    ));
    g.src = s;
    Ok(g)
}

fn func(snap: &HashMap<u64, Snap>, id: u64, g: &mut Gen, fns: &mut String, done: &mut HashMap<u64, usize>, stack: &mut Vec<u64>) -> Result<String, String> {
    if let Some(&k) = done.get(&id) {
        return Ok(format!("f{}", k));
    }
    if stack.contains(&id) {
        return Err("a loop in the picture network".into());
    }
    let Some(n) = snap.get(&id) else { return Ok("none".into()) };
    let o = &OPS[n.op];
    match o.fam {
        Fam::Src | Fam::Pic | Fam::Prender => {}
        Fam::Pts => return Err(format!("[{}] gives points, not a picture: draw them with [shady.prender]", o.name)),
        Fam::Out => return Err("[shady.out] can't feed a picture".into()),
    }
    stack.push(id);
    let mut ins = vec![];
    if o.fam == Fam::Pic {
        for i in &n.inputs {
            ins.push(match i {
                Some(c) => func(snap, *c, g, fns, done, stack)?,
                None => "none".into(),
            });
        }
    }
    stack.pop();
    let k = g.slots.len();
    g.slots.push(id);
    done.insert(id, k);
    let mut body = o.code.to_string();
    for (j, f) in ins.iter().enumerate() {
        body = body.replace(&format!("IN{}(", j), &format!("{}(", f));
    }
    if o.fam == Fam::Prender {
        if g.tex.len() >= MAX_TEX {
            return Err(format!("at most {} [shady.prender] in one picture", MAX_TEX));
        }
        body = body.replace("TEX", &format!("t{}", g.tex.len()));
        g.tex.push(id);
    }
    fns.push_str(&format!(
        "fn f{k}(uv: vec2f) -> vec4f {{\n    let k = p[{s}];\n    let t = p[0].x;\n    let asp = p[0].y;\n    {body}\n}}\n",
        k = k,
        s = k + 1,
        body = body
    ));
    Ok(format!("f{}", k))
}

/// The parameter buffer: p[0] = (t, aspect, width, height), then each slot's parameters.
pub fn params(snap: &HashMap<u64, Snap>, g: &Gen, t: f32, w: u32, h: u32) -> Vec<[f32; 4]> {
    let mut v = vec![[t, w as f32 / h as f32, w as f32, h as f32]];
    for id in &g.slots {
        let mut q = [0.0; 4];
        if let Some(n) = snap.get(id) {
            for (a, b) in q.iter_mut().zip(&n.params) {
                *a = *b;
            }
        }
        v.push(q);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::find;

    fn node(op: &str, params: &[f32], inputs: &[Option<u64>]) -> Snap {
        Snap { op: find(op).unwrap(), params: params.to_vec(), inputs: inputs.to_vec(), size: (64, 36), view: 64, cloud: None }
    }

    pub fn sample() -> HashMap<u64, Snap> {
        let mut s = HashMap::new();
        s.insert(1, node("shady.osc", &[10.0, 0.1, 0.1], &[]));
        s.insert(2, node("shady.rotate", &[30.0, 0.0], &[Some(1)]));
        s.insert(3, node("shady.shape", &[4.0, 0.3, 0.01], &[]));
        s.insert(4, node("shady.mult", &[1.0], &[Some(2), Some(3)]));
        s.insert(5, node("shady.kaleid", &[5.0], &[Some(4)]));
        s.insert(6, node("shady.pgrid", &[16.0, 9.0, 1.6], &[]));
        s.insert(7, node("shady.pnoise", &[0.1, 2.0, 0.3], &[Some(6)]));
        s.insert(8, node("shady.pcolor", &[1.0], &[Some(7)]));
        s.insert(9, node("shady.prender", &[6.0], &[Some(8)]));
        s.insert(10, node("shady.add", &[1.0], &[Some(5), Some(9)]));
        s.insert(11, node("shady.out", &[], &[Some(10)]));
        s
    }

    #[test]
    fn fuses() {
        let s = sample();
        let g = gen(&s, Some(10)).unwrap();
        // every picture box once, inputs before their users
        assert_eq!(g.slots, vec![1, 2, 3, 4, 5, 9, 10]);
        assert_eq!(g.tex, vec![9]);
        assert!(g.src.contains("let c = f6(uv);"));
        assert!(g.src.contains("let a = f1(uv);\n    let b = f2(uv);"));
        let p = params(&s, &g, 1.0, 64, 32);
        assert_eq!(p[0], [1.0, 2.0, 64.0, 32.0]);
        assert_eq!(p[2], [30.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn shared_box_is_one_function() {
        let mut s = HashMap::new();
        s.insert(1, node("shady.noise", &[4.0, 0.2], &[]));
        s.insert(2, node("shady.mix", &[0.5], &[Some(1), Some(1)]));
        let g = gen(&s, Some(2)).unwrap();
        assert_eq!(g.slots, vec![1, 2]);
        assert!(g.src.contains("mix(f0(uv), f0(uv)"));
    }

    #[test]
    fn loops_and_points_are_errors() {
        let mut s = HashMap::new();
        s.insert(1, node("shady.rotate", &[1.0, 0.0], &[Some(2)]));
        s.insert(2, node("shady.invert", &[1.0], &[Some(1)]));
        assert!(gen(&s, Some(1)).unwrap_err().contains("loop"));
        s.insert(3, node("shady.pgrid", &[2.0, 2.0, 1.0], &[]));
        assert!(gen(&s, Some(3)).unwrap_err().contains("prender"));
        // nothing plugged in: black
        assert!(gen(&s, None).unwrap().src.contains("let c = none(uv);"));
    }
}
