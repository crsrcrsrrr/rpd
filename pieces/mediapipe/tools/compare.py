"""Compare examples/check output (argv 1) with MediaPipe's (tools/ref.py, argv 2)."""
import json, sys
a = json.load(open(sys.argv[1])); r = json.load(open(sys.argv[2]))
def err(p, q, n=2):
    return sum(sum(abs(x - y) for x, y in zip(u[:n], v[:n])) / n for u, v in zip(p, q)) / len(p)
for img, m in a.items():
    ref = r[img]; line = [img]
    # hands: match by wrist
    for h in ref["hands"]:
        if not m["hands"]:
            line.append(f"hand {h['hand']} MISSING"); continue
        best = min(m["hands"], key=lambda x: err(x["lm"][:1], h["lm"][:1]))
        line.append(f"hand {h['hand']}/{best['hand']} {h['score']:.2f}/{best['score']:.2f} xy {err(best['lm'], h['lm']):.4f} z {err([p[2:] for p in best['lm']], [p[2:] for p in h['lm']], 1):.4f} world {err(best['world'], h['world'], 3):.4f}")
    if len(m["hands"]) != len(ref["hands"]): line.append(f"hands {len(m['hands'])} vs {len(ref['hands'])}")
    for (g, s), h in zip(ref["gestures"], sorted(m["hands"], key=lambda x: 0)):
        line.append(f"gesture {g} {s:.2f} / {h['gesture']} {h['gscore']:.2f}")
    if ref["pose"] or m["pose"]:
        if ref["pose"] and m["pose"]:
            p, q = m["pose"][0], ref["pose"][0]
            vis = [(u, v) for u, v in zip(p, q) if v[3] > 0.5]
            line.append(f"pose xy {err(p, q):.4f} visible {err([u for u, _ in vis], [v for _, v in vis]) if vis else 0:.4f} z {err([x[2:3] for x in p], [x[2:3] for x in q], 1):.4f} vis {err([x[3:4] for x in p], [x[3:4] for x in q], 1):.3f}")
        else: line.append(f"pose {len(m['pose'])} vs {len(ref['pose'])}")
    if ref["face"] or m["face"]:
        if ref["face"] and m["face"]:
            line.append(f"face xy {err(m['face'][0], ref['face'][0]):.4f} z {err([x[2:] for x in m['face'][0]], [x[2:] for x in ref['face'][0]], 1):.4f}")
            rb = [v for _, v in ref["blend"][0]]; mb = m["blend"][0]
            d = [abs(x - y) for x, y in zip(rb, mb)]
            line.append(f"blend maxdiff {max(d):.3f} mean {sum(d)/len(d):.4f}")
        else: line.append(f"face {len(m['face'])} vs {len(ref['face'])}")
    print("  ".join(line))
