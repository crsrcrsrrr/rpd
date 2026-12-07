# rpd

**A Pure Data engine and patch editor written in Rust.** rpd opens and runs Pd 0.57
patches, aims to match Pd sample for sample (checked against real Pd by `tests/compare.py`),
and comes with its own SDL patch editor and a Gem-style OpenGL renderer.

Ported by s.tonus, written with Claude Code (Anthropic).

> **Status: beta (v0.1.0-beta.15).** Linux is the main platform. The Windows build is
> cross-compiled and the macOS build comes from GitHub Actions; both have had less testing.

**Manual:** [docs/rpd-manual.pdf](docs/rpd-manual.pdf), an illustrated guide to everything rpd adds
to Pd. Rebuild it with `python3 docs/manual/shots.py && python3 docs/manual/build.py` (needs reportlab
and Pillow).

---

## Spec sheet

### At a glance

| | |
|---|---|
| Version | 0.1.0-beta.15 |
| Language | Rust, about 46,000 lines, no C code of its own |
| Patch format | Pure Data `.pd` (Pd 0.57), read and written |
| Platforms | Linux x86_64, Windows 10/11 x64, macOS 11+ (Apple Silicon and Intel) |
| License | GPL-3.0 |
| Binary | one executable: engine, editor and renderer together |

### Engine

| | |
|---|---|
| Sample format | 32-bit float |
| Block size | 64 samples (as in Pd); `switch~` / `block~` switch a subpatch's DSP on and off |
| Sample rate | whatever the device runs at; 48 kHz asked for by default (`-r`) |
| Channels | 2 in / 2 out by default, set in the I/O panel or with `-inchannels` / `-outchannels` |
| Multichannel signals | Pd 0.54+ style: `snake~`, `send~`/`receive~`/`throw~`/`catch~` with channel counts, `clone -d`, `sig~` with several values, `print~`/`snapshot~` per channel |
| Scheduling | Pd's logical time: messages, clocks and DSP ticks in Pd's order |
| Message model | Pd's depth-first message passing, `$` arguments, abstractions, subpatches, `declare` |
| Audio buffer | 5 ms by default on Linux, 20 ms elsewhere (`-audiobuf`) |
| Real-time priority | Linux: the DSP thread asks for SCHED_FIFO 60 while audio runs (needs rtprio permission; `-nort` turns it off) |

### Objects

| | count |
|---|---|
| Object names registered | **381**, including aliases |
| rpd's own objects | `afile~` (sound file player drawn as a waveform), `term` (a terminal in the patch) |
| Pd vanilla names | 249 (92 of them signal `~` objects) |
| Gem names | 131 (39 Gem objects plus 92 `GEMgl*` OpenGL wrappers) |
| Built into the loader | `pd` subpatches, `clone`, abstractions; the `list`, `text`, `array` and `file` families are chosen by their first word |

Covered families:
- **Control:** `trigger`, `route`, `select`, `pack`/`unpack`, `spigot`, `moses`, `until`, `value`, `send`/`receive`, `pipe`, `metro`, `delay`, `timer`, `realtime`, `cputime`, `makenote`, `stripnote`, `poly`, `swap`, `change`, `savestate`, `pdcontrol`, `namecanvas`
- **Math:** all of Pd's binops and unops, `expr` / `expr~` / `fexpr~`, `random`, `wrap`, `clip`, `mtof`/`ftom`, dB conversions
- **Lists and data:** `list` (append, prepend, split, trim, length, fromsymbol, tosymbol, store), `text` (define, get, set, insert, delete, size, tolist, fromlist, search, sequence, sort), `array` (define, get, set, size, sum, quantile, random, max, min), `qlist`, `textfile`, `fudiparse`/`fudiformat`, `oscparse`/`oscformat`
- **Signal:** oscillators, `line~`/`vline~`, filters (`lop~`, `hip~`, `bp~`, `vcf~`, `biquad~`, `slop~`, raw poles and zeros), `bob~`, delays (`delwrite~`, `delread~`, `delread4~`/`vd~`), tables (`tabread4~`, `tabosc4~`, `tabplay~`, `tabwrite~`, `tabsend~`/`tabreceive~`), `fft~`/`ifft~`/`rfft~`/`rifft~`, `env~`, `threshold~`, `samphold~`, `noise~`, `lrshift~`
- **Files and system:** `soundfiler`, `readsf~`/`writesf~`, `file` (which, glob, mkdir, delete, copy, move, split, join, splitext, splitname, isfile, isdirectory, stat, normalize, isabsolute, handle...), `openpanel`/`savepanel`, `netsend`/`netreceive`
- **MIDI:** `notein`/`noteout`, `ctlin`/`ctlout`, `pgmin`/`pgmout`, `bendin`/`bendout`, `touchin`/`touchout`, `polytouchin`/`polytouchout`, `midiin`/`midiout`, `sysexin`, `midirealtimein`
- **Data structures:** `struct`, `pointer`/`vpointer`, `get`, `set`, `element`, `getsize`, `setsize`, `append`, `scalar define`, scalars saved in patches and data files (`read`/`write` to a canvas), drawn in the editor by `plot`, `drawpolygon`, `filledpolygon`, `drawcurve`, `filledcurve`, `drawnumber`, `drawsymbol`, `drawtext`
- **GUI objects:** `bng`, `tgl`, `nbx`, `hsl`/`vsl`, `hradio`/`vradio`, `vu`, `cnv`, `knob`, number, symbol and list boxes, comments, arrays drawn in the patch

### Gem (OpenGL)

| | |
|---|---|
| Window | `gemwin`, in a separate window or docked in a side pane of the editor (toggled per `gemwin`) |
| Geometry | `cube`, `sphere`, `square`, `rectangle`, `circle`, `triangle`, `polygon`, `curve` |
| Transforms | `translate`, `rotate`, `scale` and their XYZ forms, `accumrotate`, `separator`, `ortho` |
| Color and state | `color`, `colorRGB`, `alpha`, `depth` |
| Images and video | `pix_image`, `pix_film`/`pix_movie`, `pix_texture`, decoded with an external ffmpeg |
| Shaders | `glsl_vertex`, `glsl_fragment`, `glsl_geometry`, `glsl_program` |
| Off-screen | `gemframebuffer` |
| Input | `gemmouse`, `gemkeyboard`, `gemkeyname` |
| Raw GL | 92 `GEMgl*` / `GEMglu*` objects, `GLdefine` |

### Audio and MIDI I/O

| | Linux | Windows | macOS |
|---|---|---|---|
| Audio APIs | JACK (one client named "rpd", ports `out_N`/`in_N`), ALSA | WASAPI (default), **ASIO** | CoreAudio |
| Sample formats from devices | any: float, or 8/16/32/64-bit integer | any (ASIO drivers usually give 32-bit integers) | any |
| MIDI | ALSA sequencer with virtual ports named "rpd"; JACK MIDI on JACK | Windows MIDI devices (loopMIDI for connecting programs) | CoreMIDI, virtual ports "rpd in" / "rpd out" |
| No-device modes | `-nosound` (system clock), `-batch`, `-render file.wav seconds` | same | same |
| Settings | editor I/O panel, saved in `~/.config/rpd/io.conf` | same panel, saved in `%APPDATA%\rpd\io.conf` | same panel, saved in `~/Library/Application Support/rpd/io.conf` |

### Sound files

| | |
|---|---|
| Read and write | WAV, AIFF/AIFC, CAF |
| Read only | MP3, FLAC, Ogg Vorbis, AAC/M4A, ALAC, MKV/WebM audio |
| Render output | 32-bit float WAV |

### Patch editor

| | |
|---|---|
| Rendering | SDL2, drawn in software, with a HiDPI option |
| Editing | place, connect, move, copy, paste and duplicate; grid snap; routed and 45° cords; zoom; drop a `.pd` file on the window to open it |
| Patching | ghost snap to inlets; Pd 0.51-style multi-connect (Shift keeps the cord, fan in from a selection, parallel); insert a box into a cord by dropping it there or from the cord's right-click menu, matching signal / control |
| History | undo/redo with named branches, and a history panel |
| Panels | file browser with search (opens patches, auditions sounds, converts to WAV), object list, examples (rpd's and Pd's), inspector, scopes, control monitor, minimap, CPU and memory gauges (Linux); split view with a draggable divider |
| Terminal | `[term cols rows]`: a shell in the patch (PTY + VT100 colours), resizable, can fill the split pane; messages in are typed, printed lines come out |
| Help | F1: the keys in three columns, plus an About page with all credits; object help opens Pd's own help patches |
| Pieces | rpd's externals: `.rpdp` shared libraries found like abstractions, written in Rust (`pieces/sdk`) or C. `PCS+` opens the manager: install from the catalog or by dropping a `.rpdp` / `.zip`, remove. The source has `[browser~]` (a web page in a box), `[field]`, `[chaos~]`, `[stat]`, `[cir~]` (a softcut-style looper on an array), `[peer]` (share patches and edit one together, on the network or by a room code), `[nn~]` (neural audio models), the `af.*` analog filters, the `ao.*` analog oscillators and `[ndi.send~]`/`[ndi.receive~]` (the editor's screen and sound over NDI); build them with `pieces/install.sh`. `-nogui` in a piece's box (`[af.ladder~ -nogui]`) leaves out its view: a plain box, run by messages. See [pieces/README.md](pieces/README.md) |
| Font | Liberation Mono on Pd's 7×16 grid, DejaVu Sans Mono for characters it lacks (both shipped with the packages) |

### Verification

| | |
|---|---|
| Method | each test patch runs in real Pd 0.57 and in rpd; the printed output and the rendered audio are compared |
| Test patches | 27: `c_*` control (arrays, data structures, expr, gui, math, pack/unpack, `; pd` messages, route/select, savestate, subpatches and abstractions, text sequence, time, trigger, misc) and `d_*` DSP (block~/switch~, bob~, clone, delay, expr~, filters, lines, multichannel, oscillators, tables, misc) |
| Result | all 24 pass; the audio is bit-exact or within 1e-7 |
| Unit tests | `cargo test` |

### Command line (selection)

    rpd [options] [patch.pd ...]
      -nogui / -gui         run without or with the editor (the editor is the default)
      -dsp                  switch DSP on after loading
      -send "pd dsp 1"      send messages after loading
      -nosound | -batch | -render out.wav 10
      -jack | -alsa | -asio | -wasapi
      -audiodev <name>  -audioindev <name>  -midiin <name>  -midiout <name>  -nomidi
      -path <dir>  -noprefs  -nostdpath
      -check                load the patches, report errors and exit
      -listdev              list audio devices

`rpd -h` lists all 27 options.

### Requirements

| | |
|---|---|
| Linux runtime | SDL2, ALSA (libasound), JACK (optional, loaded when used), Liberation Mono font (or the DejaVu Sans Mono shipped in the tarball), ffmpeg (optional, for Gem images and video), OpenGL 2.1 for Gem |
| Windows runtime | 64-bit Windows 10/11; `SDL2.dll` and the font are included; an ASIO driver for ASIO; ffmpeg on the PATH for Gem images and video |
| macOS runtime | macOS 11 or later; SDL2 and the font are inside `rpd.app`; ffmpeg (`brew install ffmpeg`) for Gem images and video |
| Building | Rust (stable), SDL2 and JACK development files; for Windows, see `winbuild/README.md`; for macOS, `macbuild/build-app.sh` on a Mac (or the GitHub Actions workflow) |

### Known limits

- Not multichannel yet: `delwrite~`, `tabsend~`/`tabplay~`, `readsf~`/`writesf~`, `fft~`.
- Block sizes other than 64 (`block~ 1024`, overlap) aren't supported yet.
- No loading of compiled Pd externals (`.pd_linux`, `.dll`); abstractions work.
- Whether the Gem window is docked isn't saved in the patch.
- No JACK on Windows or macOS, and Windows has no virtual MIDI ports.
- The macOS app is ad-hoc signed, not notarized: the first time, open it with right-click > Open.

---

## Install

**Windows:** download `rpd-0.1.0-beta.15-windows-x64-setup.exe` from Releases. It adds
Start-menu entries ("rpd", "rpd (ASIO)"), an optional desktop shortcut, an optional
`.pd` file association, and an uninstaller. A portable zip is also provided.

**macOS:** download `rpd-0.1.0-beta.15-macos-arm64.dmg` (Apple Silicon) or `-macos-x86_64.dmg`
(Intel) and drag rpd.app to Applications. The first time, right-click it and choose Open.

**Linux:** unpack `rpd-0.1.0-beta.15-linux-x86_64.tar.gz` and run `./rpd`, or build it:

    cargo install --path . --locked
    rpd patch.pd

## Tests

    python3 tests/compare.py            # needs Pd 0.57 installed as `pd`

## License and credits

rpd is GPL-3.0 (see LICENSE). The Windows build includes Steinberg's ASIO SDK, used under
GPLv3. It follows the behaviour of Pure Data (Miller Puckette and others, BSD-3-Clause) and
Gem (Mark Danks, Günter Geiger, IOhannes m zmölnig, James Tittle II, Chris Clepper;
GPL-2.0+). The full list of credits is under About in the editor's F1 help.
