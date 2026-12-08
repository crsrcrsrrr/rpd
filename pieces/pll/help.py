# generates help/pll~-help.pd
import os
ROOT = os.path.dirname(os.path.abspath(__file__))
SEMI = '\\;'
COMMA = '\\,'
DOLLAR = "\\$"
L = []
C = []


def o(s):
    L.append(s)
    return len(L) - 1


def c(a, b, x=0, y=0):
    C.append((a, x, b, y))


o(f'#X text 20 14 [pll~] a phase-locked loop (CD4046 style): it locks a square wave onto whatever comes in. '
  f'With the dividers it multiplies (div N: the VCO runs N times the input {COMMA} ref M: N / M times) {SEMI} '
  f'outlet 1 is the VCO frequency (a pitch tracker), f 100;')
o(f'#X text 20 74 comparators: xor (PC1: locks 90 degrees apart {COMMA} can catch harmonics {COMMA} its ripple warbles the VCO) {SEMI} '
  f'pfd (PC2: phase-frequency {COMMA} never a harmonic {COMMA} still once locked {COMMA} falls to lo without input) {SEMI} '
  f'sr (PC3 of the 74HC4046: a set-reset flip-flop {COMMA} locks 180 apart {COMMA} can catch harmonics) {SEMI} '
  f'lo hi: the VCO range in Hz {SEMI} time: the loop filter in ms (slow: glides and overshoots) {SEMI} '
  f'damp: 0 .. 1 {COMMA} low rings and hunts {SEMI} with ref above 1 the comparing rate drops: make time longer {SEMI} '
  f'drag a value at the bottom {COMMA} or in the plot: across = time {COMMA} up / down = damp {SEMI} '
  f'hold 1 freezes the VCO {SEMI} print posts the arguments that make the box as it is now, f 100;')
y = 300
o(f'#X text 20 {y - 25} the input: a sine you can glide, f 40;')
m = [o(f'#X msg {20 + i * 55} {y} {t};') for i, t in enumerate(['110', '220', '440', '880'])]
g1 = o(f'#X msg 250 {y} 220 {COMMA} 880 3000;')
g2 = o(f'#X msg 370 {y} 880 {COMMA} 110 400;')
ln = o(f'#X obj 20 {y + 35} line~;')
osc = o(f'#X obj 20 {y + 65} osc~;')
for k in m + [g1, g2]:
    c(k, ln)
c(ln, osc)
by = y + 420
pll = o(f'#X obj 120 {by} pll~ pfd 50 2000 20 0.2 1 1;')
c(osc, pll)
rows = [['xor', 'pfd', 'sr'],
        ['div 1', 'div 2', 'div 3', 'div 5', 'ref 2', 'ref 4'],
        ['time 2', 'time 20', 'time 300', 'damp 0', 'damp 0.2', 'damp 0.7'],
        ['lo 50', 'hi 4000', 'hold 1', 'hold 0', 'reset', 'print']]
# each row into a send just under it, one receive into the box: short cords
for r, row in enumerate(rows):
    x = 120
    ry = by - 330 + r * 75
    snd = o(f'#X obj 120 {ry + 45} s {DOLLAR}0-pll;')
    for t in row:
        k = o(f'#X msg {x} {ry} {t};')
        c(k, snd)
        x += len(t) * 8 + 22
rcv = o(f'#X obj 220 {by - 30} r {DOLLAR}0-pll;')
c(rcv, pll)
sy = by + 210
lb = o(f'#X obj 330 {sy} loadbang;')
mt = o(f'#X obj 330 {sy + 30} metro 100;')
c(lb, mt)
s1 = o(f'#X obj 120 {sy + 60} snapshot~;')
s3 = o(f'#X obj 220 {sy + 60} snapshot~;')
n1 = o(f'#X floatatom 120 {sy + 90} 8 0 0 0 - - - 0;')
n3 = o(f'#X floatatom 220 {sy + 90} 3 0 0 0 - - - 0;')
o(f'#X text 280 {sy + 90} VCO Hz {COMMA} lock, f 20;')
c(pll, s1, 1, 0)
c(pll, s3, 3, 0)
c(mt, s1)
c(mt, s3)
c(s1, n1)
c(s3, n3)
dy = sy + 150
ga = o(f'#X obj 20 {dy} *~ 0.1;')
gi = o(f'#X obj 200 {dy} *~ 0.1;')
ca = o(f'#X obj 20 {dy + 30} clip~ -0.25 0.25;')
cb = o(f'#X obj 200 {dy + 30} clip~ -0.25 0.25;')
dac = o(f'#X obj 20 {dy + 70} dac~;')
o(f'#X text 340 {dy} left: the VCO square {COMMA} right: the input. quiet: gain 0.1 and a hard limit, f 34;')
o(f'#X msg 340 {dy + 50} {SEMI} pd dsp 1;')
c(pll, ga)
c(ga, ca)
c(osc, gi)
c(gi, cb)
c(ca, dac)
c(cb, dac, 0, 1)
txt = f'#N canvas 100 60 860 {dy + 150} 12;\n' + '\n'.join(L) + '\n' + '\n'.join(f'#X connect {a} {x} {b} {y};' for a, x, b, y in C) + '\n'
p = f'{ROOT}/help/pll~-help.pd'
with open(p, 'w') as fh:
    fh.write(txt)
print(p)
