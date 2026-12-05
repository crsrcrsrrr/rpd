#!/usr/bin/env python3
"""Build the rpd manual (docs/manual/build/rpd-manual.pdf) from the screenshots that
shots.py makes.  Needs reportlab and Pillow.

    python3 docs/manual/shots.py && python3 docs/manual/build.py
"""
import os, re
from PIL import Image
from reportlab.lib import colors
from reportlab.lib.enums import TA_CENTER
from reportlab.lib.pagesizes import A4
from reportlab.lib.styles import ParagraphStyle
from reportlab.lib.units import mm
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.platypus import (BaseDocTemplate, Frame, Image as RLImage, KeepTogether, NextPageTemplate,
                                PageBreak, PageTemplate, Paragraph, Spacer, Table, TableStyle)
from reportlab.platypus.tableofcontents import TableOfContents

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
SHOTS = os.path.join(HERE, "build", "shots")
CROPS = os.path.join(HERE, "build", "crops")
OUT = os.path.join(HERE, "build", "rpd-manual.pdf")
VERSION = "0.1.0-beta.1"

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
    "title": ParagraphStyle("title", fontName="Sans-Bold", fontSize=40, leading=46, textColor=INK),
    "sub": ParagraphStyle("sub", fontName="Sans", fontSize=14, leading=20, textColor=DIM),
}
PAGE_W, PAGE_H = A4
MARGIN = 18 * mm
TEXT_W = PAGE_W - 2 * MARGIN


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


def fig(path, caption, width=1.0, max_h=150 * mm):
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


class Doc(BaseDocTemplate):
    def __init__(self, path):
        super().__init__(path, pagesize=A4, leftMargin=MARGIN, rightMargin=MARGIN, topMargin=MARGIN, bottomMargin=MARGIN,
                         title="rpd manual", author="s.tonus", subject="rpd %s user manual" % VERSION)
        frame = Frame(MARGIN, MARGIN, TEXT_W, PAGE_H - 2 * MARGIN, id="f")
        self.addPageTemplates([PageTemplate("cover", [frame], onPage=self.cover_bg),
                               PageTemplate("page", [frame], onPage=self.decor)])

    def cover_bg(self, c, doc):
        c.saveState()
        c.setFillColor(ACCENT)
        c.rect(0, PAGE_H - 12 * mm, PAGE_W, 12 * mm, fill=1, stroke=0)
        c.restoreState()

    def decor(self, c, doc):
        c.saveState()
        c.setStrokeColor(RULE)
        c.setLineWidth(0.5)
        c.line(MARGIN, PAGE_H - MARGIN + 4 * mm, PAGE_W - MARGIN, PAGE_H - MARGIN + 4 * mm)
        c.setFont("Sans", 7.5)
        c.setFillColor(DIM)
        c.drawString(MARGIN, PAGE_H - MARGIN + 6 * mm, "rpd %s  -  user manual" % VERSION)
        c.drawRightString(PAGE_W - MARGIN, MARGIN - 8 * mm, str(doc.page))
        c.restoreState()

    def afterFlowable(self, f):
        if isinstance(f, Paragraph) and f.style.name == "h1":
            text = f.getPlainText()
            key = "s" + re.sub(r"\W+", "-", text)
            self.canv.bookmarkPage(key)
            self.canv.addOutlineEntry(text, key, level=0)
            self.notify("TOCEntry", (0, text, self.page, key))


def H1(t):
    return P(t, "h1")


def H2(t):
    return P(t, "h2")


def build():
    s = []
    # ------------------------------------------------------------- cover
    s += [Spacer(1, 30 * mm), P("rpd", "title"), Spacer(1, 4 * mm),
          P("a Pure Data engine and patch editor written in Rust", "sub"), Spacer(1, 2 * mm),
          P("User manual  -  version %s" % VERSION, "sub"), Spacer(1, 12 * mm),
          fig("demo", "The rpd editor with the manual's demo patch: a synth, a subpatch, an [afile~] player, the scope and the minimap."),
          Spacer(1, 10 * mm),
          P("Ported by s.tonus, written with Claude Code (Anthropic). rpd follows the behaviour of Pure Data by Miller "
            "Puckette and others; Gem objects follow Gem by Mark Danks, IOhannes m zmölnig and others. GPL-3.0."),
          NextPageTemplate("page"), PageBreak()]
    # ------------------------------------------------------------- contents
    toc = TableOfContents()
    toc.levelStyles = [ST["toc1"]]
    s += [P("Contents", "h2"), toc, PageBreak()]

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
          PageBreak()]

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
                 ["INSP", "the inspector (properties of the selected box)", "`Ctrl+I`"],
                 ["patch name, x", "the open patch; click x to close it; `Ctrl+Tab` switches patches", ""],
                 ["path chips", "subpatches you are in; click a parent to go back up", ""],
                 ["CPU  MEM  Hz", "rpd's CPU use (100% = one core), memory, sample rate", ""],
                 ["VU, 2ch", "output level; click the channel count for 2..32 outputs", ""],
                 ["ROUTE", "cords route around boxes instead of crossing them", "`Ctrl+J`"],
                 ["GRID", "show the grid and snap to it", "`Ctrl+G`"],
                 ["I/O", "settings: audio, MIDI, display", "`Ctrl+,`"],
                 ["HIST", "the history tree", "`Ctrl+H`"],
                 ["CTRL", "MIDI / OSC monitor", ""],
                 ["SCOPE / MAP", "dac~ scope, minimap", "`Ctrl+K` / `Ctrl+M`"],
                 ["SPLIT", "the patch and a subpatch side by side", ""],
                 ["DSP", "audio on / off", "`Ctrl+/` `Ctrl+.`"],
                 ["1x  F1", "zoom; the shortcut overlay", "`Ctrl+=` `Ctrl+-`  `F1`"],
                 ["diamond", "filled when there are unsaved changes; click to save", "`Ctrl+S`"]],
                [0.2, 0.55, 0.25]),
          PageBreak()]

    # ------------------------------------------------------------- 3 editing
    s += [H1("3  Editing patches"),
          P("As in Pd, a patch is either in run mode (click messages, drag sliders) or edit mode (`Ctrl+E`). In edit mode, "
            "`Ctrl+1` to `Ctrl+5` place an object, message, number, symbol or comment; the new box follows the pointer "
            "until you click. GUI objects have `Ctrl+Shift` shortcuts (B bang, T toggle, N number2, J / V sliders, "
            "I / D radios, U vu, C canvas, A array). `Ctrl+D` duplicates, arrows nudge (Shift: 10 px), and you can drop "
            "a .pd file on the window to open it."),
          fig("edit_select", "Edit mode with [osc~] selected (the mode shows EDIT in the top bar)."),
          KeepTogether([H2("Grid"),
                        P("GRID (`Ctrl+G`) shows a 10 px grid; boxes you place or move snap to it."),
                        fig("grid", "The grid shown in edit mode.", 0.45)]),
          PageBreak()]

    # ------------------------------------------------------------- 4 cords
    s += [H1("4  Cords"),
          H2("Ghost snap"),
          P("Drag from an outlet to make a cord. The cord you hold stays under the pointer; when the pointer comes near "
            "an inlet, a dim grey ghost cord and outline suggest that inlet: that is where the cord will land when you "
            "let go, even if the pointer isn't exactly on the box. "
            "Inlets that would refuse the cord are skipped (a signal outlet can't go into a control inlet), and so are "
            "cords that already exist. Ghost snap can be turned off in the settings (`Ctrl+,`, DISPLAY)."),
          fig("ghost_snap", "Dragging from [mtof]: the held cord follows the pointer; the grey ghost suggests the inlet of [pd voice].", 0.45),
          H2("Routed cords"),
          P("With ROUTE on (`Ctrl+J`), a cord whose straight line would cross a box is routed around boxes, with "
            "45-degree corners. Cords with a clear line stay straight, as in Pd. Only the drawing changes; the patch "
            "file is the same."),
          fig(stack([os.path.join(SHOTS, "route_on.png"), os.path.join(SHOTS, "route_off.png")], "route"),
              "ROUTE on (left) and off (right): the [afile~] cords go around the other boxes."),
          KeepTogether([H2("Cord flashes"),
                        P("A control cord that just carried a message glows for a moment, so you can watch messages "
                          "travel. Turn it off in the settings (DISPLAY, cord flashes)."),
                        fig(crop("glow", (0, 40, 300, 200), "glow_c"), "Clicking [60( in run mode: its cord to [mtof] flashes.", 0.4)]),
          PageBreak()]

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
          PageBreak()]

    # ------------------------------------------------------------- 6 history
    s += [H1("6  History and branches"),
          P("Every edit is kept in a history tree. `Ctrl+Z` / `Ctrl+Shift+Z` move along the current branch. If you undo "
            "and then edit, rpd starts a new branch instead of throwing the undone work away, much like branches in git. "
            "`Ctrl+H` opens the tree; click any state to go back to it: the live patch changes into that state, and "
            "boxes that didn't change keep running. `Ctrl+B` names a new branch at the current state."),
          P("The history is saved next to the patch as <i>name</i>.pd.rpdhist when you save."),
          fig("history", "Two boxes added, both undone, then a different box added: main keeps [print hello] and "
                         "[metro 250]; branch-1 holds [random 8]."),
          PageBreak()]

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
          PageBreak()]

    # ------------------------------------------------------------- 8 obj, afile
    s += [H1("8  The object list and [afile~]"),
          H2("OBJ: every object"),
          P("`Ctrl+Shift+O` lists every object class rpd knows, grouped as GUI, control and signal. Click one to place "
            "it; the ? opens its help patch (from an installed Pd). The search field filters the list: the exact "
            "name first, then names that start with what you typed; `Enter` places the first match."),
          fig("obj_search", "Typing \"osc\": osc~ comes first.", 0.6),
          H2("[afile~]: a sound file player"),
          P("[afile~ <i>file</i> <i>folder</i>] is rpd's own object (not in Pd). It plays any format the browser reads, "
            "with one signal outlet per channel and a control outlet on the right. In the patch it's drawn as a "
            "waveform with play / pause, stop and loop buttons. Click a lane to play from there; drag across the "
            "lanes to set a play range (drag its edges to move them, double-click to clear it). Loop and range are "
            "saved in the box (`-loop`, `-range <i>start</i> <i>end</i>` in ms). The rate turns red when the file's "
            "sample rate differs from rpd's."),
          fig("afile_range", "An [afile~] with a play range from 0.5 s to 1.8 s.", 0.6),
          PageBreak()]

    # ------------------------------------------------------------- 9 monitoring
    scope_c = crop("scope", (1030, 680, 1280, 800), "scope_c")
    map_c = crop("scope", (0, 680, 200, 800), "map_c")
    s += [H1("9  Watching the patch"),
          H2("Scope and minimap"),
          P("SCOPE (`Ctrl+K`) shows a small oscilloscope of the output in the bottom right corner, with its level in "
            "dB. MAP (`Ctrl+M`) shows the whole canvas in the bottom left corner, with the visible part outlined; "
            "click or drag on it to move there."),
          fig(stack([map_c, scope_c], "mapscope"), "The minimap (left) and the dac~ scope while [osc~] plays (right).", 0.75),
          H2("Console"),
          P("`Ctrl+R` opens the console at the bottom: everything [print] and errors post. The last message also "
            "shows briefly at the top right."),
          fig("console", "The console showing [print demo]."),
          H2("CTRL: the MIDI and OSC monitor"),
          P("CTRL shows incoming MIDI and OSC as it arrives: what the MIDI inputs deliver, and OSC that any [oscparse] "
            "decodes, plus packets on the monitor's own UDP port (9000 unless you click it to change it). You can "
            "check a controller before patching anything."),
          fig("ctrlmon", "The CTRL monitor waiting for MIDI or OSC.", 0.6),
          PageBreak()]

    # ------------------------------------------------------------- 10 split, settings
    s += [H1("10  Split view and settings"),
          H2("SPLIT"),
          P("SPLIT puts the patch and a subpatch side by side: open a subpatch and it shows in the right half while "
            "the parent stays on the left."),
          fig("split", "The demo patch with [pd voice] open on the right."),
          H2("Settings"),
          P("`Ctrl+,` (or I/O) opens the settings. <b>DISPLAY</b>: high DPI drawing, and the three editor helpers, "
            "each on by default: ghost snap, hover previews and cord flashes. <b>AUDIO</b>: the audio API, devices, "
            "sample rate, buffer and channels. <b>MIDI</b>: the ports to connect. Apply (or Return) reopens the "
            "devices while the patch keeps running; Save makes the settings the defaults. Display settings apply "
            "and save at once."),
          fig("iopanel", "The DISPLAY section with the three switches.", 0.75),
          PageBreak()]

    # ------------------------------------------------------------- 11 gem
    s += [H1("11  Gem in the editor"),
          P("rpd renders Gem objects with OpenGL. A [gemwin] opens its own window, or docks into a pane at the right of "
            "the editor: click the <b>d</b> box next to [gemwin], or send it `dock 1`. In the pane, <b>window</b> "
            "undocks it again."),
          fig("gem", "[gemwin] docked: the cube renders in the right pane."),
          H2("Live views"),
          P("Each Gem object has a <b>v</b> box next to it. Click it to see a live thumbnail of what that object "
            "renders, so you can follow a chain step by step."),
          fig("gem_view", "Live views of [colorRGB] and [cube]."),
          PageBreak()]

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
          PageBreak()]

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
                 ["`-r 48000`  `-audiobuf 20`", "sample rate; audio buffer in ms"],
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
          PageBreak()]

    # ------------------------------------------------------------- credits
    s += [H1("Credits and license"),
          P("<b>rpd</b>: a Pure Data engine and patch editor written in Rust. Ported by s.tonus, written with Claude "
            "Code (Anthropic). License: GPL-3.0."),
          P("<b>Pure Data</b> by Miller Puckette and others (BSD-3-Clause): the language and behaviour rpd follows. "
            "<b>expr</b> by Shahrokh Yadegari. <b>bob~</b> as in Pd."),
          P("<b>Gem</b> by Mark Danks, Günter Geiger, IOhannes m zmölnig, James Tittle II, Chris Clepper and others "
            "(GPL-2.0+): the design rpd's Gem objects follow."),
          P("<b>Liberation Mono</b> (Red Hat, SIL Open Font License): the editor's font. <b>SDL2</b> (zlib license). "
            "Rust crates: sdl2, fontdue, cpal, jack, midir, symphonia, hound, rtrb, ctrlc. The Windows build includes "
            "Steinberg's <b>ASIO SDK</b>, used under GPLv3; ASIO is a trademark of Steinberg Media Technologies GmbH. "
            "Gem's image and video objects use <b>FFmpeg</b>."),
          P("The screenshots in this manual were taken by rpd itself, drawing offscreen (docs/manual/shots.py).")]

    doc = Doc(OUT)
    doc.multiBuild(s)
    print("wrote", OUT)


if __name__ == "__main__":
    build()
