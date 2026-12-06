//! The render thread: one wgpu device for every shady box.  About 60 times a second it
//! reads the registry, cooks the points each [shady.prender] needs (compute shaders,
//! attributes passed by reference), draws them, runs each [shady.out]'s fused picture
//! shader at full size (up to 8K) and reads back a small preview for the box.

use crate::graph::{self, Frame, Snap, MAX_POINTS, MAX_SIDE, MAX_TEX};
use crate::ops::{gen_count, Fam, OPS, PRELUDE};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

/// the preview's width at most (it is made at the box's size: the editor doesn't scale views)
pub const PREVIEW: u32 = 1920;
const FMT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Start the render thread (once).
pub fn start() {
    static S: Once = Once::new();
    S.call_once(|| {
        let _ = std::thread::Builder::new().name("shady".into()).spawn(run);
    });
}

fn run() {
    let mut g = match Gpu::new() {
        Ok(g) => g,
        Err(e) => loop {
            for (_, f) in graph::outs() {
                f.lock().unwrap_or_else(|e| e.into_inner()).err = format!("no GPU: {}", e);
            }
            std::thread::sleep(Duration::from_millis(500));
        },
    };
    loop {
        let t = Instant::now();
        if !g.frame() {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let d = Duration::from_micros(16_600);
        if let Some(rest) = d.checked_sub(t.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}

/// Points: the count (known on the CPU) and the attributes, each a GPU buffer of vec4f a
/// point, with the box that made it.
#[derive(Clone, Default)]
pub struct Pts {
    pub count: u32,
    pub attrs: BTreeMap<&'static str, (Arc<wgpu::Buffer>, u64)>,
}

struct PtsState {
    count: u32,
    out: Arc<wgpu::Buffer>,
    uni: wgpu::Buffer,
}

/// [shady.particle]: its own P, V and Life, kept from frame to frame (a ring of `cap` slots)
struct PartState {
    cap: u32,
    p: Arc<wgpu::Buffer>,
    v: Arc<wgpu::Buffer>,
    life: Arc<wgpu::Buffer>,
    uni: wgpu::Buffer,
    /// the next slot to fill, and the part of a particle owed from the last frame
    head: u32,
    carry: f32,
}

struct PrState {
    size: (u32, u32),
    view: wgpu::TextureView,
    depth: wgpu::TextureView,
    uni: wgpu::Buffer,
}

struct OutState {
    size: (u32, u32),
    psize: (u32, u32),
    target: wgpu::Texture,
    view: wgpu::TextureView,
    prev: wgpu::Texture,
    prev_view: wgpu::TextureView,
    readback: wgpu::Buffer,
    blit_uni: wgpu::Buffer,
    pbuf: wgpu::Buffer,
    plen: usize,
}

pub struct Gpu {
    dev: wgpu::Device,
    q: wgpu::Queue,
    errs: Arc<Mutex<Vec<String>>>,
    max_side: u32,
    sampler: wgpu::Sampler,
    dummy_view: wgpu::TextureView,
    dummy_buf: wgpu::Buffer,
    pic_bgl: wgpu::BindGroupLayout,
    pic_layout: wgpu::PipelineLayout,
    pic_pipes: HashMap<String, Result<wgpu::RenderPipeline, String>>,
    pts_bgl: wgpu::BindGroupLayout,
    pts_pipes: HashMap<usize, Result<wgpu::ComputePipeline, String>>,
    pts_layout: wgpu::PipelineLayout,
    pr_bgl: wgpu::BindGroupLayout,
    pr_pipe: wgpu::RenderPipeline,
    part_bgl: wgpu::BindGroupLayout,
    part_pipe: wgpu::ComputePipeline,
    parts: HashMap<u64, PartState>,
    /// [shady.pcloud]: (cloud number, P, Color)
    clouds: HashMap<u64, (u64, Arc<wgpu::Buffer>, Option<Arc<wgpu::Buffer>>)>,
    /// prender solid: opaque dots with a depth buffer
    pr_solid: wgpu::RenderPipeline,
    /// seconds since the last frame
    dt: f32,
    last_t: Option<f32>,
    blit_bgl: wgpu::BindGroupLayout,
    blit_pipe: wgpu::RenderPipeline,
    pts: HashMap<u64, PtsState>,
    prs: HashMap<(u64, u64), PrState>,
    outs: HashMap<u64, OutState>,
    t0: Instant,
}

fn bgl_entry(binding: u32, vis: wgpu::ShaderStages, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: vis, ty, count: None }
}

fn storage(read_only: bool) -> wgpu::BindingType {
    wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None }
}

fn uniform() -> wgpu::BindingType {
    wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }
}

fn texture() -> wgpu::BindingType {
    wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }
}

fn sampler() -> wgpu::BindingType {
    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)
}

const PTS_HEAD: &str = r#"
struct U { k: vec4f, s: vec4f, k2: vec4f }
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var<storage, read> pin: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> pout: array<vec4f>;
"#;

const PRENDER: &str = r#"
struct R { a: vec4f, b: vec4f }
@group(0) @binding(0) var<uniform> r: R;
@group(0) @binding(1) var<storage, read> P: array<vec4f>;
@group(0) @binding(2) var<storage, read> C: array<vec4f>;
@group(0) @binding(3) var<storage, read> L: array<vec4f>;
struct V { @builtin(position) pos: vec4f, @location(0) q: vec2f, @location(1) c: vec4f }
@vertex fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> V {
    var corners = array<vec2f, 6>(vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(-1.0, 1.0), vec2f(-1.0, 1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0));
    let q = corners[vi];
    let p = P[ii];
    var c = vec4f(1.0);
    if (r.a.z > 0.5) { c = C[ii]; }
    var o: V;
    // particles: dead ones aren't drawn, the rest fade as they age
    if (r.a.w > 0.5) {
        let l = L[ii].x;
        if (l < 0.0 || l >= 1.0) {
            o.pos = vec4f(2.0, 2.0, 2.0, 1.0);
            o.q = q;
            o.c = vec4f(0.0);
            return o;
        }
        c = vec4f(c.rgb * (1.0 - l) * min(l * 20.0, 1.0), c.a);
    }
    // perspective: the eye on +z, persp 1 / its distance; nearer dots are bigger
    var k = 1.0;
    if (r.b.z > 0.0) {
        let d = 1.0 - p.z * r.b.z;
        if (d < 0.05) {
            o.pos = vec4f(2.0, 2.0, 2.0, 1.0);
            o.q = q;
            o.c = vec4f(0.0);
            return o;
        }
        k = 1.0 / d;
    }
    let half = vec2f(r.a.x / r.b.x, r.a.x / r.b.y) * k;
    o.pos = vec4f(p.x / r.a.y * k + q.x * half.x, p.y * k + q.y * half.y, clamp(0.5 - p.z * 0.1, 0.0, 1.0), 1.0);
    o.q = q;
    o.c = c;
    return o;
}
@fragment fn fs(v: V) -> @location(0) vec4f {
    let d = length(v.q);
    if (d > 1.0) { discard; }
    let a = 1.0 - smoothstep(0.5, 1.0, d);
    return vec4f(v.c.rgb * a, a);
}
@fragment fn fs_solid(v: V) -> @location(0) vec4f {
    let d = dot(v.q, v.q);
    if (d > 1.0) { discard; }
    return vec4f(v.c.rgb * (1.0 - 0.35 * d), 1.0);
}
"#;

/// [shady.particle]: spawn `e.y` particles from slot `e.x` on, move the living ones
const PARTICLE: &str = r#"
struct U { k: vec4f, k2: vec4f, s: vec4f, e: vec4u }
// k: rate life speed gravity   k2: drag turb   s: t dt   e: head spawn emitters cap
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var<storage, read> pem: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> pp: array<vec4f>;
@group(0) @binding(3) var<storage, read_write> pv: array<vec4f>;
@group(0) @binding(4) var<storage, read_write> pl: array<vec4f>;
fn rnd(x: u32) -> f32 {
    var h = x * 747796405u + 2891336453u;
    h = ((h >> ((h >> 28u) + 4u)) ^ h) * 277803737u;
    h = (h >> 22u) ^ h;
    return f32(h) / 4294967295.0;
}
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) g: vec3u) {
    let i = g.x;
    let cap = u.e.w;
    if (i >= cap) { return; }
    let dt = u.s.y;
    if ((i + cap - u.e.x) % cap < u.e.y) {
        // born this frame, somewhere along the frame
        let seed = i * 9781u + u32(u.s.x * 977.0) * 6271u;
        var at = vec3f(0.0);
        if (u.e.z > 0u) {
            at = pem[min(u32(rnd(seed) * f32(u.e.z)), u.e.z - 1u)].xyz;
        }
        let z = rnd(seed + 1u) * 2.0 - 1.0;
        let a = rnd(seed + 2u) * 6.2831853;
        let r = sqrt(max(1.0 - z * z, 0.0));
        let d = vec3f(r * cos(a), r * sin(a), z) * (0.5 + 0.5 * rnd(seed + 3u)) * u.k.z;
        let born = rnd(seed + 4u) * dt;
        pp[i] = vec4f(at + d * born, 1.0);
        pv[i] = vec4f(d, 0.0);
        pl[i] = vec4f(born / max(u.k.y, 0.001), 0.0, 0.0, 0.0);
        return;
    }
    var l = pl[i].x;
    if (l < 0.0 || l >= 1.0) { return; }
    var q = pp[i].xyz;
    var v = pv[i].xyz;
    let s = q * 1.5 + vec3f(0.0, 0.0, u.s.x * 0.3);
    let turb = vec3f(snoise(s), snoise(s + vec3f(17.1, 3.3, 0.0)), snoise(s + vec3f(5.7, 31.7, 0.0)));
    v += (vec3f(0.0, u.k.w, 0.0) + turb * u.k2.y) * dt;
    v *= max(1.0 - u.k2.x * dt, 0.0);
    q += v * dt;
    l += dt / max(u.k.y, 0.001);
    pp[i] = vec4f(q, 1.0);
    pv[i] = vec4f(v, 0.0);
    pl[i] = vec4f(l, 0.0, 0.0, 0.0);
}
"#;

/// full size -> preview: a 4x4 average of bilinear taps over each preview pixel
const BLIT: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
@group(0) @binding(2) var<uniform> sz: vec4f;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let x = f32(i32(i & 1u) * 4 - 1);
    let y = f32(i32(i >> 1u) * 4 - 1);
    return vec4f(x, y, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    var c = vec4f(0.0);
    for (var j = 0; j < 4; j++) {
        for (var i = 0; i < 4; i++) {
            let o = (vec2f(f32(i), f32(j)) + 0.5) / 4.0 - 0.5;
            c += textureSampleLevel(src, smp, (pos.xy + o) / sz.xy, 0.0);
        }
    }
    return c / 16.0;
}
"#;

fn align256(n: u32) -> u32 {
    n.div_ceil(256) * 256
}

/// The preview size for a box `vw` wide: the render's shape, never bigger than the render.
pub fn preview_size(w: u32, h: u32, vw: u32) -> (u32, u32) {
    let pw = vw.clamp(1, PREVIEW).min(w);
    (pw, ((h as u64 * pw as u64 / w as u64) as u32).max(1))
}

impl Gpu {
    pub fn new() -> Result<Gpu, String> {
        let inst = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let ad = pollster::block_on(inst.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let lim = ad.limits();
        let max_side = MAX_SIDE.min(lim.max_texture_dimension_2d);
        let (dev, q) = pollster::block_on(ad.request_device(&wgpu::DeviceDescriptor {
            label: Some("shady"),
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: max_side,
                max_buffer_size: lim.max_buffer_size,
                max_storage_buffer_binding_size: lim.max_storage_buffer_binding_size,
                ..wgpu::Limits::default()
            },
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let errs: Arc<Mutex<Vec<String>>> = Default::default();
        let e2 = errs.clone();
        dev.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            let mut v = e2.lock().unwrap_or_else(|e| e.into_inner());
            if v.len() < 8 {
                v.push(e.to_string());
            }
        }));

        let smp = dev.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shady"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let dummy = dev.create_texture(&wgpu::TextureDescriptor {
            label: Some("shady dummy"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FMT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dummy_view = dummy.create_view(&Default::default());
        let dummy_buf = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("shady dummy"), size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });

        let fr = wgpu::ShaderStages::FRAGMENT;
        let mut e = vec![bgl_entry(0, fr, storage(true)), bgl_entry(1, fr, sampler())];
        for k in 0..MAX_TEX as u32 {
            e.push(bgl_entry(k + 2, fr, texture()));
        }
        let pic_bgl = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("shady pic"), entries: &e });
        let pic_layout = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("shady pic"), bind_group_layouts: &[Some(&pic_bgl)], immediate_size: 0 });

        let cs = wgpu::ShaderStages::COMPUTE;
        let pts_bgl = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shady pts"),
            entries: &[bgl_entry(0, cs, uniform()), bgl_entry(1, cs, storage(true)), bgl_entry(2, cs, storage(false))],
        });
        let pts_layout = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("shady pts"), bind_group_layouts: &[Some(&pts_bgl)], immediate_size: 0 });

        let vs = wgpu::ShaderStages::VERTEX;
        let pr_bgl = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shady prender"),
            entries: &[bgl_entry(0, vs, uniform()), bgl_entry(1, vs, storage(true)), bgl_entry(2, vs, storage(true)), bgl_entry(3, vs, storage(true))],
        });
        let pr_layout = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("shady prender"), bind_group_layouts: &[Some(&pr_bgl)], immediate_size: 0 });
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let pr_pipe = render_pipe(&dev, &pr_layout, PRENDER, Some(wgpu::BlendState { color: add, alpha: add }))?;
        let pr_solid = pipe_with(&dev, &pr_layout, PRENDER, None, "fs_solid", true)?;

        let part_bgl = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shady particle"),
            entries: &[
                bgl_entry(0, cs, uniform()),
                bgl_entry(1, cs, storage(true)),
                bgl_entry(2, cs, storage(false)),
                bgl_entry(3, cs, storage(false)),
                bgl_entry(4, cs, storage(false)),
            ],
        });
        let part_layout = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("shady particle"), bind_group_layouts: &[Some(&part_bgl)], immediate_size: 0 });
        let part_pipe = {
            let scope = dev.push_error_scope(wgpu::ErrorFilter::Validation);
            let m = dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("shady.particle"), source: wgpu::ShaderSource::Wgsl(format!("{}{}", PRELUDE, PARTICLE).into()) });
            let p = dev.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("shady.particle"),
                layout: Some(&part_layout),
                module: &m,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });
            if let Some(e) = pollster::block_on(scope.pop()) {
                return Err(format!("[shady.particle]: {}", e));
            }
            p
        };

        let blit_bgl = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shady blit"),
            entries: &[bgl_entry(0, fr, texture()), bgl_entry(1, fr, sampler()), bgl_entry(2, fr, uniform())],
        });
        let blit_layout = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("shady blit"), bind_group_layouts: &[Some(&blit_bgl)], immediate_size: 0 });
        let blit_pipe = render_pipe(&dev, &blit_layout, BLIT, None)?;

        Ok(Gpu {
            dev,
            q,
            errs,
            max_side,
            sampler: smp,
            dummy_view,
            dummy_buf,
            pic_bgl,
            pic_layout,
            pic_pipes: HashMap::new(),
            pts_bgl,
            pts_pipes: HashMap::new(),
            pts_layout,
            pr_bgl,
            pr_pipe,
            part_bgl,
            part_pipe,
            parts: HashMap::new(),
            clouds: HashMap::new(),
            pr_solid,
            dt: 1.0 / 60.0,
            last_t: None,
            blit_bgl,
            blit_pipe,
            pts: HashMap::new(),
            prs: HashMap::new(),
            outs: HashMap::new(),
            t0: Instant::now(),
        })
    }

    pub fn max_side(&self) -> u32 {
        self.max_side
    }

    /// One frame for every [shady.out]; false if there are none.
    pub fn frame(&mut self) -> bool {
        let outs = graph::outs();
        if outs.is_empty() {
            self.outs.clear();
            self.prs.clear();
            self.pts.clear();
            self.parts.clear();
            self.clouds.clear();
            self.last_t = None;
            return false;
        }
        let snap = graph::snapshot();
        // forget the GPU state of boxes that are gone
        self.outs.retain(|id, _| snap.contains_key(id));
        self.pts.retain(|id, _| snap.contains_key(id));
        self.parts.retain(|id, _| snap.contains_key(id));
        self.clouds.retain(|id, _| snap.contains_key(id));
        self.prs.retain(|(p, o), _| snap.contains_key(p) && snap.contains_key(o));
        let t = self.t0.elapsed().as_secs_f32();
        self.dt = self.last_t.map_or(1.0 / 60.0, |l| (t - l).clamp(0.0, 0.1));
        self.last_t = Some(t);
        let mut cooked = HashMap::new();
        for (id, fr) in outs {
            let start = Instant::now();
            let save = fr.lock().unwrap_or_else(|e| e.into_inner()).save.take();
            let r = self.out(&snap, id, &fr, t, &mut cooked, save);
            let errs: Vec<String> = std::mem::take(&mut *self.errs.lock().unwrap_or_else(|e| e.into_inner()));
            let mut f = fr.lock().unwrap_or_else(|e| e.into_inner());
            f.err = match r {
                Err(e) => e,
                Ok(()) => errs.into_iter().next().unwrap_or_default(),
            };
            f.ms = start.elapsed().as_secs_f32() * 1000.0;
        }
        true
    }

    fn out(&mut self, snap: &HashMap<u64, Snap>, id: u64, fr: &Arc<Mutex<Frame>>, t: f32, cooked: &mut HashMap<u64, Pts>, save: Option<String>) -> Result<(), String> {
        let Some(n) = snap.get(&id) else { return Ok(()) };
        let (w, h) = (n.size.0.clamp(1, self.max_side), n.size.1.clamp(1, self.max_side));
        let g = graph::gen(snap, n.inputs[0])?;
        self.ensure_out(id, w, h, preview_size(w, h, n.view));
        let mut enc = self.dev.create_command_encoder(&Default::default());

        // the points each [shady.prender] draws, drawn
        for &pr in &g.tex {
            let p = &snap[&pr];
            let pts = self.cook(snap, p.inputs[0], t, &mut enc, cooked, &mut vec![])?;
            self.prender(pr, id, w, h, &p.params, &pts, &mut enc);
        }

        let pipe = self.pic_pipe(&g.src)?;
        let p = graph::params(snap, &g, t, w, h);
        let o = self.outs.get_mut(&id).unwrap();
        if o.plen < p.len() {
            o.plen = p.len().next_power_of_two();
            o.pbuf = self.dev.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shady params"),
                size: (o.plen * 16) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        self.q.write_buffer(&o.pbuf, 0, bytemuck::cast_slice(&p));
        let mut entries = vec![
            wgpu::BindGroupEntry { binding: 0, resource: o.pbuf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
        ];
        for k in 0..MAX_TEX {
            let v = g.tex.get(k).and_then(|pr| self.prs.get(&(*pr, id))).map(|s| &s.view).unwrap_or(&self.dummy_view);
            entries.push(wgpu::BindGroupEntry { binding: k as u32 + 2, resource: wgpu::BindingResource::TextureView(v) });
        }
        let bg = self.dev.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("shady pic"), layout: &self.pic_bgl, entries: &entries });
        let o = &self.outs[&id];
        pass(&mut enc, &o.view, &pipe, &bg, 3, 1);

        // the preview
        let (pw, ph) = o.psize;
        self.q.write_buffer(&o.blit_uni, 0, bytemuck::cast_slice(&[pw as f32, ph as f32, w as f32, h as f32]));
        let bbg = self.dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shady blit"),
            layout: &self.blit_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&o.view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: o.blit_uni.as_entire_binding() },
            ],
        });
        pass(&mut enc, &o.prev_view, &self.blit_pipe, &bbg, 3, 1);
        copy_out(&mut enc, &o.prev, &o.readback, pw, ph);
        // a full-size picture to save
        let full = save.as_ref().map(|_| {
            let b = self.dev.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shady save"),
                size: (align256(w * 4) * h) as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            copy_out(&mut enc, &o.target, &b, w, h);
            b
        });
        self.q.submit([enc.finish()]);

        let rgba = read(&self.dev, &o.readback, pw, ph)?;
        {
            let mut f = fr.lock().unwrap_or_else(|e| e.into_inner());
            f.w = pw;
            f.h = ph;
            f.px.clear();
            f.px.extend(rgba.chunks_exact(4).map(|c| (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32));
            f.serial += 1;
        }
        if let (Some(path), Some(b)) = (save, full) {
            let rgba = read(&self.dev, &b, w, h)?;
            let fr = fr.clone();
            // PNG-encoding 8K takes a while: not on the render thread
            std::thread::spawn(move || {
                let r = write_png(&path, w, h, &rgba).map(|_| path.clone()).map_err(|e| format!("{}: {}", path, e));
                fr.lock().unwrap_or_else(|e| e.into_inner()).saved = Some(r);
            });
        }
        Ok(())
    }

    fn ensure_out(&mut self, id: u64, w: u32, h: u32, (pw, ph): (u32, u32)) {
        if self.outs.get(&id).is_some_and(|o| o.size == (w, h) && o.psize == (pw, ph)) {
            return;
        }
        let tex = |label, w, h, usage| {
            self.dev.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FMT,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        use wgpu::TextureUsages as U;
        let target = tex("shady out", w, h, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC);
        let prev = tex("shady preview", pw, ph, U::RENDER_ATTACHMENT | U::COPY_SRC);
        let readback = self.dev.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shady readback"),
            size: (align256(pw * 4) * ph) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let blit_uni = self.dev.create_buffer(&wgpu::BufferDescriptor { label: Some("shady blit"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let pbuf = self.dev.create_buffer(&wgpu::BufferDescriptor { label: Some("shady params"), size: 16 * 16, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let view = target.create_view(&Default::default());
        let prev_view = prev.create_view(&Default::default());
        self.outs.insert(id, OutState { size: (w, h), psize: (pw, ph), target, view, prev, prev_view, readback, blit_uni, pbuf, plen: 16 });
    }

    fn pic_pipe(&mut self, src: &str) -> Result<wgpu::RenderPipeline, String> {
        if !self.pic_pipes.contains_key(src) {
            if self.pic_pipes.len() > 64 {
                self.pic_pipes.clear();
            }
            let p = render_pipe(&self.dev, &self.pic_layout, src, None);
            self.pic_pipes.insert(src.to_string(), p);
        }
        self.pic_pipes[src].clone()
    }

    fn pts_pipe(&mut self, op: usize) -> Result<wgpu::ComputePipeline, String> {
        if !self.pts_pipes.contains_key(&op) {
            let src = format!(
                "{}{}\n@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) g: vec3u) {{\n    let i = g.x;\n    if (i >= u32(u.s.y)) {{ return; }}\n    {}\n}}\n",
                PTS_HEAD, PRELUDE, OPS[op].code
            );
            let scope = self.dev.push_error_scope(wgpu::ErrorFilter::Validation);
            let m = self.dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(OPS[op].name), source: wgpu::ShaderSource::Wgsl(src.into()) });
            let p = self.dev.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(OPS[op].name),
                layout: Some(&self.pts_layout),
                module: &m,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });
            let r = match pollster::block_on(scope.pop()) {
                Some(e) => Err(format!("[{}]: {}", OPS[op].name, e)),
                None => Ok(p),
            };
            self.pts_pipes.insert(op, r);
        }
        self.pts_pipes[&op].clone()
    }

    /// The points out of box `id`, cooked once a frame.
    fn cook(&mut self, snap: &HashMap<u64, Snap>, id: Option<u64>, t: f32, enc: &mut wgpu::CommandEncoder, cooked: &mut HashMap<u64, Pts>, stack: &mut Vec<u64>) -> Result<Pts, String> {
        let Some(id) = id else { return Ok(Pts::default()) };
        if let Some(c) = cooked.get(&id) {
            return Ok(c.clone());
        }
        if stack.contains(&id) {
            return Err("a loop in the points network".into());
        }
        let Some(n) = snap.get(&id) else { return Ok(Pts::default()) };
        let o = &OPS[n.op];
        if o.fam != Fam::Pts {
            return Err(format!("points go into [shady.prender] and point boxes; [{}] doesn't give points", o.name));
        }
        stack.push(id);
        let input = if o.handles > 0 { self.cook(snap, n.inputs[0], t, enc, cooked, stack)? } else { Pts::default() };
        stack.pop();
        let prm = |k: usize| n.params.get(k).copied().unwrap_or(0.0);
        if o.name == "shady.particle" {
            return Ok(self.particle(id, n, t, &input, enc, cooked));
        }
        if o.name == "shady.pcloud" {
            return Ok(self.pcloud(id, n, cooked));
        }
        let count = if o.handles == 0 { gen_count(o, &n.params).min(MAX_POINTS as u64) as u32 } else { input.count };
        let mut attrs = input.attrs.clone();
        if count > 0 {
            let pipe = self.pts_pipe(n.op)?;
            let st = self.pts.entry(id).or_insert_with(|| PtsState {
                count: 0,
                out: Arc::new(self.dev.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false })),
                uni: self.dev.create_buffer(&wgpu::BufferDescriptor { label: Some("shady pts"), size: 48, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            });
            if st.count != count {
                st.count = count;
                st.out = Arc::new(self.dev.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(o.name),
                    size: count as u64 * 16,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                }));
            }
            let u = [prm(0), prm(1), prm(2), prm(3), t, count as f32, 0.0, 0.0, prm(4), prm(5), prm(6), prm(7)];
            self.q.write_buffer(&st.uni, 0, bytemuck::cast_slice(&u));
            let pin = input.attrs.get("P").map(|(b, _)| b.as_entire_binding()).unwrap_or(self.dummy_buf.as_entire_binding());
            let bg = self.dev.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(o.name),
                layout: &self.pts_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: st.uni.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: pin },
                    wgpu::BindGroupEntry { binding: 2, resource: st.out.as_entire_binding() },
                ],
            });
            {
                let mut cp = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(o.name), timestamp_writes: None });
                cp.set_pipeline(&pipe);
                cp.set_bind_group(0, &bg, &[]);
                cp.dispatch_workgroups(count.div_ceil(64), 1, 1);
            }
            attrs.insert(o.writes, (st.out.clone(), id));
        }
        Ok(done(id, Pts { count, attrs }, cooked))
    }

    /// [shady.pcloud]: its cloud on the GPU (uploaded when a new one is loaded).
    fn pcloud(&mut self, id: u64, n: &Snap, cooked: &mut HashMap<u64, Pts>) -> Pts {
        use wgpu::util::DeviceExt;
        let Some(c) = &n.cloud else {
            self.clouds.remove(&id);
            return done(id, Pts::default(), cooked);
        };
        if self.clouds.get(&id).is_none_or(|s| s.0 != c.0) {
            let up = |label: &str, d: &[[f32; 4]]| {
                Arc::new(self.dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytemuck::cast_slice(d), usage: wgpu::BufferUsages::STORAGE }))
            };
            let p = up("shady.pcloud P", &c.1.p);
            let col = c.1.c.as_ref().map(|k| up("shady.pcloud Color", k));
            self.clouds.insert(id, (c.0, p, col));
        }
        let (_, p, col) = &self.clouds[&id];
        let mut attrs = BTreeMap::new();
        attrs.insert("P", (p.clone(), id));
        if let Some(k) = col {
            attrs.insert("Color", (k.clone(), id));
        }
        done(id, Pts { count: c.1.p.len() as u32, attrs }, cooked)
    }

    /// One step of [shady.particle].
    fn particle(&mut self, id: u64, n: &Snap, t: f32, input: &Pts, enc: &mut wgpu::CommandEncoder, cooked: &mut HashMap<u64, Pts>) -> Pts {
        let prm = |k: usize| n.params.get(k).copied().unwrap_or(0.0);
        let cap = (prm(6).max(1.0) as u64).min(MAX_POINTS as u64) as u32;
        let dev = &self.dev;
        let buf = |label: &str, fill: Option<f32>| {
            let b = dev.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: cap as u64 * 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: fill.is_some() });
            if let Some(f) = fill {
                b.slice(..).get_mapped_range_mut().map(|mut m| m.copy_from_slice(bytemuck::cast_slice(&vec![f; cap as usize * 4]))).ok();
                b.unmap();
            }
            Arc::new(b)
        };
        if self.parts.get(&id).is_none_or(|s| s.cap != cap) {
            // every slot starts dead (Life 2)
            let st = PartState {
                cap,
                p: buf("shady.particle P", None),
                v: buf("shady.particle V", None),
                life: buf("shady.particle Life", Some(2.0)),
                uni: dev.create_buffer(&wgpu::BufferDescriptor { label: Some("shady.particle"), size: 64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
                head: 0,
                carry: 0.0,
            };
            self.parts.insert(id, st);
        }
        let dt = self.dt;
        let st = self.parts.get_mut(&id).unwrap();
        let want = prm(0).max(0.0) * dt + st.carry;
        let spawn = (want.floor() as u64).min(cap as u64) as u32;
        st.carry = (want - spawn as f32).min(1.0);
        let emitters = if input.attrs.contains_key("P") { input.count } else { 0 };
        let f = |x: f32| x.to_bits();
        let u: [u32; 16] = [
            f(prm(0)), f(prm(1)), f(prm(2)), f(prm(3)),
            f(prm(4)), f(prm(5)), 0, 0,
            f(t), f(dt), 0, 0,
            st.head, spawn, emitters, cap,
        ];
        st.head = (st.head + spawn) % cap;
        self.q.write_buffer(&st.uni, 0, bytemuck::cast_slice(&u));
        let pem = input.attrs.get("P").filter(|_| emitters > 0).map(|(b, _)| b.as_entire_binding()).unwrap_or(self.dummy_buf.as_entire_binding());
        let bg = self.dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shady.particle"),
            layout: &self.part_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: st.uni.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: pem },
                wgpu::BindGroupEntry { binding: 2, resource: st.p.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: st.v.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: st.life.as_entire_binding() },
            ],
        });
        {
            let mut cp = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("shady.particle"), timestamp_writes: None });
            cp.set_pipeline(&self.part_pipe);
            cp.set_bind_group(0, &bg, &[]);
            cp.dispatch_workgroups(cap.div_ceil(64), 1, 1);
        }
        // the particles are their own points: the emitter's attributes don't pass through
        let mut attrs = BTreeMap::new();
        attrs.insert("P", (st.p.clone(), id));
        attrs.insert("V", (st.v.clone(), id));
        attrs.insert("Life", (st.life.clone(), id));
        done(id, Pts { count: cap, attrs }, cooked)
    }

    fn prender(&mut self, pr: u64, out: u64, w: u32, h: u32, params: &[f32], pts: &Pts, enc: &mut wgpu::CommandEncoder) {
        let prm = |k: usize, d: f32| params.get(k).copied().unwrap_or(d);
        let (size, persp, solid) = (prm(0, 6.0), prm(1, 0.0).max(0.0), prm(2, 0.0) > 0.5);
        let st = self.prs.entry((pr, out)).or_insert_with(|| PrState {
            size: (0, 0),
            view: self.dummy_view.clone(),
            depth: self.dummy_view.clone(),
            uni: self.dev.create_buffer(&wgpu::BufferDescriptor { label: Some("shady prender"), size: 32, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
        });
        if st.size != (w, h) {
            st.size = (w, h);
            let t = self.dev.create_texture(&wgpu::TextureDescriptor {
                label: Some("shady prender"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FMT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            st.view = t.create_view(&Default::default());
            let d = self.dev.create_texture(&wgpu::TextureDescriptor {
                label: Some("shady prender depth"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            st.depth = d.create_view(&Default::default());
        }
        let p = pts.attrs.get("P");
        let c = pts.attrs.get("Color");
        let life = pts.attrs.get("Life");
        // size: pixels at 1080 high, so a patch looks the same at any size
        let u = [size.max(0.5) * h as f32 / 1080.0, w as f32 / h as f32, c.is_some() as u32 as f32, life.is_some() as u32 as f32, w as f32, h as f32, persp, 0.0];
        self.q.write_buffer(&st.uni, 0, bytemuck::cast_slice(&u));
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shady prender"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &st.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: solid.then(|| wgpu::RenderPassDepthStencilAttachment {
                view: &st.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let (Some((p, _)), true) = (p, pts.count > 0) {
            let c = c.map(|(b, _)| b).unwrap_or(p);
            let bg = self.dev.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shady prender"),
                layout: &self.pr_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: st.uni.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: p.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: c.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: life.map(|(b, _)| b).unwrap_or(p).as_entire_binding() },
                ],
            });
            rp.set_pipeline(if solid { &self.pr_solid } else { &self.pr_pipe });
            rp.set_bind_group(0, &bg, &[]);
            rp.draw(0..6, 0..pts.count);
        }
    }
}

/// Note what a points box made ("P new, V (r)") and keep its points for this frame.
fn done(id: u64, p: Pts, cooked: &mut HashMap<u64, Pts>) -> Pts {
    let info = format!(
        "{} points: {}",
        p.count,
        p.attrs.iter().map(|(k, (_, from))| format!("{} {}", k, if *from == id { "new" } else { "(r)" })).collect::<Vec<_>>().join(", ")
    );
    graph::set_info(id, &info);
    cooked.insert(id, p.clone());
    p
}

fn render_pipe(dev: &wgpu::Device, layout: &wgpu::PipelineLayout, src: &str, blend: Option<wgpu::BlendState>) -> Result<wgpu::RenderPipeline, String> {
    pipe_with(dev, layout, src, blend, "fs", false)
}

const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

fn pipe_with(dev: &wgpu::Device, layout: &wgpu::PipelineLayout, src: &str, blend: Option<wgpu::BlendState>, fs: &str, depth: bool) -> Result<wgpu::RenderPipeline, String> {
    let scope = dev.push_error_scope(wgpu::ErrorFilter::Validation);
    let m = dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("shady"), source: wgpu::ShaderSource::Wgsl(src.into()) });
    let p = dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("shady"),
        layout: Some(layout),
        vertex: wgpu::VertexState { module: &m, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: depth.then(|| wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &m,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format: FMT, blend, write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    });
    match pollster::block_on(scope.pop()) {
        Some(e) => Err(e.to_string()),
        None => Ok(p),
    }
}

fn pass(enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, pipe: &wgpu::RenderPipeline, bg: &wgpu::BindGroup, verts: u32, inst: u32) {
    let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("shady"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    rp.set_pipeline(pipe);
    rp.set_bind_group(0, bg, &[]);
    rp.draw(0..verts, 0..inst);
}

fn copy_out(enc: &mut wgpu::CommandEncoder, tex: &wgpu::Texture, buf: &wgpu::Buffer, w: u32, h: u32) {
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(align256(w * 4)), rows_per_image: Some(h) } },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
}

/// RGBA rows out of a padded readback buffer (after the submit that fills it).
fn read(dev: &wgpu::Device, buf: &wgpu::Buffer, w: u32, h: u32) -> Result<Vec<u8>, String> {
    let s = buf.slice(..);
    s.map_async(wgpu::MapMode::Read, |_| {});
    dev.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    {
        let data = s.get_mapped_range().map_err(|e| format!("{:?}", e))?;
        let row = align256(w * 4) as usize;
        for y in 0..h as usize {
            out.extend_from_slice(&data[y * row..y * row + w as usize * 4]);
        }
    }
    buf.unmap();
    Ok(out)
}

pub fn write_png(path: &str, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|c| [c[0], c[1], c[2]]).collect();
    let mut wr = e.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(&rgb).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn preview_sizes() {
        assert_eq!(super::preview_size(1920, 1080, 320), (320, 180));
        assert_eq!(super::preview_size(7680, 4320, 480), (480, 270));
        assert_eq!(super::preview_size(1080, 1920, 320), (320, 568));
        assert_eq!(super::preview_size(200, 100, 320), (200, 100));
    }
}
