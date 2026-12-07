//! Open patches for pieces (e.g. [peer] editing a patch together with others).  A library
//! opts in by exporting
//!
//!     void rpd_piece_doc(const char *path, const char *text, const char *applied)
//!         the editor's patch at `path` (absolute) now reads `text` (a whole .pd file):
//!         called when a patch opens and after every change to it (edits, undo, history);
//!         `applied`: the change from rpd_piece_doc_next this came from (it was merged
//!         with changes made here if `text` differs), else null
//!     int  rpd_piece_doc_next(const char **path, const char **text, const char **base)
//!         1 and the next change the piece wants made: patch `path` should read `text`,
//!         made from `base` (may be null); all valid until the next call; 0 when none
//!
//! The editor polls `rpd_piece_doc_next` every frame.  If the open patch has changed here
//! since `base`, both changes are merged (src/gui/merge.rs).  A change to an open patch is morphed
//! into it (unchanged boxes keep running) and recorded in its history; a change to a patch
//! that isn't open is written to its file.  Libraries that don't export both are left
//! alone; the piece interface (ABI) is unchanged.

use std::ffi::{c_char, c_int, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

type DocFn = unsafe extern "C" fn(*const c_char, *const c_char, *const c_char);
type NextFn = unsafe extern "C" fn(*mut *const c_char, *mut *const c_char, *mut *const c_char) -> c_int;

static TAPS: Mutex<Vec<(DocFn, NextFn)>> = Mutex::new(Vec::new());

/// A piece library was opened: remember its patch entry points, if it has them.
pub fn found(p: &Path) {
    let (d, n) = unsafe { (crate::frametap::dl::sym(p, "rpd_piece_doc"), crate::frametap::dl::sym(p, "rpd_piece_doc_next")) };
    if d.is_null() || n.is_null() {
        return;
    }
    let (d, n) = unsafe { (std::mem::transmute::<*mut std::ffi::c_void, DocFn>(d), std::mem::transmute::<*mut std::ffi::c_void, NextFn>(n)) };
    let mut t = TAPS.lock().unwrap_or_else(|e| e.into_inner());
    if !t.iter().any(|(g, _)| *g as usize == d as usize) {
        t.push((d, n));
    }
}

/// Whether any piece listens (so the editor needn't make snapshots for nobody).
pub fn active() -> bool {
    !TAPS.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// Tell the pieces that the patch at `path` now reads `text` (made by applying their
/// change `applied`, if it was).
pub fn changed(path: &Path, text: &str, applied: Option<&str>) {
    let path = canonical(path);
    let (Ok(p), Ok(t)) = (CString::new(path.to_string_lossy().as_bytes()), CString::new(text.replace('\0', ""))) else { return };
    let a = applied.and_then(|a| CString::new(a.replace('\0', "")).ok());
    let ap = a.as_ref().map_or(std::ptr::null(), |a| a.as_ptr());
    for (d, _) in TAPS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        unsafe { d(p.as_ptr(), t.as_ptr(), ap) };
    }
}

/// A change a piece wants made: the patch at `path` should read `text`, made from `base`.
pub struct Change {
    pub path: PathBuf,
    pub text: String,
    pub base: Option<String>,
}

/// The changes pieces want made, oldest first.
pub fn incoming() -> Vec<Change> {
    let taps: Vec<NextFn> = TAPS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|t| t.1).collect();
    let mut v = vec![];
    for next in taps {
        // (bounded: a piece that never says 0 can't hold the editor)
        for _ in 0..64 {
            let (mut p, mut t, mut b) = (std::ptr::null(), std::ptr::null(), std::ptr::null());
            if unsafe { next(&mut p, &mut t, &mut b) } == 0 || p.is_null() || t.is_null() {
                break;
            }
            let s = |x: *const c_char| unsafe { CStr::from_ptr(x).to_string_lossy().into_owned() };
            v.push(Change { path: PathBuf::from(s(p)), text: s(t), base: (!b.is_null()).then(|| s(b)) });
        }
    }
    v
}

/// The form of a path both sides agree on.
pub fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}
