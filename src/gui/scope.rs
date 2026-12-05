//! The dac~ scope: a small oscilloscope of the audio output in the bottom right corner,
//! drawn from the engine's output history (World::scope), triggered on rising zero crossings.

use super::*;

pub const SCOPE_W: i32 = 240;
pub const SCOPE_H: i32 = 110;
/// samples shown across the scope (about 21 ms at 48 kHz)
const WINDOW: usize = 1024;

const CH_COLORS: [Color; 4] = [rgb(255, 255, 255), rgb(180, 180, 180), rgb(130, 130, 130), rgb(90, 90, 90)];

impl Gui {
    /// Screen rectangle of the scope (x, y, w, h), or None when hidden.
    pub(super) fn scope_rect(&self) -> Option<(i32, i32, i32, i32)> {
        if !self.scope {
            return None;
        }
        let bottom = self.fb.h - self.con_h() - 8;
        let (x, y) = (self.area_right() - SCOPE_W - 8, bottom - SCOPE_H);
        (y > self.top() + 8).then_some((x, y, SCOPE_W, SCOPE_H))
    }

    pub(super) fn draw_scope(&mut self, e: &Engine) {
        let Some((x, y, w, h)) = self.scope_rect() else { return };
        self.fb.fill_alpha(x, y, w, h, rgb(10, 10, 10), 0.92);
        self.fb.rect(x, y, w, h, BAR_LINE, 1);
        let head = 16;
        let (px, py, pw, ph) = (x + 1, y + head, w - 2, h - head - 1);
        self.fb.fill(px, py + ph / 2, pw, 1, rgb(45, 45, 45));
        let len = e.w.scope_len;
        let nout = e.w.nout.min(CH_COLORS.len());
        let have = e.w.dsp_on && e.w.scope.len() == len * e.w.nout;
        let mut label = String::from("dac~");
        if have {
            let pos = e.w.scope_pos;
            // newest WINDOW samples, shifted back to the latest rising zero crossing on channel 0
            let at = |c: usize, k: usize| e.w.scope[c * len + (pos + k) % len];
            let mut start = len - WINDOW;
            for t in (len - WINDOW - 2048.min(len - WINDOW - 1)..=len - WINDOW).rev() {
                if t > 0 && at(0, t - 1) <= 0.0 && at(0, t) > 0.0 {
                    start = t;
                    break;
                }
            }
            self.fb.set_clip(px, py, pw, ph);
            let mut peaks = vec![0.0f32; nout];
            for c in (0..nout).rev() {
                let col = CH_COLORS[c];
                let mut peak = 0.0f32;
                let mut prev: Option<(f32, f32)> = None;
                for col_x in 0..pw {
                    let k0 = start + col_x as usize * WINDOW / pw as usize;
                    let k1 = (start + (col_x as usize + 1) * WINDOW / pw as usize).max(k0 + 1);
                    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                    for k in k0..k1 {
                        let v = at(c, k);
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                    peak = peak.max(lo.abs()).max(hi.abs());
                    let sy = |v: f32| py as f32 + (0.5 - v.clamp(-1.0, 1.0) * 0.5) * (ph - 1) as f32;
                    let fx = (px + col_x) as f32;
                    let (ylo, yhi) = (sy(lo), sy(hi));
                    if let Some(q) = prev {
                        self.fb.line(q.0, q.1, fx, (ylo + yhi) / 2.0, col, 1.0);
                    }
                    if ylo - yhi > 1.5 {
                        self.fb.line(fx, yhi, fx, ylo, col, 1.0);
                    }
                    prev = Some((fx, (ylo + yhi) / 2.0));
                }
                peaks[c] = peak;
            }
            self.fb.no_clip();
            for p in peaks {
                let db = if p > 1e-6 { format!("{}", (20.0 * p.log10()).round() + 0.0) } else { "-inf".into() };
                label = format!("{}  {}", label, db);
            }
            label.push_str(" dB");
        } else {
            label.push_str(if e.w.dsp_on { "" } else { "  (DSP off)" });
        }
        self.font.text(&mut self.fb, x + 6, y + 1, &label, DIM, 1);
        // channel color key, right aligned in the header
        if have {
            for c in 0..nout {
                self.fb.fill(x + w - 10 - (nout - c) as i32 * 10, y + 6, 7, 3, CH_COLORS[c]);
            }
        }
    }
}
