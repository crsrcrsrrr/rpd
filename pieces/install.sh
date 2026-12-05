#!/bin/sh
# Build the pieces (rpd's externals) and put them in rpd's catalog:
# <config>/rpd/catalog/<class>.rpdp  (Linux: ~/.config, macOS: ~/Library/Application Support).
# The pieces manager (PCS in the editor's top bar) lists them; its + installs one.
# Usage: pieces/install.sh [destination folder]  (e.g. ~/.config/rpd/pieces to install directly)
set -e
cd "$(dirname "$0")/.."
cargo build --release -p browser
case "$(uname -s)" in
    Darwin) cfg="$HOME/Library/Application Support"; pre=lib; ext=dylib ;;
    MINGW*|MSYS*|CYGWIN*) cfg="$APPDATA"; pre=; ext=dll ;;
    *) cfg="${XDG_CONFIG_HOME:-$HOME/.config}"; pre=lib; ext=so ;;
esac
dest="${1:-$cfg/rpd/catalog}"
mkdir -p "$dest"
# crate -> class it makes
for pair in "browser browser~"; do
    set -- $pair
    # copy then rename: a running rpd that has the old file loaded keeps using it safely
    cp "target/release/$pre$1.$ext" "$dest/.$2.rpdp.new"
    mv -f "$dest/.$2.rpdp.new" "$dest/$2.rpdp"
    echo "$dest/$2.rpdp"
done
