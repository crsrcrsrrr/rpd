#!/usr/bin/env python3
"""Screenshots for the rpd manual: drives the real editor offscreen (SDL_VIDEODRIVER=offscreen,
RPD_GUI_SCRIPT) on a scratch copy of docs/manual/demo, one script per shot, and writes
PNGs to docs/manual/build/shots/.

    python3 docs/manual/shots.py [rpd binary] [shot names...]
"""
import os, shutil, subprocess, sys, tempfile
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(HERE, "build", "shots")
W, H = 1280, 800

# window coordinates of the top bar's buttons (right-aligned, at 1280 px wide)
BTN = {"run": (35, 10), "files": (85, 10), "obj": (130, 10), "examples": (186, 10), "insp": (245, 10),
       "dsp": (558, 10), "route": (606, 10), "grid": (650, 10), "io": (688, 10), "hist": (725, 10),
       "ctrl": (766, 10), "map": (804, 10), "scope": (845, 10), "split": (893, 10), "pcs": (937, 10)}


def click(name):
    return "click %d %d" % BTN[name]


# name: (patch relative to the demo copy, extra rpd args, script lines, crop box or None)
SHOTS = {
    "overview": ("rpd-features.pd", [], ["wait 4"], None),
    "demo": ("demo.pd", ["-dsp"], ["wait 4"], None),
    "edit_select": ("demo.pd", [], ["key ctrl+E", "click 55 245", "wait 2"], (0, 0, 760, 460)),
    "ghost_snap": ("demo.pd", [], ["key ctrl+E", "press 43 204", "move 100 244", "move 178 280", "wait 1"], (0, 22, 420, 440)),
    "route_on": ("demo.pd", [], ["move 900 600", "wait 2"], (0, 22, 720, 440)),
    "route_off": ("demo.pd", [], [click("route"), "move 900 600", "wait 2"], (0, 22, 720, 440)),
    "hover": ("demo.pd", [], ["move 190 305", "wait 45"], (0, 22, 760, 520)),
    "inspector": ("demo.pd", [], ["key ctrl+E", "click 55 245", "key ctrl+I", "wait 3"], (0, 0, 760, 520)),
    "glow": ("demo.pd", ["-dsp"], ["click 50 145", "wait 2"], (0, 22, 420, 440)),
    "scope": ("demo.pd", ["-dsp"], ["click 50 145", "wait 30"], None),
    "history": ("demo.pd", [], ["key ctrl+E",
                                "move 600 470", "key ctrl+1", "type print hello", "click 600 470", "click 1000 640", "wait 5",
                                "move 600 540", "key ctrl+1", "type metro 250", "click 600 540", "click 1000 640", "wait 5",
                                "key ctrl+Z", "wait 5",
                                "move 760 470", "key ctrl+1", "type random 8", "click 760 470", "click 1000 640", "wait 5",
                                "key ctrl+H", "wait 3"], None),
    "files": ("demo.pd", [], ["key ctrl+shift+F", "wait 2", "click 80 170", "wait 2", "click 60 76", "click 80 237", "wait 20"], (0, 0, 640, 800)),
    "files_rate": ("demo.pd", [], ["key ctrl+shift+F", "wait 2", "click 80 170", "wait 2", "click 220 76", "wait 2"], (0, 0, 420, 304)),
    "files_search": ("demo.pd", [], ["key ctrl+shift+F", "wait 2", "click 100 121", "type a", "wait 15"], (0, 0, 420, 344)),
    "files_drop": ("demo.pd", [], ["key ctrl+shift+F", "wait 2", "click 80 170", "wait 2", "click 60 76",
                                   "drag 200 193 700 464", "wait 10"], None),
    "examples": ("demo.pd", [], [click("examples"), "wait 3"], (0, 22, 620, 640)),
    "insert": ("patching.pd", [], ["key ctrl+e", "press 310 180", "move 200 180", "move 58 180", "wait 1"], (0, 22, 300, 322)),
    "cord_menu": ("patching.pd", [], ["key ctrl+e", "rclick 453 172", "wait 1"], (380, 22, 640, 322)),
    "fan_in": ("patching.pd", [], ["key ctrl+e", "press 630 60", "move 860 90", "release 860 90", "press 651 89", "move 700 200",
                                   "move 723 273", "release 723 273", "wait 1"], (620, 22, 880, 322)),
    "term": ("term.pd", [], ["wait 10", "click 100 200", "wait 10", "type ls", "key Return", "wait 10", "click 60 60", "wait 20"],
             (0, 22, 470, 360)),
    "term_split": ("term.pd", [], ["wait 5", "rclick 100 200", "wait 1", "click 110 233", "wait 20", "type echo hello from rpd",
                                   "key Return", "wait 20"], None),
    "obj_search": ("demo.pd", [], ["key ctrl+shift+O", "wait 2", "click 100 121", "type osc", "wait 3"], (0, 0, 420, 304)),
    "afile_range": ("demo.pd", [], ["drag 470 194 610 194", "wait 2"], (400, 94, 700, 274)),
    "split": ("demo.pd", [], [click("split"), "wait 3", "click 190 305", "wait 5"], None),
    "console": ("demo.pd", [], ["key ctrl+R", "wait 3"], (0, 420, 1280, 800)),
    "ctrlmon": ("demo.pd", [], [click("ctrl"), "wait 3"], (560, 520, 1280, 800)),
    "iopanel": ("demo.pd", [], ["key ctrl+,", "wait 40"], (340, 22, 1000, 230)),
    "grid": ("demo.pd", [], ["key ctrl+E", click("grid"), "wait 2"], (0, 22, 420, 440)),
    "gem": ("gem.pd", [], ["wait 40"], None),
    "gem_view": ("gem.pd", [], ["wait 30", "click 429 92", "click 436 262", "click 354 432", "wait 40"], (0, 22, 860, 640)),
    "help": ("demo.pd", [], ["key F1", "wait 2"], None),
    "about": ("demo.pd", [], ["key F1", "wait 2", "key Tab", "wait 2"], None),
    "notes": ("demo.pd", [], ["click 1150 10", "wait 3", "click 1190 82", "wait 2", "click 1148 400",
                              "click 1167 292", "type tune the filter", "key Return", "type record a demo",
                              "key Return", "key Return", "click 1236 292", "type voice: [pd voice]", "key Return",
                              "type player: pad_A3.wav", "wait 2", "click 1041 321", "move 900 600", "wait 4"], None),
    "nobar": ("demo.pd", [], ["click 3 3", "wait 2"], (0, 0, 420, 300)),
    # the Mutable Instruments pieces (built first: cargo build --release -p mi-plaits ...)
    "mi": ("mi.pd", ["-dsp"], ["move 1200 760", "wait 120"], (0, 22, 1010, 560)),
}

# pieces a shot's patch uses: crate library name -> class, copied beside the patch
PIECES = {"mi": ["mi_" + m + ":mi." + m + "~" for m in ("plaits", "rings", "elements", "tides2", "warps", "beads")]}


def lib(crate):
    pre, ext = {"darwin": ("lib", "dylib"), "win32": ("", "dll")}.get(sys.platform, ("lib", "so"))
    return os.path.join(ROOT, "target", "release", pre + crate + "." + ext)


def run(rpd, work, name):
    patch, args, lines, crop = SHOTS[name]
    for pc in PIECES.get(name, []):
        crate, cls = pc.split(":")
        shutil.copy(lib(crate), os.path.join(work, cls + ".rpdp"))
    ppm = os.path.join(work, name + ".ppm")
    script = os.path.join(work, name + ".txt")
    with open(script, "w") as f:
        f.write("\n".join(["size %d %d" % (W, H), "wait 3"] + lines + ["snap " + ppm, "quit"]) + "\n")
    env = dict(os.environ, SHELL="/bin/sh", PS1="$ ", SDL_VIDEODRIVER="offscreen", RPD_GUI_SCRIPT=script, XDG_CONFIG_HOME=os.path.join(work, "cfg-" + name))
    subprocess.run([rpd, "-nosound", "-nostdin"] + args + [os.path.join(work, patch)], env=env, cwd=work,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
    im = Image.open(ppm)
    if crop:
        im = im.crop(crop)
    im.save(os.path.join(OUT, name + ".png"))
    print("shot", name, im.size)


def main():
    rpd = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else os.path.join(ROOT, "target", "release", "rpd")
    names = sys.argv[2:] or list(SHOTS)
    os.makedirs(OUT, exist_ok=True)
    # a short fixed path: the FILES panel shows it
    base = os.path.join(tempfile.gettempdir(), "rpd-demo-manual")
    shutil.rmtree(base, ignore_errors=True)
    work = os.path.join(base, "demo")
    shutil.copytree(os.path.join(HERE, "demo"), work)
    feat = os.path.join(base, "examples")
    shutil.copytree(os.path.join(ROOT, "examples"), feat)
    try:
        for n in names:
            run(rpd, feat if SHOTS[n][0].startswith("rpd-") else work, n)
    finally:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
