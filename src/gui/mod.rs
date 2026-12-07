//! The patch editor: an SDL2 window onto the running engine, with Pd-style
//! edit and run modes.  It runs on the engine thread, between scheduler ticks.

pub mod browser;
pub mod help;
pub mod doc;
pub mod gauges;
pub mod history;
mod merge;
pub mod hover;
pub mod iopanel;
pub mod route;
pub mod draw;
pub mod inspector;
pub mod minimap;
pub mod scope;
mod ctlmon;
mod afile;
mod popup;
mod patching;
mod term;
mod textdock;
mod clock;
mod helpview;
mod capture;
mod barhint;
mod pieceview;
mod pieces;
mod scalars;

use crate::atom::*;
use crate::engine::*;
use doc::*;
use draw::*;
use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::{Keycode, Mod};
use sdl2::messagebox::{self, ButtonData, ClickedButton, MessageBoxButtonFlag, MessageBoxFlag};
use sdl2::mouse::{Cursor, MouseButton, SystemCursor};
use sdl2::pixels::PixelFormatEnum;
use sdl2::render::{Texture, TextureCreator, WindowCanvas};
use sdl2::video::WindowContext;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// grid spacing for snapping (Ctrl+G), in patch pixels
const GRID: i32 = 10;

/// One refresh of the display the window is on (60 Hz if it can't be told).
fn refresh_interval(w: &sdl2::video::Window) -> Duration {
    let hz = w.display_index().ok().and_then(|i| w.subsystem().current_display_mode(i).ok()).map(|m| m.refresh_rate).filter(|&r| r > 0).unwrap_or(60);
    Duration::from_secs_f64(1.0 / hz.clamp(24, 500) as f64)
}

fn snap(v: i32) -> i32 {
    (v as f32 / GRID as f32).round() as i32 * GRID
}

/// height of the top bar when shown
const BAR_H: i32 = 22;
/// a row of open-patch chips under the top bar, when they don't fit in it
const TAB_H: i32 = 20;
const TREE_GAP: i32 = 6;
/// a tree level shrunk to a thick line
const THIN_H: i32 = 4;
/// levels of subpatches shown in the patch tree
const TREE_DEPTH: usize = 6;

/// An open patch or one of its subpatches, in the chip rows under the top bar.
struct TreeNode {
    label: String,
    doc: usize,
    view: Vec<usize>,
    kids: Vec<TreeNode>,
}

impl TreeNode {
    fn w(&self) -> i32 {
        (self.label.chars().count() as i32 + if self.view.is_empty() { 4 } else { 2 }) * CW
    }
    fn subtree_w(&self) -> i32 {
        let k: i32 = self.kids.iter().map(|k| k.subtree_w() + TREE_GAP).sum::<i32>() - TREE_GAP;
        self.w().max(k)
    }
    fn count(&self) -> usize {
        1 + self.kids.iter().map(|k| k.count()).sum::<usize>()
    }
    fn depth(&self) -> usize {
        1 + self.kids.iter().map(|k| k.depth()).max().unwrap_or(0)
    }
}

struct ChipHit {
    x0: i32,
    x1: i32,
    y0: i32,
    h: i32,
    close: Option<i32>,
    doc: usize,
    view: Vec<usize>,
}
/// the DSP button, beside the output meter
const DSP_W: i32 = 3 * CW + 10;
const CON_LINES: i32 = 7;
const IOW: i32 = 7;
const IOH: i32 = 3;
/// a cord being dragged snaps to an inlet within this distance (patch pixels) of the pointer
const SNAP_R: i32 = 28;
const FRAME: Duration = Duration::from_millis(16);
/// how long a cord glows after carrying a message
const FLASH: Duration = Duration::from_millis(100);
/// a slider's number: shown this long after a change, then fading out over SLIDER_FADE
const SLIDER_SHOW: Duration = Duration::from_millis(1000);
const SLIDER_FADE: Duration = Duration::from_millis(400);
/// console popups: shown this long, fading out over the last TOAST_FADE
const TOAST_LIFE: Duration = Duration::from_secs(10);
const TOAST_FADE: Duration = Duration::from_secs(3);
const TOAST_MAX: usize = 8;

const BG: Color = rgb(0, 0, 0);
const FG: Color = rgb(255, 255, 255);
// greyscale only (the user's choice): things are told apart by brightness
const SEL: Color = rgb(185, 185, 185);
/// boxes that couldn't create: red (the user's choice), with a lighter red when selected
const BROKEN: Color = rgb(230, 60, 60);
const BROKEN_SEL: Color = rgb(255, 150, 150);
/// their dashes move around the box this many ms per pixel
const MARCH_MS: u128 = 60;
/// animations' frame rate (full software redraws cost ~2 ms each)
/// Gem viewer: the v box's size and gap after the object box, the thumbnail's width
const VBOX: i32 = 11;
const VGAP: i32 = 3;
const THUMB_W: i32 = 96;
const ANIM_FPS: u128 = 30;
const BAR: Color = rgb(24, 24, 24);
const BAR_LINE: Color = rgb(70, 70, 70);
const DIM: Color = rgb(125, 125, 125);
const ON: Color = rgb(225, 225, 225);
const CON_BG: Color = rgb(14, 14, 14);
const ERR: Color = rgb(200, 200, 200);
/// text on SEL / ON fills
const BADGE_TEXT: Color = rgb(0, 0, 0);

const IEM: &[&str] = &["bng", "tgl", "nbx", "hsl", "vsl", "hradio", "vradio", "hdl", "vdl", "vu", "cnv", "my_canvas", "knob"];


struct DocFile {
    path: PathBuf,
    root: CanvasD,
    view: Vec<usize>,
    dirty: bool,
    untitled: bool,
    hist: history::History,
    /// the text pieces were last told this patch reads (doctap)
    told: String,
}

/// The history for a freshly loaded document: the one saved next to it if it ends where the
/// file is (or holds the file's state somewhere), else a new one.
fn load_history(path: &Path, root: &CanvasD) -> history::History {
    let mut text = String::new();
    save_canvas(root, &mut text);
    let Some(mut h) = history::History::read(&history::History::path_for(path)) else { return history::History::new(text) };
    if h.head_text() != text {
        match h.nodes.iter().rposition(|n| n.text == text) {
            Some(n) => h.set_head(n),
            None => {
                let label = history::describe(h.head_text(), &text);
                h.commit(text, format!("on disk: {}", label), vec![]);
            }
        }
    }
    h.saved = Some(h.head);
    h
}

#[derive(Clone, Copy, PartialEq)]
enum VKind {
    Atom,
    Nbx,
    HSlider,
    VSlider,
    Knob,
}

/// A button on the top bar's left side.
#[derive(Clone, Copy)]
enum LeftBtn {
    Tab(browser::Tab),
    Insp,
}

#[derive(Clone, Copy)]
enum BarBtn {
    Split,
    Map,
    Scope,
    Ctl,
    Hist,
    Io,
    Grid,
    Route,
    Pieces,
}

/// space between top-bar groups, and the save diamond's width
const BAR_GAP: i32 = 10;
const SAVE_W: i32 = 9;
/// the top-bar text that opens the help
const HELP_LABEL: &str = "F1-help";

enum Drag {
    None,
    Move { last: (i32, i32) },
    Rubber { a: (i32, i32), b: (i32, i32) },
    Connect { src: usize, outlet: usize, to: (i32, i32) },
    Value { idx: usize, y0: i32, v0: f32, kind: VKind },
    Draw { idx: usize, last: (i32, i32) },
    Pan { last: (i32, i32) },
    /// dragging on the minimap
    Map,
    /// a sound from the FILES sidebar: dropped on the patch as arrays (grabbed by the
    /// row's left half) or an [afile~] player (right half); released in the sidebar it's a
    /// click (audition)
    File { path: std::path::PathBuf, array: bool },
    /// selecting text in the box being edited
    TextSel { idx: usize },
    /// on an [afile~]'s waveform (run mode): a click plays from there; a drag sets the play
    /// range (`grab`: 0 a new range from `x0`, 1 / 2 moving its start / end marker)
    ARange { idx: usize, x0: i32, moved: bool, grab: u8 },
    /// the split view's divider
    SplitBar,
    /// a [term] box's resize grip
    TermResize { idx: usize },
}

struct TextEdit {
    idx: usize,
    text: Vec<char>,
    cur: usize,
    fresh: bool,
    /// the other end of the selected text (the selection runs between it and `cur`)
    anchor: Option<usize>,
}

impl TextEdit {
    fn new(idx: usize, text: Vec<char>, fresh: bool) -> TextEdit {
        let cur = text.len();
        TextEdit { idx, text, cur, fresh, anchor: None }
    }
    /// The selected range, if any text is selected.
    fn sel(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        (a != self.cur).then(|| (a.min(self.cur), a.max(self.cur)))
    }
    fn sel_text(&self) -> String {
        self.sel().map(|(a, b)| self.text[a..b].iter().collect()).unwrap_or_default()
    }
    /// Remove the selected text; true if there was some.
    fn cut(&mut self) -> bool {
        let Some((a, b)) = self.sel() else {
            self.anchor = None;
            return false;
        };
        self.text.drain(a..b);
        self.cur = a;
        self.anchor = None;
        true
    }
    fn insert(&mut self, s: &str) {
        self.cut();
        for ch in s.chars() {
            self.text.insert(self.cur, ch);
            self.cur += 1;
        }
    }
    /// Select the chunk at `pos`: a run of characters between spaces (and `;` `,`, which are
    /// chunks of their own), or the run of spaces itself.
    fn select_word(&mut self, pos: usize) {
        let t = &self.text;
        if t.is_empty() {
            return;
        }
        let pos = pos.min(t.len() - 1);
        let class = |c: char| if c.is_whitespace() { 0 } else if c == ';' || c == ',' { 1 } else { 2 };
        let k = class(t[pos]);
        let (mut a, mut b) = (pos, pos + 1);
        if k != 1 {
            while a > 0 && class(t[a - 1]) == k {
                a -= 1;
            }
            while b < t.len() && class(t[b]) == k {
                b += 1;
            }
        }
        self.anchor = Some(a);
        self.cur = b;
    }
}

#[derive(Clone, Copy, PartialEq)]
enum PromptKind {
    SaveAs,
    Open,
    Branch,
    OscPort,
}

struct Geo {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    nin: usize,
    nout: usize,
}

impl Geo {
    fn contains(&self, p: (i32, i32)) -> bool {
        p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h
    }
    fn io_x(&self, k: usize, n: usize) -> i32 {
        if n <= 1 {
            self.x
        } else {
            self.x + (self.w - IOW) * k as i32 / (n as i32 - 1)
        }
    }
}

pub struct Gui {
    _sdl: sdl2::Sdl,
    video: sdl2::VideoSubsystem,
    canvas: WindowCanvas,
    tc: TextureCreator<WindowContext>,
    tex: Texture,
    pump: sdl2::EventPump,
    cursors: Vec<Option<Cursor>>,
    /// the cursor last asked for (the script's `cursor` prints it; offscreen has no cursors)
    cursor_want: usize,
    cursor: usize,
    fb: Fb,
    font: Font,
    docs: Vec<DocFile>,
    cur: usize,
    z: i32,
    edit: bool,
    sel: Vec<usize>,
    sel_conn: Option<usize>,
    te: Option<TextEdit>,
    drag: Drag,
    mouse: (i32, i32),
    shift: bool,
    prompt: Option<(PromptKind, String)>,
    help: bool,
    /// F1 overlay tab: 0 shortcuts, 1 about
    help_tab: u8,
    /// console lines, with the object an error came from
    console: Vec<(String, Option<ObjId>)>,
    /// objects that raised an error, and when (their outline flashes red)
    err_seen: HashMap<ObjId, Instant>,
    /// where each popup was drawn, and its object (a click goes to it)
    toast_hits: Vec<((i32, i32, i32, i32), ObjId)>,
    show_console: bool,
    /// recent console lines shown as popups at the bottom right
    toasts: Vec<(String, Instant, Option<ObjId>)>,
    /// inspector panel open; the field being edited (row, text)
    insp: bool,
    insp_edit: Option<(usize, String)>,
    /// minimap shown; where it was last drawn (screen rect) and its transform (scale, origin)
    minimap: bool,
    /// dac~ scope shown (bottom right)
    scope: bool,
    map_rect: (i32, i32, i32, i32),
    map_xf: (f32, f32, f32),
    last_draw: Instant,
    /// draw at most once per refresh of the display the window is on
    frame_dt: Duration,
    bang_seen: HashMap<ObjId, (f32, Instant)>,
    /// sliders: last value seen and when it changed (its number shows for a second, then fades)
    slider_seen: HashMap<ObjId, (f32, Instant)>,
    msg_flash: HashMap<ObjId, Instant>,
    /// the atom / [nbx] that has the keys after a run-mode click (Pd's glist_grab)
    atom_type: Option<AtomType>,
    /// the grab the current click took away (an [nbx] clicked again leaves typing mode)
    prev_grab: Option<AtomType>,
    /// the canvas draw_canvas is drawing (only compared with, never dereferenced)
    drawn_canvas: *const CanvasD,
    autopatch: Option<usize>,
    /// [term] shells, by object; the one keys go to; the one shown in the split pane
    terms: HashMap<ObjId, term::TermView>,
    /// the terminals' font size in px (Ctrl+Shift+= / -; gui.conf "termfont")
    term_px: f32,
    /// [term]s already started once (an exited shell waits for a click; a failed start isn't retried)
    term_started: std::collections::HashSet<ObjId>,
    term_focus: Option<ObjId>,
    /// the focus came from the pointer resting on the terminal (it leaves with it)
    /// the terminal the pointer was last over (Some(None): none); focus is given only on
    /// entering one
    term_hovered: Option<Option<ObjId>>,
    split_term: Option<ObjId>,
    /// the piece box ([browser~]) with the keys (same rule as [term]), the one pressed in
    /// (id, box, button), and the one the pointer was last over (Some(None): none)
    piece_focus: Option<ObjId>,
    piece_press: Option<(ObjId, usize, u32)>,
    piece_hovered: Option<Option<ObjId>>,
    /// a piece box's corner being dragged: (box, piece, view width, height)
    piece_grip: Option<(usize, ObjId, i32, i32)>,
    /// a piece's address field being typed into
    piece_url: Option<pieceview::UrlEdit>,
    /// the piece laid out at the split pane's size, and that size
    piece_vp: Option<(ObjId, (i32, i32))>,
    /// the pane size wanted, and since when (sent once it has rested)
    piece_vp_want: Option<(Option<(ObjId, (i32, i32))>, Instant)>,
    /// the piece shown in the split view's right pane
    split_piece: Option<ObjId>,
    /// where the split panes meet, as a fraction of the patch area; gui.conf "splitfrac"
    split_frac: f32,
    /// a box typed from a cord's Insert object: wired into this cord once typed
    insert_into: Option<Conn>,
    /// while a lone box is dragged across a cord it can go into: that cord
    insert_hover: Option<usize>,
    clipboard: String,
    /// text copied from inside a box being edited
    text_clip: String,
    /// when the editor started (animations)
    t0: Instant,
    /// an event taken while waiting for input, handled next frame
    waited: Vec<Event>,
    /// the click count of the last button press (2: double click)
    clicks: u8,
    /// the Gem window (its drawing runs on a thread of its own)
    gem: crate::gem::render::Renderer,
    /// Gem viewer thumbnails by object (w, h, ARGB), and the render thread's count of them
    thumbs: HashMap<usize, (usize, usize, Vec<u32>)>,
    thumb_seq: u64,
    /// [gemwin] docked: its frames show in a pane at the right (see draw_dock)
    gem_dock: bool,
    /// the slider under the pointer while Ctrl is held: it shows an arrow at its mark
    ctrl_slider: Option<ObjId>,
    /// the pointer is the faded arrow (Ctrl over a slider)
    cursor_hidden: bool,
    /// the text dock (editor for a [text define] / [qlist] / [textfile])
    tdock: Option<textdock::TextDock>,
    /// the calendar under the date / time
    cal: clock::Cal,
    battery: Option<clock::Battery>,
    bat_polled: Option<Instant>,
    /// low-battery warnings given (1 low, 2 critical) while on battery
    bat_warned: u8,
    /// the top bar's battery / date / time region (x0, x1)
    info_x: Option<(i32, i32)>,
    dock_px: Option<(usize, usize, Vec<u32>)>,
    dock_seq: u64,
    /// mouse button held in the dock pane (for gemmouse up / drag)
    dock_btn: bool,
    /// split view: the main patch on the left, a subpatch on the right.  The pane being
    /// worked in is the document's `view` (on the right when `split_right`); the other
    /// pane's view is `other_view`, drawn as it is until clicked
    split: bool,
    split_right: bool,
    other_view: Vec<usize>,
    /// the frame now in the texture (to upload only what changes)
    shown: Vec<u32>,
    untitled_n: usize,
    title: String,
    quit: bool,
    script: Option<Script>,
    /// RPD_GUI_PROFILE: total draw time and frame count, printed on exit
    prof: Option<(Duration, u32)>,
    prof_parts: [Duration; 3],
    /// redraw needed (input, resize); also when `sig` (what the view shows) changes
    dirty: bool,
    sig: u64,
    /// clickable parts of the top bar's path: (x0, x1, target view)
    crumbs: Vec<(i32, i32, Vec<usize>)>,
    /// the patch tree's chips, where they were drawn
    doc_chips: Vec<ChipHit>,
    tree_scroll: i32,
    /// rows of patch chips under the top bar (0: they fit in the bar)
    tab_rows: i32,
    /// the tree rows' height in pixels (thin rows count less)
    tree_h: i32,
    /// the x after the patch name in the top bar (closes the patch): its x range
    close_x: Option<(i32, i32)>,
    /// the top bar's VU and channel label: x range (click: next channel count)
    vu_x: Option<(i32, i32)>,
    dsp_x: Option<(i32, i32)>,
    gauges_x: Option<i32>,
    /// where CPU, MEM and the sample rate end in the top bar
    gauge_ends: [i32; 3],
    /// a screenshot to take after the next frame; a recording in progress
    shot: Option<PathBuf>,
    rec: Option<capture::Recording>,
    rec_done: capture::RecDone,
    /// the inlet a dragged cord snaps to: (box, inlet)
    cord_snap: Option<(usize, usize)>,
    /// the right-click menu, when up
    popup: Option<popup::Popup>,
    /// the cord under the pointer (its message / signal card)
    cord_hover: Option<hover::CordHover>,
    /// the control monitor (MIDI / OSC in)
    ctl: ctlmon::CtlMon,
    /// high-DPI drawing (2x), the display setting
    hidpi: bool,
    /// a dragged cord snaps to the nearest inlet (ghost snap); gui.conf "snap on|off"
    snap_on: bool,
    /// resting the pointer on a box or cord shows a preview; gui.conf "previews on|off"
    previews_on: bool,
    /// control cords glow when they carry a message; gui.conf "flashes on|off"
    flashes_on: bool,
    /// hover hints for the top bar; gui.conf "hints on|off"
    hints_on: bool,
    /// the EXAMPLES tab in the top bar; gui.conf "examples on|off"
    examples_on: bool,
    /// while drawing an IEM box: its background as changed at run time
    iem_bg: Option<Color>,
    /// history panel shown
    hist: bool,
    /// branch tags drawn in the history panel: (x, y, w, branch)
    hist_tags: Vec<(i32, i32, i32, usize)>,
    /// an input that may have edited the patch arrived: check for a new history node
    hist_pend: bool,
    /// changes pieces asked for that wait until the patch isn't being edited (doctap)
    doc_pending: Vec<crate::doctap::Change>,
    /// inspector size as last drawn (it follows its content)
    insp_size: (i32, i32),
    /// a click or drag inside a graph-on-parent box: (path of GOP boxes from the shown
    /// canvas, offset from the shown canvas's coordinates to the inner canvas's)
    gop: Option<(Vec<usize>, (i32, i32))>,
    /// drawing the contents of a GOP box (no selection or text editing shown)
    inner_draw: bool,
    gauges: gauges::Gauges,
    /// route cords around boxes (Ctrl+J)
    routing: bool,
    /// the pieces (extension) manager is open: PCS+ in the top bar
    pub pieces: bool,
    /// the pieces manager's state
    pcs: pieces::Pieces,
    /// a frame was drawn and not shown yet
    fresh: bool,
    /// the file sidebar
    files: browser::Browser,
    /// cords that carried a message lately: (object, outlet) -> when
    flashes: HashMap<(ObjId, usize), Instant>,
    /// snap boxes to the grid when moving and placing them (Ctrl+G)
    grid: bool,
    /// while moving boxes with the grid on: the box being steered and where it would be
    /// without snapping
    snap_anchor: Option<(usize, (i32, i32))>,
    /// the top bar is shown (the diamond at its left hides it; the one left in the corner
    /// brings it back)
    bar: bool,
    /// a box just placed at the mouse follows it until the next click, as in Pd:
    /// (document, view, last pointer position in patch coordinates)
    follow: Option<(usize, Vec<usize>, (i32, i32))>,
    /// the last place_pos was the mouse (not under a selected box)
    placed_at_mouse: bool,
    /// the audio/MIDI configurator
    io: iopanel::IoPanel,
    /// audio/MIDI settings in use, and what they gave
    pub io_settings: crate::io::IoSettings,
    pub io_status: crate::io::IoStatus,
    /// Apply was pressed: the run loop reopens the devices with these
    pub io_request: Option<crate::io::IoSettings>,
    /// the box the pointer rests on (for the hover card)
    hover: Option<hover::Hover>,
    /// (layout key, path of each cord) for the shown canvas
    routes: std::cell::RefCell<(u64, std::rc::Rc<Vec<Vec<(i32, i32)>>>)>,
    /// routed cords by what they depend on (their ends and the boxes near them): a cord is
    /// routed again only when one of those moved
    route_cache: std::cell::RefCell<HashMap<u64, Vec<(i32, i32)>>>,
}

/// Test hook: RPD_GUI_SCRIPT=<file> drives the editor from a list of commands
/// (`key ctrl+1`, `type osc~ 440`, `click x y`, `ctrlclick x y`, `dclick x y`,
/// `drag x0 y0 x1 y1`, `press x y` / `release x y`, `move x y`, `wait frames`,
/// `snap file.ppm`, `quit`), one per frame.
/// It calls the event handlers directly, so it runs under SDL_VIDEODRIVER=offscreen.
struct Script {
    lines: Vec<String>,
    pos: usize,
    wait: u32,
    /// when the last step ran (steps are one frame apart)
    last: Instant,
}

fn cvm(docs: &mut [DocFile], cur: usize) -> &mut CanvasD {
    let d = &mut docs[cur];
    canvas_at(&mut d.root, &d.view)
}

/// Lines of box text wrapped at `maxcols`, as (start, end) char ranges.
fn wrap(text: &[char], maxcols: usize) -> Vec<(usize, usize)> {
    let mut lines = vec![];
    let mut start = 0;
    let mut i = 0;
    let mut last_space = None;
    while i < text.len() {
        if text[i] == '\n' {
            lines.push((start, i));
            start = i + 1;
            last_space = None;
        } else {
            if text[i] == ' ' {
                last_space = Some(i);
            }
            if i - start >= maxcols {
                match last_space {
                    Some(s) if s > start => {
                        lines.push((start, s));
                        start = s + 1;
                    }
                    _ => {
                        lines.push((start, i));
                        start = i;
                    }
                }
                last_space = None;
            }
        }
        i += 1;
    }
    lines.push((start, text.len()));
    lines
}

/// IEM GUI class and its numeric arguments (NaN for symbols).
fn iem_args(b: &BoxD) -> Option<(String, Vec<f32>)> {
    if b.kind != Kind::Obj {
        return None;
    }
    let mut w = b.text.split_whitespace();
    let name = w.next()?.to_string();
    if !IEM.contains(&name.as_str()) {
        return None;
    }
    Some((name, w.map(|s| s.parse::<f32>().unwrap_or(f32::NAN)).collect()))
}

/// A subpatch's name for the top bar ("pd foo" -> "foo").
fn sub_label(b: &BoxD) -> String {
    let t = if b.kind == Kind::Sub { b.text.strip_prefix("pd").map(|t| t.trim()).unwrap_or(&b.text) } else { &b.text };
    if t.is_empty() { "(subpatch)".into() } else { t.to_string() }
}

fn arg(a: &[f32], i: usize, def: f32) -> f32 {
    match a.get(i) {
        Some(v) if v.is_finite() => *v,
        _ => def,
    }
}

/// Pd's IEM palette (iemgui_color_hex): what colour numbers 0..29 in old patches mean.
const IEM_PALETTE: [u32; 30] = [
    16579836, 10526880, 4210752, 16572640, 16572608, 16579784, 14220504, 14220540, 14476540, 16308476, 14737632, 8158332, 2105376, 16525352, 16559172, 15263784, 1370132, 2684148, 3952892, 16003312, 12369084, 6316128, 0, 9177096, 5779456, 7874580, 2641940, 17488, 5256, 5767248,
];

/// An IEM colour as saved in a patch, read the way Pd loads it (colfromatomload): "#rrggbb"
/// (Pd >= 0.48), a negative number (older Pd's 6-bit-per-channel RGB), or 0..29 (and up,
/// wrapping) from the palette.  0xRRGGBB.
pub fn iem_color(s: &str) -> Option<u32> {
    if let Some(h) = s.strip_prefix('#') {
        // like strtol: the leading hex digits
        let d: String = h.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        return Some(if d.is_empty() { 0 } else { u32::from_str_radix(&d[d.len().saturating_sub(8)..], 16).ok()? } & 0xffffff);
    }
    let n: i64 = s.parse::<f64>().ok()? as i64;
    Some(if n < 0 {
        let c = -1 - n;
        (((c & 0x3f000) << 6) | ((c & 0xfc0) << 4) | ((c & 0x3f) << 2)) as u32
    } else {
        IEM_PALETTE[(n % 30) as usize]
    })
}

/// A colour from a `color` message at run time (Pd's iemgui_compatible_colorarg): 0..
/// from the palette, a negative number as -1 - 0xRRGGBB, or "#rrggbb".
pub fn iem_msg_color(a: &Atom) -> Option<u32> {
    match a {
        Atom::F(f) => {
            let n = *f as i64;
            Some(if n >= 0 { IEM_PALETTE[(n % 30) as usize] } else { ((-1 - n) & 0xffffff) as u32 })
        }
        Atom::S(s) if s.starts_with('#') => iem_color(s),
        _ => None,
    }
}

/// A patch colour for the screen: its grey (luma), the editor being greyscale.
fn luma(v: u32) -> Color {
    let (r, g, b) = ((v >> 16) & 255, (v >> 8) & 255, v & 255);
    let y = ((r * 299 + g * 587 + b * 114) / 1000) as u8;
    rgb(y, y, y)
}

fn parse_color(s: &str) -> Option<Color> {
    iem_color(s).map(luma)
}

fn atom_width(b: &BoxD) -> i32 {
    let w = match b.params.first() {
        Some(TAtom::F(f)) => *f as i32,
        _ => 0,
    };
    if w > 0 {
        w
    } else {
        match b.kind {
            Kind::Float => 5,
            Kind::Symbol => 10,
            _ => 20,
        }
    }
}

fn param_name(b: &BoxD, i: usize) -> Option<String> {
    match b.params.get(i) {
        Some(TAtom::S(s)) if &**s != "-" && &**s != "empty" && !s.is_empty() => Some(s.to_string()),
        _ => None,
    }
}

impl Gui {
    pub fn new(e: &mut Engine, patches: &[PathBuf]) -> Result<Gui, String> {
        *CONSOLE.lock().unwrap_or_else(|p| p.into_inner()) = Some(vec![]);
        let sdl = sdl2::init()?;
        let video = sdl.video()?;
        let hidpi = Self::load_hidpi(&video);
        #[allow(unused_mut)]
        let mut window = video.window("rpd", 900, 650).resizable().allow_highdpi().position_centered().build().map_err(|e| e.to_string())?;
        // the window / taskbar icon (macOS takes rpd.app's icon instead)
        #[cfg(not(target_os = "macos"))]
        {
            let mut px = include_bytes!("../../icon/rpd-64.rgba").to_vec();
            if let Ok(s) = sdl2::surface::Surface::from_data(&mut px, 64, 64, 64 * 4, sdl2::pixels::PixelFormatEnum::RGBA32) {
                window.set_icon(s);
            };
        }
        let frame_dt = refresh_interval(&window);
        // light up cords as messages pass
        e.w.cord_log = Some(vec![]);
        let canvas = window.into_canvas().build().map_err(|e| e.to_string())?;
        let tc = canvas.texture_creator();
        let (w, h) = canvas.output_size()?;
        let tex = tc.create_texture_streaming(PixelFormatEnum::ARGB8888, w, h).map_err(|e| e.to_string())?;
        let pump = sdl.event_pump()?;
        video.text_input().start();
        // by index (see CUR_*); a cursor the system can't make is None and leaves the last one
        let mut cursors: Vec<Option<Cursor>> = [SystemCursor::Arrow, SystemCursor::Hand, SystemCursor::Crosshair, SystemCursor::SizeAll, SystemCursor::SizeWE]
            .iter()
            .map(|c| Cursor::from_system(*c).ok())
            .collect();
        cursors.push(bitmap_cursor(|x, y| {
            // CUR_CIRCLE: a ring (Pd's "circle" over inlets and outlets)
            let d = (((x - 7.5) * (x - 7.5) + (y - 7.5) * (y - 7.5)) as f32).sqrt();
            (3.6..=5.6).contains(&d)
        }));
        cursors.push(bitmap_cursor(|x, y| {
            // CUR_X: an X (Pd's "X_cursor" over cords)
            ((x - y).abs() <= 0.8 || (x + y - 15.0).abs() <= 0.8) && (2.0..=13.0).contains(&x)
        }));
        // CUR_DIAG: resizing from a bottom-right corner ([term]'s grip)
        cursors.push(Cursor::from_system(SystemCursor::SizeNWSE).ok());
        // CUR_GHOST: a half-transparent arrow (Ctrl over a slider, which shows its own arrow)
        cursors.push(ghost_arrow());
        let font = Font::load(Self::conf_get("font").as_deref() == Some("dejavu"))?;
        let mut g = Gui {
            _sdl: sdl,
            video,
            canvas,
            tc,
            tex,
            pump,
            cursors,
            cursor_want: 0,
            cursor: 0,
            fb: Fb::new(w as i32, h as i32),
            font,
            docs: vec![],
            cur: 0,
            z: 1,
            edit: false,
            sel: vec![],
            sel_conn: None,
            te: None,
            drag: Drag::None,
            mouse: (0, 0),
            shift: false,
            prompt: None,
            help: false,
            help_tab: 0,
            console: vec![],
            err_seen: HashMap::new(),
            toast_hits: vec![],
            show_console: false,
            toasts: vec![],
            insp: false,
            insp_edit: None,
            minimap: true,
            scope: true,
            map_rect: (0, 0, 0, 0),
            map_xf: (0.0, 0.0, 0.0),
            last_draw: Instant::now() - FRAME,
            frame_dt,
            bang_seen: HashMap::new(),
            slider_seen: HashMap::new(),
            msg_flash: HashMap::new(),
            atom_type: None,
            prev_grab: None,
            drawn_canvas: std::ptr::null(),
            autopatch: None,
            insert_into: None,
            terms: HashMap::new(),
            term_px: Self::conf_get("termfont").and_then(|v| v.parse().ok()).filter(|v: &f32| (6.0..=40.0).contains(v)).unwrap_or(term::TERM_PX),
            term_started: Default::default(),
            term_focus: None,
            term_hovered: None,
            split_term: None,
            piece_focus: None,
            piece_press: None,
            piece_hovered: None,
            piece_grip: None,
            piece_url: None,
            piece_vp: None,
            piece_vp_want: None,
            split_piece: None,
            split_frac: Self::conf_get("splitfrac").and_then(|v| v.parse().ok()).filter(|f: &f32| (0.1..=0.9).contains(f)).unwrap_or(0.5),
            insert_hover: None,
            clipboard: String::new(),
            text_clip: String::new(),
            t0: Instant::now(),
            waited: vec![],
            clicks: 0,
            gem: Default::default(),
            thumbs: HashMap::new(),
            thumb_seq: 0,
            gem_dock: false,
            ctrl_slider: None,
            cursor_hidden: false,
            tdock: None,
            cal: Default::default(),
            battery: None,
            bat_polled: None,
            bat_warned: 0,
            info_x: None,
            dock_px: None,
            dock_seq: 0,
            dock_btn: false,
            split: Self::conf_get("split").as_deref() == Some("on"),
            split_right: false,
            other_view: vec![],
            shown: vec![],
            untitled_n: 0,
            title: String::new(),
            quit: false,
            prof: std::env::var_os("RPD_GUI_PROFILE").map(|_| (Duration::ZERO, 0)),
            prof_parts: [Duration::ZERO; 3],
            dirty: true,
            sig: 0,
            crumbs: vec![],
            doc_chips: vec![],
            tree_scroll: 0,
            tab_rows: 0,
            tree_h: 0,
            close_x: None,
            vu_x: None,
            dsp_x: None,
            gauges_x: None,
            gauge_ends: [0; 3],
            shot: None,
            rec: None,
            rec_done: Default::default(),
            cord_snap: None,
            popup: None,
            ctl: ctlmon::CtlMon::new(),
            cord_hover: None,
            hidpi,
            snap_on: Self::conf_get("snap").as_deref() != Some("off"),
            previews_on: Self::conf_get("previews").as_deref() != Some("off"),
            flashes_on: Self::conf_get("flashes").as_deref() != Some("off"),
            hints_on: Self::conf_get("hints").as_deref() != Some("off"),
            examples_on: Self::conf_get("examples").as_deref() != Some("off"),
            iem_bg: None,
            hist: false,
            hist_tags: vec![],
            hist_pend: false,
            doc_pending: vec![],
            insp_size: (0, 0),
            gop: None,
            inner_draw: false,
            gauges: gauges::Gauges::default(),
            routing: true,
            pieces: false,
            pcs: Default::default(),
            fresh: false,
            bar: true,
            grid: false,
            snap_anchor: None,
            flashes: HashMap::new(),
            files: browser::Browser::default(),
            follow: None,
            placed_at_mouse: false,
            io: iopanel::IoPanel::default(),
            io_settings: crate::io::IoSettings::default(),
            io_status: crate::io::IoStatus::default(),
            io_request: None,
            hover: None,
            routes: std::cell::RefCell::new((0, std::rc::Rc::new(vec![]))),
            route_cache: std::cell::RefCell::new(HashMap::new()),
            script: std::env::var("RPD_GUI_SCRIPT").ok().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Script {
                lines: t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect(),
                pos: 0,
                wait: 0,
                last: Instant::now(),
            }),
        };
        // high-DPI scale from the start
        g.apply_size();
        e.w.scope_on = g.scope;
        g.font.warm(1);
        for p in patches {
            g.open(e, p);
        }
        if g.docs.is_empty() {
            g.new_doc(e);
        }
        Ok(g)
    }

    // ------------------------------------------------------------ documents

    fn open(&mut self, e: &mut Engine, p: &Path) {
        let p = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
        match doc::open(e, &p) {
            Ok(root) => {
                let hist = load_history(&p, &root);
                self.docs.push(DocFile { path: p, root, view: vec![], dirty: false, untitled: false, hist, told: String::new() });
                self.switch(self.docs.len() - 1);
            }
            Err(err) => e.w.error(&err),
        }
    }

    fn new_doc(&mut self, e: &mut Engine) {
        self.untitled_n += 1;
        let path = std::env::current_dir().unwrap_or_default().join(format!("Untitled-{}.pd", self.untitled_n));
        self.new_doc_at(e, path);
    }

    /// A new, empty patch to be saved as `path`.
    fn new_doc_at(&mut self, e: &mut Engine, path: PathBuf) {
        let mut root = CanvasD::new_root();
        start_root(e, &mut root, &path);
        instantiate(e, &mut root, 0);
        let mut text = String::new();
        save_canvas(&root, &mut text);
        let hist = history::History::new(text);
        self.docs.push(DocFile { path, root, view: vec![], dirty: false, untitled: true, hist, told: String::new() });
        self.switch(self.docs.len() - 1);
        self.edit = true;
    }

    fn switch(&mut self, i: usize) {
        self.cur = i;
        self.reset_view_state();
    }

    fn reset_view_state(&mut self) {
        if self.in_abstraction() {
            self.edit = false;
        }
        self.sel.clear();
        self.sel_conn = None;
        self.te = None;
        self.drag = Drag::None;
        self.atom_type = None;
        self.autopatch = None;
    }

    fn save(&mut self, e: &mut Engine, path: Option<PathBuf>) {
        self.hist_check();
        let d = &mut self.docs[self.cur];
        if let Some(p) = path {
            let ec = d.root.ec;
            e.canvases[ec].dir = p.parent().map(|x| x.to_path_buf()).unwrap_or_default();
            e.rename_canvas(ec, p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
            d.path = p;
            d.untitled = false;
        }
        let (w, h) = (self.fb.w, self.fb.h);
        if d.root.header.len() >= 4 {
            d.root.header[2] = TAtom::F(w as f32);
            d.root.header[3] = TAtom::F(h as f32);
        }
        collect_state(e, &mut d.root);
        let mut text = String::new();
        save_canvas(&d.root, &mut text);
        match std::fs::write(&d.path, &text) {
            Ok(()) => {
                d.dirty = false;
                // the head is what's on disk now (with fresh savestate records and window size)
                // (user edits were committed before; this only adds savestate records/window size)
                let h = d.hist.head;
                d.hist.nodes[h].text = text;
                d.hist.saved = Some(d.hist.head);
                let hp = history::History::path_for(&d.path);
                if let Err(err) = d.hist.write(&hp) {
                    e.w.error(&format!("{}: {}", hp.display(), err));
                }
                e.w.post(&format!("saved to: {}", d.path.display()));
            }
            Err(err) => e.w.error(&format!("{}: {}", d.path.display(), err)),
        }
    }

    /// Ask about unsaved changes.  true = go ahead (saved or discarded).
    fn confirm_discard(&mut self, e: &mut Engine, which: &[usize]) -> bool {
        let dirty: Vec<usize> = which.iter().copied().filter(|&i| self.docs[i].dirty).collect();
        if dirty.is_empty() {
            return true;
        }
        let names: Vec<String> = dirty.iter().map(|&i| self.doc_name(i)).collect();
        let buttons = [
            ButtonData { flags: MessageBoxButtonFlag::RETURNKEY_DEFAULT, button_id: 0, text: "Save" },
            ButtonData { flags: MessageBoxButtonFlag::NOTHING, button_id: 1, text: "Discard" },
            ButtonData { flags: MessageBoxButtonFlag::ESCAPEKEY_DEFAULT, button_id: 2, text: "Cancel" },
        ];
        let msg = format!("Unsaved changes in {}.", names.join(", "));
        let r = messagebox::show_message_box(MessageBoxFlag::WARNING, &buttons, "rpd", &msg, self.canvas.window(), None);
        match r {
            Ok(ClickedButton::CustomButton(b)) if b.button_id == 0 => {
                let keep = self.cur;
                for i in dirty {
                    self.cur = i;
                    self.save(e, None);
                }
                self.cur = keep;
                true
            }
            Ok(ClickedButton::CustomButton(b)) if b.button_id == 1 => true,
            Err(_) => true,
            _ => false,
        }
    }

    fn close_doc(&mut self, e: &mut Engine) {
        if !self.confirm_discard(e, &[self.cur]) {
            return;
        }
        if self.docs.len() == 1 {
            self.quit = true;
            return;
        }
        let d = self.docs.remove(self.cur);
        e.remove_canvas(d.root.ec);
        self.switch(self.cur.min(self.docs.len() - 1));
    }

    fn try_quit(&mut self, e: &mut Engine) {
        let all: Vec<usize> = (0..self.docs.len()).collect();
        if self.confirm_discard(e, &all) {
            self.quit = true;
        }
    }

    fn doc_name(&self, i: usize) -> String {
        self.docs[i].path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
    }

    /// Does this box get a Gem viewer (v) box?
    fn viewable(b: &BoxD) -> bool {
        b.kind == Kind::Obj && b.inst.main.is_some() && crate::gem::objs::has_viewer(&b.class())
    }

    /// The Gem object whose v box is at patch point `p`.
    fn viewer_hit(&self, e: &Engine, p: (i32, i32)) -> Option<usize> {
        let c = self.cv();
        (0..c.boxes.len()).rev().find_map(|i| {
            let b = &c.boxes[i];
            if !Self::viewable(b) {
                return None;
            }
            let g = self.geo(c, i, e)?;
            let x = g.x + g.w + VGAP;
            (p.0 >= x && p.0 < x + VBOX && p.1 >= g.y && p.1 < g.y + VBOX).then_some(b.inst.main?)
        })
    }

    fn touched(&mut self, e: &mut Engine) {
        let d = &mut self.docs[self.cur];
        d.dirty = true;
        let view = d.view.clone();
        refresh_up(e, &mut d.root, &view);
    }

    // ------------------------------------------------------------ geometry

    fn con_h(&self) -> i32 {
        if self.show_console {
            CON_LINES * LH + 8
        } else {
            0
        }
    }

    /// Move the selection by a pointer movement of (dx, dy).  With the grid on, the anchor box
    /// lands on grid points and the others keep their places relative to it.
    /// Boxes never sit on top of each other: if one of `moved` overlaps another box (or comes
    /// closer than a few pixels), the group moves together, keeping its layout, to the nearest
    /// place where none does (on the grid's steps).
    fn unoverlap(&mut self, e: &Engine, moved: &[usize]) {
        const GAP: i32 = 4;
        let c = self.cv();
        let rect = |i: usize| self.geo(c, i, e).map(|g| (g.x, g.y, g.x + g.w, g.y + g.h));
        let mine: Vec<(i32, i32, i32, i32)> = moved.iter().filter(|&&i| i < c.boxes.len()).filter_map(|&i| rect(i)).collect();
        let others: Vec<(i32, i32, i32, i32)> = (0..c.boxes.len()).filter(|i| !moved.contains(i)).filter_map(rect).collect();
        let hit = |d: (i32, i32)| mine.iter().any(|m| others.iter().any(|o| m.0 + d.0 < o.2 + GAP && o.0 < m.2 + d.0 + GAP && m.1 + d.1 < o.3 + GAP && o.1 < m.3 + d.1 + GAP));
        if mine.is_empty() || !hit((0, 0)) {
            return;
        }
        // the nearest free offset, up to 60 grid steps away
        let mut cands: Vec<(i32, i32)> = (-60..=60).flat_map(|x| (-60..=60).map(move |y| (x, y))).filter(|&d| d != (0, 0)).collect();
        cands.sort_by_key(|&(x, y)| (x * x + y * y, y.abs(), x));
        let Some((dx, dy)) = cands.into_iter().map(|(x, y)| (x * GRID, y * GRID)).find(|&d| !hit(d)) else { return };
        let c = cvm(&mut self.docs, self.cur);
        for &i in moved {
            if let Some(b) = c.boxes.get_mut(i) {
                b.x += dx;
                b.y += dy;
            }
        }
        self.docs[self.cur].dirty = true;
    }

    fn move_sel(&mut self, dx: i32, dy: i32) {
        let (dx, dy) = match (self.grid, self.snap_anchor) {
            (true, Some((a, raw))) if a < self.cv().boxes.len() => {
                let raw = (raw.0 + dx, raw.1 + dy);
                self.snap_anchor = Some((a, raw));
                let b = &self.cv().boxes[a];
                (snap(raw.0) - b.x, snap(raw.1) - b.y)
            }
            _ => (dx, dy),
        };
        if dx == 0 && dy == 0 {
            return;
        }
        let sel = self.sel.clone();
        let c = cvm(&mut self.docs, self.cur);
        for i in sel {
            if let Some(b) = c.boxes.get_mut(i) {
                b.x += dx;
                b.y += dy;
            }
        }
        self.docs[self.cur].dirty = true;
    }

    /// Where the canvas starts: below the top bar, or at the top when it is hidden.
    fn top(&self) -> i32 {
        self.bar_h() + if self.bar { self.tree_h } else { 0 }
    }

    /// The top bar's own height (without the open-patches row below it).
    fn bar_h(&self) -> i32 {
        if self.bar { BAR_H } else { 0 }
    }

    /// The bar's hide / show triangle in the window's top-left corner: its size, and the
    /// (square) click area around it.
    const TRI: i32 = 10;
    const TRI_HIT: i32 = 14;

    fn draw_bar_toggle(&mut self) {
        // a right-angled triangle filling the corner, the same with the bar shown or hidden
        for row in 0..Self::TRI {
            self.fb.fill(0, row, Self::TRI - row, 1, DIM);
        }
    }

    fn on_bar_toggle(&self, m: (i32, i32)) -> bool {
        m.0 < Self::TRI_HIT && m.1 < Self::TRI_HIT
    }

    fn to_patch(&self, m: (i32, i32)) -> (i32, i32) {
        let d = &self.docs[self.cur];
        let mut c = &d.root;
        for &i in &d.view {
            c = c.boxes[i].sub.as_deref().unwrap();
        }
        ((m.0 - self.left()).div_euclid(self.z) + c.scroll.0, (m.1 - self.top()).div_euclid(self.z) + c.scroll.1)
    }

    /// Screen x where the canvas starts (right of the inspector when it is open).
    /// The canvas area's left edge (the sidebar's right edge).
    fn base_left(&self) -> i32 {
        if self.files.open {
            browser::SIDE_W
        } else {
            0
        }
    }

    /// Split view: where the panes meet.
    fn mid(&self) -> i32 {
        let b = self.base_left();
        let w = self.area_right() - b;
        b + ((w as f32 * self.split_frac) as i32).clamp(80.min(w / 2), (w - 80).max(w / 2))
    }

    /// On the split view's divider (a few pixels either side)?
    fn on_split_bar(&self, m: (i32, i32)) -> bool {
        self.split && (m.0 - self.mid()).abs() <= 3 && m.1 >= self.top() && m.1 < self.fb.h - self.con_h()
    }

    /// Width of the docked Gem pane at the right (0 when there's none).
    fn dock_w(&self) -> i32 {
        if self.gem_dock || self.tdock.is_some() {
            ((self.fb.w - self.base_left()) * 2 / 5).max(160)
        } else {
            0
        }
    }

    /// The right edge of the patch area (left of the dock pane).
    fn area_right(&self) -> i32 {
        self.fb.w - self.dock_w()
    }

    /// The dock pane: (x, y, w, h), header included.
    fn dock_rect(&self) -> (i32, i32, i32, i32) {
        let top = self.top();
        let h = self.fb.h - top - self.con_h();
        // the text dock takes the lower half when both are there
        let h = if self.tdock.is_some() { h / 2 } else { h };
        (self.area_right(), top, self.dock_w(), h)
    }

    /// Where the docked frame is drawn: the pane below its header.
    fn dock_img(&self) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = self.dock_rect();
        let hh = LH + 6;
        (x + 1, y + hh, (w - 1).max(1), (h - hh).max(1))
    }

    /// The header's "window" button (undock), as (x, y, w, h).
    fn dock_button(&self) -> (i32, i32, i32, i32) {
        let (x, y, w, _) = self.dock_rect();
        let bw = 6 * CW + 8;
        (x + w - bw - 4, y + 2, bw, LH + 2)
    }

    fn in_rect(m: (i32, i32), r: (i32, i32, i32, i32)) -> bool {
        m.0 >= r.0 && m.0 < r.0 + r.2 && m.1 >= r.1 && m.1 < r.1 + r.3
    }

    /// Patch-window point -> docked frame pixel.
    fn dock_px_at(&self, m: (i32, i32)) -> (i32, i32) {
        let (x, y, ..) = self.dock_img();
        ((m.0 - x) * self.fb.s, (m.1 - y) * self.fb.s)
    }

    /// The docked Gem pane: a header (fps, "window" to undock) and the latest frame.
    fn draw_dock(&mut self, e: &Engine) {
        let (x, y, w, h) = self.dock_rect();
        self.fb.set_clip(x, y, w, h);
        self.fb.fill(x, y, w, h, BG);
        self.fb.fill(x, y, 1, h, BAR_LINE);
        let fps = e.w.gem.real_fps;
        let title = if fps > 0.0 { format!("GEM  {:.0} fps", fps) } else { "GEM".to_string() };
        self.font.text(&mut self.fb, x + 8, y + 3, &title, DIM, 1);
        let b = self.dock_button();
        self.fb.rect(b.0, b.1, b.2, b.3, DIM, 1);
        self.font.text(&mut self.fb, b.0 + 4, b.1 + 1, "window", FG, 1);
        let (ix, iy, iw, ih) = self.dock_img();
        match &self.dock_px {
            Some((pw, ph, px)) => {
                let px = px.clone();
                let (pw, ph) = (*pw, *ph);
                self.fb.blit(ix, iy, iw, ih, &px, pw, ph);
            }
            None => {
                let t = "waiting for a frame (gemwin 1)";
                let tw = t.chars().count() as i32 * CW;
                self.font.text(&mut self.fb, ix + (iw - tw) / 2, iy + ih / 2, t, DIM, 1);
            }
        }
        self.fb.no_clip();
    }

    /// Mouse in the dock pane: the button undocks, the frame feeds [gemmouse].  true if taken.
    fn dock_mouse(&mut self, e: &mut Engine, m: (i32, i32), what: u8) -> bool {
        if !self.gem_dock {
            return false;
        }
        let inside = Self::in_rect(m, self.dock_rect());
        if !inside && !(self.dock_btn && what != 0) {
            return false;
        }
        let (px, py) = self.dock_px_at(m);
        match what {
            0 => {
                if Self::in_rect(m, self.dock_button()) {
                    e.w.gem.win.dock = false;
                    e.w.gem.win_changed();
                } else if Self::in_rect(m, self.dock_img()) {
                    self.dock_btn = true;
                    self.gem.push_input(crate::gem::Ev::Button(0, 1, px, py));
                }
            }
            1 => self.gem.push_input(crate::gem::Ev::Motion(px, py)),
            _ => {
                if self.dock_btn {
                    self.dock_btn = false;
                    self.gem.push_input(crate::gem::Ev::Button(0, 0, px, py));
                }
            }
        }
        self.dirty = true;
        true
    }

    /// The [gemwin] whose d (dock) box is at patch point `p`.
    fn dock_hit(&self, e: &Engine, p: (i32, i32)) -> bool {
        let c = self.cv();
        (0..c.boxes.len()).any(|i| {
            let b = &c.boxes[i];
            if b.kind != Kind::Obj || b.class() != "gemwin" {
                return false;
            }
            let Some(g) = self.geo(c, i, e) else { return false };
            let x = g.x + g.w + VGAP;
            p.0 >= x && p.0 < x + VBOX && p.1 >= g.y && p.1 < g.y + VBOX
        })
    }

    /// The left edge of the pane being worked in.
    fn left(&self) -> i32 {
        if self.split && self.split_right {
            self.mid()
        } else {
            self.base_left()
        }
    }

    /// The right edge of the pane being worked in.
    fn pane_right(&self) -> i32 {
        if self.split && !self.split_right {
            self.mid()
        } else {
            self.area_right()
        }
    }

    fn in_canvas(&self, m: (i32, i32)) -> bool {
        m.1 >= self.top() && m.1 < self.fb.h - self.con_h() && m.0 >= self.left() && m.0 < self.pane_right() && !self.in_minimap(m)
    }

    /// In the split view's other pane (the one not being worked in)?
    fn in_other_pane(&self, m: (i32, i32)) -> bool {
        if !self.split || m.1 < self.top() || m.1 >= self.fb.h - self.con_h() || self.in_minimap(m) {
            return false;
        }
        if self.split_right {
            m.0 >= self.base_left() && m.0 < self.mid()
        } else {
            m.0 >= self.mid() && m.0 < self.area_right()
        }
    }

    fn view_ok(&self, v: &[usize]) -> bool {
        let mut c = &self.docs[self.cur].root;
        for &i in v {
            match c.boxes.get(i).and_then(|b| b.sub.as_deref()) {
                Some(s) => c = s,
                None => return false,
            }
        }
        true
    }

    pub(super) fn toggle_split(&mut self) {
        self.split = !self.split;
        Self::conf_set("split", if self.split { "on" } else { "off" });
        if self.split {
            // a subpatch being shown goes right, the main patch left
            self.split_right = !self.docs[self.cur].view.is_empty();
            self.other_view = vec![];
        } else if self.split_right {
            self.split_right = false;
        }
        self.dirty = true;
    }

    /// Work in the other pane: its view becomes the document's.
    fn swap_pane(&mut self, e: &mut Engine) {
        if self.te.is_some() {
            self.finish_edit(e);
        }
        let d = &mut self.docs[self.cur];
        std::mem::swap(&mut d.view, &mut self.other_view);
        self.split_right = !self.split_right;
        self.sel.clear();
        self.sel_conn = None;
        self.drag = Drag::None;
        self.hover = None;
    }

    /// After input: a subpatch opened from the main patch's pane shows in the right pane;
    /// views that no longer exist (deleted, another document) fall back to the main patch.
    fn split_fixup(&mut self) {
        if !self.split {
            return;
        }
        if !self.view_ok(&self.other_view.clone()) {
            self.other_view = vec![];
        }
        if !self.split_right && !self.docs[self.cur].view.is_empty() {
            self.other_view = vec![];
            self.split_right = true;
        }
        // back up to the main patch from the right pane: it moves left, the right pane empties
        if self.split_right && self.docs[self.cur].view.is_empty() {
            self.other_view = vec![];
            self.split_right = false;
        }
    }

    /// The pane not being worked in, drawn as it stands.
    fn draw_other_pane(&mut self, e: &Engine) {
        let (x0, x1) = if self.split_right { (self.base_left(), self.mid()) } else { (self.mid(), self.area_right()) };
        let (top, h) = (self.top(), self.fb.h - self.top() - self.con_h());
        self.fb.set_clip(x0, top, x1 - x0, h);
        if let (false, Some(id)) = (self.split_right, self.split_term) {
            self.fb.no_clip();
            self.draw_term_pane(id, x0, x1);
            self.fb.fill(self.mid(), top, 1, h, BAR_LINE);
            return;
        }
        if let (false, Some(id)) = (self.split_right, self.split_piece.filter(|&id| e.obj_ref(id).is_some())) {
            self.fb.no_clip();
            self.draw_piece_pane(e, id, x0, x1);
            self.fb.fill(self.mid(), top, 1, h, BAR_LINE);
            return;
        }
        if !self.split_right && self.other_view.is_empty() {
            let t = "open a subpatch to show it here";
            let tw = t.chars().count() as i32 * CW;
            self.font.text(&mut self.fb, x0 + ((x1 - x0) - tw) / 2, top + h / 2, t, DIM, 1);
        } else {
            // draw it as if it were the pane being worked in, with nothing selected
            let sel = std::mem::take(&mut self.sel);
            let sel_conn = self.sel_conn.take();
            let te = self.te.take();
            let grab = self.atom_type.take();
            let drag = std::mem::replace(&mut self.drag, Drag::None);
            let hover = self.hover.take();
            std::mem::swap(&mut self.docs[self.cur].view, &mut self.other_view);
            self.split_right = !self.split_right;
            self.draw_canvas(e);
            self.split_right = !self.split_right;
            std::mem::swap(&mut self.docs[self.cur].view, &mut self.other_view);
            self.sel = sel;
            self.sel_conn = sel_conn;
            self.te = te;
            self.atom_type = grab;
            self.drag = drag;
            self.hover = hover;
        }
        self.fb.no_clip();
        self.fb.fill_alpha(x0, top, x1 - x0, h, BG, 0.25);
        self.fb.fill(self.mid(), top, 1, h, BAR_LINE);
    }

    fn cv(&self) -> &CanvasD {
        let d = &self.docs[self.cur];
        let mut c = &d.root;
        for &i in &d.view {
            c = c.boxes[i].sub.as_deref().unwrap();
        }
        c
    }

    /// Box geometry in patch coordinates (None for boxes that aren't drawn).
    fn geo(&self, c: &CanvasD, i: usize, e: &Engine) -> Option<Geo> {
        let b = &c.boxes[i];
        let mut need_in = b.inst.ins.len();
        let mut need_out = b.inst.outs.len();
        if !b.inst.ok {
            for &(a, o, bb, ii) in &c.conns {
                if a == i {
                    need_out = need_out.max(o + 1);
                }
                if bb == i {
                    need_in = need_in.max(ii + 1);
                }
            }
        }
        let (w, h) = match b.kind {
            _ if b.gop().is_some() => {
                let gp = b.gop().unwrap();
                (gp.w, gp.h)
            }
            Kind::Array | Kind::Raw => return None,
            Kind::Obj if self.te.as_ref().map(|t| t.idx != i).unwrap_or(true) && afile::of(e, b).is_some() => afile::size(afile::of(e, b).unwrap()),
            Kind::Obj if self.te.as_ref().map(|t| t.idx != i).unwrap_or(true) && self.piece_size(e, b, i).is_some() => self.piece_size(e, b, i).unwrap(),
            // a [term] shown in the split pane is an ordinary object box in the patch
            Kind::Obj if self.te.as_ref().map(|t| t.idx != i).unwrap_or(true) && term::is_term(b) && b.inst.ok && !self.term_in_pane(b) => term::size(b, self.term_px),
            Kind::Float | Kind::Symbol | Kind::List => (atom_width(b) * CW + 4, LH + 3),
            Kind::Sub if !b.text.starts_with("pd") => {
                let co = b.sub.as_ref().and_then(|s| s.coords());
                match co {
                    Some(k) if k[4] > 0.0 && k[5] > 0.0 => (k[4] as i32, k[5] as i32),
                    _ => (200, 140),
                }
            }
            _ => {
                if let Some((name, a)) = iem_args(b) {
                    let s = arg(&a, 0, 19.0) as i32;
                    match name.as_str() {
                        "bng" | "tgl" | "knob" => (s, s),
                        "nbx" => {
                            let hh = arg(&a, 1, 14.0) as i32;
                            (arg(&a, 0, 5.0) as i32 * CW + hh / 2 + 4, hh)
                        }
                        "hsl" => (arg(&a, 0, 128.0) as i32, arg(&a, 1, 17.0) as i32),
                        "vsl" => (arg(&a, 0, 17.0) as i32, arg(&a, 1, 128.0) as i32),
                        "hradio" | "hdl" => (s * arg(&a, 3, 8.0).max(1.0) as i32, s),
                        "vradio" | "vdl" => (s, s * arg(&a, 3, 8.0).max(1.0) as i32),
                        "vu" => (arg(&a, 0, 19.0) as i32, arg(&a, 1, 160.0) as i32),
                        _ => (arg(&a, 1, 100.0) as i32, arg(&a, 2, 60.0) as i32),
                    }
                } else {
                    let text: Vec<char> = match &self.te {
                        Some(t) if t.idx == i => t.text.clone(),
                        _ => b.text.chars().collect(),
                    };
                    let maxc = b.width.unwrap_or(60).max(1) as usize;
                    let lines = wrap(&text, maxc);
                    let cols = match b.width {
                        Some(w) => w,
                        None => lines.iter().map(|l| (l.1 - l.0) as i32).max().unwrap_or(0).max(if b.kind == Kind::Text { 1 } else { 3 }),
                    };
                    (cols * CW + 4, lines.len() as i32 * LH + 3)
                }
            }
        };
        let _ = e;
        Some(Geo { x: b.x, y: b.y, w: w.max(8), h: h.max(8), nin: need_in, nout: need_out })
    }

    /// The inlet a cord dragged from (`src`, `outlet`) to `p` would snap to: on the box
    /// under the pointer the inlet nearest in x, else the nearest inlet within SNAP_R.
    /// Inlets that would refuse it (a signal outlet into a control inlet) and cords that
    /// exist already don't count.
    fn snap_inlet(&self, e: &Engine, src: usize, outlet: usize, p: (i32, i32)) -> Option<(usize, usize)> {
        let c = self.cv();
        let sig = c.boxes.get(src).and_then(|b| b.inst.outs.get(outlet)).map(|&(id, o)| e.is_sig_out(id, o)).unwrap_or(false);
        let ok = |d: usize, k: usize| {
            if d == src || c.conns.contains(&(src, outlet, d, k)) {
                return false;
            }
            match c.boxes.get(d).and_then(|b| b.inst.ins.get(k)) {
                Some(&(id, i)) => !sig || e.is_sig_in(id, i),
                None => false,
            }
        };
        if let Some(d) = self.hit_box(c, p, e) {
            if let Some(g) = self.geo(c, d, e) {
                if let Some(k) = (0..g.nin).filter(|&k| ok(d, k)).min_by_key(|&k| (g.io_x(k, g.nin) + IOW / 2 - p.0).abs()) {
                    return Some((d, k));
                }
            }
        }
        let mut best: Option<(i64, usize, usize)> = None;
        for d in 0..c.boxes.len() {
            let Some(g) = self.geo(c, d, e) else { continue };
            for k in 0..g.nin {
                let (dx, dy) = ((g.io_x(k, g.nin) + IOW / 2 - p.0) as i64, (g.y - p.1) as i64);
                let d2 = dx * dx + dy * dy;
                if d2 <= (SNAP_R * SNAP_R) as i64 && best.map_or(true, |b| d2 < b.0) && ok(d, k) {
                    best = Some((d2, d, k));
                }
            }
        }
        best.map(|b| (b.1, b.2))
    }

    fn hit_box(&self, c: &CanvasD, p: (i32, i32), e: &Engine) -> Option<usize> {
        (0..c.boxes.len()).rev().find(|&i| self.geo(c, i, e).map(|g| g.contains(p)).unwrap_or(false))
    }

    fn hit_outlet(&self, c: &CanvasD, p: (i32, i32), e: &Engine) -> Option<(usize, usize)> {
        // a generous grab zone: the box's bottom OUT_UP pixels plus OUT_BELOW under it, and
        // OUT_SIDE either side of the outlet
        const OUT_UP: i32 = 7;
        const OUT_BELOW: i32 = 4;
        const OUT_SIDE: i32 = 4;
        let zone = |g: &Geo| p.0 >= g.x - OUT_SIDE && p.0 < g.x + g.w + OUT_SIDE && p.1 >= g.y + g.h - OUT_UP.min(g.h / 2 + 1) && p.1 < g.y + g.h + OUT_BELOW;
        for i in (0..c.boxes.len()).rev() {
            let Some(g) = self.geo(c, i, e) else { continue };
            let inside = g.contains(p);
            if !inside && !zone(&g) {
                continue;
            }
            if g.nout == 0 || !zone(&g) {
                if inside {
                    return None;
                }
                continue;
            }
            let k = (0..g.nout).min_by_key(|&k| (g.io_x(k, g.nout) + IOW / 2 - p.0).abs())?;
            if (g.io_x(k, g.nout) + IOW / 2 - p.0).abs() <= IOW / 2 + OUT_SIDE {
                return Some((i, k));
            }
            if inside {
                return None;
            }
        }
        None
    }

    /// The inlet under `p` (on a box's top edge, a few pixels either way), for the cursor.
    fn hit_inlet(&self, c: &CanvasD, p: (i32, i32), e: &Engine) -> Option<(usize, usize)> {
        const IN_DOWN: i32 = 4;
        const IN_ABOVE: i32 = 2;
        const IN_SIDE: i32 = 2;
        for i in (0..c.boxes.len()).rev() {
            let Some(g) = self.geo(c, i, e) else { continue };
            if g.nin == 0 || p.0 < g.x - IN_SIDE || p.0 >= g.x + g.w + IN_SIDE || p.1 < g.y - IN_ABOVE || p.1 >= g.y + IN_DOWN.min(g.h / 2) {
                if g.contains(p) {
                    return None;
                }
                continue;
            }
            let k = (0..g.nin).min_by_key(|&k| (g.io_x(k, g.nin) + IOW / 2 - p.0).abs())?;
            if (g.io_x(k, g.nin) + IOW / 2 - p.0).abs() <= IOW / 2 + IN_SIDE {
                return Some((i, k));
            }
            if g.contains(p) {
                return None;
            }
        }
        None
    }

    fn cord_pts(&self, c: &CanvasD, cn: Conn, e: &Engine) -> Option<((i32, i32), (i32, i32))> {
        let ga = self.geo(c, cn.0, e)?;
        let gb = self.geo(c, cn.2, e)?;
        let a = (ga.io_x(cn.1, ga.nout) + IOW / 2, ga.y + ga.h);
        let b = (gb.io_x(cn.3, gb.nin) + IOW / 2, gb.y);
        Some((a, b))
    }

    fn hit_conn(&self, c: &CanvasD, p: (i32, i32), e: &Engine) -> Option<usize> {
        let paths = self.cord_paths(c, e);
        for (k, path) in paths.iter().enumerate() {
            for w in path.windows(2) {
                let (a, b) = (w[0], w[1]);
                let (ax, ay, bx, by) = (a.0 as f32, a.1 as f32, b.0 as f32, b.1 as f32);
                let (px, py) = (p.0 as f32, p.1 as f32);
                let (dx, dy) = (bx - ax, by - ay);
                let l2 = dx * dx + dy * dy;
                let t = if l2 > 0.0 { (((px - ax) * dx + (py - ay) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                let d = ((ax + t * dx - px).powi(2) + (ay + t * dy - py).powi(2)).sqrt();
                if d <= 5.0 {
                    return Some(k);
                }
            }
        }
        None
    }

    /// The path of every cord of `c` (patch coordinates), routed around boxes when routing
    /// is on.  Cached until the layout changes.
    fn cord_paths(&self, c: &CanvasD, e: &Engine) -> std::rc::Rc<Vec<Vec<(i32, i32)>>> {
        use std::hash::{Hash, Hasher};
        let geos: Vec<Option<Geo>> = (0..c.boxes.len()).map(|i| self.geo(c, i, e)).collect();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        c.ec.hash(&mut h);
        self.routing.hash(&mut h);
        self.bar.hash(&mut h);
        c.conns.hash(&mut h);
        for g in &geos {
            g.as_ref().map(|g| (g.x, g.y, g.w, g.h, g.nin, g.nout)).hash(&mut h);
        }
        let key = h.finish();
        if self.routes.borrow().0 == key {
            return self.routes.borrow().1.clone();
        }
        // stray boxes (no cords: comments, a box about to be patched in) aren't obstacles
        let mut wired = vec![false; geos.len()];
        for cn in &c.conns {
            for i in [cn.0, cn.2] {
                if let Some(w) = wired.get_mut(i) {
                    *w = true;
                }
            }
        }
        let rects: Vec<Option<route::Rect>> = geos.iter().zip(&wired).map(|(g, &w)| g.as_ref().filter(|_| w).map(|g| (g.x, g.y, g.x + g.w, g.y + g.h))).collect();
        // boxes by grid cell, to find the ones near a cord quickly
        const CELL: i32 = 200;
        let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, r) in rects.iter().enumerate() {
            if let Some(r) = r {
                for cx in r.0.div_euclid(CELL)..=r.2.div_euclid(CELL) {
                    for cy in r.1.div_euclid(CELL)..=r.3.div_euclid(CELL) {
                        grid.entry((cx, cy)).or_default().push(i);
                    }
                }
            }
        }
        // each cord: its ends, its own boxes and the other boxes near it, plus a key over them
        struct Job {
            a: (i32, i32),
            b: (i32, i32),
            obstacles: Vec<route::Rect>,
            own: Vec<route::Rect>,
            key: u64,
        }
        let jobs: Vec<Option<Job>> = c
            .conns
            .iter()
            .map(|&cn| {
                let (Some(Some(ga)), Some(Some(gb))) = (geos.get(cn.0), geos.get(cn.2)) else { return None };
                let a = (ga.io_x(cn.1, ga.nout) + IOW / 2, ga.y + ga.h);
                let b = (gb.io_x(cn.3, gb.nin) + IOW / 2, gb.y);
                if !self.routing {
                    return Some(Job { a, b, obstacles: vec![], own: vec![], key: 0 });
                }
                // (route() looks no further than 200 px past the cord's ends)
                let span = (a.0.min(b.0) - 220, a.1.min(b.1) - 220, a.0.max(b.0) + 220, a.1.max(b.1) + 220);
                let mut ids: Vec<usize> = vec![];
                for cx in span.0.div_euclid(CELL)..=span.2.div_euclid(CELL) {
                    for cy in span.1.div_euclid(CELL)..=span.3.div_euclid(CELL) {
                        if let Some(v) = grid.get(&(cx, cy)) {
                            ids.extend(v.iter().copied());
                        }
                    }
                }
                ids.sort_unstable();
                ids.dedup();
                let obstacles: Vec<route::Rect> = ids
                    .into_iter()
                    .filter(|&i| i != cn.0 && i != cn.2)
                    .filter_map(|i| rects[i])
                    .filter(|r| r.2 > span.0 && r.0 < span.2 && r.3 > span.1 && r.1 < span.3)
                    .collect();
                let own: Vec<route::Rect> = [cn.0, cn.2].iter().filter_map(|&i| rects.get(i).copied().flatten()).collect();
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (a, b, &obstacles, &own).hash(&mut h);
                Some(Job { a, b, obstacles, own, key: h.finish() })
            })
            .collect();
        let mut cache = self.route_cache.borrow_mut();
        // the cords not routed before (or whose surroundings changed), routed on all cores
        let todo: Vec<usize> = (0..jobs.len()).filter(|&k| jobs[k].as_ref().is_some_and(|j| self.routing && !cache.contains_key(&j.key))).collect();
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(16);
        let fresh: Vec<(u64, Vec<(i32, i32)>)> = if todo.len() < 8 || threads < 2 {
            todo.iter().map(|&k| { let j = jobs[k].as_ref().unwrap(); (j.key, route::route(j.a, j.b, &j.obstacles, &j.own)) }).collect()
        } else {
            // dealt out in turn: neighbouring cords (often all hard or all easy) spread out
            std::thread::scope(|sc| {
                let hs: Vec<_> = (0..threads)
                    .map(|n| {
                        let (jobs, todo) = (&jobs, &todo);
                        sc.spawn(move || todo.iter().skip(n).step_by(threads).map(|&k| { let j = jobs[k].as_ref().unwrap(); (j.key, route::route(j.a, j.b, &j.obstacles, &j.own)) }).collect::<Vec<_>>())
                    })
                    .collect();
                hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
            })
        };
        cache.extend(fresh);
        let paths: Vec<Vec<(i32, i32)>> = jobs
            .iter()
            .map(|j| match j {
                None => vec![],
                Some(j) if !self.routing => vec![j.a, j.b],
                Some(j) => cache.get(&j.key).cloned().unwrap_or_else(|| vec![j.a, j.b]),
            })
            .collect();
        // keep only what this patch uses now, so the cache doesn't grow while boxes move
        let used: std::collections::HashSet<u64> = jobs.iter().flatten().map(|j| j.key).collect();
        if cache.len() > 4 * used.len() + 64 {
            cache.retain(|k, _| used.contains(k));
        }
        drop(cache);
        let mut paths = paths;
        if self.routing {
            // parallel runs side by side, not on top of each other
            let src: Vec<(usize, usize)> = c.conns.iter().map(|cn| (cn.0, cn.1)).collect();
            route::separate(&mut paths, &src);
        }
        let paths = std::rc::Rc::new(paths);
        *self.routes.borrow_mut() = (key, paths.clone());
        paths
    }

    fn is_sig_conn(c: &CanvasD, cn: Conn, e: &Engine) -> bool {
        c.boxes.get(cn.0).and_then(|b| b.inst.outs.get(cn.1)).map(|&(id, k)| e.obj_ref(id).is_some() && e.is_sig_out(id, k)).unwrap_or(false)
    }

    // ------------------------------------------------------------ main loop hook

    /// Sleep until input arrives or `max` passes (called without the engine lock).
    pub fn wait_input(&mut self, max: Duration) {
        if let Some(ev) = self.pump.wait_event_timeout(max.as_millis().max(1) as u32) {
            self.waited.push(ev);
        }
    }

    /// Handle events and redraw when due.  false once the user has quit.
    pub fn frame(&mut self, e: &mut Engine) -> bool {
        // `pd open` / `pd menunew` / `pd audio-properties` from the patch
        for (p, new) in std::mem::take(&mut e.w.gui_open) {
            if new {
                self.new_doc_at(e, p);
            } else {
                self.open(e, &p);
            }
        }
        if e.w.gui_request.take().as_deref() == Some("io") && !self.io.open {
            self.io_toggle();
        }
        self.tdock_poll(e);
        self.clock_poll();
        let mut evs: Vec<Event> = std::mem::take(&mut self.waited);
        evs.extend(self.pump.poll_iter());
        evs.retain(|ev| !self.gem.take_event(ev));
        let dock_size = self.gem_dock.then(|| {
            let (_, _, w, h) = self.dock_img();
            (w * self.fb.s, h * self.fb.s)
        });
        self.gem.sync(&self.video, &mut e.w.gem, dock_size);
        let docked = self.gem.docked();
        if docked != self.gem_dock {
            self.gem_dock = docked;
            self.dock_px = None;
            self.dirty = true;
        }
        if let Some(f) = self.gem.dock_frame(&mut self.dock_seq) {
            self.dock_px = Some(f);
            self.dirty = true;
        }
        if let Some(t) = self.gem.thumbs(&mut self.thumb_seq) {
            self.thumbs = t;
            self.dirty = true;
        }
        if let Some(log) = &mut e.w.cord_log {
            if !log.is_empty() {
                let now = Instant::now();
                for k in log.drain(..) {
                    if self.flashes_on {
                        self.flashes.insert(k, now);
                    }
                }
            }
        }
        self.flashes.retain(|_, t| t.elapsed() < FLASH);
        if self.ctl.on {
            self.ctl_poll(e);
        }
        if self.files.open || e.w.preview.is_some() {
            self.browser_poll(e);
        }
        if self.term_poll(e) {
            self.dirty = true;
        }
        if self.pcs_poll() {
            self.dirty = true;
        }
        if self.piece_poll(e) {
            self.dirty = true;
        }
        if self.piece_ports(e) {
            self.dirty = true;
        }
        if !evs.is_empty() || self.io.poll() {
            self.dirty = true;
        }
        for ev in evs {
            self.event(e, ev);
            if self.quit {
                return self.exit(e);
            }
        }
        self.split_fixup();
        if e.w.quit {
            return self.exit(e);
        }
        let mut fresh = vec![];
        if let Some(v) = CONSOLE.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            fresh.append(v);
        }
        if !fresh.is_empty() {
            let now = Instant::now();
            let skip = fresh.len().saturating_sub(TOAST_MAX);
            self.toasts.extend(fresh.iter().skip(skip).map(|l| (l.0.clone(), now, l.1)));
            for (l, src) in &fresh {
                if let (Some(id), true) = (src, l.starts_with("error")) {
                    self.err_seen.insert(*id, now);
                }
            }
            let n = self.toasts.len();
            if n > TOAST_MAX {
                self.toasts.drain(..n - TOAST_MAX);
            }
            self.console.append(&mut fresh);
        }
        self.toasts.retain(|t| t.1.elapsed() < TOAST_LIFE);
        self.err_seen.retain(|_, t| t.elapsed() < ERR_FLASH);
        if self.console.len() > 1000 {
            self.console.drain(..self.console.len() - 1000);
        }
        if self.script.is_some() {
            self.run_script(e);
            self.hist_pend = true;
            if self.quit {
                return self.exit(e);
            }
        }
        if std::mem::take(&mut self.hist_pend) {
            self.hist_check();
        }
        if crate::doctap::active() {
            self.doc_sync(e);
        }
        if self.gauges.update() {
            self.dirty = true;
        }
        if self.last_draw.elapsed() >= self.frame_dt {
            let sig = self.signature(e);
            if !self.dirty && sig == self.sig && self.shot.is_none() {
                self.capture_frame(e);
                return true;
            }
            self.dirty = false;
            self.sig = sig;
            self.last_draw = Instant::now();
            self.draw(e);
            self.capture_frame(e);
            if let Some((t, n)) = &mut self.prof {
                *t += self.last_draw.elapsed();
                *n += 1;
            }
        }
        true
    }

/// Animation clock: moving things (scope, meters, flashes, playheads) redraw at most at
    /// ANIM_FPS; input still redraws at once.
    fn anim_tick(&self) -> u128 {
        self.t0.elapsed().as_millis() / (1000 / ANIM_FPS)
    }

        /// A hash of what the current view shows that can change without input:
    /// GUI values, arrays, DSP state, console, flashes.
    fn signature(&self, e: &Engine) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        e.w.dsp_on.hash(&mut h);
        (self.bar, self.grid, self.routing, self.term_px.to_bits()).hash(&mut h);
        if let Some(r) = &self.rec {
            (r.elapsed_ms() / 200).hash(&mut h);
        }
        if self.mouse.1 < self.top() {
            self.mouse.hash(&mut h);
        }
        if matches!(self.drag, Drag::File { .. }) || self.popup.is_some() {
            self.mouse.hash(&mut h);
        }
        if self.files.open {
            (self.files.busy(), self.in_browser(self.mouse), self.files.tab).hash(&mut h);
            self.files.search_state().hash(&mut h);
            if self.in_browser(self.mouse) {
                self.mouse.hash(&mut h);
            }
        }
        // a playing preview moves its progress bar
        if e.w.preview.is_some() || self.files.busy() {
            self.anim_tick().hash(&mut h);
        }
        // the box with the keys and what's typed into it
        self.atom_type.hash(&mut h);
        // glowing cords fade frame by frame
        if !self.flashes.is_empty() {
            self.anim_tick().hash(&mut h);
        }
        // the pieces manager: hover and a running install
        if self.pieces {
            (self.mouse, self.pcs_signature()).hash(&mut h);
        }
        // piece views ([browser~]) show new frames
        self.piece_serials(e).hash(&mut h);
        // a playing afile~ moves its playhead
        if self.cv().boxes.iter().any(|b| afile::of(e, b).map(|a| a.on || a.loading.is_some()).unwrap_or(false)) {
            self.anim_tick().hash(&mut h);
        }
        if e.w.out_peak.iter().any(|&p| p > 1e-4) {
            // the top bar's VU is moving
            self.anim_tick().hash(&mut h);
        }
        if self.scope && e.w.dsp_on {
            // the scope moves while DSP runs
            self.anim_tick().hash(&mut h);
        }
        if self.ctl.on {
            self.ctl_sig(e).hash(&mut h);
        }
        if self.cv().boxes.iter().any(|b| matches!(b.kind, Kind::Obj | Kind::Sub) && (!b.inst.ok || b.text.trim().is_empty())) {
            // broken boxes' dashes march
            (self.t0.elapsed().as_millis() / MARCH_MS).hash(&mut h);
        }
        self.console.len().hash(&mut h);
        self.tdock_hash(&mut h);
        self.clock_sig().hash(&mut h);
        self.ctrl_slider.hash(&mut h);
        if !self.err_seen.is_empty() {
            self.anim_tick().hash(&mut h);
        }
        self.hover_ready().hash(&mut h);
        self.cord_hover_sig(e).hash(&mut h);
        if self.io.open {
            (self.io_status.underruns(), self.io_status.period_frames(), self.io.is_scanning()).hash(&mut h);
        }
        // popups that are fading (or just expired) need a frame each
        self.toasts.len().hash(&mut h);
        if !self.show_console && self.toasts.iter().any(|t| t.1.elapsed() > TOAST_LIFE - TOAST_FADE) {
            self.anim_tick().hash(&mut h);
        }
        let now = Instant::now();
        let flashing = self.msg_flash.values().any(|t| now - *t < Duration::from_millis(250))
            || self.bang_seen.values().any(|(_, t)| now - *t < Duration::from_millis(1100))
            || self.slider_seen.values().any(|(_, t)| now - *t < SLIDER_SHOW + SLIDER_FADE + Duration::from_millis(50));
        if flashing {
            self.anim_tick().hash(&mut h);
        }
        // scalars changed ([set], [append], ...)
        e.w.ds.gen.hash(&mut h);
        let c = self.cv();
        for b in &c.boxes {
            if let Some(v) = b.inst.main.and_then(|id| e.obj_ref(id)).and_then(|o| o.gui_value()) {
                for a in v {
                    match a {
                        Atom::F(f) => f.to_bits().hash(&mut h),
                        Atom::S(s) => s.hash(&mut h),
                        Atom::P(_) => 0u8.hash(&mut h),
                    }
                }
            }
            if let Some(sub) = &b.sub {
                for ab in &sub.boxes {
                    if let Some(arr) = &ab.inst.array {
                        let a = arr.borrow();
                        let stride = (a.len() / 2000).max(1);
                        a.len().hash(&mut h);
                        for x in a.iter().step_by(stride) {
                            x.to_bits().hash(&mut h);
                        }
                    }
                }
            }
        }
        h.finish()
    }

    fn run_script(&mut self, e: &mut Engine) {
        let Some(sc) = &mut self.script else { return };
        if sc.last.elapsed() < FRAME {
            return;
        }
        sc.last = Instant::now();
        if sc.wait > 0 {
            sc.wait -= 1;
            return;
        }
        self.dirty = true;
        let Some(line) = sc.lines.get(sc.pos).cloned() else {
            self.quit = true;
            return;
        };
        sc.pos += 1;
        let (cmd, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        let n: Vec<i32> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        let at = |k: usize| n.get(k).copied().unwrap_or(0);
        match cmd {
            "key" => {
                let mut m = Mod::NOMOD;
                let mut name = rest;
                for (pre, bit) in [("ctrl+", Mod::LCTRLMOD), ("shift+", Mod::LSHIFTMOD)] {
                    if let Some(r) = name.strip_prefix(pre) {
                        m |= bit;
                        name = r;
                    }
                    if let Some(r) = name.strip_prefix(pre) {
                        m |= bit;
                        name = r;
                    }
                }
                match Keycode::from_name(name) {
                    Some(k) => self.key(e, k, m),
                    None => e.w.error(&format!("script: unknown key {}", name)),
                }
                self.shift = false;
            }
            "type" => self.text_input(e, rest),
            // which pointer cursor is showing (0 arrow, 1 hand, 2 crosshair, 3 move, 4 left-right)
            "cursor" => eprintln!("cursor {}", self.cursor_want),
            // `sdl ctrl+1`: push the events a real keypress makes (KeyDown + TextInput)
            // through SDL's queue with the modifier held; `sdlmods` releases it
            "sdl" => {
                let ctrl = rest.starts_with("ctrl+");
                let name = rest.trim_start_matches("ctrl+");
                // SAFETY: plain SDL state call on the thread that owns SDL
                unsafe { sdl2::sys::SDL_SetModState(if ctrl { sdl2::sys::SDL_Keymod::KMOD_LCTRL } else { sdl2::sys::SDL_Keymod::KMOD_NONE }) };
                if let (Some(k), Ok(ev)) = (Keycode::from_name(name), self._sdl.event()) {
                    let _ = &ev;
                    let keymod = if ctrl { Mod::LCTRLMOD } else { Mod::NOMOD };
                    let wid = self.canvas.window().id();
                    let _ = ev.push_event(Event::KeyDown { timestamp: 0, window_id: wid, keycode: Some(k), scancode: None, keymod, repeat: false });
                    // the sdl2 crate can't push text events, so build the raw one
                    // SAFETY: zeroed SDL_Event union filled in as an SDL_TextInputEvent
                    unsafe {
                        let mut raw: sdl2::sys::SDL_Event = std::mem::zeroed();
                        raw.text.type_ = sdl2::sys::SDL_EventType::SDL_TEXTINPUT as u32;
                        raw.text.windowID = wid;
                        for (i, b) in name.bytes().take(31).enumerate() {
                            raw.text.text[i] = b as std::os::raw::c_char;
                        }
                        if sdl2::sys::SDL_PushEvent(&mut raw) < 0 {
                            e.w.error("script: SDL_PushEvent failed");
                        }
                    }
                }
            }
            "sdlmods" => unsafe { sdl2::sys::SDL_SetModState(sdl2::sys::SDL_Keymod::KMOD_NONE) },
            // `ctrl on|off`: hold Ctrl (for hover effects)
            "ctrl" => {
                let m = if rest.trim() == "on" { sdl2::sys::SDL_Keymod::KMOD_LCTRL } else { sdl2::sys::SDL_Keymod::KMOD_NONE };
                unsafe { sdl2::sys::SDL_SetModState(m) };
                self.update_ctrl_slider(e);
            }
            "click" | "ctrlclick" | "dclick" | "shiftclick" => {
                let p = (at(0), at(1));
                self.motion(e, p);
                self.shift = cmd == "shiftclick";
                self.down(e, p, if cmd == "dclick" { 2 } else { 1 }, cmd == "ctrlclick");
                self.up(e, p);
                self.shift = false;
            }
            "drag" | "ctrldrag" => {
                let (a, b) = ((at(0), at(1)), (at(2), at(3)));
                self.motion(e, a);
                self.down(e, a, 1, cmd == "ctrldrag");
                self.motion(e, ((a.0 + b.0) / 2, (a.1 + b.1) / 2));
                self.motion(e, b);
                self.up(e, b);
            }
            "move" => self.motion(e, (at(0), at(1))),
            // through event() like real input (emove / eclick / erclick x y, etype text, ekey name)
            // a file dropped on the window
            "drop" => {
                let wid = self.canvas.window().id();
                self.event(e, Event::DropFile { timestamp: 0, window_id: wid, filename: rest.trim().to_string() });
            }
            // a left-button drag through event(): edrag x0 y0 x1 y1
            "edrag" => {
                let wid = self.canvas.window().id();
                let ms = sdl2::mouse::MouseState::from_sdl_state(0);
                let (a, b) = ((at(0), at(1)), (at(2), at(3)));
                self.event(e, Event::MouseMotion { timestamp: 0, window_id: wid, which: 0, mousestate: ms, x: a.0, y: a.1, xrel: 0, yrel: 0 });
                self.event(e, Event::MouseButtonDown { timestamp: 0, window_id: wid, which: 0, mouse_btn: MouseButton::Left, clicks: 1, x: a.0, y: a.1 });
                for k in 1..=4 {
                    let (x, y) = (a.0 + (b.0 - a.0) * k / 4, a.1 + (b.1 - a.1) * k / 4);
                    self.event(e, Event::MouseMotion { timestamp: 0, window_id: wid, which: 0, mousestate: ms, x, y, xrel: 0, yrel: 0 });
                }
                self.event(e, Event::MouseButtonUp { timestamp: 0, window_id: wid, which: 0, mouse_btn: MouseButton::Left, clicks: 1, x: b.0, y: b.1 });
            }
            "ewheel" => {
                let wid = self.canvas.window().id();
                self.event(e, Event::MouseWheel { timestamp: 0, window_id: wid, which: 0, x: 0, y: at(0), direction: sdl2::mouse::MouseWheelDirection::Normal, precise_x: 0.0, precise_y: at(0) as f32, mouse_x: self.mouse.0, mouse_y: self.mouse.1 });
            }
            "emove" | "eclick" | "erclick" | "etype" | "ekey" => {
                let wid = self.canvas.window().id();
                let k = self.pointer_scale();
                let (x, y) = ((at(0) as f32 / k) as i32, (at(1) as f32 / k) as i32);
                let mv = Event::MouseMotion { timestamp: 0, window_id: wid, which: 0, mousestate: sdl2::mouse::MouseState::from_sdl_state(0), x, y, xrel: 0, yrel: 0 };
                match cmd {
                    "emove" => self.event(e, mv),
                    "eclick" | "erclick" => {
                        let b = if cmd == "erclick" { MouseButton::Right } else { MouseButton::Left };
                        self.event(e, mv);
                        self.event(e, Event::MouseButtonDown { timestamp: 0, window_id: wid, which: 0, mouse_btn: b, clicks: 1, x, y });
                        self.event(e, Event::MouseButtonUp { timestamp: 0, window_id: wid, which: 0, mouse_btn: b, clicks: 1, x, y });
                    }
                    "etype" => self.event(e, Event::TextInput { timestamp: 0, window_id: wid, text: rest.to_string() }),
                    _ => match Keycode::from_name(rest.trim()) {
                        Some(k) => self.event(e, Event::KeyDown { timestamp: 0, window_id: wid, keycode: Some(k), scancode: None, keymod: Mod::NOMOD, repeat: false }),
                        None => e.w.error(&format!("script: unknown key {}", rest)),
                    },
                }
            }
            // `press x y` ... `release x y`: a drag spread over several steps (snap mid-drag)
            "press" => {
                let p = (at(0), at(1));
                self.motion(e, p);
                self.down(e, p, 1, false);
            }
            "release" => self.up(e, (at(0), at(1))),
            // `size W H`: resize the window (the SizeChanged event does the rest)
            "size" => {
                let _ = self.canvas.window_mut().set_size(at(0).max(100) as u32, at(1).max(100) as u32);
            }
            "rclick" => self.right_click(e, (at(0), at(1))),
            "shift" => self.shift = rest.trim() == "on",
            "wait" => {
                if let Some(sc) = &mut self.script {
                    sc.wait = at(0).max(0) as u32;
                }
            }
            "snap" => {
                self.draw(e);
                let mut out = format!("P6 {} {} 255\n", self.fb.pw, self.fb.ph).into_bytes();
                for p in &self.fb.px {
                    out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
                }
                if let Err(err) = std::fs::write(rest.trim(), out) {
                    e.w.error(&format!("snap: {}", err));
                }
            }
            "quit" => self.quit = true,
            _ => e.w.error(&format!("script: unknown command {}", cmd)),
        }
    }

    // ------------------------------------------------------------ events

    fn event(&mut self, e: &mut Engine, mut ev: Event) {
        // the pointer in logical pixels (the window reports points or pixels)
        if let Event::MouseMotion { x, y, .. } | Event::MouseButtonDown { x, y, .. } | Event::MouseButtonUp { x, y, .. } = &mut ev {
            let k = self.pointer_scale();
            *x = (*x as f32 * k) as i32;
            *y = (*y as f32 * k) as i32;
        }
        if self.piece_event(e, &ev) {
            self.dirty = true;
            return;
        }
        match ev {
            Event::Quit { .. } => self.try_quit(e),
            // a patch dropped on the window (on macOS also Finder's "Open With rpd")
            Event::DropFile { filename, .. } => {
                let p = PathBuf::from(&filename);
                let ext = p.extension().and_then(|x| x.to_str()).map(|x| x.to_lowercase()).unwrap_or_default();
                if ext == "rpdp" || ext == "zip" {
                    // a piece, or a zip of pieces / abstractions: the pieces manager installs it
                    self.pcs_install(vec![p]);
                } else if ext == "pd" {
                    match self.docs.iter().position(|d| d.path == p) {
                        Some(i) => self.switch(i),
                        None => self.open(e, &p),
                    }
                } else {
                    e.w.error(&format!("{}: not a patch (.pd) or piece (.rpdp / .zip)", filename));
                }
            }
            Event::Window { win_event: WindowEvent::Moved(..), .. } => {
                self.frame_dt = refresh_interval(self.canvas.window());
            }
            Event::Window { win_event: WindowEvent::SizeChanged(..), .. } | Event::Window { win_event: WindowEvent::Resized(..), .. } => {
                self.apply_size();
            }
            Event::MouseMotion { x, y, .. } => self.motion(e, (x, y)),
            Event::MouseButtonDown { mouse_btn, x, y, clicks, .. } => {
                let km = sdl2::keyboard::Mod::from_bits_truncate(self.mod_state());
                let ctrl = km.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD | Mod::LGUIMOD | Mod::RGUIMOD);
                self.shift = km.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
                match mouse_btn {
                    MouseButton::Left => self.down(e, (x, y), clicks, ctrl),
                    MouseButton::Middle => self.drag = Drag::Pan { last: (x, y) },
                    MouseButton::Right => self.right_click(e, (x, y)),
                    _ => {}
                }
            }
            Event::MouseButtonUp { mouse_btn, x, y, .. } => {
                if matches!(mouse_btn, MouseButton::Left | MouseButton::Middle) {
                    self.up(e, (x, y));
                }
                self.hist_pend = true;
            }
            Event::MouseWheel { x, y, .. } if self.tab_rows > 0 && self.mouse.1 >= self.bar_h() && self.mouse.1 < self.top() => {
                self.tree_scroll += (x - y) * 40;
            }
            Event::MouseWheel { y, .. } if self.pcs_in(self.mouse) => self.pcs_wheel(-y),
            Event::MouseWheel { y, .. } if self.in_io(self.mouse) => self.io.wheel(-y),
            Event::MouseWheel { y, .. } if self.in_tdock(self.mouse) => self.tdock_wheel(-y),
            Event::MouseWheel { y, .. } if self.cal.open && Self::in_rect(self.mouse, self.cal.rect) => self.cal_wheel(-y),
            Event::MouseWheel { y, .. } if self.in_history(self.mouse) => self.history_wheel(-y),
            Event::MouseWheel { y, .. } if self.in_browser(self.mouse) => self.browser_wheel(-y),
            Event::MouseWheel { y, .. } if self.term_under(e, self.mouse).is_some() => {
                let id = self.term_under(e, self.mouse).unwrap();
                self.term_wheel(id, -y);
            }
            Event::MouseWheel { x, y, .. } => {
                let km = Mod::from_bits_truncate(self.mod_state());
                let (dx, dy) = if km.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD) { (-y, 0) } else { (x, -y) };
                let c = cvm(&mut self.docs, self.cur);
                c.scroll.0 += dx * 30;
                c.scroll.1 += dy * 30;
            }
            Event::TextInput { text, .. } => {
                // SDL also delivers the character of a Ctrl shortcut (Ctrl+1 types "1"):
                // drop text typed with Ctrl held, unless Alt is too (AltGr layouts)
                let km = Mod::from_bits_truncate(self.mod_state());
                let ctrl = km.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD | Mod::LGUIMOD | Mod::RGUIMOD);
                let alt = km.intersects(Mod::LALTMOD | Mod::RALTMOD | Mod::MODEMOD);
                if !ctrl || alt {
                    self.text_input(e, &text);
                }
            }
            Event::KeyDown { keycode: Some(Keycode::LCtrl | Keycode::RCtrl), .. } | Event::KeyUp { keycode: Some(Keycode::LCtrl | Keycode::RCtrl), .. } => {
                self.update_ctrl_slider(e);
            }
            Event::KeyDown { keycode: Some(k), keymod, .. } => {
                self.key(e, k, keymod);
                self.hist_pend = true;
            }
            _ => {}
        }
    }

    /// Ctrl held over a [hsl] / [vsl]: the pointer becomes an arrow drawn at the slider's
    /// mark (left of a vertical slider, above a horizontal one).  The arrow stays on that
    /// slider until Ctrl is released; the pointer is faded to half opacity while over it.
    fn update_ctrl_slider(&mut self, e: &Engine) {
        let km = Mod::from_bits_truncate(self.mod_state());
        let ctrl = km.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD | Mod::LGUIMOD | Mod::RGUIMOD);
        let mut over = None;
        if ctrl && self.in_canvas(self.mouse) {
            let p = self.to_patch(self.mouse);
            let c = self.cv();
            if let Some(i) = self.hit_box(c, p, e) {
                let b = &c.boxes[i];
                if iem_args(b).is_some_and(|(n, _)| n == "hsl" || n == "vsl") {
                    over = b.inst.main;
                }
            }
        }
        let want = if !ctrl { None } else { self.ctrl_slider.or(over) };
        let hide = want.is_some() && (over == want || matches!(self.drag, Drag::Value { .. }));
        if want != self.ctrl_slider {
            self.ctrl_slider = want;
            self.dirty = true;
        }
        if hide != self.cursor_hidden {
            // over the slider the pointer fades to half opacity (the arrow at the mark leads)
            self.cursor_hidden = hide;
            self.set_cursor(CUR_ARROW);
        }
    }

    /// The object of the error line / popup at window point `m`.
    fn error_at(&self, m: (i32, i32)) -> Option<ObjId> {
        if self.show_console {
            let ch = self.con_h();
            let h = self.fb.h;
            if m.1 >= h - ch + 4 {
                let k = ((m.1 - (h - ch + 4)) / LH) as usize;
                let first = self.console.len().saturating_sub(CON_LINES as usize);
                let (l, src) = self.console.get(first + k)?;
                return src.filter(|_| l.starts_with("error"));
            }
            return None;
        }
        self.toast_hits.iter().find(|(r, _)| Self::in_rect(m, *r)).map(|x| x.1)
    }

    /// Show object `id`: open its patch and subpatch, scroll it into view, select it.
    pub(super) fn reveal_obj(&mut self, e: &mut Engine, id: ObjId) {
        let mut found = None;
        for (d, doc) in self.docs.iter().enumerate() {
            let mut path = vec![];
            if let Some(i) = find_obj(&doc.root, id, &mut path) {
                found = Some((d, path, i));
                break;
            }
        }
        let Some((d, path, i)) = found else {
            self.toasts.push(("that object is gone".into(), Instant::now(), None));
            return;
        };
        if d != self.cur {
            self.switch(d);
        }
        self.finish_edit(e);
        self.docs[d].view = path;
        self.reset_view_state();
        self.sel = vec![i];
        self.err_seen.insert(id, Instant::now());
        // scroll so the box is in the middle, unless it is in view already
        let Some(g) = self.geo(self.cv(), i, e) else { return };
        let vw = (self.pane_right() - self.left()) / self.z;
        let vh = (self.fb.h - self.top() - self.con_h()) / self.z;
        let c = cvm(&mut self.docs, self.cur);
        let (sx, sy) = c.scroll;
        let inside = g.x >= sx && g.y >= sy && g.x + g.w <= sx + vw && g.y + g.h <= sy + vh;
        if !inside {
            c.scroll = (g.x + g.w / 2 - vw / 2, g.y + g.h / 2 - vh / 2);
        }
        self.dirty = true;
    }

    fn mod_state(&self) -> u16 {
        // SAFETY: plain query of SDL's keyboard state
        unsafe { sdl2::sys::SDL_GetModState() as u16 }
    }

    fn set_cursor(&mut self, k: usize) {
        // the Ctrl slider arrow is showing: keep the faded pointer
        let k = if self.cursor_hidden { CUR_GHOST } else { k };
        self.cursor_want = k;
        if k != self.cursor {
            if let Some(Some(c)) = self.cursors.get(k) {
                c.set();
                self.cursor = k;
            }
        }
    }

    fn motion(&mut self, e: &mut Engine, m: (i32, i32)) {
        if self.dock_mouse(e, m, 1) {
            return;
        }
        self.mouse = m;
        self.update_ctrl_slider(e);
        if matches!(self.drag, Drag::None) && (!self.terms.is_empty() || self.term_focus.is_some() || self.split_term.is_some() || self.cv().boxes.iter().any(term::is_term)) {
            self.term_hover(e, m);
        }
        let p = self.to_patch(m);
        if let Some((doc, view, last)) = self.follow.clone() {
            if doc != self.cur || view != self.docs[self.cur].view || self.sel.is_empty() {
                self.follow = None;
            } else {
                let (dx, dy) = (p.0 - last.0, p.1 - last.1);
                if dx != 0 || dy != 0 {
                    self.move_sel(dx, dy);
                    self.follow = Some((doc, view, p));
                }
                return;
            }
        }
        if let Some((path, off)) = self.gop.clone() {
            if matches!(self.drag, Drag::Value { .. } | Drag::Draw { .. }) {
                let q = (p.0 + off.0, p.1 + off.1);
                let n = self.docs[self.cur].view.len();
                self.docs[self.cur].view.extend(path);
                self.drag_inner(e, q);
                self.docs[self.cur].view.truncate(n);
                return;
            }
        }
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Move { last, .. } => {
                let (dx, dy) = (p.0 - last.0, p.1 - last.1);
                if dx != 0 || dy != 0 {
                    self.move_sel(dx, dy);
                    self.insert_hover = if self.edit && self.sel.len() == 1 { self.insert_target(e, self.sel[0]) } else { None };
                    self.drag = Drag::Move { last: p };
                } else {
                    self.drag = Drag::Move { last };
                }
            }
            Drag::Rubber { a, .. } => self.drag = Drag::Rubber { a, b: p },
            Drag::SplitBar => {
                let b = self.base_left();
                let w = (self.area_right() - b).max(1);
                self.split_frac = ((m.0 - b) as f32 / w as f32).clamp(0.1, 0.9);
                self.drag = Drag::SplitBar;
            }
            Drag::TermResize { idx } => {
                self.term_resize_to(e, idx, p);
                self.drag = Drag::TermResize { idx };
            }
            Drag::ARange { idx, x0, moved, grab } => {
                let moved = moved || (p.0 - x0).abs() > 3;
                if moved {
                    self.afile_range_drag(e, idx, x0, p, grab);
                }
                self.drag = Drag::ARange { idx, x0, moved, grab };
            }
            Drag::TextSel { idx } => {
                if let Some(pos) = self.text_pos(e, idx, p) {
                    if let Some(t) = self.te.as_mut() {
                        t.cur = pos;
                    }
                }
                self.drag = Drag::TextSel { idx };
            }
            Drag::Connect { src, outlet, .. } => {
                self.cord_snap = if self.snap_on { self.snap_inlet(e, src, outlet, p) } else { None };
                self.drag = Drag::Connect { src, outlet, to: p };
            }
            d @ (Drag::Value { .. } | Drag::Draw { .. }) => {
                self.drag = d;
                self.drag_inner(e, p);
            }
            Drag::Map => {
                self.minimap_jump(m);
                self.drag = Drag::Map;
            }
            d @ Drag::File { .. } => self.drag = d,
            Drag::Pan { last } => {
                let z = self.z;
                let c = cvm(&mut self.docs, self.cur);
                c.scroll.0 -= (m.0 - last.0) / z;
                c.scroll.1 -= (m.1 - last.1) / z;
                self.drag = Drag::Pan { last: (last.0 + (m.0 - last.0) / z * z, last.1 + (m.1 - last.1) / z * z) };
            }
            Drag::None => {
                let over = self.in_canvas(m) && !self.in_panel(m) && !self.in_history(m) && !self.in_ctl(m);
                let hit = if over { self.hit_box(self.cv(), p, e) } else { None };
                self.track_hover(e, hit);
                let cord = if over && hit.is_none() { self.hit_conn(self.cv(), p, e) } else { None };
                self.track_cord_hover(e, cord);
                // hover cursor
                let c = self.cv();
                let k = if self.on_split_bar(m) {
                    // the split view's divider: a left-right arrow (it drags)
                    CUR_LR
                } else if !self.in_canvas(m) {
                    CUR_ARROW
                } else if self.edit {
                    // as in Pd: a circle over an outlet or inlet, an X over a cord
                    if self.term_at(e, p).is_some_and(|t| t.1) {
                        CUR_DIAG
                    } else if self.hit_outlet(c, p, e).is_some() || self.hit_inlet(c, p, e).is_some() {
                        CUR_CIRCLE
                    } else if cord.is_some() {
                        CUR_X
                    } else {
                        CUR_ARROW
                    }
                } else if self.hit_box(c, p, e).map(|i| c.boxes[i].kind != Kind::Text).unwrap_or(false) {
                    CUR_HAND
                } else {
                    CUR_ARROW
                };
                self.set_cursor(k);
            }
        }
    }

    /// Right-click: select the box under the mouse and show its properties.
    fn right_click(&mut self, e: &mut Engine, m: (i32, i32)) {
        if !self.in_canvas(m) || self.prompt.is_some() {
            return;
        }
        self.insp_commit(e);
        self.finish_edit(e);
        let p = self.to_patch(m);
        self.sel_conn = None;
        if self.edit && self.hit_box(self.cv(), p, e).is_none() {
            if let Some(k) = self.hit_conn(self.cv(), p, e) {
                // a cord: Insert object / Delete
                self.sel.clear();
                self.sel_conn = Some(k);
                self.popup_cord(k, m);
                return;
            }
        }
        match self.hit_box(self.cv(), p, e) {
            // a box: Properties / Open / Help, as in Pd
            Some(i) => {
                self.sel = vec![i];
                self.popup_open(e, i, m);
            }
            // the canvas: its properties
            None => {
                self.sel.clear();
                self.insp = true;
            }
        }
    }

    fn down(&mut self, e: &mut Engine, m: (i32, i32), clicks: u8, ctrl: bool) {
        // the pieces manager (the top bar stays usable: PCS+ closes it too)
        if self.pieces && m.1 >= self.top() {
            self.pcs_click(m);
            return;
        }
        if self.help {
            self.help_click(m);
            return;
        }
        if self.cal_click(m) {
            return;
        }
        // an error line in the console or an error popup: go to the object it came from
        if let Some(id) = self.error_at(m) {
            self.reveal_obj(e, id);
            return;
        }
        self.clicks = clicks;
        // a cord kept on the pointer (Shift): this click lets it go here
        if matches!(self.drag, Drag::Connect { .. }) {
            self.up(e, m);
            return;
        }
        // a terminal keeps the keys until a click outside it (a click on one gives it them)
        let under = self.term_under(e, m);
        if under.is_none() {
            self.term_focus = None;
        } else if self.term_focus != under && under.is_some_and(|id| self.terms.contains_key(&id)) {
            self.term_focus = under;
            self.piece_focus = None;
        }
        if self.popup.is_none() && self.tdock_down(e, m) {
            return;
        }
        if self.popup.is_none() && self.on_split_bar(m) {
            self.drag = Drag::SplitBar;
            return;
        }
        if let (true, false, Some(id)) = (self.split, self.split_right, self.split_term) {
            if self.popup.is_none() && self.in_other_pane(m) {
                let x1 = self.area_right();
                self.term_pane_click(id, m, x1);
                return;
            }
        }
        if self.popup.is_none() && self.in_canvas(m) && self.te.is_none() {
            let p = self.to_patch(m);
            if let Some((i, grip)) = self.term_at(e, p) {
                if !self.edit {
                    self.term_click(i);
                    return;
                }
                if grip {
                    self.sel = vec![i];
                    self.drag = Drag::TermResize { idx: i };
                    return;
                }
            }
        }
        if self.in_other_pane(m) && self.popup.is_none() && !(self.split_right == false && self.other_view.is_empty()) {
            self.swap_pane(e);
        }
        if self.popup.is_none() && self.dock_mouse(e, m, 0) {
            return;
        }
        if self.in_canvas(m) && self.popup.is_none() {
            if let Some(id) = self.tbox_hit(e, self.to_patch(m)) {
                self.tdock_open(e, id, true);
                return;
            }
        }
        if self.in_canvas(m) && self.popup.is_none() && self.dock_hit(e, self.to_patch(m)) {
            let gm = &mut e.w.gem;
            gm.win.dock = !gm.win.dock;
            gm.win_changed();
            self.dirty = true;
            return;
        }
        if self.in_canvas(m) && self.popup.is_none() {
            if let Some(id) = self.viewer_hit(e, self.to_patch(m)) {
                if !e.w.gem.viewers.remove(&id) {
                    e.w.gem.viewers.insert(id);
                }
                self.dirty = true;
                return;
            }
        }
        self.mouse = m;
        self.hover = None;
        if self.popup.is_some() {
            self.popup_click(e, m);
            return;
        }
        // a box following the mouse: this click puts it down (typing into it carries on)
        if self.follow.take().is_some() && self.in_canvas(m) {
            self.motion(e, m);
            return;
        }
        if self.on_bar_toggle(m) {
            self.bar = !self.bar;
            return;
        }
        if m.1 < self.top() {
            self.bar_click(e, m);
            return;
        }
        if self.io.open {
            if self.in_io(m) {
                self.io_click(m);
            }
            return;
        }
        if self.in_history(m) && self.prompt.is_none() {
            self.history_click(e, m);
            return;
        }
        if self.in_ctl(m) && self.prompt.is_none() {
            self.ctl_click(e, m);
            return;
        }
        if !self.in_browser(m) {
            self.files.typing = false;
        }
        if self.in_browser(m) && self.prompt.is_none() {
            self.insp_commit(e);
            self.browser_click(e, m);
            return;
        }
        if self.in_minimap(m) && self.prompt.is_none() {
            self.insp_commit(e);
            self.minimap_jump(m);
            self.drag = Drag::Map;
            return;
        }
        if self.in_panel(m) && self.prompt.is_none() && self.insp_click(e, m) {
            return;
        }
        self.insp_commit(e);
        if !self.in_canvas(m) || self.prompt.is_some() {
            return;
        }
        if self.help {
            self.help = false;
            return;
        }
        self.prev_grab = self.atom_type.take();
        let p = self.to_patch(m);
        // a click away keeps a new, still empty object box (Escape removes it)
        if let Some(t) = &mut self.te {
            t.fresh = false;
        }
        if !self.edit || ctrl {
            self.finish_edit(e);
            let hit = self.hit_box(self.cv(), p, e);
            if let Some(i) = hit {
                if self.cv().boxes[i].gop().is_some() {
                    self.gop_click(e, i, p);
                } else {
                    self.run_click(e, i, p);
                }
            } else if ctrl {
                // Ctrl+drag on empty canvas moves the view (as the middle button does)
                self.drag = Drag::Pan { last: m };
            }
            return;
        }
        let c = self.cv();
        if let Some((i, k)) = self.hit_outlet(c, p, e) {
            if self.te.as_ref().map(|t| t.idx != i).unwrap_or(false) {
                self.finish_edit(e);
            }
            self.drag = Drag::Connect { src: i, outlet: k, to: p };
            return;
        }
        if let Some(i) = self.hit_box(c, p, e) {
            if let Some(t) = &mut self.te {
                if t.idx == i {
                    let Some(pos) = self.text_pos(e, i, p) else { return };
                    let shift = self.shift;
                    let t = self.te.as_mut().unwrap();
                    match clicks {
                        // place the cursor (shift: extend the selection); dragging selects
                        1 => {
                            if !shift || t.anchor.is_none() {
                                t.anchor = if shift { Some(t.cur) } else { Some(pos) };
                            }
                            t.cur = pos;
                            self.drag = Drag::TextSel { idx: i };
                        }
                        2 => t.select_word(pos),
                        _ => {
                            t.anchor = Some(0);
                            t.cur = t.text.len();
                        }
                    }
                    return;
                }
                self.finish_edit(e);
                // indices may have shifted if an empty box was removed
                let Some(i2) = self.hit_box(self.cv(), p, e) else { return };
                return self.down_on_box(e, i2, p, clicks);
            }
            return self.down_on_box(e, i, p, clicks);
        }
        self.finish_edit(e);
        if let Some(k) = self.hit_conn(self.cv(), p, e) {
            self.sel.clear();
            self.sel_conn = Some(k);
            return;
        }
        if !self.shift {
            self.sel.clear();
        }
        self.sel_conn = None;
        self.drag = Drag::Rubber { a: p, b: p };
    }

    /// The text position under patch point `p` in box `i` (being edited).
    fn text_pos(&self, e: &Engine, i: usize, p: (i32, i32)) -> Option<usize> {
        let t = self.te.as_ref().filter(|t| t.idx == i)?;
        let g = self.geo(self.cv(), i, e)?;
        let maxc = self.cv().boxes[i].width.unwrap_or(60).max(1) as usize;
        let lines = wrap(&t.text, maxc);
        let top = g.y as f32 + g.h as f32 / 2.0 - lines.len().max(1) as f32 * LH as f32 / 2.0;
        let li = ((((p.1 as f32 - top) / LH as f32).floor().max(0.0)) as usize).min(lines.len().saturating_sub(1));
        let col = ((p.0 - g.x - 2 + CW / 2) / CW).max(0) as usize;
        let (s, e) = lines.get(li).copied().unwrap_or((0, 0));
        Some((s + col).min(e))
    }

    /// Does box `i` have text Pd edits in place (objects, messages, comments, subpatch
    /// boxes; not GUIs, graphs or rpd's own box views)?
    fn text_box(&self, e: &Engine, i: usize) -> bool {
        let Some(b) = self.cv().boxes.get(i) else { return false };
        match b.kind {
            Kind::Msg | Kind::Text => true,
            Kind::Sub => b.text.starts_with("pd") && b.gop().is_none(),
            Kind::Obj => iem_args(b).is_none() && afile::of(e, b).is_none() && self.piece_size(e, b, i).is_none() && !term::is_term(b) && b.gop().is_none(),
            _ => false,
        }
    }

    fn down_on_box(&mut self, e: &mut Engine, i: usize, p: (i32, i32), clicks: u8) {
        self.sel_conn = None;
        let kind = self.cv().boxes[i].kind;
        let editable = matches!(kind, Kind::Obj | Kind::Msg | Kind::Text) || (kind == Kind::Sub && self.cv().boxes[i].text.starts_with("pd"));
        if clicks >= 2 && editable {
            self.sel = vec![i];
            let text: Vec<char> = self.cv().boxes[i].text.chars().collect();
            self.te = Some(TextEdit::new(i, text, false));
            // the double click selects the chunk under the pointer
            if let Some(pos) = self.text_pos(e, i, p) {
                let t = self.te.as_mut().unwrap();
                t.select_word(pos);
            }
            return;
        }
        if self.shift {
            if let Some(k) = self.sel.iter().position(|&x| x == i) {
                self.sel.remove(k);
                return;
            }
            self.sel.push(i);
        } else if !self.sel.contains(&i) {
            self.sel = vec![i];
        }
        let b = &self.cv().boxes[i];
        self.snap_anchor = Some((i, (b.x, b.y)));
        self.drag = Drag::Move { last: p };
    }

    /// Continue a number/slider drag or array drawing at patch point `p`.
    fn drag_inner(&mut self, e: &mut Engine, p: (i32, i32)) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Value { idx, y0, v0, kind, .. } => {
                self.value_drag(e, idx, y0, v0, kind, p);
                self.drag = Drag::Value { idx, y0, v0, kind };
            }
            Drag::Draw { idx, last } => {
                // fill in between mouse events, like Pd
                let steps = (p.0 - last.0).abs().max(1);
                for k in 1..=steps {
                    let q = (last.0 + (p.0 - last.0) * k / steps, last.1 + (p.1 - last.1) * k / steps);
                    self.draw_array(idx, q);
                }
                self.drag = Drag::Draw { idx, last: p };
            }
            d => self.drag = d,
        }
    }

    /// Run-mode click on a graph-on-parent box: pass it to the inner object under the
    /// pointer (through nested GOPs), with the view temporarily inside the box.
    fn gop_click(&mut self, e: &mut Engine, i: usize, p: (i32, i32)) {
        let mut path = vec![];
        let mut idx = i;
        let mut q = p;
        loop {
            let c = self.cv_path(&path);
            let b = &c.boxes[idx];
            let (Some(gp), Some(sub)) = (b.gop(), b.sub.as_deref()) else { break };
            q = (q.0 - b.x + gp.xm, q.1 - b.y + gp.ym);
            path.push(idx);
            let inside = |g: &Geo| g.x >= gp.xm && g.y >= gp.ym && g.x + g.w <= gp.xm + gp.w && g.y + g.h <= gp.ym + gp.h;
            let hit = (0..sub.boxes.len()).rev().find(|&j| self.geo(sub, j, e).map(|g| inside(&g) && g.contains(q)).unwrap_or(false));
            match hit {
                Some(j) => idx = j,
                None => return,
            }
            if self.cv_path(&path).boxes[idx].gop().is_none() {
                break;
            }
        }
        let n = self.docs[self.cur].view.len();
        self.docs[self.cur].view.extend(path.iter().copied());
        self.drag = Drag::None;
        self.run_click(e, idx, q);
        let opened = self.docs[self.cur].view.len() > n + path.len();
        if opened {
            // the click opened a subpatch or abstraction inside the GOP: stay there
            self.gop = None;
            return;
        }
        self.docs[self.cur].view.truncate(n);
        // typing into atom boxes inside a GOP isn't supported: drags only
        self.atom_type = None;
        self.gop = if matches!(self.drag, Drag::None) { None } else { Some((path, (q.0 - p.0, q.1 - p.1))) };
    }

    /// The shown canvas, then down through boxes `path`.
    fn cv_path(&self, path: &[usize]) -> &CanvasD {
        let mut c = self.cv();
        for &i in path {
            c = c.boxes[i].sub.as_deref().unwrap();
        }
        c
    }

    /// Is the shown canvas (or one it is inside) an abstraction instance?
    fn in_abstraction(&self) -> bool {
        let d = &self.docs[self.cur];
        let mut c = &d.root;
        for &i in &d.view {
            let b = &c.boxes[i];
            if b.kind == Kind::Obj {
                return true;
            }
            c = b.sub.as_deref().unwrap();
        }
        false
    }

    fn up(&mut self, e: &mut Engine, m: (i32, i32)) {
        if self.dock_btn && self.dock_mouse(e, m, 2) {
            return;
        }
        let p = self.to_patch(m);
        if self.gop.take().is_some() {
            self.drag = Drag::None;
            return;
        }
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::ARange { idx, x0, moved, .. } => {
                if moved {
                    self.afile_save_args(e, idx);
                } else {
                    self.afile_play_at(e, idx, x0);
                }
            }
            Drag::Rubber { a, b } => {
                let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
                let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
                let c = self.cv();
                let hits: Vec<usize> = (0..c.boxes.len())
                    .filter(|&i| self.geo(c, i, e).map(|g| g.x < x1 && g.x + g.w > x0 && g.y < y1 && g.y + g.h > y0).unwrap_or(false))
                    .collect();
                for i in hits {
                    if !self.sel.contains(&i) {
                        self.sel.push(i);
                    }
                }
            }
            Drag::Connect { src, outlet, .. } => {
                // the ghost's inlet, else the inlet nearest the pointer on the box under it
                let snap = self.cord_snap.take().or_else(|| if self.snap_on { self.snap_inlet(e, src, outlet, p) } else { None });
                let target = snap.or_else(|| {
                    let c = self.cv();
                    let dst = self.hit_box(c, p, e)?;
                    let g = self.geo(c, dst, e)?;
                    (g.nin > 0 && dst != src).then(|| (dst, (0..g.nin).min_by_key(|&k| (g.io_x(k, g.nin) + IOW / 2 - p.0).abs()).unwrap()))
                });
                if let Some((dst, k)) = target {
                    if self.connect_many(e, src, outlet, dst, k) {
                        // Shift: the cord stays on the pointer; the next click lets it go
                        self.drag = Drag::Connect { src, outlet, to: p };
                    }
                }
            }
            Drag::SplitBar => Self::conf_set("splitfrac", &format!("{:.3}", self.split_frac)),
            Drag::Move { .. } => {
                if let Some(k) = self.insert_hover.take() {
                    let cn = self.cv().conns.get(k).copied();
                    if let (Some(cn), &[b]) = (cn, self.sel.as_slice()) {
                        self.insert_on_cord(e, b, cn);
                    }
                }
                // not dropped on top of another box
                let sel = self.sel.clone();
                self.unoverlap(e, &sel);
                // as in Pd (canvas_mouseup): after a click or a move, a box selected on its
                // own has its text activated, all of it selected (typing replaces it)
                if let &[i] = self.sel.as_slice() {
                    if self.te.is_none() && self.text_box(e, i) {
                        let text: Vec<char> = self.cv().boxes[i].text.chars().collect();
                        let mut t = TextEdit::new(i, text, false);
                        t.anchor = Some(0);
                        self.te = Some(t);
                    }
                }
            }
            Drag::File { path, array } => {
                if self.in_browser(m) {
                    self.audition(e, path);
                } else if self.in_canvas(m) {
                    self.drop_sound(e, &path, array, m);
                }
            }
            _ => {}
        }
    }

    fn bar_click(&mut self, e: &mut Engine, m: (i32, i32)) {
        if let Some(c) = self.doc_chips.iter().find(|c| m.0 >= c.x0 && m.0 < c.x1 && m.1 >= c.y0 && m.1 < c.y0 + c.h) {
            let (i, view, close) = (c.doc, c.view.clone(), c.close.is_some_and(|cx| m.0 >= cx));
            if i != self.cur {
                self.switch(i);
            }
            if close {
                self.close_doc(e);
            } else if self.docs[i].view != view {
                self.docs[i].view = view;
                self.reset_view_state();
            }
            return;
        }
        if m.1 >= self.bar_h() {
            return;
        }
        if let Some((a, b)) = self.dsp_x {
            if m.0 >= a && m.0 < b {
                e.set_dsp(!e.w.dsp_on);
                return;
            }
        }
        if let Some((a, b)) = self.vu_x {
            if m.0 >= a && m.0 < b {
                self.vu_click(e);
                return;
            }
        }
        if let Some((a, b)) = self.close_x {
            if m.0 >= a && m.0 < b {
                self.close_doc(e);
                return;
            }
        }
        if let Some(v) = self.crumbs.iter().find(|c| m.0 >= c.0 && m.0 < c.1).map(|c| c.2.clone()) {
            if v != self.docs[self.cur].view {
                self.docs[self.cur].view = v;
                self.reset_view_state();
            }
            return;
        }
        if self.on_info(m) {
            self.cal_toggle();
            return;
        }
        let (btns, zx, dx) = self.bar_layout(e);
        if m.0 >= zx && m.0 < zx + HELP_LABEL.len() as i32 * CW {
            self.help = true;
            return;
        }
        if self.capture_click(e, m, dx) {
            return;
        }
        if Self::on_diamond(m, dx) {
            if self.docs[self.cur].untitled {
                self.start_prompt(PromptKind::SaveAs);
            } else {
                self.save(e, None);
            }
            return;
        }
        if let Some(&(.., what)) = btns.iter().find(|b| m.0 >= b.0 && m.0 < b.0 + b.1) {
            match what {
                BarBtn::Split => self.toggle_split(),
                BarBtn::Map => self.minimap = !self.minimap,
                BarBtn::Route => self.routing = !self.routing,
                BarBtn::Pieces => {
                    self.pieces = !self.pieces;
                    // read the pieces (and the piece server) again each time it opens
                    self.pcs_refresh();
                }
                BarBtn::Grid => self.grid = !self.grid,
                BarBtn::Io => self.io_toggle(),
                BarBtn::Hist => self.hist = !self.hist,
                BarBtn::Scope => {
                    self.scope = !self.scope;
                    e.w.scope_on = self.scope;
                }
                BarBtn::Ctl => self.toggle_ctl(e),
            }
            return;
        }
        if m.0 >= dx - BAR_GAP / 2 {
            if self.docs[self.cur].untitled {
                self.start_prompt(PromptKind::SaveAs);
            } else {
                self.save(e, None);
            }
        } else if let Some((.., what)) = self.left_tabs().into_iter().find(|t| m.0 >= t.0 && m.0 < t.0 + t.1) {
            match what {
                LeftBtn::Tab(t) => self.sidebar(e, t),
                LeftBtn::Insp => {
                    self.insp_commit(e);
                    self.insp = !self.insp;
                }
            }
        } else if m.0 < 60 {
            self.set_edit(e, !self.edit);
        }
    }

    fn set_edit(&mut self, e: &mut Engine, on: bool) {
        if on && self.in_abstraction() {
            e.w.post("this is an abstraction instance: edit its file to change it");
            return;
        }
        if !on {
            self.finish_edit(e);
            self.sel.clear();
            self.sel_conn = None;
        }
        self.edit = on;
    }

    // ------------------------------------------------------------ run mode

    fn gui_float(&self, e: &Engine, i: usize) -> f32 {
        self.cv().boxes[i].inst.main.and_then(|id| e.obj_ref(id)).and_then(|o| o.gui_value()).and_then(|v| v.first().map(|a| a.getf())).unwrap_or(0.0)
    }

    fn run_click(&mut self, e: &mut Engine, i: usize, p: (i32, i32)) {
        let Some(g) = self.geo(self.cv(), i, e) else { return };
        let b = &self.cv().boxes[i];
        let main = b.inst.main;
        match b.kind {
            Kind::Msg => {
                if let Some(id) = main {
                    self.msg_flash.insert(id, Instant::now());
                    e.deliver(id, 0, Msg::bang());
                }
            }
            Kind::Float | Kind::Symbol | Kind::List => {
                // as in Pd (gatom_doclick): the box takes the keys until the next click; a
                // double click edits its whole text; a float atom one wide toggles
                let dbl = self.clicks >= 2;
                let mut t = AtomType { idx: i, buf: String::new(), active: false, replace: false, sel_all: false, nbx: false, change: false };
                if dbl {
                    t.active = true;
                    t.replace = true;
                    t.sel_all = true;
                    t.buf = self.atom_text(e, i);
                } else if b.kind == Kind::Float && atom_width(b) == 1 {
                    let v = self.gui_float(e, i);
                    if let Some(id) = main {
                        e.deliver(id, 0, Msg::float(if v == 0.0 { 1.0 } else { 0.0 }));
                    }
                } else if b.kind != Kind::Symbol {
                    let v0 = self.gui_float(e, i);
                    self.drag = Drag::Value { idx: i, y0: p.1, v0, kind: VKind::Atom };
                }
                self.atom_type = Some(t);
            }
            Kind::Sub => {
                if b.text.starts_with("pd") {
                    self.docs[self.cur].view.push(i);
                    self.reset_view_state();
                } else {
                    self.drag = Drag::Draw { idx: i, last: p };
                    self.draw_array(i, p);
                }
            }
            Kind::Obj => {
                if b.inst.abstraction {
                    // like Pd: clicking an abstraction opens it (read-only here)
                    if b.sub.is_some() {
                        self.docs[self.cur].view.push(i);
                        self.reset_view_state();
                    }
                    return;
                }
                if afile::of(e, b).is_some() {
                    return self.afile_click(e, i, &g, p);
                }
                if let Some(id) = Self::has_text_buf(e, b) {
                    // as in Pd: a run-mode click opens the text (here in the text dock)
                    e.deliver(id, 0, Msg::anything("click", vec![]));
                    return;
                }
                let Some((name, a)) = iem_args(b) else { return };
                let Some(id) = main else { return };
                match name.as_str() {
                    "bng" | "tgl" => e.deliver(id, 0, Msg::bang()),
                    "hradio" | "hdl" | "vradio" | "vdl" => {
                        let s = arg(&a, 0, 19.0).max(1.0) as i32;
                        let k = if name.starts_with('h') { (p.0 - g.x) / s } else { (p.1 - g.y) / s };
                        e.deliver(id, 0, Msg::float(k.max(0) as f32));
                    }
                    "hsl" | "vsl" => {
                        let kind = if name == "hsl" { VKind::HSlider } else { VKind::VSlider };
                        let v0 = self.gui_float(e, i);
                        let start = if name == "hsl" { p.0 } else { p.1 };
                        self.drag = Drag::Value { idx: i, y0: start, v0, kind };
                    }
                    "nbx" | "knob" => {
                        if name == "nbx" {
                            // Pd's my_numbox_newclick: a click starts typing mode, a click
                            // on the box while typing leaves it; the box has the keys either way
                            let was = self.prev_grab.as_ref().filter(|t| t.idx == i && t.nbx).map(|t| t.change);
                            self.atom_type = Some(AtomType { idx: i, buf: String::new(), active: false, replace: false, sel_all: false, nbx: true, change: !was.unwrap_or(false) });
                        }
                        let v0 = self.gui_float(e, i);
                        let kind = if name == "nbx" { VKind::Nbx } else { VKind::Knob };
                        self.drag = Drag::Value { idx: i, y0: p.1, v0, kind };
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn value_drag(&mut self, e: &mut Engine, i: usize, y0: i32, v0: f32, kind: VKind, p: (i32, i32)) {
        let Some(g) = self.geo(self.cv(), i, e) else { return };
        let b = &self.cv().boxes[i];
        let Some(id) = b.inst.main else { return };
        let a = iem_args(b).map(|x| x.1).unwrap_or_default();
        let step = if self.shift { 0.01 } else { 1.0 };
        let v = match kind {
            VKind::Atom => {
                let v = v0 + (y0 - p.1) as f32 * step;
                let (lo, hi) = match (b.params.get(1), b.params.get(2)) {
                    (Some(TAtom::F(l)), Some(TAtom::F(h))) => (*l, *h),
                    _ => (0.0, 0.0),
                };
                if lo != 0.0 || hi != 0.0 {
                    v.clamp(lo.min(hi), lo.max(hi))
                } else {
                    v
                }
            }
            VKind::Nbx => v0 + (y0 - p.1) as f32 * step,
            VKind::Knob => {
                let (lo, hi) = (arg(&a, 1, 0.0), arg(&a, 2, 127.0));
                v0 + (y0 - p.1) as f32 * (hi - lo) / 100.0 * step
            }
            VKind::HSlider | VKind::VSlider => {
                // relative: the drag moves the value from where it was (a slider's length is
                // the whole range; Shift: 1/100 of that), the click itself doesn't jump
                let (lo, hi) = (arg(&a, 2, 0.0), arg(&a, 3, 127.0));
                let d = if kind == VKind::HSlider {
                    (p.0 - y0) as f32 / (g.w - 1).max(1) as f32
                } else {
                    (y0 - p.1) as f32 / (g.h - 1).max(1) as f32
                };
                let d = if self.shift { d * 0.01 } else { d };
                let (a0, a1) = (lo.min(hi), lo.max(hi));
                (v0 + (hi - lo) * d).clamp(a0, a1)
            }
        };
        let v = if kind == VKind::Atom && step == 1.0 { v.round() } else { v };
        e.deliver(id, 0, Msg::float(v));
    }

    fn draw_array(&mut self, i: usize, p: (i32, i32)) {
        let c = self.cv();
        let b = &c.boxes[i];
        let Some(sub) = &b.sub else { return };
        let (w, h) = sub.coords().filter(|k| k[4] > 0.0 && k[5] > 0.0).map(|k| (k[4], k[5])).unwrap_or((200.0, 140.0));
        let k = sub.coords().unwrap_or([0.0, 1.0, 100.0, -1.0, 200.0, 140.0]);
        for ab in sub.boxes.iter().filter(|x| x.kind == Kind::Array) {
            let Some(arr) = &ab.inst.array else { continue };
            let mut a = arr.borrow_mut();
            let n = a.len();
            let (x1, x2) = if k[0] == k[2] { (0.0, n as f32) } else { (k[0], k[2]) };
            let fx = x1 + (p.0 - b.x) as f32 / w * (x2 - x1);
            let idx = fx.floor();
            if idx >= 0.0 && (idx as usize) < n {
                a[idx as usize] = k[1] + (p.1 - b.y) as f32 / h * (k[3] - k[1]);
            }
        }
    }

    // ------------------------------------------------------------ text editing

    fn finish_edit(&mut self, e: &mut Engine) {
        let Some(t) = self.te.take() else { return };
        let text: String = t.text.iter().collect();
        let text = text.trim().to_string();
        let i = t.idx;
        let c = cvm(&mut self.docs, self.cur);
        if i >= c.boxes.len() {
            return;
        }
        let kind = c.boxes[i].kind;
        if t.fresh && text.is_empty() && kind == Kind::Obj {
            c.delete(e, &[i]);
            self.sel.clear();
            self.autopatch = None;
            self.insert_into = None;
            self.touched(e);
            return;
        }
        let was_sub = kind == Kind::Sub;
        // unchanged text leaves the box alone (Pd only re-creates a box that was typed into)
        if c.boxes[i].text != text || (!c.boxes[i].inst.ok && t.fresh) {
            c.retext(e, i, &text);
            if let Some(cn) = self.insert_into.take() {
                self.insert_on_cord(e, i, cn);
            }
            if let Some(src) = self.autopatch.take() {
                let c = cvm(&mut self.docs, self.cur);
                if src < c.boxes.len() && !c.boxes[src].inst.outs.is_empty() && !c.boxes[i].inst.ins.is_empty() {
                    c.connect(e, (src, 0, i, 0));
                }
            }
            self.touched(e);
            // its text may have made it wider: not over its neighbours
            self.unoverlap(e, &[i]);
            let c = cvm(&mut self.docs, self.cur);
            if !was_sub && c.boxes[i].kind == Kind::Sub {
                // a new [pd] opens, as in Pd
                self.docs[self.cur].view.push(i);
                self.reset_view_state();
            }
        } else {
            self.unoverlap(e, &[i]);
        }
        self.autopatch = None;
        self.insert_into = None;
    }

    fn text_input(&mut self, _e: &mut Engine, s: &str) {
        if self.cal_text(s) {
            return;
        }
        if self.tdock_text(s) {
            return;
        }
        if self.io_text(s) {
            return;
        }
        if let Some((_, t)) = &mut self.prompt {
            t.push_str(s);
            return;
        }
        if self.search_text(s) {
            return;
        }
        if self.term_text(s) {
            return;
        }
        if let Some((_, t)) = &mut self.insp_edit {
            t.push_str(s);
            return;
        }
        if let Some(t) = &mut self.te {
            t.insert(s);
            // typing into a box put at the mouse: it stops following and stays where it is
            if self.follow.take().is_some() {
                self.snap_anchor = None;
            }
            return;
        }
        let float = self.atom_type.as_ref().map(|t| t.nbx || self.cv().boxes.get(t.idx).map(|b| b.kind == Kind::Float).unwrap_or(false));
        if let (Some(t), Some(float)) = (&mut self.atom_type, float) {
            for c in s.chars() {
                t.key(c, float);
            }
        }
    }

    /// The keys' grab if it is box `i` of canvas `c` (the shown canvas; not a GOP's insides).
    fn grab_of(&self, c: &CanvasD, i: usize) -> Option<AtomType> {
        // (the documents are borrowed out of self while drawing: draw_canvas notes the canvas)
        self.atom_type.clone().filter(|t| t.idx == i && std::ptr::eq(c, self.drawn_canvas))
    }

    /// The text an atom box shows (what a double click edits).
    fn atom_text(&self, e: &Engine, i: usize) -> String {
        let b = &self.cv().boxes[i];
        let v = b.inst.main.and_then(|id| e.obj_ref(id)).and_then(|o| o.gui_value()).unwrap_or_default();
        match b.kind {
            Kind::Float => v.first().map(|a| fmt_g(a.getf())).unwrap_or_default(),
            _ => v.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" "),
        }
    }

    /// Return on the box that has the keys (Pd's gatom_key / my_numbox_key with '\n'):
    /// typed text sets the value; either way the value goes out.  The box keeps the keys.
    fn commit_atom(&mut self, e: &mut Engine) {
        let Some(i) = self.atom_type.as_ref().map(|t| t.idx) else { return };
        let Some(b) = self.cv().boxes.get(i) else { return };
        let (Some(id), kind) = (b.inst.main, b.kind) else { return };
        let Some(t) = &mut self.atom_type else { return };
        if t.nbx {
            let m = if t.buf.is_empty() { Msg::bang() } else { Msg::new(sym("__typed"), vec![Atom::F(c_atof(&t.buf))]) };
            t.buf.clear();
            e.deliver(id, 0, m);
            return;
        }
        if !t.active {
            e.deliver(id, 0, Msg::bang());
            return;
        }
        // the shown text minus up to three trailing dots (Pd strips its "..." this way)
        let mut text = if t.replace { t.buf.clone() } else { format!("{}...", t.buf) };
        for _ in 0..3 {
            if text.ends_with('.') {
                text.pop();
            } else {
                break;
            }
        }
        t.buf.clear();
        t.active = false;
        t.replace = false;
        let m = match kind {
            Kind::Float => Msg::float(c_atof(&text)),
            Kind::Symbol => Msg::symbol(sym(&text)),
            _ => Msg::list(expand(&parse_text(&text), &[])),
        };
        e.deliver(id, 0, m);
    }

    // ------------------------------------------------------------ keys

    fn key(&mut self, e: &mut Engine, k: Keycode, km: Mod) {
        let ctrl = km.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD | Mod::LGUIMOD | Mod::RGUIMOD);
        let shift = km.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
        self.shift = shift;
        if self.cal_key(k, ctrl) {
            return;
        }
        if self.tdock_key(e, k, ctrl) {
            return;
        }
        if self.term_key(k, ctrl, shift) {
            return;
        }
        if !ctrl && self.io_key(k) {
            return;
        }
        if let Some((kind, text)) = &mut self.prompt {
            match k {
                Keycode::Return | Keycode::KpEnter => {
                    let (kind, text) = (*kind, text.trim().to_string());
                    self.prompt = None;
                    self.run_prompt(e, kind, &text);
                }
                Keycode::Escape => self.prompt = None,
                Keycode::Backspace => {
                    text.pop();
                }
                _ => {}
            }
            return;
        }
        if self.search_key(e, k, ctrl) {
            return;
        }
        if self.insp_edit.is_some() && !ctrl && self.insp_key(e, k) {
            return;
        }
        if self.help && k == Keycode::Tab {
            self.help_tab ^= 1;
            self.dirty = true;
            return;
        }
        if self.pieces && k == Keycode::Escape {
            self.pieces = false;
            self.pcs_refresh();
            self.dirty = true;
            return;
        }
        if self.help && k == Keycode::Escape {
            self.help = false;
            return;
        }
        if self.popup.is_some() {
            // any key closes the menu; Escape does only that
            self.popup = None;
            if k == Keycode::Escape {
                return;
            }
        }
        if let Some(t) = &mut self.te {
            if !ctrl {
                match k {
                    Keycode::Backspace => {
                        if !t.cut() && t.cur > 0 {
                            t.cur -= 1;
                            t.text.remove(t.cur);
                        }
                    }
                    Keycode::Delete => {
                        if !t.cut() && t.cur < t.text.len() {
                            t.text.remove(t.cur);
                        }
                    }
                    Keycode::Left | Keycode::Right | Keycode::Home | Keycode::End => {
                        let sel = t.sel();
                        if shift {
                            t.anchor.get_or_insert(t.cur);
                        } else {
                            t.anchor = None;
                        }
                        t.cur = match (k, sel, shift) {
                            // without shift, an arrow first collapses a selection to its end
                            (Keycode::Left, Some((a, _)), false) => a,
                            (Keycode::Right, Some((_, b)), false) => b,
                            (Keycode::Left, ..) => t.cur.saturating_sub(1),
                            (Keycode::Right, ..) => (t.cur + 1).min(t.text.len()),
                            (Keycode::Home, ..) => 0,
                            _ => t.text.len(),
                        };
                    }
                    Keycode::Return | Keycode::KpEnter => {
                        if shift {
                            t.insert("\n");
                        } else {
                            self.finish_edit(e);
                        }
                    }
                    Keycode::Escape => self.finish_edit(e),
                    _ => {}
                }
                return;
            }
        }
        if self.atom_type.is_some() && !ctrl {
            match k {
                Keycode::Return | Keycode::KpEnter => self.commit_atom(e),
                Keycode::Escape => self.atom_type = None,
                Keycode::Backspace | Keycode::Delete => {
                    let float = self.atom_type.as_ref().map(|t| t.nbx || self.cv().boxes.get(t.idx).map(|b| b.kind == Kind::Float).unwrap_or(false)).unwrap_or(false);
                    if let Some(t) = &mut self.atom_type {
                        t.key('\u{8}', float);
                    }
                }
                _ => {}
            }
            return;
        }
        if ctrl {
            // in the text being edited: select all / copy / cut / paste text
            if let Some(t) = &mut self.te {
                match k {
                    Keycode::A => {
                        t.anchor = Some(0);
                        t.cur = t.text.len();
                        return;
                    }
                    Keycode::C => {
                        if t.sel().is_some() {
                            self.text_clip = t.sel_text();
                        }
                        return;
                    }
                    Keycode::X => {
                        if t.sel().is_some() {
                            self.text_clip = t.sel_text();
                            t.cut();
                        }
                        return;
                    }
                    Keycode::V if !self.text_clip.is_empty() => {
                        let c = self.text_clip.clone();
                        t.insert(&c);
                        return;
                    }
                    _ => {}
                }
            }
            self.ctrl_key(e, k, shift);
            return;
        }
        match k {
            Keycode::F1 => self.help = !self.help,
            Keycode::Delete | Keycode::Backspace if self.edit => self.delete_sel(e),
            Keycode::Escape => {
                self.sel.clear();
                self.sel_conn = None;
            }
            Keycode::Left | Keycode::Right | Keycode::Up | Keycode::Down if self.edit && !self.sel.is_empty() => {
                let d = if shift { 10 } else { 1 };
                let (dx, dy) = match k {
                    Keycode::Left => (-d, 0),
                    Keycode::Right => (d, 0),
                    Keycode::Up => (0, -d),
                    _ => (0, d),
                };
                let sel = self.sel.clone();
                let c = cvm(&mut self.docs, self.cur);
                for i in sel {
                    c.boxes[i].x += dx;
                    c.boxes[i].y += dy;
                }
                self.docs[self.cur].dirty = true;
            }
            _ => {}
        }
    }

    fn ctrl_key(&mut self, e: &mut Engine, k: Keycode, shift: bool) {
        // inside an abstraction instance: nothing that edits
        let edits = matches!(k, Keycode::Num1 | Keycode::Num2 | Keycode::Num3 | Keycode::Num4 | Keycode::Num5 | Keycode::V | Keycode::D | Keycode::X)
            || (shift && matches!(k, Keycode::L | Keycode::B | Keycode::T | Keycode::N | Keycode::J | Keycode::I | Keycode::U | Keycode::C | Keycode::A));
        if edits && self.in_abstraction() {
            e.w.post("this is an abstraction instance: edit its file to change it");
            return;
        }
        match (k, shift) {
            (Keycode::Backslash, true) => self.term_cycle(e),
            (Keycode::E, false) => self.set_edit(e, !self.edit),
            (Keycode::Comma, false) => self.io_toggle(),
            (Keycode::G, false) => self.grid = !self.grid,
            (Keycode::Z, false) => self.undo(e),
            (Keycode::Z, true) | (Keycode::Y, false) => self.redo(e),
            (Keycode::H, false) => self.hist = !self.hist,
            (Keycode::J, false) => self.routing = !self.routing,
            (Keycode::B, false) => {
                self.hist_check();
                self.start_prompt(PromptKind::Branch);
            }
            (Keycode::M, false) => self.minimap = !self.minimap,
            (Keycode::K, false) => {
                self.scope = !self.scope;
                e.w.scope_on = self.scope;
            }
            (Keycode::I, false) => {
                self.insp_commit(e);
                self.insp = !self.insp;
            }
            (Keycode::Num1, _) => self.place_text(e, Kind::Obj, ""),
            (Keycode::Num2, _) => self.place_text(e, Kind::Msg, ""),
            (Keycode::Num3, _) => self.place_atom(e, Kind::Float),
            (Keycode::Num4, false) => self.place_atom(e, Kind::List),
            (Keycode::Num4, true) => self.place_atom(e, Kind::Symbol),
            (Keycode::Num5, _) => self.place_text(e, Kind::Text, "comment"),
            (Keycode::L, true) => self.place_atom(e, Kind::List),
            (Keycode::B, true) => self.place_obj(e, "bng 19 250 50 0 empty empty empty 0 -10 0 12 #fcfcfc #000000 #000000"),
            (Keycode::T, true) => self.place_obj(e, "tgl 19 0 empty empty empty 0 -10 0 12 #fcfcfc #000000 #000000 0 1"),
            (Keycode::N, true) => self.place_obj(e, "nbx 5 14 -1e+37 1e+37 0 0 empty empty empty 0 -8 0 10 #fcfcfc #000000 #000000 0 256"),
            (Keycode::F, true) => self.sidebar(e, browser::Tab::Files),
            (Keycode::O, true) => self.sidebar(e, browser::Tab::Objects),
            (Keycode::H, true) => {
                if let Some(&i) = self.sel.first() {
                    let t = self.cv().boxes[i].text.clone();
                    let class = match self.cv().boxes[i].kind {
                        Kind::Msg => "message".to_string(),
                        Kind::Text => "comment".to_string(),
                        Kind::Float => "floatatom".to_string(),
                        Kind::Symbol => "symbolatom".to_string(),
                        Kind::List => "listbox".to_string(),
                        _ => t.split_whitespace().next().unwrap_or("").to_string(),
                    };
                    if !class.is_empty() {
                        self.open_help(e, &class);
                    }
                }
            }
            (Keycode::J, true) => self.place_obj(e, "hsl 128 17 0 127 0 0 empty empty empty -2 -8 0 10 #fcfcfc #000000 #000000 0 1"),
            (Keycode::V, true) => self.place_obj(e, "vsl 17 128 0 127 0 0 empty empty empty 0 -9 0 10 #fcfcfc #000000 #000000 0 1"),
            (Keycode::I, true) => self.place_obj(e, "hradio 19 1 0 8 empty empty empty 0 -8 0 10 #fcfcfc #000000 #000000 0"),
            (Keycode::D, true) => self.place_obj(e, "vradio 19 1 0 8 empty empty empty 0 -8 0 10 #fcfcfc #000000 #000000 0"),
            (Keycode::U, true) => self.place_obj(e, "vu 19 160 empty empty -1 -8 0 10 #404040 #000000 1 0"),
            (Keycode::C, true) => self.place_obj(e, "cnv 19 100 60 empty empty empty 20 12 0 14 #e0e0e0 #404040 0"),
            (Keycode::A, true) => self.place_array(e),
            (Keycode::S, false) => {
                if self.docs[self.cur].untitled {
                    self.start_prompt(PromptKind::SaveAs);
                } else {
                    self.save(e, None);
                }
            }
            (Keycode::S, true) => self.start_prompt(PromptKind::SaveAs),
            (Keycode::O, false) => self.start_prompt(PromptKind::Open),
            (Keycode::N, false) => self.new_doc(e),
            (Keycode::W, _) => {
                if self.docs[self.cur].view.pop().is_some() {
                    self.reset_view_state();
                } else {
                    self.close_doc(e);
                }
            }
            (Keycode::Q, _) => self.try_quit(e),
            (Keycode::R, _) => self.show_console = !self.show_console,
            (Keycode::Tab, _) | (Keycode::PageDown, _) => {
                let n = self.docs.len();
                self.switch((self.cur + 1) % n);
            }
            (Keycode::PageUp, _) => {
                let n = self.docs.len();
                self.switch((self.cur + n - 1) % n);
            }
            (Keycode::Slash, _) => e.set_dsp(true),
            (Keycode::Period, _) => e.set_dsp(false),
            // Ctrl+Shift+= / -: the terminals' font size (saved in gui.conf)
            (Keycode::Equals, true) | (Keycode::Plus, true) | (Keycode::KpPlus, true) => self.term_font(1.0),
            (Keycode::Minus, true) | (Keycode::KpMinus, true) => self.term_font(-1.0),
            (Keycode::Equals, _) | (Keycode::Plus, _) | (Keycode::KpPlus, _) => self.z = 2,
            (Keycode::Minus, _) | (Keycode::KpMinus, _) => self.z = 1,
            (Keycode::A, false) => {
                self.finish_edit(e);
                self.edit = true;
                self.sel = (0..self.cv().boxes.len()).collect();
            }
            (Keycode::D, false) if self.edit => {
                self.finish_edit(e);
                let t = self.cv().copy_text(&self.sel);
                self.paste_text(e, &t);
            }
            (Keycode::C, false) => {
                if !self.sel.is_empty() {
                    self.clipboard = self.cv().copy_text(&self.sel);
                }
            }
            (Keycode::X, false) if self.edit => {
                self.finish_edit(e);
                if !self.sel.is_empty() {
                    self.clipboard = self.cv().copy_text(&self.sel);
                    self.delete_sel(e);
                }
            }
            (Keycode::V, false) => {
                self.finish_edit(e);
                if !self.clipboard.is_empty() {
                    self.edit = true;
                    let t = self.clipboard.clone();
                    self.paste_text(e, &t);
                }
            }
            (Keycode::Return, _) | (Keycode::KpEnter, _) => {
                self.finish_edit(e);
                self.sel.clear();
            }
            _ => {}
        }
    }

    fn start_prompt(&mut self, kind: PromptKind) {
        // prompts are typed into the bar
        self.bar = true;
        let d = &self.docs[self.cur];
        let dir = d.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let text = match kind {
            PromptKind::SaveAs => d.path.display().to_string(),
            PromptKind::Open => format!("{}/", dir),
            PromptKind::Branch | PromptKind::OscPort => String::new(),
        };
        self.prompt = Some((kind, text));
    }

    fn run_prompt(&mut self, e: &mut Engine, kind: PromptKind, text: &str) {
        if text.is_empty() {
            return;
        }
        if kind == PromptKind::OscPort {
            self.set_osc_port(text);
            return;
        }
        if kind == PromptKind::Branch {
            if let Err(err) = self.docs[self.cur].hist.new_branch(text) {
                e.w.error(&err);
            }
            self.hist = true;
            return;
        }
        let mut p = if let Some(rest) = text.strip_prefix("~/") {
            crate::paths::home().unwrap_or_default().join(rest)
        } else {
            PathBuf::from(text)
        };
        if p.is_relative() {
            p = std::env::current_dir().unwrap_or_default().join(p);
        }
        match kind {
            PromptKind::SaveAs => {
                if p.extension().is_none() {
                    p.set_extension("pd");
                }
                self.save(e, Some(p));
            }
            PromptKind::Open => self.open(e, &p),
            PromptKind::Branch | PromptKind::OscPort => {}
        }
    }

    fn delete_sel(&mut self, e: &mut Engine) {
        if let Some(k) = self.sel_conn.take() {
            cvm(&mut self.docs, self.cur).disconnect(e, k);
            self.docs[self.cur].dirty = true;
            return;
        }
        if self.sel.is_empty() {
            return;
        }
        self.te = None;
        let sel = std::mem::take(&mut self.sel);
        cvm(&mut self.docs, self.cur).delete(e, &sel);
        self.touched(e);
    }

    fn paste_text(&mut self, e: &mut Engine, t: &str) {
        let new = cvm(&mut self.docs, self.cur).paste(e, t, 10, 10);
        // a pasted / duplicated group goes beside what is there, not on top
        self.unoverlap(e, &new);
        self.sel = new;
        self.sel_conn = None;
        self.touched(e);
    }

    /// Where a new box goes: under the single selected box (and wired to it), else at the mouse.
    fn place_pos(&mut self, e: &Engine) -> (i32, i32) {
        self.autopatch = None;
        self.placed_at_mouse = false;
        self.follow = None;
        if self.sel.len() == 1 && self.te.is_none() {
            let i = self.sel[0];
            if let Some(g) = self.geo(self.cv(), i, e) {
                if !self.cv().boxes[i].inst.outs.is_empty() {
                    self.autopatch = Some(i);
                }
                let p = (g.x, g.y + g.h + 10);
                return if self.grid { (snap(p.0), snap(p.1)) } else { p };
            }
        }
        if self.in_canvas(self.mouse) {
            self.placed_at_mouse = true;
            // up and left of the pointer, so the pointer is on the box (Pd's canvas_howputnew)
            let p = self.to_patch(self.mouse);
            let p = (p.0 - 3, p.1 - 3);
            if self.grid {
                (snap(p.0), snap(p.1))
            } else {
                p
            }
        } else {
            let s = self.cv().scroll;
            (s.0 + 30, s.1 + 30)
        }
    }

    /// After placing: a box put at the mouse follows it until the next click.
    fn start_follow(&mut self) {
        if self.placed_at_mouse {
            let p = self.to_patch(self.mouse);
            self.follow = Some((self.cur, self.docs[self.cur].view.clone(), p));
            if let Some(&i) = self.sel.first() {
                let b = &self.cv().boxes[i];
                self.snap_anchor = Some((i, (b.x, b.y)));
            }
        }
    }

    fn place_text(&mut self, e: &mut Engine, kind: Kind, text: &str) {
        self.finish_edit(e);
        self.edit = true;
        let (x, y) = self.place_pos(e);
        let i = cvm(&mut self.docs, self.cur).add_box(e, BoxD::new(kind, x, y, text));
        self.docs[self.cur].dirty = true;
        self.sel = vec![i];
        self.sel_conn = None;
        let text: Vec<char> = text.chars().collect();
        let n = text.len();
        self.te = Some(TextEdit { idx: i, text, cur: n, fresh: true, anchor: None });
        self.start_follow();
        if kind == Kind::Msg {
            // a message box is wired right away; an object once it has been typed
            self.autoconnect(e, i);
        }
    }

    fn autoconnect(&mut self, e: &mut Engine, i: usize) {
        if let Some(src) = self.autopatch.take() {
            let c = cvm(&mut self.docs, self.cur);
            if !c.boxes[i].inst.ins.is_empty() {
                c.connect(e, (src, 0, i, 0));
            }
        }
    }

    fn finish_place(&mut self, e: &mut Engine, i: usize) {
        self.autoconnect(e, i);
        self.sel = vec![i];
        self.sel_conn = None;
        self.touched(e);
    }

    fn place_atom(&mut self, e: &mut Engine, kind: Kind) {
        self.finish_edit(e);
        self.edit = true;
        let (x, y) = self.place_pos(e);
        let mut b = BoxD::new(kind, x, y, "");
        b.params = parse_text("0 0 0 0 - - - 0");
        let i = cvm(&mut self.docs, self.cur).add_box(e, b);
        self.finish_place(e, i);
        self.start_follow();
    }

    fn place_obj(&mut self, e: &mut Engine, text: &str) {
        self.finish_edit(e);
        self.edit = true;
        let (x, y) = self.place_pos(e);
        let i = cvm(&mut self.docs, self.cur).add_box(e, BoxD::new(Kind::Obj, x, y, text));
        self.finish_place(e, i);
        self.start_follow();
    }

    fn place_array(&mut self, e: &mut Engine) {
        self.finish_edit(e);
        self.edit = true;
        self.autopatch = None;
        let (x, y) = if self.in_canvas(self.mouse) { let p = self.to_patch(self.mouse); (p.0 - 3, p.1 - 3) } else { (30, 30) };
        let mut n = 1;
        while e.w.arrays.contains_key(format!("array{}", n).as_str()) {
            n += 1;
        }
        let t = format!(
            "#N canvas 0 50 450 250 (subpatch) 0;\n#N canvas 0 50 450 250 (subpatch) 0;\n#X array array{} 100 float 3;\n#X coords 0 1 100 -1 200 140 1 0 0;\n#X restore {} {} graph;\n",
            n, x, y
        );
        let new = cvm(&mut self.docs, self.cur).paste(e, &t, 0, 0);
        self.sel = new;
        self.touched(e);
        self.placed_at_mouse = self.in_canvas(self.mouse);
        self.start_follow();
    }

    // ------------------------------------------------------------ drawing

    /// Faint dots on the grid points (edit mode, grid on).
    fn draw_grid(&mut self) {
        let z = self.z;
        let scroll = self.cv().scroll;
        let step = GRID * z;
        let (x0, y0) = (self.left(), self.top());
        // first grid point at or after the canvas's top-left corner
        let ox = (-scroll.0).rem_euclid(GRID) * z;
        let oy = (-scroll.1).rem_euclid(GRID) * z;
        let col = rgb(45, 45, 45);
        let mut y = y0 + oy;
        while y < self.fb.h {
            let mut x = x0 + ox;
            while x < self.fb.w {
                self.fb.fill(x, y, z.max(1), z.max(1), col);
                x += step;
            }
            y += step;
        }
    }

    fn draw(&mut self, e: &Engine) {
        let title = format!("{}{} - rpd", self.doc_name(self.cur), if self.docs[self.cur].dirty { "*" } else { "" });
        if title != self.title {
            let _ = self.canvas.window_mut().set_title(&title);
            self.title = title;
        }
        self.fb.no_clip();
        self.fb.clear(BG);
        self.update_tab_rows(e);
        let ch = self.con_h();
        self.fb.set_clip(self.left(), self.top(), self.pane_right() - self.left(), self.fb.h - self.top() - ch);
        if self.grid && self.edit {
            self.draw_grid();
        }
        let t0 = Instant::now();
        self.draw_canvas(e);
        self.prof_parts[0] += t0.elapsed();
        self.fb.no_clip();
        if self.split {
            self.draw_other_pane(e);
        }
        if self.gem_dock {
            self.draw_dock(e);
        }
        self.draw_tdock();
        if self.files.open {
            self.draw_browser(e);
        }
        if self.minimap {
            self.draw_minimap(e);
        } else {
            self.map_rect = (0, 0, 0, 0);
        }
        if self.scope {
            self.draw_scope(e);
        }
        self.draw_ctl(e);
        if self.insp {
            self.draw_inspector(e);
        }
        if self.hist {
            self.draw_history();
        }
        self.draw_hover(e);
        self.draw_cord_hover(e);
        self.draw_drop_ghost();
        self.draw_io();
        self.draw_bar(e);
        self.draw_cal();
        self.draw_popup();
        if self.show_console {
            self.draw_console();
        } else {
            self.draw_toasts();
        }
        if self.pieces {
            self.draw_pieces(e);
        }
        if self.help {
            self.draw_help();
        }
        self.fresh = true;
    }

    /// Show the last drawn frame: texture upload and present.  Needs no engine, so the
    /// editor thread does it without holding the engine lock.
    pub fn present(&mut self) {
        if !std::mem::take(&mut self.fresh) {
            return;
        }
        let (w, h) = (self.fb.pw as usize, self.fb.ph as usize);
        let pitch = w * 4;
        let t1 = Instant::now();
        // upload only the bands of rows that changed since the last frame (often just the
        // scope and a cord or two), each over the columns that changed
        let px = &self.fb.px;
        let full = self.shown.len() != px.len();
        let mut bands: Vec<(usize, usize, usize, usize)> = vec![];
        if full {
            bands.push((0, 0, w, h));
        } else {
            let mut cur: Option<(usize, usize, usize, usize)> = None;
            for y in 0..h {
                let (a, b) = (&px[y * w..(y + 1) * w], &self.shown[y * w..(y + 1) * w]);
                if a == b {
                    // a short gap doesn't end a band
                    if let Some(c) = cur {
                        if y >= c.1 + c.3 + 8 {
                            bands.push(c);
                            cur = None;
                        }
                    }
                    continue;
                }
                let l = a.iter().zip(b).position(|(p, q)| p != q).unwrap_or(0);
                let r = a.iter().zip(b).rposition(|(p, q)| p != q).map(|i| i + 1).unwrap_or(w);
                cur = Some(match cur {
                    None => (l, y, r - l, 1),
                    Some((x0, y0, cw, _)) => {
                        let (nx0, nx1) = (x0.min(l), (x0 + cw).max(r));
                        (nx0, y0, nx1 - nx0, y + 1 - y0)
                    }
                });
            }
            if let Some(c) = cur {
                bands.push(c);
            }
        }
        if bands.is_empty() {
            // nothing changed on screen
            return;
        }
        let mut ok = true;
        for &(x, y, rw, rh) in &bands {
            let r = sdl2::rect::Rect::new(x as i32, y as i32, rw as u32, rh as u32);
            let off = (y * w + x) * 4;
            ok &= self.tex.update(Some(r), &self.fb.bytes()[off..], pitch).is_ok();
        }
        if ok {
            let px = &self.fb.px;
            if full {
                self.shown = px.clone();
            } else {
                for &(x, y, rw, rh) in &bands {
                    for yy in y..y + rh {
                        self.shown[yy * w + x..yy * w + x + rw].copy_from_slice(&px[yy * w + x..yy * w + x + rw]);
                    }
                }
            }
            self.prof_parts[1] += t1.elapsed();
            let t2 = Instant::now();
            let _ = self.canvas.copy(&self.tex, None, None);
            self.canvas.present();
            self.prof_parts[2] += t2.elapsed();
        }
    }

    /// Window pixels per point (2 on a Retina Mac, 1 elsewhere).
    fn dpi_ratio(&self) -> f32 {
        let (ow, _) = self.canvas.output_size().unwrap_or((1, 1));
        let (ww, _) = self.canvas.window().size();
        (ow as f32 / ww.max(1) as f32).max(1.0)
    }

    /// Drawing scale: the screen's own (Retina), at least 2 with the high-DPI setting on.
    fn want_scale(&self) -> i32 {
        let r = self.dpi_ratio().round() as i32;
        if self.hidpi {
            r.max(2)
        } else {
            r.max(1)
        }
    }

    /// Mouse event coordinates to logical pixels.
    fn pointer_scale(&self) -> f32 {
        self.dpi_ratio() / self.fb.s as f32
    }

    /// Match the framebuffer and texture to the window and the scale.
    pub(super) fn apply_size(&mut self) {
        let Ok((w, h)) = self.canvas.output_size() else { return };
        let s = self.want_scale();
        if w as i32 != self.fb.pw || h as i32 != self.fb.ph || s != self.fb.s {
            self.fb.resize(w as i32, h as i32, s);
            self.font.warm(1);
            if let Ok(t) = self.tc.create_texture_streaming(PixelFormatEnum::ARGB8888, w, h) {
                self.tex = t;
            }
            self.shown.clear();
            self.fresh = false;
            self.dirty = true;
        }
    }

    /// The display settings file (~/.config/rpd/gui.conf): "hidpi on|off".
    fn gui_conf() -> Option<PathBuf> {
        let base = crate::paths::config()?;
        Some(base.join("rpd").join("gui.conf"))
    }

    /// A setting from gui.conf ("key value" lines).
    pub(super) fn conf_get(key: &str) -> Option<String> {
        let t = std::fs::read_to_string(Self::gui_conf()?).ok()?;
        t.lines().find_map(|l| l.trim().strip_prefix(key).and_then(|r| r.strip_prefix(' ')).map(|v| v.trim().to_string()))
    }

    /// Set (or add) a gui.conf setting, keeping the others.
    pub(super) fn conf_set(key: &str, val: &str) {
        let Some(p) = Self::gui_conf() else { return };
        let old = std::fs::read_to_string(&p).unwrap_or_else(|_| "# rpd editor settings\n".into());
        let mut out = String::new();
        let mut done = false;
        for l in old.lines() {
            if l.trim().strip_prefix(key).is_some_and(|r| r.starts_with(' ')) {
                if !done {
                    out.push_str(&format!("{} {}\n", key, val));
                    done = true;
                }
            } else {
                out.push_str(l);
                out.push('\n');
            }
        }
        if !done {
            out.push_str(&format!("{} {}\n", key, val));
        }
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(&p, out);
    }

    /// The saved high-DPI choice; with none saved, on when the screen is dense (> 150 dpi).
    fn load_hidpi(video: &sdl2::VideoSubsystem) -> bool {
        if let Some(v) = Self::conf_get("hidpi") {
            return v == "on";
        }
        video.display_dpi(0).map(|(d, _, _)| d > 150.0).unwrap_or(false)
    }

    /// Ghost snap on / off (saved in gui.conf).
    pub(super) fn toggle_snap(&mut self) {
        self.snap_on = !self.snap_on;
        self.cord_snap = None;
        Self::conf_set("snap", if self.snap_on { "on" } else { "off" });
    }

    /// The EXAMPLES tab on / off (saved in gui.conf).
    pub(super) fn toggle_examples(&mut self) {
        self.examples_on = !self.examples_on;
        if !self.examples_on && self.files.open && self.files.tab == browser::Tab::Examples {
            self.files.open = false;
        }
        Self::conf_set("examples", if self.examples_on { "on" } else { "off" });
    }

    /// The top bar's left buttons after RUN/EDIT: (x, width, label, what).
    fn left_tabs(&self) -> Vec<(i32, i32, &'static str, LeftBtn)> {
        let mut items = vec![("FILES", LeftBtn::Tab(browser::Tab::Files)), ("OBJ", LeftBtn::Tab(browser::Tab::Objects))];
        if self.examples_on {
            items.push(("EXAMPLES", LeftBtn::Tab(browser::Tab::Examples)));
        }
        items.push(("INSP", LeftBtn::Insp));
        let mut x = 62;
        items
            .into_iter()
            .map(|(label, what)| {
                let bw = label.len() as i32 * CW + 13;
                let r = (x, bw, label, what);
                x += bw + 4;
                r
            })
            .collect()
    }

    /// Editor font: Liberation Mono (+ DejaVu for missing characters) or DejaVu Sans Mono
    /// only (saved in gui.conf as "font dejavu").
    pub(super) fn toggle_font(&mut self) {
        let dejavu = Self::conf_get("font").as_deref() != Some("dejavu");
        match Font::load(dejavu) {
            Ok(f) => {
                self.font = f;
                self.font.warm(1);
                Self::conf_set("font", if dejavu { "dejavu" } else { "liberation" });
                self.shown.clear();
                self.dirty = true;
            }
            Err(err) => self.toasts.push((format!("font: {}", err), Instant::now(), None)),
        }
    }

    /// Cord flashes on / off (saved in gui.conf).
    pub(super) fn toggle_hints(&mut self) {
        self.hints_on = !self.hints_on;
        Self::conf_set("hints", if self.hints_on { "on" } else { "off" });
    }

    pub(super) fn toggle_flashes(&mut self) {
        self.flashes_on = !self.flashes_on;
        self.flashes.clear();
        Self::conf_set("flashes", if self.flashes_on { "on" } else { "off" });
    }

    /// Hover previews on / off (saved in gui.conf).
    pub(super) fn toggle_previews(&mut self) {
        self.previews_on = !self.previews_on;
        self.hover = None;
        self.cord_hover = None;
        Self::conf_set("previews", if self.previews_on { "on" } else { "off" });
    }

    pub(super) fn toggle_hidpi(&mut self) {
        self.hidpi = !self.hidpi;
        Self::conf_set("hidpi", if self.hidpi { "on" } else { "off" });
        self.apply_size();
    }

    fn draw_canvas(&mut self, e: &Engine) {
        let z = self.z;
        let top = self.top();
        // borrow the documents out of self while drawing into self.fb
        let docs = std::mem::take(&mut self.docs);
        {
            let d = &docs[self.cur];
            let mut c = &d.root;
            for &i in &d.view {
                c = c.boxes[i].sub.as_deref().unwrap();
            }
            self.drawn_canvas = c as *const CanvasD;
            let s = c.scroll;
            let ox = self.left();
            let tx = move |x: i32| (x - s.0) * z + ox;
            let ty = move |y: i32| (y - s.1) * z + top;
            let geos: Vec<Option<Geo>> = (0..c.boxes.len()).map(|i| self.geo(c, i, e)).collect();
            // data-structure scalars, under everything else
            self.draw_scalars(e, c, &tx, &ty);
            // cords
            let paths = self.cord_paths(c, e);
            for (k, &cn) in c.conns.iter().enumerate() {
                let Some(path) = paths.get(k) else { continue };
                let sig = Self::is_sig_conn(c, cn, e);
                let col = if self.sel_conn == Some(k) || self.insert_hover == Some(k) { SEL } else { FG };
                let w = if sig { 2.0 } else { 1.0 } * z as f32;
                // a control cord that just carried a message glows, fading out
                if !sig {
                    let src = c.boxes.get(cn.0).and_then(|b| b.inst.outs.get(cn.1)).copied();
                    if let Some(t) = src.and_then(|s| self.flashes.get(&s)) {
                        let a = 1.0 - t.elapsed().as_secs_f32() / FLASH.as_secs_f32();
                        if a > 0.0 {
                            for s in path.windows(2) {
                                self.fb.line_alpha(tx(s[0].0) as f32, ty(s[0].1) as f32, tx(s[1].0) as f32, ty(s[1].1) as f32, FG, 5.0 * z as f32, 0.45 * a);
                            }
                        }
                    }
                }
                // the cord under the pointer: a glow round it
                if self.cord_hover.as_ref().is_some_and(|h| h.conn == k && h.view == d.view) {
                    for s in path.windows(2) {
                        self.fb.line_alpha(tx(s[0].0) as f32, ty(s[0].1) as f32, tx(s[1].0) as f32, ty(s[1].1) as f32, FG, w + 6.0 * z as f32, 0.35);
                    }
                }
                // a black mask under the cord: where it crosses a cord drawn before it, it
                // passes over with a gap each side (not at its ends, where cords fan out)
                if path.len() > 3 {
                    for s in path[1..path.len() - 1].windows(2) {
                        self.fb.line(tx(s[0].0) as f32, ty(s[0].1) as f32, tx(s[1].0) as f32, ty(s[1].1) as f32, BG, w + 4.0 * z as f32);
                    }
                }
                for s in path.windows(2) {
                    self.fb.line(tx(s[0].0) as f32, ty(s[0].1) as f32, tx(s[1].0) as f32, ty(s[1].1) as f32, col, w);
                }
            }
            for i in 0..c.boxes.len() {
                if let Some(g) = &geos[i] {
                    self.draw_box(e, c, i, g, &tx, &ty);
                }
            }
            // [gemwin]: a d box right of it docks the Gem window into the editor
            for i in 0..c.boxes.len() {
                let Some(g) = &geos[i] else { continue };
                if c.boxes[i].kind != Kind::Obj || c.boxes[i].class() != "gemwin" {
                    continue;
                }
                let (vx, vy) = (tx(g.x + g.w + VGAP), ty(g.y));
                let vs = VBOX * z;
                let on = e.w.gem.win.dock;
                if on {
                    self.fb.fill(vx, vy, vs, vs, FG);
                } else {
                    self.fb.fill(vx, vy, vs, vs, BG);
                    self.fb.rect(vx, vy, vs, vs, DIM, 1);
                }
                self.font.text(&mut self.fb, vx + (vs - CW * z) / 2, vy + (vs - LH * z) / 2, "d", if on { BG } else { DIM }, z);
            }
            // boxes whose object (or something inside their subpatch) just raised an error:
            // a red outline that fades
            if !self.err_seen.is_empty() {
                for i in 0..c.boxes.len() {
                    let Some(g) = &geos[i] else { continue };
                    let Some(age) = self.err_seen.iter().filter(|(id, _)| box_has_obj(&c.boxes[i], **id)).map(|(_, t)| t.elapsed()).min() else { continue };
                    let a = 1.0 - age.as_secs_f32() / ERR_FLASH.as_secs_f32();
                    let (x, y, w, h) = (tx(g.x) - 3 * z, ty(g.y) - 3 * z, g.w * z + 6 * z, g.h * z + 6 * z);
                    for k in 0..2 * z {
                        self.fb.fill_alpha(x + k, y + k, w - 2 * k, 1, BROKEN, a);
                        self.fb.fill_alpha(x + k, y + h - 1 - k, w - 2 * k, 1, BROKEN, a);
                        self.fb.fill_alpha(x + k, y + k, 1, h - 2 * k, BROKEN, a);
                        self.fb.fill_alpha(x + w - 1 - k, y + k, 1, h - 2 * k, BROKEN, a);
                    }
                }
            }
            // text objects: a t box right of the object shows its contents in the text dock
            for i in 0..c.boxes.len() {
                let Some(g) = &geos[i] else { continue };
                let Some(id) = Self::has_text_buf(e, &c.boxes[i]) else { continue };
                let (vx, vy) = (tx(g.x + g.w + VGAP), ty(g.y));
                let vs = VBOX * z;
                let on = self.tdock.as_ref().is_some_and(|d| d.id == id);
                if on {
                    self.fb.fill(vx, vy, vs, vs, FG);
                } else {
                    self.fb.fill(vx, vy, vs, vs, BG);
                    self.fb.rect(vx, vy, vs, vs, DIM, 1);
                }
                self.font.text(&mut self.fb, vx + (vs - CW * z) / 2, vy + (vs - LH * z) / 2, "t", if on { BG } else { DIM }, z);
            }
            // Gem viewers: a v box right of each Gem object; on, the object's live thumbnail
            for i in 0..c.boxes.len() {
                let (Some(g), Some(id)) = (&geos[i], c.boxes[i].inst.main) else { continue };
                if !Self::viewable(&c.boxes[i]) {
                    continue;
                }
                let (vx, vy) = (tx(g.x + g.w + VGAP), ty(g.y));
                let vs = VBOX * z;
                let on = e.w.gem.viewers.contains(&id);
                if on {
                    self.fb.fill(vx, vy, vs, vs, FG);
                } else {
                    self.fb.fill(vx, vy, vs, vs, BG);
                    self.fb.rect(vx, vy, vs, vs, DIM, 1);
                }
                self.font.text(&mut self.fb, vx + (vs - CW * z) / 2, vy + (vs - LH * z) / 2, "v", if on { BG } else { DIM }, z);
                if on {
                    let tx0 = vx + vs + 3 * z;
                    match self.thumbs.get(&id) {
                        Some((w, h, px)) => {
                            let dw = THUMB_W * z;
                            let dh = (dw as f32 * *h as f32 / (*w).max(1) as f32).round() as i32;
                            self.fb.blit(tx0, vy, dw, dh, px, *w, *h);
                            self.fb.rect(tx0 - 1, vy - 1, dw + 2, dh + 2, DIM, 1);
                        }
                        None => {
                            let msg = if e.w.gem.win.open { "…" } else { "no gemwin" };
                            self.font.text(&mut self.fb, tx0, vy + (vs - LH * z) / 2, msg, DIM, z);
                        }
                    }
                }
            }
            match &self.drag {
                Drag::Rubber { a, b } => {
                    let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
                    let (w, h) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
                    self.fb.rect(tx(x0), ty(y0), w * z, h * z, SEL, 1);
                }
                Drag::Connect { src, outlet, to } => {
                    if let Some(Some(g)) = geos.get(*src) {
                        let a = (g.io_x(*outlet, g.nout) + IOW / 2, g.y + g.h);
                        let snapped = self.cord_snap.and_then(|(d, k)| geos.get(d).and_then(|o| o.as_ref()).map(|gd| (gd, k)));
                        // ghost snap: a dim grey cord suggests the inlet the cord would join
                        // (outlined in the same grey); the held cord stays under the pointer
                        if let Some((gd, k)) = snapped {
                            const GHOST: Color = rgb(85, 85, 85);
                            let ix = gd.io_x(k, gd.nin);
                            let b = (ix + IOW / 2, gd.y);
                            self.fb.line(tx(a.0) as f32, ty(a.1) as f32, tx(b.0) as f32, ty(b.1) as f32, GHOST, z as f32);
                            self.fb.rect(tx(ix) - 2, ty(gd.y) - 2, IOW * z + 4, (IOH + 1) * z + 4, GHOST, 1);
                        }
                        self.fb.line(tx(a.0) as f32, ty(a.1) as f32, tx(to.0) as f32, ty(to.1) as f32, FG, z as f32);
                    }
                }
                _ => {}
            }
        }
        self.docs = docs;
    }

    fn draw_box(&mut self, e: &Engine, c: &CanvasD, i: usize, g: &Geo, tx: &dyn Fn(i32) -> i32, ty: &dyn Fn(i32) -> i32) {
        let z = self.z;
        let b = &c.boxes[i];
        let selected = !self.inner_draw && self.sel.contains(&i);
        let col = if selected { SEL } else { FG };
        let (x, y, w, h) = (tx(g.x), ty(g.y), g.w * z, g.h * z);
        let editing = self.te.as_ref().filter(|t| t.idx == i && !self.inner_draw);
        if let (Some(gp), None) = (b.gop(), editing) {
            self.draw_gop(e, b, gp, x, y, w, h, col);
            self.draw_iolets(e, b, g, x, y, h, col, tx);
            return;
        }
        let val = b.inst.main.and_then(|id| e.obj_ref(id)).and_then(|o| o.gui_value());
        let mut iolets = true;
        match b.kind {
            Kind::Obj if editing.is_none() && term::is_term(b) && b.inst.ok && !self.term_in_pane(b) => {
                self.draw_term_box(b, x, y, w, h, col);
            }
            Kind::Obj if editing.is_none() && afile::of(e, b).is_some() => {
                self.draw_afile(e, afile::of(e, b).unwrap(), x, y, w, h, col);
            }
            Kind::Obj if editing.is_none() && self.piece_size(e, b, i).is_some() => {
                self.draw_piece(e, b, i, x, y, w, h, col);
            }
            Kind::Obj if iem_args(b).is_some() && editing.is_none() => {
                let (name, a) = iem_args(b).unwrap();
                let v = val.as_ref().and_then(|v| v.first()).map(|a| a.getf()).unwrap_or(0.0);
                // a [cnv] recoloured at run time by a `color` message
                let live_bg = val.as_ref().and_then(|v| v.get(1)).map(|a| a.getf()).filter(|f| *f >= 0.0).map(|f| luma(f as u32));
                self.iem_bg = live_bg;
                let grab = self.grab_of(c, i);
                self.draw_iem(&name, &a, &b.text, v, b.inst.main, x, y, w, h, col, grab.as_ref());
                self.iem_bg = None;
                // the IEM label, at its offset from the box
                let table = inspector::iem_table(&name);
                let at = |l: &str| table.iter().find(|r| r.0 == l).map(|r| r.1);
                if let (Some(li), Some(xi), Some(yi)) = (at("label"), at("label x"), at("label y")) {
                    let t = inspector::tokens(&b.text);
                    if let Some(lab) = t.get(li + 1).filter(|l| *l != "empty") {
                        let lab = inspector::unescape(lab);
                        let lx = arg(&a, xi, 0.0) as i32;
                        let ly = arg(&a, yi, 0.0) as i32;
                        self.font.text(&mut self.fb, x + lx * z, y + ly * z - LH * z / 2, &lab, col, z);
                    }
                }
                if name == "cnv" || name == "my_canvas" {
                    iolets = false;
                }
            }
            Kind::Obj | Kind::Msg | Kind::Text | Kind::Sub if b.kind != Kind::Sub || b.text.starts_with("pd") => {
                let text: Vec<char> = match editing {
                    Some(t) => t.text.clone(),
                    None => b.text.chars().collect(),
                };
                // an empty object box is drawn broken too (red, marching dashes), unless it's
                // one just put down and not typed into yet
                let empty = b.kind == Kind::Obj && text.iter().all(|c| c.is_whitespace()) && !editing.is_some_and(|t| t.fresh);
                let broken = (matches!(b.kind, Kind::Obj | Kind::Sub) && !b.inst.ok && !b.text.is_empty()) || empty;
                let col = if broken { if selected { BROKEN_SEL } else { BROKEN } } else { col };
                match b.kind {
                    Kind::Msg => {
                        let flash = b.inst.main.and_then(|id| self.msg_flash.get(&id)).map(|t| t.elapsed() < Duration::from_millis(200)).unwrap_or(false);
                        let t = if flash { 3 * z } else { z };
                        let f = 4 * z;
                        self.fb.fill(x, y, w + f, t, col);
                        self.fb.fill(x, y + h - t, w + f, t, col);
                        self.fb.fill(x, y, t, h, col);
                        let (x2, xr) = ((x + w) as f32, (x + w + f) as f32);
                        self.fb.line(xr - 0.5, y as f32, x2, y as f32 + f as f32, col, z as f32);
                        self.fb.line(x2, y as f32 + f as f32, x2, (y + h - f) as f32, col, z as f32);
                        self.fb.line(x2, (y + h - f) as f32, xr - 0.5, (y + h) as f32 - 0.5, col, z as f32);
                    }
                    Kind::Text => {
                        if self.edit && selected {
                            self.fb.dashed_rect(x, y, w, h, SEL, 1);
                        }
                    }
                    _ => {
                        if !broken {
                            self.fb.rect(x, y, w, h, col, z);
                        } else {
                            let phase = (self.t0.elapsed().as_millis() / MARCH_MS) as i32;
                            self.fb.marching_rect(x, y, w, h, col, z, phase * z);
                        }
                    }
                }
                let maxc = b.width.unwrap_or(60).max(1) as usize;
                let lines = wrap(&text, maxc);
                // each line's capitals centred in its share of the box's height
                let (nl, lhz) = (lines.len().max(1) as f32, (LH * z) as f32);
                let line_cy = |li: usize| y as f32 + h as f32 / 2.0 + (li as f32 - (nl - 1.0) / 2.0) * lhz;
                let line_top = |li: usize| (line_cy(li) - lhz / 2.0).round() as i32;
                if let Some((a, bb)) = editing.and_then(|t| t.sel()) {
                    for (li, &(s, t)) in lines.iter().enumerate() {
                        let (from, to) = (a.max(s), bb.min(t));
                        if from < to || (from == to && a <= s && bb > t && t == s) {
                            let x0 = x + (2 + (from - s) as i32 * CW) * z;
                            let wpx = ((to - from) as i32 * CW).max(CW / 2) * z;
                            self.fb.fill(x0, line_top(li), wpx, LH * z, rgb(70, 70, 70));
                        }
                    }
                }
                for (li, &(s, t)) in lines.iter().enumerate() {
                    let line: String = text[s..t].iter().collect();
                    self.font.text_mid(&mut self.fb, x + 2 * z, line_cy(li), &line, col, z);
                }
                if let Some(t) = editing {
                    let li = lines.iter().rposition(|&(s, _)| s <= t.cur).unwrap_or(0);
                    let col_i = (t.cur - lines[li].0) as i32;
                    self.fb.fill(x + (2 + col_i * CW) * z, line_top(li) + z, z, (LH - 2) * z, SEL);
                }
                if b.kind == Kind::Text {
                    iolets = false;
                }
            }
            Kind::Float | Kind::Symbol | Kind::List => {
                let f = 4 * z;
                self.fb.fill(x, y, w - f, z, col);
                self.fb.fill(x, y + h - z, w, z, col);
                self.fb.fill(x, y, z, h, col);
                self.fb.fill(x + w - z, y + f, z, h - f, col);
                self.fb.line((x + w - f) as f32, y as f32 + 0.5, (x + w) as f32 - 0.5, (y + f) as f32, col, z as f32);
                let cols = atom_width(b) as usize;
                // typing as in Pd: what was typed, then "..." (a double click edits the text itself)
                let grab = self.grab_of(c, i).filter(|a| !a.nbx);
                let grab = grab.as_ref();
                let typing = grab.filter(|a| a.active).map(|a| if a.replace { a.buf.clone() } else { format!("{}...", a.buf) });
                if grab.is_some() {
                    // a box with the keys gets a thicker border (gatom_reborder)
                    self.fb.fill(x, y + z, w - f, z, col);
                    self.fb.fill(x + z, y, z, h, col);
                    self.fb.fill(x, y + h - 2 * z, w, z, col);
                    self.fb.fill(x + w - 2 * z, y + f, z, h - f, col);
                }
                let mut s = typing.clone().unwrap_or_else(|| match (&val, b.kind) {
                    (Some(v), Kind::Float) => v.first().map(|a| fmt_g(a.getf())).unwrap_or_default(),
                    (Some(v), _) => v.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" "),
                    _ => String::new(),
                });
                if s.chars().count() > cols {
                    s = if b.kind == Kind::Float && typing.is_none() {
                        let mut t: String = s.chars().take(cols.saturating_sub(1)).collect();
                        t.push('>');
                        t
                    } else {
                        s.chars().skip(s.chars().count() - cols).collect()
                    };
                }
                let tcol = if typing.is_some() { SEL } else { col };
                self.font.text_mid_sharp(&mut self.fb, x + 3 * z, y as f32 + h as f32 / 2.0, &s, tcol, z);
                // label: params are width min max position label receive send
                if let Some(l) = param_name(b, 4) {
                    let l = inspector::unescape(&l);
                    let lw = l.chars().count() as i32 * CW * z;
                    let pos = match b.params.get(3) {
                        Some(TAtom::F(f)) => *f as i32,
                        _ => 0,
                    };
                    let (lx, ly) = match pos {
                        1 => (x + w + 3 * z, y + z),
                        2 => (x, y - LH * z),
                        3 => (x, y + h),
                        _ => (x - lw - 3 * z, y + z),
                    };
                    self.font.text(&mut self.fb, lx, ly, &l, col, z);
                }
            }
            Kind::Sub => {
                // graph-on-parent array display
                self.fb.rect(x, y, w, h, col, z);
                if let Some(sub) = &b.sub {
                    let k = sub.coords().unwrap_or([0.0, 1.0, 100.0, -1.0, 200.0, 140.0]);
                    let mut ly = y + z;
                    for ab in sub.boxes.iter().filter(|x| x.kind == Kind::Array) {
                        let Some(arr) = &ab.inst.array else { continue };
                        let a = arr.borrow();
                        let n = a.len();
                        if n == 0 {
                            continue;
                        }
                        let (x1, x2) = if k[0] == k[2] { (0.0, n as f32) } else { (k[0], k[2]) };
                        let (y1, y2) = if k[1] == k[3] { (1.0, -1.0) } else { (k[1], k[3]) };
                        let px = |idx: f32| x as f32 + (idx - x1) / (x2 - x1) * w as f32;
                        let py = |v: f32| (y as f32 + (v - y1) / (y2 - y1) * h as f32).clamp(y as f32 - 2.0, (y + h) as f32 + 2.0);
                        self.fb.set_clip(x, y.max(self.top()), w, h);
                        let mut prev: Option<(f32, f32)> = None;
                        let stride = (n / (w.max(1) as usize * 2)).max(1);
                        // Pd's plot styles: 0 points, 1 polygon, 2 bezier (drawn as polygon)
                        let style = match ab.params.get(3) {
                            Some(TAtom::F(f)) => (*f as i32 >> 1) & 3,
                            _ => 1,
                        };
                        if style == 0 && n > w.max(1) as usize {
                            // points, more than one per pixel: like Pd, a bar from the lowest to
                            // the highest value in each pixel column (a filled waveform)
                            for c in 0..w {
                                let i0 = (x1 + (c as f32) / w as f32 * (x2 - x1)).max(0.0) as usize;
                                let i1 = ((x1 + (c + 1) as f32 / w as f32 * (x2 - x1)).max(0.0) as usize).max(i0 + 1).min(n);
                                if i0 >= n {
                                    break;
                                }
                                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                                for &v in &a[i0..i1] {
                                    lo = lo.min(v);
                                    hi = hi.max(v);
                                }
                                let (ya, yb) = (py(hi).round() as i32, py(lo).round() as i32);
                                let (ya, yb) = (ya.min(yb), ya.max(yb));
                                self.fb.fill(x + c, ya, 1, (yb - ya).max(z), col);
                            }
                        }
                        for idx in (0..n).step_by(stride) {
                            if style == 0 && n > w.max(1) as usize {
                                break;
                            }
                            if style == 0 {
                                let (xa, xb) = (px(idx as f32), px((idx + stride) as f32));
                                let yy = py(a[idx]).round() as i32;
                                self.fb.fill(xa.round() as i32, yy - z / 2, ((xb - xa).round() as i32).max(z), z.max(1) + z / 2, col);
                                continue;
                            }
                            let p = (px(idx as f32 + 0.5), py(a[idx]));
                            if let Some(q) = prev {
                                self.fb.line(q.0, q.1, p.0, p.1, col, z as f32);
                            }
                            prev = Some(p);
                        }
                        let ch = self.con_h();
                        let l = self.left();
                        self.fb.set_clip(l, self.top(), self.fb.w - l, self.fb.h - self.top() - ch);
                        let name = ab.params.first().map(|t| t.to_text()).unwrap_or_default();
                        self.font.text(&mut self.fb, x + 2 * z, ly, &name, DIM, z);
                        ly += LH * z;
                    }
                }
            }
            _ => {}
        }
        if iolets {
            self.draw_iolets(e, b, g, x, y, h, col, tx);
        }
    }

    /// Inlet/outlet tabs: control ones solid, signal ones two lines (the box edge and a
    /// second line one pixel inside it).
    #[allow(clippy::too_many_arguments)]
    fn draw_iolets(&mut self, e: &Engine, b: &BoxD, g: &Geo, _x: i32, y: i32, h: i32, col: Color, tx: &dyn Fn(i32) -> i32) {
        let z = self.z;
        // control inlets/outlets are solid tabs; signal ones are two lines (the box
        // edge and a second line one pixel inside it)
        for k in 0..g.nin {
            let ix = tx(g.io_x(k, g.nin));
            let sig = b.inst.ins.get(k).map(|&(id, i)| e.obj_ref(id).is_some() && e.is_sig_in(id, i)).unwrap_or(false);
            if sig {
                self.fb.fill(ix, y, IOW * z, z, col);
                self.fb.fill(ix, y + 2 * z, IOW * z, z, col);
            } else {
                self.fb.fill(ix, y, IOW * z, 2 * z, col);
            }
        }
        for k in 0..g.nout {
            let ox = tx(g.io_x(k, g.nout));
            let sig = b.inst.outs.get(k).map(|&(id, o)| e.obj_ref(id).is_some() && e.is_sig_out(id, o)).unwrap_or(false);
            if sig {
                self.fb.fill(ox, y + h - z, IOW * z, z, col);
                self.fb.fill(ox, y + h - 3 * z, IOW * z, z, col);
            } else {
                self.fb.fill(ox, y + h - 2 * z, IOW * z, 2 * z, col);
            }
        }
    }

    /// A graph-on-parent box: its frame, the inner objects that lie inside the GOP area, and
    /// its text unless the name is hidden.
    #[allow(clippy::too_many_arguments)]
    fn draw_gop(&mut self, e: &Engine, b: &BoxD, gp: Gop, x: i32, y: i32, w: i32, h: i32, col: Color) {
        let z = self.z;
        let Some(sub) = b.sub.as_deref() else { return };
        self.fb.rect(x, y, w, h, col, z);
        let (ox, oy) = (x - gp.xm * z, y - gp.ym * z);
        let tx = move |px: i32| ox + px * z;
        let ty = move |py: i32| oy + py * z;
        let was = self.inner_draw;
        self.inner_draw = true;
        for j in 0..sub.boxes.len() {
            let Some(gj) = self.geo(sub, j, e) else { continue };
            // Pd shows only what lies wholly inside the GOP rectangle
            if gj.x < gp.xm || gj.y < gp.ym || gj.x + gj.w > gp.xm + gp.w || gj.y + gj.h > gp.ym + gp.h {
                continue;
            }
            self.draw_box(e, sub, j, &gj, &tx, &ty);
        }
        self.inner_draw = was;
        if !gp.hide {
            self.font.text(&mut self.fb, x + 2 * z, y + z, &b.text, col, z);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_iem(&mut self, name: &str, a: &[f32], text: &str, v: f32, main: Option<ObjId>, x: i32, y: i32, w: i32, h: i32, col: Color, grab: Option<&AtomType>) {
        let z = self.z;
        let (xf, yf, wf, hf) = (x as f32, y as f32, w as f32, h as f32);
        match name {
            "cnv" | "my_canvas" => {
                let bg = self.iem_bg.or_else(|| text.split_whitespace().nth(11).and_then(parse_color)).unwrap_or(rgb(224, 224, 224));
                self.fb.fill(x, y, w, h, bg);
                let s = arg(a, 0, 19.0) as i32 * z;
                if col == SEL {
                    self.fb.rect(x, y, s.min(w), s.min(h), SEL, z);
                }
                return;
            }
            "vu" => {
                self.fb.fill(x, y, w, h, rgb(64, 64, 64));
                let t = ((v + 100.0) / 112.0).clamp(0.0, 1.0);
                let lh = (t * hf) as i32;
                let c = if v > 0.0 { rgb(255, 255, 255) } else if v > -10.0 { rgb(200, 200, 200) } else { rgb(150, 150, 150) };
                self.fb.fill(x + 2 * z, y + h - lh, w - 4 * z, lh, c);
            }
            _ => {}
        }
        self.fb.rect(x, y, w, h, col, z);
        match name {
            "bng" => {
                let n = main.map(|id| {
                    let now = Instant::now();
                    let ent = self.bang_seen.entry(id).or_insert((v, now - Duration::from_secs(1)));
                    if ent.0 != v {
                        *ent = (v, now);
                    }
                    ent.1.elapsed() < Duration::from_millis(arg(a, 1, 250.0).clamp(10.0, 1000.0) as u64)
                });
                let r = wf / 2.0 - 2.0 * z as f32;
                self.fb.circle(xf + wf / 2.0, yf + hf / 2.0, r, col, n.unwrap_or(false), z as f32);
            }
            "tgl" => {
                if v != 0.0 {
                    let m = 3.0 * z as f32;
                    self.fb.line(xf + m, yf + m, xf + wf - m - 1.0, yf + hf - m - 1.0, col, z as f32 * 1.5);
                    self.fb.line(xf + wf - m - 1.0, yf + m, xf + m, yf + hf - m - 1.0, col, z as f32 * 1.5);
                }
            }
            "nbx" => {
                let tri = h / 2;
                self.fb.line(xf, yf, xf + tri as f32, yf + hf / 2.0, col, z as f32);
                self.fb.line(xf + tri as f32, yf + hf / 2.0, xf, yf + hf, col, z as f32);
                let digits = arg(a, 0, 5.0) as usize;
                let mut s = fmt_g(v);
                if s.len() > digits {
                    s = format!("{}>", &s[..digits.saturating_sub(1).min(s.len())]);
                }
                // typing mode (Pd's x_change): the typed digits with '>', the last ones that
                // fit; nothing typed yet: the value, highlighted
                let typing = grab.filter(|t| t.nbx && t.change);
                let tcol = if typing.is_some() { SEL } else { col };
                if let Some(t) = typing.filter(|t| !t.buf.is_empty()) {
                    let n = t.buf.chars().count();
                    let skip = if n >= digits { n + 1 - digits } else { 0 };
                    s = format!("{}>", t.buf.chars().skip(skip).collect::<String>());
                }
                self.font.text(&mut self.fb, x + tri + 2 * z, y + (h - LH * z) / 2, &s, tcol, z);
            }
            "hsl" | "vsl" => {
                let (lo, hi) = (arg(a, 2, 0.0), arg(a, 3, 127.0));
                let t = if hi != lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
                let arrow = main.is_some() && main == self.ctrl_slider;
                let s = 7 * z;
                if name == "hsl" {
                    let px = x + (t * (w - 3 * z) as f32) as i32;
                    self.fb.fill(px, y + z, 3 * z, h - 2 * z, col);
                    if arrow {
                        // Ctrl over the slider: an arrow above it, pointing down at the mark
                        let (tx, ty) = (px + 3 * z / 2, y - 2 * z);
                        for k in 0..=s {
                            let half = k * 2 / 3;
                            self.fb.fill(tx - half, ty - k, 2 * half + 1, 1, FG);
                        }
                    }
                } else {
                    let py = y + h - 3 * z - (t * (h - 3 * z) as f32) as i32;
                    self.fb.fill(x + z, py, w - 2 * z, 3 * z, col);
                    if arrow {
                        // Ctrl over the slider: an arrow left of it, pointing at the mark
                        let (tx, ty) = (x - 2 * z, py + 3 * z / 2);
                        for k in 0..=s {
                            let half = k * 2 / 3;
                            self.fb.fill(tx - k, ty - half, 1, 2 * half + 1, FG);
                        }
                    }
                }
                // the value, under the slider at its left, while it changes: a second, then fading
                if let Some(id) = main {
                    let now = Instant::now();
                    let ent = self.slider_seen.entry(id).or_insert((v, now - Duration::from_secs(10)));
                    if ent.0 != v {
                        *ent = (v, now);
                    }
                    let age = ent.1.elapsed();
                    if age < SLIDER_SHOW + SLIDER_FADE {
                        let alpha = if age < SLIDER_SHOW { 1.0 } else { 1.0 - (age - SLIDER_SHOW).as_secs_f32() / SLIDER_FADE.as_secs_f32() };
                        self.font.text_alpha(&mut self.fb, x, y + h + 2 * z, &fmt_g(v), FG, z, alpha.clamp(0.0, 1.0));
                    }
                }
            }
            "hradio" | "hdl" | "vradio" | "vdl" => {
                let n = arg(a, 3, 8.0).max(1.0) as i32;
                let s = arg(a, 0, 19.0) as i32 * z;
                let horiz = name.starts_with('h');
                for k in 1..n {
                    if horiz {
                        self.fb.fill(x + k * s, y, z, h, col);
                    } else {
                        self.fb.fill(x, y + k * s, w, z, col);
                    }
                }
                let k = (v as i32).clamp(0, n - 1);
                let m = s / 4;
                let (cx, cy) = if horiz { (x + k * s, y) } else { (x, y + k * s) };
                self.fb.fill(cx + m, cy + m, s - 2 * m + z, s - 2 * m + z, col);
            }
            "knob" => {
                let (lo, hi) = (arg(a, 1, 0.0), arg(a, 2, 127.0));
                let t = if hi != lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
                let (cx, cy, r) = (xf + wf / 2.0, yf + hf / 2.0, wf / 2.0 - 3.0 * z as f32);
                self.fb.circle(cx, cy, r, col, false, z as f32);
                let ang = (-135.0 + 270.0 * t).to_radians();
                self.fb.line(cx, cy, cx + r * ang.sin(), cy - r * ang.cos(), col, 2.0 * z as f32);
            }
            _ => {}
        }
    }

    fn draw_bar(&mut self, e: &Engine) {
        if !self.bar {
            self.draw_bar_toggle();
            self.draw_bar_hint(e);
            return;
        }
        let w = self.fb.w;
        self.fb.fill(0, 0, w, self.bar_h(), BAR);
        self.fb.fill(0, self.bar_h() - 1, w, 1, BAR_LINE);
        let ty = (self.bar_h() - LH) / 2;
        if let Some((kind, text)) = &self.prompt {
            let label = match kind {
                PromptKind::SaveAs => "save as: ",
                PromptKind::Open => "open: ",
                PromptKind::Branch => "new branch at this state: ",
                PromptKind::OscPort => "monitor OSC port: ",
            };
            let s = format!("{}{}_", label, text);
            self.font.text(&mut self.fb, 6, ty, &s, SEL, 1);
            return;
        }
        let (mode, mc) = if self.edit { ("EDIT", SEL) } else { ("RUN ", DIM) };
        self.draw_bar_toggle();
        self.fb.fill(16, 3, 40, self.bar_h() - 6, mc);
        self.font.text(&mut self.fb, 22, ty, mode, BADGE_TEXT, 1);
        // FILES / OBJ / EXAMPLES: the sidebar's tabs; INSP: the inspector (it opens top left too)
        for (x, bw, label, what) in self.left_tabs() {
            let on = match what {
                LeftBtn::Tab(t) => self.files.open && self.files.tab == t,
                LeftBtn::Insp => self.insp,
            };
            if on {
                self.fb.fill(x, 3, bw, self.bar_h() - 6, SEL);
            } else {
                self.fb.rect(x, 3, bw, self.bar_h() - 6, BAR_LINE, 1);
            }
            self.font.text(&mut self.fb, x + (bw - label.len() as i32 * CW) / 2, ty, label, if on { BADGE_TEXT } else { DIM }, 1);
        }
        // right to left: save diamond, zoom, DSP, toggles, gauges; the patch path gets the rest
        let (btns, zx, dx) = self.bar_layout(e);
        let (limit, gx) = self.crumbs_limit(e);
        self.draw_crumbs(limit, ty);
        self.gauges_x = gx;
        match gx {
            Some(gx) => self.draw_gauges(gx, e),
            None => {
                // no room for the gauges: DSP alone where they would end
                self.vu_x = None;
                self.draw_dsp(limit.max(self.crumbs_x() - 8) + 8, e);
            }
        }
        self.draw_doc_row();
        for &(x, bw, label, on, _) in &btns {
            let fill = if label == "DSP" { ON } else { SEL };
            if on {
                self.fb.fill(x, 3, bw, self.bar_h() - 6, fill);
            } else {
                self.fb.rect(x, 3, bw, self.bar_h() - 6, BAR_LINE, 1);
            }
            let tx = x + (bw - label.len() as i32 * CW) / 2;
            self.font.text(&mut self.fb, tx, ty, label, if on { BADGE_TEXT } else { DIM }, 1);
        }
        self.font.text(&mut self.fb, zx, ty, HELP_LABEL, DIM, 1);
        self.draw_save_mark(dx, self.docs[self.cur].dirty);
        let cx = Self::cap_xs(dx).0;
        let ix = cx - BAR_GAP - self.info_w();
        self.info_x = Some((ix, cx - BAR_GAP));
        self.draw_info(ix, ty);
        if self.shot.is_none() {
            self.draw_capture(dx);
        }
        self.draw_bar_hint(e);
    }

    /// Where the patch path in the top bar has to stop, and the gauges' x if they fit.
    fn crumbs_limit(&self, e: &Engine) -> (i32, Option<i32>) {
        let (btns, zx, _) = self.bar_layout(e);
        let left_end = btns.first().map(|b| b.0).unwrap_or(zx) - BAR_GAP;
        // flush against the buttons, a gap's width from them
        let gx = left_end - self.gauges_w(e);
        if gx - 65 >= self.crumbs_x() - 19 {
            (gx - 8, Some(gx))
        } else {
            (left_end - DSP_W - 8, None)
        }
    }

    /// The DSP on / off button at x.
    fn draw_dsp(&mut self, x: i32, e: &Engine) {
        let (on, ty) = (e.w.dsp_on, (self.bar_h() - LH) / 2);
        if on {
            self.fb.fill(x, 3, DSP_W, self.bar_h() - 6, ON);
        } else {
            self.fb.rect(x, 3, DSP_W, self.bar_h() - 6, BAR_LINE, 1);
        }
        self.font.text(&mut self.fb, x + 5, ty, "DSP", if on { BADGE_TEXT } else { DIM }, 1);
        self.dsp_x = Some((x, x + DSP_W));
    }

    fn crumbs_x(&self) -> i32 {
        self.left_tabs().last().map(|t| t.0 + t.1 + 7).unwrap_or(199)
    }

    /// The open patches and their subpatches as a tree, for the chip rows under the bar.
    /// Only the shown canvas and the ones above it are opened out: a chip's subpatches
    /// appear once you go into it.
    fn patch_tree(&self) -> Vec<TreeNode> {
        fn kids(c: &CanvasD, doc: usize, view: &[usize], depth: usize, path: &[usize], out: &mut Vec<TreeNode>) {
            for (i, b) in c.boxes.iter().enumerate() {
                let Some(sub) = b.sub.as_deref() else { continue };
                if !((b.kind == Kind::Sub && b.text.starts_with("pd")) || b.inst.abstraction) {
                    continue;
                }
                let mut v = view.to_vec();
                v.push(i);
                let mut n = TreeNode { label: sub_label(b), doc, view: v.clone(), kids: vec![] };
                if depth + 1 < TREE_DEPTH && path.starts_with(&v) {
                    kids(sub, doc, &v, depth + 1, path, &mut n.kids);
                }
                out.push(n);
            }
        }
        (0..self.docs.len())
            .map(|i| {
                let mut n = TreeNode { label: self.doc_name(i), doc: i, view: vec![], kids: vec![] };
                if i == self.cur {
                    kids(&self.docs[i].root, i, &[], 0, &self.docs[i].view, &mut n.kids);
                }
                n
            })
            .collect()
    }

    /// The chip rows show when there is more than one place to go: several patches, or
    /// subpatches.  One row per tree level.
    fn update_tab_rows(&mut self, _e: &Engine) {
        let rows = if !self.bar || self.prompt.is_some() {
            0
        } else {
            let tree = self.patch_tree();
            let n: usize = tree.iter().map(|t| t.count()).sum();
            if n < 2 { 0 } else { tree.iter().map(|t| t.depth()).max().unwrap_or(1) as i32 }
        };
        self.tab_rows = rows;
        self.tree_h = self.tree_levels().last().map(|r| r.0 + r.1 + 6).unwrap_or(0);
    }

    /// Each tree level's y (from the top of the rows) and chip height.  Deep in, the levels
    /// above the shown canvas's parent shrink to thick lines.
    fn tree_levels(&self) -> Vec<(i32, i32)> {
        let deep = self.docs[self.cur].view.len();
        let mut y = 3;
        (0..self.tab_rows as usize)
            .map(|l| {
                let h = if l + 1 < deep { THIN_H } else { TAB_H - 6 };
                let r = (y, h);
                y += h + if h == THIN_H { 5 } else { 6 };
                r
            })
            .collect()
    }

    /// One chip at (x, y), `h` high: the name, an x for a patch (closes it); a thick line
    /// when its level is shrunk.
    fn draw_chip(&mut self, n: &TreeNode, x: i32, y: i32, h: i32) {
        let root = n.view.is_empty();
        let w = n.w();
        let d = &self.docs[n.doc];
        let shown = n.doc == self.cur && d.view == n.view;
        let on_path = n.doc == self.cur && d.view.starts_with(&n.view);
        let pad = if h == THIN_H { 2 } else { 0 };
        let hot = self.mouse.1 >= y - pad && self.mouse.1 < y + h + pad && self.mouse.0 >= x && self.mouse.0 < x + w;
        if h == THIN_H {
            let col = if hot { FG } else if on_path { DIM } else { rgb(60, 60, 60) };
            self.fb.fill(x, y, w, h, col);
            // a little taller to click than to see
            self.doc_chips.push(ChipHit { x0: x, x1: x + w, y0: y - 2, h: h + 4, close: None, doc: n.doc, view: n.view.clone() });
            return;
        }
        if shown {
            self.fb.fill(x, y, w, h, rgb(70, 70, 70));
        } else if hot {
            self.fb.fill(x, y, w, h, rgb(35, 35, 35));
        }
        self.fb.rect(x, y, w, h, if on_path { DIM } else { BAR_LINE }, 1);
        // Pd's iolet stubs: an inlet on top for a subpatch, an outlet below when it has kids
        if !root {
            self.fb.fill(x, y, 7, 2, DIM);
        }
        if !n.kids.is_empty() {
            self.fb.fill(x, y + h - 2, 7, 2, DIM);
        }
        let ty = y + (h - LH) / 2;
        let col = if shown || on_path { FG } else if root && d.dirty { SEL } else { DIM };
        self.font.text(&mut self.fb, x + CW, ty, &n.label, col, 1);
        let mut close = None;
        if root {
            let cx = x + w - 2 * CW;
            let xhot = hot && self.mouse.0 >= cx - 3;
            self.font.text(&mut self.fb, cx, ty, "x", if xhot { SEL } else { DIM }, 1);
            close = Some(cx - 3);
        }
        self.doc_chips.push(ChipHit { x0: x, x1: x + w, y0: y, h, close, doc: n.doc, view: n.view.clone() });
    }

    /// A chip's subtree at x on `level`: the chip, its children beside each other on the
    /// level below, joined by cords from its outlet to their inlets.  Returns the width.
    fn draw_tree(&mut self, n: &TreeNode, x: i32, level: usize, rows: &[(i32, i32)]) -> i32 {
        let mut cx = x;
        let mut inlets = vec![];
        if level + 1 < rows.len() {
            for k in &n.kids {
                inlets.push(cx);
                cx += self.draw_tree(k, cx, level + 1, rows) + TREE_GAP;
            }
        }
        // cords with right-angle turns: down from the outlet, across, down into the inlet
        let (y, h) = rows[level];
        if let (Some(&last), Some(&(iy, _))) = (inlets.last(), rows.get(level + 1)) {
            let ox = x + 3;
            let oy = y + h;
            let mid = (oy + iy) / 2;
            self.fb.fill(ox, oy, 1, mid - oy + 1, DIM);
            self.fb.fill(ox, mid, last + 3 - ox + 1, 1, DIM);
            for ix in inlets {
                self.fb.fill(ix + 3, mid, 1, iy - mid, DIM);
            }
        }
        self.draw_chip(n, x, y, h);
        n.subtree_w()
    }

    /// The chip rows under the top bar: every open patch and its subpatches as a tree.
    fn draw_doc_row(&mut self) {
        if self.tab_rows == 0 {
            return;
        }
        let w = self.fb.w;
        let y0 = self.bar_h();
        let h = self.tree_h;
        self.fb.fill(0, y0, w, h, BAR);
        self.fb.fill(0, y0 + h - 1, w, 1, BAR_LINE);
        let tree = self.patch_tree();
        let rows: Vec<(i32, i32)> = self.tree_levels().into_iter().map(|(y, rh)| (y0 + y, rh)).collect();
        let total: i32 = tree.iter().map(|t| t.subtree_w() + 3 * TREE_GAP).sum::<i32>() + 6;
        self.tree_scroll = self.tree_scroll.clamp(0, (total - w).max(0));
        self.fb.set_clip(0, y0, w, h - 1);
        let mut x = 6 - self.tree_scroll;
        for t in &tree {
            x += self.draw_tree(t, x, 0, &rows) + 3 * TREE_GAP;
        }
        self.fb.no_clip();
        if total > w {
            // a thin bar shows where the rows are scrolled to (wheel to scroll)
            let bw = (w * w / total).max(20);
            let bx = (w - bw) * self.tree_scroll / (total - w).max(1);
            self.fb.fill(bx, y0 + h - 2, bw, 1, DIM);
        }
    }

    /// Is the pointer on the save diamond (at `dx`) in the top bar?
    fn on_diamond(m: (i32, i32), dx: i32) -> bool {
        m.0 >= dx - 5 && m.0 < dx + SAVE_W + 5
    }

    /// The save indicator: a 1:2 diamond, hollow when saved, filled when there are unsaved changes.
    /// The top bar's right side, laid out right to left: the toggle / DSP buttons (x, width,
    /// label, on, what), the zoom text's x and the save diamond's x.
    fn bar_layout(&self, _e: &Engine) -> (Vec<(i32, i32, &'static str, bool, BarBtn)>, i32, i32) {
        let w = self.fb.w;
        // the diamond: as far from the window edge as from the zoom text
        let dx = w - BAR_GAP - SAVE_W;
        // battery, date and time between the zoom text and the diamond
        let zx = Self::cap_xs(dx).0 - BAR_GAP - self.info_w() - BAR_GAP - HELP_LABEL.len() as i32 * CW;
        let mut x = zx - BAR_GAP;
        let mut v = vec![];
        let items = [
            ("PCS+", self.pieces, BarBtn::Pieces),
            ("SPLIT", self.split, BarBtn::Split),
            ("SCOPE", self.scope, BarBtn::Scope),
            ("MAP", self.minimap, BarBtn::Map),
            ("CTRL", self.ctl.on, BarBtn::Ctl),
            ("HIST", self.hist, BarBtn::Hist),
            ("I/O", self.io.open, BarBtn::Io),
            ("GRID", self.grid, BarBtn::Grid),
            ("ROUTE", self.routing, BarBtn::Route),
        ];
        for (label, on, what) in items {
            let bw = label.len() as i32 * CW + 10;
            // a narrow window: drop what doesn't fit right of RUN / FILES / OBJ / INSP
            if x - bw < self.crumbs_x() + DSP_W + 8 {
                break;
            }
            x -= bw;
            v.push((x, bw, label, on, what));
            x -= 3;
        }
        v.reverse();
        (v, zx, dx)
    }

    fn draw_save_mark(&mut self, x: i32, dirty: bool) {
        let cx = x as f32 + SAVE_W as f32 / 2.0;
        let cy = (self.bar_h() - 1) as f32 / 2.0;
        if dirty {
            self.fb.diamond(cx, cy, 4.0, 8.0, SEL, true);
        } else {
            self.fb.diamond(cx, cy, 4.0, 8.0, DIM, false);
        }
    }

    /// The path of the shown canvas (click a part to go out to it), then the subpatches of
    /// this canvas as chips (click one to go in).  Stops before `limit`.
    /// The shown canvas's path: the patch, then each subpatch down to the shown one.
    fn path_parts(&self) -> Vec<(String, Vec<usize>)> {
        let d = &self.docs[self.cur];
        let mut parts = vec![(self.doc_name(self.cur), vec![])];
        let mut c = &d.root;
        for (k, &i) in d.view.iter().enumerate() {
            let b = &c.boxes[i];
            parts.push((sub_label(b), d.view[..=k].to_vec()));
            c = b.sub.as_deref().unwrap();
        }
        parts
    }

    fn draw_crumbs(&mut self, limit: i32, ty: i32) {
        let parts = self.path_parts();
        let d = &self.docs[self.cur];
        let mut c = &d.root;
        for &i in &d.view {
            c = c.boxes[i].sub.as_deref().unwrap();
        }
        let kids: Vec<(String, Vec<usize>)> = c
            .boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.sub.is_some() && ((b.kind == Kind::Sub && b.text.starts_with("pd")) || b.inst.abstraction))
            .map(|(i, b)| {
                let mut v = d.view.clone();
                v.push(i);
                (sub_label(b), v)
            })
            .collect();
        self.crumbs.clear();
        self.doc_chips.clear();
        self.close_x = None;
        let mut x = self.crumbs_x();
        let last = parts.len() - 1;
        for (k, (name, view)) in parts.into_iter().enumerate() {
            if k > 0 {
                self.font.text(&mut self.fb, x, ty, ">", DIM, 1);
                x += 2 * CW;
            }
            let wd = name.chars().count() as i32 * CW;
            if x + wd > limit {
                return;
            }
            self.font.text(&mut self.fb, x, ty, &name, if k == last { FG } else { DIM }, 1);
            if k != last {
                self.fb.fill(x, ty + LH - 2, wd, 1, BAR_LINE);
            }
            self.crumbs.push((x, x + wd, view));
            x += wd + CW;
            // the tree under the bar has its own x for each patch
            if k == 0 && self.tab_rows == 0 {
                // x: close this patch
                let hot = self.mouse.1 < self.bar_h() && self.mouse.0 >= x - 3 && self.mouse.0 < x + CW + 3;
                if hot {
                    self.fb.fill(x - 3, 4, CW + 6, self.bar_h() - 8, rgb(60, 60, 60));
                }
                self.font.text(&mut self.fb, x, ty, "x", if hot { SEL } else { DIM }, 1);
                self.close_x = Some((x - 3, x + CW + 3));
                x += 2 * CW;
            }
        }
        x += CW;
        if self.tab_rows > 0 {
            // the tree under the bar has them
            return;
        }
        for (name, view) in kids {
            let wd = (name.chars().count() as i32 + 2) * CW;
            if x + wd > limit {
                if x + 3 * CW <= limit {
                    self.font.text(&mut self.fb, x, ty, "...", DIM, 1);
                }
                return;
            }
            self.fb.rect(x, 4, wd, self.bar_h() - 8, BAR_LINE, 1);
            self.font.text(&mut self.fb, x + CW, ty, &name, DIM, 1);
            self.crumbs.push((x, x + wd, view));
            x += wd + 4;
        }
    }

    fn draw_console(&mut self) {
        let ch = self.con_h();
        let (w, h) = (self.fb.w, self.fb.h);
        self.fb.fill(0, h - ch, w, ch, CON_BG);
        self.fb.fill(0, h - ch, w, 1, BAR_LINE);
        let n = self.console.len();
        let first = n.saturating_sub(CON_LINES as usize);
        let lines: Vec<(String, Option<ObjId>)> = self.console[first..].to_vec();
        for (k, (l, src)) in lines.iter().enumerate() {
            let col = if l.starts_with("error") { ERR } else { FG };
            let y = h - ch + 4 + k as i32 * LH;
            self.font.text(&mut self.fb, 6, y, l, col, 1);
            if src.is_some() && l.starts_with("error") {
                // underlined: click to go to the object
                let tw = l.chars().count() as i32 * CW;
                self.fb.fill(6, y + LH - 2, tw, 1, BROKEN);
            }
        }
    }

    /// Console lines as popups stacked up from the bottom right corner, newest lowest.
    fn draw_toasts(&mut self) {
        let (w, h) = (self.fb.w, self.fb.h);
        let maxc = ((w * 6 / 10 - 16) / CW).max(10) as usize;
        // stack above the scope when it is showing
        let mut y = self.scope_rect().map(|r| r.1 - 6).unwrap_or(h - 8);
        let toasts = self.toasts.clone();
        self.toast_hits.clear();
        for (text, t0, src) in toasts.iter().rev() {
            let age = t0.elapsed();
            if age >= TOAST_LIFE {
                continue;
            }
            let left = TOAST_LIFE - age;
            let a = if left < TOAST_FADE { left.as_secs_f32() / TOAST_FADE.as_secs_f32() } else { 1.0 };
            let mut line: String = text.chars().take(maxc).collect();
            if text.chars().count() > maxc {
                line.pop();
                line.push('…');
            }
            let bw = line.chars().count() as i32 * CW + 16;
            let bh = LH + 8;
            y -= bh;
            if y < self.top() + 4 {
                break;
            }
            let x = w - bw - 8;
            let err = text.starts_with("error");
            if let (Some(id), true) = (src, err) {
                self.toast_hits.push(((x, y, bw, bh), *id));
            }
            self.fb.fill_alpha(x, y, bw, bh, rgb(28, 28, 28), 0.92 * a);
            // an error that knows its object: red edge (click it to go there)
            let edge = if err && src.is_some() { BROKEN } else if err { ERR } else { BAR_LINE };
            self.fb.fill_alpha(x, y, bw, 1, edge, a);
            self.fb.fill_alpha(x, y + bh - 1, bw, 1, edge, a);
            self.fb.fill_alpha(x, y, 1, bh, edge, a);
            self.fb.fill_alpha(x + bw - 1, y, 1, bh, edge, a);
            self.font.text_alpha(&mut self.fb, x + 8, y + 4, &line, if err { ERR } else { FG }, 1, a);
            y -= 6;
        }
    }

}

/// Keep the video subsystem referenced (text input lives on it).
impl Drop for Gui {
    fn drop(&mut self) {
        self.video.text_input().stop();
        if let Some((t, n)) = self.prof {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0 / n.max(1) as f64;
            eprintln!("gui: {} frames, {:.2} ms per draw (canvas {:.2}, upload {:.2}, present {:.2})", n, ms(t), ms(self.prof_parts[0]), ms(self.prof_parts[1]), ms(self.prof_parts[2]));
        }
        *CONSOLE.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

#[cfg(test)]
mod color_tests {
    use super::*;
    #[test]
    fn iem_colors() {
        assert_eq!(iem_color("#ff0000"), Some(0xff0000));
        assert_eq!(iem_color("-258049"), Some(0xfc0000));
        assert_eq!(iem_color("12"), Some(2105376));
        assert_eq!(iem_color("42"), Some(2105376));
        assert_eq!(iem_msg_color(&Atom::F(-8421505.0)), Some(0x808080));
        assert_eq!(iem_msg_color(&Atom::F(22.0)), Some(0));
        assert_eq!(luma(0x808080), rgb(128, 128, 128));
    }
}

/// The box that has the keys after a run-mode click, and what's been typed into it.
#[derive(Clone, Debug, Hash)]
pub(super) struct AtomType {
    pub idx: usize,
    pub buf: String,
    /// atom boxes: text editing has started (Pd activates the rtext on the first key)
    pub active: bool,
    /// atom boxes: double-clicked, editing the whole text (no "..." after it)
    pub replace: bool,
    /// double-clicked and nothing typed yet: the whole text is selected
    pub sel_all: bool,
    /// an [nbx] rather than an atom box
    pub nbx: bool,
    /// [nbx]: typing mode (Pd's x_change), toggled by clicking it
    pub change: bool,
}

impl AtomType {
    /// One key (backspace = '\u{8}'), filtered as Pd does: number boxes take only
    /// 0-9 . - + e E (a double-clicked box takes anything); [nbx] keeps 30 at most.
    fn key(&mut self, c: char, float: bool) {
        let printable = (c as u32) > 31 && c != '\u{7f}';
        let numeric = c.is_ascii_digit() || ".-+eE".contains(c);
        if self.nbx {
            if c == '\u{8}' {
                self.buf.pop();
            } else if numeric && self.buf.len() < 30 {
                self.buf.push(c);
            }
            return;
        }
        if self.replace {
            // double-clicked: the whole text starts selected, so the first key replaces it
            if self.sel_all {
                self.buf.clear();
                self.sel_all = false;
                if c == '\u{8}' {
                    return;
                }
            }
            if c == '\u{8}' {
                self.buf.pop();
            } else if printable {
                self.buf.push(c);
            }
            return;
        }
        self.active = true;
        if c == '\u{8}' {
            self.buf.pop();
        } else if if float { numeric } else { printable } {
            self.buf.push(c);
        }
    }
}

/// C's atof: the longest leading number ("12abc" = 12, "-" or "" = 0).
fn c_atof(s: &str) -> f32 {
    let s = s.trim_start();
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let mut digits = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return 0.0;
    }
    let mut end = i;
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let k = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > k {
            end = j;
        }
    }
    s[..end].parse::<f64>().map(|v| v as f32).unwrap_or(0.0)
}

const CUR_ARROW: usize = 0;
const CUR_HAND: usize = 1;
const CUR_LR: usize = 4;
const CUR_CIRCLE: usize = 5;
const CUR_X: usize = 6;
const CUR_DIAG: usize = 7;
const CUR_GHOST: usize = 8;

/// How long a box that raised an error keeps its red outline.
const ERR_FLASH: Duration = Duration::from_secs(4);

/// Is engine object `id` this box's, or inside its subpatch / abstraction?
fn box_has_obj(b: &BoxD, id: ObjId) -> bool {
    b.inst.main == Some(id) || b.inst.objs.contains(&id) || b.sub.as_ref().is_some_and(|s| s.boxes.iter().any(|x| box_has_obj(x, id)))
}

/// Where object `id` is in canvas `c`: the path of subpatch boxes down to it, and its box.
fn find_obj(c: &CanvasD, id: ObjId, path: &mut Vec<usize>) -> Option<usize> {
    for (i, b) in c.boxes.iter().enumerate() {
        if b.inst.main == Some(id) || b.inst.objs.contains(&id) {
            return Some(i);
        }
        if let Some(sub) = &b.sub {
            path.push(i);
            if let Some(j) = find_obj(sub, id, path) {
                return Some(j);
            }
            path.pop();
        }
    }
    None
}

/// An arrow pointer at 50% opacity: black, outlined in white, hot spot at the tip.
fn ghost_arrow() -> Option<Cursor> {
    let (w, h) = (16i32, 22i32);
    let inside = |x: i32, y: i32| {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let head = x >= 0.0 && x <= 0.72 * y && y <= 15.0 - 0.45 * x;
        let stem = y >= 11.0 && y <= 20.0 && {
            let c = x - 0.45 * (y - 11.0);
            (3.0..=6.0).contains(&c)
        };
        head || stem
    };
    let mut surf = sdl2::surface::Surface::new(w as u32, h as u32, PixelFormatEnum::RGBA32).ok()?;
    let pitch = surf.pitch() as usize;
    surf.with_lock_mut(|px| {
        for y in 0..h {
            for x in 0..w {
                let c: [u8; 4] = if inside(x, y) {
                    let edge = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|(dx, dy)| !inside(x + dx, y + dy));
                    if edge { [255, 255, 255, 128] } else { [0, 0, 0, 128] }
                } else {
                    [0, 0, 0, 0]
                };
                let i = y as usize * pitch + x as usize * 4;
                px[i..i + 4].copy_from_slice(&c);
            }
        }
    });
    Cursor::from_surface(surf, 0, 0).ok()
}

/// A 16x16 cursor from a shape (pixel centres x, y in 0..16): black, outlined in white so it
/// shows on the dark canvas.  Hot spot in the middle.
fn bitmap_cursor(shape: impl Fn(f32, f32) -> bool) -> Option<Cursor> {
    let on = |x: i32, y: i32| (0..16).contains(&x) && (0..16).contains(&y) && shape(x as f32, y as f32);
    let (mut data, mut mask) = ([0u8; 32], [0u8; 32]);
    for y in 0..16 {
        for x in 0..16 {
            let bit = 0x80u8 >> (x % 8);
            let i = (y * 2 + x / 8) as usize;
            let edge = (-1..=1).any(|dy| (-1..=1).any(|dx| on(x + dx, y + dy)));
            if on(x, y) {
                data[i] |= bit;
            }
            if edge {
                mask[i] |= bit;
            }
        }
    }
    Cursor::new(&data, &mask, 16, 16, 7, 7).ok()
}
