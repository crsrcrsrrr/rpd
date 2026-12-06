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
text(20, Y+850, "Each [shady.out] renders about 60 times a second on its own thread (wgpu: Metal \\, Vulkan or DirectX 12). Shader errors and loops are posted by [shady.out].")
open(os.path.join(D, "shady.out-help.pd"), "w").write("#N canvas 60 40 900 1000 12;\n" + "\n".join(objs + conns) + "\n")

import re
src = open(os.path.join(D, "..", "src", "ops.rs")).read()
for name in re.findall(r'name: "(shady\.[a-z]+)"', src):
    if name != "shady.out":
        open(os.path.join(D, f"{name}-help.pd"), "w").write(open(os.path.join(D, "shady.out-help.pd")).read())
