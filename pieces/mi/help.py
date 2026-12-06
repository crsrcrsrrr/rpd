# generates pieces/mi/<n>/help/mi.<n>~-help.pd
import math, os
ROOT = os.path.dirname(os.path.abspath(__file__))
COMMON = ('drag a dial up / down (or wheel on it: Shift finer) \\; click the arrows at the top '
          '(or wheel on the name) for the model \\; or send the knob name and a value \\, the model name \\, or model n \\; '
          'jacks: pitch 1 = an octave \\, other CVs and audio 1 = 5 V \\, triggers above 0.5 \\; '
          'clear: as switched on \\; print posts the arguments that make the box as it is now')

# per module: title, text, box height, args, messages, the inlet a metro strikes (or None),
# the number of signal inlets, sines into inlets (src: [(freq, [inlets])]), the outlets heard
# (left, right)
P = {
 'plaits': dict(title='[mi.plaits~] Mutable Instruments Plaits: macro oscillator (its own code \\, firmware 1.2)',
   text='24 models in three banks: vcf phase fm6a fm6b fm6c terrain machine chip \\; va shaper fm grain additive table chords speech \\; swarm noise particle string modal kick snare hihat \\; knobs: note harmonics timbre morph fm tmod mmod (the attenuverters) decay colour (the low pass gate) \\; jacks in: trig level v/oct fm harm timbre morph model \\; out \\, aux \\; trig patched (or after a bang): the LPG and the decay envelope follow the strikes \\; clear sets it free-running again',
   h=160, args='48 0.5 0.5 0.5 0 0 0 0.5 0.5 va',
   msgs=['va', 'string', 'modal', 'kick', 'chords', 'speech', 'harmonics 0.8', 'timbre 0.2', 'morph 0.9', 'note 36', 'bang', 'clear', 'print'],
   trig=0, nin=8, src=[]),
 'rings': dict(title='[mi.rings~] Mutable Instruments Rings: resonator (its own code)',
   text='models: modal sympathetic string (the panel) \\, fm quantized reverb (the hidden ones) \\, formant chorus verb formant2 ensemble verb2 (the easter egg: Disastrous Peace \\, a string synth) \\; knobs: note structure brightness damping position fm (the attenuverter) poly (1 2 4 voices) \\; jacks in: in (audio: excites it \\; unpatched it strikes itself) strum v/oct fm struct bright damp pos \\; out (odd voices) \\, aux (even) \\; bang: strum',
   h=150, args='36 0.4 0.5 0.5 0.5 0 1 modal',
   msgs=['modal', 'sympathetic', 'string', 'fm', 'chorus', 'structure 0.7', 'brightness 0.8', 'damping 0.8', 'poly 4', 'bang', 'print'],
   trig=1, nin=8, src=[]),
 'elements': dict(title='[mi.elements~] Mutable Instruments Elements: modal synthesis voice (its own code)',
   text='an exciter (bow \\, blow \\, strike) into a resonator and a reverb \\; models: modal string strings ominous (the easter egg) \\; knobs: contour bow blow strike (levels) flow mallet (blow and strike meta) bowt blowt striket (timbres) coarse fine fm geometry brightness damping position space \\; jacks in: blow strike (audio into the exciters) gate v/oct fm strength geom bright damp pos space timbre \\; out \\, aux \\; bang: a 50 ms gate',
   h=200, args='0.5 0 0 0.7 0.5 0.5 0.5 0.5 0.5 29 0 0 0.4 0.5 0.5 0.3 0.3 modal',
   msgs=['modal', 'string', 'strings', 'ominous', 'bow 0.8', 'strike 0', 'blow 0.6', 'geometry 0.8', 'space 0.8', 'bang', 'print'],
   trig=2, nin=12, src=[]),
 'tides2': dict(title='[mi.tides2~] Mutable Instruments Tides (2018): slopes \\, LFOs \\, oscillators (its own code)',
   text='models (the output mode): gates amps phases freqs \\; knobs: freq shape slope smooth shift \\, their attenuverters fmamt shpamt slpamt smtamt shfamt \\, ramp (0 AD \\, 1 looping \\, 2 AR) \\, range (0: 1/8 Hz \\, 1: 2 Hz \\, 2: C3 \\, audio) \\; jacks in: trig clock v/oct fm shape slope smooth shift \\; outs 1 .. 4 (1 = 5 V) \\; amps: shift sends the wave across the outputs (in the middle to none) \\; a rising edge on trig or clock patches that jack \\; unpatch trig / clock / fm pulls it out \\; bang: a trigger \\; here: outs 1 and 2 to the speakers',
   h=170, args='0.5 0.5 0.5 0.5 0.5 0 0 0 0 0 1 2 phases',
   msgs=['gates', 'amps', 'phases', 'freqs', 'shift 0.8', 'shape 0.2', 'slope 0.9', 'smooth 0.8', 'ramp 0', 'range 1', 'bang', 'unpatch trig', 'print'],
   trig=None, nin=8, src=[], outs=(0, 1)),
 'warps': dict(title='[mi.warps~] Mutable Instruments Warps: meta-modulator (its own code)',
   text='two signals \\, the carrier and the modulator \\, through one of a range of algorithms: crossfade \\, cross-folding \\, diode ring modulation \\, digital ring modulation \\, XOR \\, comparator \\, vocoder (algorithm 0 .. 1) \\; models: ext (the carrier jack) \\, sine tri saw (an internal oscillator as the carrier \\, its note on level1) \\, shifter (the easter egg: a frequency shifter \\, the shift on algorithm) \\; knobs: algorithm timbre level1 level2 \\; jacks in: carrier modulator level1 level2 algo timbre \\; out \\, aux \\; here: 220 Hz carrier \\, 331 Hz modulator',
   h=130, args='0.25 0.5 0.8 0.8 ext',
   msgs=['ext', 'sine', 'saw', 'shifter', 'algorithm 0', 'algorithm 0.25', 'algorithm 0.5', 'algorithm 0.7', 'algorithm 0.9', 'timbre 0.9', 'print'],
   trig=None, nin=6, src=[(220, [0]), (331, [1])]),
 'beads': dict(title='[mi.beads~] Mutable Instruments Beads: granular texture synthesizer (its own code)',
   text='grains of what comes in (or of wavetables) \\, a delay and a reverb \\; models (the quality): digital vintage clean dirty (tape) \\, synth (no input: wavetable grains \\, feedback picks the bank) \\; knobs: time size shape pitch \\, their attenuverters timeamt sizeamt shapeamt pitchamt (nothing patched: + a smooth random walk \\, - random jumps) \\, density (below the middle regular grains \\, above random \\, in it only on seeds) \\, feedback drywet reverb \\, lock (grains all the time \\; off \\, as the module \\, only from the seed jack or bang) \\; jacks in: left right seed freeze time size shape v/oct density \\; left \\, right \\; freeze 0/1 \\, mono 0/1 \\, gatemode 0/1 \\, trim \\; bang: a seed \\; clear: empty the buffer \\; size all the way up: a delay',
   h=170, args='0.1 0.4 0.5 0 0.3 0 0 0 0.7 0.3 0.7 0.3 1 digital',
   msgs=['digital', 'dirty', 'synth', 'time 0.6', 'size 0.9', 'size 1', 'pitch 12', 'pitchamt -0.5', 'density 0.3', 'freeze 1', 'freeze 0', 'lock 0', 'bang', 'clear', 'print'],
   trig=None, nin=9, src=[(220, [0]), (330, [1])]),
}

def lines_of(t, width=95):
    return sum(max(1, math.ceil(len(seg.strip()) / width)) for seg in t.split('\\;'))

def gen(n, d):
    cls = f'mi.{n}~'
    L = []; C = []
    def obj(s):
        L.append(s); return len(L) - 1
    obj(f'#X text 20 14 {d["title"]}, f 95;')
    text = d['text'] + ' \\; ' + COMMON
    obj(f'#X text 20 50 {text}, f 95;')
    y = 50 + 17 * lines_of(text) + 50
    feeds = {}
    if d['trig'] is not None:
        t1 = obj(f'#X msg 20 {y} 1;'); t0 = obj(f'#X msg 50 {y} 0;')
        obj(f'#X text 80 {y} strike it every 600 ms: 1 on \\, 0 off, f 30;')
        met = obj(f'#X obj 20 {y + 30} metro 600;')
        # a 10 ms pulse into the trigger jack
        msg = obj(f'#X msg 20 {y + 60} 1 \\, 0 10;')
        ln = obj(f'#X obj 20 {y + 90} vline~;')
        C += [(t1, 0, met, 0), (t0, 0, met, 0), (met, 0, msg, 0), (msg, 0, ln, 0)]
        feeds[d['trig']] = ln
        y += 130
    for i, (f, inl) in enumerate(d['src']):
        o = obj(f'#X obj {20 + 100 * i} {y} osc~ {f};')
        for j in inl:
            feeds[j] = o
    if d['src']:
        obj(f'#X text {20 + 100 * len(d["src"])} {y} sines in, f 20;')
        y += 40
    box = obj(f'#X obj 20 {y} {cls} {d["args"]};')
    for i, o in feeds.items():
        C.append((o, 0, box, i))
    ms = [obj(f'#X msg 400 {y + 28 * i} {m};') for i, m in enumerate(d['msgs'])]
    C += [(m, 0, box, 0) for m in ms]
    y2 = max(y + d['h'] + 40, y + 28 * len(d['msgs']) + 10)
    g = obj(f'#X obj 20 {y2} *~ 0.1;'); g2 = obj(f'#X obj 120 {y2} *~ 0.1;')
    cl = obj(f'#X obj 20 {y2 + 30} clip~ -0.25 0.25;'); cl2 = obj(f'#X obj 120 {y2 + 60} clip~ -0.25 0.25;')
    dac = obj(f'#X obj 20 {y2 + 90} dac~;')
    obj(f'#X text 260 {y2 + 30} quiet: gain 0.1 and a hard limit \\; left \\, right, f 30;')
    obj(f'#X msg 260 {y2 + 90} \\; pd dsp 1;')
    oa, ob = d.get('outs', (0, 1))
    C += [(box, oa, g, 0), (box, ob, g2, 0), (g, 0, cl, 0), (g2, 0, cl2, 0), (cl, 0, dac, 0), (cl2, 0, dac, 1)]
    y2 += 150
    txt = f'#N canvas 100 80 860 {y2 + 40} 12;\n' + '\n'.join(L) + '\n' + '\n'.join(f'#X connect {a} {b} {c} {e};' for a, b, c, e in C) + '\n'
    p = f'{ROOT}/{n}/help/{cls}-help.pd'
    os.makedirs(os.path.dirname(p), exist_ok=True)
    open(p, 'w').write(txt)
    print(p)

for n, d in P.items():
    gen(n, d)
