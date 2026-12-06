# generates pieces/testgear/<n>/help/te.<n>~-help.pd
import math, os
ROOT = os.path.dirname(os.path.abspath(__file__))
COMMON = ('drag a value at the bottom up / down (or wheel on it: Shift finer) \\; click a tab at the top '
          '(or send its name) for the mode \\; clear: to rest \\; print posts the arguments that make the box as it is now')

# per piece: title, text, the box's height, its creation arguments, messages to it,
# sources (Pd lines with {y}, the index of the one feeding each signal inlet), outputs
P = {
 'bfo': dict(title='[te.bfo~] beat-frequency oscillator (General Radio 713 \\, the 1930s audio generator)',
   text='two 100 kHz oscillators beat together: 20 Hz .. 20 kHz in one turn of the dial \\; drift: it wanders \\, and more while it warms up (after clear) \\; couple: near zero beat the two pull on each other: low notes come out lower and bent \\, and below couple Hz they lock and the sound stops \\; sweep mode: the motor turns the dial 20 Hz .. 20 kHz over time s (bang: from the start) \\; params: freq level couple drift time \\; a float sets freq \\; drag on the dial: 2 octaves a face (Shift: finer) \\; outlet 1: the dial frequency as it turns',
   h=140, args='440 0.5 4 0.3 30 dial',
   msgs=['freq 30', 'freq 12', 'freq 6', 'freq 1000', 'couple 0', 'couple 15', 'drift 1', 'sweep', 'dial', 'bang', 'clear', 'print'],
   srcs=[], audio=0, floats=(1, 1)),
 'scope': dict(title='[te.scope~] oscilloscope with a free-running thyratron time base (DuMont 208 \\, 1930s-40s)',
   text='no trigger: the sweep runs free at its own rate \\; sync feeds a little of the signal to the thyratron so the picture locks when the sweep is just below the signal (or a whole fraction of it) - off \\, it rolls \\; params: sweep sync gain persist focus \\; xy mode: inlet 1 across (Lissajous) \\; in sweep mode a signal on inlet 1 is the external sync \\; drag across the screen: the sweep vernier (an octave a face \\, Shift: finer) \\; outlet 0: the sweep sawtooth',
   h=180, args='215 0.3 1 0.05 0.7 sweep',
   msgs=['sweep 215', 'sweep 107', 'sweep 230', 'sync 0', 'sync 0.6', 'persist 0.5', 'focus 0.2', 'gain 3', 'xy', 'sweep', 'print'],
   srcs=[('osc~ 220', 0), ('osc~ 330', None)], xy=True, audio=None, floats=None),
 'meter': dict(title='[te.meter~] needle level meters \\, a pair: VU (1939) \\, BBC PPM (1938) \\, vacuum-tube voltmeter',
   text='each needle is a mass on a spring with its damping: it overshoots \\, quivers on low notes \\, knocks the pins \\; vu: average \\, 99% in 0.3 s \\; ppm: peaks \\, catches in about 10 ms \\, falls 24 dB in 2.8 s \\, marks 1 .. 7 (4: alignment) \\; vtvm: volts and dB \\, slow \\; ref: the dBFS of a sine peak reading 0 VU / mark 4 / 0 dB \\; inlets: left \\, right \\; outlet 0: left and right in dB from ref \\, 20 a second',
   h=140, args='-18 vu',
   msgs=['vu', 'ppm', 'vtvm', 'ref -12', 'ref -18', 'print'],
   srcs=[('osc~ 440', 0)], levels=[('0.126', '-18 dBFS'), ('0.4', '-8'), ('0.03', '-30')], audio=None, floats=(0, 2)),
 'analyzer': dict(title='[te.analyzer~] swept heterodyne wave analyzer (GR 736A \\, HP 302A \\, the Panoramic adaptors)',
   text='one narrow band at a time \\, its width a share of its frequency (bw %) \\; a real filter: as slow as it is narrow \\, so a fast sweep (time) smears the peaks low and late - slow it for a true picture \\; pan: a long-persistence CRT \\; chart: the level recorder pen on paper \\; tune: stopped at freq \\, a meter reads the band \\; params: time bw range freq top \\; bang: sweep from the start \\; click the screen: tune to there \\; outlet 0: the band \\, mixed back up (listen to the sweep) \\; outlet 1: frequency and level (dBFS) \\, 20 a second',
   h=160, args='8 6 60 1000 0 pan',
   msgs=['time 2', 'time 30', 'bw 1', 'bw 15', 'pan', 'chart', 'tune', 'freq 220', 'freq 440', 'bang', 'print'],
   srcs=[('phasor~ 220', 0)], audio=0, floats=(1, 2)),
 'counter': dict(title='[te.counter~] electronic counter with nixie tubes (HP 524A \\, 1953)',
   text='a Schmitt trigger turns the input into events at trig \\, decade counters count them while the gate is open \\; freq: events per gate (a 1 s gate reads to 1 Hz \\, 0.1 s to 10 Hz) \\, in kHz \\; period: the time of gate x 100 periods in 1 MHz ticks (the better way for low notes) \\, in ms \\; total: every event since bang / clear \\; params: gate trig \\; outlet 0: the result at the end of each gate',
   h=100, args='1 0 freq',
   msgs=['freq', 'period', 'total', 'gate 0.1', 'gate 1', 'gate 10', 'trig 0.5', 'bang', 'print'],
   srcs=[('osc~ 440', 0)], tones=['440', '1234.5', '27.5'], audio=None, floats=(0, 1)),
 'strobe': dict(title='[te.strobe~] stroboscopic tuner (Conn Strobotuner \\, 1936)',
   text='a disc of bands (each an octave above the one inside) spins at the note selected \\; a neon lamp flashes with the input: in tune a band stands still \\, sharp it creeps one way \\, flat the other \\, far off it blurs \\; params: note (C .. B) a4 gain \\; auto: the selector follows the note it hears \\; outlet 0: cents off on the clearest band (sharp: positive) \\, 10 a second',
   h=130, args='9 440 4 manual',
   msgs=['note 9', 'note 0', 'a4 442', 'a4 440', 'gain 20', 'manual', 'auto', 'print'],
   srcs=[('osc~ 440', 0)], tones=['440', '440.5', '437', '261.63', '220'], audio=None, floats=(0, 1)),
 'distortion': dict(title='[te.distortion~] distortion analyzer (HP 330B \\, 331A \\, 334A)',
   text='a tuned notch takes the fundamental out and the needle reads what is left (harmonics \\, hum \\, hiss: THD+N) against the whole \\; level: the input in dBFS \\; manual: null it by hand with freq and fine (%) for the lowest reading \\; auto: the notch follows the fundamental (bang: search again) \\; the notch takes a little of the harmonics too (2nd 1.6 dB low \\, 3rd 0.6) \\; range: full scale % \\; filter 400: the high pass that keeps hum out \\; params: freq fine range filter \\; a float sets freq \\; drag on the face: tune (Shift: finer) \\; outlet 0: what the meter hears \\; outlet 1: percent and dB (level mode: rms and dBFS) \\, 10 a second',
   h=140, args='1000 0 1 0 auto',
   msgs=['level', 'manual', 'auto', 'fine 0.5', 'fine 0', 'range 0.3', 'range 3', 'range 30', 'filter 400', 'filter 0', 'bang', 'print'],
   srcs=[('osc~ 1000', 0)], drive=True, audio=0, floats=(1, 2)),
}

def lines_of(t, width=95):
    # a comment wraps at its width; \; breaks the line
    return sum(max(1, math.ceil(len(seg.strip()) / width)) for seg in t.split('\\;'))

for n, d in P.items():
    cls = f'te.{n}~'
    L = []; C = []
    def obj(s):
        L.append(s); return len(L) - 1
    obj(f'#X text 20 14 {d["title"]}, f 95;')
    text = d['text'] + ' \\; ' + COMMON
    obj(f'#X text 20 50 {text}, f 95;')
    y = 50 + 17 * lines_of(text) + 30
    feeds = {}
    if d['srcs']:
        x = 20
        for s, inlet in d['srcs']:
            o = obj(f'#X obj {x} {y + 30} {s};')
            if 'tones' in d and inlet == 0:
                tm = [obj(f'#X msg {x + 110 + 70 * i} {y} {t};') for i, t in enumerate(d['tones'])]
                C += [(m, 0, o, 0) for m in tm]
                obj(f'#X text {x + 110 + 70 * len(tm)} {y} the tone (Hz), f 12;')
            if n == 'analyzer':
                # a saw, centred
                c = obj(f'#X obj {x} {y + 60} -~ 0.5;'); C.append((o, 0, c, 0)); o = c
            if n == 'distortion':
                # how hard it drives a clipper: the distortion to read
                g = obj(f'#X obj {x} {y + 60} *~ 0.3;'); C.append((o, 0, g, 0))
                cl = obj(f'#X obj {x} {y + 90} clip~ -0.45 0.45;'); C.append((g, 0, cl, 0))
                for i, (v, t) in enumerate([('0.3', 'clean'), ('0.47', 'just clipping'), ('0.9', 'hard')]):
                    m = obj(f'#X msg {x + 110 + 60 * i} {y} {v};'); C.append((m, 0, g, 1))
                obj(f'#X text {x + 300} {y} level into the clipper: 0.3 clean \\, 0.47 just clipping \\, 0.9 hard, f 24;')
                o = cl
            if n == 'meter':
                # one level for both sides
                g = obj(f'#X obj {x} {y + 60} *~ 0.126;'); C.append((o, 0, g, 0))
                for i, (v, t) in enumerate(d['levels']):
                    m = obj(f'#X msg {x + 110 + 60 * i} {y} {v};'); C.append((m, 0, g, 1))
                obj(f'#X text {x + 300} {y} peak level: 0.126 is -18 dBFS (0 VU at ref -18), f 24;')
                if inlet == 0:
                    feeds[0] = g
                    feeds[1] = g
                o = None
            if n == 'scope' and inlet is None:
                # xy: the second sine across, on with 1
                g = obj(f'#X obj {x} {y + 60} *~ 0;'); C.append((o, 0, g, 0))
                m1 = obj(f'#X msg {x + 80} {y} 1;'); m0 = obj(f'#X msg {x + 110} {y} 0;')
                C += [(m1, 0, g, 1), (m0, 0, g, 1)]
                obj(f'#X text {x + 140} {y} 330 Hz into inlet 1: 1 on (xy mode \\, or external sync in sweep mode) \\, 0 off, f 30;')
                feeds[1] = g
                o = None
            if o is not None and inlet is not None and inlet not in feeds:
                feeds[inlet] = o
            if n == 'meter':
                break
            x += 220 if n == 'scope' else 0
        y += 150 if n == 'distortion' else 120
    box = obj(f'#X obj 20 {y} {cls} {d["args"]};')
    for i, o in feeds.items():
        C.append((o, 0, box, i))
    ms = [obj(f'#X msg 300 {y + 28 * i} {m};') for i, m in enumerate(d['msgs'])]
    C += [(m, 0, box, 0) for m in ms]
    y2 = max(y + d['h'] + 40, y + 28 * len(d['msgs']) + 10)
    if d['floats']:
        outlet, k = d['floats']
        if k == 1:
            f = obj(f'#X floatatom 20 {y2} 10 0 0 0 - - - 0;'); C.append((box, outlet, f, 0))
        else:
            u = obj(f'#X obj 20 {y2} unpack f f;'); C.append((box, outlet, u, 0))
            for j in range(2):
                f = obj(f'#X floatatom {20 + 90 * j} {y2 + 30} 9 0 0 0 - - - 0;'); C.append((u, j, f, 0))
        y2 += 70
    if d['audio'] is not None:
        g = obj(f'#X obj 20 {y2} *~ 0.1;'); cl = obj(f'#X obj 20 {y2 + 30} clip~ -0.25 0.25;'); dac = obj(f'#X obj 20 {y2 + 60} dac~;')
        obj(f'#X text 160 {y2 + 30} quiet: gain 0.1 and a hard limit, f 30;')
        C += [(box, d['audio'], g, 0), (g, 0, cl, 0), (cl, 0, dac, 0), (cl, 0, dac, 1)]
        y2 += 90
    dsp = obj(f'#X msg 160 {y2 - 20 if d["audio"] is not None else y2} \\; pd dsp 1;')
    y2 += 60
    txt = f'#N canvas 100 80 780 {y2 + 40} 12;\n' + '\n'.join(L) + '\n' + '\n'.join(f'#X connect {a} {b} {c} {e};' for a, b, c, e in C) + '\n'
    p = f'{ROOT}/{n}/help/{cls}-help.pd'
    open(p, 'w').write(txt)
    print(p)
