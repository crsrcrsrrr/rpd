#!/bin/sh
# Builds rpd-cef and installs it with its CEF runtime, where [browser~] looks for it:
#   Linux: ${XDG_DATA_HOME:-~/.local/share}/rpd/cef/rpd-cef
# The first build downloads CEF (minimal distribution, ~1.9 GB unpacked) into that folder.
# Without rpd-cef, [browser~] uses an installed Chromium / Chrome / Edge (headless) instead.
set -e
cd "$(dirname "$0")/../.."
data="${XDG_DATA_HOME:-$HOME/.local/share}/rpd/cef"
mkdir -p "$data"
CEF_PATH="$data" cargo build --release -p rpd-cef
dir=$(dirname "$(find "$data" -maxdepth 3 -name libcef.so | head -1)")
[ -d "$dir" ] || { echo "no CEF runtime under $data" >&2; exit 1; }
# copy then rename: a running rpd-cef keeps its old file
cp target/release/rpd-cef "$dir/.rpd-cef.new"
mv -f "$dir/.rpd-cef.new" "$dir/rpd-cef"
ln -sfn "$dir/rpd-cef" "$data/rpd-cef"
echo "$data/rpd-cef -> $dir/rpd-cef"
