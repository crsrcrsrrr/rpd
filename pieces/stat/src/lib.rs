//! [stat]: live data into the patch.  The first source is the stock market: a symbol's price,
//! its change, and its price over a day, five days, a month or a year -- as numbers to play
//! with (more sources, e.g. the weather, are to come as further first arguments).
//!
//! `[stat stock AAPL]` (or just `[stat AAPL]`): Yahoo Finance's public chart data (delayed a
//! little, no account or key; the request carries only the symbol), fetched by the system's
//! `curl` on a thread of its own so the audio never waits.  Any symbol Yahoo knows: shares
//! (AAPL), indices (^GSPC), currencies (EURUSD=X), crypto (BTC-USD), futures (GC=F).
//!
//! - outlet 0: the price, each time it is fetched; outlet 1: its change since the last
//!   close, in %; outlet 2: `play`'s points: `price position volume` (position 0..1 between
//!   the series' lowest and highest; volume 0..1 of its largest); outlet 3: bang when new
//!   data came in
//! - messages: `bang` (fetch now), `symbol X`, `range 1d|5d|1mo|1y` (the series: by the
//!   minute, 5 minutes, hour, day), `interval s` (fetch every s seconds, 60 at first, 15 at
//!   least; 0: only on bang), `play [points a second]` (step through the series: 20 a second
//!   at first), `stop`, `print` (the numbers to the console)
//!
//! The box shows the symbol, its price and change, the series (the dotted line: the last
//! close) and where `play` is; the ranges are tabs along the bottom.  Click the chart to
//! fetch now.  It fetches only in the editor's running rpd (not -batch / -check runs) unless
//! sent `bang`.

use rpd_piece::{Atom, Event, EventKind, NewCtx, Out, Piece, Shape, View, ICON};
use std::sync::mpsc;

/// The series' spans and, for each, how far apart its points are (Yahoo's range / interval).
pub const RANGES: &[(&str, &str)] = &[("1d", "1m"), ("5d", "5m"), ("1mo", "60m"), ("1y", "1d")];

/// A symbol's data.
#[derive(Clone, Debug, Default)]
pub struct Series {
    pub symbol: String,
    pub name: String,
    pub currency: String,
    pub price: f64,
    pub prev_close: f64,
    pub change_pct: f64,
    /// the last trade, as the exchange's local time of day (seconds)
    pub time_of_day: i64,
    pub close: Vec<f64>,
    pub volume: Vec<f64>,
}

/// Read Yahoo's chart JSON.
pub fn parse_yahoo(text: &str) -> Result<Series, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("bad reply ({e})"))?;
    let chart = &v["chart"];
    if let Some(e) = chart["error"]["description"].as_str() {
        return Err(e.to_string());
    }
    let r = &chart["result"][0];
    let m = &r["meta"];
    let price = m["regularMarketPrice"].as_f64().ok_or("no price in the reply (is the symbol right?)")?;
    let prev = m["chartPreviousClose"].as_f64().or(m["previousClose"].as_f64()).unwrap_or(price);
    let q = &r["indicators"]["quote"][0];
    let nums = |k: &str| -> Vec<Option<f64>> { q[k].as_array().map(|a| a.iter().map(|x| x.as_f64()).collect()).unwrap_or_default() };
    let (close, volume) = (nums("close"), nums("volume"));
    // a minute without trades is a gap (null): the price stays as it was
    let mut c = Vec::with_capacity(close.len());
    let mut vol = Vec::with_capacity(close.len());
    let mut last = None;
    for (i, x) in close.iter().enumerate() {
        if let Some(x) = x {
            last = Some(*x);
        }
        if let Some(l) = last {
            c.push(l);
            vol.push(volume.get(i).copied().flatten().unwrap_or(0.0));
        }
    }
    let t = m["regularMarketTime"].as_i64().unwrap_or(0) + m["gmtoffset"].as_i64().unwrap_or(0);
    Ok(Series {
        symbol: m["symbol"].as_str().unwrap_or("").to_string(),
        name: m["shortName"].as_str().or(m["longName"].as_str()).unwrap_or("").to_string(),
        currency: m["currency"].as_str().unwrap_or("").to_string(),
        price,
        prev_close: prev,
        change_pct: if prev != 0.0 { (price / prev - 1.0) * 100.0 } else { 0.0 },
        time_of_day: t.rem_euclid(86400),
        close: c,
        volume: vol,
    })
}

/// The URL for `symbol` over range `k` of [`RANGES`].
pub fn url(symbol: &str, k: usize) -> String {
    let (range, interval) = RANGES[k.min(RANGES.len() - 1)];
    let sym: String = symbol
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://query1.finance.yahoo.com/v8/finance/chart/{sym}?range={range}&interval={interval}")
}

/// Fetch and read (blocking: run it on a thread).  A generic client name: nothing about the
/// user goes out, only the symbol in the URL.
pub fn fetch(symbol: &str, k: usize) -> Result<Series, String> {
    let out = std::process::Command::new("curl")
        .args(["-s", "-m", "20", "-A", "Mozilla/5.0 (rpd)", &url(symbol, k)])
        .output()
        .map_err(|e| format!("can't run curl ({e})"))?;
    if !out.status.success() {
        return Err(format!("no connection (curl {})", out.status.code().unwrap_or(-1)));
    }
    parse_yahoo(&String::from_utf8_lossy(&out.stdout))
}

// ---------------------------------------------------------------- the box

fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 6, 4, 6, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 6, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 2, 2, 2],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        '.' => [0, 0, 0, 0, 2],
        '-' => [0, 0, 7, 0, 0],
        '+' => [0, 2, 7, 2, 0],
        '%' => [5, 1, 2, 4, 5],
        ':' => [0, 2, 0, 2, 0],
        '=' => [0, 7, 0, 7, 0],
        '^' => [2, 5, 0, 0, 0],
        '/' => [1, 1, 2, 4, 4],
        _ => [0; 5],
    }
}

fn tw(t: &str, sc: usize) -> usize {
    (t.chars().count() * 4).saturating_sub(1) * sc
}

/// A price, short and exact enough: 345.87, 0.0123, 98765
fn price(v: f64) -> String {
    let a = v.abs();
    if a >= 10000.0 {
        format!("{v:.0}")
    } else if a >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.4}")
    }
}

const BW: u32 = 240;
const BH: u32 = 150;

pub struct Stat {
    symbol: String,
    range: usize,
    /// seconds between fetches (0: only on bang)
    interval: f64,
    data: Option<Series>,
    /// a fetch in flight
    rx: Option<mpsc::Receiver<Result<Series, String>>>,
    error: Option<String>,
    /// logical time (s) and when the last fetch started
    t: f64,
    last: f64,
    sr: f64,
    /// the editor's rpd (may fetch by itself)
    live: bool,
    /// play: the next point, the part of a point gone by, points a second
    play: Option<(usize, f64, f64)>,
    // ---- the view
    vp: Option<(u32, u32)>,
    px: Vec<u32>,
    pw: usize,
    ph: usize,
    serial: u64,
    dirty: bool,
    tabs: Vec<(usize, usize)>,
    rows: [(usize, usize); 3],
}

impl Stat {
    fn start_fetch(&mut self) {
        if self.rx.is_some() || self.symbol.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let (sym, k) = (self.symbol.clone(), self.range);
        std::thread::spawn(move || {
            let _ = tx.send(fetch(&sym, k));
        });
        self.rx = Some(rx);
        self.last = self.t;
        self.dirty = true;
    }

    fn rect(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, col: u32, fill: bool) {
        let (w, h) = (self.pw, self.ph);
        for y in y0.min(h)..y1.min(h) {
            for x in x0.min(w)..x1.min(w) {
                if fill || y == y0 || y == y1 - 1 || x == x0 || x == x1 - 1 {
                    self.px[y * w + x] = col;
                }
            }
        }
    }

    fn text(&mut self, x: usize, y: usize, sc: usize, t: &str, col: u32) {
        let w = self.pw;
        for (j, ch) in t.chars().enumerate() {
            for (r, bits) in glyph(ch).iter().enumerate() {
                for q in 0..3 {
                    if bits >> (2 - q) & 1 == 1 {
                        for a in 0..sc {
                            for b in 0..sc {
                                let (xx, yy) = (x + (j * 4 + q) * sc + b, y + r * sc + a);
                                if xx < w && yy < self.ph {
                                    self.px[yy * w + xx] = col;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32), col: u32) {
        let n = ((b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil() as usize).clamp(1, 2000);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            if x >= 0.0 && y >= 0.0 && (x as usize) < self.pw && (y as usize) < self.ph {
                self.px[y as usize * self.pw + x as usize] = col;
            }
        }
    }

    fn render(&mut self) {
        let (w, h) = match self.vp {
            Some((w, h)) => (w.max(100) as usize, h.max(70) as usize),
            None => (BW as usize, BH as usize),
        };
        (self.pw, self.ph) = (w, h);
        self.px.clear();
        self.px.resize(w * h, 0);
        let sc = (h / 120).max(1);
        let big = sc * 2;
        let top = 5 * big + 10;
        let bot = 5 * sc + 8;
        self.rows = [(0, top), (top, h - bot), (h - bot, h)];
        // the symbol, the price, the change
        let sym = self.symbol.to_uppercase();
        self.text(4, 5, big, &sym, 0xffffff);
        let mut x = 4 + tw(&sym, big) + 3 * big;
        if let Some(d) = &self.data {
            let p = price(d.price);
            let ch = format!("{}{:.2}%", if d.change_pct >= 0.0 { "+" } else { "" }, d.change_pct);
            let up = d.change_pct >= 0.0;
            self.text(x, 5, big, &p, 0xd8d8d8);
            x += tw(&p, big) + 3 * big;
            self.text(x, 5 + 5 * big - 5 * sc, sc, &ch, if up { 0xffffff } else { 0x9a9a9a });
            // and the arrow: up or down
            let ax = x + tw(&ch, sc) + 2 * sc;
            for r in 0..3 * sc {
                let (y, half) = if up { (5 + 5 * big - 3 * sc + r, r / 2) } else { (5 + 5 * big - 5 * sc + r, (3 * sc - 1 - r) / 2) };
                for c in 0..=2 * half {
                    let xx = ax + 3 * sc / 2 - half + c;
                    if xx < w && y < h {
                        self.px[y * w + xx] = if up { 0xffffff } else { 0x9a9a9a };
                    }
                }
            }
        }
        // the series
        let (y0, y1) = self.rows[1];
        let (x0, x1) = (4usize, w - 4);
        let series = self.data.as_ref().map(|d| (d.close.clone(), d.prev_close));
        if let Some((c, prev)) = series.filter(|(c, _)| c.len() >= 2) {
            let mut lo = c.iter().cloned().fold(f64::MAX, f64::min);
            let mut hi = c.iter().cloned().fold(f64::MIN, f64::max);
            if self.range == 0 {
                lo = lo.min(prev);
                hi = hi.max(prev);
            }
            let span = (hi - lo).max(1e-9);
            let (py0, py1) = (y0 as f64 + 4.0, y1 as f64 - 4.0);
            let fy = |v: f64| (py1 - (v - lo) / span * (py1 - py0)) as f32;
            let fx = |i: usize| (x0 as f64 + i as f64 / (c.len() - 1) as f64 * (x1 - x0) as f64) as f32;
            // the last close, dotted (one day's range)
            if self.range == 0 {
                let y = fy(prev) as usize;
                for xx in (x0..x1).step_by(4) {
                    self.rect(xx, y, xx + 1, y + 1, 0x5a5a5a, true);
                }
            }
            for i in 1..c.len() {
                self.line((fx(i - 1), fy(c[i - 1])), (fx(i), fy(c[i])), 0xd8d8d8);
            }
            // lowest and highest
            let (l, hstr) = (price(lo), price(hi));
            self.text(x1 - tw(&hstr, sc), y0 + 1, sc, &hstr, 0x6a6a6a);
            self.text(x1 - tw(&l, sc), y1 - 5 * sc - 1, sc, &l, 0x6a6a6a);
            if let Some((next, ..)) = self.play {
                let i = next.saturating_sub(1).min(c.len() - 1);
                let xx = fx(i) as usize;
                self.rect(xx, y0, xx + 1, y1, 0x8a8a8a, true);
                let yy = fy(c[i]) as usize;
                self.rect(xx.saturating_sub(sc + 1), yy.saturating_sub(sc + 1), xx + sc + 2, yy + sc + 2, 0xffffff, true);
            }
        }
        // the ranges, and how it is going
        self.tabs.clear();
        let (ry0, ry1) = self.rows[2];
        let ty = ry0 + (ry1 - ry0 - 5 * sc) / 2;
        let mut x = 4;
        for (k, (name, _)) in RANGES.iter().enumerate() {
            let t = name.to_uppercase();
            let wt = tw(&t, sc);
            if k == self.range {
                self.rect(x - 2, ry0 + 1, x + wt + 2, ry1 - 1, 0xd8d8d8, true);
            }
            self.text(x, ty, sc, &t, if k == self.range { 0 } else { 0x9a9a9a });
            self.tabs.push((x - 2, x + wt + 2));
            x += wt + 6 * sc;
        }
        let status = if self.rx.is_some() {
            "LOADING".to_string()
        } else if let Some(e) = &self.error {
            e.to_uppercase().chars().take(40).collect()
        } else if let Some(d) = &self.data {
            let t = d.time_of_day;
            format!("{} {:02}:{:02}", d.currency, t / 3600, t / 60 % 60)
        } else {
            String::new()
        };
        let sw = tw(&status, sc);
        let sx = w.saturating_sub(sw + 4).max(x);
        self.text(sx, ty, sc, &status, if self.error.is_some() { 0xffffff } else { 0x6a6a6a });
        self.rect(0, 0, w, h, 0x5a5a5a, false);
        self.serial += 1;
        self.dirty = false;
    }
}

impl Piece for Stat {
    const NAME: &'static str = "stat";
    const CATEGORY: &'static str = "etc";
    const ABOUT: &'static str = "live data into the patch: stock prices (any Yahoo Finance symbol), their change and their day / year as numbers";

    /// a price line going up, its last close dotted
    fn icon() -> Option<Vec<u32>> {
        let n = ICON;
        let mut v = vec![0u32; n * n];
        let pts = [(1, 24), (6, 20), (10, 23), (15, 14), (19, 17), (24, 8), (30, 4)];
        for w in pts.windows(2) {
            let ((xa, ya), (xb, yb)) = (w[0], w[1]);
            for x in xa..=xb {
                let y = ya as f32 + (yb - ya) as f32 * (x - xa) as f32 / (xb - xa) as f32;
                for d in 0..2 {
                    let yy = (y as usize + d).min(n - 1);
                    v[yy * n + x] = 0xffffff;
                }
            }
        }
        for x in (0..n).step_by(3) {
            v[18 * n + x] = 0x707070;
        }
        Some(v)
    }

    fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut s = Stat {
            symbol: String::new(),
            range: 0,
            interval: 60.0,
            data: None,
            rx: None,
            error: None,
            t: 0.0,
            last: f64::NEG_INFINITY,
            sr: if cx.sr > 0.0 { cx.sr } else { 48000.0 },
            live: cx.live,
            play: None,
            vp: None,
            px: Vec::new(),
            pw: 0,
            ph: 0,
            serial: 0,
            dirty: true,
            tabs: Vec::new(),
            rows: [(0, 0); 3],
        };
        let mut rest = args;
        // the source: only the stock market so far
        if let Some(Atom::S(src)) = rest.first() {
            if src == "stock" {
                rest = &rest[1..];
            }
        }
        match rest.first() {
            Some(Atom::S(sym)) => s.symbol = sym.clone(),
            Some(Atom::F(_)) => return Err("stat: [stat stock SYMBOL], e.g. [stat stock AAPL]".into()),
            None => s.symbol = "AAPL".into(),
        }
        if !s.live {
            // -batch / -check: nothing goes out unless asked (bang)
            s.interval = 0.0;
        }
        Ok(s)
    }

    fn shape(&self) -> Shape {
        Shape { inlets: 1, outlets: 4, tick: 1, ..Default::default() }
    }

    fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
        let f0 = args.first().and_then(|a| a.f());
        match sel {
            "bang" | "fetch" => self.start_fetch(),
            "symbol" | "stock" => match args.first() {
                Some(Atom::S(s)) => {
                    self.symbol = s.clone();
                    self.data = None;
                    self.error = None;
                    self.play = None;
                    self.rx = None;
                    self.start_fetch();
                }
                _ => o.error("stat: symbol needs a name (AAPL, ^GSPC, EURUSD=X, BTC-USD ...)"),
            },
            "range" => {
                let k = match args.first() {
                    Some(Atom::S(s)) => RANGES.iter().position(|(r, _)| r == s),
                    Some(Atom::F(f)) => Some(*f as usize).filter(|k| *k < RANGES.len()),
                    None => None,
                };
                match k {
                    Some(k) => {
                        self.range = k;
                        self.play = None;
                        self.rx = None;
                        self.start_fetch();
                    }
                    None => o.error("stat: range 1d, 5d, 1mo or 1y"),
                }
            }
            "interval" => match f0 {
                Some(v) if v <= 0.0 => self.interval = 0.0,
                Some(v) => self.interval = (v as f64).max(15.0),
                None => o.error("stat: interval needs seconds (0: only on bang)"),
            },
            "play" => {
                let rate = f0.map_or(20.0, |v| v.clamp(0.1, 1000.0)) as f64;
                // (a whole point due: the first goes out at once)
                self.play = Some((0, 1.0, rate));
                self.dirty = true;
            }
            "stop" => {
                self.play = None;
                self.dirty = true;
            }
            "print" => match &self.data {
                Some(d) => o.post(&format!(
                    "stat: {} ({}) {} {} ({:+.2}% from {}), {} points over {}",
                    d.symbol,
                    d.name,
                    price(d.price),
                    d.currency,
                    d.change_pct,
                    price(d.prev_close),
                    d.close.len(),
                    RANGES[self.range].0
                )),
                None => o.post(&format!("stat: {} -- no data yet{}", self.symbol, self.error.as_ref().map_or(String::new(), |e| format!(" ({e})")))),
            },
            _ => o.error(&format!("stat: no method for '{sel}' (bang, symbol, range, interval, play, stop, print)")),
        }
    }

    fn tick(&mut self, o: &mut Out) {
        let dt = 64.0 / self.sr;
        self.t += dt;
        // a fetch came back
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(Ok(d)) => {
                    self.rx = None;
                    self.error = None;
                    let (p, c) = (d.price as f32, d.change_pct as f32);
                    self.data = Some(d);
                    self.dirty = true;
                    o.float(1, c);
                    o.float(0, p);
                    o.send(3, "bang", &[]);
                }
                Ok(Err(e)) => {
                    self.rx = None;
                    o.error(&format!("stat: {}: {e}", self.symbol));
                    self.error = Some(e);
                    self.dirty = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        // time for the next one
        if self.interval > 0.0 && self.rx.is_none() && self.t - self.last >= self.interval {
            self.start_fetch();
        }
        // play: the series' points one after another (the first at once)
        if let (Some((i, acc, rate)), Some(d)) = (self.play, &self.data) {
            let n = d.close.len();
            let (mut i, mut acc) = (i, acc + rate * dt);
            let lo = d.close.iter().cloned().fold(f64::MAX, f64::min);
            let hi = d.close.iter().cloned().fold(f64::MIN, f64::max);
            let vmax = d.volume.iter().cloned().fold(0.0, f64::max).max(1e-9);
            let mut out = Vec::new();
            while acc >= 1.0 && i < n {
                acc -= 1.0;
                let at = ((d.close[i] - lo) / (hi - lo).max(1e-12)) as f32;
                let vol = (d.volume.get(i).copied().unwrap_or(0.0) / vmax) as f32;
                out.push([Atom::F(d.close[i] as f32), Atom::F(at), Atom::F(vol)]);
                i += 1;
            }
            if !out.is_empty() {
                self.dirty = true;
            }
            self.play = if i < n { Some((i, acc, rate)) } else { None };
            for a in out {
                o.list(2, &a);
            }
        }
    }

    fn dsp(&mut self, sr: f64, _n: usize) {
        if sr > 0.0 {
            self.sr = sr;
        }
    }

    fn view(&mut self) -> Option<View<'_>> {
        if self.dirty || self.px.is_empty() {
            self.render();
        }
        Some(View { w: self.pw as u32, h: self.ph as u32, px: &self.px, serial: self.serial, bw: BW, bh: BH })
    }

    fn event(&mut self, ev: &Event) {
        match ev.kind {
            EventKind::Down if ev.button == 1 => {
                let y = ev.y as usize;
                if y >= self.rows[2].0 {
                    if let Some(k) = self.tabs.iter().position(|&(a, b)| ev.x >= a as f32 && ev.x < b as f32) {
                        self.range = k;
                        self.play = None;
                        self.rx = None;
                        self.start_fetch();
                    }
                } else {
                    self.start_fetch();
                }
                self.dirty = true;
            }
            EventKind::Viewport => {
                self.vp = (ev.x > 0.0 && ev.y > 0.0).then_some((ev.x as u32, ev.y as u32));
                self.dirty = true;
            }
            _ => {}
        }
    }
}

#[cfg(not(feature = "model-only"))]
rpd_piece::export!(Stat);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_reply() {
        let t = r#"{"chart":{"result":[{"meta":{"currency":"USD","symbol":"AAPL","shortName":"Apple Inc.","regularMarketPrice":345.87,"chartPreviousClose":346.85,"regularMarketTime":1796418001,"gmtoffset":-18000},"timestamp":[1,2,3],"indicators":{"quote":[{"close":[345.0,null,346.0],"volume":[10,null,30]}]}}],"error":null}}"#;
        let s = parse_yahoo(t).unwrap();
        assert_eq!(s.symbol, "AAPL");
        assert_eq!(s.close, vec![345.0, 345.0, 346.0]);
        assert_eq!(s.volume, vec![10.0, 0.0, 30.0]);
        assert!((s.change_pct - (345.87 / 346.85 - 1.0) * 100.0).abs() < 1e-9);
    }

    #[test]
    fn reads_an_error() {
        let t = r#"{"chart":{"result":null,"error":{"code":"Not Found","description":"No data found, symbol may be delisted"}}}"#;
        assert!(parse_yahoo(t).unwrap_err().contains("delisted"));
    }

    #[test]
    fn escapes_symbols() {
        assert!(url("^GSPC", 0).contains("/%5EGSPC?range=1d&interval=1m"));
        assert!(url("EURUSD=X", 3).contains("/EURUSD%3DX?range=1y&interval=1d"));
    }
}
