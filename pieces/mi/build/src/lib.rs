//! For a module crate's build.rs: compile Mutable Instruments' code from
//! pieces/mi/eurorack (as on the desktop: TEST defined) and the crate's own shim.
//!
//! ```ignore
//! mi_build::compile("plaits", &["plaits/dsp", "plaits/resources.cc", "stmlib/dsp", "stmlib/utils/random.cc"], &[]);
//! ```

use std::path::{Path, PathBuf};

/// The vendored sources (pieces/mi/eurorack), from the crate being built.
pub fn root() -> PathBuf {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    here.join("../eurorack").canonicalize().expect("pieces/mi/eurorack")
}

fn walk(p: &Path, out: &mut Vec<PathBuf>, skip: &[&str]) {
    if p.is_dir() {
        let mut v: Vec<_> = std::fs::read_dir(p).unwrap().flatten().map(|e| e.path()).collect();
        v.sort();
        for e in v {
            walk(&e, out, skip);
        }
    } else if matches!(p.extension().and_then(|e| e.to_str()), Some("cc" | "cpp")) {
        let s = p.to_string_lossy();
        if !skip.iter().any(|k| s.contains(k)) {
            out.push(p.to_path_buf());
        }
    }
}

/// Compile `paths` (files, or folders: every .cc in them, deeper too) under the vendored
/// root -- leaving out any whose path contains one of `skip` -- and src/shim.cc, into a
/// static library `name`.
pub fn compile(name: &str, paths: &[&str], skip: &[&str]) {
    compile_with(name, paths, skip, &[])
}

/// The same, with extra defines (`NAME` or `NAME=value`).
pub fn compile_with(name: &str, paths: &[&str], skip: &[&str], defines: &[&str]) {
    let root = root();
    let mut files = vec![];
    for p in paths {
        walk(&root.join(p), &mut files, skip);
    }
    let shim = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("src/shim.cc");
    files.push(shim.clone());
    let mut b = cc::Build::new();
    b.cpp(true)
        .include(&root)
        .define("TEST", None)
        .define("_USE_MATH_DEFINES", None)
        .flag_if_supported("-std=c++14")
        .flag_if_supported("-fno-exceptions")
        .flag_if_supported("-fno-rtti")
        .flag_if_supported("-w")
        // upstream's desktop (TEST) paths lean on headers the firmware pulled in elsewhere
        .flag("-include")
        .flag("cstdio")
        .flag("-include")
        .flag("cstring")
        .opt_level(2)
        .warnings(false);
    for d in defines {
        match d.split_once('=') {
            Some((k, v)) => b.define(k, Some(v)),
            None => b.define(d, None),
        };
    }
    b.files(&files).compile(name);
    println!("cargo:rerun-if-changed={}", shim.display());
    println!("cargo:rerun-if-changed=build.rs");
}
