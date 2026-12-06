#!/bin/sh
# Puts MediaPipe's runtime and models where [mediapipe] looks for them:
#   fetch.sh [DIR] [PLATFORM]
#   DIR       default: the mediapipe folder beside the installed piece
#             (macOS ~/Library/Application Support/rpd/pieces/mediapipe,
#              Linux ${XDG_CONFIG_HOME:-~/.config}/rpd/pieces/mediapipe)
#   PLATFORM  macos-aarch64, linux-x86_64, linux-aarch64, windows-x86_64, windows-aarch64
#             (default: this machine)
# The runtime is libmediapipe from the mediapipe Python wheel (its C API; no Python needed),
# the models are Google's .task files.  There is no wheel for Intel Macs: there [mediapipe]
# tracks with Apple Vision only (no blendshapes or gestures).
set -e
VERSION=1.3.0
dir="$1"
plat="$2"
if [ -z "$plat" ]; then
    case "$(uname -s)" in
        Darwin) os=macos ;;
        MINGW*|MSYS*|CYGWIN*) os=windows ;;
        *) os=linux ;;
    esac
    arch=$(uname -m)
    [ "$arch" = arm64 ] && arch=aarch64
    [ "$arch" = amd64 ] && arch=x86_64
    plat="$os-$arch"
fi
if [ -z "$dir" ]; then
    case "$plat" in
        macos-*) dir="$HOME/Library/Application Support/rpd/pieces/mediapipe" ;;
        windows-*) dir="$APPDATA/rpd/pieces/mediapipe" ;;
        *) dir="${XDG_CONFIG_HOME:-$HOME/.config}/rpd/pieces/mediapipe" ;;
    esac
fi
case "$plat" in
    macos-aarch64) tag=macosx_11_0_arm64; lib=libmediapipe.dylib ;;
    linux-x86_64) tag=manylinux_2_28_x86_64; lib=libmediapipe.so ;;
    linux-aarch64) tag=manylinux_2_28_aarch64; lib=libmediapipe.so ;;
    windows-x86_64) tag=win_amd64; lib=libmediapipe.dll ;;
    windows-aarch64) tag=win_arm64; lib=libmediapipe.dll ;;
    *) echo "no MediaPipe runtime for $plat" >&2; exit 1 ;;
esac
mkdir -p "$dir"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
whl="mediapipe-$VERSION-py3-none-$tag.whl"
url=$(curl -fsSL "https://pypi.org/pypi/mediapipe/$VERSION/json" | python3 -c "
import json, sys
for u in json.load(sys.stdin)['urls']:
    if u['filename'] == '$whl': print(u['url'])")
[ -n "$url" ] || { echo "no $whl on PyPI" >&2; exit 1; }
echo "getting $whl"
curl -fL# -o "$tmp/$whl" "$url"
python3 - "$tmp/$whl" "$dir/.$lib.new" <<'PY'
import sys, zipfile
z = zipfile.ZipFile(sys.argv[1])
names = [n for n in z.namelist() if n.startswith("mediapipe/tasks/c/") and "mediapipe" in n.rsplit("/", 1)[1]
         and n.rsplit(".", 1)[-1] in ("dylib", "so", "dll")]
if not names:
    sys.exit("no C library in the wheel")
with open(sys.argv[2], "wb") as f:
    f.write(z.read(names[0]))
print("runtime:", names[0])
PY
# rename, never overwrite: a loaded (signed) library mustn't change under its reader
mv -f "$dir/.$lib.new" "$dir/$lib"
base=https://storage.googleapis.com/mediapipe-models
for m in hand_landmarker/hand_landmarker/float16/latest/hand_landmarker.task \
         pose_landmarker/pose_landmarker_full/float16/latest/pose_landmarker_full.task \
         face_landmarker/face_landmarker/float16/latest/face_landmarker.task \
         gesture_recognizer/gesture_recognizer/float16/latest/gesture_recognizer.task; do
    f=${m##*/}
    [ -s "$dir/$f" ] && continue
    echo "getting $f"
    curl -fsSL -o "$dir/.$f.new" "$base/$m"
    mv -f "$dir/.$f.new" "$dir/$f"
done
echo "$dir"
