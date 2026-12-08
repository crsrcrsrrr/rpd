#!/usr/bin/env python3
"""Build the rpd manual (docs/manual/build/rpd-manual.pdf) from the screenshots that
shots.py makes.  Needs reportlab and Pillow.

    python3 docs/manual/shots.py && python3 docs/manual/build.py
"""
import os, re
from PIL import Image
from reportlab.lib import colors
from reportlab.lib.enums import TA_CENTER
from reportlab.lib.pagesizes import A4, A5, landscape
from reportlab.lib.styles import ParagraphStyle
from reportlab.lib.units import mm
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.platypus import (BaseDocTemplate, Frame, FrameBreak, Image as RLImage, KeepTogether, NextPageTemplate,
                                PageBreak, PageTemplate, Paragraph, Spacer, Table, TableStyle)
from reportlab.platypus.tableofcontents import TableOfContents
from reportlab.graphics.shapes import Drawing, Line, Polygon, Rect, String

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
SHOTS = os.path.join(HERE, "build", "shots")
CROPS = os.path.join(HERE, "build", "crops")
OUT = os.path.join(HERE, "build", "rpd-manual.pdf")
VERSION = "0.1.0-beta.16"

# fonts: DejaVu Sans for text, Liberation Mono (rpd's own font) for keys and code
FONT_DIRS = ["/usr/share/fonts/TTF", "/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/TTF/liberation",
             "/usr/share/fonts/truetype/liberation", os.path.join(ROOT, "macbuild", "fonts")]


def font(name):
    for d in FONT_DIRS:
        p = os.path.join(d, name)
        if os.path.isfile(p):
            return p
    raise SystemExit("font not found: " + name)


pdfmetrics.registerFont(TTFont("Sans", font("DejaVuSans.ttf")))
pdfmetrics.registerFont(TTFont("Sans-Bold", font("DejaVuSans-Bold.ttf")))
pdfmetrics.registerFont(TTFont("Sans-Oblique", font("DejaVuSans-Oblique.ttf")))
pdfmetrics.registerFont(TTFont("Mono", font("LiberationMono-Regular.ttf")))
pdfmetrics.registerFontFamily("Sans", normal="Sans", bold="Sans-Bold", italic="Sans-Oblique", boldItalic="Sans-Bold")

INK = colors.HexColor("#1b1b1b")
DIM = colors.HexColor("#666666")
ACCENT = colors.HexColor("#d9822b")
RULE = colors.HexColor("#d0d0d0")
KEYBG = colors.HexColor("#efefef")

ST = {
    "body": ParagraphStyle("body", fontName="Sans", fontSize=9.5, leading=14, textColor=INK, spaceAfter=6),
    "h1": ParagraphStyle("h1", fontName="Sans-Bold", fontSize=18, leading=22, textColor=INK, spaceBefore=4, spaceAfter=10),
    "h2": ParagraphStyle("h2", fontName="Sans-Bold", fontSize=12, leading=16, textColor=INK, spaceBefore=10, spaceAfter=5, keepWithNext=1),
    "cap": ParagraphStyle("cap", fontName="Sans-Oblique", fontSize=8, leading=11, textColor=DIM, alignment=TA_CENTER, spaceBefore=3, spaceAfter=10),
    "cell": ParagraphStyle("cell", fontName="Sans", fontSize=8.5, leading=11.5, textColor=INK),
    "cellb": ParagraphStyle("cellb", fontName="Sans-Bold", fontSize=8.5, leading=11.5, textColor=INK),
    "toc1": ParagraphStyle("toc1", fontName="Sans", fontSize=10, leading=16, leftIndent=0),
    "title": ParagraphStyle("title", fontName="Sans-Bold", fontSize=34, leading=40, textColor=INK),
    "sub": ParagraphStyle("sub", fontName="Sans", fontSize=14, leading=20, textColor=DIM),
}
# A5 pages, two side by side on a landscape A4 sheet (print it, cut or fold in the middle)
PAGE_W, PAGE_H = A5
SHEET_W, SHEET_H = landscape(A4)
MARGIN = 14 * mm
TEXT_W = PAGE_W - 2 * MARGIN
# the diagrams are drawn at the A4 text width and scaled to fit
DESIGN_W = A4[0] - 2 * 18 * mm


def fit(d):
    """Scale a diagram drawn DESIGN_W wide to the text width."""
    k = TEXT_W / DESIGN_W
    d.width *= k
    d.height *= k
    d.scale(k, k)
    return d


def k(s):
    """A key or command, in rpd's font on a light chip."""
    return '<font face="Mono" backColor="#efefef">&nbsp;%s&nbsp;</font>' % s


def P(text, style="body"):
    # `x` marks keys / code
    text = re.sub(r"`([^`]+)`", lambda m: k(m.group(1)), text)
    return Paragraph(text, ST[style])


def crop(name, box, out):
    """A part of a screenshot, saved for the PDF."""
    os.makedirs(CROPS, exist_ok=True)
    p = os.path.join(CROPS, out + ".png")
    Image.open(os.path.join(SHOTS, name + ".png")).crop(box).save(p)
    return p


def stack(parts, out, gap=10, bg=(255, 255, 255)):
    """Images side by side."""
    ims = [Image.open(p) for p in parts]
    h = max(i.height for i in ims)
    o = Image.new("RGB", (sum(i.width for i in ims) + gap * (len(ims) - 1), h), bg)
    x = 0
    for i in ims:
        o.paste(i, (x, 0))
        x += i.width + gap
    p = os.path.join(CROPS, out + ".png")
    o.save(p)
    return p


def fig(path, caption, width=1.0, max_h=110 * mm):
    """A screenshot with a thin frame and a caption, scaled to `width` of the text."""
    if not os.path.isabs(path):
        path = os.path.join(SHOTS, path + ".png")
    w, h = Image.open(path).size
    dw = TEXT_W * width
    dh = dw * h / w
    if dh > max_h:
        dh = max_h
        dw = dh * w / h
    img = RLImage(path, width=dw, height=dh)
    t = Table([[img]], colWidths=[dw + 2])
    t.setStyle(TableStyle([("BOX", (0, 0), (-1, -1), 0.6, colors.HexColor("#444444")),
                           ("LEFTPADDING", (0, 0), (-1, -1), 0), ("RIGHTPADDING", (0, 0), (-1, -1), 0),
                           ("TOPPADDING", (0, 0), (-1, -1), 0), ("BOTTOMPADDING", (0, 0), (-1, -1), 0)]))
    return KeepTogether([t, P(caption, "cap")])


def table(rows, widths, head=True):
    data = [[P(c, "cellb" if (head and r == 0) else "cell") for c in row] for r, row in enumerate(rows)]
    t = Table(data, colWidths=[w * TEXT_W for w in widths], repeatRows=1 if head else 0)
    style = [("VALIGN", (0, 0), (-1, -1), "TOP"), ("LINEBELOW", (0, 0), (-1, -1), 0.4, RULE),
             ("TOPPADDING", (0, 0), (-1, -1), 3), ("BOTTOMPADDING", (0, 0), (-1, -1), 3)]
    if head:
        style += [("BACKGROUND", (0, 0), (-1, 0), KEYBG), ("LINEBELOW", (0, 0), (-1, 0), 0.8, INK)]
    t.setStyle(TableStyle(style))
    return t


# ------------------------------------------------------------- diagrams
BOXFILL = colors.HexColor("#f6f6f6")
BOXHEAD = colors.HexColor("#2b2b2b")


def dbox(d, x, y, w, h, title, lines=(), head=BOXHEAD, fill=BOXFILL):
    """A box with a dark title strip and small text lines (y is the box's bottom)."""
    d.add(Rect(x, y, w, h, fillColor=fill, strokeColor=head, strokeWidth=0.8))
    d.add(Rect(x, y + h - 15, w, 15, fillColor=head, strokeColor=head, strokeWidth=0.8))
    d.add(String(x + 5, y + h - 11, title, fontName="Sans-Bold", fontSize=8, fillColor=colors.white))
    for i, t in enumerate(lines):
        d.add(String(x + 5, y + h - 27 - i * 10.5, t, fontName="Sans", fontSize=7, fillColor=INK))


def darrow(d, x1, y1, x2, y2, label="", both=False, col=ACCENT, lx=0, ly=4, anchor="middle"):
    d.add(Line(x1, y1, x2, y2, strokeColor=col, strokeWidth=1.3))
    import math
    def head(xa, ya, xb, yb):
        a = math.atan2(yb - ya, xb - xa)
        p = [xb, yb, xb - 7 * math.cos(a - 0.4), yb - 7 * math.sin(a - 0.4), xb - 7 * math.cos(a + 0.4), yb - 7 * math.sin(a + 0.4)]
        d.add(Polygon(p, fillColor=col, strokeColor=col, strokeWidth=0.5))
    head(x1, y1, x2, y2)
    if both:
        head(x2, y2, x1, y1)
    if label:
        d.add(String((x1 + x2) / 2 + lx, (y1 + y2) / 2 + ly, label, fontName="Sans-Oblique", fontSize=6.8,
                     fillColor=colors.HexColor("#8a4a10"), textAnchor=anchor))


def threads_diagram():
    W, H = DESIGN_W, 300
    d = Drawing(W, H)
    bw = 125
    xs = [0, (W - bw) / 2, W - bw]
    dbox(d, xs[0], 180, bw, 115, "editor thread (main)", ["SDL2 window, keys, mouse", "software drawing",
                                                            "document model", "history tree", "Gem window + input"])
    dbox(d, xs[1], 180, bw, 115, "engine thread", ["scheduler, logical time", "message dispatch", "clocks (binary heap)",
                                                    "DSP chain, 64-sample", "blocks; fills the ring"])
    dbox(d, xs[2], 180, bw, 115, "audio callback", ["cpal: ALSA, WASAPI,", "ASIO, CoreAudio", "or rpd's JACK client",
                                                     "pops the ring, converts", "to the device format"])
    darrow(d, bw, 245, xs[1], 245, "mutex", both=True, ly=5)
    darrow(d, xs[1] + bw, 262, xs[2], 262, "output ring", ly=5)
    darrow(d, xs[2], 222, xs[1] + bw, 222, "input ring", ly=5)
    dbox(d, xs[0], 20, bw, 100, "Gem render thread", ["owns the GL context", "replays each frame's", "recorded GL calls",
                                                       "docked: FBO -> pixels", "for the editor's pane"])
    darrow(d, xs[1] + 25, 180, xs[0] + bw - 10, 120, "frames", lx=-4, ly=4, anchor="end")
    darrow(d, 40, 180, 40, 120, "window, size", lx=4, ly=0, anchor="start")
    dbox(d, xs[1], 20, bw, 100, "helper threads", ["MIDI in (midir)", "stdin: FUDI messages", "file decoding (soundfiler,",
                                                    "afile~), browser search,", "WAV convert, ffmpeg reads"],
         head=colors.HexColor("#6b6b6b"))
    darrow(d, xs[1] + bw / 2 + 10, 120, xs[1] + bw / 2 + 10, 180, "channels", lx=5, ly=0, anchor="start")
    dbox(d, xs[2], 20, bw, 100, "outside rpd", ["sound card / JACK", "MIDI devices", "network (netsend,", "netreceive, OSC)",
                                                 "ffmpeg processes"], head=colors.HexColor("#9a9a9a"), fill=colors.white)
    darrow(d, xs[2] + bw / 2, 120, xs[2] + bw / 2, 180, "", both=True)
    return fit(d)


def block_diagram():
    steps = [("Gem input", ["mouse, keys from", "the Gem window"]), ("tickers", ["network and file", "polling objects"]),
             ("MIDI in", ["messages that", "arrived this block"]), ("clocks", ["every clock due", "before the block", "ends, in time order"]),
             ("DSP chain", ["rebuilt if dirty;", "each step: perform", "per channel (Wrap)"]),
             ("after", ["scope, VU, taps,", "auditioned file,", "samples -> ring"])]
    W, H = DESIGN_W, 80
    d = Drawing(W, H)
    n = len(steps)
    gap = 10
    bw = (W - gap * (n - 1)) / n
    for i, (t, lines) in enumerate(steps):
        x = i * (bw + gap)
        dbox(d, x, 5, bw, 70, t, lines)
        if i < n - 1:
            darrow(d, x + bw, 40, x + bw + gap, 40)
    return fit(d)


class Doc(BaseDocTemplate):
    def __init__(self, path):
        super().__init__(path, pagesize=(SHEET_W, SHEET_H), leftMargin=MARGIN, rightMargin=MARGIN, topMargin=MARGIN,
                         bottomMargin=MARGIN, title="rpd manual", author="s.tonus", subject="rpd %s user manual" % VERSION)
        # one frame per A5 half; text flows left half, right half, next sheet
        frames = [Frame(x0 + MARGIN, MARGIN, TEXT_W, PAGE_H - 2 * MARGIN, id=fid) for x0, fid in ((0, "L"), (PAGE_W, "R"))]
        self.addPageTemplates([PageTemplate("cover", frames, onPage=self.cover_bg),
                               PageTemplate("page", frames, onPage=self.decor)])

    def num(self):
        """The A5 page number of the half being filled."""
        return 2 * self.page - (1 if getattr(self, "frame", None) is None or self.frame.id == "L" else 0)

    def fold(self, c):
        # small marks where the sheet is cut / folded
        c.setStrokeColor(RULE)
        c.setLineWidth(0.5)
        c.line(PAGE_W, 0, PAGE_W, 4 * mm)
        c.line(PAGE_W, SHEET_H - 4 * mm, PAGE_W, SHEET_H)

    def cover_bg(self, c, doc):
        c.saveState()
        c.setFillColor(ACCENT)
        c.rect(0, PAGE_H - 12 * mm, PAGE_W, 12 * mm, fill=1, stroke=0)
        self.half(c, PAGE_W, 2 * doc.page)
        self.fold(c)
        c.restoreState()

    def half(self, c, x0, n):
        c.setStrokeColor(RULE)
        c.setLineWidth(0.5)
        c.line(x0 + MARGIN, PAGE_H - MARGIN + 4 * mm, x0 + PAGE_W - MARGIN, PAGE_H - MARGIN + 4 * mm)
        c.setFont("Sans", 7)
        c.setFillColor(DIM)
        c.drawString(x0 + MARGIN, PAGE_H - MARGIN + 6 * mm, "rpd %s  -  user manual" % VERSION)
        c.drawRightString(x0 + PAGE_W - MARGIN, MARGIN - 8 * mm, str(n))

    def decor(self, c, doc):
        c.saveState()
        self.half(c, 0, 2 * doc.page - 1)
        self.half(c, PAGE_W, 2 * doc.page)
        self.fold(c)
        c.restoreState()

    def afterFlowable(self, f):
        if isinstance(f, Paragraph) and f.style.name == "h1":
            text = f.getPlainText()
            key = "s" + re.sub(r"\W+", "-", text)
            self.canv.bookmarkPage(key)
            self.canv.addOutlineEntry(text, key, level=0)
            self.notify("TOCEntry", (0, text, self.num(), key))


def H1(t):
    return P(t, "h1")


def H2(t):
    return P(t, "h2")


def build():
    s = []
    # ------------------------------------------------------------- cover
    s += [Spacer(1, 10 * mm), P("rpd", "title"), Spacer(1, 3 * mm),
          P("a Pure Data engine and patch editor written in Rust", "sub"), Spacer(1, 2 * mm),
          P("User manual  -  version %s" % VERSION, "sub"), Spacer(1, 8 * mm),
          fig("demo", "The rpd editor with the manual's demo patch: a synth, a subpatch, an [afile~] player, the scope and the minimap.", max_h=80 * mm),
          Spacer(1, 4 * mm),
          P("Ported by s.tonus, written with Claude Code (Anthropic). rpd follows the behaviour of Pure Data by Miller "
            "Puckette and others; Gem objects follow Gem by Mark Danks, IOhannes m zmölnig and others. GPL-3.0."),
          NextPageTemplate("page"), FrameBreak()]
    # ------------------------------------------------------------- contents
    toc = TableOfContents()
    toc.levelStyles = [ST["toc1"]]
    s += [P("Contents", "h2"), toc, FrameBreak()]

    # ------------------------------------------------------------- 1 intro
    s += [H1("1  What rpd is"),
          P("rpd opens and runs Pure Data patches (Pd 0.57). Its audio engine aims to match Pd sample for sample, which "
            "the test suite checks against real Pd. rpd comes as a single program with its own patch editor and a "
            "Gem-style OpenGL renderer. Everything a patch does runs the same way in Pd; this manual covers what rpd "
            "adds on top: the editor and its panels."),
          H2("Starting rpd"),
          table([["Platform", "How"],
                 ["Linux", "`rpd patch.pd` in a terminal, or `rpd` alone for an empty patch. Audio goes through JACK "
                           "when a JACK server is running, otherwise ALSA."],
                 ["Windows", "Start menu: <b>rpd</b> (WASAPI) or <b>rpd (ASIO)</b>. From a terminal: `rpd.exe -asio patch.pd`."],
                 ["macOS", "Open <b>rpd.app</b> (the first time: right-click, Open). Drop a .pd file on its window, "
                           "or use Open With in Finder."]], [0.18, 0.82]),
          Spacer(1, 4 * mm),
          P("Press `F1` at any time for every shortcut. The rest of this manual walks through the editor from top to bottom."),
          FrameBreak()]

    # ------------------------------------------------------------- 2 window
    bar_l = crop("overview", (0, 0, 640, 22), "bar_l")
    bar_r = crop("overview", (640, 0, 1280, 22), "bar_r")
    s += [H1("2  The editor window"),
          fig("overview", "examples/rpd-features.pd: the patch fills the window; the top bar runs across it; the minimap "
                          "sits bottom left and the dac~ scope bottom right."),
          H2("The top bar"),
          fig(bar_l, "Left half of the top bar.", 1.0), fig(bar_r, "Right half of the top bar.", 1.0),
          table([["Item", "What it does", "Key"],
                 ["corner triangle", "hides / shows the top bar", ""],
                 ["RUN / EDIT", "the mode: run (use the patch) or edit (change it)", "`Ctrl+E`"],
                 ["FILES / OBJ", "the sidebar: file browser, object list", "`Ctrl+Shift+F` / `O`"],
                 ["EXAMPLES", "the sidebar: example patches (can be hidden in the settings)", ""],
                 ["INSP", "the inspector (properties of the selected box)", "`Ctrl+I`"],
                 ["patch name, x", "the open patch; click x to close it; `Ctrl+Tab` switches patches", ""],
                 ["path chips", "subpatches you are in; click a parent to go back up", ""],
                 ["CPU  MEM  Hz", "rpd's CPU use (100% = one core), memory, sample rate", ""],
                 ["VU, 2ch", "output level; click the channel count for 2..32 outputs", ""],
                 ["DSP", "audio on / off", "`Ctrl+/` `Ctrl+.`"],
                 ["ROUTE", "cords route around boxes, PCB style, instead of crossing them", "`Ctrl+J`"],
                 ["GRID", "show the grid and snap to it", "`Ctrl+G`"],
                 ["I/O", "settings: audio, MIDI, display", "`Ctrl+,`"],
                 ["HIST", "the history tree", "`Ctrl+H`"],
                 ["CTRL", "MIDI / OSC monitor", ""],
                 ["MAP / SCOPE", "minimap, dac~ scope", "`Ctrl+M` / `Ctrl+K`"],
                 ["SPLIT", "the patch and a subpatch side by side", ""],
                 ["PCS+", "the pieces manager: rpd's extensions (chapter 14)", ""],
                 ["F1-help", "every shortcut, and the credits", "`F1`"],
                 ["battery", "charge; hover for the time left; warns when low", ""],
                 ["date, time", "the calendar with notes and to-do lists", ""],
                 ["two squares", "screenshot (PNG) and screen recording (MP4 with sound)", ""],
                 ["diamond", "filled when there are unsaved changes; click to save", "`Ctrl+S`"]],
                [0.2, 0.55, 0.25]),
          FrameBreak()]

    # ------------------------------------------------------------- 3 editing
    s += [H1("3  Editing patches"),
          P("As in Pd, a patch is either in run mode (click messages, drag sliders) or edit mode (`Ctrl+E`). In edit mode, "
            "`Ctrl+1` to `Ctrl+5` place an object, message, number, list or comment box (`Ctrl+Shift+4`: symbol box); "
            "the new box follows the pointer until you click. GUI objects have `Ctrl+Shift` shortcuts (B bang, T toggle, N number2, J / V sliders, "
            "I / D radios, U vu, C canvas, A array). `Ctrl+D` duplicates, arrows nudge (Shift: 10 px), and you can drop "
            "a .pd file on the window to open it."),
          fig("edit_select", "Edit mode with [osc~] selected (the mode shows EDIT in the top bar)."),
          KeepTogether([H2("Grid"),
                        P("GRID (`Ctrl+G`) shows a 10 px grid; boxes you place or move snap to it."),
                        fig("grid", "The grid shown in edit mode.", 0.45)]),
          FrameBreak()]

    # ------------------------------------------------------------- 4 cords
    s += [H1("4  Cords"),
          H2("Ghost snap"),
          P("Drag from an outlet to make a cord. The cord you hold stays under the pointer; when the pointer comes near "
            "an inlet, a dim grey ghost cord and outline suggest that inlet: that is where the cord will land when you "
            "let go, even if the pointer isn't exactly on the box. "
            "Inlets that would refuse the cord are skipped (a signal outlet can't go into a control inlet), and so are "
            "cords that already exist. Ghost snap can be turned off in the settings (`Ctrl+,`, DISPLAY)."),
          fig("ghost_snap", "Dragging from [mtof]: the held cord follows the pointer; the grey ghost suggests the inlet of [pd voice].", 0.45),
          H2("Several cords at once"),
          P("As in Pd 0.51 and later: hold `Shift` when you let go of a cord and it is made, but stays on the pointer, so "
            "you can connect the same outlet to more inlets; click on an inlet to make each one, or on empty space to "
            "stop. With several boxes selected, a cord from one of them to a box outside the selection comes from every "
            "selected box (fan in); a cord from outside into one of them goes only into the box it is dropped on. With "
            "exactly two boxes selected, a `Shift`-cord from one to the other connects outlets to inlets in parallel."),
          fig("fan_in", "Three [osc~] selected, one cord dragged to [dac~]: all three are connected.", 0.4),
          H2("Inserting a box into a cord"),
          P("Drag a box that has no cords onto a cord: the cord lights up, and when you let go the box goes in "
            "between, source to box to destination. Or right-click a cord and choose <b>Insert object</b>: a new "
            "object box appears on the cord, and once you type it, it is wired in. Either way the box is connected by "
            "its first inlet and outlet of the cord's type: a signal cord uses signal inlets and outlets, a control "
            "cord control ones. A box with no matching inlet or outlet isn't inserted. The cord menu also has "
            "<b>Delete</b>."),
          fig(stack([os.path.join(SHOTS, "insert.png"), os.path.join(SHOTS, "cord_menu.png")], "insert2"),
              "Dropping [*~ 0.5] on the cord from [osc~] (left); the cord's right-click menu (right).", 0.75),
          H2("Routed cords"),
          P("With ROUTE on (`Ctrl+J`), cords are drawn like tracks on a circuit board: they leave an outlet and "
            "enter an inlet vertically, run only across, down or at 45 degrees, turn with cut corners, and go "
            "around boxes rather than through them. Every cord gets its own lane, 6 px from its neighbours, so "
            "parallel cords never lie on top of each other and cords meet only at the pins; where two cords cross, "
            "they cross square, and the cord on top is cut out of the one below. Resting the mouse on a cord "
            "highlights it. Boxes with no cords at all (comments, a box you are about to insert) aren't avoided. "
            "Only the drawing changes; the patch file is the same."),
          P("Boxes can't overlap: a box dropped, pasted or grown onto another moves to the nearest free spot."),
          fig(stack([os.path.join(SHOTS, "route_on.png"), os.path.join(SHOTS, "route_off.png")], "route"),
              "ROUTE on (left) and off (right): the [afile~] cords go around the other boxes."),
          KeepTogether([H2("Cord flashes"),
                        P("A control cord that just carried a message glows for a moment, so you can watch messages "
                          "travel. Gem chains don't flash, since they carry a message every frame. Turn flashes off in the "
                          "settings (DISPLAY, cord flashes)."),
                        fig(crop("glow", (0, 84, 300, 244), "glow_c"), "Clicking [60( in run mode: its cord to [mtof] flashes.", 0.4)]),
          FrameBreak()]

    # ------------------------------------------------------------- 5 hover, inspector
    s += [H1("5  Previews and the inspector"),
          H2("Hover previews"),
          P("Rest the pointer on a box for a moment and a card appears beside it. Subpatches and abstractions show a "
            "thumbnail of what's inside; other boxes show their text, inlets and outlets (~ signal, • control), cords "
            "and current value. Resting on a cord shows the last message it carried, or a live scope for signal cords. "
            "Previews can be turned off in the settings (DISPLAY, hover previews)."),
          fig("hover", "Resting on [pd voice]: the card shows the subpatch's five boxes."),
          H2("The inspector"),
          P("`Ctrl+I` (or right-click, Properties) opens the inspector: the selected box's properties, edited in place "
            "and applied to the running patch. Its background is see-through so the patch stays visible."),
          fig("inspector", "The inspector showing [osc~]: position, text, size, inlets and outlets."),
          FrameBreak()]

    # ------------------------------------------------------------- 6 history
    s += [H1("6  History and branches"),
          P("Every edit is kept in a history tree. `Ctrl+Z` / `Ctrl+Shift+Z` move along the current branch. If you undo "
            "and then edit, rpd starts a new branch instead of throwing the undone work away, much like branches in git. "
            "`Ctrl+H` opens the tree; click any state to go back to it: the live patch changes into that state, and "
            "boxes that didn't change keep running. `Ctrl+B` names a new branch at the current state."),
          P("The history is saved next to the patch as <i>name</i>.pd.rpdhist when you save."),
          fig("history", "Two boxes added, both undone, then a different box added: main keeps [print hello] and "
                         "[metro 250]; branch-1 holds [random 8]."),
          FrameBreak()]

    # ------------------------------------------------------------- 7 files
    s += [H1("7  The FILES panel"),
          P("`Ctrl+Shift+F` opens the file browser on the patch's folder. It lists folders, patches and sound files. "
            "Click a patch to open it. Click a sound to hear it; its waveform, format, length and tags appear at the foot "
            "of the panel, and clicking the waveform plays from there. The <b>audition</b> box in the header turns "
            "playing on click off, so you can just look."),
          fig("files", "Browsing demo/sounds: pad_A3.wav is selected, with its waveform and details at the foot.", 0.62, 165 * mm),
          H2("Converting sounds"),
          P("Formats Pd can't read (MP3, FLAC, Ogg, M4A and more) get a <b>WAV</b> button that converts them. "
            "Clicking <b>rate</b> in the header picks a sample rate; with a rate chosen, every sound gets a WAV "
            "button, so you can resample files too."),
          fig("files_rate", "With rate set to 44100, each sound can be converted.", 0.6),
          H2("Search"),
          P("Click the search field (or press `Ctrl+Shift+F` and click it) and type. rpd searches the folder shown and "
            "its subfolders, nearest matches first, for patches, sounds and folders whose path contains every word "
            "you typed. The count of matches shows at the right; `Enter` opens or plays the first match, `Escape` "
            "or the x clears the search."),
          fig("files_search", "Searching for \"a\": matches in the folder and in sounds/.", 0.6),
          H2("Dragging sounds into the patch"),
          P("Drag a sound from the panel into the patch. Grabbed by the right half of its row, it becomes an [afile~] "
            "player; grabbed by the left half, it's loaded into arrays (one per channel) with a [soundfiler] that "
            "reloads it when the patch opens."),
          fig("files_drop", "hat.wav dragged into the patch as an [afile~] player."),
          FrameBreak()]

    # ------------------------------------------------------------- 8 obj, afile
    s += [H1("8  Objects, examples and [afile~]"),
          H2("OBJ: every object"),
          P("`Ctrl+Shift+O` lists every object class rpd knows, grouped as GUI, control and signal. Click one to place "
            "it; the ? opens its help patch (from an installed Pd). The search field filters the list: the exact "
            "name first, then names that start with what you typed; `Enter` places the first match."),
          fig("obj_search", "Typing \"osc\": osc~ comes first.", 0.6),
          H2("EXAMPLES"),
          P("EXAMPLES in the top bar lists example patches: rpd's own (shipped next to the program), then the "
            "example folders of an installed Pd (control, audio, data structures, stuff). Click one to open it. "
            "The search field filters by name and group, and `Enter` opens the first match. The tab can be "
            "hidden in the settings (DISPLAY, examples tab)."),
          fig("examples", "The EXAMPLES tab: rpd's examples, then Pd's.", 0.5),
          H2("Data structures"),
          P("Pd's data structures work as in Pd: [struct] defines a template, scalars live in canvases and are "
            "saved with the patch, and [pointer], [get], [set], [element], [getsize], [setsize], [append] and "
            "[scalar define] traverse and change them. `; pd-<i>name</i> clear`, `scalar`, `read` and `write` act on "
            "a canvas's scalars. The editor draws scalars with their [plot], [drawpolygon], [filledpolygon], "
            "[drawcurve], [filledcurve] and [drawnumber] instructions, in grey: Pd's colours become shades, light "
            "where Pd's are dark. Dragging scalar points with the mouse isn't supported yet."),
          H2("[afile~]: a sound file player"),
          P("[afile~ <i>file</i> <i>folder</i>] is rpd's own object (not in Pd). It plays any format the browser reads, "
            "with one signal outlet per channel and a control outlet on the right. In the patch it's drawn as a "
            "waveform with play / pause, stop and loop buttons. Click a lane to play from there; drag across the "
            "lanes to set a play range (drag its edges to move them, double-click to clear it). Loop and range are "
            "saved in the box (`-loop`, `-range <i>start</i> <i>end</i>` in ms). The rate turns red when the file's "
            "sample rate differs from rpd's."),
          fig("afile_range", "An [afile~] with a play range from 0.5 s to 1.8 s.", 0.6),
          FrameBreak()]

    # ------------------------------------------------------------- 9 monitoring
    scope_c = crop("scope", (1030, 680, 1280, 800), "scope_c")
    map_c = crop("scope", (0, 680, 200, 800), "map_c")
    s += [H1("9  Watching the patch"),
          H2("Scope and minimap"),
          P("SCOPE (`Ctrl+K`) shows a small oscilloscope of the output in the bottom right corner, with its level in "
            "dB. MAP (`Ctrl+M`) shows the whole canvas in the bottom left corner, with the visible part outlined; "
            "click or drag on it to move there."),
          fig(stack([map_c, scope_c], "mapscope"), "The minimap (left) and the dac~ scope while [osc~] plays (right).", 0.75),
          H2("Notes and to-do lists"),
          P("Click the date or time at the right of the top bar for a calendar. &lt; and &gt; step the month, a click "
            "picks a day, and the day's note is typed in the panel below the month, which runs to the bottom of "
            "the window; it is saved as you type. The GLOBAL tab keeps notes in `&lt;config&gt;/rpd/notes`; the PATCH "
            "tab keeps them beside the patch, in `&lt;patch&gt;.rpdnotes`, so they travel with it. Days with a note "
            "are marked: a dot for a global note, a bar for a patch note."),
          P("The two buttons above the note start a to-do list (a tick box) or a bullet list. Return continues the "
            "list, and Return on an empty item ends it. Typing `[]` at the start of a line also makes a tick box. "
            "Click a box to tick it."),
          fig(crop("notes", (1020, 62, 1280, 420), "notes_c"), "The calendar with a patch note: a to-do list (one item ticked) and a bullet list.", 0.45),
          H2("Screenshots and recordings"),
          P("The two squares left of the save diamond take a screenshot of the window (a PNG in ~/Pictures) and "
            "record it (an MP4 in ~/Videos, with rpd's output sound; click again to stop). Recording needs ffmpeg."),
          H2("Console"),
          P("`Ctrl+R` opens the console at the bottom: everything [print] and errors post. The last message also "
            "shows briefly at the top right."),
          fig("console", "The console showing [print demo]."),
          H2("CTRL: the MIDI and OSC monitor"),
          P("CTRL shows incoming MIDI and OSC as it arrives: what the MIDI inputs deliver, and OSC that any [oscparse] "
            "decodes, plus packets on the monitor's own UDP port (9000 unless you click it to change it). You can "
            "check a controller before patching anything."),
          fig("ctrlmon", "The CTRL monitor waiting for MIDI or OSC.", 0.6),
          FrameBreak()]

    # ------------------------------------------------------------- 10 split, settings
    s += [H1("10  Split view and settings"),
          H2("SPLIT"),
          P("SPLIT puts the patch and a subpatch side by side: open a subpatch and it shows in the right pane while "
            "the parent stays on the left. Drag the line between the panes to resize them; the position is "
            "remembered. A [term] can be shown in the right pane too (see below)."),
          fig("split", "The demo patch with [pd voice] open on the right."),
          H2("[term]: a terminal in the patch"),
          P("[term <i>cols</i> <i>rows</i>] is rpd's own object: a real shell (your $SHELL; cmd.exe on Windows) "
            "running in the box, in the patch's folder, with colours and full-screen programs. In run mode, click it "
            "to type into it (every key goes to the shell, `Ctrl+C` included; `Ctrl+Shift+V` pastes); click outside "
            "to stop. The wheel scrolls back. In edit mode, drag the box's bottom-right corner to resize it; the size "
            "is kept in the box's text. Messages sent into the object are typed as lines, and every line the shell "
            "prints comes out of its outlet as a list, so a patch can run commands and read their output. "
            "Right-click, <b>Open</b> shows the terminal in the split view's right pane, at that pane's size; the "
            "pane's x puts it back in the box."),
          fig("term", "A [term]: ls typed in it, then a line sent from the message box; each line also goes to [print T].", 0.7),
          fig("term_split", "The same terminal opened in the split pane."),
          H2("Settings"),
          P("`Ctrl+,` (or I/O) opens the settings. <b>DISPLAY</b>: high DPI drawing, and the three editor helpers, "
            "each on by default: ghost snap, hover previews and cord flashes, and whether the EXAMPLES tab shows. <b>AUDIO</b>: the audio API, devices, "
            "sample rate, buffer and channels. <b>MIDI</b>: the ports to connect. Apply (or Return) reopens the "
            "devices while the patch keeps running; Save makes the settings the defaults. Display settings apply "
            "and save at once."),
          fig("iopanel", "The DISPLAY section with the three switches.", 0.75),
          FrameBreak()]

    # ------------------------------------------------------------- 11 gem
    s += [H1("11  Gem in the editor"),
          P("rpd renders Gem objects with OpenGL. A [gemwin] opens its own window, or docks into a pane at the right of "
            "the editor: click the <b>d</b> box next to [gemwin], or send it `dock 1`. In the pane, <b>window</b> "
            "undocks it again."),
          fig("gem", "[gemwin] docked: the cube renders in the right pane."),
          H2("Live views"),
          P("Each Gem object has a <b>v</b> box next to it. Click it for a live thumbnail of the chain at that "
            "object's stage: everything from [gemhead] up to and including that object, and nothing the boxes "
            "after it do. Open views down a chain to see each step of the process. Where nothing is drawn yet "
            "(a colour or a transform), the view draws a flat reference square in the chain's colour, moved only "
            "by that object's own transform: a [rotateXYZ] view shows its rotation, a [colorRGB] view an upright "
            "square in its colour. A pix object's view is its image at that stage. The "
            "[gemhead]'s own view shows the whole chain. Views update every frame."),
          fig("gem_view", "Views down the chain: [rotateXYZ] shows its rotation, [colorRGB] an upright square in "
                          "its orange, and [cube] the finished cube.", 0.75),
          FrameBreak()]

    # ------------------------------------------------------------- 12 help
    s += [H1("12  Help, About and the top bar"),
          P("`F1` shows every shortcut, grouped by category in up to three columns. `Tab` switches to <b>About</b>, "
            "with the credits of rpd and everything it builds on. Help for an object (right-click, Help, or "
            "`Ctrl+Shift+H`) opens Pd's own help patch, which runs in rpd."),
          fig("help", "F1: the shortcuts."),
          fig("about", "F1, About: the credits."),
          H2("Hiding the top bar"),
          P("Click the triangle in the top left corner to hide the top bar; the same triangle brings it back."),
          fig("nobar", "The top bar hidden: only the triangle remains.", 0.5),
          FrameBreak()]

    # ------------------------------------------------------------- 13 cli
    s += [H1("13  Command line"),
          P("rpd runs from a terminal too, with or without the editor. `rpd -h` lists every option; the main ones:"),
          table([["Option", "What it does"],
                 ["`-nogui` / `-gui`", "run without / with the editor (the editor is the default)"],
                 ["`-dsp`", "switch audio on after loading"],
                 ["`-send \"pd dsp 1\"`", "send messages after loading"],
                 ["`-nosound`", "run in real time without audio devices"],
                 ["`-batch`", "run as fast as possible until the patch sends 'pd quit'"],
                 ["`-render out.wav 10`", "compute 10 seconds of dac~ output into a 32-bit float WAV and exit"],
                 ["`-check`", "load the patches, report errors and exit"],
                 ["`-jack` `-alsa` `-asio` `-wasapi`", "choose the audio API"],
                 ["`-audiodev name`  `-audioindev name`", "output / input device whose name contains <i>name</i>"],
                 ["`-r 48000`  `-audiobuf 5`", "sample rate; audio buffer in ms (default 5 on Linux, 20 elsewhere)"],
                 ["`-nort`", "Linux: don't run the DSP thread at real-time priority"],
                 ["`-inchannels n`  `-outchannels n`", "channel counts"],
                 ["`-midiin name`  `-midiout name`  `-nomidi`", "MIDI ports to connect, or no MIDI"],
                 ["`-path dir`  `-noprefs`  `-nostdpath`", "abstraction search paths (Pd's order)"],
                 ["`-listdev`", "list audio devices and exit"]], [0.42, 0.58]),
          H2("Platforms"),
          table([["", "Linux", "Windows", "macOS"],
                 ["Audio", "JACK (one client \"rpd\"), ALSA", "WASAPI, ASIO", "CoreAudio"],
                 ["MIDI", "ALSA, virtual ports \"rpd\"; JACK MIDI", "Windows MIDI devices", "CoreMIDI, virtual ports"],
                 ["Settings", "~/.config/rpd", "%APPDATA%\\rpd", "~/Library/Application Support/rpd"],
                 ["Gem media", "ffmpeg", "ffmpeg on PATH", "ffmpeg (Homebrew)"]], [0.16, 0.28, 0.26, 0.30]),
          FrameBreak()]

    # ------------------------------------------------------------- 14 pieces
    s += [H1("14  Pieces: extensions"),
          P("A <b>piece</b> is rpd's equivalent of a Pd external: a shared library with the extension `.rpdp` "
            "that adds classes of boxes. `[browser~]` (a web page in a box, with its audio, messages and MIDI, "
            "drawn by its own Chromium engine) and `[field]` (a rhythm field) are pieces."),
          H2("The pieces manager"),
          P("`PCS+` in the top bar opens the manager: pieces grouped by category (audio, abstraction, system, "
            "multimedia, development, electronics, etc), each with a thumbnail, its name and a line about it. "
            "<b>+</b> installs a piece from the catalog, the pieces on offer (`pieces/` beside rpd, and "
            "`&lt;config&gt;/rpd/catalog`); patches can't use them until then. <b>-</b> removes one (click twice)."),
          H2("The piece server"),
          P("Each time the manager opens it asks the piece server, the `pieces` release of rpd on GitHub, which "
            "pieces it has for this system, and lists the ones not installed yet, marked \"online\". <b>+</b> "
            "downloads and installs them (rpd uses the system's `curl`). `[browser~]` comes with its web engine, "
            "about 150 MB. Set `RPD_PIECE_SERVER`, or `pieceserver <i>url</i>` in gui.conf, to use another server; "
            "`pieces/publish.sh` publishes pieces to one. The manager picks each piece's build for this machine, by "
            "system and processor; a library built for another one is refused with the reason (\"built for "
            "macos-x86_64; this is macos-aarch64\")."),
          P("Drop a `.rpdp` or a `.zip` on the window to install it. A `.zip` installs every `.rpdp` in it "
            "built for this system, and puts its `.pd` files in an abstraction pack, "
            "`&lt;config&gt;/rpd/pieces/&lt;zip name&gt;`, which rpd searches for abstractions."),
          P("The first time a box names a class rpd doesn't have, rpd looks for `&lt;name&gt;.rpdp`, and for "
            "`&lt;name&gt;/&lt;name&gt;.rpdp`, in the patch's folder, the declared and global paths and "
            "`&lt;config&gt;/rpd/pieces`, where the manager installs. Pieces are tried before abstractions, as Pd tries externals "
            "first. A library is loaded once and all its classes become available. If a file won't load, the "
            "console says why."),
          P("A piece is native code running inside rpd with your permissions: install only pieces you trust."),
          H2("Without the view"),
          P("Add `-nogui` to a piece's box, as in `[af.ladder~ -nogui]`, to leave out its picture: the box is "
            "drawn as a plain object box and the editor never asks for the picture. The piece works as before; set what its knobs "
            "would set with messages named after them (`freq 300`), and readings still come out of its outlets. "
            "The flag can go anywhere among the arguments and the piece never sees it. Pieces that are only a "
            "picture, such as `[browser~]`, `[shady.*]` and `[te.scope~]`, have nothing to show without it."),
          H2("Pieces on offer"),
          P("The pieces in this repository, most of them on the piece server. A family (`af.*~`, `mi.*~` ..) is "
            "one box per member; some families download together, others one at a time. Each piece has a help "
            "patch."),
          table([["Piece", "What it is"],
                 ["`browser~`", "a web page in a box, with its audio, microphone, messages and Web MIDI"],
                 ["`field`", "a rhythm field: emitters, redirectors and sensors on a 32 by 32 grid"],
                 ["`chaos~`", "chaotic systems as signals (Lorenz, Rossler, Chua, Thomas, Halvorsen, Duffing, "
                              "logistic, Henon)"],
                 ["`pll~`", "a phase-locked loop (CD4046 style): locks a square onto the input; XOR, PFD and SR "
                           "comparators, dividers for N / M multiples, the VCO frequency as a pitch tracker"],
                 ["`cir~`", "a softcut-style circular buffer voice on a Pd array: crossfaded loops and jumps, "
                            "overdub at any rate"],
                 ["`stat`", "live data into the patch: stock prices, their change, their day and year"],
                 ["`noise.*~`", "ten kinds of noise: white pink brown blue violet grey velvet dust lfsr step"],
                 ["`af.*~`", "analog filters, one hardware topology each: ladder ota diode sk svf steiner cmos "
                             "polivoks lpg dual"],
                 ["`ao.*~`", "analog oscillator cores: saw tri dco cmos wien"],
                 ["`te.*~`", "test equipment of the 1930s-60s on a panel: bfo scope meter analyzer counter "
                             "strobe distortion"],
                 ["`mi.*~`", "Mutable Instruments modules, running their own code: plaits rings elements "
                             "tides2 warps beads"],
                 ["`shady.*`", "shaders as dataflow: pictures (sources, transforms, mixes) and points "
                               "(particles, point clouds) rendered into pictures"],
                 ["`dmx`, `dmx.grid`", "DMX512 lighting through an ESP32-S3 (USB or Art-Net)"],
                 ["`ndi.send~`, `ndi.receive~`", "video and sound over NDI (below)"],
                 ["`mediapipe`", "camera tracking: hands, body, face, blendshapes and gestures as lists"],
                 ["`nn~`", "neural audio models (RAVE and others, TorchScript) as for IRCAM's nn~; Linux and Apple Silicon"],
                 ["`peer`", "share patches with other rpd users, on the network or by a room code; edit one together live"]],
                [0.27, 0.73]),
          H2("Mutable Instruments modules"),
          P("Each `mi.*~` box is one Eurorack module by Mutable Instruments, running the module's own DSP code "
            "(MIT licensed) at its native rate, with rpd's rate converted on the way in and out. The panel "
            "shows the knobs as dials, a model selector at the top (the arrows, or the wheel on the name), "
            "LEDs, a scope of the outputs and the names of the jacks. Drag a dial (Shift: finer), or send its "
            "name and a value; send a model's name, or `model <i>n</i>`. `bang` is the module's trigger or "
            "strum, `clear` puts it back as switched on, and `print` posts the arguments that make the box as it "
            "is now. The knobs and the model are saved with the patch."),
          fig("mi", "Plaits, Rings and Elements (struck by a metro); Tides 2, Warps (ring modulating two "
                    "sines) and Beads (grains of them)."),
          P("Jacks follow the hardware's voltages: for pitch 1 is an octave; other CVs and audio 1 is 5 V; "
            "triggers and gates are above 0.5. A jack counts as patched while a signal comes in, as the "
            "modules sense a plug. Hidden modes are models too: Rings' and Elements' easter eggs, Warps' "
            "frequency shifter, Beads' synth mode. Beads has one switch the module doesn't: `lock`, on by "
            "default, holds SEED down so grains come without a seed; off, they come only from the seed jack or "
            "`bang`."),
          H2("NDI"),
          P("`[ndi.send~ <i>name channels</i>]` makes rpd an NDI source on the local network, seen as "
            "\"COMPUTER (<i>name</i>)\": the editor's whole window as video (as you see it, up to 30 frames a "
            "second, only while something is connected) and its signal inlets as sound. OBS, vMix, Resolume or "
            "another rpd can pick it up. `video 0` stops the picture. `[ndi.receive~ <i>source channels</i>]` "
            "shows a source's picture in its box and plays its sound; give the source as part of its name, a "
            "number from `find`'s list, or `<i>ip</i>:<i>port</i>` (5961 for a computer's first source). Both "
            "need the NDI runtime (NDI Tools, from ndi.video); on Linux, finding sources by name needs "
            "avahi-daemon running."),
          H2("Writing a piece"),
          P("In Rust, depend on the `rpd-piece` crate (`pieces/sdk`), build a `cdylib`, implement the `Piece` "
            "trait and name your types in `export!`; `CATEGORY`, `ABOUT` and `icon()` describe it to the manager. Then copy the library to `&lt;config&gt;/rpd/pieces/&lt;name&gt;.rpdp`. "
            "Other languages use the C interface: export `rpd_piece_library`, returning a list of classes, each "
            "a name and its functions (new, free, shape, msg, tick, dsp, perform, view, event, ui, bar) plus category, about and icon. A piece built for another "
            "interface version is refused; the manager shows it as \"can't load\"."),
          KeepTogether([table([["Method", "Called"],
                 ["`new`, `shape`", "when the box is made; its inlets and outlets, signal ones first"],
                 ["`msg`", "for each message, with Pd's selectors"],
                 ["`tick`", "every scheduler tick, if asked for"],
                 ["`dsp`, `perform`", "when audio starts; every block"],
                 ["`view`, `event`", "a picture drawn as the box; mouse, keys, menu picks and pastes from the editor"],
                 ["`ui`", "requests to the editor: show a menu, copy, paste"],
                 ["`bar`", "a navigation bar above the view: back, forward, reload, an address"]], [0.3, 0.7])]),
          P("Pieces follow rpd's coding style: behave like Pd, comment why, never panic on bad input, keep "
            "`perform` free of allocation, locks and I/O, start nothing heavy in batch runs, and clean up when "
            "the box is deleted. `pieces/README.md` has the full guide, with an example and the style rules."),
          FrameBreak()]

    # ------------------------------------------------------------- 15 architecture
    s += [H1("15  Program architecture"),
          P("rpd is one Rust program of about 46,000 lines. It contains no Pd C code: the engine reimplements Pd's "
            "model (objects, messages, logical time, the DSP chain) from Pd's documented behaviour and sources, and "
            "the test suite runs each test patch in real Pd 0.57 and in rpd to compare the printed output and the "
            "rendered audio. Around the engine sit the editor, the Gem renderer and the audio and MIDI I/O, each on "
            "its own thread."),
          KeepTogether([threads_diagram(), P("Threads, and how data crosses between them. The engine never waits on the audio callback or the editor.", "cap")]),
          H2("Threads"),
          table([["Thread", "Owns", "Talks to the others through"],
                 ["editor (main)", "the SDL window, input, drawing, the document model and history", "the engine mutex: takes it to handle input and draw a frame, then presents without it"],
                 ["engine", "the Engine: objects, scheduler, clocks, DSP", "the mutex (one block at a time); lock-free rings to the audio callback; a Sink to the Gem renderer"],
                 ["audio callback", "nothing but its ring ends", "rtrb rings; never locks or allocates; counts underruns"],
                 ["Gem render", "the OpenGL context", "frames from the engine; window settings and input via the editor"],
                 ["helpers", "one job each", "mpsc channels polled by the engine each block"],
                 ["term readers", "one per [term]: reads its shell's output", "a channel the editor drains each frame; keys go straight to the PTY"]], [0.17, 0.36, 0.47]),
          Spacer(1, 3 * mm),
          P("Without the editor (`-nogui`) the engine runs on the main thread. Batch and render runs (`-batch`, "
            "`-render`) have no devices and no helper threads for file reads, so they compute as fast as possible "
            "and match Pd exactly."),
          FrameBreak(),
          H2("The engine"),
          P("<b>Objects.</b> Every object is a `Box<dyn Obj>` in one table, addressed by an `ObjId`. The `Obj` trait "
            "has a method per message kind (float, bang, list, anything, clock, perform for DSP) plus a description "
            "of its inlets and outlets. Patches are flattened into this table when they load (patch.rs): subpatches "
            "and abstractions become objects of their own canvases, and a subpatch box is represented by its "
            "[inlet] and [outlet] objects. Receive names bind to objects in a table that `send` looks up."),
          P("<b>Messages.</b> A method doesn't call the next object directly. It queues what it outputs on its "
            "context (`cx.out`), and the engine dispatches that queue depth first once the method returns, which "
            "gives Pd's order of execution without deep recursion. Objects that loop in Pd's C code (such as "
            "[until] or [text sequence]) ask to be resumed (`cx.repeat()`) once their earlier outputs have been "
            "dispatched."),
          P("<b>Time.</b> Logical time advances in blocks of 64 samples. Clocks sit in a binary heap ordered by "
            "logical time; each block fires the ones due before it ends, in order, so a [metro] at 1 ms is as exact "
            "as in Pd. Rescheduling a clock bumps a generation number, so stale entries are skipped."),
          KeepTogether([block_diagram(), P("What one call of Engine::tick() does, left to right: 64 samples of logical time (1.33 ms at 48 kHz).", "cap")]),
          P("<b>DSP chain.</b> When a signal cord or object changes, the chain is rebuilt: signal objects are put in "
            "dependency order as steps, and every signal outlet gets a slice of one shared buffer. A step's inlet "
            "sums its sources by sample offset. Channel counts are worked out in the same order, for Pd 0.54's "
            "multichannel signals: objects marked <i>Wrap</i> run once per channel (narrower inputs reused "
            "cyclically, as in Pd), <i>Custom</i> ones handle channels themselves, and one-channel objects given a "
            "multichannel input report an error and output silence, as Pd does. [switch~] and [block~] switch a "
            "subpatch's DSP on and off (block sizes other than 64 aren't supported yet)."),
          H2("Audio and MIDI"),
          P("The engine thread keeps the output ring filled to the audio buffer setting (20 ms by default) plus one "
            "device period, computing blocks only when there is room. The device callback just pops samples and "
            "converts them to the device's format (float or 8- to 64-bit integers), so a slow message or a patch "
            "edit never blocks the sound card. Input works the same way in the other direction. Without a device "
            "the engine follows the system clock. On Linux, rpd is a single JACK client with all its ports, audio "
            "and MIDI, passed through the same kind of lock-free rings. Other MIDI arrives on midir callbacks and "
            "reaches the engine through a channel, delivered at the next block."),
          FrameBreak(),
          H2("The editor"),
          P("The editor draws everything itself into an ARGB framebuffer (lines, boxes, Liberation Mono text via "
            "fontdue), then uploads it to SDL as one texture per frame. It redraws only when something it shows "
            "has changed (a hash of the visible state), so an idle patch costs almost nothing."),
          P("Its <b>document model</b> (doc.rs) mirrors the .pd file: boxes, positions, text and cords. Each box "
            "remembers which engine objects and canvases it created, so retyping or deleting a box replaces only "
            "those objects while the rest of the patch keeps running. The <b>history</b> stores a snapshot of the "
            "patch per edit in a tree of nodes with named branches; checking out a node <i>morphs</i> the live "
            "patch into it, rebuilding only the boxes that differ."),
          P("The engine isn't thread-safe (it uses `Rc` and `RefCell`, and the editor's documents hold references "
            "into it), so it sits behind one mutex. The engine thread holds the lock only while it computes blocks; "
            "the editor holds it to handle input and build a frame, and presents the frame without it. A flag tells "
            "a busy engine to let a waiting editor in, so neither can starve the other."),
          H2("Gem"),
          P("The engine never calls OpenGL. Each frame, [gemwin]'s clock sends a render message down every "
            "[gemhead] chain in priority order; the objects record the GL calls Gem would make (matrices, vertices, "
            "textures, shaders) into a frame, each object's post-render step running after its children. The "
            "finished frame goes straight to the render thread, which owns the GL context and replays it. The "
            "editor thread owns the SDL window, so it creates the Gem window and passes its input back to the "
            "engine for [gemmouse] and [gemkeyboard]. When docked, the render thread draws into an offscreen "
            "framebuffer and reads the pixels back for the editor's pane. Images and video are decoded by ffmpeg "
            "processes, each read on its own thread a few frames ahead."),
          H2("Source map"),
          table([["Source", "Lines", "What it holds"],
                 ["src/main.rs", "1,176", "command line, startup, devices, the engine and editor threads"],
                 ["src/engine.rs", "1,472", "object table, dispatch, scheduler, DSP chain, multichannel"],
                 ["src/atom.rs", "562", "atoms, messages, Pd's text format (.pd files, FUDI)"],
                 ["src/patch.rs", "335", "loading .pd files, flattening subpatches and abstractions"],
                 ["src/objects/", "10,465", "the objects: control, math, lists, text, signal, filters, delays, tables, expr, files, network, MIDI, GUI, clone, afile~, term"],
                 ["src/gui/", "11,884", "the editor: drawing, documents, history, panels, routing, patching, terminals, help"],
                 ["src/gem/", "10,101", "Gem objects, the GL renderer, media via ffmpeg"],
                 ["src/io.rs, jackio.rs", "553", "audio and MIDI settings, scanning, rpd's JACK client"],
                 ["src/sound.rs", "370", "decoding sound files for the browser, conversion to WAV"],
                 ["src/piece.rs, pieces/", "", "pieces: loading .rpdp libraries; the SDK and the pieces in this repository"],
                 ["src/paths.rs", "60", "per-platform folders (XDG, ~/Library, %APPDATA%)"],
                 ["tests/", "", "gen.py writes the test patches; compare.py runs Pd and rpd and compares"],
                 ["winbuild/, macbuild/", "", "the Windows cross-build (zig, NSIS) and the macOS app (GitHub Actions)"]],
                [0.24, 0.09, 0.67]),
          FrameBreak()]

    # ------------------------------------------------------------- credits
    s += [H1("Credits and license"),
          P("<b>rpd</b>: a Pure Data engine and patch editor written in Rust. Ported by s.tonus, written with Claude "
            "Code (Anthropic). License: GPL-3.0."),
          P("<b>Pure Data</b> by Miller Puckette and others (BSD-3-Clause): the language and behaviour rpd follows. "
            "<b>expr</b> by Shahrokh Yadegari. <b>bob~</b> as in Pd."),
          P("<b>Gem</b> by Mark Danks, Günter Geiger, IOhannes m zmölnig, James Tittle II, Chris Clepper and others "
            "(GPL-2.0+): the design rpd's Gem objects follow."),
          P("<b>Liberation Mono</b> (Red Hat, SIL Open Font License): the editor's font; <b>DejaVu Sans Mono</b> "
            "(Bitstream Vera license, DejaVu changes public domain) for the characters it lacks. <b>SDL2</b> (zlib license). "
            "Rust crates: sdl2, fontdue, cpal, jack, midir, symphonia, hound, rtrb, ctrlc; portable-pty (Wez Furlong) and "
            "vt100 (Jesse Luehrs), both MIT, for [term]. The Windows build includes "
            "Steinberg's <b>ASIO SDK</b>, used under GPLv3; ASIO is a trademark of Steinberg Media Technologies GmbH. "
            "Gem's image and video objects use <b>FFmpeg</b>."),
          P("The screenshots in this manual were taken by rpd itself, drawing offscreen (docs/manual/shots.py).")]

    doc = Doc(OUT)
    doc.multiBuild(s)
    print("wrote", OUT)


if __name__ == "__main__":
    build()
