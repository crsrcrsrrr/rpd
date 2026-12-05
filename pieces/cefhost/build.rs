fn main() {
    // libcef sits beside rpd-cef in the CEF folder
    #[cfg(target_os = "linux")]
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
}
