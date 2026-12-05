//! A small software renderer: an ARGB framebuffer with antialiased lines and
//! Liberation Mono text, uploaded to SDL as one streaming texture per frame.

use std::collections::HashMap;

pub type Color = u32;

pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    0xff00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}

/// The framebuffer.  Drawing calls take logical coordinates (`w` x `h`); the pixels are
/// `s` times as many each way (`pw` x `ph`): s = 2 on high-DPI screens, where everything is
/// drawn at twice the resolution (text rasterized at the bigger size, so it stays sharp).
pub struct Fb {
    pub w: i32,
    pub h: i32,
    /// physical size and scale
    pub pw: i32,
    pub ph: i32,
    pub s: i32,
    pub px: Vec<u32>,
    /// clip rectangle x0, y0, x1, y1 (exclusive), physical
    clip: (i32, i32, i32, i32),
}

/// Blend `src` over `dst` with coverage `a` in 0..=256.
#[inline]
fn mix(dst: u32, src: u32, a: u32) -> u32 {
    let na = 256 - a;
    let rb = ((dst & 0x00ff_00ff) * na + (src & 0x00ff_00ff) * a) >> 8;
    let g = ((dst & 0x0000_ff00) * na + (src & 0x0000_ff00) * a) >> 8;
    0xff00_0000 | (rb & 0x00ff_00ff) | (g & 0x0000_ff00)
}

impl Fb {
    pub fn new(pw: i32, ph: i32) -> Fb {
        let mut f = Fb { w: 0, h: 0, pw: 0, ph: 0, s: 1, px: vec![], clip: (0, 0, 0, 0) };
        f.resize(pw, ph, 1);
        f
    }
    /// `pw` x `ph` pixels at scale `s`.
    pub fn resize(&mut self, pw: i32, ph: i32, s: i32) {
        let s = s.max(1);
        self.s = s;
        self.pw = pw.max(1);
        self.ph = ph.max(1);
        self.w = self.pw / s;
        self.h = self.ph / s;
        self.px = vec![0; (self.pw * self.ph) as usize];
        self.clip = (0, 0, self.pw, self.ph);
    }
    pub fn set_clip(&mut self, x: i32, y: i32, w: i32, h: i32) {
        let s = self.s;
        self.clip = ((x * s).max(0), (y * s).max(0), ((x + w) * s).min(self.pw), ((y + h) * s).min(self.ph));
    }
    pub fn no_clip(&mut self) {
        self.clip = (0, 0, self.pw, self.ph);
    }
    /// The clip in force (physical pixels), to put back with `restore_clip`.
    pub fn clip_rect(&self) -> (i32, i32, i32, i32) {
        self.clip
    }
    pub fn restore_clip(&mut self, c: (i32, i32, i32, i32)) {
        self.clip = c;
    }
    /// Narrow the clip to the logical rectangle, inside the clip already in force.
    pub fn narrow_clip(&mut self, x: i32, y: i32, w: i32, h: i32) {
        let (a0, b0, a1, b1) = self.clip;
        self.set_clip(x, y, w, h);
        let (c0, d0, c1, d1) = self.clip;
        self.clip = (a0.max(c0), b0.max(d0), a1.min(c1), b1.min(d1));
    }
    /// A logical point (pixel centres at integers) in physical pixels.
    #[inline]
    fn pt(&self, v: f32) -> f32 {
        v * self.s as f32 + (self.s - 1) as f32 / 2.0
    }
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: u32 slice reinterpreted as bytes, same allocation and length * 4
        unsafe { std::slice::from_raw_parts(self.px.as_ptr() as *const u8, self.px.len() * 4) }
    }
    #[inline]
    fn blend(&mut self, x: i32, y: i32, c: Color, a: f32) {
        self.blend_i(x, y, c, (a * 256.0) as i32);
    }
    #[inline]
    fn blend_i(&mut self, x: i32, y: i32, c: Color, a: i32) {
        let (x0, y0, x1, y1) = self.clip;
        if x < x0 || y < y0 || x >= x1 || y >= y1 || a <= 0 {
            return;
        }
        let i = (y * self.pw + x) as usize;
        self.px[i] = if a >= 256 { c } else { mix(self.px[i], c, a as u32) };
    }
    /// Draw an ARGB image (`sw` x `sh`) scaled into the logical rectangle (nearest pixel).
    pub fn blit(&mut self, x: i32, y: i32, w: i32, h: i32, src: &[u32], sw: usize, sh: usize) {
        let s = self.s;
        let (x, y, w, h) = (x * s, y * s, w * s, h * s);
        if w <= 0 || h <= 0 || sw == 0 || sh == 0 || src.len() < sw * sh {
            return;
        }
        let (cx0, cy0, cx1, cy1) = self.clip;
        for yy in y.max(cy0)..(y + h).min(cy1) {
            let sy = ((yy - y) as usize * sh / h as usize).min(sh - 1);
            let row = (yy * self.pw) as usize;
            for xx in x.max(cx0)..(x + w).min(cx1) {
                let sx = ((xx - x) as usize * sw / w as usize).min(sw - 1);
                self.px[row + xx as usize] = src[sy * sw + sx];
            }
        }
    }
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color) {
        let s = self.s;
        let (x, y, w, h) = (x * s, y * s, w * s, h * s);
        let (cx0, cy0, cx1, cy1) = self.clip;
        let (x0, y0) = (x.max(cx0), y.max(cy0));
        let (x1, y1) = ((x + w).min(cx1), (y + h).min(cy1));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for yy in y0..y1 {
            let row = (yy * self.pw) as usize;
            self.px[row + x0 as usize..row + x1 as usize].fill(c);
        }
    }
    pub fn fill_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color, a: f32) {
        let s = self.s;
        let (x, y, w, h) = (x * s, y * s, w * s, h * s);
        let (cx0, cy0, cx1, cy1) = self.clip;
        for yy in y.max(cy0)..(y + h).min(cy1) {
            for xx in x.max(cx0)..(x + w).min(cx1) {
                self.blend(xx, yy, c, a);
            }
        }
    }
    pub fn clear(&mut self, c: Color) {
        self.px.fill(c);
    }
    /// Outline of thickness `t`, drawn inside the rectangle.
    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color, t: i32) {
        self.fill(x, y, w, t, c);
        self.fill(x, y + h - t, w, t, c);
        self.fill(x, y, t, h, c);
        self.fill(x + w - t, y, t, h, c);
    }
    pub fn dashed_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color, t: i32) {
        let d = 4 * t;
        let mut i = 0;
        while i < w {
            let l = d.min(w - i);
            self.fill(x + i, y, l, t, c);
            self.fill(x + i, y + h - t, l, t, c);
            i += 2 * d;
        }
        let mut i = 0;
        while i < h {
            let l = d.min(h - i);
            self.fill(x, y + i, t, l, c);
            self.fill(x + w - t, y + i, t, l, c);
            i += 2 * d;
        }
    }
    /// A dashed outline whose dashes run around the rectangle (clockwise), shifted by
    /// `phase` pixels: animate `phase` for "marching ants".
    #[allow(clippy::too_many_arguments)]
    pub fn marching_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color, t: i32, phase: i32) {
        let d = 4 * t;
        let on = |u: i32| (u - phase).rem_euclid(2 * d) < d;
        // top, right, bottom (right to left), left (bottom to top): one continuous path
        for k in 0..w {
            if on(k) {
                self.fill(x + k, y, 1, t, c);
            }
        }
        for k in 0..h {
            if on(w + k) {
                self.fill(x + w - t, y + k, t, 1, c);
            }
        }
        for k in 0..w {
            if on(w + h + k) {
                self.fill(x + w - 1 - k, y + h - t, 1, t, c);
            }
        }
        for k in 0..h {
            if on(2 * w + h + k) {
                self.fill(x, y + h - 1 - k, t, 1, c);
            }
        }
    }
    /// Antialiased line of width `wd` between pixel centres.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, wd: f32) {
        self.line_alpha(x0, y0, x1, y1, c, wd, 1.0);
    }
    /// The same, `alpha` opaque.
    #[allow(clippy::too_many_arguments)]
    pub fn line_alpha(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, wd: f32, alpha: f32) {
        let (x0, y0, x1, y1, wd) = (self.pt(x0), self.pt(y0), self.pt(x1), self.pt(y1), wd * self.s as f32);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let hw = wd / 2.0;
        if dx.abs() < 1e-3 && dy.abs() < 1e-3 {
            return;
        }
        let steep = dy.abs() > dx.abs();
        // walk the major axis, cover a short span across it
        let (a0, b0, a1, b1) = if steep { (y0, x0, y1, x1) } else { (x0, y0, x1, y1) };
        let (a0, b0, a1, b1) = if a0 > a1 { (a1, b1, a0, b0) } else { (a0, b0, a1, b1) };
        // even widths: centre between pixels so a straight line covers whole pixels
        // (a 2 px line on a pixel centre would draw as grey-white-grey, i.e. two thin lines)
        let even = (wd.round() as i32) % 2 == 0 && (wd - wd.round()).abs() < 1e-3;
        let (b0, b1) = if even { (b0 + 0.5, b1 + 0.5) } else { (b0, b1) };
        let k = (b1 - b0) / (a1 - a0);
        let scale = (1.0 + k * k).sqrt().recip();
        let (lo, hi) = (a0.round() as i32, a1.round() as i32);
        let (cl0, cl1) = if steep { (self.clip.1, self.clip.3) } else { (self.clip.0, self.clip.2) };
        for a in lo.max(cl0 - 1)..=hi.min(cl1) {
            let b = b0 + k * (a as f32 - a0);
            let span = (hw + 1.5) / scale;
            for bb in (b - span).floor() as i32..=(b + span).ceil() as i32 {
                let d = (bb as f32 - b).abs() * scale;
                let cov = (hw + 0.5 - d).clamp(0.0, 1.0) * alpha;
                if cov > 0.0 {
                    if steep {
                        self.blend(bb, a, c, cov);
                    } else {
                        self.blend(a, bb, c, cov);
                    }
                }
            }
        }
    }
    /// A diamond centred on (cx, cy) with half-width `hw` and half-height `hh`; filled with
    /// coverage-weighted edges, or outlined with 1 px lines.
    pub fn diamond(&mut self, cx: f32, cy: f32, hw: f32, hh: f32, c: Color, filled: bool) {
        if filled {
            // edges, not pixel centres: scale plainly
            let k = self.s as f32;
            let (cx, cy, hw, hh) = (cx * k, cy * k, hw * k, hh * k);
            for row in (cy - hh).floor() as i32..(cy + hh).ceil() as i32 {
                let yy = row as f32 + 0.5;
                let half = hw * (1.0 - (yy - cy).abs() / hh);
                if half <= 0.0 {
                    continue;
                }
                let (l, r) = (cx - half, cx + half);
                for px in l.floor() as i32..=r.ceil() as i32 {
                    let cov = ((px as f32 + 1.0).min(r) - (px as f32).max(l)).clamp(0.0, 1.0);
                    self.blend(px, row, c, cov);
                }
            }
        } else {
            // pixel centres are at integers for line(): shift by half a pixel
            let (x, y) = (cx - 0.5, cy - 0.5);
            let p = [(x, y - hh), (x + hw, y), (x, y + hh), (x - hw, y)];
            for k in 0..4 {
                let (a, b) = (p[k], p[(k + 1) % 4]);
                self.line(a.0, a.1, b.0, b.1, c, 1.0);
            }
        }
    }
    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: Color, filled: bool, wd: f32) {
        let k = self.s as f32;
        let (cx, cy, r, wd) = (self.pt(cx), self.pt(cy), r * k, wd * k);
        let ext = r + wd + 1.0;
        for y in (cy - ext).floor() as i32..=(cy + ext).ceil() as i32 {
            for x in (cx - ext).floor() as i32..=(cx + ext).ceil() as i32 {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                let cov = if filled { r + 0.5 - d } else { wd / 2.0 + 0.5 - (d - r).abs() };
                self.blend(x, y, c, cov.clamp(0.0, 1.0));
            }
        }
    }
}

const FONT_PATHS: &[&str] = &[
    "/usr/share/fonts/TTF/liberation/LiberationMono-Regular.ttf",
    "/usr/share/fonts/TTF/LiberationMono-Regular.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
    "/usr/share/fonts/truetype/liberation2/LiberationMono-Regular.ttf",
    "/usr/share/fonts/liberation-mono/LiberationMono-Regular.ttf",
    "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
];

const DEJAVU_PATHS: &[&str] = &[
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
    "/usr/local/share/fonts/dejavu/DejaVuSansMono.ttf",
];

/// Liberation Mono on a fixed character grid (Pd's font metrics: 7x16 at zoom 1), with
/// DejaVu Sans Mono for the characters it lacks (arrows, box drawing, symbols: shell
/// prompts in [term]).  Both ship with rpd's Windows / macOS / Linux packages.
pub struct Font {
    font: fontdue::Font,
    fallback: Option<fontdue::Font>,
    cache: HashMap<(char, i32), (fontdue::Metrics, Vec<u8>)>,
}

/// A font file next to the program (Windows, Linux tarball), in the app's Resources
/// (macOS) or in the source tree's macbuild/fonts.
fn shipped(name: &str) -> Vec<String> {
    let mut v = vec![];
    if let Some(d) = crate::paths::exe_dir() {
        for f in [name.to_string(), format!("fonts/{}", name), format!("../Resources/{}", name)] {
            v.push(d.join(f).to_string_lossy().into_owned());
        }
    }
    v.push(format!("{}/macbuild/fonts/{}", env!("CARGO_MANIFEST_DIR"), name));
    v
}

fn load_dejavu() -> Option<fontdue::Font> {
    let mut cands = shipped("DejaVuSansMono.ttf");
    cands.extend(DEJAVU_PATHS.iter().map(|p| p.to_string()));
    #[cfg(windows)]
    {
        let win = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        cands.push(format!("{}\\Fonts\\DejaVuSansMono.ttf", win));
    }
    #[cfg(target_os = "macos")]
    cands.push("/Library/Fonts/DejaVuSansMono.ttf".into());
    let path = cands.into_iter().find(|p| std::path::Path::new(p).is_file())?;
    let data = std::fs::read(path).ok()?;
    fontdue::Font::from_bytes(data, fontdue::FontSettings::default()).ok()
}

pub const CW: i32 = 7;
pub const LH: i32 = 16;

impl Font {
    /// The editor font: Liberation Mono with DejaVu Sans Mono for what it lacks, or, with
    /// `dejavu_only` (the display setting), DejaVu Sans Mono for everything.
    pub fn load(dejavu_only: bool) -> Result<Font, String> {
        if dejavu_only {
            if let Some(font) = load_dejavu() {
                return Ok(Font { font, fallback: None, cache: HashMap::new() });
            }
        }
        // next to the program first (the Windows build ships the font there), then the system
        let mut cands: Vec<String> = shipped("LiberationMono-Regular.ttf");
        cands.extend(FONT_PATHS.iter().map(|p| p.to_string()));
        #[cfg(windows)]
        {
            let win = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
            for f in ["LiberationMono-Regular.ttf", "consola.ttf", "cour.ttf"] {
                cands.push(format!("{}\\Fonts\\{}", win, f));
            }
        }
        let mut path = cands.into_iter().find(|p| std::path::Path::new(p).is_file());
        #[cfg(target_os = "macos")]
        for p in ["/Library/Fonts/LiberationMono-Regular.ttf", "/System/Library/Fonts/Supplemental/Courier New.ttf"] {
            if path.is_none() && std::path::Path::new(p).is_file() {
                path = Some(p.to_string());
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if path.is_none() {
            // ask fontconfig
            if let Ok(o) = std::process::Command::new("fc-match").args(["-f", "%{file}", "Liberation Mono"]).output() {
                let p = String::from_utf8_lossy(&o.stdout).to_string();
                if std::path::Path::new(&p).is_file() {
                    path = Some(p);
                }
            }
        }
        let fallback = load_dejavu();
        let Some(path) = path else {
            // no Liberation Mono: DejaVu Sans Mono alone
            let font = fallback.ok_or("no font found: install liberation-fonts-ttf or dejavu-fonts-ttf")?;
            return Ok(Font { font, fallback: None, cache: HashMap::new() });
        };
        let data = std::fs::read(&path).map_err(|e| format!("{}: {}", path, e))?;
        let font = fontdue::Font::from_bytes(data, fontdue::FontSettings::default()).map_err(|e| e.to_string())?;
        Ok(Font { font, fallback, cache: HashMap::new() })
    }

    /// A character's bitmap: from Liberation Mono, or DejaVu Sans Mono when it lacks it.
    fn raster(&self, ch: char, px: f32) -> (fontdue::Metrics, Vec<u8>) {
        if self.font.lookup_glyph_index(ch) == 0 {
            if let Some(f) = self.fallback.as_ref().filter(|f| f.lookup_glyph_index(ch) != 0) {
                return f.rasterize(ch, px);
            }
        }
        self.font.rasterize(ch, px)
    }

    /// Draw one line of text with its cell grid starting at (x, y), at zoom `z`.
    pub fn text(&mut self, fb: &mut Fb, x: i32, y: i32, s: &str, c: Color, z: i32) {
        self.text_alpha(fb, x, y, s, c, z, 1.0);
    }

    /// Text whose capitals are centred on `cy` (box text: each line's capitals sit in the
    /// middle of its space).
    pub fn text_mid(&mut self, fb: &mut Fb, x: i32, cy: f32, s: &str, c: Color, z: i32) {
        self.text_capmid(fb, x, cy, s, c, z, false);
    }

    /// Text whose capitals/digits are centred on `cy`, drawn with crisper (contrast-boosted)
    /// edges: for short values in small boxes.
    pub fn text_mid_sharp(&mut self, fb: &mut Fb, x: i32, cy: f32, s: &str, c: Color, z: i32) {
        self.text_capmid(fb, x, cy, s, c, z, true);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_capmid(&mut self, fb: &mut Fb, x: i32, cy: f32, s: &str, c: Color, z: i32, sharp: bool) {
        // in physical pixels
        let (x, cy, z) = (x * fb.s, cy * fb.s as f32, z * fb.s);
        let px = 12.0 * z as f32;
        let cap = self.glyph(('H', z), px).0.height as f32;
        let base = (cy + cap / 2.0).round() as i32;
        for (i, ch) in s.chars().enumerate() {
            if ch == ' ' {
                continue;
            }
            let (m, bmp) = self.glyph((ch, z), px);
            let gx = x + i as i32 * CW * z + m.xmin;
            let gy = base - m.height as i32 - m.ymin;
            for row in 0..m.height {
                for col in 0..m.width {
                    // steepen the coverage ramp: faint fringe pixels drop out, stems go solid
                    let a = bmp[row * m.width + col] as i32;
                    let a = if sharp { ((a - 48) * 256 / 160).clamp(0, 256) } else { a + (a >> 7) };
                    if a > 0 {
                        fb.blend_i(gx + col as i32, gy + row as i32, c, a);
                    }
                }
            }
        }
    }

    /// Rasterize printable ASCII at zoom `z` ahead of time (the first frames then don't stall
    /// while holding the engine lock).
    pub fn warm(&mut self, z: i32) {
        let px = 12.0 * z as f32;
        for ch in (33u8..127).map(|b| b as char).chain("•…~".chars()) {
            self.glyph((ch, z), px);
        }
    }

    fn glyph(&mut self, key: (char, i32), px: f32) -> &(fontdue::Metrics, Vec<u8>) {
        if !self.cache.contains_key(&key) {
            let g = self.raster(key.0, px);
            self.cache.insert(key, g);
        }
        &self.cache[&key]
    }

    /// Text in a grid of `cw` x `lh` cells (logical pixels) at font size `size` (logical
    /// pixels): for [term], whose font size is its own.
    #[allow(clippy::too_many_arguments)]
    pub fn text_cells(&mut self, fb: &mut Fb, x: i32, y: i32, s: &str, c: Color, size: f32, cw: i32, lh: i32) {
        let k = fb.s;
        let (x, y, cw, lh) = (x * k, y * k, cw * k, lh * k);
        let px = size * k as f32;
        // cache keys for sizes are negative (zoom levels are positive)
        let zkey = -((px * 4.0).round() as i32).max(1);
        let lm = self.font.horizontal_line_metrics(px);
        let (asc, desc) = lm.map(|m| (m.ascent, m.descent)).unwrap_or((px * 0.8, -px * 0.2));
        let base = y as f32 + (lh as f32 - (asc - desc)) / 2.0 + asc;
        for (i, ch) in s.chars().enumerate() {
            if ch == ' ' {
                continue;
            }
            let (m, bmp) = self.glyph((ch, zkey), px).clone();
            let gx = x + i as i32 * cw + m.xmin;
            let gy = base.round() as i32 - m.height as i32 - m.ymin;
            for row in 0..m.height {
                for col in 0..m.width {
                    let a = bmp[row * m.width + col] as i32;
                    if a > 0 {
                        fb.blend_i(gx + col as i32, gy + row as i32, c, a + (a >> 7));
                    }
                }
            }
        }
    }

    /// Text at opacity `alpha` (0..1).
    #[allow(clippy::too_many_arguments)]
    pub fn text_alpha(&mut self, fb: &mut Fb, x: i32, y: i32, s: &str, c: Color, z: i32, alpha: f32) {
        // in physical pixels
        let (x, y, z) = (x * fb.s, y * fb.s, z * fb.s);
        let am = (alpha.clamp(0.0, 1.0) * 256.0) as i32;
        let px = 12.0 * z as f32;
        let lm = self.font.horizontal_line_metrics(px);
        let (asc, desc) = lm.map(|m| (m.ascent, m.descent)).unwrap_or((px * 0.8, -px * 0.2));
        let base = y as f32 + ((LH * z) as f32 - (asc - desc)) / 2.0 + asc;
        for (i, ch) in s.chars().enumerate() {
            if ch == ' ' {
                continue;
            }
            let key = (ch, z);
            if !self.cache.contains_key(&key) {
                let g = self.raster(ch, px);
                self.cache.insert(key, g);
            }
            let (m, bmp) = &self.cache[&key];
            let gx = x + i as i32 * CW * z + m.xmin;
            let gy = base.round() as i32 - m.height as i32 - m.ymin;
            for row in 0..m.height {
                for col in 0..m.width {
                    let a = bmp[row * m.width + col] as i32;
                    if a > 0 {
                        fb.blend_i(gx + col as i32, gy + row as i32, c, ((a + (a >> 7)) * am) >> 8);
                    }
                }
            }
        }
    }
}
