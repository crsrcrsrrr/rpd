//! The control monitor (CTRL in the top bar): incoming MIDI and OSC as they arrive.  MIDI is
//! what the engine's MIDI inputs deliver; OSC is what any [oscparse] decodes, plus packets on
//! the monitor's own UDP port (9000 unless set; click the port to change it), so a controller
//! can be checked before anything is patched.  If the patch already listens on that port the
//! monitor still shows what reaches [oscparse].

use super::*;
use std::net::UdpSocket;

const W: i32 = 400;
const H: i32 = 180;
const ROW: i32 = LH;

pub(super) struct CtlMon {
    pub on: bool,
    pub port: u16,
    sock: Option<UdpSocket>,
    err: Option<String>,
    /// (lines logged, newest time) last drawn
    pub seen: (usize, u64),
}

impl CtlMon {
    pub fn new() -> CtlMon {
        let port = Gui::conf_get("oscport").and_then(|v| v.parse().ok()).unwrap_or(9000);
        CtlMon { on: false, port, sock: None, err: None, seen: (0, 0) }
    }
}

impl Gui {
    pub(super) fn ctl_rect(&self) -> Option<(i32, i32, i32, i32)> {
        if !self.ctl.on {
            return None;
        }
        let mut right = self.area_right() - 8;
        if let Some((sx, ..)) = self.scope_rect() {
            right = sx - 8;
        }
        if self.hist {
            right = right.min(self.area_right() - history::PANEL_W - 8);
        }
        let bottom = self.fb.h - self.con_h() - 8;
        let (x, y) = (right - W, bottom - H);
        (y > self.top() + 8 && x > 8).then_some((x, y, W, H))
    }

    pub(super) fn in_ctl(&self, m: (i32, i32)) -> bool {
        self.ctl_rect().is_some_and(|(x, y, w, h)| m.0 >= x && m.0 < x + w && m.1 >= y && m.1 < y + h)
    }

    pub(super) fn toggle_ctl(&mut self, e: &mut Engine) {
        self.ctl.on = !self.ctl.on;
        if self.ctl.on {
            e.w.ctl_log = Some(Default::default());
            self.ctl_bind();
        } else {
            e.w.ctl_log = None;
            self.ctl.sock = None;
        }
    }

    fn ctl_bind(&mut self) {
        self.ctl.sock = None;
        match UdpSocket::bind(("0.0.0.0", self.ctl.port)) {
            Ok(s) => {
                let _ = s.set_nonblocking(true);
                self.ctl.sock = Some(s);
                self.ctl.err = None;
            }
            Err(err) => self.ctl.err = Some(format!("port {}: {}", self.ctl.port, err.kind())),
        }
    }

    pub(super) fn set_osc_port(&mut self, text: &str) {
        let Ok(p) = text.trim().parse::<u16>() else { return };
        self.ctl.port = p;
        Self::conf_set("oscport", &p.to_string());
        if self.ctl.on {
            self.ctl_bind();
        }
    }

    /// Read the monitor's UDP port (each frame while it is on).
    pub(super) fn ctl_poll(&mut self, e: &mut Engine) {
        let Some(s) = &self.ctl.sock else { return };
        let mut buf = [0u8; 65536];
        for _ in 0..256 {
            let Ok((n, _)) = s.recv_from(&mut buf) else { break };
            let mut msgs = vec![];
            crate::objects::extra::parse_osc(&buf[..n], &mut msgs);
            for (path, args) in msgs {
                e.w.ctl_push("OSC", crate::objects::extra::osc_line(&path, &args));
            }
        }
    }

    /// Changes worth a redraw: new lines, or the clock display.
    pub(super) fn ctl_sig(&self, e: &Engine) -> (usize, u64, bool) {
        let n = e.w.ctl_log.as_ref().map(|l| l.len() + l.back().map(|b| (b.0 * 1000.0) as usize).unwrap_or(0)).unwrap_or(0);
        (n, e.w.midi_clock.back().map(|t| *t as u64 / 250).unwrap_or(0), self.ctl.sock.is_some())
    }

    fn midi_bpm(e: &Engine) -> Option<f64> {
        let c = &e.w.midi_clock;
        let (first, last) = (*c.front()?, *c.back()?);
        if c.len() < 25 || e.w.time - last > 500.0 {
            return None;
        }
        let per_tick = (last - first) / (c.len() - 1) as f64;
        Some(60000.0 / (per_tick * 24.0))
    }

    pub(super) fn draw_ctl(&mut self, e: &Engine) {
        let Some((x, y, w, h)) = self.ctl_rect() else { return };
        self.fb.fill_alpha(x, y, w, h, rgb(10, 10, 10), 0.92);
        self.fb.rect(x, y, w, h, BAR_LINE, 1);
        let ty = y + 1;
        self.font.text(&mut self.fb, x + 6, ty, "CTRL", DIM, 1);
        let mut hx = x + 6 + 6 * CW;
        let port = match (&self.ctl.sock, &self.ctl.err) {
            (Some(_), _) => format!("OSC :{}", self.ctl.port),
            (None, Some(_)) => format!("OSC :{} busy", self.ctl.port),
            _ => format!("OSC :{}", self.ctl.port),
        };
        self.font.text(&mut self.fb, hx, ty, "MIDI", FG, 1);
        hx += 6 * CW;
        self.font.text(&mut self.fb, hx, ty, &port, FG, 1);
        hx += (port.len() as i32 + 2) * CW;
        if let Some(bpm) = Self::midi_bpm(e) {
            self.font.text(&mut self.fb, hx, ty, &format!("clock {:.1} bpm", bpm), FG, 1);
        }
        self.font.text(&mut self.fb, x + w - 6 * CW, ty, "clear", DIM, 1);
        let top = y + ROW + 3;
        self.fb.fill(x + 1, top - 2, w - 2, 1, BAR_LINE);
        let rows = ((y + h - 3 - top) / ROW).max(1) as usize;
        let Some(log) = &e.w.ctl_log else { return };
        if log.is_empty() {
            let msg = match &self.ctl.err {
                Some(err) => format!("waiting ({}; [oscparse] still shown)", err),
                None => "waiting for MIDI or OSC".to_string(),
            };
            self.font.text(&mut self.fb, x + 6, top, &msg, DIM, 1);
            return;
        }
        let lines: Vec<(f64, &str, String)> = log.iter().rev().take(rows).map(|(t, k, s)| (*t, *k, s.clone())).collect();
        self.fb.set_clip(x + 1, top, w - 2, h - (top - y) - 1);
        for (r, (t, kind, text)) in lines.iter().rev().enumerate() {
            let ry = top + r as i32 * ROW;
            let newest = r + 1 == lines.len();
            self.font.text(&mut self.fb, x + 6, ry, &format!("{:>9.3}", t / 1000.0), DIM, 1);
            self.font.text(&mut self.fb, x + 6 + 10 * CW, ry, kind, if *kind == "OSC" { FG } else { DIM }, 1);
            self.font.text(&mut self.fb, x + 6 + 15 * CW, ry, text, if newest { SEL } else { FG }, 1);
        }
        self.fb.no_clip();
    }

    pub(super) fn ctl_click(&mut self, e: &mut Engine, m: (i32, i32)) {
        let Some((x, y, w, _)) = self.ctl_rect() else { return };
        if m.1 >= y + ROW + 2 {
            return;
        }
        if m.0 >= x + w - 7 * CW {
            if let Some(l) = &mut e.w.ctl_log {
                l.clear();
            }
            e.w.midi_clock.clear();
        } else if m.0 >= x + 12 * CW && m.0 < x + 12 * CW + 14 * CW {
            self.bar = true;
            self.prompt = Some((PromptKind::OscPort, self.ctl.port.to_string()));
        }
    }
}
