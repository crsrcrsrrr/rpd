These are Google's MediaPipe models (hand_landmarker, gesture_recognizer, pose_landmarker_lite,
face_landmarker task files from storage.googleapis.com/mediapipe-models), Copyright Google LLC,
licensed under the Apache License 2.0 (http://www.apache.org/licenses/LICENSE-2.0).

Changed: converted from TFLite to ONNX (tf2onnx; the pose detector's sparse weights made
dense first) and their float weights stored as float16, which they were to begin with.
tools/convert.sh does all of it.
