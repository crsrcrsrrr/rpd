//! The NDI runtime, loaded when first needed (NDI's own rule: link it dynamically, find it
//! where the NDI tools put it).  Only the calls the piece uses, laid out as in the NDI SDK's
//! Processing.NDI.*.h (v5 / v6).

use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Source {
    pub name: *const c_char,
    pub url: *const c_char,
}

#[repr(C)]
pub struct FindCreate {
    pub show_local: bool,
    pub groups: *const c_char,
    pub extra_ips: *const c_char,
}

#[repr(C)]
pub struct SendCreate {
    pub name: *const c_char,
    pub groups: *const c_char,
    pub clock_video: bool,
    pub clock_audio: bool,
}

/// color_format: 0 = BGRX / BGRA; bandwidth 100 = highest
#[repr(C)]
pub struct RecvCreate {
    pub source: Source,
    pub color_format: i32,
    pub bandwidth: i32,
    pub allow_fields: bool,
    pub name: *const c_char,
}

#[repr(C)]
pub struct Video {
    pub xres: i32,
    pub yres: i32,
    pub fourcc: u32,
    pub rate_n: i32,
    pub rate_d: i32,
    pub aspect: f32,
    /// 1 = progressive
    pub format: i32,
    pub timecode: i64,
    pub data: *mut u8,
    pub stride: i32,
    pub metadata: *const c_char,
    pub timestamp: i64,
}

/// planar 32-bit float
#[repr(C)]
pub struct Audio {
    pub sr: i32,
    pub channels: i32,
    pub samples: i32,
    pub timecode: i64,
    pub data: *mut f32,
    pub stride: i32,
    pub metadata: *const c_char,
    pub timestamp: i64,
}

pub const fn fourcc(s: &[u8; 4]) -> u32 {
    s[0] as u32 | (s[1] as u32) << 8 | (s[2] as u32) << 16 | (s[3] as u32) << 24
}
pub const BGRX: u32 = fourcc(b"BGRX");
pub const BGRA: u32 = fourcc(b"BGRA");
pub const RGBX: u32 = fourcc(b"RGBX");
pub const RGBA: u32 = fourcc(b"RGBA");
pub const SYNTH_TIMECODE: i64 = i64::MAX;

pub const FRAME_VIDEO: i32 = 1;
pub const FRAME_AUDIO: i32 = 2;
pub const FRAME_ERROR: i32 = 4;

pub type Inst = *mut c_void;

#[allow(non_snake_case, dead_code)]
pub struct Ndi {
    pub find_create_v2: unsafe extern "C" fn(*const FindCreate) -> Inst,
    pub find_destroy: unsafe extern "C" fn(Inst),
    pub find_wait_for_sources: unsafe extern "C" fn(Inst, u32) -> bool,
    pub find_get_current_sources: unsafe extern "C" fn(Inst, *mut u32) -> *const Source,
    pub send_create: unsafe extern "C" fn(*const SendCreate) -> Inst,
    pub send_destroy: unsafe extern "C" fn(Inst),
    pub send_send_video_v2: unsafe extern "C" fn(Inst, *const Video),
    pub send_send_audio_v2: unsafe extern "C" fn(Inst, *const Audio),
    pub send_get_no_connections: unsafe extern "C" fn(Inst, u32) -> i32,
    pub recv_create_v3: unsafe extern "C" fn(*const RecvCreate) -> Inst,
    pub recv_destroy: unsafe extern "C" fn(Inst),
    pub recv_connect: unsafe extern "C" fn(Inst, *const Source),
    pub recv_capture_v2: unsafe extern "C" fn(Inst, *mut Video, *mut Audio, *mut c_void, u32) -> i32,
    pub recv_free_video_v2: unsafe extern "C" fn(Inst, *const Video),
    pub recv_free_audio_v2: unsafe extern "C" fn(Inst, *const Audio),
    pub recv_get_no_connections: unsafe extern "C" fn(Inst) -> i32,
}

unsafe impl Send for Ndi {}
unsafe impl Sync for Ndi {}

/// The runtime, or why it isn't there.
pub fn ndi() -> Result<&'static Ndi, String> {
    static N: OnceLock<Result<Ndi, String>> = OnceLock::new();
    N.get_or_init(|| unsafe { load() }).as_ref().map_err(|e| e.clone())
}

fn candidates() -> Vec<String> {
    let mut v = vec![];
    let dirs: Vec<String> = ["NDI_RUNTIME_DIR_V6", "NDI_RUNTIME_DIR_V5"].iter().filter_map(|k| std::env::var(k).ok()).collect();
    if cfg!(windows) {
        for d in &dirs {
            v.push(format!("{}\\Processing.NDI.Lib.x64.dll", d));
        }
        v.push("Processing.NDI.Lib.x64.dll".into());
    } else if cfg!(target_os = "macos") {
        for d in &dirs {
            v.push(format!("{}/libndi.dylib", d));
        }
        v.push("/usr/local/lib/libndi.dylib".into());
        v.push("/Library/NDI SDK for Apple/lib/macOS/libndi_advanced.dylib".into());
        v.push("/Library/NDI SDK for Apple/lib/macOS/libndi.dylib".into());
        v.push("libndi.dylib".into());
    } else {
        for d in &dirs {
            v.push(format!("{}/libndi.so.6", d));
            v.push(format!("{}/libndi.so.5", d));
        }
        for n in ["libndi.so.6", "libndi.so.5", "libndi.so"] {
            v.push(n.into());
            v.push(format!("/usr/local/lib/{}", n));
            v.push(format!("/usr/lib/{}", n));
        }
    }
    v
}

unsafe fn load() -> Result<Ndi, String> {
    let mut h = std::ptr::null_mut();
    for c in candidates() {
        h = dl::open(&c);
        if !h.is_null() {
            break;
        }
    }
    if h.is_null() {
        return Err("the NDI runtime isn't installed (get NDI Tools or the NDI SDK from ndi.video)".into());
    }
    macro_rules! sym {
        ($n:literal) => {{
            let f = dl::sym(h, concat!("NDIlib_", $n));
            if f.is_null() {
                return Err(format!("the NDI runtime has no NDIlib_{} (too old?)", $n));
            }
            std::mem::transmute(f)
        }};
    }
    let init: unsafe extern "C" fn() -> bool = sym!("initialize");
    if !init() {
        return Err("NDI can't start on this computer (its CPU isn't supported)".into());
    }
    Ok(Ndi {
        find_create_v2: sym!("find_create_v2"),
        find_destroy: sym!("find_destroy"),
        find_wait_for_sources: sym!("find_wait_for_sources"),
        find_get_current_sources: sym!("find_get_current_sources"),
        send_create: sym!("send_create"),
        send_destroy: sym!("send_destroy"),
        send_send_video_v2: sym!("send_send_video_v2"),
        send_send_audio_v2: sym!("send_send_audio_v2"),
        send_get_no_connections: sym!("send_get_no_connections"),
        recv_create_v3: sym!("recv_create_v3"),
        recv_destroy: sym!("recv_destroy"),
        recv_connect: sym!("recv_connect"),
        recv_capture_v2: sym!("recv_capture_v2"),
        recv_free_video_v2: sym!("recv_free_video_v2"),
        recv_free_audio_v2: sym!("recv_free_audio_v2"),
        recv_get_no_connections: sym!("recv_get_no_connections"),
    })
}

pub fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

#[cfg(unix)]
mod dl {
    use std::ffi::{c_char, c_int, c_void, CString};
    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    pub unsafe fn open(p: &str) -> *mut c_void {
        let c = CString::new(p).unwrap();
        dlopen(c.as_ptr(), 2 /* RTLD_NOW */)
    }
    pub unsafe fn sym(h: *mut c_void, n: &str) -> *mut c_void {
        let c = CString::new(n).unwrap();
        dlsym(h, c.as_ptr())
    }
}

#[cfg(windows)]
mod dl {
    use std::ffi::{c_char, c_void, CString};
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(h: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    pub unsafe fn open(p: &str) -> *mut c_void {
        let w: Vec<u16> = p.encode_utf16().chain(Some(0)).collect();
        LoadLibraryW(w.as_ptr())
    }
    pub unsafe fn sym(h: *mut c_void, n: &str) -> *mut c_void {
        let c = CString::new(n).unwrap();
        GetProcAddress(h, c.as_ptr())
    }
}
