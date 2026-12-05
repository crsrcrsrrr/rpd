#!/usr/bin/env python3
"""Run every generated patch in real Pd and in rpd, compare printout and WAV output.
usage: tests/compare.py [test-name ...]"""
import os
import subprocess
import sys
import wave

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
RPD = os.path.join(ROOT, "target", "release", "rpd")
SCRATCH = os.environ.get("RPD_TEST_OUT", "/tmp/rpd-test")


def gen(out):
    r = subprocess.run([sys.executable, os.path.join(HERE, "gen.py"), out], capture_output=True, text=True, check=True)
    return r.stdout.split()


def run(cmd, cwd):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=60)
    lines = [l for l in (r.stderr + r.stdout).splitlines() if l.strip()]
    return lines


def read_wav(path):
    import struct
    with open(path, "rb") as f:
        data = f.read()
    # minimal WAV parser handling float32 / pcm16
    pos = 12
    fmt = None
    while pos < len(data):
        cid = data[pos:pos + 4]
        size = struct.unpack("<I", data[pos + 4:pos + 8])[0]
        body = data[pos + 8:pos + 8 + size]
        if cid == b"fmt ":
            tag, ch, sr, _, _, bits = struct.unpack("<HHIIHH", body[:16])
            if tag == 0xFFFE:
                tag = struct.unpack("<H", body[24:26])[0]
            fmt = (tag, ch, sr, bits)
        elif cid == b"data":
            tag, ch, sr, bits = fmt
            if tag == 3:
                a = np.frombuffer(body[: len(body) // 4 * 4], dtype="<f4")
            elif bits == 16:
                a = np.frombuffer(body, dtype="<i2") / 32768.0
            elif bits == 32:
                a = np.frombuffer(body, dtype="<i4") / 2147483648.0
            else:
                raise ValueError(f"unsupported wav {fmt}")
            n = len(a) // ch
            return a[: n * ch].reshape(n, ch)
        pos += 8 + size + (size & 1)
    raise ValueError("no data chunk")


def main():
    want = sys.argv[1:]
    ok = True
    for side in ("pd", "rpd"):
        os.makedirs(os.path.join(SCRATCH, side), exist_ok=True)
    names = gen(os.path.join(SCRATCH, "pd"))
    gen_rpd = gen(os.path.join(SCRATCH, "rpd-tmp"))  # noqa: just to keep names; overwritten below
    patches = os.path.join(HERE, "patches")
    results = []
    for name in names:
        if want and name not in want:
            continue
        # generate pd version (writesf~ path -> pd dir), run; then rpd version
        gen(os.path.join(SCRATCH, "pd"))
        pd_out = run(["pd", "-batch", "-nosound", "-stderr", "-noprefs", "-r", "48000", os.path.join(patches, name + ".pd")], patches)
        gen(os.path.join(SCRATCH, "rpd"))
        rpd_out = run([RPD, "-batch", "-nostdin", "-r", "48000", os.path.join(patches, name + ".pd")], patches)
        pd_out = [l for l in pd_out if not l.startswith(("warning: ", "pd: ", "priority", "audio"))]
        rpd_out = [l for l in rpd_out if not l.startswith(("warning: ", "pd: "))]
        same = pd_out == rpd_out
        msg = ""
        if not same:
            ok = False
            import difflib
            msg = "\n".join(difflib.unified_diff(pd_out, rpd_out, "pd", "rpd", lineterm="", n=1))
        wav_note = ""
        if name.startswith("d_"):
            try:
                a = read_wav(os.path.join(SCRATCH, "pd", name + ".wav"))
                b = read_wav(os.path.join(SCRATCH, "rpd", name + ".wav"))
                n = min(len(a), len(b))
                errs = np.abs(a[:n] - b[:n]).max(axis=0)
                tol = 1e-3
                bad = [i for i, e in enumerate(errs) if e > tol]
                wav_note = f" frames pd={len(a)} rpd={len(b)} maxerr/ch=" + " ".join(f"{e:.2g}" for e in errs)
                if bad or abs(len(a) - len(b)) > 64:
                    ok = False
                    same = False
                    wav_note += f"  MISMATCH ch {bad}"
            except Exception as e:  # noqa
                ok = False
                same = False
                wav_note = f" wav error: {e}"
        results.append((name, same, msg, wav_note))
    for name, same, msg, note in results:
        print(f"{'PASS' if same else 'FAIL'} {name}{note}")
        if msg:
            print(msg)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
