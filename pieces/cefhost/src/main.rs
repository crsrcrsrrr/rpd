//! rpd-cef: native web rendering for rpd's [browser~].
//!
//! CEF (Chromium Embedded Framework) off-screen: the page paints into memory and its audio
//! comes out as float samples, both sent raw to the piece; nothing is encoded.  One page per
//! process (a crash takes only that page), driven over stdin / stdout:
//!
//! stdin, one JSON object per line:
//!   {"c":"go","u":url} {"c":"reload"} {"c":"stop"} {"c":"back"} {"c":"forward"}
//!   {"c":"js","s":code} {"c":"size","w":w,"h":h} {"c":"focus","on":bool}
//!   {"c":"input","m":method,"p":params}   (DevTools Input.* shapes, as the piece sends them)
//!   end of input: the page closes and rpd-cef exits.
//! stdout, frames of [kind u8][length u32 LE][payload]:
//!   'F' w u32, h u32, w*h BGRA bytes        the whole view, after every paint
//!   'A' frames u32, frames*2 f32 (L R ...)  page audio at the rate asked (RPD_CEF_SR)
//!   'J' JSON: the page's own messages (the inject script's {t:...}) and
//!       {t:'url',u} {t:'title',s} {t:'hist',b,f} {t:'loading',l} {t:'loaded'} {t:'err',s}
//! environment: RPD_CEF_SR sample rate, RPD_CEF_SIZE "w h", RPD_CEF_INJECT the script run
//! in every frame before the page's own.

use cef::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::Mutex;

static W: AtomicI32 = AtomicI32::new(320);
static H: AtomicI32 = AtomicI32::new(240);
static CHANNELS: AtomicUsize = AtomicUsize::new(2);
/// What JS posts to rpd arrives as a console message with this prefix.
const TAG: &str = "\u{1}rpd";

thread_local! {
    static BROWSER: RefCell<Option<Browser>> = const { RefCell::new(None) };
    /// the last view paint (BGRA) and the open popup (a <select>'s list): x, y, w, h, pixels
    static VIEW: RefCell<(i32, i32, Vec<u8>)> = const { RefCell::new((0, 0, Vec::new())) };
    static POPUP: RefCell<Option<(Rect, Vec<u8>)>> = const { RefCell::new(None) };
}

static OUT: Mutex<()> = Mutex::new(());

fn emit(kind: u8, parts: &[&[u8]]) {
    let _g = OUT.lock().unwrap_or_else(|e| e.into_inner());
    let n: usize = parts.iter().map(|p| p.len()).sum();
    let mut o = std::io::stdout().lock();
    let mut ok = o.write_all(&[kind]).is_ok() && o.write_all(&(n as u32).to_le_bytes()).is_ok();
    for p in parts {
        ok = ok && o.write_all(p).is_ok();
    }
    if !ok || o.flush().is_err() {
        // rpd is gone
        std::process::exit(0);
    }
}

fn emit_json(v: Value) {
    emit(b'J', &[v.to_string().as_bytes()]);
}

fn cs(s: &str) -> CefString {
    CefString::from(s)
}

/// The view with the popup (if one is open) drawn over it, to the piece.
fn send_view() {
    VIEW.with(|v| {
        let v = v.borrow();
        let (w, h, px) = (&v.0, &v.1, &v.2);
        if px.len() < (*w * *h * 4) as usize {
            return;
        }
        let dims = [(*w as u32).to_le_bytes(), (*h as u32).to_le_bytes()].concat();
        POPUP.with(|p| match &*p.borrow() {
            Some((r, pp)) if !pp.is_empty() => {
                let mut out = px.clone();
                for y in 0..r.height {
                    let (ty, sy) = (r.y + y, y);
                    if ty < 0 || ty >= *h {
                        continue;
                    }
                    for x in 0..r.width {
                        let tx = r.x + x;
                        if tx < 0 || tx >= *w {
                            continue;
                        }
                        let (d, s) = (((ty * *w + tx) * 4) as usize, ((sy * r.width + x) * 4) as usize);
                        if s + 4 <= pp.len() {
                            out[d..d + 4].copy_from_slice(&pp[s..s + 4]);
                        }
                    }
                }
                emit(b'F', &[&dims, &out]);
            }
            _ => emit(b'F', &[&dims, px]),
        });
    });
}

// ---- the render process: the inject script, before the page's own scripts

wrap_render_process_handler! {
    struct Rph {}
    impl RenderProcessHandler {
        fn on_context_created(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            let Some(ctx) = context else { return };
            if let Ok(js) = std::env::var("RPD_CEF_INJECT") {
                let (mut r, mut e) = (None, None);
                ctx.eval(Some(&cs(&js)), Some(&cs("rpd:inject.js")), 1, Some(&mut r), Some(&mut e));
            }
        }
    }
}

wrap_app! {
    struct RpdApp { rph: RenderProcessHandler }
    impl App {
        fn on_before_command_line_processing(&self, process_type: Option<&CefString>, command_line: Option<&mut CommandLine>) {
            let browser_process = process_type.map_or(true, |t| t.to_string().is_empty());
            if let (true, Some(cl)) = (browser_process, command_line) {
                cl.append_switch_with_value(Some(&cs("autoplay-policy")), Some(&cs("no-user-gesture-required")));
                // software painting: works without a GPU, and the pixels come back to us anyway
                cl.append_switch(Some(&cs("disable-gpu")));
                cl.append_switch(Some(&cs("disable-gpu-compositing")));
                cl.append_switch(Some(&cs("disable-background-timer-throttling")));
                cl.append_switch(Some(&cs("disable-renderer-backgrounding")));
                cl.append_switch(Some(&cs("hide-scrollbars")));
                // macOS: no Keychain prompt for the cookie store's key
                #[cfg(target_os = "macos")]
                cl.append_switch(Some(&cs("use-mock-keychain")));
            }
        }
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(self.rph.clone())
        }
    }
}

// ---- the browser process: pixels, audio, page state

wrap_render_handler! {
    struct Render {}
    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(r) = rect {
                *r = Rect { x: 0, y: 0, width: W.load(Ordering::Relaxed).max(1), height: H.load(Ordering::Relaxed).max(1) };
            }
        }
        fn screen_info(&self, _browser: Option<&mut Browser>, info: Option<&mut ScreenInfo>) -> ::std::os::raw::c_int {
            let Some(i) = info else { return 0 };
            let r = Rect { x: 0, y: 0, width: W.load(Ordering::Relaxed).max(1), height: H.load(Ordering::Relaxed).max(1) };
            i.device_scale_factor = 1.0;
            i.depth = 24;
            i.depth_per_component = 8;
            i.rect = r.clone();
            i.available_rect = r;
            1
        }
        fn on_popup_show(&self, _browser: Option<&mut Browser>, show: ::std::os::raw::c_int) {
            if show == 0 {
                POPUP.with(|p| *p.borrow_mut() = None);
                send_view();
            }
        }
        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&Rect>) {
            if let Some(r) = rect {
                POPUP.with(|p| *p.borrow_mut() = Some((r.clone(), Vec::new())));
            }
        }
        fn on_paint(&self, _browser: Option<&mut Browser>, type_: PaintElementType, _dirty: Option<&[Rect]>, buffer: *const u8, width: ::std::os::raw::c_int, height: ::std::os::raw::c_int) {
            if buffer.is_null() || width <= 0 || height <= 0 {
                return;
            }
            let px = unsafe { std::slice::from_raw_parts(buffer, (width * height * 4) as usize) };
            if *type_.as_ref() == sys::cef_paint_element_type_t::PET_VIEW {
                VIEW.with(|v| {
                    let mut v = v.borrow_mut();
                    v.0 = width;
                    v.1 = height;
                    v.2.clear();
                    v.2.extend_from_slice(px);
                });
            } else {
                POPUP.with(|p| {
                    if let Some((r, pp)) = &mut *p.borrow_mut() {
                        r.width = width;
                        r.height = height;
                        pp.clear();
                        pp.extend_from_slice(px);
                    }
                });
            }
            send_view();
        }
    }
}

wrap_audio_handler! {
    struct Audio {}
    impl AudioHandler {
        fn audio_parameters(&self, _browser: Option<&mut Browser>, params: Option<&mut AudioParameters>) -> ::std::os::raw::c_int {
            let Some(p) = params else { return 0 };
            let sr: i32 = std::env::var("RPD_CEF_SR").ok().and_then(|s| s.parse::<f64>().ok()).map_or(48000, |f| f as i32);
            p.sample_rate = sr;
            p.channel_layout = ChannelLayout::from(sys::cef_channel_layout_t::CEF_CHANNEL_LAYOUT_STEREO);
            p.frames_per_buffer = 256;
            1
        }
        fn on_audio_stream_started(&self, _browser: Option<&mut Browser>, _params: Option<&AudioParameters>, channels: ::std::os::raw::c_int) {
            CHANNELS.store(channels.max(1) as usize, Ordering::Relaxed);
        }
        fn on_audio_stream_packet(&self, _browser: Option<&mut Browser>, data: *mut *const f32, frames: ::std::os::raw::c_int, _pts: i64) {
            if data.is_null() || frames <= 0 {
                return;
            }
            let n = frames as usize;
            let ch = CHANNELS.load(Ordering::Relaxed);
            let planes = unsafe { std::slice::from_raw_parts(data, ch) };
            let l = unsafe { std::slice::from_raw_parts(planes[0], n) };
            let r = if ch > 1 { unsafe { std::slice::from_raw_parts(planes[1], n) } } else { l };
            let mut b = Vec::with_capacity(n * 8);
            for i in 0..n {
                b.extend_from_slice(&l[i].to_le_bytes());
                b.extend_from_slice(&r[i].to_le_bytes());
            }
            emit(b'A', &[&(n as u32).to_le_bytes(), &b]);
        }
        fn on_audio_stream_stopped(&self, _browser: Option<&mut Browser>) {
            emit_json(json!({ "t": "aend" }));
        }
        fn on_audio_stream_error(&self, _browser: Option<&mut Browser>, message: Option<&CefString>) {
            emit_json(json!({ "t": "err", "s": format!("audio: {}", message.map(|m| m.to_string()).unwrap_or_default()) }));
        }
    }
}

wrap_display_handler! {
    struct Display {}
    impl DisplayHandler {
        fn on_address_change(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.is_some_and(|f| f.is_main() != 0) {
                emit_json(json!({ "t": "url", "u": url.map(|u| u.to_string()).unwrap_or_default() }));
            }
        }
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            emit_json(json!({ "t": "title", "s": title.map(|u| u.to_string()).unwrap_or_default() }));
        }
        fn on_console_message(&self, _browser: Option<&mut Browser>, _level: LogSeverity, message: Option<&CefString>, _source: Option<&CefString>, _line: ::std::os::raw::c_int) -> ::std::os::raw::c_int {
            let m = message.map(|m| m.to_string()).unwrap_or_default();
            match m.strip_prefix(TAG) {
                Some(j) => {
                    emit(b'J', &[j.as_bytes()]);
                    1
                }
                None => 0,
            }
        }
    }
}

wrap_load_handler! {
    struct Load {}
    impl LoadHandler {
        fn on_loading_state_change(&self, _browser: Option<&mut Browser>, is_loading: ::std::os::raw::c_int, can_go_back: ::std::os::raw::c_int, can_go_forward: ::std::os::raw::c_int) {
            emit_json(json!({ "t": "loading", "l": is_loading != 0 }));
            emit_json(json!({ "t": "hist", "b": can_go_back != 0, "f": can_go_forward != 0 }));
        }
        fn on_load_end(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _status: ::std::os::raw::c_int) {
            if frame.is_some_and(|f| f.is_main() != 0) {
                emit_json(json!({ "t": "loaded" }));
            }
        }
        fn on_load_error(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _code: Errorcode, text: Option<&CefString>, url: Option<&CefString>) {
            if frame.is_some_and(|f| f.is_main() != 0) {
                let t = text.map(|t| t.to_string()).unwrap_or_default();
                if t != "ERR_ABORTED" {
                    emit_json(json!({ "t": "err", "s": format!("{}: {}", url.map(|u| u.to_string()).unwrap_or_default(), t) }));
                }
            }
        }
    }
}

wrap_life_span_handler! {
    struct Life {}
    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            BROWSER.with(|b| *b.borrow_mut() = browser.map(|b| b.clone()));
            with_host(|h| h.set_focus(1));
        }
        // a new window (target=_blank, window.open): opened in this page instead
        fn on_before_popup(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _id: ::std::os::raw::c_int, target_url: Option<&CefString>, _name: Option<&CefString>, _disp: WindowOpenDisposition, _gesture: ::std::os::raw::c_int, _features: Option<&PopupFeatures>, _wi: Option<&mut WindowInfo>, _client: Option<&mut Option<Client>>, _settings: Option<&mut BrowserSettings>, _extra: Option<&mut Option<DictionaryValue>>, _nojs: Option<&mut ::std::os::raw::c_int>) -> ::std::os::raw::c_int {
            if let Some(u) = target_url.map(|u| u.to_string()) {
                with_frame(|f| f.load_url(Some(&cs(&u))));
            }
            1
        }
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            BROWSER.with(|b| *b.borrow_mut() = None);
            quit_message_loop();
        }
    }
}

wrap_context_menu_handler! {
    struct Menu {}
    impl ContextMenuHandler {
        // no native menu: the inject script tells rpd, which draws its own
        fn on_before_context_menu(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>) {
            if let Some(m) = model {
                m.clear();
            }
        }
    }
}

wrap_client! {
    struct RpdClient { render: RenderHandler, audio: AudioHandler, display: DisplayHandler, load: LoadHandler, life: LifeSpanHandler, menu: ContextMenuHandler }
    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> { Some(self.render.clone()) }
        fn audio_handler(&self) -> Option<AudioHandler> { Some(self.audio.clone()) }
        fn display_handler(&self) -> Option<DisplayHandler> { Some(self.display.clone()) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(self.load.clone()) }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(self.life.clone()) }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> { Some(self.menu.clone()) }
    }
}

/// (The browser is taken out first: what `f` does may call back here, e.g. closing it.)
fn with_browser(f: impl FnOnce(&Browser)) {
    if let Some(b) = BROWSER.with(|b| b.borrow().clone()) {
        f(&b)
    }
}
fn with_host(f: impl FnOnce(&BrowserHost)) {
    with_browser(|b| {
        if let Some(h) = b.host() {
            f(&h)
        }
    })
}
fn with_frame(f: impl FnOnce(&Frame)) {
    with_browser(|b| {
        if let Some(fr) = b.main_frame() {
            f(&fr)
        }
    })
}

// ---- commands from the piece, run on the UI thread

wrap_task! {
    struct Cmd { line: String }
    impl Task {
        fn execute(&self) {
            command(&self.line);
        }
    }
}

/// DevTools modifier bits (Alt 1, Ctrl 2, Meta 4, Shift 8) and buttons (1 left, 2 right,
/// 4 middle) as CEF event flags.
fn flags(p: &Value) -> u32 {
    let m = p["modifiers"].as_u64().unwrap_or(0);
    let b = p["buttons"].as_u64().unwrap_or(0);
    let mut f = 0u32;
    if m & 1 != 0 { f |= 8 } // EVENTFLAG_ALT_DOWN
    if m & 2 != 0 { f |= 4 } // EVENTFLAG_CONTROL_DOWN
    if m & 4 != 0 { f |= 128 } // EVENTFLAG_COMMAND_DOWN
    if m & 8 != 0 { f |= 2 } // EVENTFLAG_SHIFT_DOWN
    if b & 1 != 0 { f |= 16 }
    if b & 4 != 0 { f |= 32 }
    if b & 2 != 0 { f |= 64 }
    f
}

fn mouse(p: &Value) -> MouseEvent {
    MouseEvent { x: p["x"].as_f64().unwrap_or(0.0) as i32, y: p["y"].as_f64().unwrap_or(0.0) as i32, modifiers: flags(p) }
}

fn key_event(kind: sys::cef_key_event_type_t, p: &Value, vk: i32, ch: u16) -> KeyEvent {
    KeyEvent {
        type_: KeyEventType::from(kind),
        modifiers: flags(p),
        windows_key_code: vk,
        native_key_code: vk,
        character: ch,
        unmodified_character: ch,
        ..Default::default()
    }
}

fn command(line: &str) {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    match v["c"].as_str().unwrap_or("") {
        "go" => with_frame(|f| f.load_url(Some(&cs(&s("u"))))),
        "reload" => with_browser(|b| b.reload()),
        "stop" => with_browser(|b| b.stop_load()),
        "back" => with_browser(|b| b.go_back()),
        "forward" => with_browser(|b| b.go_forward()),
        "js" => with_frame(|f| f.execute_java_script(Some(&cs(&s("s"))), Some(&cs("rpd:")), 1)),
        "size" => {
            W.store(v["w"].as_i64().unwrap_or(320).clamp(1, 8192) as i32, Ordering::Relaxed);
            H.store(v["h"].as_i64().unwrap_or(240).clamp(1, 8192) as i32, Ordering::Relaxed);
            with_host(|h| h.was_resized());
        }
        "focus" => with_host(|h| h.set_focus(v["on"].as_bool().unwrap_or(true) as i32)),
        "close" => with_host(|h| h.close_browser(1)),
        "input" => input(v["m"].as_str().unwrap_or(""), &v["p"]),
        _ => {}
    }
}

fn input(method: &str, p: &Value) {
    use sys::cef_key_event_type_t as K;
    match (method, p["type"].as_str().unwrap_or("")) {
        ("Input.dispatchMouseEvent", t) => {
            let e = mouse(p);
            let btn = match p["button"].as_str() {
                Some("right") => sys::cef_mouse_button_type_t::MBT_RIGHT,
                Some("middle") => sys::cef_mouse_button_type_t::MBT_MIDDLE,
                _ => sys::cef_mouse_button_type_t::MBT_LEFT,
            };
            let clicks = p["clickCount"].as_i64().unwrap_or(1) as i32;
            with_host(|h| match t {
                "mouseMoved" => h.send_mouse_move_event(Some(&e), 0),
                "mousePressed" => {
                    h.set_focus(1);
                    h.send_mouse_click_event(Some(&e), MouseButtonType::from(btn), 0, clicks)
                }
                "mouseReleased" => h.send_mouse_click_event(Some(&e), MouseButtonType::from(btn), 1, clicks),
                // DevTools: positive deltaY scrolls down; CEF: positive scrolls up
                "mouseWheel" => h.send_mouse_wheel_event(Some(&e), -p["deltaX"].as_f64().unwrap_or(0.0) as i32, -p["deltaY"].as_f64().unwrap_or(0.0) as i32),
                _ => {}
            });
        }
        ("Input.dispatchKeyEvent", t) => {
            // editing commands (Ctrl+C and friends, the menu's Copy...): straight to the frame
            if let Some(c) = p["commands"].as_array().and_then(|a| a.first()).and_then(|c| c.as_str()) {
                with_frame(|f| match c {
                    "copy" => f.copy(),
                    "cut" => f.cut(),
                    "paste" => f.paste(),
                    "selectAll" => f.select_all(),
                    "undo" => f.undo(),
                    "redo" => f.redo(),
                    _ => {}
                });
                return;
            }
            let text: Vec<u16> = p["text"].as_str().unwrap_or("").encode_utf16().collect();
            let vk = p["windowsVirtualKeyCode"].as_i64().map(|v| v as i32);
            with_host(|h| match t {
                // a typed character: only its char event
                "keyDown" if vk.is_none() => {
                    for &c in &text {
                        h.send_key_event(Some(&key_event(K::KEYEVENT_CHAR, p, c as i32, c)));
                    }
                }
                "keyDown" | "rawKeyDown" => {
                    let vk = vk.unwrap_or(0);
                    let c = text.first().copied().unwrap_or(0);
                    h.send_key_event(Some(&key_event(K::KEYEVENT_RAWKEYDOWN, p, vk, c)));
                    for &c in &text {
                        h.send_key_event(Some(&key_event(K::KEYEVENT_CHAR, p, vk, c)));
                    }
                }
                "keyUp" if vk.is_some() => h.send_key_event(Some(&key_event(K::KEYEVENT_KEYUP, p, vk.unwrap_or(0), 0))),
                _ => {}
            });
        }
        ("Input.insertText", _) => {
            let t = p["text"].as_str().unwrap_or("").to_string();
            with_host(|h| h.ime_commit_text(Some(&cs(&t)), None, 0));
        }
        _ => {}
    }
}

/// macOS: CEF is a framework in the app bundle, loaded at run time, and the browser process
/// needs an NSApplication that speaks Chromium's CrAppControlProtocol.  The bundle
/// (pieces/cefhost/install.sh): rpd-cef.app/Contents/MacOS/rpd-cef, the framework in
/// Contents/Frameworks, and beside it "rpd-cef Helper.app" and its (GPU), (Renderer),
/// (Plugin), (Alerts) twins, whose executables are this same program.
#[cfg(target_os = "macos")]
mod mac {
    use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, ClassBuilder, Sel};
    use objc2::{msg_send, sel};
    use std::sync::atomic::{AtomicBool, Ordering};

    static SENDING: AtomicBool = AtomicBool::new(false);

    /// a helper process: run from "rpd-cef Helper (...).app"
    pub fn is_helper() -> bool {
        std::env::current_exe().ok().and_then(|e| e.file_name().map(|n| n.to_string_lossy().contains(" Helper"))).unwrap_or(false)
    }

    /// Load the CEF framework (it stays loaded for the life of the process).
    pub fn load_cef(helper: bool) {
        let exe = std::env::current_exe().expect("exe path");
        let loader = cef::library_loader::LibraryLoader::new(&exe, helper);
        if !loader.load() {
            eprintln!("rpd-cef: couldn't load the CEF framework (is rpd-cef inside rpd-cef.app?)");
            std::process::exit(1);
        }
        std::mem::forget(loader);
    }

    extern "C-unwind" fn is_handling(_this: &AnyObject, _cmd: Sel) -> Bool {
        Bool::new(SENDING.load(Ordering::Relaxed))
    }
    extern "C-unwind" fn set_handling(_this: &AnyObject, _cmd: Sel, v: Bool) {
        SENDING.store(v.as_bool(), Ordering::Relaxed);
    }
    extern "C-unwind" fn send_event(this: &AnyObject, _cmd: Sel, event: *mut AnyObject) {
        let was = SENDING.swap(true, Ordering::Relaxed);
        let sup = AnyClass::get(c"NSApplication").unwrap();
        unsafe {
            let _: () = msg_send![super(this, sup), sendEvent: event];
        }
        SENDING.store(was, Ordering::Relaxed);
    }

    /// NSApp as an NSApplication subclass conforming to CefAppProtocol (registered after the
    /// framework is loaded, which is where the protocols live); no Dock icon, no menu bar.
    pub fn init_app() {
        let ns_app = AnyClass::get(c"NSApplication").expect("AppKit");
        let mut b = ClassBuilder::new(c"RpdCefApplication", ns_app).expect("class");
        for p in [c"CrAppProtocol", c"CrAppControlProtocol", c"CefAppProtocol"] {
            if let Some(p) = AnyProtocol::get(p) {
                b.add_protocol(p);
            }
        }
        unsafe {
            b.add_method(sel!(isHandlingSendEvent), is_handling as extern "C-unwind" fn(_, _) -> _);
            b.add_method(sel!(setHandlingSendEvent:), set_handling as extern "C-unwind" fn(_, _, _));
            b.add_method(sel!(sendEvent:), send_event as extern "C-unwind" fn(_, _, _));
        }
        let cls = b.register();
        unsafe {
            let app: *mut AnyObject = msg_send![cls, sharedApplication];
            // NSApplicationActivationPolicyProhibited: a background process
            let _: Bool = msg_send![app, setActivationPolicy: 2isize];
        }
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    let helper = mac::is_helper();
    #[cfg(target_os = "macos")]
    mac::load_cef(helper);
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = args::Args::new();
    let mut app = RpdApp::new(Rph::new());
    // CEF's own helper processes (renderer, GPU, ...) are this program too
    let code = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if code >= 0 {
        std::process::exit(code);
    }
    #[cfg(target_os = "macos")]
    {
        if helper {
            std::process::exit(1);
        }
        mac::init_app();
    }
    if let Some((w, h)) = std::env::var("RPD_CEF_SIZE").ok().and_then(|s| {
        let mut it = s.split_whitespace().filter_map(|x| x.parse::<i32>().ok());
        Some((it.next()?, it.next()?))
    }) {
        W.store(w.max(1), Ordering::Relaxed);
        H.store(h.max(1), Ordering::Relaxed);
    }
    let cache = std::env::var_os("RPD_CEF_CACHE").map(std::path::PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("rpd-cef-{}", std::process::id())));
    let settings = Settings {
        windowless_rendering_enabled: 1,
        no_sandbox: 1,
        root_cache_path: cs(&cache.to_string_lossy()),
        log_severity: LogSeverity::from(sys::cef_log_severity_t::LOGSEVERITY_DISABLE),
        background_color: 0xffffffff,
        ..Default::default()
    };
    if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) != 1 {
        eprintln!("rpd-cef: CEF didn't start");
        std::process::exit(1);
    }
    let wi = WindowInfo::default().set_as_windowless(Default::default());
    let bs = BrowserSettings { windowless_frame_rate: 60, background_color: 0xffffffff, ..Default::default() };
    let mut client = RpdClient::new(Render::new(), Audio::new(), Display::new(), Load::new(), Life::new(), Menu::new());
    browser_host_create_browser(Some(&wi), Some(&mut client), Some(&cs("about:blank")), Some(&bs), None, None);

    // the piece's commands, handed to the UI thread; its end closes the page
    std::thread::spawn(|| {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let mut t = Cmd::new(line);
            post_task(ThreadId::from(sys::cef_thread_id_t::TID_UI), Some(&mut t));
        }
        let mut t = Cmd::new(r#"{"c":"close"}"#.to_string());
        post_task(ThreadId::from(sys::cef_thread_id_t::TID_UI), Some(&mut t));
        // if closing hangs, don't stay behind
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::process::exit(0);
    });

    run_message_loop();
    shutdown();
    let _ = std::fs::remove_dir_all(&cache);
}
