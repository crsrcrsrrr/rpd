//! Pd arrays for pieces (e.g. [cir~] recording into one).  A library opts in by exporting
//!
//!     void rpd_piece_arrays(const RArrays *host)
//!
//! which rpd calls once when it opens the library (see rpd_piece::arrays).  The host's
//! `find` looks the name up in the World of the call in progress: piece calls that may use
//! arrays (msg, tick, dsp, perform) run inside [`with`], which points CUR at it.  Outside
//! such a call `find` returns null.  The piece interface (ABI) is unchanged.

use crate::engine::World;
use rpd_piece::arrays::RArrays;
use std::cell::Cell;
use std::ffi::{c_char, c_void, CStr};
use std::path::Path;

const ENTRY: &str = "rpd_piece_arrays";

thread_local! {
    /// the World of the piece call in progress on this thread (null: none)
    static CUR: Cell<*mut World> = const { Cell::new(std::ptr::null_mut()) };
}

unsafe extern "C" fn find(name: *const c_char, len: *mut u32) -> *mut f32 {
    let w = CUR.with(|c| c.get());
    if w.is_null() || name.is_null() {
        return std::ptr::null_mut();
    }
    let Ok(name) = CStr::from_ptr(name).to_str() else { return std::ptr::null_mut() };
    let Some(arr) = (*w).arrays.get(name) else { return std::ptr::null_mut() };
    // nothing else holds a borrow while a piece runs (single-threaded engine)
    let v = &mut *arr.as_ptr();
    if !len.is_null() {
        *len = v.len().min(u32::MAX as usize) as u32;
    }
    v.as_mut_ptr()
}

static HOST: RArrays = RArrays { version: 1, find };

/// A piece library was opened: hand it the arrays, if it asks for them.
pub fn found(p: &Path) {
    let f = unsafe { crate::frametap::dl::sym(p, ENTRY) };
    if !f.is_null() {
        let f = unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*const RArrays)>(f) };
        unsafe { f(&HOST) };
    }
}

/// Run a piece call with `w`'s arrays reachable through `find`.
pub fn with<R>(w: &mut World, f: impl FnOnce() -> R) -> R {
    let prev = CUR.with(|c| c.replace(w as *mut World));
    let r = f();
    CUR.with(|c| c.set(prev));
    r
}
