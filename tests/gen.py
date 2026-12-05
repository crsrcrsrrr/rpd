#!/usr/bin/env python3
"""Generate test patches.  Each patch runs in batch mode and quits by itself.
Control tests print; DSP tests also write a WAV with writesf~ to OUT/<name>.wav."""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PATCHES = os.path.join(HERE, "patches")
OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, "out")


class P:
    def __init__(self, name="", sub=False):
        self.lines = []
        self.n = 0
        self.name = name
        self.sub = sub

    def _add(self, line):
        self.lines.append(line)
        i = self.n
        self.n += 1
        return i

    def obj(self, text, x=None, y=None):
        x = 10 + 15 * self.n if x is None else x
        y = 10 + 20 * self.n if y is None else y
        return self._add(f"#X obj {x} {y} {text};")

    def msg(self, text):
        text = text.replace("\\,", ",").replace(",", " \\,")
        return self._add(f"#X msg 10 {10 + 20 * self.n} {text};")

    def atom(self, rest):
        return self._add(f"#X floatatom 10 {10 + 20 * self.n} {rest};")

    def text(self, t):
        return self._add(f"#X text 10 10 {t};")

    def c(self, a, o, b, i=0):
        self.lines.append(f"#X connect {a} {o} {b} {i};")

    def chain(self, *ids):
        for a, b in zip(ids, ids[1:]):
            self.c(a, 0, b, 0)

    def subpatch(self, name, inner, x=None):
        self.lines.append(f"#N canvas 0 50 450 300 {name} 0;")
        self.lines.extend(inner.lines)
        x = 10 + 15 * self.n if x is None else x
        return self._add(f"#X restore {x} {10 + 20 * self.n} pd {name};")

    def array(self, name, size, data=None):
        self.lines.append("#N canvas 0 50 450 250 (subpatch) 0;")
        self.lines.append(f"#X array {name} {size} float 0;")
        if data:
            self.lines.append("#A 0 " + " ".join(str(v) for v in data) + ";")
        self.lines.append("#X coords 0 1 100 -1 200 140 1;")
        return self._add(f"#X restore 10 {10 + 20 * self.n} graph;")

    def finish(self, quit_ms=100):
        lb = self.obj("loadbang")
        d = self.obj(f"del {quit_ms}")
        q = self.msg("\\; pd quit")
        self.chain(lb, d, q)

    def text_out(self):
        return "#N canvas 0 50 450 300 12;\n" + "\n".join(self.lines) + "\n"


tests = {}


def test(fn):
    tests[fn.__name__] = fn
    return fn


def save(name, p, extra_files=None):
    with open(os.path.join(PATCHES, name + ".pd"), "w") as f:
        f.write(p.text_out())
    for fname, q in (extra_files or {}).items():
        with open(os.path.join(PATCHES, fname), "w") as f:
            f.write(q if isinstance(q, str) else q.text_out())


# ---------------------------------------------------------------- control


@test
def c_trigger():
    p = P()
    lb = p.obj("loadbang")
    t = p.obj("t b f s l a")
    m = p.msg("1 2 3")
    m2 = p.msg("foo 7")
    m3 = p.msg("5")
    pr = [p.obj(f"print o{i}") for i in range(5)]
    p.c(lb, 0, m)
    p.c(lb, 0, m2)
    p.c(lb, 0, m3)
    for src in (m, m2, m3):
        p.c(src, 0, t)
    for i in range(5):
        p.c(t, i, pr[i])
    p.finish()
    return p


@test
def c_counter_until():
    p = P()
    lb = p.obj("loadbang")
    m = p.msg("5")
    u = p.obj("until")
    f = p.obj("f")
    add = p.obj("+ 1")
    pr = p.obj("print count")
    p.chain(lb, m, u, f, add)
    p.c(add, 0, f, 1)
    p.c(f, 0, pr)
    # until stopped from the right
    m2 = p.msg("bang")
    u2 = p.obj("until")
    f2 = p.obj("f")
    a2 = p.obj("+ 1")
    sel = p.obj("sel 4")
    pr2 = p.obj("print u2")
    p.chain(lb, m2, u2, f2, a2)
    p.c(a2, 0, f2, 1)
    p.c(f2, 0, sel)
    p.c(sel, 0, u2, 1)
    p.c(f2, 0, pr2)
    p.finish()
    return p


@test
def c_route_select():
    p = P()
    lb = p.obj("loadbang")
    msgs = [p.msg(t) for t in ["foo 1 2", "bar baz", "list foo 3", "qux", "3", "symbol foo", "bang", "list 1 2", "float 4"]]
    r = p.obj("route foo bar float bang list symbol")
    prs = [p.obj(f"print r{i}") for i in range(7)]
    rf = p.obj("route 1 3 4")
    prf = [p.obj(f"print rf{i}") for i in range(4)]
    s = p.obj("sel 3 foo 4")
    prs2 = [p.obj(f"print s{i}") for i in range(4)]
    s1 = p.obj("select 1")
    prs1 = [p.obj(f"print s1_{i}") for i in range(2)]
    for m in msgs:
        p.c(lb, 0, m)
        p.c(m, 0, r)
        p.c(m, 0, rf)
        p.c(m, 0, s)
        p.c(m, 0, s1)
    for i in range(7):
        p.c(r, i, prs[i])
    for i in range(4):
        p.c(rf, i, prf[i])
        p.c(s, i, prs2[i])
    for i in range(2):
        p.c(s1, i, prs1[i])
    p.finish()
    return p


@test
def c_pack_unpack():
    p = P()
    lb = p.obj("loadbang")
    pk = p.obj("pack 0 s 5")
    pr = p.obj("print pack")
    m1 = p.msg("symbol hey")
    m2 = p.msg("7 bob 9")
    m3 = p.msg("3")
    m4 = p.msg("bang")
    p.c(lb, 0, m1)
    p.c(m1, 0, pk, 1)
    p.c(lb, 0, m3)
    p.c(m3, 0, pk, 0)
    p.c(lb, 0, m2)
    p.c(m2, 0, pk, 0)
    p.c(lb, 0, m4)
    p.c(m4, 0, pk)
    p.c(pk, 0, pr)
    up = p.obj("unpack f s f")
    for i in range(3):
        q = p.obj(f"print up{i}")
        p.c(up, i, q)
    p.c(pk, 0, up)
    p.finish()
    return p


@test
def c_math():
    p = P()
    lb = p.obj("loadbang")
    ops = ["+ 2", "- 2", "* 2", "/ 0", "/ 4", "pow 2", "max 1", "min 1", "mod 3", "div 3", "% 3", "== 7", "!= 7", "> 3", "< 3",
           "&& 1", "|| 0", "& 6", "| 8", "<< 2", ">> 1", "log", "exp", "sqrt", "abs", "wrap", "mtof", "ftom", "dbtorms", "rmstodb",
           "dbtopow", "powtodb", "sin", "cos", "atan", "atan2 2", "clip -1 3", "int", "i", "f 9", "log 2", "tan"]
    vals = ["7", "-7.5", "0.25", "69", "100"]
    vm = [p.msg(v) for v in vals]
    for i, op in enumerate(ops):
        o = p.obj(op)
        pr = p.obj(f"print {op.replace(' ', '_')}")
        p.c(o, 0, pr)
        for m in vm:
            p.c(m, 0, o)
    for m in vm:
        p.c(lb, 0, m)
    p.finish()
    return p


@test
def c_misc():
    p = P()
    lb = p.obj("loadbang")
    # moses / swap / change / spigot
    seq = p.msg("1, 5, 5, 2, 10")
    mo = p.obj("moses 3")
    p.c(lb, 0, seq)
    p.c(seq, 0, mo)
    p.c(mo, 0, p.obj("print lo"))
    p.c(mo, 1, p.obj("print hi"))
    ch = p.obj("change")
    p.c(seq, 0, ch)
    p.c(ch, 0, p.obj("print change"))
    sw = p.obj("swap 9")
    p.c(seq, 0, sw)
    p.c(sw, 0, p.obj("print swapL"))
    p.c(sw, 1, p.obj("print swapR"))
    sp = p.obj("spigot")
    on = p.msg("1")
    p.c(seq, 0, sp)
    p.c(sp, 0, p.obj("print spig"))
    # value + send/receive + msg semicolons and dollars
    v1 = p.obj("value vv")
    v2 = p.obj("v vv")
    m = p.msg("42")
    b = p.msg("bang")
    p.c(lb, 0, b)
    p.c(lb, 0, m)
    p.c(m, 0, v1)
    p.c(b, 0, v2)
    p.c(v2, 0, p.obj("print value"))
    r = p.obj("r foo")
    p.c(r, 0, p.obj("print rfoo"))
    sm = p.msg("3 bar \\; foo \\$2 \\$1 \\, \\$1 \\; foo bang")
    p.c(lb, 0, sm)
    p.c(sm, 0, p.obj("print outlet"))
    snd = p.obj("s foo")
    m5 = p.msg("list a b c")
    p.c(lb, 0, m5)
    p.c(m5, 0, snd)
    # makefilename / list ops
    mf = p.obj("makefilename sample%03d.wav")
    p.c(seq, 0, mf)
    p.c(mf, 0, p.obj("print mf"))
    la = p.obj("list append x y")
    lp = p.obj("list prepend 0")
    ls = p.obj("list split 2")
    ll = p.obj("list length")
    lt = p.obj("list trim")
    m6 = p.msg("1 2 3")
    m7 = p.msg("hello world")
    p.c(lb, 0, m6)
    p.c(lb, 0, m7)
    for o in (la, lp, ls, ll, lt):
        p.c(m6, 0, o)
        p.c(m7, 0, o)
    p.c(la, 0, p.obj("print append"))
    p.c(lp, 0, p.obj("print prepend"))
    p.c(ls, 0, p.obj("print split0"))
    p.c(ls, 1, p.obj("print split1"))
    p.c(ls, 2, p.obj("print split2"))
    p.c(ll, 0, p.obj("print length"))
    p.c(lt, 0, p.obj("print trim"))
    p.c(on, 0, sp, 1)
    p.c(lb, 0, on)
    # symbol
    sy = p.obj("symbol")
    m8 = p.msg("symbol zz")
    p.c(lb, 0, m8)
    p.c(m8, 0, sy)
    p.c(sy, 0, p.obj("print sym"))
    p.finish()
    return p


@test
def c_expr():
    p = P()
    lb = p.obj("loadbang")
    exprs = ["expr $f1 * 2 + 1", "expr $f1 / 2", "expr $i1 / 2", "expr 1/2", "expr pow($f1 \\, 2)", "expr if($f1 > 3 \\, 1 \\, -1)",
             "expr $f1 % 3", "expr sqrt($f1) + abs(-$f1)", "expr min($f1 \\, 3) \\; max($f1 \\, 3)", "expr $f1 == 7 && $f2 == 0",
             "expr int($f1 * 1.7)", "expr floor(-$f1 / 4)", "expr ceil($f1 / 4)", "expr ($f1 + 1) * ($f1 - 1)", "expr exp(1) \\; log(10)",
             "expr fmod($f1 \\, 2.5)"]
    m = p.msg("7")
    m2 = p.msg("2.5")
    p.c(lb, 0, m)
    p.c(lb, 0, m2)
    for i, e in enumerate(exprs):
        o = p.obj(e)
        p.c(m, 0, o)
        p.c(m2, 0, o)
        nout = e.count("\\;") + 1
        for k in range(nout):
            p.c(o, k, p.obj(f"print e{i}_{k}"))
    p.finish()
    return p


@test
def c_time():
    p = P()
    lb = p.obj("loadbang")
    m = p.obj("metro 10")
    t = p.obj("t b b")
    tm = p.obj("timer")
    cnt = p.obj("f")
    add = p.obj("+ 1")
    sel = p.obj("sel 5")
    stop = p.msg("stop")
    p.c(lb, 0, m)
    p.c(m, 0, t)
    p.c(t, 0, tm, 1)
    p.c(t, 1, cnt)
    p.c(cnt, 0, add)
    p.c(add, 0, cnt, 1)
    p.c(cnt, 0, sel)
    p.c(sel, 0, stop)
    p.c(stop, 0, m)
    p.c(tm, 0, p.obj("print metro_t"))
    p.c(lb, 0, tm)
    d = p.obj("del 25")
    p.c(lb, 0, d)
    t2 = p.obj("timer")
    p.c(lb, 0, t2)
    p.c(d, 0, t2, 1)
    p.c(t2, 0, p.obj("print del_t"))
    pi = p.obj("pipe 15")
    m3 = p.msg("1, 2")
    p.c(lb, 0, m3)
    p.c(m3, 0, pi)
    p.c(pi, 0, p.obj("print pipe"))
    ln = p.obj("line 0 10")
    m4 = p.msg("10 50")
    p.c(lb, 0, m4)
    p.c(m4, 0, ln)
    p.c(ln, 0, p.obj("print line"))
    mk = p.obj("makenote 100 20")
    m5 = p.msg("60")
    p.c(lb, 0, m5)
    p.c(m5, 0, mk)
    pkk = p.obj("pack 0 0")
    p.c(mk, 1, pkk, 1)
    p.c(mk, 0, pkk, 0)
    p.c(pkk, 0, p.obj("print note"))
    p.finish(200)
    return p


@test
def c_subpatch_abs():
    p = P()
    lb = p.obj("loadbang")
    inner = P()
    i1 = inner.obj("inlet", x=200)
    i2 = inner.obj("inlet", x=20)
    pk = inner.obj("pack 0 0", x=50)
    o1 = inner.obj("outlet", x=300)
    o2 = inner.obj("outlet", x=10)
    inner.c(i1, 0, pk, 0)
    inner.c(i2, 0, pk, 1)
    inner.c(pk, 0, o1)
    inner.c(pk, 0, o2)
    sp = p.subpatch("sub", inner)
    ma = p.msg("1")
    mb = p.msg("2")
    p.c(lb, 0, mb)
    p.c(lb, 0, ma)
    p.c(mb, 0, sp, 1)
    p.c(ma, 0, sp, 0)
    p.c(sp, 0, p.obj("print sub0"))
    p.c(sp, 1, p.obj("print sub1"))
    ab = p.obj("t_abs 5 hello")
    ab2 = p.obj("t_abs 6 bye")
    m = p.msg("bang")
    p.c(lb, 0, m)
    p.c(m, 0, ab)
    p.c(m, 0, ab2)
    p.c(ab, 0, p.obj("print abs1"))
    p.c(ab2, 0, p.obj("print abs2"))
    cl = p.obj("clone t_clone 3")
    m2 = p.msg("1 10, 0 20, all 7, 2 5")
    p.c(lb, 0, m2)
    p.c(m2, 0, cl)
    p.c(cl, 0, p.obj("print clone"))
    p.finish()

    a = P()
    ai = a.obj("inlet")
    t = a.obj("t b b")
    m = a.msg("\\$1 \\$2")
    s0 = a.obj("s \\$0-x")
    r0 = a.obj("r \\$0-x")
    ao = a.obj("outlet")
    a.c(ai, 0, t)
    a.c(t, 0, m)
    a.c(m, 0, s0)
    a.c(r0, 0, ao)
    lb2 = a.obj("loadbang")
    m3 = a.msg("loaded \\$1")
    a.c(lb2, 0, m3)
    a.c(m3, 0, a.obj("print abs-load"))

    c = P()
    ci = c.obj("inlet")
    add = c.obj("+ \\$1")
    co = c.obj("outlet")
    c.chain(ci, add, co)
    return p, {"t_abs.pd": a, "t_clone.pd": c}


@test
def c_savestate():
    p = P()
    p.obj("t_ss 1")
    p.lines.append("#A saved 1 2 foo;")
    p.lines.append("#A saved bar \\$1;")
    p.obj("t_ss 2")
    p.obj("clone t_ss 3")
    p.lines.append("#A set 0;")
    p.lines.append("#A saved zero;")
    p.lines.append("#A set 2;")
    p.lines.append("#A saved two;")
    p.lines.append("#A set 2;")
    p.obj("clone t_ss 2")
    p.lines.append("#A saved last;")
    p.lines.append("#A set 7;")
    p.lines.append("#A saved ignored;")
    sv = p.obj("savestate")
    p.c(sv, 0, p.obj("print top"))
    m = p.msg("5")
    lb = p.obj("loadbang")
    p.c(lb, 0, m)
    p.c(m, 0, sv)
    p.finish()

    a = P()
    sv = a.obj("savestate")
    pr = a.obj("print state-\\$1")
    a.c(sv, 0, pr)
    inner = P()
    sv2 = inner.obj("savestate")
    inner.c(sv2, 0, inner.obj("print inner-state"))
    a.subpatch("in", inner)
    lb = a.obj("loadbang")
    a.c(lb, 0, a.obj("print loaded-\\$1"))
    return p, {"t_ss.pd": a}


@test
def c_gui():
    p = P()
    tg = p.obj("tgl 15 1 empty empty empty 17 7 0 10 #fcfcfc #000000 #000000 1 7")
    p.c(tg, 0, p.obj("print tgl_init"))
    sl = p.obj("hsl 128 15 0 100 0 1 empty empty empty -2 -8 0 10 #fcfcfc #000000 #000000 6350 1")
    p.c(sl, 0, p.obj("print hsl_init"))
    nb = p.obj("nbx 5 14 -1e+37 1e+37 0 1 empty empty empty 0 -8 0 10 #fcfcfc #000000 #000000 3.5 256")
    p.c(nb, 0, p.obj("print nbx_init"))
    rd = p.obj("hradio 15 1 1 8 empty empty empty 0 -8 0 10 #fcfcfc #000000 #000000 3")
    p.c(rd, 0, p.obj("print radio_init"))
    lb = p.obj("loadbang")
    t2 = p.obj("tgl 15 0 tsend trecv empty 17 7 0 10 #fcfcfc #000000 #000000 0 1")
    b = p.msg("bang")
    p.c(lb, 0, b)
    b2 = p.msg("bang")
    p.c(lb, 0, b2)
    p.c(b, 0, t2)
    p.c(b2, 0, t2)
    p.c(t2, 0, p.obj("print tgl"))
    rs = p.obj("r tsend")
    p.c(rs, 0, p.obj("print tsend"))
    m = p.msg("\\; trecv 5")
    p.c(lb, 0, m)
    rd2 = p.obj("vradio 15 1 0 4 empty empty empty 0 -8 0 10 #fcfcfc #000000 #000000 0")
    m2 = p.msg("9, -2, 2.7")
    p.c(lb, 0, m2)
    p.c(m2, 0, rd2)
    p.c(rd2, 0, p.obj("print vradio"))
    fa = p.atom("5 0 10 0 - - - 0")
    p.c(m2, 0, fa)
    p.c(fa, 0, p.obj("print fatom"))
    p.finish()
    return p


@test
def c_arrays():
    p = P()
    lb = p.obj("loadbang")
    arr = p.array("tab1", 8, [0, 1, 2, 3, 4, 5, 6, 7])
    tr = p.obj("tabread tab1")
    m = p.msg("3, -1, 9, 2.7")
    p.c(lb, 0, m)
    p.c(m, 0, tr)
    p.c(tr, 0, p.obj("print tabread"))
    tw = p.obj("tabwrite tab1")
    m2 = p.msg("100 2")
    p.c(lb, 0, m2)
    p.c(m2, 0, tw)
    ag = p.obj("array get tab1")
    b = p.msg("bang")
    p.c(lb, 0, b)
    p.c(b, 0, ag)
    p.c(ag, 0, p.obj("print get"))
    asz = p.obj("array size tab1")
    p.c(b, 0, asz)
    p.c(asz, 0, p.obj("print size"))
    m3 = p.msg("\\; tab1 resize 4 \\; tab1 const 0.5")
    p.c(lb, 0, m3)
    b2 = p.msg("bang")
    p.c(lb, 0, b2)
    p.c(b2, 0, ag)
    t = p.obj("table tt 10")
    ex = p.obj("expr tab1[1] + tab1[$f1]")
    p.c(b2, 0, ex)
    p.c(ex, 0, p.obj("print expr_tab"))
    p.finish()
    return p


@test
def c_new_objects():
    p = P()
    lb = p.obj("loadbang")
    # poly: 2 voices with stealing
    po = p.obj("poly 2 1")
    pk = p.obj("pack f f f")
    p.c(po, 0, pk, 0)
    p.c(po, 1, pk, 1)
    p.c(po, 2, pk, 2)
    p.c(pk, 0, p.obj("print poly"))
    m = p.msg("60 100, 62 100, 64 100, 62 0, 67 90, 60 0, stop")
    p.c(lb, 0, m)
    p.c(m, 0, po)
    # array max / min with index
    p.array("am", 6, [3, -2, 9, 9, -5, 1])
    amx = p.obj("array max am")
    amn = p.obj("array min am")
    b = p.msg("bang")
    p.c(lb, 0, b)
    p.c(b, 0, amx)
    p.c(b, 0, amn)
    p.c(amx, 0, p.obj("print max"))
    p.c(amx, 1, p.obj("print maxidx"))
    p.c(amn, 0, p.obj("print min"))
    p.c(amn, 1, p.obj("print minidx"))
    # expr assignment to value and table
    p.array("ea", 4)
    p.obj("value cnt")
    ex = p.obj("expr cnt = cnt + $f1 \\; ea[$f1] = $f1 * 10 \\; ea[2]")
    m2 = p.msg("1, 2, 3")
    p.c(lb, 0, m2)
    p.c(m2, 0, ex)
    p.c(ex, 0, p.obj("print ex0"))
    p.c(ex, 1, p.obj("print ex1"))
    p.c(ex, 2, p.obj("print ex2"))
    # oscformat / oscparse round trip
    of = p.obj("oscformat foo bar")
    m3 = p.msg("1 2.5 baz")
    p.c(lb, 0, m3)
    p.c(m3, 0, of)
    p.c(of, 0, p.obj("print osc"))
    op = p.obj("oscparse")
    p.c(of, 0, op)
    p.c(op, 0, p.obj("print oscparse"))
    # fudi round trip
    ff = p.obj("fudiformat")
    m4 = p.msg("hello 1 2 world")
    p.c(lb, 0, m4)
    p.c(m4, 0, ff)
    p.c(ff, 0, p.obj("print fudi"))
    fp = p.obj("fudiparse")
    p.c(ff, 0, fp)
    p.c(fp, 0, p.obj("print fudiparse"))
    # text define / get / size
    p.obj("text define tx")
    m5 = p.msg("read t_text.txt")
    td = p.obj("send tx")
    p.c(lb, 0, m5)
    p.c(m5, 0, td)
    m5b = p.msg("addline more 5")
    p.c(lb, 0, m5b)
    p.c(m5b, 0, td)
    ts = p.obj("text size tx")
    tg = p.obj("text get tx")
    m6 = p.msg("bang")
    p.c(lb, 0, m6)
    p.c(m6, 0, ts)
    p.c(ts, 0, p.obj("print tsize"))
    m7 = p.msg("1, 0, 2, 3, 4, 9")
    p.c(lb, 0, m7)
    p.c(m7, 0, tg)
    p.c(tg, 0, p.obj("print tget"))
    p.c(tg, 1, p.obj("print tgettype"))
    tg2 = p.obj("text get tx 1 2")
    p.c(m7, 0, tg2)
    p.c(tg2, 0, p.obj("print tget12"))
    tset = p.obj("text set tx 1 1")
    m7b = p.msg("X Y Z")
    m7d = p.msg("list P Q")
    p.c(lb, 0, m7d)
    p.c(m7d, 0, p.obj("text set tx 0 1"))
    p.c(lb, 0, m7b)
    p.c(m7b, 0, tset)
    m7c = p.msg("1")
    p.c(lb, 0, m7c)
    p.c(m7c, 0, tg)
    # qlist with timing
    ql = p.obj("qlist")
    r = p.obj("r qr")
    p.c(r, 0, p.obj("print qr"))
    m8 = p.msg("add qr one, add 10 qr two 2, add 5 qr three, add 7 8")
    p.c(lb, 0, m8)
    p.c(m8, 0, ql)
    m9 = p.msg("bang")
    p.c(lb, 0, m9)
    p.c(m9, 0, ql)
    p.c(ql, 0, p.obj("print qlist0"))
    p.c(ql, 1, p.obj("print qdone"))
    tm = p.obj("timer")
    p.c(lb, 0, tm, 0)
    p.c(ql, 1, tm, 1)
    p.c(tm, 0, p.obj("print qtime"))
    # qlist stepping with next
    q2 = p.obj("qlist")
    m10 = p.msg("add 3 4 qr four, add qr five, rewind, next, next, next")
    p.c(lb, 0, m10)
    p.c(m10, 0, q2)
    p.c(q2, 0, p.obj("print q2out"))
    p.c(q2, 1, p.obj("print q2done"))
    # textfile
    tf = p.obj("textfile")
    m11 = p.msg("add sym 1 2, add 3 4, rewind, bang, bang, bang")
    p.c(lb, 0, m11)
    p.c(m11, 0, tf)
    p.c(tf, 0, p.obj("print tf"))
    p.c(tf, 1, p.obj("print tfdone"))
    # file
    for sub, inp in [("splitext", "/a/b.c/d.wav"), ("splitext", "noext"), ("splitname", "/x/y/z.pd"),
                     ("splitname", "plain"), ("split", "/usr/lib/"), ("join", "a b/ c"), ("join", "list a b/ c"),
                     ("isdirectory", "/tmp"), ("isfile", "/tmp"), ("isdirectory", "/nonexistent-zz"),
                     ("glob", "/nonexistent-zz/*"),
                     ("normalize", "/a/b/../c/./d/"), ("normalize", "a/../../b"), ("normalize", "/../x/.."),
                     ("normalize", "./"), ("normalize", "."), ("normalize", "a/./b//c"), ("normalize", "con/x"),
                     ("normalize", "a/.."), ("normalize", "~/x/../y"), ("normalize", "x:y"),
                     ("isabsolute", "/x"), ("isabsolute", "x/y"), ("isabsolute", "~/q"),
                     ("stat", "/etc"), ("stat", "/usr/bin/pd"), ("stat", "/nonexistent-zz"), ("stat", "/dev/null")]:
        fo = p.obj("file " + sub)
        mm = p.msg(inp if sub == "join" else "symbol " + inp)
        p.c(lb, 0, mm)
        p.c(mm, 0, fo)
        p.c(fo, 0, p.obj("print file_" + sub))
        p.c(fo, 1, p.obj("print fileinfo_" + sub))
    p.finish()
    return p, {"t_text.txt": "1 2 3;\na b c;\nfoo 4, bar 5;\n"}


@test
def c_textseq():
    p = P()
    # sort
    srt = p.obj("text define srt")
    p.c(srt, 0, p.obj("print srt_out"))
    ts = p.obj("text tolist srt")
    p.c(ts, 0, p.obj("print sorted"))
    p.c(p.obj("r showsrt"), 0, ts)
    # search
    p.obj("text define sx")
    for i, args in enumerate(["", "1", "> 1", "near 1", "0 > 1", "0 near 2", ">= 1 < 2", "-s x"][:7]):
        se = p.obj("text search sx " + args)
        p.c(p.obj(f"r se{i}"), 0, se)
        p.c(se, 0, p.obj(f"print search{i}"))
    # sequences
    p.obj("text define sq")
    for i, args in enumerate(["sq", "sq -w 1", "sq -w 2", "sq -w wt", "sq -g", "sq -g -w wt", "sq -w 1 -t 2 msec"]):
        q = p.obj("text sequence " + args)
        p.c(p.obj(f"r q{i}"), 0, q)
        nout = 3 if ("-w" in args and "-g" not in args) else 2
        for o in range(nout):
            p.c(q, o, p.obj(f"print seq{i}_{o}"))
        if i == 6:
            p.c(q, 2, p.obj("s tstop"))
    # 'stop' / 'line' sent back from the sequence's own output while it loops
    q7 = p.obj("text sequence sq")
    p.c(p.obj("r q7"), 0, q7)
    p.c(q7, 0, p.obj("print seq7"))
    p.c(q7, 1, p.obj("print seq7_end"))
    rt = p.obj("route ra wt")
    lt = p.obj("list trim")
    p.c(q7, 0, lt)
    p.c(lt, 0, rt)
    stp = p.msg("stop")
    p.c(rt, 0, stp)
    p.c(stp, 0, q7)
    ln = p.msg("line 6")
    p.c(rt, 1, ln)
    p.c(ln, 0, q7)
    for r in ["ra", "rb", "rc"]:
        p.c(p.obj(f"r {r}"), 0, p.obj(f"print recv_{r}"))
    tm = p.obj("timer")
    p.c(p.obj("r tstart"), 0, tm)
    p.c(p.obj("r tstop"), 0, tm, 1)
    p.c(tm, 0, p.obj("print elapsed"))
    lb = p.obj("loadbang")
    m = p.msg(r"\; srt read t_seq_sort.txt \; srt sort \; showsrt bang "
              r"\; srt read t_seq_sort.txt \; srt sort -r \; showsrt bang "
              r"\; srt read t_seq_sort.txt \; srt sort -u \; showsrt bang "
              r"\; srt read t_seq_sort.txt \; srt sort -k 1 \; showsrt bang "
              r"\; srt read t_seq_sort.txt \; srt sort -k 1 -r -u \; showsrt bang "
              r"\; srt read t_seq_sort.txt \; srt sort -k 5 \; showsrt bang "
              r"\; srt sort -z 3 \; srt bogus "
              r"\; sx read t_seq_search.txt "
              r"\; se0 2 \; se0 b \; se0 9 \; se1 5 \; se1 1 \; se2 1 \; se2 4 \; se3 2.6 \; se3 0 \; se3 99 "
              r"\; se4 1 0 \; se4 3 2 \; se5 1 2 \; se5 3 2 \; se6 1 7 \; se2 b \; se0 \; se1 1 2 3 "
              r"\; se0 range 2 3 \; se0 1 \; se0 2 \; se0 range 0 1 \; se0 3 "
              r"\; sq read t_seq.txt "
              r"\; q0 line 0 \; q0 bang \; q0 step \; q0 step \; q0 line 3 \; q0 step \; q0 9 \; q0 line 99 "
              r"\; q1 line 0 \; q1 bang \; q1 bang \; q1 bang \; q1 bang \; q1 bang \; q1 bang \; q1 bang \; q1 bang "
              r"\; q2 line 0 \; q2 step \; q2 step \; q2 step \; q2 step \; q2 step \; q2 step "
              r"\; q3 line 0 \; q3 bang \; q3 bang \; q3 bang \; q3 bang \; q3 bang "
              r"\; q4 args A 7 \; q4 line 0 \; q4 bang \; q4 bang \; q4 bang "
              r"\; q5 line 0 \; q5 bang \; q5 bang \; q5 bang \; q5 bang \; q5 bang "
              r"\; q7 line 0 \; q7 bang \; q7 bang \; q7 bang \; q7 bang "
              r"\; q0 args Z \; q0 line 0 \; q0 auto \; q0 stop "
              r"\; q6 line 0 \; tstart bang \; q6 auto")
    p.c(lb, 0, m)
    p.finish(400)
    return p, {
        "t_seq_sort.txt": "3 b 1;\n1 a;\nc 2;\n1 a;\n2;\nb 0 0;\n1 z 3, 1 a;\n",
        "t_seq_search.txt": "1 a 5;\n2 b 3;\n3 c 2;\n2 d 1;\nb 4;\n1 2 9;\n",
        "t_seq.txt": "ra 1 2;\n10 rb x;\n5;\nwt 3 4;\nrc \\$1 s-\\$2, 7 8;\n20;\nra end \\$1;\n",
    }


@test
def c_pdmsg():
    # messages to pd itself: key (into [key] / [keyup] / [keyname]), version, compatibility,
    # fast-forward, GUI-only methods (accepted silently) and an unknown one
    p = P()
    p.c(p.obj("key"), 0, p.obj("print key"))
    p.c(p.obj("keyup"), 0, p.obj("print keyup"))
    kn = p.obj("keyname")
    p.c(kn, 0, p.obj("print kn_state"))
    p.c(kn, 1, p.obj("print kn_name"))
    tm = p.obj("timer")
    p.c(p.obj("r ff0"), 0, tm)
    p.c(p.obj("r ff1"), 0, tm, 1)
    p.c(tm, 0, p.obj("print ff"))
    lb = p.obj("loadbang")
    m = p.msg(r"\; pd key 1 65 0 \; pd key 0 65 0 \; pd key 1 Up 0 \; pd key 0 Up 1 "
              r"\; pd key 1 13 1 \; pd key 1 123 0 \; pd key 1 32 0 \; pd key 1 8 0 \; pd key 1 63232 0 "
              r"\; pd key 1 63240 0 \; pd key 1 233 0 \; pd key 1 \; pd key 1 Return 0 "
              r"\; pd version 0.47 \; pd compatibility 0.47 \; pd compatibility 0.57 "
              r"\; pd ping \; pd perf 0 \; pd set-tracing 0 \; pd close-subwindows \; pd init "
              r"\; pd bogusmessage 1 2 \; pd add-to-path /nonexistent "
              r"\; ff0 bang \; pd fast-forward 50 \; ff1 bang")
    p.c(lb, 0, m)
    p.finish(100)
    return p


@test
def c_ds():
    # data structures: [struct], scalars in a file, [pointer] traversal and its methods,
    # [get] [set] [element] [getsize] [setsize] [append], [scalar define], data files
    p = P()
    tpl = P()
    tst = tpl.obj("struct dt float x float y symbol name array arr el text txt")
    tpl.obj("drawnumber x 0 0 0")
    tpl.c(tst, 0, tpl.obj("print note"))
    p.subpatch("tpl", tpl)
    tel = P()
    tel.obj("struct el float y float w")
    tel.obj("plot arr 0 1 0 0 10")
    p.subpatch("tel", tel)
    data = P()
    data._add(r"#X scalar dt 10 20 foo \; 1 2 \; 3 4 \; 5 6 \; \; a b c \;;")
    data._add(r"#X scalar dt 30 40 bar \; 7 8 \; \; hello \;;")
    data._add(r"#X scalar el 99 98 \;;")
    data._add(r"#X scalar dt 50 60 baz \; \; \;;")
    p.subpatch("data", data)
    # main pointer: outlets dt, el, other, bang
    ptr = p.obj("pointer dt el")
    p.c(p.obj("r ptr"), 0, ptr)
    g = p.obj("get dt x y name")
    p.c(ptr, 0, g)
    for o in range(3):
        p.c(g, o, p.obj(f"print get{o}"))
    ge = p.obj("get el y")
    p.c(ptr, 1, ge)
    p.c(ge, 0, p.obj("print el_y"))
    p.c(ptr, 2, p.obj("print other"))
    p.c(ptr, 3, p.obj("print ptr_end"))
    # anything out of the bang outlet (pointer get lists) also prints there
    # set
    st = p.obj("set dt x y")
    p.c(p.obj("r setx"), 0, st)
    p.c(p.obj("r sety"), 0, st, 1)
    p.c(ptr, 0, st, 2)
    ss = p.obj("set -symbol dt name")
    p.c(p.obj("r setname"), 0, ss)
    p.c(ptr, 0, ss, 1)
    # element / getsize / setsize
    el = p.obj("element dt arr")
    p.c(p.obj("r elem"), 0, el)
    p.c(ptr, 0, el, 1)
    p.c(el, 0, p.obj("get el y w"))
    gew = p.n - 1
    p.c(gew, 0, p.obj("print elem_y"))
    p.c(gew, 1, p.obj("print elem_w"))
    gs = p.obj("getsize dt arr")
    p.c(p.obj("r getsize"), 0, p.obj("t b"))
    tb = p.n - 1
    p.c(tb, 0, ptr)
    p.c(ptr, 0, gs)
    p.c(gs, 0, p.obj("print size"))
    sz = p.obj("setsize dt arr")
    p.c(p.obj("r setsize"), 0, sz)
    p.c(ptr, 0, sz, 1)
    # append
    ap = p.obj("append dt x y")
    p.c(p.obj("r apx"), 0, ap)
    p.c(p.obj("r apy"), 0, ap, 1)
    p.c(p.obj("r apptr"), 0, ap, 2)
    p.c(ap, 0, p.obj("print appended"))
    # a second pointer for equal / send
    p2 = p.obj("pointer")
    p.c(p.obj("r p2"), 0, p2)
    p.c(p2, 0, p.obj("s apptr"))
    p.c(p2, 1, p.obj("print p2_end"))
    # [print] of pointers and lists with pointers
    p.c(ptr, 0, p.obj("print P"))
    # scalar define
    sd = p.obj("scalar define dt")
    p.c(p.obj("r sd"), 0, sd)
    p.c(sd, 0, p.obj("get dt x y name"))
    sg = p.n - 1
    for o in range(3):
        p.c(sg, o, p.obj(f"print sd{o}"))
    # vpointer: shared, bangs when empty
    vp = p.obj("vpointer vv")
    p.c(p.obj("r vp"), 0, vp)
    p.c(vp, 0, p.obj("print vp_out"))
    p.c(vp, 1, p.obj("print vp_end"))
    vq = p.obj("vpointer vv")
    p.c(p.obj("r vq"), 0, vq)
    p.c(vq, 1, p.obj("print vq_end"))
    st2 = p.obj("struct dt float x float y symbol name array arr el text txt")
    p.c(p.obj("r st"), 0, st2)
    lb = p.obj("loadbang")
    m = p.msg(r"\; ptr traverse pd-data \; ptr next \; ptr next \; ptr next \; ptr next \; ptr next "
              r"\; ptr traverse pd-data \; ptr next 2 \; ptr next 1 dt \; ptr bang \; ptr rewind "
              r"\; ptr next \; ptr get x y name \; ptr get arr 1 y \; ptr get arr 9 w \; ptr get txt "
              r"\; ptr get bogus \; ptr get arr 1 "
              r"\; sety 77 \; setx 66 \; ptr bang \; setname symbol zap \; ptr bang "
              r"\; ptr set x 1 y 2 \; ptr set name qq \; ptr set txt one two \; ptr get x y name txt "
              r"\; ptr set arr 0 y 55 \; elem 0 \; elem 1 \; elem 2 \; elem 9 \; elem -3 "
              r"\; getsize bang \; setsize 5 \; getsize bang \; elem 4 \; setsize 0 \; getsize bang \; setsize 2 "
              r"\; p2 traverse pd-data \; p2 bang \; apx 3 \; apy 4 \; apx 5 \; p2 next \; apx 8 "
              r"\; ptr traverse pd-data \; ptr next \; ptr next \; ptr next \; ptr next \; ptr next \; ptr next \; ptr next "
              r"\; ptr traverse pd-data \; ptr next \; ptr delete \; ptr traverse pd-data \; ptr next \; ptr delete \; ptr traverse pd-data \; ptr next "
              r"\; ptr traverse pd-data \; ptr next \; p2 traverse pd-data \; p2 next \; ptr equal \; p2 next \; ptr nearest 30 40 "
              r"\; pd-data write t_ds.txt \; pd-data clear \; ptr next \; ptr traverse pd-data \; ptr next "
              r"\; pd-data read t_ds.txt \; ptr traverse pd-data \; ptr next \; ptr next \; ptr next \; ptr next \; ptr get arr 0 y txt "
              r"\; pd-data scalar dt 1 2 hi \; ptr traverse pd-data \; ptr next 9 "
              r"\; sd bang \; sd set dt 4 5 six \; sd bang "
              r"\; vp bang \; vq bang \; vp traverse pd-data \; vp next \; vq bang \; vq get x "
              r"\; st add pd-data x 11 name eleven bogus 1 \; ptr traverse pd-data \; ptr next 99 "
              r"\; ptr traverse pd-nowhere \; ptr bogus \; pd-data bogus")
    p.c(lb, 0, m)
    p.finish(100)
    return p


# ---------------------------------------------------------------- DSP


def dsp_patch(name, build, ms=200, nch=1):
    p = P()
    lb = p.obj("loadbang")
    w = p.obj(f"writesf~ {nch}")
    op = p.msg(f"open -bytes 4 {OUT}/{name}.wav, start \\; pd dsp 1")
    p.c(lb, 0, op)
    p.c(op, 0, w)
    d = p.obj(f"del {ms}")
    st = p.msg("stop")
    p.c(lb, 0, d)
    p.c(d, 0, st)
    p.c(st, 0, w)
    q = p.obj("del 10")
    qm = p.msg("\\; pd quit")
    p.c(d, 0, q)
    p.c(q, 0, qm)
    build(p, w, lb)
    return p


def dsp(fn):
    tests[fn.__name__] = fn
    return fn


@dsp
def d_block():
    # block~ / switch~: reblocking, overlap, up/downsampling, switching, bang, offset
    def b(p, w, lb):
        def sub(name, blk, body, src=None, ch=0):
            q = P()
            i = q.obj("inlet~" + body.get("in", ""), 10, 10)
            o = q.obj("outlet~" + body.get("out", ""), 10, 200)
            bo = q.obj(blk, 200, 10)
            if "ctl" in body:
                q.c(q.obj("r " + body["ctl"], 200, 40), 0, bo)
            body["build"](q, i, o)
            s = p.subpatch(name, q)
            if src is not None:
                p.c(src, 0, s)
            p.c(s, 0, w, ch)
            return s

        def gain(k):
            def f(q, i, o):
                m = q.obj(f"*~ {k}", 10, 100)
                q.c(i, 0, m)
                q.c(m, 0, o)
            return f

        def lop(q, i, o):
            f = q.obj("lop~ 1000", 10, 100)
            q.c(i, 0, f)
            q.c(f, 0, o)

        def withosc(freq):
            def f(q, i, o):
                c = q.obj(f"osc~ {freq}", 100, 50)
                a = q.obj("+~", 10, 100)
                q.c(i, 0, a)
                q.c(c, 0, a, 1)
                q.c(a, 0, o)
            return f

        def ramp(q, i, o):
            ph = q.obj("phasor~ 50", 100, 50)
            q.c(ph, 0, o)

        def count(q, i, o):
            # samples since DSP started, as the subpatch sees them
            one = q.obj("sig~ 1", 100, 50)
            rp = q.obj("rpole~ 1", 100, 80)
            m = q.obj("*~ 0.001", 100, 110)
            q.c(one, 0, rp)
            q.c(rp, 0, m)
            q.c(m, 0, o)

        ph = p.obj("phasor~ 100")
        os = p.obj("osc~ 330")
        sub("ovl", "block~ 1024 4", {"build": gain(0.5)}, ph, 0)
        sub("small", "block~ 16", {"build": lop}, os, 1)
        sub("up", "block~ 64 1 2", {"build": withosc(1000)}, ph, 2)
        sub("uplin", "block~ 64 1 4", {"build": gain(1), "in": " lin"}, ph, 3)
        sub("down", "block~ 32 1 0.5", {"build": withosc(200), "out": " pad"}, os, 4)
        sub("sw", "switch~", {"build": withosc(300), "ctl": "sw-ctl"}, ph, 5)
        sub("swbang", "switch~ 128", {"build": ramp, "ctl": "bg-ctl"}, None, 6)
        sub("offs", "block~ 256 1 1 64", {"build": count}, None, 7)
        # switch [pd sw] on at 60 ms, off at 130; bang [pd swbang] at 50 and 120 ms
        for t, m, name in [(60, "1", "swon"), (130, "0", "swoff"), (50, "bang", "bg1"), (120, "bang", "bg2")]:
            d = p.obj(f"del {t}")
            p.c(lb, 0, d)
            mm = p.msg(f"\\; {'sw-ctl' if name.startswith('sw') else 'bg-ctl'} {m}")
            p.c(d, 0, mm)
    p = dsp_patch("d_block", b, nch=8)
    return p


@dsp
def d_osc():
    def b(p, w, lb):
        o = p.obj("osc~ 440")
        ph = p.obj("phasor~ 100")
        m = p.obj("*~ 0.5")
        a = p.obj("+~")
        p.c(o, 0, a, 0)
        p.c(ph, 0, m)
        p.c(m, 0, a, 1)
        p.c(a, 0, w)
    return dsp_patch("d_osc", b)


@dsp
def d_lines():
    def b(p, w, lb):
        l = p.obj("line~")
        v = p.obj("vline~")
        m = p.msg("1 50, 0.2 30 70")
        m2 = p.msg("1 20 5, 0 10 40, -1 0 100, 0.5 50 110")
        p.c(lb, 0, m)
        p.c(lb, 0, m2)
        p.c(m, 0, l)
        p.c(m2, 0, v)
        p.c(l, 0, w, 0)
        p.c(v, 0, w, 1)
    return dsp_patch("d_lines", b, nch=2)


@dsp
def d_filters():
    def b(p, w, lb):
        n = p.obj("noise~")
        outs = []
        for f in ["lop~ 1000", "hip~ 500", "bp~ 800 5", "biquad~ 1.5 -0.7 0.2 0.1 0.05", "rpole~ 0.9", "rzero~ 0.5"]:
            o = p.obj(f)
            p.c(n, 0, o)
            outs.append(o)
        v = p.obj("vcf~ 3")
        fr = p.obj("osc~ 2")
        sc = p.obj("*~ 500")
        ad = p.obj("+~ 1000")
        p.chain(fr, sc, ad)
        p.c(n, 0, v, 0)
        p.c(ad, 0, v, 1)
        outs.append(v)
        for i, o in enumerate(outs):
            p.c(o, 0, w, i)
        p.c(v, 1, w, 7)
    return dsp_patch("d_filters", b, nch=8)


@dsp
def d_delay():
    def b(p, w, lb):
        ph = p.obj("phasor~ 50")
        dw = p.obj("delwrite~ dl 100")
        dr = p.obj("delread~ dl 10")
        mul = p.obj("*~ 0.5")
        vd = p.obj("vd~ dl")
        sg = p.obj("osc~ 3")
        sc = p.obj("*~ 5")
        of = p.obj("+~ 7")
        p.c(ph, 0, dw)
        p.c(dr, 0, mul)
        p.c(mul, 0, dw)
        p.chain(sg, sc, of, vd)
        p.c(dr, 0, w, 0)
        p.c(vd, 0, w, 1)
        dr2 = p.obj("delread~ dl 0")
        p.c(dr2, 0, w, 2)
    return dsp_patch("d_delay", b, nch=3)


@dsp
def d_tables():
    def b(p, w, lb):
        p.array("wt", 515)
        m = p.msg("\\; wt sinesum 512 1 0.5 0.25")
        p.c(lb, 0, m)
        to = p.obj("tabosc4~ wt")
        fr = p.obj("sig~ 300")
        p.c(fr, 0, to)
        p.c(to, 0, w, 0)
        p.array("ramp", 16, list(range(16)))
        ph = p.obj("phasor~ 200")
        sc = p.obj("*~ 14")
        tr = p.obj("tabread4~ ramp")
        tr2 = p.obj("tabread~ ramp")
        p.chain(ph, sc, tr)
        p.c(sc, 0, tr2)
        p.c(tr, 0, w, 1)
        p.c(tr2, 0, w, 2)
        tp = p.obj("tabplay~ ramp")
        m2 = p.msg("bang")
        p.c(lb, 0, m2)
        p.c(m2, 0, tp)
        p.c(tp, 0, w, 3)
    return dsp_patch("d_tables", b, nch=4)


@dsp
def d_misc():
    def b(p, w, lb):
        o = p.obj("osc~ 220")
        ex = p.obj("expr~ $v1 * $v1 + 0.1")
        p.c(o, 0, ex)
        p.c(ex, 0, w, 0)
        fx = p.obj("fexpr~ $x1[0] * 0.1 + $y1[-1] * 0.9")
        p.c(o, 0, fx)
        p.c(fx, 0, w, 1)
        ph = p.obj("phasor~ 30")
        sh = p.obj("samphold~")
        p.c(o, 0, sh, 0)
        p.c(ph, 0, sh, 1)
        p.c(sh, 0, w, 2)
        cl = p.obj("clip~ -0.3 0.5")
        p.c(o, 0, cl)
        p.c(cl, 0, w, 3)
        s = p.obj("send~ sx")
        r = p.obj("receive~ sx")
        th = p.obj("throw~ bus")
        th2 = p.obj("throw~ bus")
        ca = p.obj("catch~ bus")
        p.c(ph, 0, s)
        p.c(r, 0, w, 4)
        p.c(ph, 0, th)
        p.c(o, 0, th2)
        p.c(ca, 0, w, 5)
        inner = P()
        ii = inner.obj("inlet~")
        ml = inner.obj("*~ 2")
        oo = inner.obj("outlet~")
        inner.chain(ii, ml, oo)
        sp = p.subpatch("sig", inner)
        p.c(ph, 0, sp)
        p.c(sp, 0, w, 6)
        e = p.obj("env~ 256")
        p.c(o, 0, e)
        p.c(e, 0, p.obj("print env"))
        sn = p.obj("snapshot~")
        m = p.obj("metro 20")
        p.c(lb, 0, m)
        p.c(m, 0, sn)
        p.c(o, 0, sn)
        p.c(sn, 0, p.obj("print snap"))
        wr = p.obj("wrap~")
        p.c(o, 0, wr)
        p.c(wr, 0, w, 7)
    return dsp_patch("d_misc", b, nch=8, ms=120)


@dsp
def d_expr():
    def b(p, w, lb):
        o = p.obj("osc~ 220")
        ph = p.obj("phasor~ 50")
        # control inlet, functions, int ops
        e1 = p.obj("expr~ $v1 * $f2 + floor($v1 * 4) / 4 + (int($v1 * 8) % 3) * 0.1")
        p.c(o, 0, e1, 0)
        m = p.msg("0.7")
        p.c(lb, 0, m)
        p.c(m, 0, e1, 1)
        p.c(e1, 0, w, 0)
        # two signal inputs, two outputs
        e2 = p.obj("expr~ max($v1 \\, $v2) \\; if($v1 > 0 \\, sqrt($v1) \\, -pow(-$v1 \\, 1.5))")
        p.c(o, 0, e2, 0)
        p.c(ph, 0, e2, 1)
        p.c(e2, 0, w, 1)
        p.c(e2, 1, w, 2)
        # fexpr~: deeper history, its own output and another output's past
        fx = p.obj("fexpr~ 0.5 * $x1[0] + 0.25 * $x1[-3] + 0.2 * $y1[-1] - 0.1 * $y2[-2] \\; $y1[-1] * 0.5 + $x2 * 0.5")
        p.c(o, 0, fx, 0)
        p.c(ph, 0, fx, 1)
        p.c(fx, 0, w, 3)
        p.c(fx, 1, w, 4)
        # table lookup and a signal-mode math function
        t = p.obj("table etab 16")
        mt = p.msg("\\; etab 0 0 0.1 0.2 0.3 0.4 0.5 0.6 0.7 0.8 0.9 1 0.9 0.8 0.7 0.6 0.5")
        p.c(lb, 0, mt)
        e3 = p.obj("expr~ etab[$f2] + tanh($v1 * 3) * 0.1 + mtof(60) / 1000")
        m3 = p.msg("5")
        p.c(lb, 0, m3)
        p.c(m3, 0, e3, 1)
        p.c(ph, 0, e3, 0)
        p.c(e3, 0, w, 5)
    return dsp_patch("d_expr", b, nch=6)


@dsp
def d_clone():
    def b(p, w, lb):
        cl = p.obj("clone t_voice 3")
        m = p.msg("0 200, 1 300, 2 450")
        p.c(lb, 0, m)
        p.c(m, 0, cl)
        p.c(cl, 0, w)
    v = P()
    i = v.obj("inlet")
    o = v.obj("osc~")
    g = v.obj("*~ 0.2")
    out = v.obj("outlet~")
    v.chain(i, o, g, out)
    return dsp_patch("d_clone", b), {"t_voice.pd": v}


@dsp
def d_mc():
    v = P()
    i = v.obj("inlet~")
    m = v.obj("*~ \\$1")
    o = v.obj("outlet~")
    v.chain(i, m, o)
    def b(p, w, lb):
        s3 = p.obj("sig~ 1 2 3")
        h = p.obj("*~ 0.5")
        p.c(s3, 0, h)
        so = p.obj("snake~ out 3")
        p.c(h, 0, so)
        for k in range(3):
            p.c(so, k, w, k)
        si = p.obj("snake~ in 2")
        p.c(p.obj("osc~ 100"), 0, si, 0)
        p.c(p.obj("osc~ 230"), 0, si, 1)
        m = p.obj("*~")
        p.c(si, 0, m, 0)
        p.c(p.obj("sig~ 0.5 0.25"), 0, m, 1)
        cl = p.obj("clip~ -0.3 0.3")
        p.c(m, 0, cl)
        p.c(cl, 0, p.obj("s~ mcx 2"))
        so2 = p.obj("snake~ out 2")
        p.c(p.obj("r~ mcx"), 0, so2)
        p.c(so2, 0, w, 3)
        p.c(so2, 1, w, 4)
        p.c(si, 0, p.obj("throw~ mcc"))
        p.c(s3, 0, p.obj("throw~ mcc"))
        so3 = p.obj("snake~ out 2")
        p.c(p.obj("catch~ mcc 2"), 0, so3)
        p.c(so3, 1, w, 5)
        snap = p.obj("snapshot~")
        p.c(s3, 0, snap)
        d = p.obj("del 50")
        p.c(lb, 0, d)
        p.c(d, 0, snap)
        p.c(snap, 0, p.obj("print snap"))
        lp = p.obj("lop~ 100")
        p.c(si, 0, lp)
        sub = p.obj("snake~ 3")
        p.c(p.obj("sig~ 4"), 0, sub, 2)
        sn2 = p.obj("snapshot~")
        p.c(sub, 0, sn2)
        p.c(d, 0, sn2)
        p.c(sn2, 0, p.obj("print snap2"))
        s2 = p.obj("sig~ 1 2")
        for k, cl in enumerate(["clone -d 3 t_mcv", "clone -di 3 t_mcv", "clone 2 t_mcv", "clone -do 2 t_mcv"]):
            c = p.obj(cl)
            p.c(s2, 0, c)
            sn = p.obj("snapshot~")
            p.c(c, 0, sn)
            p.c(d, 0, sn)
            p.c(sn, 0, p.obj(f"print clone{k}"))
    return dsp_patch("d_mc", b, nch=6), {"t_mcv.pd": v}


@dsp
def d_bob():
    def b(p, w, lb):
        ph = p.obj("phasor~ 110")
        bob = p.obj("bob~")
        p.c(ph, 0, bob, 0)
        p.c(p.obj("sig~ 800"), 0, bob, 1)
        p.c(p.obj("sig~ 3.5"), 0, bob, 2)
        p.c(bob, 0, w, 0)
        bob2 = p.obj("bob~")
        m = p.msg("saturation 1, oversample 4")
        p.c(lb, 0, m)
        p.c(m, 0, bob2)
        n = p.obj("noise~")
        p.c(n, 0, bob2, 0)
        ln = p.obj("line~")
        m2 = p.msg("200, 3000 150")
        p.c(lb, 0, m2)
        p.c(m2, 0, ln)
        p.c(ln, 0, bob2, 1)
        p.c(p.obj("sig~ 2"), 0, bob2, 2)
        p.c(bob2, 0, w, 1)
        # clone with the number first
        cl = p.obj("clone 2 t_voice2")
        m3 = p.msg("0 300, 1 500")
        p.c(lb, 0, m3)
        p.c(m3, 0, cl)
        p.c(cl, 0, w, 2)
    v = P()
    i = v.obj("inlet")
    o = v.obj("osc~")
    g = v.obj("*~ 0.2")
    out = v.obj("outlet~")
    v.chain(i, o, g, out)
    return dsp_patch("d_bob", b, nch=3), {"t_voice2.pd": v}


if __name__ == "__main__":
    os.makedirs(PATCHES, exist_ok=True)
    os.makedirs(OUT, exist_ok=True)
    for name, fn in tests.items():
        r = fn()
        if isinstance(r, tuple):
            save(name, r[0], r[1])
        else:
            save(name, r)
    print(" ".join(tests))
