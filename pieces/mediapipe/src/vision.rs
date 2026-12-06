//! macOS: hands, body and face from Apple's Vision framework (it runs its models on the
//! Neural Engine), into the same layout as MediaPipe's.

use crate::track::{Face, Hand, Pose, Results, Want};
use objc2::rc::{autoreleasepool, Retained};
use objc2::AnyThread;
use objc2_core_foundation::{CFData, CGSize};
use objc2_core_graphics::{CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage};
use objc2_foundation::{NSArray, NSDictionary};
use objc2_vision::*;

pub struct Vision {
    hand: Retained<VNDetectHumanHandPoseRequest>,
    body: Retained<VNDetectHumanBodyPoseRequest>,
    face: Retained<VNDetectFaceLandmarksRequest>,
}

unsafe impl Send for Vision {}

impl Vision {
    pub fn new() -> Vision {
        unsafe {
            Vision {
                hand: VNDetectHumanHandPoseRequest::new(),
                body: VNDetectHumanBodyPoseRequest::new(),
                face: VNDetectFaceLandmarksRequest::new(),
            }
        }
    }

    /// Track one RGB frame; an error is returned as text.
    pub fn track(&mut self, rgb: &[u8], w: usize, h: usize, want: &Want, r: &mut Results) -> Result<(), String> {
        if !(want.hands || want.pose || want.face) {
            return Ok(());
        }
        autoreleasepool(|_| unsafe { self.run(rgb, w, h, want, r) })
    }

    unsafe fn run(&mut self, rgb: &[u8], w: usize, h: usize, want: &Want, r: &mut Results) -> Result<(), String> {
        let data = CFData::from_bytes(rgb);
        let prov = CGDataProvider::with_cf_data(Some(&data)).ok_or("no data provider")?;
        let cs = CGColorSpace::new_device_rgb().ok_or("no color space")?;
        let img = CGImage::new(w, h, 8, 24, w * 3, Some(&cs), CGBitmapInfo(0), Some(&prov), std::ptr::null(), false, CGColorRenderingIntent::RenderingIntentDefault)
            .ok_or("can't make the image")?;
        let opts = NSDictionary::new();
        let handler = VNImageRequestHandler::initWithCGImage_options(VNImageRequestHandler::alloc(), &img, &opts);
        let mut reqs: Vec<&VNRequest> = vec![];
        if want.hands {
            self.hand.setMaximumHandCount(want.max_hands.max(1) as usize);
            reqs.push(&self.hand);
        }
        if want.pose {
            reqs.push(&self.body);
        }
        if want.face {
            reqs.push(&self.face);
        }
        let arr = NSArray::from_slice(&reqs);
        handler.performRequests_error(&arr).map_err(|e| e.localizedDescription().to_string())?;

        if want.hands {
            if let Some(obs) = self.hand.results() {
                for o in obs.iter() {
                    let mut pts = Vec::with_capacity(21);
                    for j in hand_joints() {
                        pts.push(match o.recognizedPointForJointName_error(j) {
                            Ok(p) if p.confidence() > 0.0 => {
                                let l = p.location();
                                [l.x as f32, 1.0 - l.y as f32, 0.0]
                            }
                            _ => [0.0; 3],
                        });
                    }
                    let right = o.chirality() == VNChirality::Right;
                    r.hands.push(Hand { right, score: o.confidence(), pts });
                }
            }
        }
        if want.pose {
            if let Some(obs) = self.body.results() {
                for o in obs.iter().take(want.max_poses.max(1) as usize) {
                    let mut pts = vec![[0.0f32; 4]; 33];
                    for (j, k) in body_joints() {
                        if let Ok(p) = o.recognizedPointForJointName_error(j) {
                            let l = p.location();
                            pts[k] = [l.x as f32, 1.0 - l.y as f32, 0.0, p.confidence()];
                        }
                    }
                    r.poses.push(Pose { pts });
                }
            }
        }
        if want.face {
            if let Some(obs) = self.face.results() {
                for o in obs.iter().take(want.max_faces.max(1) as usize) {
                    let Some(lm) = o.landmarks() else { continue };
                    let Some(all) = lm.allPoints() else { continue };
                    let n = all.pointCount();
                    let p = all.pointsInImageOfSize(CGSize { width: 1.0, height: 1.0 });
                    let s = std::slice::from_raw_parts(p.as_ptr(), n);
                    r.faces.push(Face { pts: s.iter().map(|q| [q.x as f32, 1.0 - q.y as f32, 0.0]).collect() });
                }
            }
        }
        Ok(())
    }
}

/// Vision's hand joints in MediaPipe's order
unsafe fn hand_joints() -> [&'static VNHumanHandPoseObservationJointName; 21] {
    [
        VNHumanHandPoseObservationJointNameWrist,
        VNHumanHandPoseObservationJointNameThumbCMC,
        VNHumanHandPoseObservationJointNameThumbMP,
        VNHumanHandPoseObservationJointNameThumbIP,
        VNHumanHandPoseObservationJointNameThumbTip,
        VNHumanHandPoseObservationJointNameIndexMCP,
        VNHumanHandPoseObservationJointNameIndexPIP,
        VNHumanHandPoseObservationJointNameIndexDIP,
        VNHumanHandPoseObservationJointNameIndexTip,
        VNHumanHandPoseObservationJointNameMiddleMCP,
        VNHumanHandPoseObservationJointNameMiddlePIP,
        VNHumanHandPoseObservationJointNameMiddleDIP,
        VNHumanHandPoseObservationJointNameMiddleTip,
        VNHumanHandPoseObservationJointNameRingMCP,
        VNHumanHandPoseObservationJointNameRingPIP,
        VNHumanHandPoseObservationJointNameRingDIP,
        VNHumanHandPoseObservationJointNameRingTip,
        VNHumanHandPoseObservationJointNameLittleMCP,
        VNHumanHandPoseObservationJointNameLittlePIP,
        VNHumanHandPoseObservationJointNameLittleDIP,
        VNHumanHandPoseObservationJointNameLittleTip,
    ]
}

/// Vision's body joints and their MediaPipe pose indices.  Vision's left / right are the
/// person's, as MediaPipe's are.
unsafe fn body_joints() -> [(&'static VNHumanBodyPoseObservationJointName, usize); 17] {
    [
        (VNHumanBodyPoseObservationJointNameNose, 0),
        (VNHumanBodyPoseObservationJointNameLeftEye, 2),
        (VNHumanBodyPoseObservationJointNameRightEye, 5),
        (VNHumanBodyPoseObservationJointNameLeftEar, 7),
        (VNHumanBodyPoseObservationJointNameRightEar, 8),
        (VNHumanBodyPoseObservationJointNameLeftShoulder, 11),
        (VNHumanBodyPoseObservationJointNameRightShoulder, 12),
        (VNHumanBodyPoseObservationJointNameLeftElbow, 13),
        (VNHumanBodyPoseObservationJointNameRightElbow, 14),
        (VNHumanBodyPoseObservationJointNameLeftWrist, 15),
        (VNHumanBodyPoseObservationJointNameRightWrist, 16),
        (VNHumanBodyPoseObservationJointNameLeftHip, 23),
        (VNHumanBodyPoseObservationJointNameRightHip, 24),
        (VNHumanBodyPoseObservationJointNameLeftKnee, 25),
        (VNHumanBodyPoseObservationJointNameRightKnee, 26),
        (VNHumanBodyPoseObservationJointNameLeftAnkle, 27),
        (VNHumanBodyPoseObservationJointNameRightAnkle, 28),
    ]
}
