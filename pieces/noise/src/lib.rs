//! Ten kinds of noise, one signal object each (no view: plain boxes, like Pd's `[noise~]`).
//!
//! - colours, by how their power falls or rises with frequency: `[noise.white~]` (flat; the
//!   same numbers as Pd's `[noise~]`, -1 .. 1), `[noise.pink~]` (-3 dB an octave: equal power
//!   in each octave), `[noise.brown~]` (-6 dB an octave: a random walk, held near 0),
//!   `[noise.blue~]` (+3 dB an octave), `[noise.violet~]` (+6 dB an octave), `[noise.grey~]`
//!   (about an inverse A-weighting: heard about as loud at every frequency; lows capped)
//! - sparse: `[noise.velvet~ density]` (one +1 or -1 impulse at a random place in each of
//!   `density` slots a second: smooth-sounding, for reverbs and decorrelation),
//!   `[noise.dust~ density]` (impulses 0 .. 1 at random times, `density` a second on average)
//! - clocked: `[noise.lfsr~ freq]` (a 15-bit shift register clocked `freq` times a second,
//!   +-0.5: the noise of old sound chips; `short 1` makes the 93-step metallic loop),
//!   `[noise.step~ freq]` (a new random value -1 .. 1 `freq` times a second, held)
//!
//! The colours are scaled to about 0.2 RMS (peaks near 1; the rare higher peak is clipped to -1 .. 1).
//! Every object takes `seed n` (start the sequence from n: two boxes with one seed give the
//! same noise); the sparse and clocked ones take their rate as a float on the left inlet.

use rpd_piece::{Atom, NewCtx, Out, Piece, Shape};
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicI32, Ordering};

/// The kinds, in order (the class is `noise.<name>~`).
pub const KINDS: &[&str] = &["white", "pink", "brown", "blue", "violet", "grey", "velvet", "dust", "lfsr", "step"];

/// a kind with a rate: its default (a second) and what the rate is called in messages
fn rate_of(kind: usize) -> Option<(f32, &'static str)> {
    match kind {
        6 => Some((2000.0, "density")),
        7 => Some((50.0, "density")),
        8 => Some((4000.0, "freq")),
        9 => Some((10.0, "freq")),
        _ => None,
    }
}

/// the colours' level (RMS)
const RMS: f32 = 0.2;
/// measured RMS before scaling (tests/levels prints them): pink (Kellet's filter on -1..1),
/// blue (pink's difference), grey (the shelves on -1..1, at 48k)
const PINK_RMS: f32 = 1.7884;
const BLUE_RMS: f32 = 1.0473;
const GREY_RMS: f32 = 1.1672;

/// Pd's `[noise~]` seeds each box differently: 307 * 1319, * 1319 again ...
static INIT: AtomicI32 = AtomicI32::new(307);

fn next_seed() -> i32 {
    let mut v = INIT.load(Ordering::Relaxed);
    loop {
        let n = v.wrapping_mul(1319);
        match INIT.compare_exchange_weak(v, n, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return n,
            Err(o) => v = o,
        }
    }
}

/// A biquad (direct form 1), coefficients normalised by a0.
#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    x: [f32; 2],
    y: [f32; 2],
}

impl Biquad {
    /// RBJ cookbook shelf (`high` false: low shelf) or peak, `db` gain at `f` Hz.
    fn rbj(kind: u8, f: f32, db: f32, q: f32, sr: f32) -> Biquad {
        let a = 10f32.powf(db / 40.0);
        let w = TAU * (f / sr).min(0.49);
        let (c, s) = (w.cos(), w.sin());
        let al = s / (2.0 * q);
        let r = 2.0 * a.sqrt() * al;
        let (b, aa) = match kind {
            // low shelf
            0 => (
                [a * ((a + 1.0) - (a - 1.0) * c + r), 2.0 * a * ((a - 1.0) - (a + 1.0) * c), a * ((a + 1.0) - (a - 1.0) * c - r)],
                [(a + 1.0) + (a - 1.0) * c + r, -2.0 * ((a - 1.0) + (a + 1.0) * c), (a + 1.0) + (a - 1.0) * c - r],
            ),
            // high shelf
            1 => (
                [a * ((a + 1.0) + (a - 1.0) * c + r), -2.0 * a * ((a - 1.0) + (a + 1.0) * c), a * ((a + 1.0) + (a - 1.0) * c - r)],
                [(a + 1.0) - (a - 1.0) * c + r, 2.0 * ((a - 1.0) - (a + 1.0) * c), (a + 1.0) - (a - 1.0) * c - r],
            ),
            // peak
            _ => ([1.0 + al * a, -2.0 * c, 1.0 - al * a], [1.0 + al / a, -2.0 * c, 1.0 - al / a]),
        };
        Biquad { b: [b[0] / aa[0], b[1] / aa[0], b[2] / aa[0]], a: [aa[1] / aa[0], aa[2] / aa[0]], ..Default::default() }
    }
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1] - self.a[0] * self.y[0] - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
    /// gain (dB) at `f` Hz
    #[allow(dead_code)]
    fn db(&self, f: f32, sr: f32) -> f32 {
        let w = TAU * f / sr;
        let z = |k: f32| (( -k * w).cos(), (-k * w).sin());
        let (z1, z2) = (z(1.0), z(2.0));
        let num = (self.b[0] + self.b[1] * z1.0 + self.b[2] * z2.0, self.b[1] * z1.1 + self.b[2] * z2.1);
        let den = (1.0 + self.a[0] * z1.0 + self.a[1] * z2.0, self.a[0] * z1.1 + self.a[1] * z2.1);
        10.0 * ((num.0 * num.0 + num.1 * num.1) / (den.0 * den.0 + den.1 * den.1)).log10()
    }
}

/// grey's filter: lows up (inverse A-weighting rises steeply below 500 Hz; capped at +24 dB),
/// a dip where the ear is most sensitive (2 .. 5 kHz), the top up a little
fn grey_filters(sr: f32) -> [Biquad; 3] {
    [Biquad::rbj(0, 180.0, 24.0, 0.6, sr), Biquad::rbj(2, 3000.0, -3.0, 0.8, sr), Biquad::rbj(1, 12000.0, 8.0, 0.7, sr)]
}

/// One noise generator: what a box runs (and the tests use).
#[derive(Clone)]
pub struct Gen {
    pub kind: usize,
    /// Pd's generator state
    val: i32,
    sr: f32,
    /// density or freq (a second), for the kinds that have one
    pub rate: f32,
    /// lfsr: the 93-step loop
    pub short: bool,
    /// pink: Kellet's filter
    b: [f32; 7],
    /// the sample before (blue, violet), brown's walk, step's held value
    last: f32,
    /// brown's leak, per sample
    leak: f32,
    grey: [Biquad; 3],
    /// velvet: place in the slot (samples) and where its impulse goes; lfsr / step: phase 0..1
    t: f32,
    at: f32,
    fired: bool,
    reg: u16,
}

impl Gen {
    pub fn new(kind: usize, sr: f32) -> Gen {
        let mut g = Gen {
            kind,
            val: next_seed(),
            sr: 48000.0,
            rate: rate_of(kind).map_or(0.0, |r| r.0),
            short: false,
            b: [0.0; 7],
            last: 0.0,
            leak: 0.0,
            grey: [Biquad::default(); 3],
            t: 0.0,
            at: 0.0,
            fired: true,
            reg: 1,
        };
        g.set_sr(sr);
        g
    }
    pub fn set_sr(&mut self, sr: f32) {
        self.sr = if sr > 0.0 { sr } else { 48000.0 };
        // brown: a random walk leaking back to 0 below about 5 Hz
        self.leak = (-TAU * 5.0 / self.sr).exp();
        self.grey = grey_filters(self.sr);
    }
    /// Start again from seed `s` (the filters too: one seed, one sound).
    pub fn seed(&mut self, s: i32) {
        let (k, sr, rate, short) = (self.kind, self.sr, self.rate, self.short);
        *self = Gen::new(k, sr);
        self.val = s;
        self.rate = rate;
        self.short = short;
    }
    pub fn set_rate(&mut self, r: f32) {
        self.rate = if r.is_finite() { r.clamp(0.0, self.sr) } else { 0.0 };
    }
    /// Pd's `[noise~]`: -1 .. 1
    fn white(&mut self) -> f32 {
        let o = ((self.val & 0x7fffffff) - 0x40000000) as f32 * (1.0 / 0x40000000 as f32);
        self.val = self.val.wrapping_mul(435898247).wrapping_add(382842987);
        o
    }
    /// 0 .. 1
    fn uni(&mut self) -> f32 {
        self.white() * 0.5 + 0.5
    }
    /// Kellet's pink filter (unscaled)
    fn pink_raw(&mut self) -> f32 {
        let w = self.white();
        let b = &mut self.b;
        b[0] = 0.99886 * b[0] + w * 0.0555179;
        b[1] = 0.99332 * b[1] + w * 0.0750759;
        b[2] = 0.96900 * b[2] + w * 0.1538520;
        b[3] = 0.86650 * b[3] + w * 0.3104856;
        b[4] = 0.55000 * b[4] + w * 0.5329522;
        b[5] = -0.7616 * b[5] - w * 0.0168980;
        let p = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + w * 0.5362;
        b[6] = w * 0.115926;
        p
    }
    /// One sample.
    pub fn tick(&mut self) -> f32 {
        let o = self.raw();
        if (1..=5).contains(&self.kind) {
            o.clamp(-1.0, 1.0)
        } else {
            o
        }
    }
    fn raw(&mut self) -> f32 {
        match self.kind {
            0 => self.white(),
            1 => self.pink_raw() * (RMS / PINK_RMS),
            2 => {
                // AR(1) on white (variance 1/3): RMS = g / sqrt(3 (1 - a^2))
                let a = self.leak;
                let g = RMS * (3.0 * (1.0 - a * a)).sqrt();
                let w = self.white();
                self.last = (self.last * a + w * g).clamp(-1.0, 1.0);
                self.last
            }
            3 => {
                let p = self.pink_raw();
                let o = (p - self.last) * (RMS / BLUE_RMS);
                self.last = p;
                o
            }
            4 => {
                // the difference of white: variance 2/3
                let w = self.white();
                let o = (w - self.last) * (RMS / (2.0f32 / 3.0).sqrt());
                self.last = w;
                o
            }
            5 => {
                let mut x = self.white();
                for f in self.grey.iter_mut() {
                    x = f.run(x);
                }
                x * (RMS / GREY_RMS)
            }
            6 => {
                // one impulse in each slot of sr / density samples
                if self.rate <= 0.0 {
                    return 0.0;
                }
                let slot = self.sr / self.rate;
                let mut o = 0.0;
                if self.t >= slot || self.t == 0.0 && self.fired {
                    self.t = if self.t >= slot { self.t - slot } else { 0.0 };
                    self.at = self.uni() * slot;
                    self.fired = false;
                }
                if !self.fired && self.t + 1.0 > self.at {
                    o = if self.white() < 0.0 { -1.0 } else { 1.0 };
                    self.fired = true;
                }
                self.t += 1.0;
                o
            }
            7 => {
                let p = self.uni();
                if p * self.sr < self.rate {
                    self.uni()
                } else {
                    0.0
                }
            }
            8 => {
                self.t += self.rate / self.sr;
                while self.t >= 1.0 {
                    self.t -= 1.0;
                    let r = self.reg;
                    let fb = (r ^ (r >> if self.short { 6 } else { 1 })) & 1;
                    self.reg = (r >> 1) | (fb << 14);
                }
                if self.reg & 1 == 0 {
                    0.5
                } else {
                    -0.5
                }
            }
            _ => {
                self.t += self.rate / self.sr;
                if self.t >= 1.0 || self.fired {
                    self.t = self.t.fract();
                    self.fired = false;
                    self.last = self.white();
                }
                self.last
            }
        }
    }
}

// ---------------------------------------------------------------- the boxes

/// What every class does; `K` is its kind.
pub struct NoiseBox<const K: usize> {
    g: Gen,
}

impl<const K: usize> NoiseBox<K> {
    fn make(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
        let mut g = Gen::new(K, cx.sr as f32);
        match (rate_of(K), args) {
            (_, []) => {}
            (Some(_), [Atom::F(r)]) => g.set_rate(*r),
            (Some((_, what)), _) => return Err(format!("argument: {what}")),
            (None, _) => return Err("takes no arguments".into()),
        }
        Ok(NoiseBox { g })
    }
    fn message(&mut self, sel: &str, args: &[Atom], o: &mut Out) {
        let name = KINDS[K];
        let f0 = args.first().and_then(|a| a.f());
        let rate = rate_of(K);
        match (sel, f0) {
            ("seed", Some(s)) => self.g.seed(s as i32),
            ("float", Some(v)) if rate.is_some() => self.g.set_rate(v),
            (s, Some(v)) if rate.is_some_and(|r| r.1 == s) => self.g.set_rate(v),
            ("short", Some(v)) if K == 8 => self.g.short = v != 0.0,
            _ => {
                let more = match (K, rate) {
                    (8, _) => ", float, freq, short",
                    (_, Some((_, "density"))) => ", float, density",
                    (_, Some(_)) => ", float, freq",
                    _ => "",
                };
                o.error(&format!("noise.{name}~: no method for '{sel}' (seed{more})"))
            }
        }
    }
}

macro_rules! class {
    ($t:ident, $k:expr, $name:expr, $about:expr) => {
        pub type $t = NoiseBox<$k>;
        impl Piece for NoiseBox<$k> {
            const NAME: &'static str = $name;
            const CATEGORY: &'static str = "audio";
            const ABOUT: &'static str = $about;
            fn new(args: &[Atom], cx: &NewCtx) -> Result<Self, String> {
                Self::make(args, cx)
            }
            fn shape(&self) -> Shape {
                Shape { inlets: 1, outlets: 1, sig_in: 0, sig_out: 1, tick: 0 }
            }
            fn msg(&mut self, _inlet: usize, sel: &str, args: &[Atom], o: &mut Out) {
                self.message(sel, args, o)
            }
            fn dsp(&mut self, sr: f64, _n: usize) {
                if sr > 0.0 && sr as f32 != self.g.sr {
                    self.g.set_sr(sr as f32);
                }
            }
            fn perform(&mut self, _ins: &[f32], outs: &mut [f32], n: usize, _o: &mut Out) {
                for s in outs[..n].iter_mut() {
                    *s = self.g.tick();
                }
            }
        }
    };
}

class!(White, 0, "noise.white~", "white noise: flat, -1 .. 1 (Pd's noise~ numbers), seed");
class!(Pink, 1, "noise.pink~", "pink noise: -3 dB an octave, equal power per octave");
class!(Brown, 2, "noise.brown~", "brown (red) noise: -6 dB an octave, a random walk");
class!(Blue, 3, "noise.blue~", "blue noise: +3 dB an octave");
class!(Violet, 4, "noise.violet~", "violet noise: +6 dB an octave");
class!(Grey, 5, "noise.grey~", "grey noise: about an inverse A-weighting, equally loud to the ear");
class!(Velvet, 6, "noise.velvet~", "velvet noise: one +-1 impulse per slot, density slots a second");
class!(Dust, 7, "noise.dust~", "dust: random impulses 0 .. 1, density a second on average");
class!(Lfsr, 8, "noise.lfsr~", "shift-register noise of old sound chips, clocked at freq; short 1: metallic loop");
class!(Step, 9, "noise.step~", "stepped random: a new value -1 .. 1 freq times a second, held");

// the library entry (left out when used as a Rust library, `model-only`)
#[cfg(not(feature = "model-only"))]
rpd_piece::export!(White, Pink, Brown, Blue, Violet, Grey, Velvet, Dust, Lfsr, Step);

#[cfg(test)]
mod tests {
    use super::*;

    fn run(g: &mut Gen, n: usize) -> Vec<f32> {
        (0..n).map(|_| g.tick()).collect()
    }
    fn rms(v: &[f32]) -> f32 {
        (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt()
    }
    /// power (dB) in octave bands around `f`, by a 1-pole bandpass pair (rough but enough
    /// to see the slope)
    fn band_db(v: &[f32], f: f32, sr: f32) -> f32 {
        let mut bq = Biquad::default();
        // bandpass, Q ~ 1.4 (an octave)
        let w = TAU * f / sr;
        let al = w.sin() / (2.0 * 1.41);
        let a0 = 1.0 + al;
        bq.b = [al / a0, 0.0, -al / a0];
        bq.a = [-2.0 * w.cos() / a0, (1.0 - al) / a0];
        let y: Vec<f32> = v.iter().map(|x| bq.run(*x)).collect();
        20.0 * rms(&y[4800..]).log10()
    }

    #[test]
    fn white_is_pd() {
        // Pd: the first box gets 307 * 1319
        let mut g = Gen::new(0, 48000.0);
        g.val = 307 * 1319;
        let v = (307 * 1319 & 0x7fffffff) - 0x40000000;
        assert_eq!(g.tick(), v as f32 / 0x40000000 as f32);
    }

    #[test]
    fn levels() {
        let sr = 48000.0;
        let mut raw = Gen::new(1, sr);
        let p: Vec<f32> = (0..480000).map(|_| raw.pink_raw()).collect();
        let d: Vec<f32> = p.windows(2).map(|w| w[1] - w[0]).collect();
        let mut gf = grey_filters(sr);
        let mut w = Gen::new(0, sr);
        let gr: Vec<f32> = (0..480000).map(|_| gf.iter_mut().fold(w.white(), |x, f| f.run(x))).collect();
        println!("raw rms: pink {:.4} blue {:.4} grey {:.4}", rms(&p), rms(&d), rms(&gr[4800..]));
        let fs = [50.0, 100.0, 200.0, 400.0, 800.0, 1600.0, 3200.0, 6400.0, 12800.0];
        for k in 0..KINDS.len() {
            let mut g = Gen::new(k, sr);
            let v = run(&mut g, 480000);
            let peak = v.iter().fold(0f32, |m, x| m.max(x.abs()));
            let bands: Vec<String> = fs.iter().map(|f| format!("{:6.1}", band_db(&v, *f, sr))).collect();
            println!("{:7} rms {:.3} peak {:.3} | {}", KINDS[k], rms(&v), peak, bands.join(" "));
            assert!(v.iter().all(|x| x.is_finite() && x.abs() <= 1.0), "{} out of range", KINDS[k]);
            if (1..=5).contains(&k) {
                assert!((rms(&v) - RMS).abs() < 0.02, "{} rms {}", KINDS[k], rms(&v));
            }
        }
        let g = grey_filters(sr);
        let a = |f: f32| g.iter().map(|b| b.db(f, sr)).sum::<f32>();
        println!("grey curve: {}", [20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0].iter().map(|f| format!("{f}:{:.1}", a(*f) - a(1000.0))).collect::<Vec<_>>().join(" "));
    }

    #[test]
    fn rates() {
        let sr = 48000.0;
        let count = |k: usize, r: f32| {
            let mut g = Gen::new(k, sr);
            g.set_rate(r);
            run(&mut g, 480000).iter().filter(|x| **x != 0.0).count()
        };
        // velvet: exactly density a second; dust: about
        assert_eq!(count(6, 2000.0), 20000);
        let d = count(7, 50.0);
        assert!((400..600).contains(&d), "dust {d}");
        // step: freq changes a second
        let mut g = Gen::new(9, sr);
        g.fired = true;
        g.set_rate(10.0);
        let v = run(&mut g, 480000);
        let ch = v.windows(2).filter(|w| w[0] != w[1]).count();
        assert!((99..=100).contains(&ch), "step {ch}");
        // lfsr: long loop 32767 clocks, short 93
        for (short, len) in [(false, 32767), (true, 93)] {
            let mut g = Gen::new(8, sr);
            g.short = short;
            g.set_rate(sr);
            let v = run(&mut g, 70000);
            let p = (1..40000).find(|p| (0..2000).all(|i| v[1000 + i] == v[1000 + i + p])).unwrap_or(0);
            assert_eq!(p, len, "lfsr short {short}");
        }
    }

    #[test]
    fn seeded() {
        let mut a = Gen::new(1, 48000.0);
        let mut b = Gen::new(1, 48000.0);
        assert_ne!(run(&mut a, 64), run(&mut b, 64));
        a.seed(42);
        b.seed(42);
        assert_eq!(run(&mut a, 1000), run(&mut b, 1000));
    }
}
