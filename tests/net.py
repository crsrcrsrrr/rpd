#!/usr/bin/env python3
"""Network objects vs Pd.  Pd's batch mode never polls sockets, so both run in real time
(-nosound) and the patches quit themselves.

  loopback.pd  netsend/netreceive talking to each other: TCP text with -f, UDP text,
               UDP and TCP -b, connection counts, a refused connect, a port in use
  external.pd  fed by send.py: old-style routing to receivers, UDP packets (two messages,
               no trailing newline, an escaped dollar, commas), TCP messages split
               across reads and interleaved from two connections

Timing decides a few orderings (e.g. when a connection count arrives next to other
output), so a run is tried up to three times before it counts as a failure."""
import os, subprocess, sys, time

HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "net")
RPD = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "target", "release", "rpd")
CMDS = {"pd": ["pd", "-nogui", "-nosound", "-nomidi", "-stderr", "-noprefs"], "rpd": [RPD, "-nogui", "-nosound", "-nomidi", "-nostdin"]}


def run(prog, patch, sender):
    feed = subprocess.Popen([sys.executable, "-I", os.path.join(HERE, "send.py")], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) if sender else None
    out = subprocess.run(CMDS[prog] + [os.path.join(HERE, patch)], cwd=HERE, capture_output=True, text=True, timeout=20)
    if feed:
        feed.wait(timeout=20)
    time.sleep(0.3)  # let the ports go
    return [l for l in (out.stdout + out.stderr).splitlines() if l.strip()]


bad = 0
for patch, sender in [("loopback.pd", False), ("external.pd", True)]:
    want = run("pd", patch, sender)
    for attempt in range(3):
        got = run("rpd", patch, sender)
        if got == want:
            break
    if got == want:
        print("PASS", patch)
    else:
        bad += 1
        print("FAIL", patch)
        import difflib
        print("\n".join(difflib.unified_diff(want, got, "pd", "rpd", lineterm="", n=1)))
sys.exit(1 if bad else 0)
