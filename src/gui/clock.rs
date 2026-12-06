//! The top bar's right end, beside the save diamond: battery, date and clock.
//!
//! - The date / time opens a calendar under it: < > step the month, a click picks a day,
//!   and the day's note is typed below the month, saved as you type.  Two kinds of notes,
//!   picked by the tabs at the top: GLOBAL (in <config>/rpd/notes) and PATCH (beside the
//!   patch, <patch>.rpdnotes, so they travel with it).  Days with a note are marked (a dot
//!   for a global note, a bar for a patch note).  Esc or a click outside closes it.
//! - The battery shows its charge; hovering it tells the state and time left.  Running on
//!   battery at 15% or less turns it red and warns once (and again at 5%).
//! - Local time and the battery come from the system on Linux, macOS and Windows.

use super::*;
use std::collections::BTreeMap;

// ------------------------------------------------------------------ time

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct LocalTime {
    pub year: i32,
    /// 1..=12
    pub month: u32,
    pub day: u32,
    /// 0 = Sunday
    pub wday: u32,
    pub hour: u32,
    pub min: u32,
}

#[cfg(unix)]
pub(super) fn now() -> LocalTime {
    // SAFETY: plain libc calls on locals
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        LocalTime { year: tm.tm_year + 1900, month: tm.tm_mon as u32 + 1, day: tm.tm_mday as u32, wday: tm.tm_wday as u32, hour: tm.tm_hour as u32, min: tm.tm_min as u32 }
    }
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct SystemTime {
    year: u16,
    month: u16,
    wday: u16,
    day: u16,
    hour: u16,
    min: u16,
    sec: u16,
    ms: u16,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct PowerStatus {
    ac_line: u8,
    battery_flag: u8,
    life_percent: u8,
    saver: u8,
    life_time: u32,
    full_life_time: u32,
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(st: *mut SystemTime);
    fn GetSystemPowerStatus(ps: *mut PowerStatus) -> i32;
}

#[cfg(windows)]
pub(super) fn now() -> LocalTime {
    let mut st = SystemTime::default();
    // SAFETY: fills the struct we pass
    unsafe { GetLocalTime(&mut st) };
    LocalTime { year: st.year as i32, month: st.month as u32, day: st.day as u32, wday: st.wday as u32, hour: st.hour as u32, min: st.min as u32 }
}

#[cfg(not(any(unix, windows)))]
pub(super) fn now() -> LocalTime {
    // UTC
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let days = s.div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let secs = s.rem_euclid(86400);
    LocalTime { year: y, month: m, day: d, wday: weekday(y, m, d), hour: (secs / 3600) as u32, min: (secs / 60 % 60) as u32 }
}

/// Days since 1970-01-01 (proleptic Gregorian; Howard Hinnant's algorithm).
pub(super) fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[allow(dead_code)]
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

/// 0 = Sunday.
pub(super) fn weekday(y: i32, m: u32, d: u32) -> u32 {
    (days_from_civil(y, m, d) + 4).rem_euclid(7) as u32
}

pub(super) fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        4 | 6 | 9 | 11 => 30,
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

// ------------------------------------------------------------------ battery

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Battery {
    /// 0..=100
    pub pct: f32,
    /// running on battery
    pub discharging: bool,
    pub charging: bool,
    pub mins_left: Option<u32>,
}

/// The battery, or None on a machine without one.
#[cfg(target_os = "linux")]
pub(super) fn read_battery() -> Option<Battery> {
    let rd = |p: &std::path::Path, f: &str| std::fs::read_to_string(p.join(f)).ok().map(|s| s.trim().to_string());
    let num = |p: &std::path::Path, f: &str| rd(p, f).and_then(|s| s.parse::<f64>().ok());
    let (mut now, mut full, mut power, mut caps) = (0.0, 0.0, 0.0, vec![]);
    let (mut any, mut discharging, mut charging, mut ac) = (false, false, false, None);
    for ent in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let p = ent.path();
        match rd(&p, "type").as_deref() {
            Some("Mains") => ac = Some(rd(&p, "online").as_deref() == Some("1")),
            Some("Battery") => {
                if rd(&p, "scope").as_deref() == Some("Device") {
                    continue; // a mouse's or headset's
                }
                any = true;
                match rd(&p, "status").as_deref() {
                    Some("Discharging") => discharging = true,
                    Some("Charging") => charging = true,
                    _ => {}
                }
                let (n, f) = match (num(&p, "energy_now"), num(&p, "energy_full")) {
                    (Some(n), Some(f)) => (Some(n), Some(f)),
                    _ => (num(&p, "charge_now"), num(&p, "charge_full")),
                };
                if let (Some(n), Some(f)) = (n, f) {
                    now += n;
                    full += f;
                } else if let Some(c) = num(&p, "capacity") {
                    caps.push(c);
                }
                power += num(&p, "power_now").or_else(|| num(&p, "current_now")).unwrap_or(0.0).abs();
            }
            _ => {}
        }
    }
    if !any {
        return None;
    }
    let pct = if full > 0.0 { now / full * 100.0 } else if !caps.is_empty() { caps.iter().sum::<f64>() / caps.len() as f64 } else { return None };
    let discharging = discharging || ac == Some(false);
    let mins_left = (discharging && power > 0.0 && now > 0.0).then(|| (now / power * 60.0) as u32);
    Some(Battery { pct: pct.clamp(0.0, 100.0) as f32, discharging, charging: charging && !discharging, mins_left })
}

/// macOS: `pmset -g batt` ("-InternalBattery-0 ... 67%; discharging; 3:12 remaining").
#[cfg(target_os = "macos")]
pub(super) fn read_battery() -> Option<Battery> {
    let out = std::process::Command::new("pmset").args(["-g", "batt"]).output().ok()?;
    let t = String::from_utf8_lossy(&out.stdout);
    let line = t.lines().find(|l| l.contains("InternalBattery"))?;
    let pct = line.split(|c: char| c == '\t' || c == ';').find_map(|f| f.trim().strip_suffix('%').and_then(|n| n.trim().parse::<f32>().ok()))?;
    let discharging = t.contains("'Battery Power'") || line.contains("discharging");
    let charging = !discharging && line.contains("charging");
    let mins_left = line.split(';').find_map(|f| {
        let f = f.trim();
        let hm = f.strip_suffix(" remaining").or_else(|| f.split_whitespace().next().filter(|_| f.contains("remaining")))?;
        let (h, m) = hm.split_once(':')?;
        Some(h.trim().parse::<u32>().ok()? * 60 + m.trim().parse::<u32>().ok()?)
    });
    Some(Battery { pct, discharging, charging, mins_left: if discharging { mins_left } else { None } })
}

#[cfg(windows)]
pub(super) fn read_battery() -> Option<Battery> {
    let mut ps = PowerStatus::default();
    // SAFETY: fills the struct we pass
    if unsafe { GetSystemPowerStatus(&mut ps) } == 0 {
        return None;
    }
    // 128: no battery; 255: unknown
    if ps.battery_flag & 128 != 0 || ps.battery_flag == 255 || ps.life_percent == 255 {
        return None;
    }
    let discharging = ps.ac_line == 0;
    let charging = ps.battery_flag & 8 != 0;
    let mins_left = (discharging && ps.life_time != u32::MAX).then(|| ps.life_time / 60);
    Some(Battery { pct: ps.life_percent as f32, discharging, charging, mins_left })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn read_battery() -> Option<Battery> {
    None
}

/// Battery level at or under which it warns (running on battery).
const LOW: f32 = 15.0;
const CRITICAL: f32 = 5.0;

// ------------------------------------------------------------------ calendar

#[derive(Default)]
pub(super) struct Cal {
    pub open: bool,
    /// the month shown
    pub year: i32,
    pub month: u32,
    /// the day picked (its note is edited)
    pub sel: (i32, u32, u32),
    /// global notes: "YYYY-MM-DD" -> note
    pub notes: BTreeMap<String, String>,
    pub loaded: bool,
    /// editing the patch's notes (else the global ones)
    pub patch_scope: bool,
    /// the current patch's notes, and the file they came from
    pub pnotes: BTreeMap<String, String>,
    pub pfile: Option<PathBuf>,
    pub tabs: [(i32, i32, i32, i32); 2],
    pub rect: (i32, i32, i32, i32),
    /// where the month's days are: (rect, day)
    pub hits: Vec<((i32, i32, i32, i32), u32)>,
    pub prev: (i32, i32, i32, i32),
    pub next: (i32, i32, i32, i32),
    /// the note's "todo" and "bullet" buttons
    pub todo_btn: (i32, i32, i32, i32),
    pub bullet_btn: (i32, i32, i32, i32),
    /// the note's checkboxes: (rect, line of the note)
    pub checks: Vec<((i32, i32, i32, i32), usize)>,
}

/// A note line's list marker: (marker, rest).  "[ ] " / "[x] " are todos, "- " bullets.
fn list_item(line: &str) -> Option<(&'static str, &str)> {
    if let Some(r) = line.strip_prefix("[ ] ") {
        Some(("[ ] ", r))
    } else if let Some(r) = line.strip_prefix("[x] ") {
        Some(("[x] ", r))
    } else {
        line.strip_prefix("- ").map(|r| ("- ", r))
    }
}

fn key(y: i32, m: u32, d: u32) -> String {
    format!("{:04}-{:02}-{:02}", y, m, d)
}

fn notes_path() -> Option<PathBuf> {
    Some(crate::paths::config()?.join("rpd").join("notes"))
}

/// A patch's notes file, beside it.
fn patch_notes_path(patch: &Path) -> PathBuf {
    let mut s = patch.as_os_str().to_owned();
    s.push(".rpdnotes");
    PathBuf::from(s)
}

/// A notes file: a "YYYY-MM-DD text" line a day, newlines in the text as \n.
fn load_notes(path: Option<PathBuf>) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    if let Some(t) = path.and_then(|p| std::fs::read_to_string(p).ok()) {
        for l in t.lines() {
            if let Some((k, v)) = l.split_once(' ') {
                if k.len() == 10 {
                    m.insert(k.to_string(), v.replace("\\n", "\n").replace("\\\\", "\\"));
                }
            }
        }
    }
    m
}

fn save_notes(m: &BTreeMap<String, String>, path: Option<PathBuf>) {
    let Some(p) = path else { return };
    if m.values().all(|v| v.trim().is_empty()) && !p.exists() {
        return;
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut out = String::from("");
    for (k, v) in m {
        if !v.trim().is_empty() {
            out.push_str(&format!("{} {}\n", k, v.replace('\\', "\\\\").replace('\n', "\\n")));
        }
    }
    let _ = std::fs::write(p, out);
}

const CELL_W: i32 = 4 * CW + 6;
const CELL_H: i32 = LH + 6;
/// the note box's least height in lines (it grows to fill the window below the month)
const NOTE_ROWS: i32 = 5;

impl Gui {
    /// Width the right end of the top bar needs (battery, date, time).
    pub(super) fn info_w(&self) -> i32 {
        let bat = if self.battery.is_some() { BAT_W + 4 + 4 * CW + BAR_GAP } else { 0 };
        bat + 10 * CW + 8 + 5 * CW
    }

    /// Poll the battery (every 20 s) and warn when it runs low.
    pub(super) fn clock_poll(&mut self) {
        if self.bat_polled.is_some_and(|t| t.elapsed() < Duration::from_secs(20)) {
            return;
        }
        self.bat_polled = Some(Instant::now());
        let b = read_battery();
        if b != self.battery {
            self.battery = b;
            self.dirty = true;
        }
        let Some(b) = b else { return };
        if !b.discharging {
            self.bat_warned = 0;
            return;
        }
        let level = if b.pct <= CRITICAL { 2 } else if b.pct <= LOW { 1 } else { 0 };
        if level > self.bat_warned {
            self.bat_warned = level;
            let left = b.mins_left.map(|m| format!(", about {}", fmt_mins(m))).unwrap_or_default();
            let what = if level == 2 { "battery critical" } else { "battery low" };
            self.toasts.push((format!("error: {}: {:.0}%{} -- plug in the power", what, b.pct, left), Instant::now(), None));
        }
    }

    /// What changes the bar's right end (for the redraw hash).
    pub(super) fn clock_sig(&self) -> (u32, u32, u32, Option<(u32, bool, bool)>, bool) {
        let t = now();
        (t.day, t.hour, t.min, self.battery.map(|b| (b.pct as u32, b.discharging, b.charging)), self.cal.open)
    }

    /// Draw battery, date and time, from `x` (the left end of the region).
    pub(super) fn draw_info(&mut self, x: i32, ty: i32) {
        let t = now();
        let mut x = x;
        if let Some(b) = self.battery {
            let low = b.discharging && b.pct <= LOW;
            let col = if low { BROKEN } else { DIM };
            let (bx, by, bh) = (x, (self.bar_h() - 10) / 2, 10);
            self.fb.rect(bx, by, BAT_W - 3, bh, col, 1);
            self.fb.fill(bx + BAT_W - 3, by + 3, 2, bh - 6, col);
            let inner = ((BAT_W - 7) as f32 * b.pct / 100.0).round() as i32;
            self.fb.fill(bx + 2, by + 2, inner.max(if b.pct > 0.0 { 1 } else { 0 }), bh - 4, if low { BROKEN } else if b.charging { ON } else { SEL });
            if b.charging || !b.discharging {
                // plugged in: a small bolt over the battery
                let cx = bx + (BAT_W - 3) / 2;
                self.fb.line(cx as f32 + 1.5, by as f32 - 1.0, cx as f32 - 1.5, by as f32 + 5.0, FG, 1.0);
                self.fb.line(cx as f32 - 1.5, by as f32 + 5.0, cx as f32 + 1.5, by as f32 + 5.0, FG, 1.0);
                self.fb.line(cx as f32 + 1.5, by as f32 + 5.0, cx as f32 - 1.5, by as f32 + 11.0, FG, 1.0);
            }
            let p = format!("{:>3.0}%", b.pct);
            self.font.text(&mut self.fb, bx + BAT_W + 4 - CW, ty, &p, col, 1);
            x += BAT_W + 4 + 4 * CW + BAR_GAP;
        }
        let date = format!("{} {:>2} {}", DAYS[t.wday as usize % 7], t.day, &MONTHS[(t.month as usize + 11) % 12][..3]);
        let k = key(t.year, t.month, t.day);
        let has_note = self.cal_notes().get(&k).is_some_and(|v| !v.trim().is_empty()) || self.cal.pnotes.get(&k).is_some_and(|v| !v.trim().is_empty());
        let on = self.cal.open;
        self.font.text(&mut self.fb, x, ty, &date, if on { FG } else { DIM }, 1);
        if has_note {
            // today has a note: a dot under the date
            self.fb.fill(x + 5 * CW, ty + LH - 1, 3, 2, SEL);
        }
        x += 10 * CW + 8;
        self.font.text(&mut self.fb, x, ty, &format!("{:02}:{:02}", t.hour, t.min), if on { FG } else { SEL }, 1);
    }

    /// Battery hover text.
    pub(super) fn battery_hint(&self) -> Option<String> {
        let b = self.battery?;
        let state = if b.charging { "charging" } else if b.discharging { "on battery" } else { "plugged in" };
        let left = b.mins_left.map(|m| format!("  ·  about {} left", fmt_mins(m))).unwrap_or_default();
        Some(format!("battery {:.0}%  ·  {}{}", b.pct, state, left))
    }

    fn cal_notes(&self) -> &BTreeMap<String, String> {
        &self.cal.notes
    }

    /// Follow the current patch (its notes file), loading the global notes the first time.
    fn cal_sync(&mut self) {
        if !self.cal.loaded {
            self.cal.notes = load_notes(notes_path());
            self.cal.loaded = true;
        }
        let d = &self.docs[self.cur];
        let f = (!d.untitled).then(|| patch_notes_path(&d.path));
        if f != self.cal.pfile {
            self.cal.pnotes = load_notes(f.clone());
            self.cal.pfile = f;
        }
        if self.cal.pfile.is_none() {
            self.cal.patch_scope = false;
        }
    }

    /// The notes being edited.
    fn cal_cur(&mut self) -> &mut BTreeMap<String, String> {
        if self.cal.patch_scope {
            &mut self.cal.pnotes
        } else {
            &mut self.cal.notes
        }
    }

    fn cal_save(&self) {
        if self.cal.patch_scope {
            save_notes(&self.cal.pnotes, self.cal.pfile.clone());
        } else {
            save_notes(&self.cal.notes, notes_path());
        }
    }

    pub(super) fn cal_toggle(&mut self) {
        if self.cal.open {
            self.cal.open = false;
        } else {
            self.cal_sync();
            let t = now();
            self.cal.year = t.year;
            self.cal.month = t.month;
            self.cal.sel = (t.year, t.month, t.day);
            self.cal.open = true;
        }
        self.dirty = true;
    }

    fn cal_step(&mut self, dm: i32) {
        let m = self.cal.year * 12 + self.cal.month as i32 - 1 + dm;
        self.cal.year = m.div_euclid(12);
        self.cal.month = m.rem_euclid(12) as u32 + 1;
    }

    pub(super) fn draw_cal(&mut self) {
        if !self.cal.open {
            return;
        }
        let t = now();
        let (y, mo) = (self.cal.year, self.cal.month);
        let w = 7 * CELL_W + 16;
        let y0 = self.top() + 2;
        // the note fills the window's height below the month
        let fixed = 8 + LH + 10 + LH + 8 + LH + 4 + 6 * CELL_H + 8 + LH + 4 + 8;
        let room = self.fb.h - 6 - y0 - fixed;
        let note_rows = ((room - 12) / LH).max(NOTE_ROWS);
        let note_h = note_rows * LH + 12;
        let h = fixed + note_h;
        let x = (self.fb.w - w - 4).max(4);
        self.cal.rect = (x, y0, w, h);
        self.fb.fill(x, y0, w, h, rgb(14, 14, 14));
        self.fb.rect(x, y0, w, h, BAR_LINE, 1);
        // header: < Month Year >
        self.cal_sync();
        let mut yy = y0 + 8;
        // GLOBAL / PATCH tabs
        let pname = self.cal.pfile.as_ref().map(|_| self.doc_name(self.cur)).unwrap_or_else(|| "PATCH (save it first)".into());
        let pname = if self.cal.pfile.is_some() { format!("PATCH {}", pname) } else { pname };
        let tw0 = (w - 24) / 3;
        let tabs = [(x + 8, yy - 2, tw0, LH + 4), (x + 8 + tw0 + 8, yy - 2, w - 24 - tw0, LH + 4)];
        self.cal.tabs = tabs;
        for (k, (r, label)) in [(tabs[0], "GLOBAL".to_string()), (tabs[1], pname)].into_iter().enumerate() {
            let on = (k == 1) == self.cal.patch_scope;
            let dis = k == 1 && self.cal.pfile.is_none();
            if on {
                self.fb.fill(r.0, r.1, r.2, r.3, SEL);
            } else {
                self.fb.rect(r.0, r.1, r.2, r.3, BAR_LINE, 1);
            }
            let maxc = ((r.2 - 8) / CW).max(1) as usize;
            let mut l: String = label.chars().take(maxc).collect();
            if label.chars().count() > maxc {
                l.pop();
                l.push('…');
            }
            let lw = l.chars().count() as i32 * CW;
            self.font.text(&mut self.fb, r.0 + (r.2 - lw) / 2, r.1 + 2, &l, if on { BADGE_TEXT } else if dis { BAR_LINE } else { DIM }, 1);
        }
        yy += LH + 10;
        let title = format!("{} {}", MONTHS[(mo - 1) as usize], y);
        let tw = title.chars().count() as i32 * CW;
        self.font.text(&mut self.fb, x + (w - tw) / 2, yy, &title, FG, 1);
        self.cal.prev = (x + 6, yy - 2, 3 * CW, LH + 4);
        self.cal.next = (x + w - 6 - 3 * CW, yy - 2, 3 * CW, LH + 4);
        self.font.text(&mut self.fb, x + 6 + CW, yy, "<", SEL, 1);
        self.font.text(&mut self.fb, x + w - 6 - 2 * CW, yy, ">", SEL, 1);
        yy += LH + 8;
        // weekday names, Monday first
        for k in 0..7 {
            let d = DAYS[(k + 1) % 7];
            self.font.text(&mut self.fb, x + 8 + k as i32 * CELL_W + (CELL_W - 3 * CW) / 2, yy, d, DIM, 1);
        }
        yy += LH + 4;
        let first = (weekday(y, mo, 1) + 6) % 7; // Monday = 0
        let n = days_in_month(y, mo);
        self.cal.hits.clear();
        for d in 1..=n {
            let cell = first + d - 1;
            let (cx, cy) = (x + 8 + (cell % 7) as i32 * CELL_W, yy + (cell / 7) as i32 * CELL_H);
            let today = (y, mo, d) == (t.year, t.month, t.day);
            let sel = (y, mo, d) == self.cal.sel;
            if sel {
                self.fb.fill(cx + 1, cy, CELL_W - 2, CELL_H - 2, SEL);
            } else if today {
                self.fb.rect(cx + 1, cy, CELL_W - 2, CELL_H - 2, FG, 1);
            }
            let s = format!("{:>2}", d);
            self.font.text(&mut self.fb, cx + (CELL_W - 2 * CW) / 2, cy + 2, &s, if sel { BADGE_TEXT } else { FG }, 1);
            let kd = key(y, mo, d);
            let g = self.cal.notes.get(&kd).is_some_and(|v| !v.trim().is_empty());
            let pn = self.cal.pnotes.get(&kd).is_some_and(|v| !v.trim().is_empty());
            let mc = if sel { BADGE_TEXT } else { ON };
            if g {
                // global note: a dot
                self.fb.fill(cx + CELL_W / 2 - 5, cy + CELL_H - 5, 3, 2, mc);
            }
            if pn {
                // patch note: a bar
                self.fb.fill(cx + CELL_W / 2 + 1, cy + CELL_H - 5, 6, 2, if sel { BADGE_TEXT } else { SEL });
            }
            self.cal.hits.push(((cx, cy, CELL_W, CELL_H), d));
        }
        yy += 6 * CELL_H + 8;
        // the picked day's note
        let (sy, sm, sd) = self.cal.sel;
        // (the GLOBAL / PATCH tabs say whose note it is; the list buttons share this row)
        let label = format!("{} {} {} {}", DAYS[weekday(sy, sm, sd) as usize], sd, &MONTHS[(sm - 1) as usize][..3], sy);
        self.font.text(&mut self.fb, x + 8, yy, &label, DIM, 1);
        // list makers: a todo item, a bullet
        let bw = 9 * CW;
        let tb = (x + w - 8 - 2 * bw - 6, yy - 2, bw, LH + 4);
        let bb = (x + w - 8 - bw, yy - 2, bw, LH + 4);
        self.cal.todo_btn = tb;
        self.cal.bullet_btn = bb;
        for (k, (r, l)) in [(tb, "  todo"), (bb, "• bullet")].into_iter().enumerate() {
            let on = Self::in_rect(self.mouse, r);
            if on {
                self.fb.fill(r.0, r.1, r.2, r.3, SEL);
            } else {
                self.fb.rect(r.0, r.1, r.2, r.3, BAR_LINE, 1);
            }
            let col = if on { BADGE_TEXT } else { DIM };
            let lw = l.chars().count() as i32 * CW;
            let lx = r.0 + (r.2 - lw) / 2;
            self.font.text(&mut self.fb, lx, r.1 + 2, l, col, 1);
            if k == 0 {
                // a drawn tick box (not every font has the glyph)
                let s = LH - 8;
                self.fb.rect(lx, r.1 + 2 + (LH - s) / 2, s, s, col, 1);
            }
        }
        yy += LH + 6;
        self.fb.rect(x + 8, yy, w - 16, note_h, BAR_LINE, 1);
        let text = self.cal_cur().get(&key(sy, sm, sd)).cloned().unwrap_or_default();
        let cols = ((w - 28) / CW).max(4) as usize;
        // wrap to the box: (source line, marker on this row, indent, text)
        let mut rows_v: Vec<(usize, Option<&'static str>, usize, String)> = vec![];
        for (li, para) in text.split('\n').enumerate() {
            let (mark, body) = match list_item(para) {
                Some((m, r)) => (Some(m), r),
                None => (None, para),
            };
            let indent = if mark.is_some() { 3 } else { 0 };
            let ch: Vec<char> = body.chars().collect();
            let width = cols.saturating_sub(indent).max(1);
            if ch.is_empty() {
                rows_v.push((li, mark, indent, String::new()));
            }
            for (k, c) in ch.chunks(width).enumerate() {
                rows_v.push((li, if k == 0 { mark } else { None }, indent, c.iter().collect()));
            }
        }
        let rows = note_rows as usize;
        // show the end (where typing goes) when it's longer than the box
        let skip = rows_v.len().saturating_sub(rows);
        self.cal.checks.clear();
        for (k, (li, mark, indent, l)) in rows_v.iter().skip(skip).enumerate() {
            let ry = yy + 6 + k as i32 * LH;
            let tx = x + 14 + *indent as i32 * CW;
            let done = text.split('\n').nth(*li).is_some_and(|p| p.starts_with("[x] "));
            match mark {
                Some("[ ] ") | Some("[x] ") => {
                    let s = LH - 6;
                    let (bx, by) = (x + 14, ry + 3);
                    self.fb.rect(bx, by, s, s, if done { DIM } else { FG }, 1);
                    if done {
                        self.fb.line(bx as f32 + 2.0, by as f32 + s as f32 / 2.0, bx as f32 + s as f32 / 2.5, by as f32 + s as f32 - 2.0, DIM, 1.5);
                        self.fb.line(bx as f32 + s as f32 / 2.5, by as f32 + s as f32 - 2.0, bx as f32 + s as f32 - 2.0, by as f32 + 2.0, DIM, 1.5);
                    }
                    self.cal.checks.push(((bx - 2, by - 2, s + 4, s + 4), *li));
                }
                Some(_) => self.font.text(&mut self.fb, x + 14 + CW / 2, ry, "•", FG, 1),
                None => {}
            }
            self.font.text(&mut self.fb, tx, ry, l, if done { DIM } else { FG }, 1);
        }
        if text.is_empty() {
            self.font.text(&mut self.fb, x + 14, yy + 6, "type a note for this day", DIM, 1);
        }
        // cursor after the last character
        if let Some((_, _, indent, last)) = rows_v.last() {
            let row = (rows_v.len() - 1 - skip) as i32;
            let cx = x + 14 + (*indent + if text.is_empty() { 0 } else { last.chars().count() }) as i32 * CW;
            self.fb.fill(cx, yy + 6 + row * LH + 1, 2, LH - 2, SEL);
        }
    }

    /// Start a list item (todo or bullet) on a new line of the picked day's note.
    fn cal_list(&mut self, mark: &str) {
        let (y, m, d) = self.cal.sel;
        let t = self.cal_cur().entry(key(y, m, d)).or_default();
        let line_start = t.rsplit('\n').next().unwrap_or("");
        if list_item(line_start).is_some_and(|(_, r)| r.is_empty()) {
            // an empty item: change its kind
            let cut = t.len() - line_start.len();
            t.truncate(cut);
        } else if !t.is_empty() {
            t.push('\n');
        }
        t.push_str(mark);
        self.cal_save();
    }

    /// A click while the calendar is open.  true if it was taken (inside, or a click
    /// outside that closed it).
    pub(super) fn cal_click(&mut self, m: (i32, i32)) -> bool {
        if !self.cal.open {
            return false;
        }
        if !Self::in_rect(m, self.cal.rect) {
            self.cal.open = false;
            self.dirty = true;
            // a click on the date / time itself is what closed it: don't reopen it
            return self.on_info(m);
        }
        if Self::in_rect(m, self.cal.tabs[0]) {
            self.cal.patch_scope = false;
        } else if Self::in_rect(m, self.cal.tabs[1]) {
            if self.cal.pfile.is_some() {
                self.cal.patch_scope = true;
            }
        } else if Self::in_rect(m, self.cal.prev) {
            self.cal_step(-1);
        } else if Self::in_rect(m, self.cal.next) {
            self.cal_step(1);
        } else if let Some(&(_, d)) = self.cal.hits.iter().find(|(r, _)| Self::in_rect(m, *r)) {
            self.cal.sel = (self.cal.year, self.cal.month, d);
        } else if Self::in_rect(m, self.cal.todo_btn) {
            self.cal_list("[ ] ");
        } else if Self::in_rect(m, self.cal.bullet_btn) {
            self.cal_list("- ");
        } else if let Some(&(_, li)) = self.cal.checks.iter().find(|(r, _)| Self::in_rect(m, *r)) {
            // tick / untick a todo
            let (y, mo, d) = self.cal.sel;
            if let Some(t) = self.cal_cur().get_mut(&key(y, mo, d)) {
                let lines: Vec<String> = t
                    .split('\n')
                    .enumerate()
                    .map(|(k, l)| {
                        if k != li {
                            l.to_string()
                        } else if let Some(r) = l.strip_prefix("[ ] ") {
                            format!("[x] {}", r)
                        } else if let Some(r) = l.strip_prefix("[x] ") {
                            format!("[ ] {}", r)
                        } else {
                            l.to_string()
                        }
                    })
                    .collect();
                *t = lines.join("\n");
            }
            self.cal_save();
        }
        self.dirty = true;
        true
    }

    pub(super) fn cal_wheel(&mut self, dy: i32) {
        self.cal_step(dy.signum());
        self.dirty = true;
    }

    pub(super) fn cal_text(&mut self, s: &str) -> bool {
        if !self.cal.open {
            return false;
        }
        let (y, m, d) = self.cal.sel;
        let t = self.cal_cur().entry(key(y, m, d)).or_default();
        t.push_str(s);
        // "[]" typed at the start of a line becomes a tick box
        let line = t.rsplit('\n').next().unwrap_or("").to_string();
        if let Some(rest) = line.strip_prefix("[]") {
            let cut = t.len() - line.len();
            t.truncate(cut);
            t.push_str("[ ] ");
            t.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        }
        self.cal_save();
        self.dirty = true;
        true
    }

    pub(super) fn cal_key(&mut self, k: Keycode, ctrl: bool) -> bool {
        if !self.cal.open {
            return false;
        }
        let (y, m, d) = self.cal.sel;
        let k_ = key(y, m, d);
        match k {
            Keycode::Escape => self.cal.open = false,
            Keycode::Tab => {
                if self.cal.pfile.is_some() {
                    self.cal.patch_scope = !self.cal.patch_scope;
                }
            }
            Keycode::Return | Keycode::KpEnter => {
                let t = self.cal_cur().entry(k_).or_default();
                let last = t.rsplit('\n').next().unwrap_or("").to_string();
                match list_item(&last) {
                    // Return on an empty item ends the list
                    Some((_, r)) if r.is_empty() => {
                        let cut = t.len() - last.len();
                        t.truncate(cut);
                    }
                    // the next item of the same kind (a new todo starts unticked)
                    Some((mk, _)) => {
                        t.push('\n');
                        t.push_str(if mk == "- " { "- " } else { "[ ] " });
                    }
                    None => t.push('\n'),
                }
                self.cal_save();
            }
            Keycode::Backspace => {
                if let Some(t) = self.cal_cur().get_mut(&k_) {
                    if ctrl {
                        // a word
                        let trimmed = t.trim_end_matches(|c: char| !c.is_whitespace()).len();
                        let keep = if trimmed == t.len() { t.trim_end().len() } else { trimmed };
                        t.truncate(keep);
                    } else {
                        t.pop();
                    }
                }
                self.cal_save();
            }
            // move the picked day
            Keycode::Left | Keycode::Right | Keycode::Up | Keycode::Down if ctrl || self.cal_cur().get(&k_).map_or(true, |t| t.is_empty()) => {
                let dd = match k {
                    Keycode::Left => -1,
                    Keycode::Right => 1,
                    Keycode::Up => -7,
                    _ => 7,
                };
                let z = days_from_civil(y, m, d) + dd;
                let (ny, nm, nd) = civil_from_days(z);
                self.cal.sel = (ny, nm, nd);
                self.cal.year = ny;
                self.cal.month = nm;
            }
            Keycode::PageUp => self.cal_step(-1),
            Keycode::PageDown => self.cal_step(1),
            // other Ctrl shortcuts stay with the editor
            _ if ctrl => return false,
            _ => {}
        }
        self.dirty = true;
        true
    }

    /// Is window point `m` on the date / time in the top bar?
    pub(super) fn on_info(&self, m: (i32, i32)) -> bool {
        let Some((a, b)) = self.info_x else { return false };
        let a = a + if self.battery.is_some() { BAT_W + 4 + 4 * CW + BAR_GAP } else { 0 };
        m.1 < self.bar_h() && m.0 >= a && m.0 < b
    }

    /// Is window point `m` on the battery?
    pub(super) fn on_battery(&self, m: (i32, i32)) -> bool {
        let Some((a, _)) = self.info_x else { return false };
        self.battery.is_some() && m.1 < self.bar_h() && m.0 >= a && m.0 < a + BAT_W + 4 + 4 * CW
    }
}

pub(super) const BAT_W: i32 = 22;

fn fmt_mins(m: u32) -> String {
    if m >= 60 {
        format!("{} h {:02} min", m / 60, m % 60)
    } else {
        format!("{} min", m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(days_from_civil(2026, 12, 5)), (2026, 12, 5));
        assert_eq!(weekday(2026, 12, 5), 6); // a Saturday
        assert_eq!(weekday(2000, 1, 1), 6);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 28) + 1), (2024, 2, 29));
    }
}
