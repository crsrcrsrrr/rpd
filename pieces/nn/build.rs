//! Builds the backend (backend/backend.cc against libtorch) as a shared library, which the
//! piece carries inside itself and loads at run time.  libtorch: $LIBTORCH, or the one the
//! piece uses, <data>/rpd/nn/libtorch (pieces/nn/fetch-libtorch.sh puts it there).

use std::path::PathBuf;
use std::process::Command;

fn data_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.map(|h| h.join(".local/share")))
    }
}

fn main() {
    println!("cargo:rerun-if-changed=backend/backend.cc");
    println!("cargo:rerun-if-env-changed=LIBTORCH");
    let torch = std::env::var_os("LIBTORCH")
        .map(PathBuf::from)
        .or_else(|| data_dir().map(|d| d.join("rpd/nn/libtorch")))
        .filter(|p| p.join("include/torch/script.h").exists())
        .expect("nn: libtorch not found: run pieces/nn/fetch-libtorch.sh (or set LIBTORCH to an unpacked libtorch)");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("backend.so");
    let inc = torch.join("include");
    let cxx = std::env::var("CXX").unwrap_or_else(|_| "c++".into());
    let mut c = Command::new(cxx);
    c.args(["-shared", "-fPIC", "-O2", "-std=c++17", "-D_GLIBCXX_USE_CXX11_ABI=1", "-w"])
        .arg("-I")
        .arg(&inc)
        .arg("-I")
        .arg(inc.join("torch/csrc/api/include"))
        .arg("backend/backend.cc")
        .arg("-o")
        .arg(&out)
        .arg("-L")
        .arg(torch.join("lib"))
        .args(["-ltorch", "-ltorch_cpu", "-lc10"]);
    if cfg!(target_os = "macos") {
        c.args(["-Wl,-rpath,@loader_path/libtorch/lib"]);
    } else {
        c.args(["-Wl,--no-as-needed", "-Wl,-rpath,$ORIGIN/libtorch/lib", "-s"]);
    }
    let st = c.status().expect("nn: can't run the C++ compiler");
    assert!(st.success(), "nn: building the backend failed");
    println!("cargo:rustc-env=NN_BACKEND={}", out.display());
}
