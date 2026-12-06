# generates pieces/oscillators/<n>/help/ao.<n>~-help.pd
import os
ROOT=os.path.dirname(os.path.abspath(__file__))
P={
 'saw':dict(title='[ao.saw~] sawtooth core VCO (Moog 921 \\, Minimoog \\, ARP 2600 \\, CEM3340)',
   params='freq pw track drift', modes='saw pulse tri sine',
   extra='track: the reset time (0 .. 20 us): high notes go flat \\, the triangle gets its notch \; bang: restart the cycle (hard sync now)',
   args='110 0.5 0.1 0.3 saw',
   msgs=['freq 55','freq 220','pw 0.15','track 1','drift 1','saw','pulse','tri','sine','bang','print']),
 'tri':dict(title='[ao.tri~] triangle core VCO with through-zero FM (Buchla 259 \\, Make Noise DPO)',
   params='freq lin timbre drift', modes='tri sine square fold',
   extra='lin: how much of inlet 1 is linear FM \\, f (1 + fm): past -1 the wave runs backwards (through zero) - try lin 1 with FM depth 2 at 100 Hz \; timbre: the folder (mode fold) \; bang: restart the cycle',
   args='220 0 0.3 0.2 sine',
   msgs=['freq 110','lin 1','lin 0','timbre 0.8','tri','sine','square','fold','print']),
 'dco':dict(title='[ao.dco~] digitally controlled oscillator (Roland Juno-6 / 60 / 106)',
   params='freq pw sub lag', modes='saw pulse sub mix',
   extra='never drifts \; lag: the ramp current follows the pitch late (0 .. 50 ms): jump the pitch and the ramps come up short \\, then grow back \; sub: the sub octave in mix \; bang: restart the cycle',
   args='220 0.5 0.5 0.3 saw',
   msgs=['freq 110','freq 440','lag 1','pw 0.2','sub 1','saw','pulse','sub','mix','print']),
 'cmos':dict(title='[ao.cmos~] CMOS Schmitt trigger RC oscillator (40106: Lunetta \\, noise boxes)',
   params='freq hyst center drift', modes='square fin',
   extra='hyst: the gap between the thresholds (small: the fin is a triangle \\, large: it curls) \; center: where they sit (the duty) \; drift: high by default \; bang: restart the cycle',
   args='220 0.45 0.5 0.6 square',
   msgs=['freq 80','freq 440','hyst 0.1','hyst 0.9','center 0.35','drift 1','square','fin','print']),
 'wien':dict(title='[ao.wien~] Wien bridge sine oscillator with a lamp (HP 200A)',
   params='freq gain lamp drift', modes='out quad',
   extra='it swells up from nothing \; the lamp holds the level \\, slowly: bang kicks it and the level bounces \; gain: past 3 \\, how hard it drives (1: into the rails) \; lamp: the filament time (s) \; clear: back to silence \; quad: the same sine a quarter cycle later \; inlet 2 (sync) does nothing here',
   args='440 0.15 0.25 0.1',
   msgs=['bang','gain 1','gain 0.15','lamp 1','lamp 0.05','freq 220','out','quad','clear','print']),
}
for n,d in P.items():
    cls=f'ao.{n}~'
    L=[]; C=[]
    def obj(s): L.append(s); return len(L)-1
    obj(f'#X text 20 14 {d["title"]}, f 95;')
    desc=f'params (in order \\, as creation arguments too): {d["params"]} \; modes: {d["modes"]} \; {d["extra"]} \; drag a value at the bottom up / down (or wheel on it) \; drag in the scope: x = {d["params"].split()[1]} \\, y = {d["params"].split()[2]} \; wheel in the scope: a semitone (Shift: a cent) \; inlet 0: freq as a signal (above 0 it takes over) \; inlet 1: FM (1 = an octave) \; inlet 2: hard sync (each upward crossing of 0) \; outlet 1: sync out (into another ao.*~ inlet 2) \; print posts the arguments that make the box as it is now'
    obj(f'#X text 20 50 {desc}, f 95;')
    top=50+16*(desc.count('\\;')+1)+40
    lfo=obj(f'#X obj 20 {top} osc~ 0.3;'); dep=obj(f'#X obj 20 {top+30} *~ 0;')
    m0=obj(f'#X msg 110 {top} 0;'); m1=obj(f'#X msg 140 {top} 0.5;'); m2=obj(f'#X msg 180 {top} 2;')
    obj(f'#X text 215 {top} FM depth \\, octaves (to inlet 1), f 16;')
    so=obj(f'#X obj 400 {top} osc~ 73;'); sg=obj(f'#X obj 400 {top+30} *~ 0;')
    s1=obj(f'#X msg 480 {top} 1;'); s0=obj(f'#X msg 510 {top} 0;')
    obj(f'#X text 545 {top} hard sync from a 73 Hz sine: 1 on \\, 0 off, f 20;')
    box=obj(f'#X obj 20 {top+90} {cls} {d["args"]};')
    ms=[obj(f'#X msg 300 {top+90+28*i} {m};') for i,m in enumerate(d['msgs'])]
    y=max(top+260, top+90+28*len(d['msgs'])+10)
    g=obj(f'#X obj 20 {y} *~ 0.1;'); cl=obj(f'#X obj 20 {y+30} clip~ -0.25 0.25;'); dac=obj(f'#X obj 20 {y+60} dac~;')
    obj(f'#X text 160 {y+30} quiet: gain 0.1 and a hard limit, f 30;')
    dsp=obj(f'#X msg 160 {y+70} \; pd dsp 1;')
    C+= [(lfo,0,dep,0),(m0,0,dep,1),(m1,0,dep,1),(m2,0,dep,1),(dep,0,box,1),(so,0,sg,0),(s1,0,sg,1),(s0,0,sg,1),(sg,0,box,2),(box,0,g,0),(g,0,cl,0),(cl,0,dac,0),(cl,0,dac,1)]
    C+= [(m,0,box,0) for m in ms]
    txt=f'#N canvas 100 80 780 {y+130} 12;\n'+'\n'.join(L)+'\n'+'\n'.join(f'#X connect {a} {b} {c} {e};' for a,b,c,e in C)+'\n'
    p=f'{ROOT}/{n}/help/{cls}-help.pd'; open(p,'w').write(txt); print(p)
