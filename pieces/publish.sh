#!/bin/sh
# Publish pieces to the piece server, which the pieces manager (PCS) reads:
# a GitHub release tagged "pieces" holding pieces.txt (the index) and one zip per piece and
# platform (<crate>-<platform>.zip: <class>.rpdp plus its help files).
#
# Usage: pieces/publish.sh [--local DIR] [crate ...]
#   crate     pieces to publish (default: every crate in PIECES below), built for this machine
#   --local   write the server folder to DIR instead of uploading (test it with
#             RPD_PIECE_SERVER=file://DIR rpd, or host DIR on any web server)
# Each run updates only this platform's lines; run it on each platform (or in CI) to add
# the others.  Needs gh (logged in) for uploading.
set -e
cd "$(dirname "$0")/.."
REPO=crsrcrsrrr/rpd
TAG=pieces
# crate -> class it makes
PIECES="browser:browser~ field:field"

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
platform="$os-$arch"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

crates=
for pair in $PIECES; do
    c=${pair%%:*}
    if [ -z "$want" ] || echo " $want " | grep -q " $c "; then crates="$crates $c"; fi
done
[ -n "$crates" ] || { echo "nothing to publish (known: $PIECES)" >&2; exit 1; }

cargo build --release -p rpd $(for c in $crates; do printf -- '-p %s ' "$c"; done)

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
    class=$(echo " $PIECES " | tr ' ' '\n' | grep "^$c:" | cut -d: -f2)
    lib="target/release/$pre$c.$ext"
    version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' "pieces/$c/Cargo.toml" | head -1)
    zip="$c-$platform.zip"
    mkdir -p "$stage/$c"
    cp "$lib" "$stage/$c/$class.rpdp"
    for f in pieces/$c/help/"$class"-*; do
        [ -f "$f" ] && cp "$f" "$stage/$c/"
    done
    # [browser~] ships with rpd-cef and its CEF runtime (in cef/, unpacked beside the pieces)
    if [ "$c" = browser ] && [ "$os" = linux ]; then
        pieces/cefhost/install.sh >/dev/null
        data="${XDG_DATA_HOME:-$HOME/.local/share}/rpd/cef"
        rt=$(dirname "$(readlink -f "$data/rpd-cef")")
        mkdir -p "$stage/$c/cef/locales"
        for f in rpd-cef libcef.so libvk_swiftshader.so libvulkan.so.1 vk_swiftshader_icd.json icudtl.dat \
                 v8_context_snapshot.bin resources.pak chrome_100_percent.pak chrome_200_percent.pak CREDITS.html; do
            cp "$rt/$f" "$stage/$c/cef/"
        done
        cp "$rt"/locales/en-US*.pak "$stage/$c/cef/locales/"
        strip --strip-unneeded "$stage/$c/cef/libcef.so" "$stage/$c/cef/rpd-cef"
        echo "added the CEF runtime from $rt"
    fi
    python3 - "$stage/$zip" "$stage/$c" <<'EOF'
import os, sys, zipfile
root = sys.argv[2]
with zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED) as z:
    for d, _, fs in sorted(os.walk(root)):
        for f in sorted(fs):
            p = os.path.join(d, f)
            z.write(p, os.path.relpath(p, root))
EOF
    files="$files $stage/$zip"
    # name, category and description come from the piece itself
    ./target/release/rpd -pieceinfo "$stage/$c/$class.rpdp" | while IFS="$(printf '\t')" read -r name cat about; do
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
            --notes "The piece server: rpd's pieces manager (PCS) lists and installs these. Published by pieces/publish.sh."
    fi
    gh release upload "$TAG" -R "$REPO" --clobber $files "$stage/pieces.txt"
    echo "published to https://github.com/$REPO/releases/tag/$TAG"
fi
cat "$stage/pieces.txt"
