# source this (from build.sh, or `. winbuild/env.sh` in sh/bash/zsh): cross-compile rpd for
# Windows (x86_64-pc-windows-gnu) with the official rustc in winbuild/toolchain and zig as
# the mingw C toolchain / linker.  See winbuild/README.md for the one-time setup.
if [ -n "$ZSH_VERSION" ]; then _here=${(%):-%x}; else _here=${BASH_SOURCE:-$0}; fi
W=${W:-$(cd "$(dirname "$_here")" && pwd)}
export RUSTC=$W/toolchain/bin/rustc
export CARGO_TARGET_DIR=$W/target
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=$W/bin/zigcc
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C link-self-contained=no -L $W/dl/sdl/SDL2-2.32.10/x86_64-w64-mingw32/lib"
export CC_x86_64_pc_windows_gnu=$W/bin/zigcc
export CXX_x86_64_pc_windows_gnu=$W/bin/zigcxx
export AR_x86_64_pc_windows_gnu=$W/bin/zigar
export CPAL_ASIO_DIR=$W/dl/asio/ASIOSDK
# libclang for asio-sys's bindgen, with its own builtin headers + zig's mingw headers
CLANG_VER=${CLANG_VER:-21}
ZIG_LIB=${ZIG_LIB:-$(zig env | sed -n 's/.*"lib_dir": *"\([^"]*\)".*/\1/p')}
export LIBCLANG_PATH=${LIBCLANG_PATH:-/usr/lib/llvm/$CLANG_VER/lib}
export BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_gnu="--target=x86_64-pc-windows-gnu -isystem /usr/lib/clang/$CLANG_VER/include -I$ZIG_LIB/libc/include/any-windows-any -I$ZIG_LIB/libc/include/generic-mingw -I$ZIG_LIB/libcxx/include -D_WIN32 -DWIN32"
export PATH=$W/bin:$PATH
