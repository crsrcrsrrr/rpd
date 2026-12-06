//! CPU and memory readouts in the top bar, as plain percentages: this process's CPU use
//! (100% = one core) and resident memory as a share of the machine's RAM, read twice a
//! second (Linux: /proc; macOS: getrusage, proc_pidinfo and hw.memsize); then the engine's
//! sample rate.

use super::*;

const PERIOD: Duration = Duration::from_millis(500);
/// Linux defaults (sysconf _SC_CLK_TCK and page size); /proc reports in these units
#[cfg(not(target_os = "macos"))]
const CLK_TCK: f64 = 100.0;
#[cfg(not(target_os = "macos"))]
const PAGE: u64 = 4096;
/// room the gauges take in the top bar
/// the output VU's bar width
const VU_W: i32 = 90;
/// output channel counts the VU's label steps through on a click
pub const VU_CHANNELS: [usize; 5] = [2, 4, 8, 16, 32];

#[derive(Default)]
pub struct Gauges {
    /// when the last sample was taken, and the process's CPU seconds then
    last: Option<(Instant, f64)>,
    /// percent of one core
    pub cpu: f32,
    /// resident bytes
    pub mem: u64,
    pub cores: usize,
    /// the machine's RAM in bytes (0: unknown)
    pub total: u64,
}

#[cfg(not(target_os = "macos"))]
fn mem_total() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    let l = s.lines().find(|l| l.starts_with("MemTotal:"))?;
    Some(l.split_whitespace().nth(1)?.parse::<u64>().ok()? * 1024)
}

/// CPU time used by this process (user + system), in seconds
#[cfg(not(target_os = "macos"))]
fn cpu_secs() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/stat").ok()?;
    // fields after the ")" that ends the command name; utime and stime are fields 14 and 15
    let rest = &s[s.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    Some((f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?) as f64 / CLK_TCK)
}

#[cfg(not(target_os = "macos"))]
fn rss() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/statm").ok()?;
    Some(s.split_whitespace().nth(1)?.parse::<u64>().ok()? * PAGE)
}

#[cfg(target_os = "macos")]
fn mem_total() -> Option<u64> {
    let mut v: u64 = 0;
    let mut n = std::mem::size_of::<u64>();
    // SAFETY: hw.memsize is a u64; v and n are valid for the call
    let r = unsafe { libc::sysctlbyname(c"hw.memsize".as_ptr(), (&raw mut v).cast(), &mut n, std::ptr::null_mut(), 0) };
    (r == 0 && v > 0).then_some(v)
}

/// CPU time used by this process (user + system), in seconds.  getrusage, not
/// proc_pidinfo's times, which are in Mach ticks on Apple Silicon.
#[cfg(target_os = "macos")]
fn cpu_secs() -> Option<f64> {
    // SAFETY: getrusage fills the struct it is given
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) } != 0 {
        return None;
    }
    let t = |tv: libc::timeval| tv.tv_sec as f64 + tv.tv_usec as f64 / 1e6;
    Some(t(ru.ru_utime) + t(ru.ru_stime))
}

/// Resident memory in bytes (what Activity Monitor's "Real Memory" shows)
#[cfg(target_os = "macos")]
fn rss() -> Option<u64> {
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: proc_pidinfo writes at most `size` bytes into the struct
    let mut ti: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let n = unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, (&raw mut ti).cast(), size) };
    (n == size).then_some(ti.pti_resident_size)
}

impl Gauges {
    /// Take a new sample if it's time.  true if the shown values changed.
    pub fn update(&mut self) -> bool {
        let now = Instant::now();
        if let Some((t, _)) = self.last {
            if now - t < PERIOD {
                return false;
            }
        }
        if self.cores == 0 {
            self.cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
            self.total = mem_total().unwrap_or(0);
        }
        let Some(used) = cpu_secs() else { return false };
        let (old_cpu, old_mem) = (self.cpu, self.mem);
        if let Some((t, u0)) = self.last {
            let secs = (now - t).as_secs_f64();
            self.cpu = ((used - u0).max(0.0) / secs * 100.0) as f32;
        }
        self.last = Some((now, used));
        self.mem = rss().unwrap_or(0);
        (self.cpu.round() as i32 != old_cpu.round() as i32) || self.mem / (1 << 20) != old_mem / (1 << 20)
    }
}

pub fn fmt_mem(b: u64) -> String {
    let mb = b as f64 / (1u64 << 20) as f64;
    if mb >= 1024.0 {
        format!("{:.1}G", mb / 1024.0)
    } else {
        format!("{:.0}M", mb)
    }
}

/// A whole percentage, two digits ("07%"); "!!!" from 100% up.
fn pct(p: f64) -> String {
    let p = p.max(0.0).round();
    if p >= 100.0 { "!!!".into() } else { format!("{:02.0}%", p) }
}

impl Gui {
    /// At x: "CPU 12% MEM 1%  48k", then the output VU, a bar per channel
    /// (in columns of up to 16 rows when there are many), and its channel count.
    fn gauge_texts(&self, e: &Engine) -> (String, String, String, String) {
        let mem = match self.gauges.total {
            0 => fmt_mem(self.gauges.mem),
            t => pct(self.gauges.mem as f64 * 100.0 / t as f64),
        };
        (pct(self.gauges.cpu as f64), mem, khz(e.w.sr), format!("{}ch", e.w.nout))
    }

    /// The gauges' width as drawn now (they sit flush against the buttons on the right).
    pub(super) fn gauges_w(&self, e: &Engine) -> i32 {
        let (cpu, mem, rate, ch) = self.gauge_texts(e);
        let n = |s: &String| s.chars().count() as i32;
        (4 + n(&cpu) + 1 + 4 + n(&mem) + 1 + n(&rate) + 1) * CW + super::DSP_W + 8 + VU_W + 6 + n(&ch) * CW
    }

    pub(super) fn draw_gauges(&mut self, x: i32, e: &Engine) {
        let ty = (BAR_H - LH) / 2;
        let (cpu, mem, rate, _) = self.gauge_texts(e);
        let mut cx = x;
        // "CPU 4% MEM 1% 48k", a space apart; where each ends is kept for the hints
        let mut ends = [0; 3];
        for (k, (label, v)) in [("CPU", cpu), ("MEM", mem)].into_iter().enumerate() {
            self.font.text(&mut self.fb, cx, ty, label, DIM, 1);
            // full (100% or more) in red
            self.font.text(&mut self.fb, cx + 4 * CW, ty, &v, if v == "!!!" { BROKEN } else { FG }, 1);
            cx += (4 + v.chars().count() as i32 + 1) * CW;
            ends[k] = cx;
        }
        self.font.text(&mut self.fb, cx, ty, &rate, FG, 1);
        cx += (rate.len() as i32 + 1) * CW;
        ends[2] = cx;
        self.gauge_ends = ends;
        // DSP on / off, left of the meter
        self.draw_dsp(cx, e);
        cx += super::DSP_W + 8;
        let (top, h) = (4, BAR_H - 9);
        self.fb.fill(cx, top, VU_W, h, rgb(10, 10, 10));
        let peaks = &e.w.out_peak;
        let n = peaks.len().max(1);
        let rows = n.min(16);
        let cols = n.div_ceil(16);
        let cw = (VU_W - (cols as i32 - 1) * 2) / cols as i32;
        for (c, &p) in peaks.iter().enumerate() {
            let (col, row) = (c / rows, c % rows);
            let y0 = top + row as i32 * h / rows as i32;
            let y1 = top + (row as i32 + 1) * h / rows as i32;
            let rh = (y1 - y0 - if rows <= 8 { 1 } else { 0 }).max(1);
            // -60 .. 0 dB across the bar
            let db = 20.0 * p.max(1e-6).log10();
            let f = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
            let lw = (f * cw as f32).round() as i32;
            let shade = if p >= 1.0 { FG } else if db > -6.0 { ON } else { SEL };
            self.fb.fill(cx + col as i32 * (cw + 2), y0, lw, rh, shade);
        }
        self.fb.rect(cx - 1, top - 1, VU_W + 2, h + 2, BAR_LINE, 1);
        let label = format!("{}ch", e.w.nout);
        let lx = cx + VU_W + 6;
        let hot = self.mouse.1 < self.bar_h() && self.mouse.0 >= cx && self.mouse.0 < lx + label.len() as i32 * CW;
        self.font.text(&mut self.fb, lx, ty, &label, if hot { FG } else { DIM }, 1);
        self.vu_x = Some((cx, lx + label.len() as i32 * CW));
    }

    /// The VU was clicked: the next output channel count (2, 4, 8, 16, 32), applied now and
    /// saved as the default.
    pub(super) fn vu_click(&mut self, e: &Engine) {
        let cur = e.w.nout;
        let next = VU_CHANNELS.iter().copied().find(|&c| c > cur).unwrap_or(VU_CHANNELS[0]);
        let mut now = self.io_request.clone().unwrap_or_else(|| self.io_settings.clone());
        now.nout = next;
        self.io_request = Some(now);
        let mut saved = crate::io::IoSettings::load().unwrap_or_else(|| self.io_settings.clone());
        saved.nout = next;
        match saved.save() {
            Ok(_) => self.toasts.push((format!("output channels: {} (saved)", next), Instant::now(), None)),
            Err(x) => self.toasts.push((x, Instant::now(), None)),
        }
    }
}

#[test]
fn pct_two_digits() {
    assert_eq!(pct(0.2), "00%");
    assert_eq!(pct(6.4), "06%");
    assert_eq!(pct(42.0), "42%");
    assert_eq!(pct(99.6), "!!!");
    assert_eq!(pct(250.0), "!!!");
}

/// A sample rate in the top bar: 48000 -> "48k", 44100 -> "44.1k".
fn khz(sr: f64) -> String {
    let k = format!("{:.3}", sr.round() / 1000.0);
    format!("{}k", k.trim_end_matches('0').trim_end_matches('.'))
}

#[test]
fn process_readings() {
    // a busy loop shows up as CPU time; memory is above a megabyte and below the machine's RAM
    let c0 = cpu_secs().expect("cpu time");
    let t = Instant::now();
    let mut x = 0u64;
    while t.elapsed() < Duration::from_millis(200) {
        x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(7));
    }
    let used = cpu_secs().unwrap() - c0;
    assert!(used > 0.1 && used < 1.0, "cpu {used}");
    let m = rss().expect("rss");
    let total = mem_total().expect("ram");
    assert!(m > 1 << 20 && m < total, "rss {m} total {total}");
}
