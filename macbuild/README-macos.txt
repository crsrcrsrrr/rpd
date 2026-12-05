rpd for macOS
=============

rpd is a Pure Data engine and patch editor written in Rust (ported by s.tonus,
written with Claude Code).

Install: drag rpd.app to Applications.

First start: this beta isn't signed with an Apple Developer ID, so macOS says it
can't check rpd. Either right-click (Control-click) rpd.app > Open > Open, or in
System Settings > Privacy & Security click "Open Anyway". If macOS says the app
is damaged, run in Terminal:

    xattr -dr com.apple.quarantine /Applications/rpd.app

Opening patches: drop a .pd file on the rpd window, use Open With > rpd in Finder,
or run from Terminal (the terminal then shows rpd's messages):

    /Applications/rpd.app/Contents/MacOS/rpd patch.pd
    /Applications/rpd.app/Contents/MacOS/rpd -h

Audio uses CoreAudio (choose the device in the I/O panel). macOS asks for
microphone access the first time a patch uses adc~. MIDI: rpd creates virtual
ports "rpd in" / "rpd out". Settings: ~/Library/Application Support/rpd.

Help patches for objects come from an installed Pd (/Applications/Pd-*.app).
Gem images and video need ffmpeg (brew install ffmpeg).

License: GPL-3.0 (LICENSE.txt in rpd.app/Contents/Resources).
