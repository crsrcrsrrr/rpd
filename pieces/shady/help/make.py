#!/usr/bin/env python3
"""Writes the shady help patch, as <class>-help.pd for every shady class (the same
overview for each).  Run from anywhere: python3 make.py"""
import os
D = os.path.dirname(os.path.abspath(__file__))
objs = []; conns = []
def add(line):
    objs.append(line); return len(objs) - 1
def c(a, ao, b, bi): conns.append(f"#X connect {a} {ao} {b} {bi};")
def text(x, y, t, w=118): return add(f"#X text {x} {y} {t}, f {w};")
CW = 7
def row(y, msgs, x=20, gap=18):
    for t in msgs:
        add(f"#X msg {x} {y} \\; {t};")
        x += (len(t) + 4) * CW + 10 + gap

text(20, 10, "[shady.*] shaders as dataflow. Picture boxes (osc \\, noise \\, shape \\, rotate \\, kaleid \\, mix ...) fuse into one GPU shader for each [shady.out]. Point boxes are compute shaders over GPU attribute buffers: each makes only the attributes it writes (pgrid: P \\, pcolor: Color) and passes the rest on by reference. [shady.prender] draws points into a picture.")
text(20, 82, "Cords between shady boxes carry the picture or the points (as shady <id>). Numbers into the other inlets \\, or name value into any inlet \\, set the parameters. Creation numbers set them in order. print posts a box's parameters (and for points \\, which attributes are its own: new \\, or (r) passed by reference).")
text(20, 154, "PARAMETERS (these messages go to the [r ...] boxes below)")
y = 178
row(y, ["osc freq 4", "osc freq 20", "rot speed 0", "rot speed 90", "kal n 3", "kal n 8"]); y += 50
row(y, ["shp sides 3", "shp sides 6", "grid cols 32", "grid cols 160"]); y += 50
row(y, ["pn amount 0", "pn amount 0.3", "pcol amount 0", "pcol amount 1"]); y += 50
row(y, ["pr size 3", "pr size 14", "pr size 40"]); y += 62
text(20, y, "OUTPUT: 1920 x 1080 unless [shady.out w h] says otherwise \\, up to 8K (each side at most 8192). The GPU renders full size - the box shows a small preview. save writes a full-size PNG beside the patch."); y += 44
row(y, ["out size 1920 1080", "out size 3840 2160", "out size 7680 4320", "out size 1080 1080"]); y += 50
row(y, ["out save shady.png", "out print", "pcol print", "out view 480", "out view 320"]); y += 70

Y = y
# pictures
r = add(f"#X obj 20 {Y} r osc;")
osc = add(f"#X obj 20 {Y+40} shady.osc 8 0.1 0.1;"); c(r, 0, osc, 0)
r = add(f"#X obj 240 {Y+80} r rot;")
rot = add(f"#X obj 20 {Y+120} shady.rotate 0 20;"); c(osc, 0, rot, 0); c(r, 0, rot, 0)
r = add(f"#X obj 240 {Y+120} r shp;")
shp = add(f"#X obj 240 {Y+160} shady.shape 5 0.35;"); c(r, 0, shp, 0)
mult = add(f"#X obj 20 {Y+200} shady.mult;"); c(rot, 0, mult, 0); c(shp, 0, mult, 1)
r = add(f"#X obj 240 {Y+240} r kal;")
kal = add(f"#X obj 20 {Y+280} shady.kaleid 6;"); c(mult, 0, kal, 0); c(r, 0, kal, 0)
# points
X = 440
r = add(f"#X obj {X} {Y} r grid;")
grid = add(f"#X obj {X} {Y+40} shady.pgrid 64 36;"); c(r, 0, grid, 0)
r = add(f"#X obj {X+200} {Y+80} r pn;")
pn = add(f"#X obj {X} {Y+120} shady.pnoise 0.1 2 0.3;"); c(grid, 0, pn, 0); c(r, 0, pn, 0)
r = add(f"#X obj {X+200} {Y+160} r pcol;")
pc = add(f"#X obj {X} {Y+200} shady.pcolor;"); c(pn, 0, pc, 0); c(r, 0, pc, 0)
r = add(f"#X obj {X+200} {Y+240} r pr;")
pr = add(f"#X obj {X} {Y+280} shady.prender 6;"); c(pc, 0, pr, 0); c(r, 0, pr, 0)
# both into the out
sm = add(f"#X obj 20 {Y+340} shady.add 1;"); c(kal, 0, sm, 0); c(pr, 0, sm, 1)
r = add(f"#X obj 240 {Y+380} r out;")
out = add(f"#X obj 20 {Y+420} shady.out;"); c(sm, 0, out, 0); c(r, 0, out, 0)
p = add(f"#X obj 20 {Y+640} print shady;"); c(out, 0, p, 0)
text(150, Y+640, "<- saved <file> when a save is written", 50)

text(20, Y+740, "PICTURES (left column): a sine pattern \\, turned \\, cut out by a pentagon \\, mirrored into 6 slices. All of it runs as one fragment shader - changing a number doesn't recompile it \\, changing a cord does.")
text(20, Y+790, "POINTS (right column): a 64 x 36 grid (P) \\, moved by noise (a new P \\, the grid's other attributes by reference) \\, coloured by place (a new Color \\, P by reference) \\, drawn as dots. Dot size is in pixels at 1080 high and scales with the output.")
text(420, Y+420, "<- the preview (the render is full size). Other picture boxes: solid r g b \\, noise scale speed \\, gradient speed \\, scale amount \\, color r g b \\, invert amount \\, mix / add / mult amount (two pictures).", 34)
text(20, Y+850, "3D: particles \\, point clouds from files \\, turning points and perspective are in the help of [shady.particle] and [shady.pcloud]. Each [shady.out] renders about 60 times a second on its own thread (wgpu: Metal \\, Vulkan or DirectX 12). Shader errors and loops are posted by [shady.out].")
open(os.path.join(D, "shady.out-help.pd"), "w").write("#N canvas 60 40 900 1000 12;\n" + "\n".join(objs + conns) + "\n")


# ---- particles and point clouds: the help of the 3D point boxes
objs.clear(); conns.clear()
text(20, 10, "[shady.particle] keeps its own points from frame to frame: each second it gives birth to rate particles at its input's points (or the middle) \\, then moves them by gravity \\, drag and turbulence until they are life seconds old. It writes P \\, V (velocity) and Life (0 born .. 1 dead) - [shady.prender] fades particles as they age and leaves out dead ones.")
text(20, 82, "[shady.pcloud file] loads a point cloud: PLY (ascii or binary \\, with or without faces) \\, OBJ vertices \\, or text (XYZ \\, PTS \\, CSV: x y z and maybe r g b a line) - centred and scaled to fit -1..1 \\, with its colours if it has them. [shady.ptransform] turns it (rx ry rz in degrees) \\, scales it and spins it about y. [shady.prender size persp solid] draws in perspective (persp 0: flat) and solid 1 draws opaque dots \\, nearest in front.")
text(20, 172, "PARAMETERS (these messages go to the [r ...] boxes below)")
y = 196
row(y, ["tf spin 0", "tf spin 60", "tf rx 0", "tf rx 70", "tf scale 1.4"]); y += 50
row(y, ["pr1 persp 0", "pr1 persp 0.6", "pr1 solid 0", "pr1 solid 1", "pr1 size 2"]); y += 50
row(y, ["pa rate 500", "pa rate 30000", "pa gravity 0", "pa gravity -1", "pa turb 0"]); y += 50
row(y, ["pa turb 2", "pa life 1", "pa life 6", "pa speed 1", "ci radius 0.2"]); y += 50
row(y, ["cl open shady.pcloud-demo.ply", "cl print", "pa print", "out save cloud.png"]); y += 50
row(y, ["out size 1920 1080", "out size 3840 2160", "out size 7680 4320"]); y += 70

Y = y
# a point cloud
r = add(f"#X obj 20 {Y} r cl;")
cl = add(f"#X obj 20 {Y+40} shady.pcloud shady.pcloud-demo.ply;"); c(r, 0, cl, 0)
r = add(f"#X obj 240 {Y+80} r tf;")
tf = add(f"#X obj 20 {Y+120} shady.ptransform 20 0 0 1 30;"); c(cl, 0, tf, 0); c(r, 0, tf, 0)
r = add(f"#X obj 240 {Y+160} r pr1;")
pr1 = add(f"#X obj 20 {Y+200} shady.prender 3 0.4 1;"); c(tf, 0, pr1, 0); c(r, 0, pr1, 0)
# particles from a circle
X = 440
r = add(f"#X obj {X} {Y} r ci;")
ci = add(f"#X obj {X} {Y+40} shady.pcircle 300 0.5;"); c(r, 0, ci, 0)
r = add(f"#X obj {X+260} {Y+80} r pa;")
pa = add(f"#X obj {X} {Y+120} shady.particle 6000 3 0.3 -0.3 0.3 0.8;"); c(ci, 0, pa, 0); c(r, 0, pa, 0)
pc = add(f"#X obj {X} {Y+160} shady.pcolor;"); c(pa, 0, pc, 0)
pr2 = add(f"#X obj {X} {Y+200} shady.prender 4;"); c(pc, 0, pr2, 0)
sm = add(f"#X obj 20 {Y+260} shady.add 1;"); c(pr1, 0, sm, 0); c(pr2, 0, sm, 1)
r = add(f"#X obj 240 {Y+300} r out;")
out = add(f"#X obj 20 {Y+340} shady.out;"); c(sm, 0, out, 0); c(r, 0, out, 0)
p = add(f"#X obj 20 {Y+560} print shady;"); c(out, 0, p, 0)
text(150, Y+560, "<- saved <file> when a save is written", 50)
text(420, Y+340, "<- the cloud (a trefoil knot \\, 40000 points) turning in perspective \\, with particles born on a circle drifting through it. The particles' print shows P \\, V and Life new \\, and the pcolor after them Color new with P \\, V and Life passed by reference.", 34)
text(20, Y+610, "The particles go on while the patch is open (a new max empties them). max is how many can live at once (100000 unless given): more is more GPU work.")
three = "#N canvas 60 40 900 1000 12;\n" + "\n".join(objs + conns) + "\n"

# the sample cloud: a trefoil knot tube, coloured along its length
import math, struct
pts = []
N = 40000
for i in range(N):
    t = 2 * math.pi * i / N * 1.0
    u = (i * 0.61803398875) % 1.0 * 2 * math.pi
    def knot(t):
        return (math.sin(t) + 2 * math.sin(2 * t), math.cos(t) - 2 * math.cos(2 * t), -math.sin(3 * t))
    a, b = knot(t), knot(t + 1e-3)
    tg = [b[k] - a[k] for k in range(3)]; l = math.sqrt(sum(x * x for x in tg)); tg = [x / l for x in tg]
    up = (0.0, 0.0, 1.0)
    n1 = [tg[1] * up[2] - tg[2] * up[1], tg[2] * up[0] - tg[0] * up[2], tg[0] * up[1] - tg[1] * up[0]]
    l = math.sqrt(sum(x * x for x in n1)) or 1.0; n1 = [x / l for x in n1]
    n2 = [tg[1] * n1[2] - tg[2] * n1[1], tg[2] * n1[0] - tg[0] * n1[2], tg[0] * n1[1] - tg[1] * n1[0]]
    r = 0.45
    q = [a[k] + r * (math.cos(u) * n1[k] + math.sin(u) * n2[k]) for k in range(3)]
    h = i / N
    col = [int(255 * (0.5 + 0.5 * math.cos(2 * math.pi * (h + o)))) for o in (0.0, 0.33, 0.67)]
    pts.append((q, col))
head = f"ply\nformat binary_little_endian 1.0\nelement vertex {N}\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n".encode()
body = b"".join(struct.pack("<fffBBB", *q, *col) for q, col in pts)
open(os.path.join(D, "shady.pcloud-demo.ply"), "wb").write(head + body)

import re
src = open(os.path.join(D, "..", "src", "ops.rs")).read()
overview = open(os.path.join(D, "shady.out-help.pd")).read()
for name in re.findall(r'name: "(shady\.[a-z]+)"', src):
    if name == "shady.out":
        continue
    pd = three if name in ("shady.particle", "shady.pcircle", "shady.pcloud", "shady.ptransform") else overview
    open(os.path.join(D, f"{name}-help.pd"), "w").write(pd)
