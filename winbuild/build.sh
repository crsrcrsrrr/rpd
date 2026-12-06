#!/bin/sh
# Cross-build rpd for Windows (x86_64) and package it: dist/rpd-<ver>-setup.exe (NSIS
# installer + uninstaller) and dist/rpd-<ver>-windows-x64.zip (portable).
set -e
W=$(cd "$(dirname "$0")" && pwd); export W
R=$(dirname "$W")
. "$W/env.sh"
VER=$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$R/Cargo.toml" | head -1)
cd "$R"
# rpd only: the pieces are workspace default-members, and browser.dll does not link with zig yet
CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release --target x86_64-pc-windows-gnu -p rpd
S="$W/stage/rpd"
rm -rf "$W/stage" && mkdir -p "$S" "$W/dist"
cp "$W/target/x86_64-pc-windows-gnu/release/rpd.exe" "$S/"
cp "$W/dl/sdl/SDL2-2.32.10/x86_64-w64-mingw32/bin/SDL2.dll" "$S/"
cp /usr/share/fonts/TTF/liberation/LiberationMono-Regular.ttf "$S/"
cp "$W/../macbuild/fonts/DejaVuSansMono.ttf" "$S/"
cp "$W/../icon/rpd.ico" "$S/"
mkdir -p "$S/examples" && cp "$W/../examples/"*.pd "$S/examples/"
sed 's/$/\r/' "$W/README-windows.txt" > "$S/README-windows.txt"
sed 's/$/\r/' /usr/share/licenses/GPL-3 > "$S/COPYING.txt"
{
  echo "rpd $VER -- credits and licenses of the parts of this Windows build"
  echo "=================================================================="
  echo
  echo "rpd: a Pure Data engine and patch editor written in Rust, ported by s.tonus,"
  echo "written with Claude Code (Anthropic). This build: GNU GPL v3 (COPYING.txt)."
  echo
  echo "Pure Data (Miller Puckette and others), BSD 3-clause: the behaviour rpd follows."
  echo "expr (Shahrokh Yadegari), bob~: as in Pd."
  echo "Gem (Mark Danks, Guenter Geiger, IOhannes m zmoelnig, James Tittle II, Chris Clepper),"
  echo "GPL-2.0-or-later: the design rpd's Gem objects follow."
  echo
  echo "Steinberg ASIO SDK 2.3 (c) Steinberg Media Technologies GmbH, used under the GPLv3."
  echo "ASIO is a trademark and software of Steinberg Media Technologies GmbH."
  echo
  echo "Rust crates: sdl2, fontdue, cpal, asio-sys, midir, symphonia, hound, rtrb, ctrlc,"
  echo "portable-pty (Wez Furlong, MIT) and vt100 (Jesse Luehrs, MIT) for [term],"
  echo "and their dependencies (MIT / Apache-2.0 / zlib / MPL-2.0)."
  echo
  echo "------------------------------------------------------------------"
  echo "SDL2 (SDL2.dll), zlib license:"
  echo
  cat "$W/dl/sdl/SDL2-2.32.10/LICENSE.txt"
  echo
  echo "------------------------------------------------------------------"
  echo "Liberation Mono (LiberationMono-Regular.ttf), Copyright (c) 2012 Red Hat, Inc.,"
  echo "SIL Open Font License 1.1:"
  echo
  cat /usr/share/licenses/OFL-1.1
  echo
  echo "------------------------------------------------------------------"
  echo "DejaVu Sans Mono (DejaVuSansMono.ttf), for characters Liberation Mono lacks:"
  echo
  cat "$W/../macbuild/fonts/DejaVu-LICENSE.txt"
} | sed 's/$/\r/' > "$S/LICENSES.txt"
KB=$(du -sk "$S" | cut -f1)
OUT="$W/dist/rpd-$VER-windows-x64-setup.exe"
NSISDIR="$W/dl/nsis/bin/nsis-3.13" "$W/dl/nsis/inst/makensis" -V2 -DVERSION="$VER" -DVERNUM="${VER%%-*}" -DSTAGE="$S" -DOUTFILE="$OUT" -DSIZE_KB="$KB" "$W/rpd.nsi"
rm -f "$W/dist/rpd-$VER-windows-x64.zip"
(cd "$W/stage" && python3 -I -c "import shutil,sys;shutil.make_archive(sys.argv[1],'zip','.','rpd')" "$W/dist/rpd-$VER-windows-x64")
ls -la "$W/dist"
