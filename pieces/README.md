# Pieces: rpd's extensions

A **piece** is rpd's equivalent of a Pd external: a shared library that adds classes of
boxes. `PCS+` in the editor's top bar opens the pieces manager.

| Folder | What it is |
|---|---|
| `pieces/sdk` | the `rpd-piece` crate: the C interface rpd loads, and a Rust trait over it |
| `pieces/browser` | `[browser~]`: a web page in a box, with its audio, messages and MIDI |
| `pieces/field` | `[field]`: a rhythm field (signals, emitters, sensors on a grid) |
| `pieces/chaos` | `[chaos~]`: chaotic systems (Lorenz, Rossler, Chua, Thomas, Halvorsen, Duffing, logistic, Henon) as signals, with a bang on x's crossings |
| `pieces/pll` | `[pll~]`: a phase-locked loop like the CD4046: input squarer, XOR / PFD / SR comparator, lag-lead loop filter, linear VCO, ÷N and ÷M dividers (frequency multiplier, pitch tracker) |
| `pieces/ndi` | `[ndi.send~]`: the editor's whole screen and the signal inlets as an NDI source on the network; `[ndi.receive~]`: an NDI source's picture in the box and its sound out of the signal outlets. Needs the NDI runtime (NDI Tools or SDK); on Linux, finding sources needs avahi-daemon (or connect by `ip:port`) |
| `src/frametap.rs` | rpd's side of sending frames to pieces: a library exporting `rpd_piece_frames_wanted` / `rpd_piece_frame` gets the editor window's pixels after each frame (up to 30 a second) |
| `pieces/filters` | the analog filters, one piece each: `[af.ladder~]` (transistor ladder), `[af.ota~]` (OTA cascade), `[af.diode~]` (diode ladder), `[af.sk~]` (Sallen-Key / Korg35), `[af.svf~]` (SEM-style state variable), `[af.steiner~]` (Steiner-Parker), `[af.cmos~]` (Wasp-style CMOS), `[af.polivoks~]` (slewing op-amps), `[af.lpg~]` (vactrol low pass gate), `[af.dual~]` (HPF into LPF, CS-80 style); `filters/common` is their shared box, view and oversampling |
| `pieces/peer` | `[peer alias]`: share patches with other rpd users, LocalSend-style. Peers on the same network find each other (UDP multicast + HTTP, port 53319); elsewhere `code` / `join <code>` makes a room on a public MQTT broker, every message sealed with ChaCha20-Poly1305 keyed from the code; `connect ip[:port]` by address. A sent patch carries its abstractions and the files it names; the receiver accepts or declines and gets it in `~/Documents/Pd/peer/<sender>/<patch>/`. `live <peer> [patch]` keeps it shared: every edit in the editor goes to the others (whole patch, numbered, naming the state it came from) and the editor merges changes made at the same time box by box (`src/gui/merge.rs`) |
| `src/doctap.rs` | rpd's side of editing together: a library exporting `rpd_piece_doc` / `rpd_piece_doc_next` hears every change to an open patch and can hand the editor changes to merge in |
| `pieces/nn` | `[nn~ model method bufsize]`: neural audio models (RAVE, vschaos2: TorchScript `.ts` as for IRCAM's nn~) through libtorch. The piece carries a small C++ backend (`backend/backend.cc`) and downloads libtorch (CPU) into `<data>/rpd/nn` on first use; building it needs `pieces/nn/fetch-libtorch.sh`. Linux x86_64 and Apple Silicon |
| `pieces/install.sh` | builds the pieces in this repository and puts them in the catalog, `<config>/rpd/catalog` |
| `pieces/publish.sh` | builds pieces and publishes them on the piece server |
| `src/piece_server.rs` | rpd's side of the piece server: reading its index, downloading |
| `src/piece.rs` | rpd's side: finding, loading and running pieces |
| `src/gui/pieces.rs` | the pieces manager (PCS+) |

## The pieces manager

`PCS+` opens a window in the middle of the editor. It lists pieces in groups: audio,
abstraction, system, multimedia, development, electronics, and etc. Each row has a
thumbnail, the name and a line about the piece, and a button:

- **+** installs a piece from the **catalog**: the pieces on offer, which patches can't use
  yet. The catalog is `pieces/` beside the rpd program (what a release ships) and
  `<config>/rpd/catalog` (where `pieces/install.sh` puts builds).
  It also installs pieces from the **piece server** (online, see below): their line ends
  with "(online <version>)", and **+** downloads them first.
- **-** removes an installed piece. Click it twice.

Drop a `.rpdp` or a `.zip` on the editor window to install it. From a `.zip`, rpd
installs:

- every `.rpdp` inside, in any folder, if it was built for this computer's system. Files
  for other systems are skipped and listed in the report.
- every `.pd` file, into `<config>/rpd/pieces/<zip name>/`. This is an **abstraction pack**:
  rpd looks for abstractions there after the patch's own paths.

A progress bar and a report of what was done show at the bottom. Esc, `x` or a click
outside closes the window.

## The piece server

Each time the manager opens, it asks the piece server which pieces it has for this
computer's system, and lists the ones not here yet. The server is a folder on the web
holding an index, `pieces.txt`, and the files it names. rpd's own is the `pieces` release
of the rpd repository on GitHub:
`https://github.com/crsrcrsrrr/rpd/releases/download/pieces`.

`pieces.txt` has one line per piece and system, with tab-separated fields:

    name  version  category  platform  file  about

`platform` is `linux-x86_64`, `windows-x86_64`, `macos-aarch64` or `macos-x86_64`.
`file` is a `.rpdp`, or a `.zip` holding the piece and its help files, relative to the
index. Lines starting with `#` are comments.

rpd downloads with the system's `curl`, which Linux, macOS and Windows 10 and later have.
Downloads are kept in `<cache>/rpd/downloads`.

To use another server, set `RPD_PIECE_SERVER` to its URL, or put a line
`pieceserver <url>` in `<config>/rpd/gui.conf`. A `file://` URL works too.

To publish, run `pieces/publish.sh` on each system. It builds the pieces for that system,
packs each into `<crate>-<platform>.zip` with its help files, and uploads them with the
updated index (it keeps the other systems' lines). It needs `gh`, logged in.
`pieces/publish.sh --local DIR` writes the server folder to `DIR` instead, for testing
(`RPD_PIECE_SERVER=file://DIR rpd`) or for hosting it on your own web server. Name the
crates to publish only some: `pieces/publish.sh field`.

## Using pieces

A piece file is named after a class it makes, with the extension `.rpdp`:
`browser~.rpdp` makes `[browser~]`. The first time a box names a class rpd doesn't have,
rpd looks for `<name>.rpdp`, and also `<name>/<name>.rpdp`, in:

1. the folder of the patch,
2. the patch's declared paths, then the global paths (`-path`),
3. `<config>/rpd/pieces`, where the manager installs: `~/.config/rpd/pieces` on Linux,
   `%APPDATA%\rpd\pieces` on Windows, `~/Library/Application Support/rpd/pieces` on
   macOS.

Catalog pieces aren't loaded until **+** installs them.

Pieces are tried before abstractions, as Pd tries externals first. A library is loaded once
and stays loaded. Every class it lists becomes available, so one file can hold several
classes. If a file can't be loaded, the console says why, once per file. A file built for
another interface version is refused (`piece interface 1 (this rpd: 2)`). The manager
then shows it as "can't load", and **+** replaces it with the catalog's copy if there is
one.

To build the pieces in this repository and add them to the catalog, run
`pieces/install.sh`. Give it a folder to put them somewhere else, for example
`~/.config/rpd/pieces` to install them directly.

A piece is native code that runs inside rpd with your permissions. Only install pieces you
trust.

## Writing a piece in Rust

```toml
# pieces/twice/Cargo.toml
[package]
name = "twice"
version = "0.1.0"
edition = "2021"
license = "GPL-3.0-or-later"
description = "[twice]: doubles a float (an rpd piece)"

[lib]
crate-type = ["cdylib"]

[dependencies]
rpd-piece = { path = "../sdk" }
```

```rust
// pieces/twice/src/lib.rs
//! [twice]: a float in, twice it out.

use rpd_piece::{Atom, NewCtx, Out, Piece, Shape};

struct Twice;

impl Piece for Twice {
    const NAME: &'static str = "twice";
    const CATEGORY: &'static str = "development";
    const ABOUT: &'static str = "a float in, twice it out";
    fn new(_: &[Atom], _: &NewCtx) -> Result<Self, String> {
        Ok(Twice)
    }
    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 1, ..Default::default() }
    }
    fn msg(&mut self, _inlet: usize, _sel: &str, a: &[Atom], o: &mut Out) {
        if let Some(f) = a.first().and_then(Atom::f) {
            o.float(0, f * 2.0)
        }
    }
}

rpd_piece::export!(Twice);
```

Add the folder to `members` in the top-level `Cargo.toml` (and to the list in
`pieces/install.sh`), then build and install it:

```sh
cargo build --release -p twice
mkdir -p ~/.config/rpd/pieces
cp target/release/libtwice.so ~/.config/rpd/pieces/twice.rpdp   # Linux
# Windows: target\release\twice.dll    macOS: target/release/libtwice.dylib
```

Several classes go in one library with `rpd_piece::export!(A, B, C)`. Name the file after
one of them.

### What a piece can do

The `Piece` trait has defaults for everything except `NAME`, `new` and `shape`. Three
items describe the class to the manager and the object list:

| Item | |
|---|---|
| `CATEGORY` | the manager's group, one of `rpd_piece::CATEGORIES`: `audio`, `abstraction`, `system`, `multimedia`, `development`, `electronics`, `etc` (the default; anything else shows there too) |
| `ABOUT` | one line about the class |
| `icon()` | the thumbnail: `ICON` × `ICON` (32 × 32) pixels, `0x00RRGGBB` row by row, drawn in grey. `None` (the default) shows the name's initials. |


| Method | Called |
|---|---|
| `new(args, cx)` | when the box is made. `cx.dir` is the patch's folder, `cx.sr` the sample rate, `cx.live` false in `-batch` / `-check` runs. `Err(text)` makes the box fail to create, with `text` in the console. |
| `shape()` | for the inlets and outlets. Signal inlets and outlets come first (`sig_in`, `sig_out`). A signal inlet takes messages too. `tick: 1` asks for `tick`. |
| `msg(inlet, sel, args, out)` | for each message. Selectors are Pd's: `float`, `symbol`, `list`, `bang`, or any other word. |
| `tick(out)` | every scheduler tick, if `shape().tick` is 1 |
| `dsp(sr, n)` | when audio starts or the block size changes |
| `perform(ins, outs, n, out)` | every block: `n` samples per signal inlet back to back in `ins`, the same layout in `outs` |
| `view()` | the editor asks for a picture to draw as the box: `w` × `h` pixels, `0x00RRGGBB`, with a `serial` that changes when the picture does. `bw` × `bh` is the box's size in patch pixels (0 = the picture's size); the two differ while the view is shown elsewhere, such as in the split pane. |
| `event(ev)` | mouse, wheel, keys, typed text and focus from the editor, for pieces with a view. Positions are in view pixels. `MenuPick` brings the item picked from the piece's menu, `Paste` the clipboard text. `Nav` comes from the navigation bar: `back`, `forward`, `reload`, `stop` or `go <address>`. `Viewport` asks for the view at `x` × `y` pixels (the split pane), or back at the box's size (0 × 0). `Resize` says the box was resized with its corner grip to `x` × `y` patch pixels. |
| `bar()` | `Some(Bar { text, back, forward, loading })` makes the editor draw a navigation bar above the view: back and forward arrows (dim when false), reload (stop while loading) and an address field showing `text`. Its clicks come back as `Nav` events. |
| `ui()` | polled while the view is shown, for a request to the editor: `Ui::Menu { x, y, items }` shows a menu at a view point, `Ui::SetClipboard(text)` copies, `Ui::WantClipboard` asks for a `Paste` event |

`Out` sends messages out of an outlet (`send`, `float`, `list`) and prints to the console
(`post`, `error`).

rpd calls a piece from one thread at a time: the engine's thread, or the editor's while it
holds the engine. A panic is caught at the edge of every call, so a broken piece can't take
rpd down.

## Writing a piece in another language

The interface is plain C, version `ABI` = 2. Export `rpd_piece_library`, which returns an
`RLibrary { abi, n, classes }`. Each `RClass` holds the name and eleven function pointers:
`new`, `free`, `shape`, `msg`, `tick`, `dsp`, `perform`, `view`, `event`, `ui`, `bar`. After `ui`
come `category` and `about` (strings), `icon` (32 × 32 pixels, or null) and `bar`, which
returns 1 and fills an `RBar { text, flags }` (bit 0 back, bit 1 forward, bit 2 loading)
for a navigation bar, or 0. `RView` ends with the box size `bw`, `bh`. `ui`
returns 1 and fills an `RUi` (`kind` 1 = menu with one item per line in `text`, 2 = copy
`text`, 3 = ask for the clipboard), or 0 for no request. The structs are
the `#[repr(C)]` ones in `pieces/sdk/src/lib.rs`. Every function pointer has to be set;
use empty functions for the ones you don't need. `new` returns null on failure and writes a
message to `err`. Strings are UTF-8 and NUL-terminated. They belong to the caller and are
valid only during the call.

## Coding style

Pieces in this repository follow rpd's own style:

- **Behave like Pd.** Where Pd or a well-known external already does the job, use the same
  class name, inlets, message names (`set`, `bang`, `float`, `list`, `open` ...) and
  argument order. Signal classes end in `~`.
- **Comments say why.** Each file starts with a `//!` paragraph saying what it is.
  Every public item and struct field gets a `///` line, a lowercase phrase for fields
  (`/// the folder of the patch the box is in`). Keep units and ranges in the comment
  (`/// wheel: lines (down/right positive)`).
- **Short local names** (`cx`, `w`, `n`, `sr`, `p`), descriptive names for items. Indent
  with 4 spaces; lines may run to about 140 characters.
- **Never panic on bad input.** Report problems with `Err` from `new`, or with
  `out.error(...)`. Messages are short and lowercase, the way Pd's are:
  `"twice: no method for 'foo'"`. Panics are caught, but the box then does nothing.
- **Keep `perform` real-time safe**: no allocating, locking, file or network access,
  or printing per block. Allocate in `new` or `dsp`. Do slow work (processes, sockets,
  decoding) on a thread of the piece's own and pass results through a channel, as
  `[browser~]` does with its browser.
- **Respect `cx.live`.** In `-batch` and `-check` runs, don't start processes, threads,
  windows or network connections. The box still has to create, with the same inlets and
  outlets.
- **Clean up in `Drop`.** Stop threads and child processes when the box is deleted. A
  piece's library stays loaded, but its boxes don't.
- **Menus and the clipboard go through `ui()`**, never through the system directly: the
  editor owns the windows and the clipboard.
- **Views**: keep the pixel buffer in the piece and change `serial` only when the
  picture changes, so the editor doesn't redraw idle boxes. Draw in greyscale like the
  rest of the editor, except for content that has its own colours (video, web pages).
- **Fill in `CATEGORY` and `ABOUT`**, and give the piece an `icon()` if its initials don't
  say enough.
- **Few dependencies.** Each one ends up inside the `.rpdp`. Add the crate's credit
  (author and license) to the piece's documentation.
- **License**: `GPL-3.0-or-later`, like rpd. Fill in `description` in `Cargo.toml`.
