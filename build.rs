fn main() {
    // macOS runs rpd on the main thread (AppKit needs the editor's window there), so give it
    // the big stack the other platforms get from a spawned thread: message passing is
    // recursive, like Pd
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-stack_size,0x10000000");
    }
}
