//! Frames for pieces: rpd's pictures handed to piece libraries that ask for them (e.g. the
//! NDI piece sending the editor's screen).  A library opts in by exporting
//!
//!     u32  rpd_piece_frames_wanted(void)     bit s set: wants source s's frames now
//!     void rpd_piece_frame(u32 source, u32 w, u32 h, const u32 *px)
//!
//! with `px` = w x h pixels 0x00RRGGBB, row by row, valid only during the call.
//! Sources: 0 = the editor window (after each drawn frame, at most 30 a second).
//! Libraries that don't export them are left alone; the piece interface is unchanged.

use std::ffi::c_void;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const EDITOR: u32 = 0;

type WantedFn = unsafe extern "C" fn() -> u32;
type FrameFn = unsafe extern "C" fn(u32, u32, u32, *const u32);

struct Taps {
    taps: Vec<(WantedFn, FrameFn)>,
    last: [Option<Instant>; 1],
}

static TAPS: Mutex<Taps> = Mutex::new(Taps { taps: Vec::new(), last: [None] });

const EVERY: Duration = Duration::from_millis(33);

/// A piece library was opened: remember its frame entry points, if it has them.
pub fn found(p: &Path) {
    let Some((w, f)) = (unsafe { dl::syms(p) }) else { return };
    let mut t = TAPS.lock().unwrap_or_else(|e| e.into_inner());
    if !t.taps.iter().any(|(_, g)| *g as usize == f as usize) {
        t.taps.push((w, f));
    }
}

/// Whether some piece wants `source`'s frame now (and it's time for the next one).
pub fn due(source: u32) -> bool {
    let t = TAPS.lock().unwrap_or_else(|e| e.into_inner());
    if t.taps.is_empty() || t.last[source as usize].is_some_and(|l| l.elapsed() < EVERY) {
        return false;
    }
    t.taps.iter().any(|(w, _)| unsafe { w() } & (1 << source) != 0)
}

/// Hand a frame to the pieces that want it.
pub fn give(source: u32, w: usize, h: usize, px: &[u32]) {
    if w == 0 || h == 0 || px.len() < w * h {
        return;
    }
    let mut t = TAPS.lock().unwrap_or_else(|e| e.into_inner());
    t.last[source as usize] = Some(Instant::now());
    for (wanted, frame) in &t.taps {
        unsafe {
            if wanted() & (1 << source) != 0 {
                frame(source, w as u32, h as u32, px.as_ptr());
            }
        }
    }
}

const WANTED: &str = "rpd_piece_frames_wanted";
const FRAME: &str = "rpd_piece_frame";

#[cfg(unix)]
pub mod dl {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    /// any symbol of a library that is open already (null if it has none)
    pub unsafe fn sym(p: &Path, name: &str) -> *mut c_void {
        let (Ok(c), Ok(n)) = (CString::new(p.as_os_str().as_bytes()), CString::new(name)) else { return std::ptr::null_mut() };
        let h = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD);
        if h.is_null() {
            return h;
        }
        libc::dlsym(h, n.as_ptr())
    }
    /// the library is open already: this only finds it again
    pub unsafe fn syms(p: &Path) -> Option<(WantedFn, FrameFn)> {
        let c = CString::new(p.as_os_str().as_bytes()).ok()?;
        let h = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD);
        if h.is_null() {
            return None;
        }
        let get = |n: &str| {
            let s = CString::new(n).unwrap();
            libc::dlsym(h, s.as_ptr())
        };
        let (w, f) = (get(WANTED), get(FRAME));
        // (dlopen above added a reference; the library stays loaded anyway)
        if w.is_null() || f.is_null() {
            return None;
        }
        Some((std::mem::transmute::<*mut c_void, WantedFn>(w), std::mem::transmute::<*mut c_void, FrameFn>(f)))
    }
}

#[cfg(windows)]
pub mod dl {
    use super::*;
    use std::ffi::{c_char, CString};
    use std::os::windows::ffi::OsStrExt;
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(h: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    /// any symbol of a library that is open already (null if it has none)
    pub unsafe fn sym(p: &Path, name: &str) -> *mut c_void {
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let h = GetModuleHandleW(w.as_ptr());
        let Ok(n) = CString::new(name) else { return std::ptr::null_mut() };
        if h.is_null() {
            return h;
        }
        GetProcAddress(h, n.as_ptr())
    }
    pub unsafe fn syms(p: &Path) -> Option<(WantedFn, FrameFn)> {
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let h = GetModuleHandleW(w.as_ptr());
        if h.is_null() {
            return None;
        }
        let get = |n: &str| {
            let s = CString::new(n).unwrap();
            GetProcAddress(h, s.as_ptr())
        };
        let (w, f) = (get(WANTED), get(FRAME));
        if w.is_null() || f.is_null() {
            return None;
        }
        Some((std::mem::transmute::<*mut c_void, WantedFn>(w), std::mem::transmute::<*mut c_void, FrameFn>(f)))
    }
}
