//! The patch editor: an SDL2 window onto the running engine, with Pd-style
//! edit and run modes.  It runs on the engine thread, between scheduler ticks.

pub mod browser;
pub mod help;
pub mod doc;
pub mod gauges;
pub mod history;
pub mod hover;
pub mod iopanel;
pub mod route;
pub mod draw;
pub mod inspector;
pub mod minimap;
pub mod scope;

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
const CON_LINES: i32 = 7;
const IOW: i32 = 7;
const IOH: i32 = 3;
const FRAME: Duration = Duration::from_millis(16);
/// how long a cord glows after carrying a message
const FLASH: Duration = Duration::from_millis(250);
/// console popups: shown this long, fading out over the last TOAST_FADE
const TOAST_LIFE: Duration = Duration::from_secs(10);
const TOAST_FADE: Duration = Duration::from_secs(3);
const TOAST_MAX: usize = 8;

const BG: Color = rgb(0, 0, 0);
const FG: Color = rgb(255, 255, 255);
// greyscale only (the user's choice): things are told apart by brightness
const SEL: Color = rgb(185, 185, 185);
const BROKEN: Color = rgb(150, 150, 150);
const BAR: Color = rgb(24, 24, 24);
const BAR_LINE: Color = rgb(70, 70, 70);
const DIM: Color = rgb(125, 125, 125);
const ON: Color = rgb(225, 225, 225);
const CON_BG: Color = rgb(14, 14, 14);
const ERR: Color = rgb(200, 200, 200);
/// text on SEL / ON fills
const BADGE_TEXT: Color = rgb(0, 0, 0);

const IEM: &[&str] = &["bng", "tgl", "nbx", "hsl", "vsl", "hradio", "vradio", "hdl", "vdl", "vu", "cnv", "my_canvas", "knob"];

const HELP: &[&str] = &[
    "rpd patch editor",
    "",
    "Ctrl+E        edit mode on/off        Ctrl+click   use a box while editing",
    "Ctrl+1        object box              Ctrl+2       message box",
    "Ctrl+3        number box              Ctrl+4       symbol box",
    "Ctrl+5        comment                 Ctrl+Shift+L list box",
    "Ctrl+Shift+B  bang   T toggle   N number2   J hslider   V vslider",
    "              I hradio   D vradio   U vu   C canvas   A array",
    "drag outlet   make a cord             click cord   select it",
    "double-click  edit a box's text       Enter        finish typing (Shift+Enter: newline)",
    "Del/Backspace delete selection        arrows       nudge (Shift: 10)",
    "Ctrl+D        duplicate               Ctrl+C/X/V   copy / cut / paste",
    "Ctrl+A        select all              Ctrl+= / -   zoom in / out",
    "Ctrl+/        DSP on                  Ctrl+.       DSP off",
    "Ctrl+S        save        Ctrl+Shift+S save as     Ctrl+O open   Ctrl+N new",
    "Ctrl+W        close subpatch / patch  Ctrl+Tab     next patch    Ctrl+Q quit",
    "Ctrl+I / right-click  inspector: properties of the selected box (Enter applies, Tab next)",
    "Ctrl+M        minimap on/off (click or drag on it to move the view)",
    "Ctrl+K        dac~ scope on/off (bottom right)",
    "              SCOPE / MAP / INSP / DSP / EDIT in the top bar are buttons too",
    "top bar path  click a parent to go out, a subpatch chip to go in",
    "diamond       top right: hollow = saved, filled = unsaved changes (click to save)",
    "Ctrl+R        console history panel   wheel        scroll (Shift: sideways)",
    "Ctrl+Z        undo     Ctrl+Shift+Z / Ctrl+Y redo   (every edit is kept in a history tree)",
    "Ctrl+H        history panel: click a state to go there, a branch tag to switch branch",
    "Ctrl+,        audio & MIDI settings (devices, rate, buffer, channels, MIDI ports)",
    "triangle in the top-left corner: hide / show the top bar",
    "Ctrl+Shift+O  object list sidebar: click to place, ? opens the help patch",
    "Ctrl+Shift+H  help patch of the selected box (from the Pd installation)",
    "Ctrl+Shift+F  files sidebar: browse, open patches, click a sound to hear it, WAV converts",
    "Ctrl+G        snap boxes to a 10 px grid when moving and placing them",
    "Ctrl+J        route cords around boxes on/off (on: blocked cords go around)",
    "Ctrl+B        new branch at this state (editing after an undo forks a branch by itself)",
    "              (otherwise messages pop up bottom right for 10 s)",
    "",
    "run mode: click messages, bangs, toggles, subpatches; drag numbers and sliders;",
    "click a number box and type a value + Enter; drag in an array graph to draw.",
];

struct DocFile {
    path: PathBuf,
    root: CanvasD,
    view: Vec<usize>,
    dirty: bool,
    untitled: bool,
    hist: history::History,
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

enum Drag {
    None,
    Move { last: (i32, i32) },
    Rubber { a: (i32, i32), b: (i32, i32) },
    Connect { src: usize, outlet: usize, to: (i32, i32) },
    Value { idx: usize, y0: i32, v0: f32, moved: bool, kind: VKind },
    Draw { idx: usize, last: (i32, i32) },
    Pan { last: (i32, i32) },
    /// dragging on the minimap
    Map,
}

struct TextEdit {
    idx: usize,
    text: Vec<char>,
    cur: usize,
    fresh: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum PromptKind {
    SaveAs,
    Open,
    Branch,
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
    cursors: Vec<Cursor>,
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
    console: Vec<String>,
    show_console: bool,
    /// recent console lines shown as popups at the bottom right
    toasts: Vec<(String, Instant)>,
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
    msg_flash: HashMap<ObjId, Instant>,
    atom_type: Option<(usize, String)>,
    autopatch: Option<usize>,
    clipboard: String,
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
    /// the x after the patch name in the top bar (closes the patch): its x range
    close_x: Option<(i32, i32)>,
    /// history panel shown
    hist: bool,
    /// branch tags drawn in the history panel: (x, y, w, branch)
    hist_tags: Vec<(i32, i32, i32, usize)>,
    /// an input that may have edited the patch arrived: check for a new history node
    hist_pend: bool,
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
}

/// Test hook: RPD_GUI_SCRIPT=<file> drives the editor from a list of commands
/// (`key ctrl+1`, `type osc~ 440`, `click x y`, `ctrlclick x y`, `dclick x y`,
/// `drag x0 y0 x1 y1`, `move x y`, `wait frames`, `snap file.ppm`, `quit`), one per frame.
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

fn parse_color(s: &str) -> Option<Color> {
    let h = s.strip_prefix('#')?;
    let v = u32::from_str_radix(h, 16).ok()?;
    // patch colours are shown as their grey (luma)
    let (r, g, b) = ((v >> 16) & 255, (v >> 8) & 255, v & 255);
    let y = ((r * 299 + g * 587 + b * 114) / 1000) as u8;
    Some(rgb(y, y, y))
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
        let window = video.window("rpd", 900, 650).resizable().position_centered().build().map_err(|e| e.to_string())?;
        let frame_dt = refresh_interval(&window);
        // light up cords as messages pass
        e.w.cord_log = Some(vec![]);
        let canvas = window.into_canvas().build().map_err(|e| e.to_string())?;
        let tc = canvas.texture_creator();
        let (w, h) = canvas.output_size()?;
        let tex = tc.create_texture_streaming(PixelFormatEnum::ARGB8888, w, h).map_err(|e| e.to_string())?;
        let pump = sdl.event_pump()?;
        video.text_input().start();
        let cursors = [SystemCursor::Arrow, SystemCursor::Hand, SystemCursor::Crosshair, SystemCursor::SizeAll]
            .iter()
            .filter_map(|c| Cursor::from_system(*c).ok())
            .collect();
        let font = Font::load()?;
        let mut g = Gui {
            _sdl: sdl,
            video,
            canvas,
            tc,
            tex,
            pump,
            cursors,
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
            console: vec![],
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
            msg_flash: HashMap::new(),
            atom_type: None,
            autopatch: None,
            clipboard: String::new(),
            untitled_n: 0,
            title: String::new(),
            quit: false,
            prof: std::env::var_os("RPD_GUI_PROFILE").map(|_| (Duration::ZERO, 0)),
            prof_parts: [Duration::ZERO; 3],
            dirty: true,
            sig: 0,
            crumbs: vec![],
            close_x: None,
            hist: false,
            hist_tags: vec![],
            hist_pend: false,
            insp_size: (0, 0),
            gop: None,
            inner_draw: false,
            gauges: gauges::Gauges::default(),
            routing: true,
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
            script: std::env::var("RPD_GUI_SCRIPT").ok().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Script {
                lines: t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect(),
                pos: 0,
                wait: 0,
                last: Instant::now(),
            }),
        };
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
                self.docs.push(DocFile { path: p, root, view: vec![], dirty: false, untitled: false, hist });
                self.switch(self.docs.len() - 1);
            }
            Err(err) => e.w.error(&err),
        }
    }

    fn new_doc(&mut self, e: &mut Engine) {
        self.untitled_n += 1;
        let path = std::env::current_dir().unwrap_or_default().join(format!("Untitled-{}.pd", self.untitled_n));
        let mut root = CanvasD::new_root();
        start_root(e, &mut root, &path);
        instantiate(e, &mut root, 0);
        let mut text = String::new();
        save_canvas(&root, &mut text);
        let hist = history::History::new(text);
        self.docs.push(DocFile { path, root, view: vec![], dirty: false, untitled: true, hist });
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
            e.canvases[ec].name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            d.path = p;
            d.untitled = false;
        }
        let (w, h) = self.canvas.output_size().unwrap_or((800, 600));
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
    fn left(&self) -> i32 {
        if self.files.open {
            browser::SIDE_W
        } else {
            0
        }
    }

    fn in_canvas(&self, m: (i32, i32)) -> bool {
        m.1 >= self.top() && m.1 < self.fb.h - self.con_h() && m.0 >= self.left() && !self.in_minimap(m)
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

    fn hit_box(&self, c: &CanvasD, p: (i32, i32), e: &Engine) -> Option<usize> {
        (0..c.boxes.len()).rev().find(|&i| self.geo(c, i, e).map(|g| g.contains(p)).unwrap_or(false))
    }

    fn hit_outlet(&self, c: &CanvasD, p: (i32, i32), e: &Engine) -> Option<(usize, usize)> {
        for i in (0..c.boxes.len()).rev() {
            let Some(g) = self.geo(c, i, e) else { continue };
            if !g.contains(p) {
                continue;
            }
            if g.nout == 0 || p.1 < g.y + g.h - IOH - 2 {
                return None;
            }
            let k = (0..g.nout).min_by_key(|&k| (g.io_x(k, g.nout) + IOW / 2 - p.0).abs())?;
            if (g.io_x(k, g.nout) + IOW / 2 - p.0).abs() <= IOW {
                return Some((i, k));
            }
            return None;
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
                if d <= 3.0 {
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
        let rects: Vec<Option<route::Rect>> = geos.iter().map(|g| g.as_ref().map(|g| (g.x, g.y, g.x + g.w, g.y + g.h))).collect();
        let paths: Vec<Vec<(i32, i32)>> = c
            .conns
            .iter()
            .map(|&cn| {
                let (Some(Some(ga)), Some(Some(gb))) = (geos.get(cn.0), geos.get(cn.2)) else { return vec![] };
                let a = (ga.io_x(cn.1, ga.nout) + IOW / 2, ga.y + ga.h);
                let b = (gb.io_x(cn.3, gb.nin) + IOW / 2, gb.y);
                if !self.routing {
                    return vec![a, b];
                }
                let obstacles: Vec<route::Rect> = rects.iter().enumerate().filter(|(i, _)| *i != cn.0 && *i != cn.2).filter_map(|(_, r)| *r).collect();
                let own: Vec<route::Rect> = [cn.0, cn.2].iter().filter_map(|&i| rects.get(i).copied().flatten()).collect();
                route::route(a, b, &obstacles, &own)
            })
            .collect();
        let paths = std::rc::Rc::new(paths);
        *self.routes.borrow_mut() = (key, paths.clone());
        paths
    }

    fn is_sig_conn(c: &CanvasD, cn: Conn, e: &Engine) -> bool {
        c.boxes.get(cn.0).and_then(|b| b.inst.outs.get(cn.1)).map(|&(id, k)| e.obj_ref(id).is_some() && e.is_sig_out(id, k)).unwrap_or(false)
    }

    // ------------------------------------------------------------ main loop hook

    /// Handle events and redraw when due.  false once the user has quit.
    pub fn frame(&mut self, e: &mut Engine) -> bool {
        let evs: Vec<Event> = self.pump.poll_iter().collect();
        if let Some(log) = &mut e.w.cord_log {
            if !log.is_empty() {
                let now = Instant::now();
                for k in log.drain(..) {
                    self.flashes.insert(k, now);
                }
            }
        }
        self.flashes.retain(|_, t| t.elapsed() < FLASH);
        if self.files.open || e.w.preview.is_some() {
            self.browser_poll(e);
        }
        if !evs.is_empty() || self.io.poll() {
            self.dirty = true;
        }
        for ev in evs {
            self.event(e, ev);
            if self.quit {
                return false;
            }
        }
        if e.w.quit {
            return false;
        }
        let mut fresh = vec![];
        if let Some(v) = CONSOLE.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            fresh.append(v);
        }
        if !fresh.is_empty() {
            let now = Instant::now();
            let skip = fresh.len().saturating_sub(TOAST_MAX);
            self.toasts.extend(fresh.iter().skip(skip).map(|l| (l.clone(), now)));
            let n = self.toasts.len();
            if n > TOAST_MAX {
                self.toasts.drain(..n - TOAST_MAX);
            }
            self.console.append(&mut fresh);
        }
        self.toasts.retain(|t| t.1.elapsed() < TOAST_LIFE);
        if self.console.len() > 1000 {
            self.console.drain(..self.console.len() - 1000);
        }
        if self.script.is_some() {
            self.run_script(e);
            self.hist_pend = true;
            if self.quit {
                return false;
            }
        }
        if std::mem::take(&mut self.hist_pend) {
            self.hist_check();
        }
        if self.gauges.update() {
            self.dirty = true;
        }
        if self.last_draw.elapsed() >= self.frame_dt {
            let sig = self.signature(e);
            if !self.dirty && sig == self.sig {
                return true;
            }
            self.dirty = false;
            self.sig = sig;
            self.last_draw = Instant::now();
            self.draw(e);
            if let Some((t, n)) = &mut self.prof {
                *t += self.last_draw.elapsed();
                *n += 1;
            }
        }
        true
    }

    /// A hash of what the current view shows that can change without input:
    /// GUI values, arrays, DSP state, console, flashes.
    fn signature(&self, e: &Engine) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        e.w.dsp_on.hash(&mut h);
        (self.bar, self.grid, self.routing).hash(&mut h);
        if self.mouse.1 < self.top() {
            self.mouse.hash(&mut h);
        }
        if self.files.open {
            (self.files.busy(), self.in_browser(self.mouse), self.files.tab).hash(&mut h);
            if self.in_browser(self.mouse) {
                self.mouse.hash(&mut h);
            }
        }
        // a playing preview moves its progress bar
        if e.w.preview.is_some() || self.files.busy() {
            Instant::now().hash(&mut h);
        }
        // glowing cords fade frame by frame
        if !self.flashes.is_empty() {
            Instant::now().hash(&mut h);
        }
        if self.scope && e.w.dsp_on {
            // the scope moves while DSP runs
            Instant::now().hash(&mut h);
        }
        self.console.len().hash(&mut h);
        self.hover_ready().hash(&mut h);
        if self.io.open {
            (self.io_status.underruns(), self.io_status.period_frames(), self.io.is_scanning()).hash(&mut h);
        }
        // popups that are fading (or just expired) need a frame each
        self.toasts.len().hash(&mut h);
        if !self.show_console && self.toasts.iter().any(|t| t.1.elapsed() > TOAST_LIFE - TOAST_FADE) {
            Instant::now().hash(&mut h);
        }
        let now = Instant::now();
        let flashing = self.msg_flash.values().any(|t| now - *t < Duration::from_millis(250))
            || self.bang_seen.values().any(|(_, t)| now - *t < Duration::from_millis(1100));
        if flashing {
            now.hash(&mut h);
        }
        let c = self.cv();
        for b in &c.boxes {
            if let Some(v) = b.inst.main.and_then(|id| e.obj_ref(id)).and_then(|o| o.gui_value()) {
                for a in v {
                    match a {
                        Atom::F(f) => f.to_bits().hash(&mut h),
                        Atom::S(s) => s.hash(&mut h),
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
            "click" | "ctrlclick" | "dclick" | "shiftclick" => {
                let p = (at(0), at(1));
                self.motion(e, p);
                self.shift = cmd == "shiftclick";
                self.down(e, p, if cmd == "dclick" { 2 } else { 1 }, cmd == "ctrlclick");
                self.up(e, p);
                self.shift = false;
            }
            "drag" => {
                let (a, b) = ((at(0), at(1)), (at(2), at(3)));
                self.motion(e, a);
                self.down(e, a, 1, false);
                self.motion(e, ((a.0 + b.0) / 2, (a.1 + b.1) / 2));
                self.motion(e, b);
                self.up(e, b);
            }
            "move" => self.motion(e, (at(0), at(1))),
            "rclick" => self.right_click(e, (at(0), at(1))),
            "wait" => {
                if let Some(sc) = &mut self.script {
                    sc.wait = at(0).max(0) as u32;
                }
            }
            "snap" => {
                self.draw(e);
                let mut out = format!("P6 {} {} 255\n", self.fb.w, self.fb.h).into_bytes();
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

    fn event(&mut self, e: &mut Engine, ev: Event) {
        match ev {
            Event::Quit { .. } => self.try_quit(e),
            Event::Window { win_event: WindowEvent::Moved(..), .. } => {
                self.frame_dt = refresh_interval(self.canvas.window());
            }
            Event::Window { win_event: WindowEvent::SizeChanged(..), .. } | Event::Window { win_event: WindowEvent::Resized(..), .. } => {
                if let Ok((w, h)) = self.canvas.output_size() {
                    if w as i32 != self.fb.w || h as i32 != self.fb.h {
                        self.fb.resize(w as i32, h as i32);
                        if let Ok(t) = self.tc.create_texture_streaming(PixelFormatEnum::ARGB8888, w, h) {
                            self.tex = t;
                        }
                    }
                }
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
            Event::MouseWheel { y, .. } if self.in_io(self.mouse) => self.io.wheel(-y),
            Event::MouseWheel { y, .. } if self.in_history(self.mouse) => self.history_wheel(-y),
            Event::MouseWheel { y, .. } if self.in_browser(self.mouse) => self.browser_wheel(-y),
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
            Event::KeyDown { keycode: Some(k), keymod, .. } => {
                self.key(e, k, keymod);
                self.hist_pend = true;
            }
            _ => {}
        }
    }

    fn mod_state(&self) -> u16 {
        // SAFETY: plain query of SDL's keyboard state
        unsafe { sdl2::sys::SDL_GetModState() as u16 }
    }

    fn set_cursor(&mut self, k: usize) {
        if k != self.cursor && k < self.cursors.len() {
            self.cursors[k].set();
            self.cursor = k;
        }
    }

    fn motion(&mut self, e: &mut Engine, m: (i32, i32)) {
        self.mouse = m;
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
                    self.drag = Drag::Move { last: p };
                } else {
                    self.drag = Drag::Move { last };
                }
            }
            Drag::Rubber { a, .. } => self.drag = Drag::Rubber { a, b: p },
            Drag::Connect { src, outlet, .. } => self.drag = Drag::Connect { src, outlet, to: p },
            d @ (Drag::Value { .. } | Drag::Draw { .. }) => {
                self.drag = d;
                self.drag_inner(e, p);
            }
            Drag::Map => {
                self.minimap_jump(m);
                self.drag = Drag::Map;
            }
            Drag::Pan { last } => {
                let z = self.z;
                let c = cvm(&mut self.docs, self.cur);
                c.scroll.0 -= (m.0 - last.0) / z;
                c.scroll.1 -= (m.1 - last.1) / z;
                self.drag = Drag::Pan { last: (last.0 + (m.0 - last.0) / z * z, last.1 + (m.1 - last.1) / z * z) };
            }
            Drag::None => {
                let hit = if self.in_canvas(m) && !self.in_panel(m) && !self.in_history(m) { self.hit_box(self.cv(), p, e) } else { None };
                self.track_hover(hit);
                // hover cursor
                let c = self.cv();
                let k = if !self.in_canvas(m) {
                    0
                } else if self.edit {
                    if self.hit_outlet(c, p, e).is_some() {
                        2
                    } else {
                        0
                    }
                } else if self.hit_box(c, p, e).map(|i| c.boxes[i].kind != Kind::Text).unwrap_or(false) {
                    1
                } else {
                    0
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
        match self.hit_box(self.cv(), p, e) {
            Some(i) => self.sel = vec![i],
            None => self.sel.clear(),
        }
        self.sel_conn = None;
        self.insp = true;
    }

    fn down(&mut self, e: &mut Engine, m: (i32, i32), clicks: u8, ctrl: bool) {
        self.mouse = m;
        self.hover = None;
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
        self.atom_type = None;
        let p = self.to_patch(m);
        if !self.edit || ctrl {
            self.finish_edit(e);
            let hit = self.hit_box(self.cv(), p, e);
            if let Some(i) = hit {
                if self.cv().boxes[i].gop().is_some() {
                    self.gop_click(e, i, p);
                } else {
                    self.run_click(e, i, p);
                }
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
                    // place the text cursor
                    let g = self.geo(self.cv(), i, e).unwrap();
                    let maxc = self.cv().boxes[i].width.unwrap_or(60).max(1) as usize;
                    let t = self.te.as_mut().unwrap();
                    let lines = wrap(&t.text, maxc);
                    let li = (((p.1 - g.y - 1) / LH).max(0) as usize).min(lines.len() - 1);
                    let col = ((p.0 - g.x - 2 + CW / 2) / CW).max(0) as usize;
                    t.cur = (lines[li].0 + col).min(lines[li].1);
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

    fn down_on_box(&mut self, _e: &mut Engine, i: usize, p: (i32, i32), clicks: u8) {
        self.sel_conn = None;
        let kind = self.cv().boxes[i].kind;
        let editable = matches!(kind, Kind::Obj | Kind::Msg | Kind::Text) || (kind == Kind::Sub && self.cv().boxes[i].text.starts_with("pd"));
        if clicks >= 2 && editable {
            self.sel = vec![i];
            let text: Vec<char> = self.cv().boxes[i].text.chars().collect();
            let n = text.len();
            self.te = Some(TextEdit { idx: i, text, cur: n, fresh: false });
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
                self.drag = Drag::Value { idx, y0, v0, moved: true, kind };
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
        let p = self.to_patch(m);
        if self.gop.take().is_some() {
            self.drag = Drag::None;
            return;
        }
        match std::mem::replace(&mut self.drag, Drag::None) {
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
                let c = self.cv();
                if let Some(dst) = self.hit_box(c, p, e) {
                    if let Some(g) = self.geo(c, dst, e) {
                        if g.nin > 0 && dst != src {
                            let k = (0..g.nin).min_by_key(|&k| (g.io_x(k, g.nin) + IOW / 2 - p.0).abs()).unwrap();
                            let c = cvm(&mut self.docs, self.cur);
                            if c.connect(e, (src, outlet, dst, k)) {
                                self.docs[self.cur].dirty = true;
                            }
                        }
                    }
                }
            }
            Drag::Value { idx, moved: false, kind: VKind::Atom, .. } => {
                self.atom_type = Some((idx, String::new()));
            }
            _ => {}
        }
    }

    fn bar_click(&mut self, e: &mut Engine, m: (i32, i32)) {
        let w = self.fb.w;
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
        if m.0 >= w - 26 {
            if self.docs[self.cur].untitled {
                self.start_prompt(PromptKind::SaveAs);
            } else {
                self.save(e, None);
            }
        } else if m.0 >= 62 && m.0 < 110 {
            self.sidebar(e, browser::Tab::Files);
        } else if m.0 >= 114 && m.0 < 148 {
            self.sidebar(e, browser::Tab::Objects);
        } else if m.0 < 60 {
            self.set_edit(e, !self.edit);
        } else if m.0 > w - 190 && m.0 < w - 110 {
            e.set_dsp(!e.w.dsp_on);
        } else if m.0 > w - 248 && m.0 < w - 198 {
            self.insp_commit(e);
            self.insp = !self.insp;
        } else if m.0 > w - 298 && m.0 < w - 254 {
            self.minimap = !self.minimap;
        } else if m.0 > w - 582 && m.0 < w - 532 {
            self.routing = !self.routing;
        } else if m.0 > w - 526 && m.0 < w - 476 {
            self.grid = !self.grid;
        } else if m.0 > w - 470 && m.0 < w - 420 {
            self.io_toggle();
        } else if m.0 > w - 414 && m.0 < w - 364 {
            self.hist = !self.hist;
        } else if m.0 > w - 358 && m.0 < w - 304 {
            self.scope = !self.scope;
            e.w.scope_on = self.scope;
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
            Kind::Float | Kind::List => {
                let v0 = self.gui_float(e, i);
                self.drag = Drag::Value { idx: i, y0: p.1, v0, moved: false, kind: VKind::Atom };
            }
            Kind::Symbol => self.atom_type = Some((i, String::new())),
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
                        self.value_drag(e, i, p.1, 0.0, kind, p);
                        self.drag = Drag::Value { idx: i, y0: p.1, v0: 0.0, moved: false, kind };
                    }
                    "nbx" | "knob" => {
                        let v0 = self.gui_float(e, i);
                        let kind = if name == "nbx" { VKind::Nbx } else { VKind::Knob };
                        self.drag = Drag::Value { idx: i, y0: p.1, v0, moved: false, kind };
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
                let (lo, hi) = (arg(&a, 2, 0.0), arg(&a, 3, 127.0));
                let t = if kind == VKind::HSlider {
                    (p.0 - g.x) as f32 / (g.w - 1).max(1) as f32
                } else {
                    (g.y + g.h - 1 - p.1) as f32 / (g.h - 1).max(1) as f32
                };
                lo + (hi - lo) * t.clamp(0.0, 1.0)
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
            self.touched(e);
            return;
        }
        let was_sub = kind == Kind::Sub;
        if c.boxes[i].text != text || !c.boxes[i].inst.ok {
            c.retext(e, i, &text);
            if let Some(src) = self.autopatch.take() {
                let c = cvm(&mut self.docs, self.cur);
                if src < c.boxes.len() && !c.boxes[src].inst.outs.is_empty() && !c.boxes[i].inst.ins.is_empty() {
                    c.connect(e, (src, 0, i, 0));
                }
            }
            self.touched(e);
            let c = cvm(&mut self.docs, self.cur);
            if !was_sub && c.boxes[i].kind == Kind::Sub {
                // a new [pd] opens, as in Pd
                self.docs[self.cur].view.push(i);
                self.reset_view_state();
            }
        }
        self.autopatch = None;
    }

    fn text_input(&mut self, _e: &mut Engine, s: &str) {
        if self.io_text(s) {
            return;
        }
        if let Some((_, t)) = &mut self.prompt {
            t.push_str(s);
            return;
        }
        if let Some((_, t)) = &mut self.insp_edit {
            t.push_str(s);
            return;
        }
        if let Some(t) = &mut self.te {
            for ch in s.chars() {
                t.text.insert(t.cur, ch);
                t.cur += 1;
            }
            return;
        }
        if let Some((_, t)) = &mut self.atom_type {
            t.push_str(s);
        }
    }

    fn commit_atom(&mut self, e: &mut Engine) {
        let Some((i, t)) = self.atom_type.take() else { return };
        let b = &self.cv().boxes[i];
        let Some(id) = b.inst.main else { return };
        let m = match b.kind {
            Kind::Float => {
                let Ok(v) = t.trim().parse::<f32>() else { return };
                Msg::float(v)
            }
            Kind::Symbol => Msg::symbol(sym(t.trim())),
            _ => Msg::list(expand(&parse_text(&t), &[])),
        };
        e.deliver(id, 0, m);
    }

    // ------------------------------------------------------------ keys

    fn key(&mut self, e: &mut Engine, k: Keycode, km: Mod) {
        let ctrl = km.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD | Mod::LGUIMOD | Mod::RGUIMOD);
        let shift = km.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
        self.shift = shift;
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
        if self.insp_edit.is_some() && !ctrl && self.insp_key(e, k) {
            return;
        }
        if self.help && k == Keycode::Escape {
            self.help = false;
            return;
        }
        if let Some(t) = &mut self.te {
            if !ctrl {
                match k {
                    Keycode::Backspace => {
                        if t.cur > 0 {
                            t.cur -= 1;
                            t.text.remove(t.cur);
                        }
                    }
                    Keycode::Delete => {
                        if t.cur < t.text.len() {
                            t.text.remove(t.cur);
                        }
                    }
                    Keycode::Left => t.cur = t.cur.saturating_sub(1),
                    Keycode::Right => t.cur = (t.cur + 1).min(t.text.len()),
                    Keycode::Home => t.cur = 0,
                    Keycode::End => t.cur = t.text.len(),
                    Keycode::Return | Keycode::KpEnter => {
                        if shift {
                            t.text.insert(t.cur, '\n');
                            t.cur += 1;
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
                Keycode::Backspace => {
                    if let Some((_, t)) = &mut self.atom_type {
                        t.pop();
                    }
                }
                _ => {}
            }
            return;
        }
        if ctrl {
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
            (Keycode::Num4, _) => self.place_atom(e, Kind::Symbol),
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
            PromptKind::Branch => String::new(),
        };
        self.prompt = Some((kind, text));
    }

    fn run_prompt(&mut self, e: &mut Engine, kind: PromptKind, text: &str) {
        if text.is_empty() {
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
            std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest)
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
            PromptKind::Branch => {}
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
        self.te = Some(TextEdit { idx: i, text, cur: n, fresh: true });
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
        let ch = self.con_h();
        self.fb.set_clip(self.left(), self.top(), self.fb.w - self.left(), self.fb.h - self.top() - ch);
        if self.grid && self.edit {
            self.draw_grid();
        }
        let t0 = Instant::now();
        self.draw_canvas(e);
        self.prof_parts[0] += t0.elapsed();
        self.fb.no_clip();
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
        if self.insp {
            self.draw_inspector(e);
        }
        if self.hist {
            self.draw_history();
        }
        self.draw_hover(e);
        self.draw_io();
        self.draw_bar(e);
        if self.show_console {
            self.draw_console();
        } else {
            self.draw_toasts();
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
        let pitch = self.fb.w as usize * 4;
        let t1 = Instant::now();
        if self.tex.update(None, self.fb.bytes(), pitch).is_ok() {
            self.prof_parts[1] += t1.elapsed();
            let t2 = Instant::now();
            let _ = self.canvas.copy(&self.tex, None, None);
            self.canvas.present();
            self.prof_parts[2] += t2.elapsed();
        }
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
            let s = c.scroll;
            let ox = self.left();
            let tx = move |x: i32| (x - s.0) * z + ox;
            let ty = move |y: i32| (y - s.1) * z + top;
            let geos: Vec<Option<Geo>> = (0..c.boxes.len()).map(|i| self.geo(c, i, e)).collect();
            // cords
            let paths = self.cord_paths(c, e);
            for (k, &cn) in c.conns.iter().enumerate() {
                let Some(path) = paths.get(k) else { continue };
                let sig = Self::is_sig_conn(c, cn, e);
                let col = if self.sel_conn == Some(k) { SEL } else { FG };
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
                for s in path.windows(2) {
                    self.fb.line(tx(s[0].0) as f32, ty(s[0].1) as f32, tx(s[1].0) as f32, ty(s[1].1) as f32, col, w);
                }
            }
            for i in 0..c.boxes.len() {
                if let Some(g) = &geos[i] {
                    self.draw_box(e, c, i, g, &tx, &ty);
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
            Kind::Obj if iem_args(b).is_some() && editing.is_none() => {
                let (name, a) = iem_args(b).unwrap();
                let v = val.as_ref().and_then(|v| v.first()).map(|a| a.getf()).unwrap_or(0.0);
                self.draw_iem(&name, &a, &b.text, v, b.inst.main, x, y, w, h, col);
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
                        if b.inst.ok || text.is_empty() {
                            self.fb.rect(x, y, w, h, col, z);
                        } else {
                            self.fb.dashed_rect(x, y, w, h, if selected { SEL } else { BROKEN }, z);
                        }
                    }
                }
                let maxc = b.width.unwrap_or(60).max(1) as usize;
                let lines = wrap(&text, maxc);
                for (li, &(s, t)) in lines.iter().enumerate() {
                    let line: String = text[s..t].iter().collect();
                    self.font.text(&mut self.fb, x + 2 * z, y + (1 + li as i32 * LH) * z, &line, col, z);
                }
                if let Some(t) = editing {
                    let li = lines.iter().rposition(|&(s, _)| s <= t.cur).unwrap_or(0);
                    let col_i = (t.cur - lines[li].0) as i32;
                    self.fb.fill(x + (2 + col_i * CW) * z, y + (2 + li as i32 * LH) * z, z, (LH - 2) * z, SEL);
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
                let typing = self.atom_type.as_ref().filter(|a| a.0 == i).map(|a| format!("{}_", a.1));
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
                        for idx in (0..n).step_by(stride) {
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
    fn draw_iem(&mut self, name: &str, a: &[f32], text: &str, v: f32, main: Option<ObjId>, x: i32, y: i32, w: i32, h: i32, col: Color) {
        let z = self.z;
        let (xf, yf, wf, hf) = (x as f32, y as f32, w as f32, h as f32);
        match name {
            "cnv" | "my_canvas" => {
                let bg = text.split_whitespace().nth(11).and_then(parse_color).unwrap_or(rgb(224, 224, 224));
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
                self.font.text(&mut self.fb, x + tri + 2 * z, y + (h - LH * z) / 2, &s, col, z);
            }
            "hsl" | "vsl" => {
                let (lo, hi) = (arg(a, 2, 0.0), arg(a, 3, 127.0));
                let t = if hi != lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
                if name == "hsl" {
                    let px = x + (t * (w - 3 * z) as f32) as i32;
                    self.fb.fill(px, y + z, 3 * z, h - 2 * z, col);
                } else {
                    let py = y + h - 3 * z - (t * (h - 3 * z) as f32) as i32;
                    self.fb.fill(x + z, py, w - 2 * z, 3 * z, col);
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
            return;
        }
        let w = self.fb.w;
        self.fb.fill(0, 0, w, self.top(), BAR);
        self.fb.fill(0, self.top() - 1, w, 1, BAR_LINE);
        let ty = (self.top() - LH) / 2;
        if let Some((kind, text)) = &self.prompt {
            let label = match kind {
                PromptKind::SaveAs => "save as: ",
                PromptKind::Open => "open: ",
                PromptKind::Branch => "new branch at this state: ",
            };
            let s = format!("{}{}_", label, text);
            self.font.text(&mut self.fb, 6, ty, &s, SEL, 1);
            return;
        }
        let (mode, mc) = if self.edit { ("EDIT", SEL) } else { ("RUN ", DIM) };
        self.draw_bar_toggle();
        self.fb.fill(16, 3, 40, self.top() - 6, mc);
        self.font.text(&mut self.fb, 22, ty, mode, BADGE_TEXT, 1);
        // FILES / OBJ: the sidebar's tabs
        for (x, bw, label, tab) in [(62, 48, "FILES", browser::Tab::Files), (114, 34, "OBJ", browser::Tab::Objects)] {
            let on = self.files.open && self.files.tab == tab;
            if on {
                self.fb.fill(x, 3, bw, self.top() - 6, SEL);
            } else {
                self.fb.rect(x, 3, bw, self.top() - 6, BAR_LINE, 1);
            }
            self.font.text(&mut self.fb, x + (bw - label.len() as i32 * CW) / 2, ty, label, if on { BADGE_TEXT } else { DIM }, 1);
        }
        // the patch path comes first: on a narrow window the CPU / MEM gauges make room for it
        let gx = w - 586 - gauges::GAUGES_W;
        if gx - 65 >= 180 {
            self.draw_crumbs(gx - 4, ty);
            self.draw_gauges(gx);
        } else {
            self.draw_crumbs(w - 590, ty);
        }
        // toggles: minimap, inspector
        for (x, bw, label, on) in [(w - 582, 50, "ROUTE", self.routing), (w - 526, 50, "GRID", self.grid), (w - 470, 50, "I/O", self.io.open), (w - 414, 50, "HIST", self.hist), (w - 358, 54, "SCOPE", self.scope), (w - 298, 44, "MAP", self.minimap), (w - 248, 50, "INSP", self.insp)] {
            if on {
                self.fb.fill(x, 3, bw, self.top() - 6, SEL);
            } else {
                self.fb.rect(x, 3, bw, self.top() - 6, BAR_LINE, 1);
            }
            let tx = x + (bw - label.len() as i32 * CW) / 2;
            self.font.text(&mut self.fb, tx, ty, label, if on { BADGE_TEXT } else { DIM }, 1);
        }
        let (ds, dc) = if e.w.dsp_on { ("DSP ON ", ON) } else { ("DSP OFF", DIM) };
        self.fb.fill(w - 190, 3, 80, self.top() - 6, dc);
        self.font.text(&mut self.fb, w - 186, ty, ds, BADGE_TEXT, 1);
        let right = format!("{}x  F1", self.z);
        self.font.text(&mut self.fb, w - 100, ty, &right, DIM, 1);
        self.draw_save_mark(w - 22, self.docs[self.cur].dirty);
    }

    /// The save indicator: a 1:2 diamond, hollow when saved, filled when there are unsaved changes.
    fn draw_save_mark(&mut self, x: i32, dirty: bool) {
        let cx = x as f32 + 4.5;
        let cy = self.top() as f32 / 2.0;
        if dirty {
            self.fb.diamond(cx, cy, 4.0, 8.0, SEL, true);
        } else {
            self.fb.diamond(cx, cy, 4.0, 8.0, DIM, false);
        }
    }

    /// The path of the shown canvas (click a part to go out to it), then the subpatches of
    /// this canvas as chips (click one to go in).  Stops before `limit`.
    fn draw_crumbs(&mut self, limit: i32, ty: i32) {
        let d = &self.docs[self.cur];
        let mut parts: Vec<(String, Vec<usize>)> = vec![];
        let mut label = self.doc_name(self.cur);
        if self.docs.len() > 1 {
            label = format!("[{}/{}] {}", self.cur + 1, self.docs.len(), label);
        }
        parts.push((label, vec![]));
        let mut c = &d.root;
        for (k, &i) in d.view.iter().enumerate() {
            let b = &c.boxes[i];
            parts.push((sub_label(b), d.view[..=k].to_vec()));
            c = b.sub.as_deref().unwrap();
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
        self.close_x = None;
        let mut x = 155;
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
            if k == 0 {
                // x: close this patch
                let hot = self.mouse.1 < self.top() && self.mouse.0 >= x - 3 && self.mouse.0 < x + CW + 3;
                if hot {
                    self.fb.fill(x - 3, 4, CW + 6, self.top() - 8, rgb(60, 60, 60));
                }
                self.font.text(&mut self.fb, x, ty, "x", if hot { SEL } else { DIM }, 1);
                self.close_x = Some((x - 3, x + CW + 3));
                x += 2 * CW;
            }
        }
        x += CW;
        for (name, view) in kids {
            let wd = (name.chars().count() as i32 + 2) * CW;
            if x + wd > limit {
                if x + 3 * CW <= limit {
                    self.font.text(&mut self.fb, x, ty, "...", DIM, 1);
                }
                return;
            }
            self.fb.rect(x, 4, wd, self.top() - 8, BAR_LINE, 1);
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
        let lines: Vec<String> = self.console[first..].to_vec();
        for (k, l) in lines.iter().enumerate() {
            let col = if l.starts_with("error") { ERR } else { FG };
            self.font.text(&mut self.fb, 6, h - ch + 4 + k as i32 * LH, l, col, 1);
        }
    }

    /// Console lines as popups stacked up from the bottom right corner, newest lowest.
    fn draw_toasts(&mut self) {
        let (w, h) = (self.fb.w, self.fb.h);
        let maxc = ((w * 6 / 10 - 16) / CW).max(10) as usize;
        // stack above the scope when it is showing
        let mut y = self.scope_rect().map(|r| r.1 - 6).unwrap_or(h - 8);
        let toasts = self.toasts.clone();
        for (text, t0) in toasts.iter().rev() {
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
            self.fb.fill_alpha(x, y, bw, bh, rgb(28, 28, 28), 0.92 * a);
            let edge = if err { ERR } else { BAR_LINE };
            self.fb.fill_alpha(x, y, bw, 1, edge, a);
            self.fb.fill_alpha(x, y + bh - 1, bw, 1, edge, a);
            self.fb.fill_alpha(x, y, 1, bh, edge, a);
            self.fb.fill_alpha(x + bw - 1, y, 1, bh, edge, a);
            self.font.text_alpha(&mut self.fb, x + 8, y + 4, &line, if err { ERR } else { FG }, 1, a);
            y -= 6;
        }
    }

    fn draw_help(&mut self) {
        let (w, h) = (self.fb.w, self.fb.h);
        let bw = (HELP.iter().map(|l| l.len()).max().unwrap_or(0) as i32 * CW + 24).min(w - 20);
        let bh = HELP.len() as i32 * LH + 20;
        let (x, y) = ((w - bw) / 2, ((h - bh) / 2).max(self.top() + 4));
        self.fb.fill_alpha(0, self.top(), w, h - self.top(), rgb(0, 0, 0), 0.5);
        self.fb.fill(x, y, bw, bh, rgb(20, 20, 20));
        self.fb.rect(x, y, bw, bh, FG, 1);
        for (k, l) in HELP.iter().enumerate() {
            self.font.text(&mut self.fb, x + 12, y + 10 + k as i32 * LH, l, if k == 0 { SEL } else { FG }, 1);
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
