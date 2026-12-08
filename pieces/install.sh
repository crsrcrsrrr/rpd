#!/bin/sh
# Build the pieces (rpd's externals) and put them in rpd's catalog:
# <config>/rpd/catalog/<class>.rpdp  (Linux: ~/.config, macOS: ~/Library/Application Support).
# The pieces manager (PCS in the editor's top bar) lists them; its + installs one.
# Usage: pieces/install.sh [destination folder]  (e.g. ~/.config/rpd/pieces to install directly)
set -e
cd "$(dirname "$0")/.."
# the analog filters: one crate (af-NAME) and one class (af.NAME~) each
filters="ladder ota diode sk svf steiner cmos polivoks lpg dual"
# the analog oscillators: one crate (ao-NAME) and one class (ao.NAME~) each
oscs="saw tri dco cmos wien"
# the early test equipment: one crate (te-NAME) and one class (te.NAME~) each
tes="bfo scope meter analyzer counter strobe distortion"
# the Mutable Instruments modules: one crate (mi-NAME) and one class (mi.NAME~) each
mis="plaits rings elements tides2 warps beads"
cargo build --release -p browser -p field -p chaos -p pll -p stat -p ndi -p noise -p cir -p dmx -p mptrack -p shady -p peer $(for f in $filters; do printf -- "-p af-%s " "$f"; done) $(for f in $oscs; do printf -- "-p ao-%s " "$f"; done) $(for f in $tes; do printf -- "-p te-%s " "$f"; done) $(for f in $mis; do printf -- "-p mi-%s " "$f"; done)
# [nn~] builds against libtorch (fetched into <data>/rpd/nn the first time)
nn=
case "$(uname -s)-$(uname -m)" in
    Linux-x86_64|Darwin-arm64) pieces/nn/fetch-libtorch.sh >/dev/null && cargo build --release -p nn && nn=" nn:nn~:pieces/nn" ;;
esac
case "$(uname -s)" in
    Darwin) cfg="$HOME/Library/Application Support"; pre=lib; ext=dylib ;;
    MINGW*|MSYS*|CYGWIN*) cfg="$APPDATA"; pre=; ext=dll ;;
    *) cfg="${XDG_CONFIG_HOME:-$HOME/.config}"; pre=lib; ext=so ;;
esac
dest="${1:-$cfg/rpd/catalog}"
mkdir -p "$dest"
# library, class it makes, its folder
pairs="browser:browser~:pieces/browser field:field:pieces/field chaos:chaos~:pieces/chaos pll:pll~:pieces/pll stat:stat:pieces/stat ndi:ndi.send~:pieces/ndi ndi:ndi.receive~:pieces/ndi cir:cir~:pieces/cir dmx:dmx:pieces/dmx dmx:dmx.grid:pieces/dmx mptrack:mediapipe:pieces/mediapipe peer:peer:pieces/peer$nn"
for k in out solid osc noise shape gradient rotate scale kaleid color invert mix add mult prender pgrid pnoise pcolor pcircle particle pcloud ptransform; do
    pairs="$pairs shady:shady.$k:pieces/shady"
done
for k in white pink brown blue violet grey velvet dust lfsr step; do
    pairs="$pairs noise:noise.$k~:pieces/noise"
done
for f in $filters; do
    pairs="$pairs af_$f:af.$f~:pieces/filters/$f"
done
for f in $oscs; do
    pairs="$pairs ao_$f:ao.$f~:pieces/oscillators/$f"
done
for f in $tes; do
    pairs="$pairs te_$f:te.$f~:pieces/testgear/$f"
done
for f in $mis; do
    pairs="$pairs mi_$f:mi.$f~:pieces/mi/$f"
done
for pair in $pairs; do
    set -- $(echo "$pair" | tr ':' ' ')
    # copy then rename: a running rpd that has the old file loaded keeps using it safely
    cp "target/release/$pre$1.$ext" "$dest/.$2.rpdp.new"
    mv -f "$dest/.$2.rpdp.new" "$dest/$2.rpdp"
    echo "$dest/$2.rpdp"
    # its help patch and what that uses (NAME-*), from pieces/<crate>/help
    for f in "$3"/help/"$2"-*; do
        [ -f "$f" ] && cp "$f" "$dest/" && echo "$dest/$(basename "$f")"
    done
done
