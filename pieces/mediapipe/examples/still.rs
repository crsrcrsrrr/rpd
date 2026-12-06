//! Track a still image (any format ffmpeg reads) and print what was found:
//!   RPD_MEDIAPIPE=<folder with libmediapipe and models> cargo run --release -p mptrack --example still -- <image> [mediapipe|vision] [cpu]
use mptrack::{cam, mp, track};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let src = cam::Source::File(a[1].clone());
    let c = cam::open(&src, 640).expect("ffmpeg");
    let f = c.frames.recv().unwrap();
    let mut want = track::Want::default();
    want.vision = a.get(2).map(|s| s == "vision").unwrap_or(cfg!(target_os = "macos"));
    want.gpu = a.get(3).map(|s| s != "cpu").unwrap_or(true);
    let mut m = mp::Mp::new();
    #[cfg(target_os = "macos")]
    let mut v = mptrack::vision::Vision::new();
    let rounds: i64 = std::env::var("ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    let only = std::env::var("ONLY").unwrap_or_default();
    for round in 0..rounds {
        let t = std::time::Instant::now();
        let mut r = track::Results::default();
        let mut errs = vec![];
        #[cfg(target_os = "macos")]
        if want.vision && only != "mp" {
            if let Err(e) = v.track(&f.rgb, f.w, f.h, &want, &mut r) { errs.push(e); }
        }
        if only != "vision" { m.track(&f.rgb, f.w, f.h, round * 33, &want, want.vision, &mut r, &mut errs); }
        if round % 100 != 0 && round != rounds - 1 { continue; }
        println!("round {} {}x{} {:.1} ms; errors {:?}; on cpu {:?}", round, f.w, f.h, t.elapsed().as_secs_f32() * 1000.0, errs, m.on_cpu);
        if round == rounds - 1 {
            for h in &r.hands { println!("hand right={} score={:.2} wrist={:?} index tip={:?}", h.right, h.score, h.pts[0], h.pts[8]); }
            for p in &r.poses { println!("pose nose={:?} lsh={:?} rsh={:?}", p.pts[0], p.pts[11], p.pts[12]); }
            for fc in &r.faces { println!("face {} points, first {:?}", fc.pts.len(), fc.pts[0]); }
            for b in &r.blends { let mut v: Vec<(usize, f32)> = b.iter().cloned().enumerate().collect(); v.sort_by(|x, y| y.1.total_cmp(&x.1)); println!("blend top {:?}", v.iter().take(3).map(|(i, s)| (track::BLENDSHAPES[*i], *s)).collect::<Vec<_>>()); }
            for g in &r.gestures { println!("gesture {} {:.2} right={} at {:?}", g.name, g.score, g.right, g.at); }
        }
    }
    if let Ok(h) = std::env::var("HOLD") { std::thread::sleep(std::time::Duration::from_secs(h.parse().unwrap_or(30))); }
}
