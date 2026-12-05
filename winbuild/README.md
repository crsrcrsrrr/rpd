# Windows build (cross-compiled from Linux)

`winbuild/build.sh` builds `rpd.exe` for x86_64 Windows with ASIO + WASAPI audio and packages
it as `dist/rpd-<version>-setup.exe` (NSIS installer + uninstaller) and a portable zip.

Needs on the Linux host: cargo, zig (0.13), libclang + clang builtin headers (for asio-sys's
bindgen), python3, curl. One-time setup, all inside `winbuild/` (git-ignored):

| folder | what | from |
|---|---|---|
| `toolchain/` | official rustc + rust-std for `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-gnu`, same version | static.rust-lang.org `rustc-<v>-x86_64-unknown-linux-gnu.tar.xz`, `rust-std-<v>-…` (`install.sh --prefix=winbuild/toolchain`) |
| `dl/sdl/SDL2-2.32.10/` | SDL2 MinGW dev libs (SDL2.dll, import lib) | github.com/libsdl-org/SDL releases, `SDL2-devel-2.32.10-mingw.tar.gz` |
| `dl/asio/ASIOSDK/` | Steinberg ASIO SDK 2.3 (used under GPLv3) | steinberg.net/asiosdk |
| `dl/nsis/inst/makensis`, `dl/nsis/bin/nsis-3.13/` | NSIS compiler built from `nsis-3.13-src.tar.bz2` (`scons SKIPSTUBS=all SKIPPLUGINS=all SKIPUTILS=all SKIPMISC=all install-compiler`), stubs/plugins from `nsis-3.13.zip` | sourceforge.net/projects/nsis |

One fix-up after installing the toolchain: zig's mingw runtime and Rust's
`compiler_builtins` both define `___chkstk_ms`; delete the member holding it from
`toolchain/lib/rustlib/x86_64-pc-windows-gnu/lib/libcompiler_builtins-*.rlib`
(`nm -A` finds it, `ar d` removes it).

`bin/zigcc` adapts rustc's MinGW linker command line to `zig cc`; `bin/x86_64-w64-mingw32-dlltool`
wraps `zig dlltool`. `vendor/asio-sys` (used through `[patch.crates-io]`) makes one type opaque
so its bindgen layout checks hold under MinGW.
