#!/bin/sh
# Build rpd.app and a .dmg on macOS (run on a Mac, or by .github/workflows/release.yml).
#   macbuild/build-app.sh [target]     target: aarch64-apple-darwin (default: the host's)
# Output: macbuild/dist/rpd-<version>-macos-<arch>.dmg
set -e
M=$(cd "$(dirname "$0")" && pwd)
R=$(dirname "$M")
cd "$R"
VER=${RPD_VERSION:-$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)}
TARGET=${1:-$(rustc -vV | sed -n 's/^host: //p')}
case "$TARGET" in aarch64-*) ARCH=arm64 ;; x86_64-*) ARCH=x86_64 ;; *) ARCH=$TARGET ;; esac
export MACOSX_DEPLOYMENT_TARGET=11.0
# sdl2-sys bundles SDL2 with an old cmake_minimum_required, which CMake 4 refuses otherwise
export CMAKE_POLICY_VERSION_MINIMUM=3.5
# rpd only (the pieces are workspace default-members; they are not shipped yet)
CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release --locked --target "$TARGET" -p rpd

APP="$M/stage/rpd.app"
rm -rf "$M/stage" && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$M/dist"
cp "target/$TARGET/release/rpd" "$APP/Contents/MacOS/rpd"
sed "s/@VERSION@/$VER/g" "$M/Info.plist" > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"
FONT=${RPD_FONT:-$M/fonts/LiberationMono-Regular.ttf}
cp "$FONT" "$APP/Contents/Resources/"
cp "$M/fonts/DejaVuSansMono.ttf" "$M/fonts/DejaVu-LICENSE.txt" "$APP/Contents/Resources/"
cp icon/rpd.icns "$APP/Contents/Resources/"
cp LICENSE "$APP/Contents/Resources/LICENSE.txt"
cp "$M/README-macos.txt" "$APP/Contents/Resources/"
mkdir -p "$APP/Contents/Resources/examples" && cp examples/*.pd "$APP/Contents/Resources/examples/"
# no non-system libraries may remain (SDL2 is linked in)
if otool -L "$APP/Contents/MacOS/rpd" | tail -n +2 | grep -vE '^\s*(/usr/lib/|/System/)'; then
  echo "error: rpd links libraries outside the system" >&2
  exit 1
fi
# ad-hoc signature (no Apple Developer ID): Gatekeeper asks once, see README-macos.txt
codesign --force --deep --sign - "$APP"
codesign --verify --verbose "$APP"

# the disk image: rpd.app, a link to /Applications, the readme
D="$M/stage/dmg"
mkdir -p "$D"
cp -R "$APP" "$D/"
ln -s /Applications "$D/Applications"
cp "$M/README-macos.txt" "$D/"
OUT="$M/dist/rpd-$VER-macos-$ARCH.dmg"
rm -f "$OUT"
hdiutil create -volname "rpd $VER" -srcfolder "$D" -ov -format UDZO "$OUT"
ls -la "$OUT"
