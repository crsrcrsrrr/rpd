#!/bin/sh
# Remake models/*.onnx from MediaPipe's official task bundles (Apache 2.0).
# Needs Python 3.11 with tensorflow-cpu 2.15, tf2onnx 1.16 and onnx (uv makes one:
#   uv venv -p 3.11 VENV && uv pip install -p VENV/bin/python tensorflow-cpu==2.15.1 tf2onnx==1.16.1 onnx==1.15.0 "numpy<2" mediapipe
# mediapipe only for tools/ref.py, the reference results).
# The pose detector's weights are sparse (DENSIFY ops), which tf2onnx can't read:
# tools/densify.py first turns them into plain constants.
# Usage: tools/convert.sh VENV/bin/python WORKDIR
set -e
py="$1"; work="$2"; here="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$work" && cd "$work"
base=https://storage.googleapis.com/mediapipe-models
for t in hand_landmarker/hand_landmarker/float16/latest/hand_landmarker.task \
         pose_landmarker/pose_landmarker_full/float16/latest/pose_landmarker_full.task \
         face_landmarker/face_landmarker/float16/latest/face_landmarker.task \
         gesture_recognizer/gesture_recognizer/float16/latest/gesture_recognizer.task; do
    curl -sfLO "$base/$t"
done
for t in *.task; do mkdir -p "${t%.task}" && (cd "${t%.task}" && unzip -oq "../$t"); done
(cd gesture_recognizer && unzip -oq hand_gesture_recognizer.task)
"$py" -I "$here/tools/densify.py" pose_landmarker_full/pose_detector.tflite pose_landmarker_full/pose_detector_dense.tflite
"$py" -I "$here/tools/tflite2onnx.py" --tflite pose_landmarker_full/pose_detector_dense.tflite --output "$here/models/pose_detector.onnx" --opset 13
for m in hand_landmarker/hand_detector hand_landmarker/hand_landmarks_detector \
         pose_landmarker_full/pose_landmarks_detector \
         face_landmarker/face_detector face_landmarker/face_landmarks_detector face_landmarker/face_blendshapes \
         gesture_recognizer/gesture_embedder gesture_recognizer/canned_gesture_classifier; do
    "$py" -I "$here/tools/tflite2onnx.py" --tflite "$m.tflite" --output "$here/models/$(basename "$m").onnx" --opset 13
done
# float16 weights (exact: the models are float16), half the size
for f in "$here"/models/*.onnx; do "$py" -I "$here/tools/f16.py" "$f" "$f"; done
ls -la "$here/models"
