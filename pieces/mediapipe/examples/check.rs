//! Run the tasks on still images (decoded by ffmpeg) and print JSON, to compare with
//! MediaPipe's own results (tools/ref.py): `cargo run --release --example check -- a.jpg ...`
use mediapipe::geom::Image;
use mediapipe::tasks::*;
use std::process::Command;

fn load(p: &str) -> Image {
    let probe = Command::new("ffprobe").args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0", p]).output().unwrap();
    let s = String::from_utf8_lossy(&probe.stdout);
    let mut it = s.trim().split(',').map(|x| x.parse::<usize>().unwrap());
    let (w, h) = (it.next().unwrap(), it.next().unwrap());
    let o = Command::new("ffmpeg").args(["-v", "error", "-i", p, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]).output().unwrap();
    Image { w, h, px: o.stdout }
}

fn pts(v: &[P3]) -> String {
    format!("[{}]", v.iter().map(|p| format!("[{},{},{}]", p[0], p[1], p[2])).collect::<Vec<_>>().join(","))
}

fn main() {
    let mut hands = Hands::new(true).unwrap();
    let mut pose = Pose::new().unwrap();
    let mut face = Face::new(true).unwrap();
    hands.max = 2;
    let mut out = vec![];
    for p in std::env::args().skip(1) {
        let img = load(&p);
        let t = std::time::Instant::now();
        let h = hands.run(&img, false).unwrap();
        let th = t.elapsed();
        let b = pose.run(&img, false).unwrap();
        let f = face.run(&img, false).unwrap();
        eprintln!("{p}: hands {} ({th:?}) pose {} face {}", h.len(), b.len(), f.len());
        let hs: Vec<String> = h.iter().map(|x| format!("{{\"hand\":\"{}\",\"score\":{},\"lm\":{},\"world\":{},\"gesture\":\"{}\",\"gscore\":{}}}",
            x.side, x.side_score, pts(&x.lm), pts(&x.world), x.gesture.map_or("", |g| GESTURES[g.0]), x.gesture.map_or(0.0, |g| g.1))).collect();
        let bs: Vec<String> = b.iter().map(|x| format!("[{}]", (0..33).map(|k| format!("[{},{},{},{},{}]", x.lm[k][0], x.lm[k][1], x.lm[k][2], x.vis[k], x.pres[k])).collect::<Vec<_>>().join(","))).collect();
        let fs: Vec<String> = f.iter().map(|x| pts(&x.lm)).collect();
        let bl: Vec<String> = f.iter().map(|x| format!("[{}]", x.blend.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(","))).collect();
        let name = p.rsplit('/').next().unwrap();
        out.push(format!("\"{name}\":{{\"hands\":[{}],\"pose\":[{}],\"face\":[{}],\"blend\":[{}]}}", hs.join(","), bs.join(","), fs.join(","), bl.join(",")));
    }
    println!("{{{}}}", out.join(","));
}
