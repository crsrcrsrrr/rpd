//! The audio/MIDI configurator (Ctrl+, or the I/O button): choose the audio API, devices,
//! sample rate, buffer and channels, and the MIDI ports to connect; Apply (or Return) reopens
//! the devices while the patch keeps running, Save makes the settings the defaults.

use super::*;
use crate::io::{IoSettings, Scan};

const W: i32 = 560;
const ROW_H: i32 = 22;
const LABEL_W: i32 = 130;
const RATES: [f64; 6] = [22050.0, 32000.0, 44100.0, 48000.0, 88200.0, 96000.0];

/// What a row of the panel does.
#[derive(Clone, PartialEq, Debug)]
pub enum Row {
    Heading(&'static str),
    /// draw at 2x for high-DPI screens (applies and saves at once)
    HiDpi,
    /// ghost snap of dragged cords (applies and saves at once)
    Snap,
    /// hover previews of boxes and cords (applies and saves at once)
    Previews,
    /// control cords glow when a message passes (applies and saves at once)
    Flashes,
    Hints,
    FontRow,
    Examples,
    AudioOn,
    Api,
    OutDev,
    InDev,
    Rate,
    Buf,
    OutCh,
    InCh,
    MidiOn,
    /// the column titles over the MIDI ports
    MidiHead,
    /// one line of the MIDI port columns: an input port (left), an output port (right)
    MidiPair(Option<String>, Option<String>),
    Status(String),
    Buttons,
}

#[derive(Default)]
pub struct IoPanel {
    pub open: bool,
    pub draft: Option<IoSettings>,
    pub scan: Scan,
    /// row being typed into, and its text
    pub edit: Option<(Row, String)>,
    /// rows as last drawn: (y, row)
    rows: Vec<(i32, Row)>,
    rect: (i32, i32, i32, i32),
    /// a message under the buttons (saved to..., errors)
    pub note: Option<String>,
    /// a device scan running on its own thread (it can take a while, and the editor must not
    /// hold the engine lock that long: the audio would underrun)
    scanning: Option<std::sync::mpsc::Receiver<Scan>>,
    /// first MIDI port row shown, when the ports don't all fit
    port_scroll: usize,
}

impl IoPanel {
    fn rescan(&mut self, api: &Option<String>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let api = api.clone();
        let _ = std::thread::Builder::new().name("rpd device scan".into()).spawn(move || {
            let _ = tx.send(crate::io::scan(&api));
        });
        self.scanning = Some(rx);
    }

    pub fn wheel(&mut self, dy: i32) {
        self.port_scroll = (self.port_scroll as i64 + dy as i64 * 2).max(0) as usize;
    }

    pub fn is_scanning(&self) -> bool {
        self.scanning.is_some()
    }

    /// Pick up a finished scan.  true if the panel changed.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.scanning else { return false };
        match rx.try_recv() {
            Ok(s) => {
                self.scan = s;
                self.scanning = None;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(_) => {
                self.scanning = None;
                true
            }
        }
    }
}

fn cycle<T: Clone + PartialEq>(list: &[T], cur: &T, fwd: bool) -> T {
    let i = list.iter().position(|x| x == cur);
    let n = list.len() as i64;
    let k = match i {
        Some(i) => (i as i64 + if fwd { 1 } else { -1 }).rem_euclid(n),
        None => 0,
    };
    list[k as usize].clone()
}

impl Gui {
    pub(super) fn io_toggle(&mut self) {
        if self.io.open {
            self.io.open = false;
            self.io.edit = None;
            return;
        }
        self.io.draft = Some(self.io_settings.clone());
        let api = self.io_settings.api.clone();
        self.io.rescan(&api);
        self.io.note = None;
        self.io.open = true;
    }

    pub(super) fn in_io(&self, m: (i32, i32)) -> bool {
        let (x, y, w, h) = self.io.rect;
        self.io.open && m.0 >= x && m.0 < x + w && m.1 >= y && m.1 < y + h
    }

    fn io_rows(&self) -> Vec<Row> {
        let d = self.io.draft.as_ref().unwrap();
        let mut r = vec![Row::Heading("DISPLAY"), Row::FontRow, Row::HiDpi, Row::Snap, Row::Previews, Row::Flashes, Row::Hints, Row::Examples, Row::Heading("AUDIO"), Row::AudioOn];
        if self.io.scanning.is_some() {
            r.push(Row::Status("scanning devices and ports...".into()));
        }
        if d.audio {
            r.extend([Row::Api, Row::OutDev, Row::InDev, Row::Rate, Row::Buf, Row::OutCh, Row::InCh]);
        }
        r.push(Row::Heading("MIDI"));
        r.push(Row::MidiOn);
        if d.midi {
            let mut ins: Vec<String> = self.io.scan.midi_ins.clone();
            for m in &d.midiin {
                if !ins.contains(m) {
                    ins.push(m.clone());
                }
            }
            let mut outs: Vec<String> = self.io.scan.midi_outs.clone();
            for m in &d.midiout {
                if !outs.contains(m) {
                    outs.push(m.clone());
                }
            }
            if !ins.is_empty() || !outs.is_empty() {
                r.push(Row::MidiHead);
            }
            for k in 0..ins.len().max(outs.len()) {
                r.push(Row::MidiPair(ins.get(k).cloned(), outs.get(k).cloned()));
            }
        }
        r.push(Row::Heading("NOW RUNNING"));
        let st = &self.io_status;
        if st.audio {
            let per = st.period_frames();
            let ms = |f: usize| f as f64 * 1000.0 / st.sr.max(1.0);
            r.push(Row::Status(format!("{} ({})", st.dev, st.api.to_lowercase())));
            r.push(Row::Status(format!("{} Hz, {} ch, period {} ({:.1} ms), latency ~{:.0} ms", st.sr, st.devch, per, ms(per), self.io_settings.audiobuf + ms(per))));
            r.push(Row::Status(format!("underruns: {}", st.underruns())));
        } else {
            r.push(Row::Status(format!("no audio device: system clock, {} Hz", st.sr)));
            if let Some(e) = &st.error {
                r.push(Row::Status(format!("error: {}", e)));
            }
        }
        if st.midi_ports.is_empty() {
            r.push(Row::Status("MIDI off".into()));
        } else {
            r.push(Row::Status(format!("MIDI {}", st.midi_ports.join(", "))));
        }
        r.push(Row::Buttons);
        r
    }

    /// The text shown for a row's value.
    fn io_value(&self, row: &Row) -> String {
        let d = self.io.draft.as_ref().unwrap();
        let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "default".into());
        match row {
            Row::AudioOn => if d.audio { "on" } else { "off (system clock)" }.into(),
            Row::Api => d.api.clone().unwrap_or_else(|| "auto (JACK if running)".into()),
            Row::OutDev => opt(&d.outdev),
            Row::InDev => opt(&d.indev),
            Row::Rate => d.sr.map(|r| format!("{}", r)).unwrap_or_else(|| "device default".into()),
            Row::Buf => format!("{}", d.audiobuf),
            Row::OutCh => format!("{}", d.nout),
            Row::InCh => format!("{}", d.nin),
            Row::MidiOn => if d.midi { "on" } else { "off" }.into(),
            Row::HiDpi => format!("{}  (drawing at {}x)", if self.hidpi { "on" } else { "off" }, self.fb.s),
            Row::Snap => if self.snap_on { "on  (cords snap to inlets)" } else { "off" }.into(),
            Row::Previews => if self.previews_on { "on  (rest on a box / cord)" } else { "off" }.into(),
            Row::FontRow => if Self::conf_get("font").as_deref() == Some("dejavu") { "DejaVu Sans Mono only" } else { "Liberation Mono (+ DejaVu)" }.into(),
            Row::Hints => if self.hints_on { "on  (what top-bar items do, on hover)" } else { "off" }.into(),
            Row::Flashes => if self.flashes_on { "on  (cords glow with messages)" } else { "off" }.into(),
            Row::Examples => if self.examples_on { "on  (EXAMPLES in the top bar)" } else { "off" }.into(),
            _ => String::new(),
        }
    }

    fn io_label(row: &Row) -> &'static str {
        match row {
            Row::AudioOn => "audio",
            Row::Api => "API",
            Row::OutDev => "output",
            Row::InDev => "input",
            Row::Rate => "sample rate",
            Row::Buf => "buffer (ms)",
            Row::OutCh => "out channels",
            Row::InCh => "in channels",
            Row::MidiOn => "MIDI",
            Row::HiDpi => "high DPI",
            Row::Snap => "ghost snap",
            Row::Previews => "hover previews",
            Row::Flashes => "cord flashes",
            Row::Hints => "top-bar hints",
            Row::FontRow => "font",
            Row::Examples => "examples tab",
            _ => "",
        }
    }

    pub(super) fn io_click(&mut self, m: (i32, i32)) {
        self.io_commit_edit();
        let Some(row) = self.io.rows.iter().rev().find(|(y, _)| m.1 >= *y && m.1 < *y + ROW_H).map(|r| r.1.clone()) else { return };
        match row {
            Row::HiDpi => return self.toggle_hidpi(),
            Row::Snap => return self.toggle_snap(),
            Row::Previews => return self.toggle_previews(),
            Row::Flashes => return self.toggle_flashes(),
            Row::Hints => return self.toggle_hints(),
            Row::FontRow => return self.toggle_font(),
            Row::Examples => return self.toggle_examples(),
            _ => {}
        }
        let (x0, ..) = self.io.rect;
        let vx = x0 + LABEL_W;
        // value column: left half steps back, right half forward
        let fwd = m.0 >= vx + (W - LABEL_W) / 2;
        let scan = self.io.scan.clone();
        let d = self.io.draft.as_mut().unwrap();
        match row {
            Row::AudioOn => d.audio = !d.audio,
            Row::MidiOn => d.midi = !d.midi,
            Row::Api => {
                let mut l: Vec<Option<String>> = vec![None];
                l.extend(scan.apis.iter().cloned().map(Some));
                d.api = cycle(&l, &d.api, fwd);
                d.outdev = None;
                d.indev = None;
                let api = d.api.clone();
                self.io.rescan(&api);
            }
            Row::OutDev => {
                let mut l: Vec<Option<String>> = vec![None];
                l.extend(scan.outs.iter().cloned().map(Some));
                d.outdev = cycle(&l, &d.outdev, fwd);
            }
            Row::InDev => {
                let mut l: Vec<Option<String>> = vec![None];
                l.extend(scan.ins.iter().cloned().map(Some));
                d.indev = cycle(&l, &d.indev, fwd);
            }
            Row::Rate => {
                let mut l: Vec<Option<f64>> = vec![None];
                l.extend(RATES.iter().map(|&r| Some(r)));
                d.sr = cycle(&l, &d.sr, fwd);
            }
            Row::Buf | Row::OutCh | Row::InCh => {
                let v = self.io_value(&row);
                self.io.edit = Some((row, v));
            }
            Row::MidiPair(pin, pout) => {
                // left column: inputs; right column: outputs
                let (list, port) = if m.0 < x0 + W / 2 { (&mut d.midiin, pin) } else { (&mut d.midiout, pout) };
                if let Some(p) = port {
                    if let Some(i) = list.iter().position(|x| *x == p) {
                        list.remove(i);
                    } else {
                        list.push(p);
                    }
                }
            }
            Row::Buttons => {
                let bx = m.0 - x0;
                match bx / 90 {
                    0 => {
                        let api = d.api.clone();
                        self.io.rescan(&api);
                        self.io.note = None;
                    }
                    1 => self.io_apply(),
                    2 => {
                        let r = d.save();
                        self.io.note = Some(match r {
                            Ok(p) => format!("saved as the defaults: {}", p.display()),
                            Err(e) => format!("can't save: {}", e),
                        });
                    }
                    3 => self.io_toggle(),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Ask the run loop to reopen audio/MIDI with the draft settings.
    fn io_apply(&mut self) {
        self.io_commit_edit();
        if let Some(d) = &self.io.draft {
            self.io_request = Some(d.clone());
            self.io.note = Some("applied".into());
        }
    }

    fn io_commit_edit(&mut self) {
        let Some((row, text)) = self.io.edit.take() else { return };
        let d = self.io.draft.as_mut().unwrap();
        match row {
            Row::Buf => {
                if let Ok(v) = text.trim().parse::<f64>() {
                    d.audiobuf = v.clamp(1.0, 1000.0);
                }
            }
            Row::OutCh => {
                if let Ok(v) = text.trim().parse::<usize>() {
                    d.nout = v.clamp(1, 64);
                }
            }
            Row::InCh => {
                if let Ok(v) = text.trim().parse::<usize>() {
                    d.nin = v.min(64);
                }
            }
            _ => {}
        }
    }

    /// Keys while the panel is open.  true if used.
    pub(super) fn io_key(&mut self, k: Keycode) -> bool {
        if !self.io.open {
            return false;
        }
        if let Some((_, t)) = &mut self.io.edit {
            match k {
                Keycode::Return | Keycode::KpEnter | Keycode::Tab => self.io_commit_edit(),
                Keycode::Escape => self.io.edit = None,
                Keycode::Backspace => {
                    t.pop();
                }
                _ => {}
            }
            return true;
        }
        match k {
            Keycode::Escape => self.io_toggle(),
            Keycode::Return | Keycode::KpEnter => self.io_apply(),
            _ => return false,
        }
        true
    }

    pub(super) fn io_text(&mut self, s: &str) -> bool {
        match &mut self.io.edit {
            Some((_, t)) => {
                t.push_str(s);
                true
            }
            None => false,
        }
    }

    pub(super) fn draw_io(&mut self) {
        if !self.io.open || self.io.draft.is_none() {
            return;
        }
        let mut rows = self.io_rows();
        let x0 = ((self.fb.w - W) / 2).max(0);
        let y0 = self.top() + 20;
        // too many MIDI ports to fit: show a window of them, scrolled with the wheel
        let note = if self.io.note.is_some() { 1 } else { 0 };
        let fit = ((self.fb.h - y0 - 4 - 16) / ROW_H - note).max(1) as usize;
        let is_port = |r: &Row| matches!(r, Row::MidiPair(..));
        let nports = rows.iter().filter(|r| is_port(r)).count();
        if rows.len() > fit && nports > 0 {
            // one row goes to the "ports a-b of n" line
            let keep = nports.saturating_sub(rows.len() + 1 - fit).max(2).min(nports);
            self.io.port_scroll = self.io.port_scroll.min(nports - keep);
            let first = rows.iter().position(|r| is_port(r)).unwrap();
            let ports: Vec<Row> = rows.drain(first..first + nports).collect();
            let shown = ports[self.io.port_scroll..self.io.port_scroll + keep].to_vec();
            let hint = Row::Status(format!("ports {}-{} of {} (scroll for more)", self.io.port_scroll + 1, self.io.port_scroll + keep, nports));
            rows.splice(first..first, shown.into_iter().chain(std::iter::once(hint)));
        } else {
            self.io.port_scroll = 0;
        }
        let h = rows.len() as i32 * ROW_H + 16 + if self.io.note.is_some() { ROW_H } else { 0 };
        let h = h.min(self.fb.h - y0 - 4);
        self.io.rect = (x0, y0, W, h);
        // plain black, no frame or rules (the user's choice)
        self.fb.fill(x0, y0, W, h, rgb(0, 0, 0));
        let mut y = y0 + 8;
        let mut hit = vec![];
        let cols = ((W - LABEL_W - 40) / CW) as usize;
        for row in rows {
            let ty = y + (ROW_H - LH) / 2;
            match &row {
                Row::Heading(t) => {
                    self.font.text(&mut self.fb, x0 + 12, ty, t, SEL, 1);
                }
                Row::Status(t) => {
                    let t: String = t.chars().take(((W - 24) / CW) as usize).collect();
                    self.font.text(&mut self.fb, x0 + 12, ty, &t, DIM, 1);
                }
                Row::Buttons => {
                    for (k, label) in ["Rescan", "Apply", "Save", "Close"].iter().enumerate() {
                        let bx = x0 + 12 + k as i32 * 90;
                        let main = *label == "Apply";
                        if main {
                            self.fb.fill(bx, y + 2, 78, ROW_H - 4, SEL);
                        } else {
                            self.fb.rect(bx, y + 2, 78, ROW_H - 4, BAR_LINE, 1);
                        }
                        let tx = bx + (78 - label.len() as i32 * CW) / 2;
                        self.font.text(&mut self.fb, tx, ty, label, if main { BADGE_TEXT } else { FG }, 1);
                    }
                }
                Row::MidiHead => {
                    self.font.text(&mut self.fb, x0 + 12, ty, "in  (MIDI from)", DIM, 1);
                    self.font.text(&mut self.fb, x0 + W / 2 + 6, ty, "out (MIDI to)", DIM, 1);
                }
                Row::MidiPair(pin, pout) => {
                    let d = self.io.draft.as_ref().unwrap();
                    let half = ((W / 2 - 40) / CW) as usize;
                    for (port, on, bx) in [(pin, pin.as_ref().map(|p| d.midiin.contains(p)), x0 + 12), (pout, pout.as_ref().map(|p| d.midiout.contains(p)), x0 + W / 2 + 6)] {
                        let (Some(p), Some(on)) = (port, on) else { continue };
                        self.fb.rect(bx, y + 4, 14, 14, FG, 1);
                        if on {
                            self.fb.fill(bx + 3, y + 7, 8, 8, SEL);
                        }
                        let t: String = if p.chars().count() > half { p.chars().take(half.saturating_sub(1)).chain(std::iter::once('…')).collect() } else { p.clone() };
                        self.font.text(&mut self.fb, bx + 22, ty, &t, if on { FG } else { DIM }, 1);
                    }
                }
                _ => {
                    self.font.text(&mut self.fb, x0 + 12, ty, Self::io_label(&row), DIM, 1);
                    let editing = self.io.edit.as_ref().filter(|e| e.0 == row).map(|e| format!("{}_", e.1));
                    let v = editing.clone().unwrap_or_else(|| self.io_value(&row));
                    let v: String = v.chars().take(cols).collect();
                    let vx = x0 + LABEL_W;
                    let numeric = matches!(row, Row::Buf | Row::OutCh | Row::InCh);
                    let toggle = matches!(row, Row::AudioOn | Row::MidiOn | Row::HiDpi | Row::Snap | Row::Previews | Row::Flashes | Row::Hints | Row::FontRow | Row::Examples);
                    if numeric {
                        self.fb.rect(vx - 4, y + 2, 80, ROW_H - 4, if editing.is_some() { SEL } else { BAR_LINE }, 1);
                        self.font.text(&mut self.fb, vx, ty, &v, if editing.is_some() { SEL } else { FG }, 1);
                    } else if toggle {
                        self.font.text(&mut self.fb, vx, ty, &v, FG, 1);
                    } else {
                        // a choice: < value >, click either side to step
                        self.font.text(&mut self.fb, vx - 4, ty, "<", DIM, 1);
                        self.font.text(&mut self.fb, vx + 2 * CW, ty, &v, FG, 1);
                        self.font.text(&mut self.fb, x0 + W - 20, ty, ">", DIM, 1);
                    }
                }
            }
            hit.push((y, row));
            y += ROW_H;
        }
        if let Some(n) = &self.io.note {
            let n: String = n.chars().take(((W - 24) / CW) as usize).collect();
            self.font.text(&mut self.fb, x0 + 12, y + 2, &n, ON, 1);
        }
        self.io.rows = hit;
    }
}
