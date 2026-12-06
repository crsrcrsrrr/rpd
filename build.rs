fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    // macOS runs rpd on the main thread (AppKit needs the editor's window there), so give it
    // the big stack the other platforms get from a spawned thread: message passing is
    // recursive, like Pd
    if os == "macos" {
        println!("cargo:rustc-link-arg-bins=-Wl,-stack_size,0x10000000");
    }
    // Windows: rpd.exe's icon, a resource object made by icon/make-icon.py (windres), so the
    // build needs no resource compiler
    if os == "windows" {
        let res = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("icon/rpd-res.o");
        println!("cargo:rerun-if-changed={}", res.display());
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}
