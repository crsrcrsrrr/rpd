//! The F1 overlay: shortcuts grouped by category in up to three columns, and an About
//! tab with the credits.  Tab (or a click on the tabs) switches; Escape or a click
//! elsewhere closes it.

use super::*;

/// A category: title and (keys, what they do).
type Section = (&'static str, &'static [(&'static str, &'static str)]);

const COLUMNS: [&[Section]; 3] = [
    &[
        (
            "EDITING",
            &[
                ("Ctrl+E", "edit mode on / off"),
                ("Ctrl+click", "use a box while editing"),
                ("Ctrl+1 / 2", "object / message box"),
                ("Ctrl+3 / 4", "number / symbol box"),
                ("Ctrl+5", "comment"),
                ("Ctrl+Shift+L", "list box"),
                ("double-click", "edit a box's text"),
                ("Enter", "finish typing (Shift: newline)"),
                ("drag outlet", "make a cord (snaps to inlets)"),
                ("click cord", "select it"),
                ("Del / Bksp", "delete the selection"),
                ("arrows", "nudge (Shift: 10 px)"),
                ("Ctrl+D", "duplicate"),
                ("Ctrl+C / X / V", "copy / cut / paste"),
                ("Ctrl+A", "select all"),
                ("Ctrl+G", "snap to a 10 px grid"),
                ("Ctrl+J", "route cords around boxes"),
            ],
        ),
        (
            "GUI OBJECTS  (Ctrl+Shift+...)",
            &[("B / T / N", "bang / toggle / number2"), ("J / V", "h / v slider"), ("I / D", "h / v radio"), ("U / C / A", "vu / canvas / array")],
        ),
    ],
    &[
        (
            "PATCHES",
            &[
                ("Ctrl+N / O", "new / open"),
                ("Ctrl+S", "save (Shift: save as)"),
                ("Ctrl+W", "close subpatch / patch"),
                ("Ctrl+Tab", "next patch"),
                ("Ctrl+Q", "quit"),
                ("top-bar path", "click a parent or a chip"),
                ("diamond", "filled = unsaved, click saves"),
                ("PCS+", "pieces: rpd's extensions"),
                ("patch tree", "under the bar: patches + subpatches, click to go; wheel scrolls"),
                ("[ ] corners", "screenshot (PNG in ~/Pictures)"),
                ("[o] corners", "record window + sound (MP4 in ~/Videos, ffmpeg)"),
            ],
        ),
        (
            "HISTORY",
            &[("Ctrl+Z", "undo"), ("Ctrl+Shift+Z / Y", "redo"), ("Ctrl+H", "history tree: click a state"), ("Ctrl+B", "new branch here")],
        ),
        (
            "VIEW",
            &[
                ("Ctrl+Shift+\\", "focus [term] (again: the next)"),
                ("Shift+Up / Down", "page up / down in a [term]"),
                ("Ctrl+Shift+= / -", "[term] font size"),
                ("t box / click [text]", "edit contents in the text dock"),
                ("Ctrl+S in text dock", "apply edits (Esc closes)"),
                ("Ctrl+= / -", "zoom in / out"),
                ("wheel", "scroll (Shift: sideways)"),
                ("Ctrl+drag / middle drag", "move the view (on empty canvas)"),
                ("Ctrl+M", "minimap"),
                ("Ctrl+K", "dac~ scope"),
                ("Ctrl+R", "console"),
                ("SPLIT", "patch | subpatch side by side"),
                ("corner triangle", "hide / show the top bar"),
            ],
        ),
    ],
    &[
        (
            "SOUND",
            &[
                ("Ctrl+/  Ctrl+.", "DSP on / off"),
                ("Ctrl+,", "settings: audio, MIDI, display"),
                ("VU (top bar)", "click: 2..32 outputs"),
                ("CTRL", "MIDI / OSC monitor"),
                ("rest on a cord", "last message / live scope"),
            ],
        ),
        (
            "PANELS",
            &[
                ("Ctrl+I / right-click", "inspector"),
                ("Ctrl+Shift+O", "object list (? = help)"),
                ("Ctrl+Shift+H", "help patch of the box"),
                ("Ctrl+Shift+F", "files: browse, listen"),
                ("search (top of panel)", "find files / objects"),
                ("drop a .pd", "on the window: open it"),
            ],
        ),
        ("GEM", &[("v box", "live view of a Gem object"), ("d box", "dock [gemwin] in the editor"), ("window", "(in the pane) undock it")]),
        (
            "RUN MODE",
            &[("click", "messages, bangs, toggles"), ("drag", "numbers and sliders (relative; Shift: fine)"), ("Ctrl over a slider", "arrow at its value"), ("click a number", "type a value + Enter"), ("drag an array", "draw into it"), ("click a red error", "go to the object it came from")],
        ),
    ],
];

/// The About tab: (heading, lines).
const ABOUT: &[(&str, &[&str])] = &[
    ("rpd", &["a Pure Data engine and patch editor written in Rust", "ported by s.tonus", "written with Claude Code (Anthropic)"]),
    (
        "Pure Data",
        &[
            "Miller Puckette and contributors  (BSD-3-Clause)",
            "rpd follows Pd 0.57, ported from Pd's C source;",
            "help patches come from the installed Pd",
            "expr / expr~ / fexpr~  Shahrokh Yadegari",
            "bob~  Miller Puckette",
        ],
    ),
    (
        "Gem",
        &[
            "Mark Danks, Günter Geiger, IOhannes m zmölnig,",
            "James Tittle II, Chris Clepper and the Gem team",
            "(GPL-2.0-or-later), ported to Rust for rpd",
        ],
    ),
    ("Font", &["Liberation Mono  Red Hat  (SIL OFL 1.1)", "DejaVu Sans Mono  Bitstream, DejaVu  (Bitstream Vera license)"]),
    (
        "Libraries",
        &[
            "SDL2  Sam Lantinga and contributors  (zlib)",
            "  Rust bindings  Tony Aldridge, Cobrand and contributors  (MIT)",
            "fontdue  Joe Cumbo  (MIT / Apache-2.0 / Zlib)",
            "cpal  RustAudio contributors  (Apache-2.0)",
            "jack  Will S. Medrano  (MIT);  JACK  Paul Davis and the JACK team",
            "midir  Patrick Reisert  (MIT)",
            "symphonia  Philip Deljanov  (MPL-2.0)",
            "hound  Ruud van Asseldonk  (Apache-2.0)",
            "rtrb  Stjepan Glavina, Matthias Geier  (MIT / Apache-2.0)",
            "ctrlc  Detegr and contributors  (MIT / Apache-2.0)",
            "portable-pty  Wez Furlong  (MIT)  [term]",
            "vt100  Jesse Luehrs  (MIT)  [term]",
            "FFmpeg  (Gem films and images)  the FFmpeg developers  (LGPL-2.1+)",
        ],
    ),
];

const TABS: [&str; 2] = ["SHORTCUTS", "ABOUT"];
const PAD: i32 = 14;
const COL_GAP: i32 = 28;

impl Gui {
    /// Sections per column for `n` columns: the three categories columns as written, or
    /// for fewer, every section spread evenly by height (kept in order).
    fn help_layout(n: usize) -> Vec<Vec<&'static Section>> {
        if n >= COLUMNS.len() {
            return COLUMNS.iter().map(|c| c.iter().collect()).collect();
        }
        let all: Vec<&'static Section> = COLUMNS.iter().flat_map(|c| c.iter()).collect();
        let total: usize = all.iter().map(|s| s.1.len() + 2).sum();
        let target = total.div_ceil(n);
        let mut out: Vec<Vec<&'static Section>> = vec![vec![]];
        let mut used = 0;
        for sec in all {
            let lines = sec.1.len() + 2;
            if used > 0 && used + lines > target && out.len() < n {
                out.push(vec![]);
                used = 0;
            }
            out.last_mut().unwrap().push(sec);
            used += lines;
        }
        out
    }

    /// A column's (key, description) widths in characters.
    fn col_fmt(col: &[&Section]) -> (usize, usize) {
        let k = col.iter().flat_map(|(_, r)| r.iter()).map(|(k, _)| k.chars().count()).max().unwrap_or(0);
        let d = col.iter().flat_map(|(t, r)| std::iter::once(t.chars().count().saturating_sub(k + 2)).chain(r.iter().map(|(_, d)| d.chars().count()))).max().unwrap_or(0);
        (k, d)
    }

    /// Lines a column takes: a title and its rows per section, a blank between sections.
    fn col_lines(col: &[&Section]) -> usize {
        col.iter().map(|(_, r)| r.len() + 1).sum::<usize>() + col.len().saturating_sub(1)
    }

    /// The overlay box (x, y, w, h) and how many columns fit.
    fn help_box(&self) -> (i32, i32, i32, i32, usize) {
        let (w, h) = (self.fb.w, self.fb.h);
        let width = |n: usize| {
            Self::help_layout(n).iter().map(|c| Self::col_fmt(c)).map(|(k, d)| (k + 2 + d) as i32 * CW).sum::<i32>() + COL_GAP * (n as i32 - 1) + 2 * PAD
        };
        let mut n = COLUMNS.len();
        while n > 1 && width(n) > w - 20 {
            n -= 1;
        }
        let bw = if self.help_tab == 0 {
            width(n)
        } else {
            ABOUT.iter().flat_map(|(_, l)| l.iter()).map(|l| l.chars().count() + 2).max().unwrap_or(40) as i32 * CW + 2 * PAD
        }
        .min(w - 20);
        let lines = if self.help_tab == 0 {
            Self::help_layout(n).iter().map(|c| Self::col_lines(c)).max().unwrap_or(0)
        } else {
            ABOUT.iter().map(|(_, l)| l.len() + 2).sum::<usize>()
        };
        let bh = (lines as i32 + 3) * LH + 2 * PAD;
        let top = self.top() + 4;
        let bh = bh.min(h - top - 4);
        ((w - bw) / 2, (top + (h - top - bh) / 2).max(top), bw, bh, n)
    }

    /// The tab labels' rectangles.
    fn help_tabs(&self) -> Vec<(i32, i32, i32, i32)> {
        let (x, y, ..) = self.help_box();
        let mut tx = x + PAD;
        TABS.iter()
            .map(|t| {
                let tw = t.chars().count() as i32 * CW + 12;
                let r = (tx, y + PAD - 3, tw, LH + 4);
                tx += tw + 6;
                r
            })
            .collect()
    }

    /// A click with the overlay open: a tab switches, anything else closes it.
    pub(super) fn help_click(&mut self, m: (i32, i32)) {
        for (i, r) in self.help_tabs().into_iter().enumerate() {
            if Self::in_rect(m, r) {
                self.help_tab = i as u8;
                self.dirty = true;
                return;
            }
        }
        self.help = false;
        self.dirty = true;
    }

    pub(super) fn draw_help(&mut self) {
        let (w, h) = (self.fb.w, self.fb.h);
        let (x, y, bw, bh, ncols) = self.help_box();
        self.fb.fill_alpha(0, self.top(), w, h - self.top(), rgb(0, 0, 0), 0.6);
        self.fb.fill(x, y, bw, bh, rgb(16, 16, 16));
        self.fb.rect(x, y, bw, bh, DIM, 1);
        self.fb.set_clip(x, y, bw, bh);
        for (i, r) in self.help_tabs().into_iter().enumerate() {
            let on = i as u8 == self.help_tab;
            if on {
                self.fb.fill(r.0, r.1, r.2, r.3, FG);
            } else {
                self.fb.rect(r.0, r.1, r.2, r.3, DIM, 1);
            }
            self.font.text(&mut self.fb, r.0 + 6, r.1 + 2, TABS[i], if on { BG } else { DIM }, 1);
        }
        let hint = "Tab switches  Esc closes";
        self.font.text(&mut self.fb, x + bw - PAD - hint.len() as i32 * CW, y + PAD - 1, hint, DIM, 1);
        let y0 = y + PAD + LH + 10;
        self.fb.fill(x + PAD, y0 - 5, bw - 2 * PAD, 1, BAR_LINE);
        if self.help_tab == 0 {
            let mut cx = x + PAD;
            for secs in Self::help_layout(ncols) {
                let (kw, dw) = Self::col_fmt(&secs);
                let mut yy = y0;
                for (si, (title, rows)) in secs.iter().enumerate() {
                    if si > 0 {
                        yy += LH;
                    }
                    self.font.text(&mut self.fb, cx, yy, title, SEL, 1);
                    self.fb.fill(cx, yy + LH - 2, title.chars().count() as i32 * CW, 1, BAR_LINE);
                    yy += LH;
                    for (k, d) in rows.iter() {
                        self.font.text(&mut self.fb, cx, yy, k, FG, 1);
                        self.font.text(&mut self.fb, cx + (kw as i32 + 2) * CW, yy, d, DIM, 1);
                        yy += LH;
                    }
                }
                cx += (kw + 2 + dw) as i32 * CW + COL_GAP;
            }
        } else {
            let mut yy = y0;
            let ver = format!("version {}", env!("CARGO_PKG_VERSION"));
            for (i, (head, lines)) in ABOUT.iter().enumerate() {
                self.font.text(&mut self.fb, x + PAD, yy, head, SEL, 1);
                if i == 0 {
                    self.font.text(&mut self.fb, x + PAD + (head.len() as i32 + 2) * CW, yy, &ver, DIM, 1);
                }
                yy += LH;
                for l in lines.iter() {
                    self.font.text(&mut self.fb, x + PAD + 2 * CW, yy, l, if i == 0 { FG } else { DIM }, 1);
                    yy += LH;
                }
                yy += LH;
            }
        }
        self.fb.no_clip();
    }
}
