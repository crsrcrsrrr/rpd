//! MediaPipe Tasks through its C API (libmediapipe, as shipped in the mediapipe Python
//! wheel), loaded when first needed.  The structs are laid out as in mediapipe/tasks/c.
//! Each task runs in VIDEO mode (tracking between frames) on the GPU delegate, or the CPU
//! if the GPU can't run it.

use crate::track::{Face, Gesture, Hand, Pose, Results, Want};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

type Err = *mut *mut c_char;

#[repr(C)]
struct BaseOptions {
    model_asset_buffer: *const c_char,
    model_asset_buffer_count: u32,
    model_asset_path: *const c_char,
    file_descriptor: i32,
    delegate: i32,
    host_environment: i32,
    host_system: i32,
    host_version: *const c_char,
    ca_bundle_path: *const c_char,
    app_id: *const c_char,
    app_version: *const c_char,
    npu_dispatch_library_dir: *const c_char,
    cpu_num_threads: i32,
    cpu_use_xnnpack: bool,
    gpu_cached_kernel_path: *const c_char,
    gpu_serialized_model_dir: *const c_char,
    gpu_model_token: *const c_char,
    gpu_backend: i32,
    litert_runtime_handle: usize,
    litert_gpu_accelerator_handle: usize,
    litert_runtime_context: *mut c_void,
}

const CPU: i32 = 1;
const GPU: i32 = 2;
const VIDEO: i32 = 2;
const SRGB: i32 = 1;

impl BaseOptions {
    fn new(model: &CStr, delegate: i32) -> BaseOptions {
        let n = std::ptr::null();
        BaseOptions {
            model_asset_buffer: n,
            model_asset_buffer_count: 0,
            model_asset_path: model.as_ptr(),
            file_descriptor: -1,
            delegate,
            host_environment: 0,
            host_system: 0,
            host_version: n,
            ca_bundle_path: n,
            app_id: n,
            app_version: n,
            npu_dispatch_library_dir: n,
            cpu_num_threads: 0,
            cpu_use_xnnpack: false,
            gpu_cached_kernel_path: n,
            gpu_serialized_model_dir: n,
            gpu_model_token: n,
            gpu_backend: 0,
            litert_runtime_handle: 0,
            litert_gpu_accelerator_handle: 0,
            litert_runtime_context: std::ptr::null_mut(),
        }
    }
}

type Callback = Option<unsafe extern "C" fn()>;

#[repr(C)]
struct ClassifierOptions {
    display_names_locale: *const c_char,
    max_results: i32,
    score_threshold: f32,
    category_allowlist: *const *const c_char,
    category_allowlist_count: u32,
    category_denylist: *const *const c_char,
    category_denylist_count: u32,
}

impl ClassifierOptions {
    fn new() -> ClassifierOptions {
        ClassifierOptions {
            display_names_locale: std::ptr::null(),
            max_results: -1,
            score_threshold: 0.0,
            category_allowlist: std::ptr::null(),
            category_allowlist_count: 0,
            category_denylist: std::ptr::null(),
            category_denylist_count: 0,
        }
    }
}

#[repr(C)]
struct HandOptions {
    base: BaseOptions,
    running_mode: i32,
    num_hands: i32,
    min_detection: f32,
    min_presence: f32,
    min_tracking: f32,
    callback: Callback,
    user_data: *mut c_void,
}

#[repr(C)]
struct PoseOptions {
    base: BaseOptions,
    running_mode: i32,
    num_poses: i32,
    min_detection: f32,
    min_presence: f32,
    min_tracking: f32,
    segmentation_masks: bool,
    callback: Callback,
    user_data: *mut c_void,
}

#[repr(C)]
struct FaceOptions {
    base: BaseOptions,
    running_mode: i32,
    num_faces: i32,
    min_detection: f32,
    min_presence: f32,
    min_tracking: f32,
    blendshapes: bool,
    matrixes: bool,
    callback: Callback,
    user_data: *mut c_void,
}

#[repr(C)]
struct GestureOptions {
    base: BaseOptions,
    running_mode: i32,
    num_hands: i32,
    min_detection: f32,
    min_presence: f32,
    min_tracking: f32,
    canned: ClassifierOptions,
    custom: ClassifierOptions,
    callback: Callback,
    user_data: *mut c_void,
}

#[repr(C)]
struct NormalizedLandmark {
    x: f32,
    y: f32,
    z: f32,
    has_visibility: bool,
    visibility: f32,
    has_presence: bool,
    presence: f32,
    name: *const c_char,
}

#[repr(C)]
struct Landmarks {
    landmarks: *const NormalizedLandmark,
    count: u32,
}

#[repr(C)]
struct Category {
    index: i32,
    score: f32,
    category_name: *const c_char,
    display_name: *const c_char,
}

#[repr(C)]
struct Categories {
    categories: *const Category,
    count: u32,
}

#[repr(C)]
struct HandResult {
    handedness: *const Categories,
    handedness_count: u32,
    landmarks: *const Landmarks,
    landmarks_count: u32,
    world: *const c_void,
    world_count: u32,
}

#[repr(C)]
struct PoseResult {
    masks: *const c_void,
    masks_count: u32,
    landmarks: *const Landmarks,
    landmarks_count: u32,
    world: *const c_void,
    world_count: u32,
}

#[repr(C)]
struct FaceResult {
    landmarks: *const Landmarks,
    landmarks_count: u32,
    blendshapes: *const Categories,
    blendshapes_count: u32,
    matrixes: *const c_void,
    matrixes_count: u32,
}

#[repr(C)]
struct GestureResult {
    gestures: *const Categories,
    gestures_count: u32,
    handedness: *const Categories,
    handedness_count: u32,
    landmarks: *const Landmarks,
    landmarks_count: u32,
    world: *const c_void,
    world_count: u32,
}

type Create = unsafe extern "C" fn(*const c_void, *mut *mut c_void, Err) -> c_int;
type Detect = unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void, i64, *mut c_void, Err) -> c_int;
type CloseResult = unsafe extern "C" fn(*mut c_void);
type Close = unsafe extern "C" fn(*mut c_void, Err) -> c_int;

struct Task {
    create: Create,
    detect: Detect,
    close_result: CloseResult,
    close: Close,
}

struct Lib {
    image_new: unsafe extern "C" fn(c_int, c_int, c_int, *const u8, c_int, *mut *mut c_void, Err) -> c_int,
    image_free: unsafe extern "C" fn(*mut c_void),
    error_free: unsafe extern "C" fn(*mut c_void),
    hand: Task,
    pose: Task,
    face: Task,
    gesture: Task,
}

unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

/// The folder with libmediapipe and the models: $RPD_MEDIAPIPE, else a mediapipe folder
/// beside this piece (where the pieces manager unpacks it).
pub fn home() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("RPD_MEDIAPIPE").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    here().map(|d| d.join("mediapipe"))
}

/// The folder this piece's library is in.
fn here() -> Option<PathBuf> {
    #[cfg(unix)]
    unsafe {
        #[repr(C)]
        struct DlInfo {
            fname: *const c_char,
            fbase: *mut c_void,
            sname: *const c_char,
            saddr: *mut c_void,
        }
        extern "C" {
            fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
        }
        let mut i: DlInfo = std::mem::zeroed();
        if dladdr(here as *const c_void, &mut i) != 0 && !i.fname.is_null() {
            let p = PathBuf::from(CStr::from_ptr(i.fname).to_string_lossy().into_owned());
            return p.parent().map(|p| p.to_path_buf());
        }
        None
    }
    #[cfg(windows)]
    unsafe {
        extern "system" {
            fn GetModuleHandleExW(flags: u32, addr: *const c_void, module: *mut *mut c_void) -> i32;
            fn GetModuleFileNameW(module: *mut c_void, buf: *mut u16, n: u32) -> u32;
        }
        // FROM_ADDRESS | UNCHANGED_REFCOUNT
        let mut m = std::ptr::null_mut();
        if GetModuleHandleExW(0x4 | 0x2, here as *const c_void, &mut m) == 0 {
            return None;
        }
        let mut buf = vec![0u16; 4096];
        let n = GetModuleFileNameW(m, buf.as_mut_ptr(), buf.len() as u32) as usize;
        let p = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
        p.parent().map(|p| p.to_path_buf())
    }
}

fn lib_name() -> &'static str {
    if cfg!(windows) {
        "libmediapipe.dll"
    } else if cfg!(target_os = "macos") {
        "libmediapipe.dylib"
    } else {
        "libmediapipe.so"
    }
}

fn lib() -> Result<&'static Lib, String> {
    static L: OnceLock<Result<Lib, String>> = OnceLock::new();
    L.get_or_init(|| unsafe { load() }).as_ref().map_err(|e| e.clone())
}

unsafe fn load() -> Result<Lib, String> {
    let dir = home().ok_or("can't find the mediapipe folder")?;
    let p = dir.join(lib_name());
    let h = dl::open(&p.to_string_lossy());
    if h.is_null() {
        return Err(format!("can't load {} ({})", p.display(), dl::error()));
    }
    macro_rules! sym {
        ($n:expr) => {{
            let f = dl::sym(h, $n);
            if f.is_null() {
                return Err(format!("{} has no {} (another version?)", lib_name(), $n));
            }
            std::mem::transmute(f)
        }};
    }
    macro_rules! task {
        ($p:literal, $d:literal) => {
            Task {
                create: sym!(concat!($p, "Create")),
                detect: sym!(concat!($p, $d)),
                close_result: sym!(concat!($p, "CloseResult")),
                close: sym!(concat!($p, "Close")),
            }
        };
    }
    Ok(Lib {
        image_new: sym!("MpImageCreateFromUint8Data"),
        image_free: sym!("MpImageFree"),
        error_free: sym!("MpErrorFree"),
        hand: task!("MpHandLandmarker", "DetectForVideo"),
        pose: task!("MpPoseLandmarker", "DetectForVideo"),
        face: task!("MpFaceLandmarker", "DetectForVideo"),
        gesture: task!("MpGestureRecognizer", "RecognizeForVideo"),
    })
}

unsafe fn take_err(l: &Lib, e: *mut c_char) -> String {
    if e.is_null() {
        return "failed".into();
    }
    let s = CStr::from_ptr(e).to_string_lossy().into_owned();
    (l.error_free)(e as *mut c_void);
    s
}

/// One running task (a handle made with given options).
struct Running {
    handle: *mut c_void,
    task: &'static Task,
    /// the options it was made with: (how many, extra flag)
    key: (i32, bool),
}

impl Drop for Running {
    fn drop(&mut self) {
        unsafe {
            let mut e = std::ptr::null_mut();
            (self.task.close)(self.handle, &mut e);
            if let Ok(l) = lib() {
                if !e.is_null() {
                    (l.error_free)(e as *mut c_void);
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Hand,
    Pose,
    Face,
    Gesture,
}

impl Kind {
    fn model(self) -> &'static str {
        match self {
            Kind::Hand => "hand_landmarker.task",
            Kind::Pose => "pose_landmarker_full.task",
            Kind::Face => "face_landmarker.task",
            Kind::Gesture => "gesture_recognizer.task",
        }
    }
}

/// The MediaPipe side of the tracker: tasks made as they are wanted.
pub struct Mp {
    hand: Option<Running>,
    pose: Option<Running>,
    face: Option<Running>,
    gesture: Option<Running>,
    /// tasks that couldn't be made, and why (not tried again until the options change)
    failed: Vec<(Kind, (i32, bool), String)>,
    /// tasks running on the CPU (the GPU couldn't)
    pub on_cpu: Vec<&'static str>,
    last_ts: i64,
    gpu: bool,
}

unsafe impl Send for Mp {}

impl Mp {
    pub fn new() -> Mp {
        Mp { hand: None, pose: None, face: None, gesture: None, failed: vec![], on_cpu: vec![], last_ts: -1, gpu: true }
    }

    /// Make (or keep) the task for `kind` with these options.  Errors are reported once.
    fn ensure(&mut self, kind: Kind, key: (i32, bool), errs: &mut Vec<String>) -> bool {
        let slot = match kind {
            Kind::Hand => &mut self.hand,
            Kind::Pose => &mut self.pose,
            Kind::Face => &mut self.face,
            Kind::Gesture => &mut self.gesture,
        };
        if slot.as_ref().is_some_and(|r| r.key == key) {
            return true;
        }
        *slot = None;
        if self.failed.iter().any(|(k, kk, _)| *k == kind && *kk == key) {
            return false;
        }
        let r = make(kind, key, self.gpu);
        let r = match r {
            Ok(r) => Ok(r),
            // the GPU can't run it: the CPU then
            Err(e) if self.gpu => match make(kind, key, false) {
                Ok(r) => {
                    self.on_cpu.push(kind.model());
                    errs.push(format!("{} runs on the CPU (the GPU: {})", kind.model(), e));
                    Ok(r)
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        };
        match r {
            Ok(r) => {
                *slot = Some(r);
                true
            }
            Err(e) => {
                errs.push(format!("{}: {}", kind.model(), e));
                self.failed.push((kind, key, e));
                false
            }
        }
    }

    /// Track one frame (RGB, 3 bytes a pixel) with the MediaPipe tasks `want` asks this side
    /// for (`vision`: hands, body and face come from Apple Vision, so only the blendshapes and
    /// gestures are MediaPipe's).  New errors go to `errs`.
    pub fn track(&mut self, rgb: &[u8], w: usize, h: usize, ts_ms: i64, want: &Want, vision: bool, r: &mut Results, errs: &mut Vec<String>) {
        let l = match lib() {
            Ok(l) => l,
            Err(e) => {
                if !self.failed.iter().any(|(_, _, f)| *f == e) {
                    errs.push(e.clone());
                    self.failed.push((Kind::Hand, (-1, false), e));
                }
                return;
            }
        };
        if self.gpu != want.gpu {
            self.gpu = want.gpu;
            self.hand = None;
            self.pose = None;
            self.face = None;
            self.gesture = None;
            self.failed.clear();
            self.on_cpu.clear();
        }
        // VIDEO mode wants timestamps that only go up
        let ts = ts_ms.max(self.last_ts + 1);
        self.last_ts = ts;
        let mut img = std::ptr::null_mut();
        let mut e = std::ptr::null_mut();
        unsafe {
            if (l.image_new)(SRGB, w as c_int, h as c_int, rgb.as_ptr(), (w * h * 3) as c_int, &mut img, &mut e) != 0 {
                errs.push(format!("image: {}", take_err(l, e)));
                return;
            }
        }
        let do_hand = want.hands && !vision;
        let do_pose = want.pose && !vision;
        let do_face = (want.face && !vision) || want.blend;
        let do_gesture = want.gesture;
        if do_hand && self.ensure(Kind::Hand, (want.max_hands, false), errs) {
            let mut res: HandResult = unsafe { std::mem::zeroed() };
            if self.detect(l, Kind::Hand, img, ts, &mut res as *mut _ as *mut c_void, errs) {
                unsafe {
                    for i in 0..res.landmarks_count as usize {
                        let pts = points3(&*res.landmarks.add(i));
                        let (right, score) = if i < res.handedness_count as usize { handed(&*res.handedness.add(i)) } else { (false, 0.0) };
                        r.hands.push(Hand { right, score, pts });
                    }
                    (l.hand.close_result)(&mut res as *mut _ as *mut c_void);
                }
            }
        }
        if do_pose && self.ensure(Kind::Pose, (want.max_poses, false), errs) {
            let mut res: PoseResult = unsafe { std::mem::zeroed() };
            if self.detect(l, Kind::Pose, img, ts, &mut res as *mut _ as *mut c_void, errs) {
                unsafe {
                    for i in 0..res.landmarks_count as usize {
                        let ls = &*res.landmarks.add(i);
                        let pts = slice(ls).iter().map(|p| [p.x, p.y, p.z, if p.has_visibility { p.visibility } else { 1.0 }]).collect();
                        r.poses.push(Pose { pts });
                    }
                    (l.pose.close_result)(&mut res as *mut _ as *mut c_void);
                }
            }
        }
        if do_face && self.ensure(Kind::Face, (want.max_faces, want.blend), errs) {
            let mut res: FaceResult = unsafe { std::mem::zeroed() };
            if self.detect(l, Kind::Face, img, ts, &mut res as *mut _ as *mut c_void, errs) {
                unsafe {
                    if want.face && !vision {
                        for i in 0..res.landmarks_count as usize {
                            r.faces.push(Face { pts: points3(&*res.landmarks.add(i)) });
                        }
                    }
                    if want.blend {
                        for i in 0..res.blendshapes_count as usize {
                            let c = &*res.blendshapes.add(i);
                            let mut v = vec![0.0f32; 52];
                            for k in cats(c) {
                                if (0..52).contains(&k.index) {
                                    v[k.index as usize] = k.score;
                                }
                            }
                            r.blends.push(v);
                        }
                    }
                    (l.face.close_result)(&mut res as *mut _ as *mut c_void);
                }
            }
        }
        if do_gesture && self.ensure(Kind::Gesture, (want.max_hands, false), errs) {
            let mut res: GestureResult = unsafe { std::mem::zeroed() };
            if self.detect(l, Kind::Gesture, img, ts, &mut res as *mut _ as *mut c_void, errs) {
                unsafe {
                    for i in 0..res.gestures_count as usize {
                        let Some(top) = cats(&*res.gestures.add(i)).first() else { continue };
                        let name = cstr(top.category_name);
                        let right = i < res.handedness_count as usize && handed(&*res.handedness.add(i)).0;
                        let at = if i < res.landmarks_count as usize {
                            let ls = slice(&*res.landmarks.add(i));
                            ls.first().map(|p| [p.x, p.y]).unwrap_or_default()
                        } else {
                            [0.0; 2]
                        };
                        r.gestures.push(Gesture { name: if name.is_empty() { "None".into() } else { name }, score: top.score, right, at });
                    }
                    (l.gesture.close_result)(&mut res as *mut _ as *mut c_void);
                }
            }
        }
        unsafe { (l.image_free)(img) };
    }

    fn detect(&mut self, l: &Lib, kind: Kind, img: *mut c_void, ts: i64, res: *mut c_void, errs: &mut Vec<String>) -> bool {
        let run = match kind {
            Kind::Hand => &self.hand,
            Kind::Pose => &self.pose,
            Kind::Face => &self.face,
            Kind::Gesture => &self.gesture,
        };
        let Some(run) = run else { return false };
        let mut e = std::ptr::null_mut();
        let st = unsafe { (run.task.detect)(run.handle, img, std::ptr::null(), ts, res, &mut e) };
        if st != 0 {
            let msg = unsafe { take_err(l, e) };
            if !self.failed.iter().any(|(_, _, f)| *f == msg) {
                errs.push(format!("{}: {}", kind.model(), msg));
                self.failed.push((kind, (-2, false), msg));
            }
            return false;
        }
        true
    }
}

fn make(kind: Kind, key: (i32, bool), gpu: bool) -> Result<Running, String> {
    let l = lib()?;
    let dir = home().ok_or("no mediapipe folder")?;
    let model = dir.join(kind.model());
    if !model.is_file() {
        return Err(format!("no model {}", model.display()));
    }
    let path = cpath(&model);
    let base = BaseOptions::new(&path, if gpu { GPU } else { CPU });
    let (n, flag) = key;
    let n = n.max(1);
    let mut h = std::ptr::null_mut();
    let mut e = std::ptr::null_mut();
    let (task, st) = unsafe {
        match kind {
            Kind::Hand => {
                let o = HandOptions { base, running_mode: VIDEO, num_hands: n, min_detection: 0.5, min_presence: 0.5, min_tracking: 0.5, callback: None, user_data: std::ptr::null_mut() };
                (&l.hand, (l.hand.create)(&o as *const _ as *const c_void, &mut h, &mut e))
            }
            Kind::Pose => {
                let o = PoseOptions { base, running_mode: VIDEO, num_poses: n, min_detection: 0.5, min_presence: 0.5, min_tracking: 0.5, segmentation_masks: false, callback: None, user_data: std::ptr::null_mut() };
                (&l.pose, (l.pose.create)(&o as *const _ as *const c_void, &mut h, &mut e))
            }
            Kind::Face => {
                let o = FaceOptions { base, running_mode: VIDEO, num_faces: n, min_detection: 0.5, min_presence: 0.5, min_tracking: 0.5, blendshapes: flag, matrixes: false, callback: None, user_data: std::ptr::null_mut() };
                (&l.face, (l.face.create)(&o as *const _ as *const c_void, &mut h, &mut e))
            }
            Kind::Gesture => {
                let o = GestureOptions {
                    base,
                    running_mode: VIDEO,
                    num_hands: n,
                    min_detection: 0.5,
                    min_presence: 0.5,
                    min_tracking: 0.5,
                    canned: ClassifierOptions::new(),
                    custom: ClassifierOptions::new(),
                    callback: None,
                    user_data: std::ptr::null_mut(),
                };
                (&l.gesture, (l.gesture.create)(&o as *const _ as *const c_void, &mut h, &mut e))
            }
        }
    };
    if st != 0 || h.is_null() {
        return Err(unsafe { take_err(l, e) });
    }
    Ok(Running { handle: h, task, key })
}

fn cpath(p: &Path) -> CString {
    CString::new(p.to_string_lossy().replace('\0', "")).unwrap()
}

unsafe fn slice(l: &Landmarks) -> &[NormalizedLandmark] {
    if l.landmarks.is_null() {
        &[]
    } else {
        std::slice::from_raw_parts(l.landmarks, l.count as usize)
    }
}

unsafe fn points3(l: &Landmarks) -> Vec<[f32; 3]> {
    slice(l).iter().map(|p| [p.x, p.y, p.z]).collect()
}

unsafe fn cats(c: &Categories) -> &[Category] {
    if c.categories.is_null() {
        &[]
    } else {
        std::slice::from_raw_parts(c.categories, c.count as usize)
    }
}

unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

/// (right hand?, score) from a handedness classification
unsafe fn handed(c: &Categories) -> (bool, f32) {
    match cats(c).first() {
        Some(k) => (cstr(k.category_name).eq_ignore_ascii_case("right"), k.score),
        None => (false, 0.0),
    }
}

#[cfg(unix)]
mod dl {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }
    pub unsafe fn open(p: &str) -> *mut c_void {
        let c = CString::new(p).unwrap();
        dlopen(c.as_ptr(), 2)
    }
    pub unsafe fn sym(h: *mut c_void, n: &str) -> *mut c_void {
        let c = CString::new(n).unwrap();
        dlsym(h, c.as_ptr())
    }
    pub unsafe fn error() -> String {
        let e = dlerror();
        if e.is_null() {
            String::new()
        } else {
            CStr::from_ptr(e).to_string_lossy().into_owned()
        }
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
        let w: Vec<u16> = p.encode_utf16().chain(std::iter::once(0)).collect();
        LoadLibraryW(w.as_ptr())
    }
    pub unsafe fn sym(h: *mut c_void, n: &str) -> *mut c_void {
        let c = CString::new(n).unwrap();
        GetProcAddress(h, c.as_ptr())
    }
    pub unsafe fn error() -> String {
        std::io::Error::last_os_error().to_string()
    }
}
