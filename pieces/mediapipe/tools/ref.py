import json, sys, mediapipe as mp
from mediapipe.tasks import python as mpt
from mediapipe.tasks.python import vision as V
T = sys.argv[1]; out = {}
def opt(cls, task, **k):
    return cls(base_options=mpt.BaseOptions(model_asset_path=f"{T}/{task}"), running_mode=V.RunningMode.IMAGE, **k)
hl = V.HandLandmarker.create_from_options(opt(V.HandLandmarkerOptions, "hand_landmarker.task", num_hands=2))
gr = V.GestureRecognizer.create_from_options(opt(V.GestureRecognizerOptions, "gesture_recognizer.task", num_hands=2))
pl = V.PoseLandmarker.create_from_options(opt(V.PoseLandmarkerOptions, "pose_landmarker_full.task"))
fl = V.FaceLandmarker.create_from_options(opt(V.FaceLandmarkerOptions, "face_landmarker.task", output_face_blendshapes=True, num_faces=2))
L = lambda ls: [[p.x, p.y, p.z] for p in ls]
for f in sys.argv[2:]:
    im = mp.Image.create_from_file(f); r = {}
    h = hl.detect(im)
    r["hands"] = [{"hand": hd[0].category_name, "score": hd[0].score, "lm": L(lm), "world": L(w)} for hd, lm, w in zip(h.handedness, h.hand_landmarks, h.hand_world_landmarks)]
    g = gr.recognize(im)
    r["gestures"] = [[c.category_name, c.score] for gs in g.gestures for c in gs[:1]]
    p = pl.detect(im)
    r["pose"] = [[[q.x, q.y, q.z, q.visibility, q.presence] for q in lm] for lm in p.pose_landmarks]
    fc = fl.detect(im)
    r["face"] = [L(lm) for lm in fc.face_landmarks]
    r["blend"] = [[[c.category_name, c.score] for c in b] for b in fc.face_blendshapes]
    out[f.split("/")[-1]] = r
    print(f.split("/")[-1], "hands", [(x["hand"], round(x["score"], 3)) for x in r["hands"]], "gest", r["gestures"], "pose", len(r["pose"]), "faces", len(r["face"]), file=sys.stderr)
json.dump(out, open(f"{T}/../ref.json", "w"))
