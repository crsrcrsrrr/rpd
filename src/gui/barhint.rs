//! Hover hints for everything in the top bar and the patch tree under it.

use super::*;
use super::capture::CAP_BTN;

impl Gui {
    /// What the top-bar item under the pointer does, if it is on one.
    fn bar_hint(&self, e: &Engine) -> Option<String> {
        let m = self.mouse;
        if self.prompt.is_some() || m.1 < 0 {
            return None;
        }
        if self.on_bar_toggle(m) {
            return Some(if self.bar { "hide the top bar" } else { "show the top bar" }.into());
        }
        if !self.bar || m.1 >= self.top() {
            return None;
        }
        let within = |a: i32, b: i32| m.0 >= a && m.0 < b;
        if m.1 >= self.bar_h() {
            // the patch tree
            let c = self.doc_chips.iter().find(|c| within(c.x0, c.x1) && m.1 >= c.y0 && m.1 < c.y0 + c.h)?;
            let name = self.doc_name(c.doc);
            return Some(if c.close.is_some_and(|cx| m.0 >= cx) {
                format!("close {}", name)
            } else if c.h == THIN_H + 4 {
                let mut cv = &self.docs[c.doc].root;
                let mut label = name.clone();
                for &i in &c.view {
                    label = sub_label(&cv.boxes[i]);
                    cv = cv.boxes[i].sub.as_deref().unwrap();
                }
                format!("{}: go back up here", label)
            } else if c.view.is_empty() {
                format!("{}: show this patch  ·  wheel scrolls the tree", name)
            } else {
                format!("open this subpatch of {}", name)
            });
        }
        if within(16, 56) {
            return Some(if self.edit { "edit mode: change the patch  ·  click or Ctrl+E for run mode" } else { "run mode: use the patch  ·  click or Ctrl+E for edit mode" }.into());
        }
        for (x, bw, label, _) in self.left_tabs() {
            if within(x, x + bw) {
                return Some(
                    match label {
                        "FILES" => "files: browse, open patches, listen to sounds  (Ctrl+Shift+F)",
                        "OBJ" => "object list: every object, ? opens its help  (Ctrl+Shift+O)",
                        "EXAMPLES" => "example patches",
                        _ => "inspector: properties of the selected box  (Ctrl+I)",
                    }
                    .into(),
                );
            }
        }
        if let Some((a, b)) = self.close_x {
            if within(a, b) {
                return Some("close this patch  (Ctrl+W)".into());
            }
        }
        let cur = &self.docs[self.cur].view;
        if let Some(c) = self.crumbs.iter().find(|c| within(c.0, c.1)) {
            return Some(if &c.2 == cur {
                "you are here".into()
            } else if cur.starts_with(&c.2) {
                if c.2.is_empty() { "back to the top of this patch".into() } else { "back up to this subpatch".into() }
            } else {
                "open this subpatch".into()
            });
        }
        if let Some(gx) = self.gauges_x {
            let [cpu, mem, hz] = self.gauge_ends;
            if within(gx, cpu) {
                return Some("rpd's CPU use  (100% = one core)".into());
            }
            if within(cpu, mem) {
                return Some("memory rpd uses (of the computer's)".into());
            }
            if within(mem, hz) {
                return Some("sample rate  ·  change it in the settings (Ctrl+,)".into());
            }
        }
        if let Some((a, b)) = self.dsp_x {
            if within(a, b) {
                return Some(format!("audio is {}  ·  click, or Ctrl+/ on and Ctrl+. off", if e.w.dsp_on { "on" } else { "off" }));
            }
        }
        if let Some((a, b)) = self.vu_x {
            if within(a, b) {
                return Some(format!("output level, {} channels  ·  click for 2 / 4 / 8 / 16 / 32", e.w.nout));
            }
        }
        let (btns, zx, dx) = self.bar_layout(e);
        if let Some(&(.., what)) = btns.iter().find(|b| within(b.0, b.0 + b.1)) {
            return Some(
                match what {
                    BarBtn::Split => "split view: the patch and an open subpatch side by side",
                    BarBtn::Map => "minimap: the whole patch, drag to move the view  (Ctrl+M)",
                    BarBtn::Scope => "scope of the dac~ output  (Ctrl+K)",
                    BarBtn::Ctl => "control monitor: incoming MIDI and OSC",
                    BarBtn::Hist => "history tree: undo, redo, branches  (Ctrl+Shift+H)",
                    BarBtn::Io => "settings: audio, MIDI, display  (Ctrl+,)",
                    BarBtn::Grid => "grid: show it and snap boxes to it  (Ctrl+G)",
                    BarBtn::Route => "route cords around boxes  (Ctrl+J)",
                    BarBtn::Pieces => "pieces: manage rpd's extensions",
                }
                .into(),
            );
        }
        let zw = super::HELP_LABEL.len() as i32 * CW;
        if within(zx, zx + zw) {
            return Some("click or F1: every shortcut".into());
        }
        if self.on_battery(m) {
            return self.battery_hint();
        }
        if self.on_info(m) {
            return Some("date and time  ·  click: calendar with notes".into());
        }
        let (sx, rx) = Self::cap_xs(dx);
        if within(sx - 2, sx + CAP_BTN + 2) {
            return Some("screenshot of the window (PNG in Pictures)".into());
        }
        if within(rx - 2, rx + CAP_BTN + 2) {
            return Some(match &self.rec {
                Some(r) => {
                    let s = r.elapsed_ms() / 1000;
                    format!("recording {}:{:02}  ·  click to stop and save", s / 60, s % 60)
                }
                None => "record the window with rpd's sound (MP4 in Videos, needs ffmpeg)".into(),
            });
        }
        if Self::on_diamond(m, dx) {
            let d = &self.docs[self.cur];
            return Some(if d.untitled {
                "not saved yet  ·  click or Ctrl+S to save as…".to_string()
            } else if d.dirty {
                "unsaved changes  ·  click or Ctrl+S to save".to_string()
            } else {
                format!("saved: {}  ·  Ctrl+Shift+S save as", d.path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default())
            });
        }
        None
    }

    /// The hint for the top-bar item under the pointer, just below the bar.
    pub(super) fn draw_bar_hint(&mut self, e: &Engine) {
        if self.shot.is_some() || !self.hints_on {
            return;
        }
        let Some(hint) = self.bar_hint(e) else { return };
        let w = hint.chars().count() as i32 * CW + 16;
        let x = (self.mouse.0 - w / 2).clamp(4, (self.fb.w - w - 4).max(4));
        let y = self.top() + 4;
        self.fb.fill_alpha(x, y, w, LH + 8, rgb(20, 20, 20), 0.95);
        self.fb.rect(x, y, w, LH + 8, BAR_LINE, 1);
        self.font.text(&mut self.fb, x + 8, y + 4, &hint, FG, 1);
    }
}
