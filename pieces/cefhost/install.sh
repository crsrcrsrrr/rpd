#!/bin/sh
# Builds rpd-cef and installs it with its CEF runtime, where [browser~] looks for it:
#   Linux: ${XDG_DATA_HOME:-~/.local/share}/rpd/cef/rpd-cef
#   macOS: ~/Library/Application Support/rpd/cef/rpd-cef.app (the CEF framework and the
#          helper apps inside; the SDK is downloaded to ~/Library/Caches/rpd-cef-sdk)
# The first build downloads CEF (minimal distribution, ~1.9 GB unpacked on Linux).
# Without rpd-cef, [browser~] uses an installed Chromium / Chrome / Edge (headless) instead.
set -e
cd "$(dirname "$0")/../.."

if [ "$(uname)" = Darwin ]; then
    sdk="$HOME/Library/Caches/rpd-cef-sdk"
    data="$HOME/Library/Application Support/rpd/cef"
    mkdir -p "$sdk" "$data"
    CEF_PATH="$sdk" CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo build --release -p rpd-cef
    fw=$(find "$sdk" -maxdepth 4 -name "Chromium Embedded Framework.framework" -type d -prune | head -1)
    [ -d "$fw" ] || { echo "no CEF framework under $sdk" >&2; exit 1; }
    ver=$(sed -n 's/^version *= *"\(.*\)"/\1/p' pieces/cefhost/Cargo.toml | head -1)
    # build the bundle beside the old one, then swap
    new="$data/.rpd-cef.app.new"
    rm -rf "$new"
    plist() { # plist <file> <executable> <bundle id>
        cat > "$1" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleExecutable</key><string>$2</string>
	<key>CFBundleIdentifier</key><string>$3</string>
	<key>CFBundleName</key><string>$2</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleVersion</key><string>$ver</string>
	<key>CFBundleShortVersionString</key><string>$ver</string>
	<key>LSMinimumSystemVersion</key><string>11.0</string>
	<key>LSUIElement</key><true/>
	<key>LSEnvironment</key><dict><key>MallocNanoZone</key><string>0</string></dict>
	<key>NSSupportsAutomaticGraphicsSwitching</key><true/>
	<key>NSMicrophoneUsageDescription</key><string>Web pages in [browser~] can use the microphone.</string>
	<key>NSCameraUsageDescription</key><string>Web pages in [browser~] can use the camera.</string>
</dict>
</plist>
EOF
    }
    mkdir -p "$new/Contents/MacOS" "$new/Contents/Frameworks" "$new/Contents/Resources"
    plist "$new/Contents/Info.plist" rpd-cef io.github.crsrcrsrrr.rpd.cef
    cp target/release/rpd-cef "$new/Contents/MacOS/rpd-cef"
    cp -R "$fw" "$new/Contents/Frameworks/"
    for h in "" " (GPU)" " (Renderer)" " (Plugin)" " (Alerts)"; do
        name="rpd-cef Helper$h"
        id=io.github.crsrcrsrrr.rpd.cef.helper$(echo "$h" | tr -d ' ()' | tr 'A-Z' 'a-z' | sed 's/^./.&/')
        app="$new/Contents/Frameworks/$name.app"
        mkdir -p "$app/Contents/MacOS"
        plist "$app/Contents/Info.plist" "$name" "$id"
        cp target/release/rpd-cef "$app/Contents/MacOS/$name"
    done
    # ad-hoc signatures, inside out (no Apple Developer ID)
    codesign --force --sign - "$new/Contents/Frameworks/Chromium Embedded Framework.framework"
    for app in "$new/Contents/Frameworks/"*.app; do codesign --force --sign - "$app"; done
    codesign --force --sign - "$new"
    rm -rf "$data/rpd-cef.app.old"
    if [ -d "$data/rpd-cef.app" ]; then mv "$data/rpd-cef.app" "$data/rpd-cef.app.old"; fi
    mv "$new" "$data/rpd-cef.app"
    rm -rf "$data/rpd-cef.app.old"
    echo "$data/rpd-cef.app"
    exit 0
fi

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
