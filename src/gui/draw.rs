//! A small software renderer: an ARGB framebuffer with antialiased lines and
//! Liberation Mono text, uploaded to SDL as one streaming texture per frame.

use std::collections::HashMap;

pub type Color = u32;

pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    0xff00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}

pub struct Fb {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
    /// clip rectangle x0, y0, x1, y1 (exclusive)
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
    pub fn new(w: i32, h: i32) -> Fb {
        Fb { w, h, px: vec![0; (w * h).max(1) as usize], clip: (0, 0, w, h) }
    }
    pub fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.px = vec![0; (w * h).max(1) as usize];
        self.clip = (0, 0, w, h);
    }
    pub fn set_clip(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.clip = (x.max(0), y.max(0), (x + w).min(self.w), (y + h).min(self.h));
    }
    pub fn no_clip(&mut self) {
        self.clip = (0, 0, self.w, self.h);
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
        let i = (y * self.w + x) as usize;
        self.px[i] = if a >= 256 { c } else { mix(self.px[i], c, a as u32) };
    }
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color) {
        let (cx0, cy0, cx1, cy1) = self.clip;
        let (x0, y0) = (x.max(cx0), y.max(cy0));
        let (x1, y1) = ((x + w).min(cx1), (y + h).min(cy1));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for yy in y0..y1 {
            let row = (yy * self.w) as usize;
            self.px[row + x0 as usize..row + x1 as usize].fill(c);
        }
    }
    pub fn fill_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color, a: f32) {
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
    /// Antialiased line of width `wd` between pixel centres.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, wd: f32) {
        self.line_alpha(x0, y0, x1, y1, c, wd, 1.0);
    }
    /// The same, `alpha` opaque.
    #[allow(clippy::too_many_arguments)]
    pub fn line_alpha(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, wd: f32, alpha: f32) {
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

/// Liberation Mono on a fixed character grid (Pd's font metrics: 7x16 at zoom 1).
pub struct Font {
    font: fontdue::Font,
    cache: HashMap<(char, i32), (fontdue::Metrics, Vec<u8>)>,
}

pub const CW: i32 = 7;
pub const LH: i32 = 16;

impl Font {
    pub fn load() -> Result<Font, String> {
        let mut path = FONT_PATHS.iter().map(|p| p.to_string()).find(|p| std::path::Path::new(p).is_file());
        if path.is_none() {
            // ask fontconfig
            if let Ok(o) = std::process::Command::new("fc-match").args(["-f", "%{file}", "Liberation Mono"]).output() {
                let p = String::from_utf8_lossy(&o.stdout).to_string();
                if std::path::Path::new(&p).is_file() {
                    path = Some(p);
                }
            }
        }
        let path = path.ok_or("Liberation Mono not found (install liberation-fonts-ttf)")?;
        let data = std::fs::read(&path).map_err(|e| format!("{}: {}", path, e))?;
        let font = fontdue::Font::from_bytes(data, fontdue::FontSettings::default()).map_err(|e| e.to_string())?;
        Ok(Font { font, cache: HashMap::new() })
    }

    /// Draw one line of text with its cell grid starting at (x, y), at zoom `z`.
    pub fn text(&mut self, fb: &mut Fb, x: i32, y: i32, s: &str, c: Color, z: i32) {
        self.text_alpha(fb, x, y, s, c, z, 1.0);
    }

    /// Text whose capitals/digits are centred on `cy`, drawn with crisper (contrast-boosted)
    /// edges: for short values in small boxes.
    pub fn text_mid_sharp(&mut self, fb: &mut Fb, x: i32, cy: f32, s: &str, c: Color, z: i32) {
        let px = 12.0 * z as f32;
        let cap = self.glyph(('0', z), px).0.height as f32;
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
                    let a = ((a - 48) * 256 / 160).clamp(0, 256);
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
            let g = self.font.rasterize(key.0, px);
            self.cache.insert(key, g);
        }
        &self.cache[&key]
    }

    /// Text at opacity `alpha` (0..1).
    #[allow(clippy::too_many_arguments)]
    pub fn text_alpha(&mut self, fb: &mut Fb, x: i32, y: i32, s: &str, c: Color, z: i32, alpha: f32) {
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
                let g = self.font.rasterize(ch, px);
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
