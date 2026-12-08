rpd for Windows
===============

rpd is a Pure Data engine and patch editor written in Rust (ported by s.tonus,
written with Claude Code). Start it from the Start menu, or from a terminal (it
prints its messages there; started from the Start menu it opens no console):

    rpd.exe                    the editor, audio through WASAPI (default device)
    rpd.exe -asio              audio through your sound card's ASIO driver
    rpd.exe patch.pd           open a patch
    rpd.exe -h                 all options

Audio
-----
The I/O panel in the editor (and -asio / -wasapi, -audiodev <name>) picks the
audio API and device; choices made in the panel are saved in
%APPDATA%\rpd\io.conf. ASIO needs the ASIO driver of your interface (or ASIO4ALL).
JACK is not available on Windows.

MIDI
----
MIDI devices are opened through Windows MIDI. Windows has no virtual MIDI
ports, so to connect rpd with other programs use a loopback driver such as
loopMIDI.

Help patches
------------
F1 shows the editor's keys. Help for objects (right-click > Help) uses the help
patches of an installed Pure Data (C:\Program Files\Pd), or set PD_DIR to a Pd
folder.

Gem
---
[gemwin] needs OpenGL. [pix_image] / [pix_film] decode with ffmpeg: install
ffmpeg and put ffmpeg.exe and ffprobe.exe on the PATH.

Uninstalling
------------
Settings > Apps, or "Uninstall rpd" in the Start menu. Your settings in
%APPDATA%\rpd stay; delete that folder to remove them too.

Licenses
--------
This build includes Steinberg's ASIO SDK, used under the GNU GPL version 3, so
rpd.exe as distributed here is under the GPLv3 (COPYING.txt). Other components
and credits: LICENSES.txt.
