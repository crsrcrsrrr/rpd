//! [mediapipe]: Google MediaPipe's hand, gesture, pose and face (blendshape) models on a
//! camera or video, as an rpd piece.  The models are MediaPipe's own (Apache 2.0),
//! converted to ONNX (tools/convert.sh) and run with tract; the graphs around them
//! (detection, regions, tracking) are ported from MediaPipe's calculators.

pub mod geom;
pub mod source;
pub mod tasks;

#[cfg(not(feature = "model-only"))]
mod piece;

#[cfg(not(feature = "model-only"))]
rpd_piece::export!(piece::MediaPipe);
