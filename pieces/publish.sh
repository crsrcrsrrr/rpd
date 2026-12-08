#!/bin/sh
# Publish pieces to the piece server, which the pieces manager (PCS+) reads:
# a GitHub release tagged "pieces" holding pieces.txt (the index) and one zip per piece and
# platform (<crate>-<platform>.zip: <class>.rpdp plus its help files).
#
# Usage: pieces/publish.sh [--local DIR] [crate ...]
#   crate     pieces to publish (default: every crate in PIECES below), built for this machine
#   --local   write the server folder to DIR instead of uploading (test it with
#             RPD_PIECE_SERVER=file://DIR rpd, or host DIR on any web server)
# Each run updates only this platform's lines; run it on each platform (or in CI) to add
# the others.  Needs gh (logged in) for uploading.
#   RPD_TARGET=x86_64-pc-windows-gnu  cross-builds the pieces for Windows from Linux (with
#             winbuild/env.sh: zig as the linker) and publishes those instead; the native
#             build of the same pieces gives the names and descriptions for the index.
set -e
cd "$(dirname "$0")/.."
REPO=crsrcrsrrr/rpd
TAG=pieces
# crate:class it makes[:its folder, if not pieces/<crate>[:bundle]].  Pieces with the same
# bundle go in one zip (<bundle>-<platform>.zip), which each of their index lines names:
# installing any of them installs them all.  A crate making several classes lists them
# with + (each gets its own <class>.rpdp, the same library).
PIECES="browser:browser~ field:field chaos:chaos~ pll:pll~ cir:cir~ stat:stat peer:peer dmx:dmx+dmx.grid ndi:ndi.send~+ndi.receive~ noise:noise.white~+noise.pink~+noise.brown~+noise.blue~+noise.violet~+noise.grey~+noise.velvet~+noise.dust~+noise.lfsr~+noise.step~ shady:shady.out+shady.solid+shady.osc+shady.noise+shady.shape+shady.gradient+shady.rotate+shady.scale+shady.kaleid+shady.color+shady.invert+shady.mix+shady.add+shady.mult+shady.prender+shady.pgrid+shady.pnoise+shady.pcolor+shady.pcircle+shady.particle+shady.pcloud+shady.ptransform:pieces/shady:shady"
# the analog filters: crate af-NAME, class af.NAME~, in pieces/filters/NAME, one download
for f in ladder ota diode sk svf steiner cmos polivoks lpg dual; do
    PIECES="$PIECES af-$f:af.$f~:pieces/filters/$f:af-filters"
done
# the analog oscillators: crate ao-NAME, class ao.NAME~, in pieces/oscillators/NAME, one download
for f in saw tri dco cmos wien; do
    PIECES="$PIECES ao-$f:ao.$f~:pieces/oscillators/$f:ao-oscillators"
done
# the early test equipment: crate te-NAME, class te.NAME~, in pieces/testgear/NAME, one download
for f in bfo scope meter analyzer counter strobe distortion; do
    PIECES="$PIECES te-$f:te.$f~:pieces/testgear/$f:te-testgear"
done
# Mutable Instruments modules: crate mi-NAME, class mi.NAME~, in pieces/mi/NAME, each its own download
for f in plaits rings elements tides2 warps beads; do
    PIECES="$PIECES mi-$f:mi.$f~:pieces/mi/$f"
done
# [nn~]: neural audio models through libtorch (the piece downloads libtorch itself; its
# build needs libtorch's headers: pieces/nn/fetch-libtorch.sh).  libtorch has no build for
# Intel Macs, and the Windows one is MSVC's (not the MinGW cross-build's): Linux and Apple
# Silicon only.
PIECES="$PIECES nn:nn~"
# MediaPipe hands / gestures / pose / face (its models are built in)
PIECES="$PIECES mptrack:mediapipe:pieces/mediapipe:mediapipe"

local_dir=
if [ "$1" = "--local" ]; then
    local_dir="$2"
    shift 2
    [ -n "$local_dir" ] || { echo "--local needs a folder" >&2; exit 1; }
fi
want="$*"

case "$(uname -s)" in
    Darwin) os=macos; pre=lib; ext=dylib ;;
    MINGW*|MSYS*|CYGWIN*) os=windows; pre=; ext=dll ;;
    *) os=linux; pre=lib; ext=so ;;
esac
arch=$(uname -m)
[ "$arch" = arm64 ] && arch=aarch64
[ "$arch" = amd64 ] && arch=x86_64
# the native library names (for reading the pieces' info), before a cross target changes them
npre=$pre; next=$ext
target="${RPD_TARGET:-}"
if [ -n "$target" ]; then
    case "$target" in
        *windows*) os=windows; pre=; ext=dll ;;
        *apple*) os=macos; pre=lib; ext=dylib ;;
        *linux*) os=linux; pre=lib; ext=so ;;
        *) echo "RPD_TARGET: unknown target $target" >&2; exit 1 ;;
    esac
    arch=${target%%-*}
fi
platform="$os-$arch"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

crates=
for pair in $PIECES; do
    c=${pair%%:*}
    if [ -z "$want" ] || echo " $want " | grep -q " $c "; then crates="$crates $c"; fi
done
[ -n "$crates" ] || { echo "nothing to publish (known: $PIECES)" >&2; exit 1; }
if echo " $crates " | grep -q " nn "; then
    case "$platform" in
        linux-x86_64|macos-aarch64) pieces/nn/fetch-libtorch.sh ;;
        *) echo "nn: no libtorch for $platform: skipped"; crates=$(echo " $crates " | sed 's/ nn / /') ;;
    esac
    [ -n "$(echo $crates)" ] || exit 0
fi

cargo build --release -p rpd $(for c in $crates; do printf -- '-p %s ' "$c"; done)
libdir=target/release
if [ -n "$target" ]; then
    if [ "$os" = windows ]; then
        # in a subshell: env.sh switches rustc and the target folder
        (W="$PWD/winbuild" && . winbuild/env.sh && CARGO_PROFILE_RELEASE_DEBUG=0 \
            cargo build --release --target "$target" $(for c in $crates; do printf -- '-p %s ' "$c"; done))
        libdir="winbuild/target/$target/release"
    else
        cargo build --release --target "$target" $(for c in $crates; do printf -- '-p %s ' "$c"; done)
        libdir="target/$target/release"
    fi
fi

# the current index: from the folder, or from the release (empty if there is none yet)
if [ -n "$local_dir" ]; then
    mkdir -p "$local_dir"
    [ -f "$local_dir/pieces.txt" ] && cp "$local_dir/pieces.txt" "$stage/old.txt"
else
    gh release download "$TAG" -R "$REPO" -p pieces.txt -D "$stage" 2>/dev/null && mv "$stage/pieces.txt" "$stage/old.txt" || true
fi
touch "$stage/old.txt"

: > "$stage/new.txt"
files=
for c in $crates; do
    entry=$(echo " $PIECES " | tr ' ' '\n' | grep "^$c:")
    class=$(echo "$entry" | cut -d: -f2)
    dir=$(echo "$entry" | cut -d: -f3)
    [ -n "$dir" ] || dir="pieces/$c"
    bundle=$(echo "$entry" | cut -d: -f4)
    [ -n "$bundle" ] || bundle="$c"
    # the library file is named after the crate, - as _
    lib="$libdir/$pre$(echo "$c" | tr - _).$ext"
    nlib="target/release/$npre$(echo "$c" | tr - _).$next"
    version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$dir/Cargo.toml" | head -1)
    zip="$bundle-$platform.zip"
    mkdir -p "$stage/$bundle"
    for k in $(echo "$class" | tr + ' '); do
        cp "$lib" "$stage/$bundle/$k.rpdp"
        # (release builds keep debug info: drop it, it can be most of the file)
        [ "$os" = linux ] && strip --strip-unneeded "$stage/$bundle/$k.rpdp"
        for f in "$dir"/help/"$k"-*; do
            [ -f "$f" ] && cp "$f" "$stage/$bundle/"
        done
    done
    # [browser~] ships with rpd-cef and its CEF runtime (in cef/, unpacked beside the pieces)
    if [ "$c" = browser ] && [ "$os" = linux ]; then
        pieces/cefhost/install.sh >/dev/null
        data="${XDG_DATA_HOME:-$HOME/.local/share}/rpd/cef"
        rt=$(dirname "$(readlink -f "$data/rpd-cef")")
        mkdir -p "$stage/$bundle/cef/locales"
        for f in rpd-cef libcef.so libvk_swiftshader.so libvulkan.so.1 vk_swiftshader_icd.json icudtl.dat \
                 v8_context_snapshot.bin resources.pak chrome_100_percent.pak chrome_200_percent.pak CREDITS.html; do
            cp "$rt/$f" "$stage/$bundle/cef/"
        done
        cp "$rt"/locales/en-US*.pak "$stage/$bundle/cef/locales/"
        strip --strip-unneeded "$stage/$bundle/cef/libcef.so" "$stage/$bundle/cef/rpd-cef"
        echo "added the CEF runtime from $rt"
    fi
    # macOS: rpd-cef.app (the CEF framework and helper apps inside), as cef/rpd-cef.app
    if [ "$c" = browser ] && [ "$os" = macos ] && [ -z "$target" ]; then
        pieces/cefhost/install.sh >/dev/null
        app="$HOME/Library/Application Support/rpd/cef/rpd-cef.app"
        mkdir -p "$stage/$bundle/cef"
        rm -rf "$stage/$bundle/cef/rpd-cef.app"
        cp -R "$app" "$stage/$bundle/cef/"
        echo "added rpd-cef.app from $app"
    fi
    # [mediapipe] ships with MediaPipe's runtime and models (in mediapipe/, beside the piece);
    # none for Intel Macs, where it tracks with Apple Vision only
    if [ "$c" = mptrack ]; then
        pieces/mediapipe/fetch.sh "$stage/$bundle/mediapipe" "$platform" >/dev/null \
            && echo "added MediaPipe's runtime and models" \
            || { rm -rf "$stage/$bundle/mediapipe"; echo "no MediaPipe runtime for $platform"; }
    fi
    # (a bundle's zip is written again with each of its pieces: the last holds them all)
    python3 - "$stage/$zip" "$stage/$bundle" <<'EOF'
import os, sys, zipfile
root = sys.argv[2]
with zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED) as z:
    for d, _, fs in sorted(os.walk(root)):
        for f in sorted(fs):
            p = os.path.join(d, f)
            z.write(p, os.path.relpath(p, root))
EOF
    case " $files " in *" $stage/$zip "*) ;; *) files="$files $stage/$zip" ;; esac
    # name, category and description come from the piece itself
    ./target/release/rpd -pieceinfo "$nlib" | while IFS="$(printf '\t')" read -r name cat about; do
        printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$name" "$version" "$cat" "$platform" "$zip" "$about" >> "$stage/new.txt"
    done
    echo "packed $zip ($class $version)"
done

# keep other platforms' lines and other pieces; replace ours
{
    echo "# rpd piece server index: name, version, category, platform, file, about (tab-separated)"
    grep -v '^#' "$stage/old.txt" | while IFS= read -r line; do
        name=$(printf '%s' "$line" | cut -f1)
        plat=$(printf '%s' "$line" | cut -f4)
        if [ "$plat" = "$platform" ] && cut -f1 "$stage/new.txt" | grep -qxF "$name"; then continue; fi
        [ -n "$line" ] && printf '%s\n' "$line"
    done
    cat "$stage/new.txt"
} > "$stage/pieces.txt"

if [ -n "$local_dir" ]; then
    cp $files "$stage/pieces.txt" "$local_dir/"
    echo "wrote $local_dir (try: RPD_PIECE_SERVER=file://$(cd "$local_dir" && pwd) rpd)"
else
    if ! gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
        gh release create "$TAG" -R "$REPO" --prerelease --latest=false --title "rpd pieces" \
            --notes "The piece server: rpd's pieces manager (PCS+) lists and installs these. Published by pieces/publish.sh."
    fi
    gh release upload "$TAG" -R "$REPO" --clobber $files "$stage/pieces.txt"
    echo "published to https://github.com/$REPO/releases/tag/$TAG"
fi
cat "$stage/pieces.txt"
