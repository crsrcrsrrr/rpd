# rpd

A Pure Data engine and patch editor written in Rust. rpd opens and runs Pd 0.57 patches,
aiming to sound sample-for-sample like Pd (checked against real Pd by `tests/compare.py`),
with its own SDL editor and a Gem-style OpenGL renderer.

Ported by s.tonus, written with Claude Code (Anthropic).

**Status: beta.** Linux (JACK / ALSA) is the main platform; Windows (ASIO / WASAPI) builds
are cross-compiled and less tested.

## Features

- Pd's vanilla objects, including `expr`/`expr~`, `clone`, `text`/`array`/`list` families,
  `file`, multichannel signals (`snake~`, `send~ -n`, `clone -d`...)
- a patch editor (`-gui`, the default): editing, undo history with branches, scopes,
  minimap, inspector, file browser; F1 for the keys
- Gem objects rendered with OpenGL, in a window or docked in the editor
- audio: JACK (one client "rpd") or ALSA on Linux; ASIO or WASAPI on Windows; MIDI

## Build (Linux)

    cargo install --path . --locked
    rpd patch.pd            # editor
    rpd -nogui -dsp patch.pd
    rpd -h                  # all options

Needs SDL2 and JACK development files, and Liberation Mono (liberation-fonts-ttf).
Windows: see `winbuild/README.md`.

## Tests

    python3 tests/compare.py        # runs each test patch in Pd and rpd and compares

## License

GPL-3.0 (see LICENSE). Pure Data is by Miller Puckette and others (BSD-3-Clause); Gem by
Mark Danks, IOhannes m zmölnig and others (GPL-2.0+). The credits are listed under About in
the editor's F1 help.
