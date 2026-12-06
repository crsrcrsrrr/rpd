//! [te.counter~]: the electronic counter (HP 524A of 1953, Berkeley's and Beckman's; in
//! nixie tubes by the late 50s).  A Schmitt trigger turns the input into events at a level
//! (`trig`), and decade counters count them -- you watch the digits race while the gate is
//! open, then the result stands for a moment and the next gate opens.
//!
//! - freq: events counted while the gate is open (`gate`: 10 ms .. 10 s): a whole number,
//!   so the last digit is all there is -- a 1 s gate reads to 1 Hz, and a 0.1 s gate to
//!   10 Hz.  Shown in kHz.
//! - period: the time of a number of periods (gate x 100: 1 .. 1000) counted in the 1 MHz
//!   time base's ticks -- the better way for low notes.  Shown in ms.
//! - total: every event since `bang` / `clear`.
//!
//! knobs: gate (s), trig (the trigger level, -1 .. 1; it wants the signal to pass it by
//! 0.02 each way).  Outlet 0: the result (Hz, ms, or the count) at the end of each gate.

use te_common::*;

const GATES: &[f32] = &[0.01, 0.1, 1.0, 10.0];
const TUBES: usize = 8;
/// how long a result stands before the next gate opens (s)
const SHOW: f32 = 0.4;
const HYST: f32 = 0.02;

#[derive(PartialEq)]
enum State {
    /// waiting to open (showing the last result); samples left
    Rest(f32),
    /// counting: time so far (samples), events
    Gate,
}

pub struct Counter {
    armed: bool,
    last: f32,
    t: f64,
    state: State,
    /// freq: events this gate; period: events and the time of the first
    count: u64,
    t0: f64,
    /// what the tubes show, and the decimals
    shown: f64,
    decimals: usize,
    total: u64,
    sent_total: u64,
    since: usize,
    rng: Rng,
    mode: usize,
}

impl Counter {
    fn reset(&mut self) {
        self.state = State::Rest(0.0);
        self.count = 0;
        self.total = 0;
        self.shown = 0.0;
    }
}

impl Instrument for Counter {
    const NAME: &'static str = "te.counter~";
    const ABOUT: &'static str = "nixie electronic counter (1950s, HP 524 style): frequency by gate, period by time base, totalize";
    const PARAMS: &'static [Param] = &[Param::steps("gate", GATES, 1.0, "s"), Param::lin("trig", -1.0, 1.0, 0.0, "")];
    const MODES: &'static [&'static str] = &["freq", "period", "total"];
    const SIG_IN: usize = 1;
    const OUTLETS: usize = 1;
    const W: u32 = 240;
    const H: u32 = 100;

    fn icon() -> Vec<u32> {
        let mut c = icon_canvas();
        for k in 0..3 {
            let x = 2 + k * 10;
            c.rect(x, 6, x + 9, 26, 0xffffff, false);
            c.text(x + 2, 11, 2, &["1", "2", "8"][k as usize].to_string()[..1], 0xffffff);
        }
        c.px
    }

    fn new(_sr: f32) -> Self {
        Counter {
            armed: false,
            last: 0.0,
            t: 0.0,
            state: State::Rest(0.0),
            count: 0,
            t0: 0.0,
            shown: 0.0,
            decimals: 3,
            total: 0,
            sent_total: 0,
            since: 0,
            rng: Rng::new(0xc0de),
            mode: 0,
        }
    }

    fn clear(&mut self) {
        self.reset();
    }

    fn bang(&mut self, _k: &mut Knobs, _e: &mut Emit) {
        self.reset();
    }

    fn process(&mut self, ins: &[f32], _outs: &mut [f32], n: usize, cx: &Ctx, e: &mut Emit) {
        let sr = cx.sr as f64;
        let gate = cx.p[0] as f64;
        let trig = cx.p[1];
        if cx.mode != self.mode {
            self.mode = cx.mode;
            self.state = State::Rest(0.0);
            self.count = 0;
        }
        for &x in &ins[..n] {
            self.t += 1.0;
            // the Schmitt trigger: below the level (less the hysteresis) arms, above fires
            let mut event = None;
            if x < trig - HYST {
                self.armed = true;
            } else if self.armed && x > trig + HYST {
                self.armed = false;
                // where it crossed the level, between the samples
                let d = ((x - trig) / (x - self.last).max(1e-9)).clamp(0.0, 1.0) as f64;
                event = Some(self.t - d);
            }
            self.last = x;
            if event.is_some() {
                self.total += 1;
            }
            match cx.mode {
                0 => match self.state {
                    State::Rest(ref mut left) => {
                        *left -= 1.0;
                        if *left <= 0.0 {
                            self.state = State::Gate;
                            self.count = 0;
                            self.t0 = self.t;
                            self.decimals = (3.0 - gate.log10()).round().max(0.0) as usize;
                        }
                    }
                    State::Gate => {
                        if event.is_some() {
                            self.count += 1;
                        }
                        self.shown = self.count as f64 / gate / 1000.0;
                        if self.t - self.t0 >= gate * sr {
                            e.float(0, (self.count as f64 / gate) as f32);
                            self.state = State::Rest(SHOW as f64 as f32 * sr as f32);
                        }
                    }
                },
                1 => {
                    let m = (gate * 100.0).round().max(1.0) as u64;
                    match self.state {
                        State::Rest(ref mut left) => {
                            *left -= 1.0;
                            // the gate opens on the next event
                            if *left <= 0.0 {
                                if let Some(te) = event {
                                    self.state = State::Gate;
                                    self.count = 0;
                                    self.t0 = te;
                                    self.decimals = 3 + (m as f64).log10().round() as usize;
                                }
                            }
                        }
                        State::Gate => {
                            if let Some(te) = event {
                                self.count += 1;
                                if self.count >= m {
                                    // the 1 MHz ticks in that time (the clock's phase falls anywhere)
                                    let ticks = ((te - self.t0) / sr * 1e6 + (self.rng.next() as f64 + 1.0) / 2.0).floor();
                                    let ms = ticks / m as f64 / 1000.0;
                                    self.shown = ms;
                                    e.float(0, ms as f32);
                                    self.state = State::Rest(SHOW * sr as f32);
                                }
                            }
                            if self.state == State::Gate {
                                // counting up: the ticks so far
                                self.shown = ((self.t - self.t0) / sr * 1e6).floor() / m as f64 / 1000.0;
                            }
                        }
                    }
                }
                _ => {
                    self.decimals = 0;
                    self.shown = self.total as f64;
                }
            }
        }
        if cx.mode == 2 {
            self.since += n;
            if self.total != self.sent_total && self.since as f32 >= cx.sr / 20.0 {
                self.since = 0;
                self.sent_total = self.total;
                e.float(0, self.total as f32);
            }
        }
    }

    fn draw(&mut self, c: &mut Canvas, r: Rect, cx: &Ctx, live: bool) {
        let sc = c.sc as i32;
        c.fill(r, 0x24221f);
        // the tubes: as large as fit
        let gap = 3 * sc;
        let s = (((r.w() - 20 * sc) / TUBES as i32 - gap - 4) / 4).clamp(1, ((r.h() - 14 * sc) - 6) / 6);
        let tw_ = 4 * s + 4;
        let th = 6 * s + 6;
        let total_w = TUBES as i32 * (tw_ + gap) - gap;
        let x0 = r.x0 + 6 * sc;
        let y0 = r.y0 + (r.h() - th - 9 * sc) / 2;
        // the digits: the value with its decimals, right-aligned; blanks before
        let mut txt = format!("{:.*}", self.decimals, self.shown);
        let digits = txt.chars().filter(|ch| ch.is_ascii_digit()).count();
        let over = digits > TUBES;
        if over {
            txt = txt.split('.').next().unwrap_or("").to_string();
            let k = txt.len().saturating_sub(TUBES);
            txt = txt[k..].to_string();
        }
        let mut cells: Vec<(char, bool)> = vec![];
        for ch in txt.chars() {
            if ch == '.' {
                if let Some(l) = cells.last_mut() {
                    l.1 = true;
                }
            } else {
                cells.push((ch, false));
            }
        }
        while cells.len() < TUBES {
            cells.insert(0, (' ', false));
        }
        // leading zeros dark (but the one before the point)
        let int_digits = TUBES - self.decimals.min(TUBES);
        for k in 0..int_digits.saturating_sub(1) {
            if cells[k].0 == '0' {
                cells[k].0 = ' ';
            } else {
                break;
            }
        }
        if !live && self.shown == 0.0 {
            cells.iter_mut().for_each(|c| *c = (' ', false));
        }
        for (k, (ch, dp)) in cells.iter().enumerate() {
            nixie(c, x0 + k as i32 * (tw_ + gap), y0, s as usize, *ch, *dp);
        }
        // the lamps: the gate, the unit, overflow
        let lx = x0 + total_w + 5 * sc;
        let gate_on = live && self.state == State::Gate && cx.mode != 2;
        let lamp = |c: &mut Canvas, y: i32, on: bool, t: &str| {
            c.disc(lx as f32 + 2.5 * sc as f32, y as f32 + 2.5 * sc as f32, 2.2 * sc as f32, if on { 0xff6a20 } else { 0x3a2a20 });
            if on {
                c.text(lx + 6 * sc, y, sc as usize, t, 0xc0a080);
            } else {
                c.text(lx + 6 * sc, y, sc as usize, t, 0x5a5048);
            }
        };
        lamp(c, y0, gate_on, "gate");
        let unit = ["khz", "ms", "n"][cx.mode];
        lamp(c, y0 + 8 * sc, live, unit);
        lamp(c, y0 + 16 * sc, over, "over");
        let note = match cx.mode {
            0 => format!("gate {}s  trig {}", fmt(cx.p[0]), fmt(cx.p[1])),
            1 => format!("{} periods  1 mhz", (cx.p[0] * 100.0).round()),
            _ => "events since bang".to_string(),
        };
        c.text(x0, y0 + th + 5 * sc, sc as usize, &note, 0x7a7266);
    }
}

pub type Box = Inst<Counter>;
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Box);

#[cfg(test)]
mod tests {
    use super::*;

    fn results(mode: usize, gate: f32, f: f32, secs: f32) -> Vec<f32> {
        let sr = 48000.0;
        let mut c = Counter::new(sr);
        let p = [gate, 0.0];
        let cx = Ctx { p: &p, mode, sr };
        let mut e = Emit::default();
        let n = 64;
        for b in 0..(secs * sr) as usize / n {
            let ins: Vec<f32> = (0..n).map(|i| (std::f64::consts::TAU * f as f64 * (b * n + i) as f64 / sr as f64).sin() as f32).collect();
            c.process(&ins, &mut [], n, &cx, &mut e);
        }
        e.0.iter().filter_map(|(_, _, a)| a[0].f()).collect()
    }

    #[test]
    fn counts() {
        // a 1 s gate on 440.3 Hz: 440 or 441
        let r = results(0, 1.0, 440.3, 4.0);
        assert!(!r.is_empty() && r.iter().all(|v| *v == 440.0 || *v == 441.0), "{r:?}");
        // period of 100 periods of 55 Hz: 18.182 ms to the us
        let r = results(1, 1.0, 55.0, 6.0);
        assert!(!r.is_empty() && r.iter().all(|v| (v - 18.1818).abs() < 0.0002), "{r:?}");
        // total: 1 s of 100 Hz, the first upward pass after it went below
        let r = results(2, 1.0, 100.0, 1.2);
        let last = *r.last().unwrap();
        assert!((110.0..=120.0).contains(&last) && r.windows(2).all(|w| w[1] > w[0]), "{r:?}");
    }
}
