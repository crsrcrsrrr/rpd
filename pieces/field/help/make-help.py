import sys
objs=[]; conns=[]
def add(rec):
    objs.append(rec); return len(objs)-1
def T(x,y,t,w=None):
    return add(f'#X text {x} {y} {t}' + (f', f {w}' if w else '') + ';')
def M(x,y,t): return add(f'#X msg {x} {y} {t};')
def O(x,y,t): return add(f'#X obj {x} {y} {t};')
def tgl(x,y): return add(f'#X obj {x} {y} tgl 19 0 empty empty empty 0 -10 0 12 #fcfcfc #000000 #000000 0 1;')
def C(a,o,b,i=0): conns.append(f'#X connect {a} {o} {b} {i};')

FY=430  # the field box's top
T(20,10,'[field] - a rhythm field. Signals travel a 32 x 32 grid \\, each at its own speed. Emitters (E) shoot by themselves \; manifestors (+ on the edge) shoot when their inlet is played. Redirectors \\, carousels \\, mirrors \\, walls \\, accelerators and splitters steer the signals \; sensors fire when one reaches them. Arguments: [field <name> <bpm>].',90)

ctl=[]
T(20,130,'clock',None)
for k,t in enumerate(['start','stop','bpm 100','div 4','bang','sync']):
    ctl.append(M(20,155+k*28,t))
T(90,155,'bang: one step \; div: steps a beat \; MIDI clock: clock (24 a beat) + start / stop / continue',13)

T(200,130,'build (x y: -1 .. 32)',None)
for k,t in enumerate(['emitter 25 25 left 4 0.5','redirect 15 10 down','sensor 15 20','inlet -1 10','mirror 10 10 45','carousel 15 15 right 2','wall 12 3','erase 15 10','clear']):
    ctl.append(M(200,155+k*28,t))

T(470,130,'generate',None)
for k,t in enumerate(['gen','ungenerate','choose 1','pick 1','manifestors 6','rate 5','stats']):
    ctl.append(M(470,155+k*28,t))
ta=tgl(470,357); ma=M(495,355,'auto \\$1'); C(ta,0,ma); ctl.append(ma)
tb=tgl(470,385); mb=M(495,383,'bounce \\$1'); C(tb,0,mb); ctl.append(mb)
T(600,130,'gen: a new interior (wave function collapse from your layout + an example of every type) with manifestors around the sides \; ungenerate undoes it. choose 1: pick from 30 fields made ahead \; pick k takes the k-th best. rate: triggers a second a generation aims at. auto: the manifestors shoot by themselves at random. bounce: the edge reflects signals (bounces n times).',40)

# the inlets: manifestor 0 and 1
t1=tgl(330,385); m1=O(355,385,'metro 500'); C(t1,0,m1)
b2=M(590,395,'bang'); v2=M(640,395,'100')

F=O(20,FY,'field field-demo')
for c in ctl: C(c,0,F)
C(m1,0,F,1); C(b2,0,F,2); C(v2,0,F,2)

BOT=FY+544
T(660,FY,'in the box: E emitter \\, R redirector \\, C carousel \\, M mirror \\, W wall (drag a line) \\, A / D accelerator / decelerator \\, Y splitter \\, + manifestor (on the edge) \\, S sensor \\, T through sensor (lets the signal go on) \\, X erase \; the arrow keys set the direction. Click places \\, drag paints \\, click an emitter or a redirector to turn it \\, click a + to shoot it. Wheel: period \\, number \\, angle or factor (Shift: an emitter\'s speed). Space starts / stops. GEN \\, AUTO and PICK as the messages. Right-click > Open shows it big.',34)
T(660,FY+300,'inlets: 0 takes the messages. Inlet k+1 is manifestor k: a bang shoots it \; a number 0..127 shoots it at that speed (32: a cell a step \\, 0: nothing). A manifestor hit by a signal turns 45 degrees.',34)
T(660,FY+430,'saving: the layout is kept in the patch when the patch is saved \\, so any [field] comes back as it was. With a name (field-demo here) it is also kept in field-demo.field beside the patch \\, written on every edit \; that file wins when both are there.',34)

# the outlets
y=BOT+30
ph=O(130,y,'print hits')
s0=O(227,y+40,'print s0'); s1=O(434,y+40,'print s1'); s2=O(641,y+40,'print s2')
C(F,0,ph); C(F,1,s0); C(F,2,s1); C(F,3,s2)
T(660,y+80,'outlet 0: every hit as sensor source-inlet velocity age (source-inlet: k+1 for manifestor k \\, 0 for an emitter \; velocity 0..127 \\, 32 = a cell a step \; age: ms since it was shot). Outlet n+1: sensor n alone (source-inlet velocity age) \; outlets appear as sensors are made.',34)
up=O(20,y+40,'unpack f f f f')
mul=O(20,y+75,'* 7'); add_=O(20,y+100,'+ 48'); mt=O(20,y+125,'mtof'); osc=O(20,y+150,'osc~')
dv=O(120,y+75,'/ 127'); env=M(120,y+100,'\\$1 2 \\, 0 300 2'); vl=O(120,y+150,'vline~')
amp=O(20,y+180,'*~'); g=O(20,y+205,'*~ 0.1'); clip=O(20,y+230,'clip~ -0.25 0.25'); dac=O(20,y+260,'dac~')
C(F,0,up); C(up,0,mul); C(mul,0,add_); C(add_,0,mt); C(mt,0,osc)
C(up,2,dv); C(dv,0,env); C(env,0,vl)
C(osc,0,amp); C(vl,0,amp,1); C(amp,0,g); C(g,0,clip); C(clip,0,dac,0); C(clip,0,dac,1)
on=M(230,y+205,'\; pd dsp 1'); off=M(320,y+205,'\; pd dsp 0')
T(230,y+90,'a sound from outlet 0: sensor -> pitch \\, velocity -> loudness (quiet: gain 0.1 and a hard limit)',24)

out=['#N canvas 0 0 1100 1000 12;']+objs+conns
open(sys.argv[1],'w').write('\n'.join(out)+'\n')
print(len(objs),'objects',len(conns),'cords')
