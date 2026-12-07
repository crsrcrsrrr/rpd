#!/bin/sh
# Download libtorch (CPU) into <data>/rpd/nn/libtorch, where [nn~] and its build look for it.
# (The piece downloads it by itself the first time it's used; this is for building it.)
set -e
v=2.5.1
case "$(uname -s)" in
    Darwin) data="$HOME/Library/Application Support"; url="https://download.pytorch.org/libtorch/cpu/libtorch-macos-arm64-$v.zip" ;;
    *) data="${XDG_DATA_HOME:-$HOME/.local/share}"; url="https://download.pytorch.org/libtorch/cpu/libtorch-cxx11-abi-shared-with-deps-$v%2Bcpu.zip" ;;
esac
dir="$data/rpd/nn"
[ -f "$dir/libtorch/include/torch/script.h" ] && { echo "libtorch is in $dir/libtorch"; exit 0; }
mkdir -p "$dir"
curl -fL -o "$dir/libtorch.zip" "$url"
rm -rf "$dir/libtorch"
(cd "$dir" && unzip -q libtorch.zip && rm libtorch.zip)
echo "libtorch $v is in $dir/libtorch"
