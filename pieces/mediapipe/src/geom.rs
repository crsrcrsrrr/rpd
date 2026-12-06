//! The geometry of MediaPipe's graphs, ported from its calculators: SSD anchors
//! (SsdAnchorsCalculator), detection decoding (TensorsToDetectionsCalculator), weighted
//! non-maximum suppression (NonMaxSuppressionCalculator), letterbox removal, the rotated
//! regions the landmark models look at (DetectionsToRects / AlignmentPointsRects /
//! RectTransformation / *LandmarksToRect) and the crop that feeds them (ImageToTensor).
//!
//! Coordinates are normalized to the image (0..1) unless said otherwise.

use std::f32::consts::PI;

/// An RGB picture, 3 bytes a pixel, row by row.
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    pub x: f32,
    pub y: f32,
}

/// SsdAnchorsCalculator with fixed_anchor_size, aspect ratio 1 and the interpolated scale:
/// two anchors a cell per layer, layers with the same stride sharing one grid.
pub fn anchors(input: usize, strides: &[usize]) -> Vec<Anchor> {
    let mut v = vec![];
    let mut l = 0;
    while l < strides.len() {
        let mut per_cell = 0;
        let mut k = l;
        while k < strides.len() && strides[k] == strides[l] {
            per_cell += 2;
            k += 1;
        }
        let n = input.div_ceil(strides[l]);
        for y in 0..n {
            for x in 0..n {
                for _ in 0..per_cell {
                    v.push(Anchor { x: (x as f32 + 0.5) / n as f32, y: (y as f32 + 0.5) / n as f32 });
                }
            }
        }
        l = k;
    }
    v
}

#[derive(Clone, Debug)]
pub struct Detection {
    pub score: f32,
    /// box: centre and size
    pub xc: f32,
    pub yc: f32,
    pub w: f32,
    pub h: f32,
    pub kp: Vec<(f32, f32)>,
}

pub fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// Decode raw boxes (`coords` values each: box, then keypoint x y pairs) and scores into
/// detections above `min_score`, in the model input's normalized space.
pub fn decode(raw: &[f32], scores: &[f32], anchors: &[Anchor], coords: usize, nkp: usize, scale: f32, min_score: f32) -> Vec<Detection> {
    let mut out = vec![];
    for (i, a) in anchors.iter().enumerate() {
        let s = sigmoid(scores[i].clamp(-100.0, 100.0));
        if s < min_score {
            continue;
        }
        let r = &raw[i * coords..(i + 1) * coords];
        let kp = (0..nkp).map(|k| (r[4 + 2 * k] / scale + a.x, r[5 + 2 * k] / scale + a.y)).collect();
        out.push(Detection { score: s, xc: r[0] / scale + a.x, yc: r[1] / scale + a.y, w: r[2] / scale, h: r[3] / scale, kp });
    }
    out
}

fn iou(a: &Detection, b: &Detection) -> f32 {
    let (ax0, ay0, ax1, ay1) = (a.xc - a.w / 2.0, a.yc - a.h / 2.0, a.xc + a.w / 2.0, a.yc + a.h / 2.0);
    let (bx0, by0, bx1, by1) = (b.xc - b.w / 2.0, b.yc - b.h / 2.0, b.xc + b.w / 2.0, b.yc + b.h / 2.0);
    let iw = (ax1.min(bx1) - ax0.max(bx0)).max(0.0);
    let ih = (ay1.min(by1) - ay0.max(by0)).max(0.0);
    let i = iw * ih;
    let u = a.w * a.h + b.w * b.h - i;
    if u <= 0.0 {
        0.0
    } else {
        i / u
    }
}

/// Weighted non-maximum suppression: each kept detection is the score-weighted mean of the
/// ones overlapping it by more than `thresh` (IoU), with the best score.
pub fn nms(mut d: Vec<Detection>, thresh: f32, max: usize) -> Vec<Detection> {
    d.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut out = vec![];
    while !d.is_empty() && out.len() < max {
        let top = d[0].clone();
        let (near, rest): (Vec<Detection>, Vec<Detection>) = d.into_iter().partition(|x| iou(&top, x) > thresh);
        d = rest;
        let tot: f32 = near.iter().map(|x| x.score).sum();
        let mut m = top.clone();
        if near.len() > 1 && tot > 0.0 {
            let wsum = |f: &dyn Fn(&Detection) -> f32| near.iter().map(|x| f(x) * x.score).sum::<f32>() / tot;
            // MediaPipe averages the corners
            let x0 = wsum(&|x| x.xc - x.w / 2.0);
            let y0 = wsum(&|x| x.yc - x.h / 2.0);
            let x1 = wsum(&|x| x.xc + x.w / 2.0);
            let y1 = wsum(&|x| x.yc + x.h / 2.0);
            (m.xc, m.yc, m.w, m.h) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, x1 - x0, y1 - y0);
            for k in 0..m.kp.len() {
                m.kp[k] = (wsum(&|x| x.kp[k].0), wsum(&|x| x.kp[k].1));
            }
        }
        out.push(m);
    }
    out
}

/// The square the detector saw when the image (w x h) was letterboxed into it: map its
/// normalized coordinates back to the image's.
pub fn unletterbox(d: &mut Detection, w: usize, h: usize) {
    let s = w.max(h) as f32;
    let (px, py) = ((s - w as f32) / 2.0 / s, (s - h as f32) / 2.0 / s);
    let (sx, sy) = (s / w as f32, s / h as f32);
    let f = |x: f32, y: f32| ((x - px) * sx, (y - py) * sy);
    (d.xc, d.yc) = f(d.xc, d.yc);
    d.w *= sx;
    d.h *= sy;
    for k in d.kp.iter_mut() {
        *k = f(k.0, k.1);
    }
}

/// A rotated rectangle: centre and size normalized to the image, rotation in radians.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub xc: f32,
    pub yc: f32,
    pub w: f32,
    pub h: f32,
    pub rot: f32,
}

pub fn norm_angle(a: f32) -> f32 {
    a - 2.0 * PI * ((a + PI) / (2.0 * PI)).floor()
}

/// The rotation that turns the line a -> b (pixels) to `target` (radians).
fn rotation(a: (f32, f32), b: (f32, f32), target: f32) -> f32 {
    norm_angle(target - (-(b.1 - a.1)).atan2(b.0 - a.0))
}

/// DetectionsToRects: the detection's box, turned so its keypoints `i` -> `j` point at
/// `target`.
pub fn det_rect(d: &Detection, i: usize, j: usize, target: f32, w: usize, h: usize) -> Rect {
    let (w, h) = (w as f32, h as f32);
    let rot = rotation((d.kp[i].0 * w, d.kp[i].1 * h), (d.kp[j].0 * w, d.kp[j].1 * h), target);
    Rect { xc: d.xc, yc: d.yc, w: d.w, h: d.h, rot }
}

/// AlignmentPointsRects: a square centred on point `c` reaching to point `s`, turned so
/// c -> s points at `target`.
pub fn align_rect(c: (f32, f32), s: (f32, f32), target: f32, w: usize, h: usize) -> Rect {
    let (wf, hf) = (w as f32, h as f32);
    let (cx, cy, sx, sy) = (c.0 * wf, c.1 * hf, s.0 * wf, s.1 * hf);
    let size = 2.0 * ((sx - cx).powi(2) + (sy - cy).powi(2)).sqrt();
    let rot = rotation((cx, cy), (sx, sy), target);
    Rect { xc: c.0, yc: c.1, w: size / wf, h: size / hf, rot }
}

/// RectTransformation: shift (in the rect's own turned frame, by its size), square it on
/// its long side, scale.
pub fn transform(r: Rect, scale: f32, shift_y: f32, w: usize, h: usize) -> Rect {
    let (wf, hf) = (w as f32, h as f32);
    let mut r = r;
    let (s, c) = r.rot.sin_cos();
    if r.rot == 0.0 {
        r.yc += r.h * shift_y;
    } else {
        r.xc += (-hf * r.h * shift_y * s) / wf;
        r.yc += (hf * r.h * shift_y * c) / hf;
    }
    let long = (r.w * wf).max(r.h * hf);
    r.w = long / wf * scale;
    r.h = long / hf * scale;
    r
}

/// The rect around `pts` (normalized) in the frame turned by `rot` (as
/// HandLandmarksToRect / FaceLandmarksToRect do).
pub fn bound_rect(pts: &[(f32, f32)], rot: f32, w: usize, h: usize) -> Rect {
    let (wf, hf) = (w as f32, h as f32);
    let p: Vec<(f32, f32)> = pts.iter().map(|q| (q.0 * wf, q.1 * hf)).collect();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for q in &p {
        (x0, y0, x1, y1) = (x0.min(q.0), y0.min(q.1), x1.max(q.0), y1.max(q.1));
    }
    let (ax, ay) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (s, c) = (-rot).sin_cos();
    let (mut u0, mut v0, mut u1, mut v1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for q in &p {
        let (dx, dy) = (q.0 - ax, q.1 - ay);
        let (u, v) = (dx * c - dy * s, dx * s + dy * c);
        (u0, v0, u1, v1) = (u0.min(u), v0.min(v), u1.max(u), v1.max(v));
    }
    let (pu, pv) = ((u0 + u1) / 2.0, (v0 + v1) / 2.0);
    let (s, c) = rot.sin_cos();
    let (cx, cy) = (pu * c - pv * s + ax, pu * s + pv * c + ay);
    Rect { xc: cx / wf, yc: cy / hf, w: (u1 - u0) / wf, h: (v1 - v0) / hf, rot }
}

/// Rotation for a landmark line a -> b (normalized points) to `target`.
pub fn lm_rotation(a: (f32, f32), b: (f32, f32), target: f32, w: usize, h: usize) -> f32 {
    let (wf, hf) = (w as f32, h as f32);
    rotation((a.0 * wf, a.1 * hf), (b.0 * wf, b.1 * hf), target)
}

/// How a crop fills what lies outside the image (MediaPipe's detectors ask for Zero, its
/// landmark models get the default, Replicate: the nearest edge pixel).
#[derive(Clone, Copy, PartialEq)]
pub enum Border {
    Zero,
    Replicate,
}

/// ImageToTensor: the region `r` of `img` resampled (bilinear) to `n` x `n`, as floats
/// lo..hi, RGB interleaved (NHWC) or planar (`chw`).
pub fn crop(img: &Image, r: &Rect, n: usize, lo: f32, hi: f32, chw: bool, border: Border, out: &mut Vec<f32>) {
    out.clear();
    out.resize(n * n * 3, lo);
    let (wf, hf) = (img.w as f32, img.h as f32);
    let (rw, rh) = (r.w * wf, r.h * hf);
    let (s, c) = r.rot.sin_cos();
    let (cx, cy) = (r.xc * wf, r.yc * hf);
    let k = (hi - lo) / 255.0;
    let (mw, mh) = (img.w as isize - 1, img.h as isize - 1);
    let at = |x: isize, y: isize, ch: usize| -> f32 {
        if border == Border::Replicate {
            img.px[(y.clamp(0, mh) as usize * img.w + x.clamp(0, mw) as usize) * 3 + ch] as f32
        } else if x < 0 || y < 0 || x > mw || y > mh {
            0.0
        } else {
            img.px[(y as usize * img.w + x as usize) * 3 + ch] as f32
        }
    };
    for v in 0..n {
        for u in 0..n {
            // as OpenCV's warpAffine with MediaPipe's matrix: output pixel u is the rect's
            // corner + u / n of its side (no half-pixel centring)
            let (px, py) = ((u as f32 / n as f32 - 0.5) * rw, (v as f32 / n as f32 - 0.5) * rh);
            let (x, y) = (cx + px * c - py * s, cy + px * s + py * c);
            let (fx, fy) = (x.floor(), y.floor());
            let (ax, ay) = (x - fx, y - fy);
            let (ix, iy) = (fx as isize, fy as isize);
            for ch in 0..3 {
                let p = at(ix, iy, ch) * (1.0 - ax) * (1.0 - ay)
                    + at(ix + 1, iy, ch) * ax * (1.0 - ay)
                    + at(ix, iy + 1, ch) * (1.0 - ax) * ay
                    + at(ix + 1, iy + 1, ch) * ax * ay;
                let o = if chw { ch * n * n + v * n + u } else { (v * n + u) * 3 + ch };
                out[o] = lo + p * k;
            }
        }
    }
}

/// The square a detector sees: the whole image letterboxed (centred, zero padded).
pub fn letterbox(img: &Image) -> Rect {
    let s = img.w.max(img.h) as f32;
    Rect { xc: 0.5, yc: 0.5, w: s / img.w as f32, h: s / img.h as f32, rot: 0.0 }
}

/// LandmarkProjection: a point in the crop (normalized 0..1) back into the image.
pub fn project(r: &Rect, x: f32, y: f32) -> (f32, f32) {
    let (s, c) = r.rot.sin_cos();
    let (x, y) = (x - 0.5, y - 0.5);
    (r.xc + (x * c - y * s) * r.w, r.yc + (x * s + y * c) * r.h)
}

/// Overlap of two rects' axis-aligned bounds (IoU), for telling tracked from new objects.
pub fn rect_iou(a: &Rect, b: &Rect) -> f32 {
    let f = |r: &Rect| Detection { score: 0.0, xc: r.xc, yc: r.yc, w: r.w, h: r.h, kp: vec![] };
    iou(&f(a), &f(b))
}
