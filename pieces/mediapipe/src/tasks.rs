//! MediaPipe's vision tasks (hand landmarker + gesture recognizer, pose landmarker, face
//! landmarker + blendshapes) on ONNX conversions of its own models, run with tract.
//!
//! Each task is detector -> rotated crop -> landmark model, as MediaPipe's graphs do; when
//! tracking (a camera or video, not a still image) the next frame's crop comes from this
//! frame's landmarks, and the detector only runs while fewer than the wanted number of
//! objects are being tracked.  Parameters follow the graphs in mediapipe/tasks/cc/vision.

use crate::geom::*;
use std::f32::consts::PI;
use tract_onnx::prelude::*;

type Plan = std::sync::Arc<tract_onnx::tract_core::plan::SimplePlan<TypedFact, Box<dyn TypedOp>>>;

/// A model, ready to run.
pub struct Net {
    plan: Plan,
}

impl Net {
    pub fn load(bytes: &[u8], shapes: &[&[usize]]) -> TractResult<Net> {
        let mut m = tract_onnx::onnx().model_for_read(&mut std::io::Cursor::new(bytes))?;
        for (i, s) in shapes.iter().enumerate() {
            m = m.with_input_fact(i, f32::fact(*s).into())?;
        }
        Ok(Net { plan: m.into_optimized()?.into_runnable()? })
    }

    /// Run on `ins` (shape, data) and get every output flattened, in the model's order.
    pub fn run(&self, ins: &[(&[usize], &[f32])]) -> TractResult<Vec<Vec<f32>>> {
        let ins: TVec<TValue> = ins.iter().map(|(s, d)| Ok(Tensor::from_shape(s, d)?.into_tvalue())).collect::<TractResult<_>>()?;
        let out = self.plan.run(ins)?;
        out.iter().map(|t| Ok(t.view().as_slice::<f32>()?.to_vec())).collect()
    }
}

macro_rules! model {
    ($f:literal) => {
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/models/", $f))
    };
}

/// A point: x y (normalized to the image), z (same scale as x).
pub type P3 = [f32; 3];

// ---------------------------------------------------------------- hands

pub const GESTURES: [&str; 8] = ["none", "closed_fist", "open_palm", "pointing_up", "thumb_down", "thumb_up", "victory", "i_love_you"];

pub struct Hand {
    /// "left" or "right"
    pub side: &'static str,
    /// how sure of the side, 0.5..1
    pub side_score: f32,
    /// presence, 0..1
    pub score: f32,
    pub lm: Vec<P3>,
    /// metres, centred on the hand
    pub world: Vec<P3>,
    /// best gesture and its score (when gestures are on)
    pub gesture: Option<(usize, f32)>,
    pub rect: Rect,
}

pub struct Hands {
    det: Net,
    lm: Net,
    embed: Option<(Net, Net)>,
    anchors: Vec<Anchor>,
    pub max: usize,
    tracked: Vec<Rect>,
    buf: Vec<f32>,
}

impl Hands {
    pub fn new(gestures: bool) -> TractResult<Hands> {
        let embed = if gestures {
            Some((
                Net::load(model!("gesture_embedder.onnx"), &[&[1, 21, 3], &[1, 1], &[1, 21, 3]])?,
                Net::load(model!("canned_gesture_classifier.onnx"), &[&[1, 128]])?,
            ))
        } else {
            None
        };
        Ok(Hands {
            det: Net::load(model!("hand_detector.onnx"), &[&[1, 192, 192, 3]])?,
            lm: Net::load(model!("hand_landmarks_detector.onnx"), &[&[1, 224, 224, 3]])?,
            embed,
            anchors: anchors(192, &[8, 16, 16, 16]),
            max: 2,
            tracked: vec![],
            buf: vec![],
        })
    }

    pub fn gestures_on(&self) -> bool {
        self.embed.is_some()
    }

    /// The palms in `img` as hand regions.
    fn palms(&mut self, img: &Image) -> TractResult<Vec<Rect>> {
        crop(img, &letterbox(img), 192, 0.0, 1.0, false, Border::Zero, &mut self.buf);
        let o = self.det.run(&[(&[1, 192, 192, 3], &self.buf)])?;
        let d = decode(&o[0], &o[1], &self.anchors, 18, 7, 192.0, 0.5);
        Ok(nms(d, 0.3, self.max)
            .into_iter()
            .map(|mut d| {
                unletterbox(&mut d, img.w, img.h);
                transform(det_rect(&d, 0, 2, PI / 2.0, img.w, img.h), 2.6, -0.5, img.w, img.h)
            })
            .collect())
    }

    /// Find the hands in `img`; `track`: a frame of a sequence (keep following them).
    pub fn run(&mut self, img: &Image, track: bool) -> TractResult<Vec<Hand>> {
        let mut rects = if track { std::mem::take(&mut self.tracked) } else { vec![] };
        if rects.len() < self.max {
            for p in self.palms(img)? {
                if rects.len() < self.max && rects.iter().all(|r| rect_iou(r, &p) < 0.5) {
                    rects.push(p);
                }
            }
        }
        let mut hands = vec![];
        for r in rects {
            crop(img, &r, 224, 0.0, 1.0, false, Border::Replicate, &mut self.buf);
            let o = self.lm.run(&[(&[1, 224, 224, 3], &self.buf)])?;
            let score = o[1][0];
            if score < 0.5 {
                continue;
            }
            let lm: Vec<P3> = (0..21)
                .map(|k| {
                    let (x, y) = project(&r, o[0][3 * k] / 224.0, o[0][3 * k + 1] / 224.0);
                    [x, y, o[0][3 * k + 2] / 224.0 / 0.4 * r.w]
                })
                .collect();
            let (s, c) = r.rot.sin_cos();
            let world: Vec<P3> = (0..21)
                .map(|k| {
                    let (x, y, z) = (o[3][3 * k], o[3][3 * k + 1], o[3][3 * k + 2]);
                    [x * c - y * s, x * s + y * c, z]
                })
                .collect();
            let right = o[2][0];
            let (side, side_score) = if right > 0.5 { ("right", right) } else { ("left", 1.0 - right) };
            // the next frame's region (HandLandmarksToRect + RectTransformation)
            let mid = |a: usize, b: usize| ((lm[a][0] + lm[b][0]) / 2.0, (lm[a][1] + lm[b][1]) / 2.0);
            let im = mid(5, 13);
            let m9 = (lm[9][0], lm[9][1]);
            let top = ((im.0 + m9.0) / 2.0, (im.1 + m9.1) / 2.0);
            let rot = lm_rotation((lm[0][0], lm[0][1]), top, PI / 2.0, img.w, img.h);
            let pts: Vec<(f32, f32)> = [0, 1, 2, 3, 5, 6, 9, 10, 13, 14, 17, 18].iter().map(|&k| (lm[k][0], lm[k][1])).collect();
            let next = transform(bound_rect(&pts, rot, img.w, img.h), 2.0, -0.1, img.w, img.h);
            hands.push(Hand { side, side_score, score, lm, world, gesture: None, rect: next });
        }
        // two regions on one hand: keep the surer
        hands.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut kept: Vec<Hand> = vec![];
        for h in hands {
            if kept.iter().all(|k| rect_iou(&k.rect, &h.rect) < 0.5) {
                kept.push(h);
            }
        }
        if let Some((e, c)) = &self.embed {
            for h in kept.iter_mut() {
                h.gesture = Some(gesture(e, c, h, img)?);
            }
        }
        self.tracked = if track { kept.iter().map(|h| h.rect).collect() } else { vec![] };
        Ok(kept)
    }
}

/// LandmarksToMatrix with object normalization: relative to point 0, over the larger side
/// of the points' bounds.
fn object_norm(p: &[P3]) -> Vec<f32> {
    let o = p[0];
    let q: Vec<P3> = p.iter().map(|v| [v[0] - o[0], v[1] - o[1], v[2] - o[2]]).collect();
    // (MediaPipe starts the maxima at the smallest positive float)
    let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN_POSITIVE, f32::MAX, f32::MIN_POSITIVE);
    for v in &q {
        (x0, x1, y0, y1) = (x0.min(v[0]), x1.max(v[0]), y0.min(v[1]), y1.max(v[1]));
    }
    let s = (x1 - x0).max(y1 - y0) + 1e-5;
    q.iter().flat_map(|v| [v[0] / s, v[1] / s, v[2] / s]).collect()
}

fn gesture(e: &Net, c: &Net, h: &Hand, img: &Image) -> TractResult<(usize, f32)> {
    // image landmarks in the image's aspect first (NormalizeLandmarkAspectRatio)
    let m = img.w.max(img.h) as f32;
    let (sx, sy) = (img.w as f32 / m, img.h as f32 / m);
    let lm: Vec<P3> = h.lm.iter().map(|p| [(p[0] - 0.5) * sx + 0.5, (p[1] - 0.5) * sy + 0.5, p[2]]).collect();
    let lm = object_norm(&lm);
    let world = object_norm(&h.world);
    let right = if h.side == "right" { h.side_score } else { 1.0 - h.side_score };
    let emb = e.run(&[(&[1, 21, 3], &lm), (&[1, 1], &[right]), (&[1, 21, 3], &world)])?;
    let p = c.run(&[(&[1, 128], &emb[0])])?;
    let (k, v) = p[0].iter().enumerate().fold((0, f32::MIN), |b, (k, &v)| if v > b.1 { (k, v) } else { b });
    Ok((k, v))
}

// ---------------------------------------------------------------- pose

pub struct Body {
    pub score: f32,
    /// 33 points: x y z, and visibility / presence 0..1
    pub lm: Vec<P3>,
    pub vis: Vec<f32>,
    pub pres: Vec<f32>,
    pub world: Vec<P3>,
}

pub struct Pose {
    det: Net,
    lm: Net,
    anchors: Vec<Anchor>,
    tracked: Option<Rect>,
    buf: Vec<f32>,
}

impl Pose {
    pub fn new() -> TractResult<Pose> {
        Ok(Pose {
            det: Net::load(model!("pose_detector.onnx"), &[&[1, 224, 224, 3]])?,
            lm: Net::load(model!("pose_landmarks_detector.onnx"), &[&[1, 256, 256, 3]])?,
            anchors: anchors(224, &[8, 16, 32, 32, 32]),
            tracked: None,
            buf: vec![],
        })
    }

    pub fn run(&mut self, img: &Image, track: bool) -> TractResult<Vec<Body>> {
        let r = match self.tracked.take().filter(|_| track) {
            Some(r) => r,
            None => {
                crop(img, &letterbox(img), 224, -1.0, 1.0, false, Border::Zero, &mut self.buf);
                let o = self.det.run(&[(&[1, 224, 224, 3], &self.buf)])?;
                let d = decode(&o[0], &o[1], &self.anchors, 12, 4, 224.0, 0.5);
                let Some(mut d) = nms(d, 0.3, 1).into_iter().next() else { return Ok(vec![]) };
                unletterbox(&mut d, img.w, img.h);
                transform(align_rect(d.kp[0], d.kp[1], PI / 2.0, img.w, img.h), 1.25, 0.0, img.w, img.h)
            }
        };
        crop(img, &r, 256, 0.0, 1.0, false, Border::Replicate, &mut self.buf);
        let o = self.lm.run(&[(&[1, 256, 256, 3], &self.buf)])?;
        let score = o[1][0];
        if score < 0.5 {
            return Ok(vec![]);
        }
        let v = &o[0];
        // landmarks in the crop (0..1), refined from the heatmap (RefineLandmarksFromHeatmap)
        let crop_xy: Vec<(f32, f32)> = (0..39).map(|k| refine(&o[3], k, v[5 * k] / 256.0, v[5 * k + 1] / 256.0)).collect();
        let pt = |k: usize| {
            let (x, y) = project(&r, crop_xy[k].0, crop_xy[k].1);
            [x, y, v[5 * k + 2] / 256.0 * r.w]
        };
        let lm: Vec<P3> = (0..33).map(pt).collect();
        let vis = (0..33).map(|k| sigmoid(v[5 * k + 3])).collect();
        let pres = (0..33).map(|k| sigmoid(v[5 * k + 4])).collect();
        let (s, c) = r.rot.sin_cos();
        let world = (0..33)
            .map(|k| {
                let (x, y, z) = (o[4][3 * k], o[4][3 * k + 1], o[4][3 * k + 2]);
                [x * c - y * s, x * s + y * c, z]
            })
            .collect();
        if track {
            let (a, b) = (pt(33), pt(34));
            self.tracked = Some(transform(align_rect((a[0], a[1]), (b[0], b[1]), PI / 2.0, img.w, img.h), 1.25, 0.0, img.w, img.h));
        }
        Ok(vec![Body { score, lm, vis, pres, world }])
    }
}

/// RefineLandmarksFromHeatmap (kernel 7, min confidence 0.5): the heatmap-weighted mean
/// around landmark `k`'s cell of the 64 x 64 x 39 heatmap, if it is sure enough there.
fn refine(hm: &[f32], k: usize, x: f32, y: f32) -> (f32, f32) {
    const N: usize = 64;
    const C: usize = 39;
    let (cx, cy) = ((x * N as f32) as isize, (y * N as f32) as isize);
    if cx < 0 || cy < 0 || cx >= N as isize || cy >= N as isize {
        return (x, y);
    }
    let (c0, c1) = ((cx - 3).max(0) as usize, ((cx + 4) as usize).min(N));
    let (r0, r1) = ((cy - 3).max(0) as usize, ((cy + 4) as usize).min(N));
    let (mut sum, mut wc, mut wr, mut max) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for row in r0..r1 {
        for col in c0..c1 {
            let c = sigmoid(hm[(row * N + col) * C + k]);
            sum += c;
            max = max.max(c);
            wc += col as f32 * c;
            wr += row as f32 * c;
        }
    }
    if max >= 0.5 && sum > 0.0 {
        (wc / sum / N as f32, wr / sum / N as f32)
    } else {
        (x, y)
    }
}

// ---------------------------------------------------------------- face

pub const BLENDSHAPES: [&str; 52] = [
    "_neutral", "browDownLeft", "browDownRight", "browInnerUp", "browOuterUpLeft", "browOuterUpRight", "cheekPuff",
    "cheekSquintLeft", "cheekSquintRight", "eyeBlinkLeft", "eyeBlinkRight", "eyeLookDownLeft", "eyeLookDownRight",
    "eyeLookInLeft", "eyeLookInRight", "eyeLookOutLeft", "eyeLookOutRight", "eyeLookUpLeft", "eyeLookUpRight",
    "eyeSquintLeft", "eyeSquintRight", "eyeWideLeft", "eyeWideRight", "jawForward", "jawLeft", "jawOpen", "jawRight",
    "mouthClose", "mouthDimpleLeft", "mouthDimpleRight", "mouthFrownLeft", "mouthFrownRight", "mouthFunnel", "mouthLeft",
    "mouthLowerDownLeft", "mouthLowerDownRight", "mouthPressLeft", "mouthPressRight", "mouthPucker", "mouthRight",
    "mouthRollLower", "mouthRollUpper", "mouthShrugLower", "mouthShrugUpper", "mouthSmileLeft", "mouthSmileRight",
    "mouthStretchLeft", "mouthStretchRight", "mouthUpperUpLeft", "mouthUpperUpRight", "noseSneerLeft", "noseSneerRight",
];

/// The landmarks the blendshape model reads (face_blendshapes_graph.cc kLandmarksSubsetIdxs).
const BLEND_IDX: [usize; 146] = [
    0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65, 66, 67, 70, 78, 80, 81, 82, 84, 87,
    88, 91, 93, 95, 103, 105, 107, 109, 127, 132, 133, 136, 144, 145, 146, 148, 149, 150, 152, 153, 154, 155, 157, 158, 159, 160,
    161, 162, 163, 168, 172, 173, 176, 178, 181, 185, 191, 195, 197, 234, 246, 249, 251, 263, 267, 269, 270, 276, 282, 283, 284,
    285, 288, 291, 293, 295, 296, 297, 300, 308, 310, 311, 312, 314, 317, 318, 321, 323, 324, 332, 334, 336, 338, 356, 361, 362,
    365, 373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385, 386, 387, 388, 389, 390, 397, 398, 400, 402, 405, 409, 415, 454,
    466, 468, 469, 470, 471, 472, 473, 474, 475, 476, 477,
];

pub struct FaceMesh {
    pub score: f32,
    /// 478 points
    pub lm: Vec<P3>,
    /// 52 values 0..1 (when blendshapes are on)
    pub blend: Vec<f32>,
    rect: Rect,
}

pub struct Face {
    det: Net,
    lm: Net,
    blend: Option<Net>,
    anchors: Vec<Anchor>,
    pub max: usize,
    tracked: Vec<Rect>,
    buf: Vec<f32>,
}

impl Face {
    pub fn new(blendshapes: bool) -> TractResult<Face> {
        Ok(Face {
            det: Net::load(model!("face_detector.onnx"), &[&[1, 128, 128, 3]])?,
            lm: Net::load(model!("face_landmarks_detector.onnx"), &[&[1, 256, 256, 3]])?,
            blend: if blendshapes { Some(Net::load(model!("face_blendshapes.onnx"), &[&[1, 146, 2]])?) } else { None },
            anchors: anchors(128, &[8, 16, 16, 16]),
            max: 1,
            tracked: vec![],
            buf: vec![],
        })
    }

    fn faces(&mut self, img: &Image) -> TractResult<Vec<Rect>> {
        crop(img, &letterbox(img), 128, -1.0, 1.0, false, Border::Zero, &mut self.buf);
        let o = self.det.run(&[(&[1, 128, 128, 3], &self.buf)])?;
        let d = decode(&o[0], &o[1], &self.anchors, 16, 6, 128.0, 0.5);
        Ok(nms(d, 0.3, self.max)
            .into_iter()
            .map(|mut d| {
                unletterbox(&mut d, img.w, img.h);
                transform(det_rect(&d, 0, 1, 0.0, img.w, img.h), 1.5, 0.0, img.w, img.h)
            })
            .collect())
    }

    pub fn run(&mut self, img: &Image, track: bool) -> TractResult<Vec<FaceMesh>> {
        let mut rects = if track { std::mem::take(&mut self.tracked) } else { vec![] };
        if rects.len() < self.max {
            for p in self.faces(img)? {
                if rects.len() < self.max && rects.iter().all(|r| rect_iou(r, &p) < 0.5) {
                    rects.push(p);
                }
            }
        }
        let mut out = vec![];
        for r in rects {
            crop(img, &r, 256, 0.0, 1.0, false, Border::Replicate, &mut self.buf);
            let o = self.lm.run(&[(&[1, 256, 256, 3], &self.buf)])?;
            let score = sigmoid(o[1][0]);
            if score < 0.5 {
                continue;
            }
            let lm: Vec<P3> = (0..478)
                .map(|k| {
                    let (x, y) = project(&r, o[0][3 * k] / 256.0, o[0][3 * k + 1] / 256.0);
                    [x, y, o[0][3 * k + 2] / 256.0 * r.w]
                })
                .collect();
            let blend = match &self.blend {
                Some(b) => {
                    let pts: Vec<f32> = BLEND_IDX.iter().flat_map(|&k| [lm[k][0] * img.w as f32, lm[k][1] * img.h as f32]).collect();
                    b.run(&[(&[1, 146, 2], &pts)])?.swap_remove(0)
                }
                None => vec![],
            };
            let rot = lm_rotation((lm[33][0], lm[33][1]), (lm[263][0], lm[263][1]), 0.0, img.w, img.h);
            let pts: Vec<(f32, f32)> = lm.iter().map(|p| (p[0], p[1])).collect();
            let next = transform(bound_rect(&pts, rot, img.w, img.h), 1.5, 0.0, img.w, img.h);
            out.push(FaceMesh { score, lm, blend, rect: next });
        }
        let mut kept: Vec<FaceMesh> = vec![];
        for f in out {
            if kept.iter().all(|k| rect_iou(&k.rect, &f.rect) < 0.5) {
                kept.push(f);
            }
        }
        self.tracked = if track { kept.iter().map(|f| f.rect).collect() } else { vec![] };
        Ok(kept)
    }
}
