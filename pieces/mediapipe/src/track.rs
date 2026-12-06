//! What the trackers find in one frame, in one layout whichever engine found it.
//! Points are normalized to the frame: x 0..1 left to right, y 0..1 top to bottom; z is
//! depth relative to the hand / body / face (0 where the engine has none).

#[derive(Clone, Default)]
pub struct Hand {
    /// the person's hand: true = right
    pub right: bool,
    pub score: f32,
    /// 21 points, MediaPipe's order (wrist, thumb 1-4, index 5-8, middle 9-12, ring 13-16,
    /// little 17-20)
    pub pts: Vec<[f32; 3]>,
}

#[derive(Clone, Default)]
pub struct Pose {
    /// 33 points (MediaPipe's pose order): x, y, z, visibility.  Apple Vision fills 17 of
    /// them (nose, eyes, ears, shoulders, elbows, wrists, hips, knees, ankles); the rest have
    /// visibility 0.
    pub pts: Vec<[f32; 4]>,
}

#[derive(Clone, Default)]
pub struct Face {
    /// MediaPipe: 478 points; Apple Vision: 76
    pub pts: Vec<[f32; 3]>,
}

#[derive(Clone, Default)]
pub struct Gesture {
    pub name: String,
    pub score: f32,
    pub right: bool,
    /// where the hand is (its wrist), to tell which hand made it
    pub at: [f32; 2],
}

#[derive(Clone, Default)]
pub struct Results {
    pub hands: Vec<Hand>,
    pub poses: Vec<Pose>,
    pub faces: Vec<Face>,
    /// per face: the 52 blendshape scores, MediaPipe's order (BLENDSHAPES)
    pub blends: Vec<Vec<f32>>,
    pub gestures: Vec<Gesture>,
    /// milliseconds the trackers took
    pub ms: f32,
}

/// What to track.
#[derive(Clone, Copy, PartialEq)]
pub struct Want {
    pub hands: bool,
    pub pose: bool,
    pub face: bool,
    pub blend: bool,
    pub gesture: bool,
    /// at most this many hands / bodies / faces
    pub max_hands: i32,
    pub max_poses: i32,
    pub max_faces: i32,
    /// macOS: hands, body and face from Apple Vision (the Neural Engine) instead of MediaPipe
    pub vision: bool,
    /// MediaPipe on the GPU (else the CPU).  Off by default on macOS: MediaPipe's Metal path
    /// (1.3.0) leaks its frame buffers (~7 MB a frame, until the camera stalls), and next to
    /// Apple Vision it only does blendshapes and gestures, which the CPU runs faster.
    pub gpu: bool,
    /// show and send the picture mirrored, as a selfie view (a camera, unless `mirror 0`).
    /// Left and right are the person's either way.
    pub mirrored: bool,
}

impl Default for Want {
    fn default() -> Want {
        Want {
            hands: true,
            pose: true,
            face: true,
            blend: true,
            gesture: true,
            max_hands: 2,
            max_poses: 1,
            max_faces: 1,
            vision: cfg!(target_os = "macos"),
            gpu: !cfg!(target_os = "macos"),
            mirrored: false,
        }
    }
}

/// MediaPipe's hand skeleton
pub const HAND_LINES: &[(usize, usize)] = &[
    (0, 1), (1, 2), (2, 3), (3, 4), (0, 5), (5, 6), (6, 7), (7, 8), (5, 9), (9, 10), (10, 11), (11, 12),
    (9, 13), (13, 14), (14, 15), (15, 16), (13, 17), (0, 17), (17, 18), (18, 19), (19, 20),
];

/// MediaPipe's pose skeleton (body; the face points are drawn as dots)
pub const POSE_LINES: &[(usize, usize)] = &[
    (11, 12), (11, 13), (13, 15), (12, 14), (14, 16), (11, 23), (12, 24), (23, 24), (23, 25), (25, 27),
    (24, 26), (26, 28), (27, 29), (29, 31), (27, 31), (28, 30), (30, 32), (28, 32), (15, 17), (15, 19),
    (15, 21), (16, 18), (16, 20), (16, 22),
];

/// The face blendshapes, in the order of the blendshapes outlet's list
pub const BLENDSHAPES: [&str; 52] = [
    "_neutral", "browDownLeft", "browDownRight", "browInnerUp", "browOuterUpLeft", "browOuterUpRight",
    "cheekPuff", "cheekSquintLeft", "cheekSquintRight", "eyeBlinkLeft", "eyeBlinkRight", "eyeLookDownLeft",
    "eyeLookDownRight", "eyeLookInLeft", "eyeLookInRight", "eyeLookOutLeft", "eyeLookOutRight",
    "eyeLookUpLeft", "eyeLookUpRight", "eyeSquintLeft", "eyeSquintRight", "eyeWideLeft", "eyeWideRight",
    "jawForward", "jawLeft", "jawOpen", "jawRight", "mouthClose", "mouthDimpleLeft", "mouthDimpleRight",
    "mouthFrownLeft", "mouthFrownRight", "mouthFunnel", "mouthLeft", "mouthLowerDownLeft",
    "mouthLowerDownRight", "mouthPressLeft", "mouthPressRight", "mouthPucker", "mouthRight",
    "mouthRollLower", "mouthRollUpper", "mouthShrugLower", "mouthShrugUpper", "mouthSmileLeft",
    "mouthSmileRight", "mouthStretchLeft", "mouthStretchRight", "mouthUpperUpLeft", "mouthUpperUpRight",
    "noseSneerLeft", "noseSneerRight",
];

impl Results {
    /// Mirror every point left to right (x -> 1 - x); left and right stay the person's.
    pub fn mirror(&mut self) {
        let fx = |x: &mut f32| *x = 1.0 - *x;
        for h in &mut self.hands {
            h.pts.iter_mut().filter(|p| p[0] != 0.0 || p[1] != 0.0).for_each(|p| fx(&mut p[0]));
        }
        for p in &mut self.poses {
            p.pts.iter_mut().filter(|p| p[3] > 0.0).for_each(|p| fx(&mut p[0]));
        }
        for f in &mut self.faces {
            f.pts.iter_mut().for_each(|p| fx(&mut p[0]));
        }
        for g in &mut self.gestures {
            fx(&mut g.at[0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_keeps_sides() {
        let mut r = Results::default();
        r.hands.push(Hand { right: true, score: 1.0, pts: vec![[0.2, 0.5, 0.0], [0.0, 0.0, 0.0]] });
        r.poses.push(Pose { pts: vec![[0.3, 0.1, 0.0, 0.9], [0.0, 0.0, 0.0, 0.0]] });
        r.gestures.push(Gesture { name: "Victory".into(), score: 0.9, right: true, at: [0.25, 0.5] });
        r.mirror();
        assert_eq!(r.hands[0].pts[0], [0.8, 0.5, 0.0]);
        // a point that wasn't found stays unfound
        assert_eq!(r.hands[0].pts[1], [0.0, 0.0, 0.0]);
        assert!(r.hands[0].right);
        assert!((r.poses[0].pts[0][0] - 0.7).abs() < 1e-6);
        assert_eq!(r.poses[0].pts[1], [0.0; 4]);
        assert!(r.gestures[0].right && r.gestures[0].at[0] == 0.75);
    }
}
