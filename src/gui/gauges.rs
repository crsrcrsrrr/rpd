//! CPU and memory gauges in the top bar: this process's CPU use (100% = one core) and
//! resident memory, read from /proc twice a second.

use super::*;

const PERIOD: Duration = Duration::from_millis(500);
/// Linux defaults (sysconf _SC_CLK_TCK and page size); /proc reports in these units
const CLK_TCK: f64 = 100.0;
const PAGE: u64 = 4096;
/// room the gauges take in the top bar
pub const GAUGES_W: i32 = 212;

#[derive(Default)]
pub struct Gauges {
    last: Option<(Instant, u64)>,
    /// percent of one core
    pub cpu: f32,
    /// resident bytes
    pub mem: u64,
    pub cores: usize,
}

fn cpu_ticks() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/stat").ok()?;
    // fields after the ")" that ends the command name; utime and stime are fields 14 and 15
    let rest = &s[s.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?)
}

fn rss() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/statm").ok()?;
    Some(s.split_whitespace().nth(1)?.parse::<u64>().ok()? * PAGE)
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
        }
        let Some(ticks) = cpu_ticks() else { return false };
        let (old_cpu, old_mem) = (self.cpu, self.mem);
        if let Some((t, t0)) = self.last {
            let secs = (now - t).as_secs_f64();
            self.cpu = ((ticks.saturating_sub(t0)) as f64 / CLK_TCK / secs * 100.0) as f32;
        }
        self.last = Some((now, ticks));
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

impl Gui {
    /// Two small gauges at x: CPU (green, amber past 50%, red past 80% of one core) and memory
    /// (scaled to 1 GB, the bar wraps past it).
    pub(super) fn draw_gauges(&mut self, x: i32) {
        let ty = (BAR_H - LH) / 2;
        let cpu = self.gauges.cpu;
        let mem = self.gauges.mem;
        let bar = |g: &mut Gui, x: i32, frac: f32, col: Color| {
            let (bw, bh) = (36, BAR_H - 12);
            g.fb.rect(x, 6, bw, bh, BAR_LINE, 1);
            let fw = ((bw - 2) as f32 * frac.clamp(0.0, 1.0)).round() as i32;
            g.fb.fill(x + 1, 7, fw, bh - 2, col);
        };
        let ccol = if cpu > 80.0 { rgb(255, 255, 255) } else if cpu > 50.0 { rgb(200, 200, 200) } else { rgb(150, 150, 150) };
        self.font.text(&mut self.fb, x, ty, "CPU", DIM, 1);
        bar(self, x + 3 * CW + 4, cpu / 100.0, ccol);
        self.font.text(&mut self.fb, x + 3 * CW + 44, ty, &format!("{:>3.0}%", cpu.min(999.0)), DIM, 1);
        let mx = x + 3 * CW + 44 + 4 * CW + 10;
        let gb = (1u64 << 30) as f32;
        self.font.text(&mut self.fb, mx, ty, "MEM", DIM, 1);
        bar(self, mx + 3 * CW + 4, (mem as f32 % gb) / gb, SEL);
        self.font.text(&mut self.fb, mx + 3 * CW + 44, ty, &fmt_mem(mem), DIM, 1);
    }
}
