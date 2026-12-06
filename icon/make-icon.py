#!/usr/bin/env python3
"""Draw rpd's icon: "rpd" in white on black, and on the right a vertical patch running off
the edges: a box's outlet patched by a cord into the inlet of the box below.  Pd's own
shapes and font (Liberation Mono), drawn at 4x and scaled down for smooth edges.

    python3 icon/make-icon.py [--preview out.png]

Writes, next to this script:
    rpd-1024.png          the master (macOS-style tile: 824 px on a 1024 canvas)
    rpd.icns              macOS (needs iconutil, so only on a Mac)
    rpd.ico               Windows (16..256, full-size tile): installer, shortcuts, .pd files
    rpd-res.o             rpd.exe's icon resource (from rpd.rc; needs x86_64-w64-mingw32-windres)
    rpd-{48,128,256,512}.png  Linux (full-size tile)
    rpd-64.rgba           the editor's window icon (Linux, Windows): raw 64x64 RGBA
Needs Pillow.
"""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
FONT = os.path.join(os.path.dirname(HERE), "macbuild", "fonts", "LiberationMono-Regular.ttf")

SS = 4           # supersampling
INK = (245, 245, 242, 255)    # white lines and text
PAPER = (12, 12, 12, 255)     # on black


def tile_mask(size, inset, radius):
    m = Image.new("L", (size, size), 0)
    ImageDraw.Draw(m).rounded_rectangle((inset, inset, size - inset, size - inset), radius, fill=255)
    return m


def art(size):
    """the drawing on a transparent square; the 1024-unit layout is scaled to size"""
    u = size / 1024.0
    im = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    p = 18 * u                             # one editor pixel: the box line width
    # "rpd" in the middle, its "r" in a square box (an object box's outline), "pd" set off
    # from it so nothing touches
    font = ImageFont.truetype(FONT, max(1, round(315 * u)))
    cx, base = 380 * u, 610 * u            # centre of the word, baseline
    side = 262 * u                         # the square's side
    gap = 30 * u                           # square to "p"
    pd_w = font.getlength("pd")
    total = side + gap + pd_w
    sx0 = cx - total / 2
    # the square sits on the x-height band: centred on the "r"'s ink
    rb = d.textbbox((0, 0), "r", font=font, anchor="ls")
    r_cy = base + (rb[1] + rb[3]) / 2
    sy0 = r_cy - side / 2
    d.text((sx0 + side / 2 - (rb[0] + rb[2]) / 2, base), "r", font=font, fill=INK, anchor="ls")
    d.text((sx0 + side + gap, base), "pd", font=font, fill=INK, anchor="ls")
    lw = max(1, round(p * 0.55))     # thinner than the patch lines
    d.rectangle((sx0, sy0, sx0 + side - 1, sy0 + side - 1), outline=INK, width=lw)
    # on the right, running off the edges: a box's lower part, its signal outlet patched by
    # an audio cord into the signal inlet of a box below.  Drawn as rpd's editor draws
    # signals: the cord twice the box line, and the inlet/outlet two lines (the box edge and
    # a second line one pixel inside it) instead of Pd's solid tab
    # The boxes sit side by side, staggered, so the cord is routed the way rpd routes it: down
    # out of the outlet, across at 45 degrees, down into the inlet.
    tab_w = 140 * u
    ux0, top1 = 850 * u, 330 * u          # upper box: left side, bottom edge (runs off top/right)
    lx0, low0 = 742 * u, 740 * u          # lower box: left side, top edge (runs off bottom/right)

    def bar(x0, y0, x1, y1):
        # at least one pixel, however small the icon
        d.rectangle((x0, y0, max(x0, x1 - 1), max(y0, y1 - 1)), fill=INK)

    bar(ux0, 0, ux0 + p, top1)                       # upper box: left side
    bar(ux0, top1 - p, size, top1)                   # and bottom edge
    bar(ux0, top1 - 3 * p, ux0 + tab_w, top1 - 2 * p)  # signal outlet's inner line
    bar(lx0, low0, size, low0 + p)                   # lower box: top edge
    bar(lx0, low0, lx0 + p, size)                    # and left side
    bar(lx0, low0 + 2 * p, lx0 + tab_w, low0 + 3 * p)  # signal inlet's inner line
    # the audio cord, two pixels wide: down, 45 degrees across, down
    x1, x2 = ux0 + tab_w / 2, lx0 + tab_w / 2
    run = abs(x1 - x2)
    stub = (low0 - top1 - run) / 2
    pts = [(x1, top1), (x1, top1 + stub), (x2, low0 - stub), (x2, low0)]
    d.line(pts, fill=INK, width=max(1, round(2 * p)), joint="curve")
    return im


def icon(out_size, inset, radius, shadow):
    """a finished icon: paper tile (rounded square) with the art clipped to it"""
    S = out_size * SS
    k = S / 1024.0
    canvas = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    mask = tile_mask(S, inset * k, radius * k)
    if shadow:
        sh = Image.new("RGBA", (S, S), (0, 0, 0, 0))
        sm = tile_mask(S, inset * k, radius * k).point(lambda v: v * 0.30)
        sh.putalpha(sm)
        sh = sh.transform((S, S), Image.AFFINE, (1, 0, 0, 0, 1, -12 * k)).filter(ImageFilter.GaussianBlur(14 * k))
        canvas.alpha_composite(sh)
    tile = Image.new("RGBA", (S, S), PAPER)
    # the art is laid out on the full 1024 square; squeeze it into the tile
    a = art(round(S - 2 * inset * k)) if inset else art(S)
    tile_art = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    tile_art.paste(a, (round(inset * k), round(inset * k)))
    tile.alpha_composite(tile_art)
    tile.putalpha(mask)
    canvas.alpha_composite(tile)
    return canvas.resize((out_size, out_size), Image.LANCZOS)


def mac(size):
    # Apple's grid: an 824 tile on a 1024 canvas, corner radius about 185
    return icon(size, inset=100, radius=185, shadow=True)


def full(size):
    # Windows and Linux: the tile fills the square
    return icon(size, inset=16, radius=180, shadow=False)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--preview", help="only write a preview PNG here")
    args = ap.parse_args()
    if args.preview:
        mac(1024).save(args.preview)
        return
    mac(1024).save(os.path.join(HERE, "rpd-1024.png"))
    # macOS
    if shutil.which("iconutil"):
        with tempfile.TemporaryDirectory() as t:
            iset = os.path.join(t, "rpd.iconset")
            os.mkdir(iset)
            for s in (16, 32, 128, 256, 512):
                mac(s).save(os.path.join(iset, f"icon_{s}x{s}.png"))
                mac(s * 2).save(os.path.join(iset, f"icon_{s}x{s}@2x.png"))
            subprocess.run(["iconutil", "-c", "icns", iset, "-o", os.path.join(HERE, "rpd.icns")], check=True)
    else:
        print("iconutil not found: rpd.icns not written (run this on a Mac)", file=sys.stderr)
    # Windows: each size drawn on its own (small sizes stay sharp)
    sizes = [16, 24, 32, 48, 64, 128, 256]
    big = full(256)
    big.save(os.path.join(HERE, "rpd.ico"), sizes=[(s, s) for s in sizes],
             append_images=[full(s) for s in sizes[:-1]])
    # rpd.exe's icon resource, linked in by build.rs
    windres = shutil.which("x86_64-w64-mingw32-windres")
    if windres:
        subprocess.run([windres, "rpd.rc", "-O", "coff", "-o", "rpd-res.o"], cwd=HERE, check=True)
    else:
        print("x86_64-w64-mingw32-windres not found: rpd-res.o not updated", file=sys.stderr)
    # Linux
    for s in (48, 128, 256, 512):
        full(s).save(os.path.join(HERE, f"rpd-{s}.png"))
    # the editor's window icon on Linux and Windows (src/gui: include_bytes!, no PNG decoder)
    with open(os.path.join(HERE, "rpd-64.rgba"), "wb") as f:
        f.write(full(64).tobytes())


if __name__ == "__main__":
    main()
