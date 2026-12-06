//! Render real networks on the GPU, headless: the fused picture shader and the point
//! shaders must compile, and the frames must have something in them.

use shady::graph::{self, Frame};
use shady::ops::find;
use shady::gpu::Gpu;
use std::sync::{Arc, Mutex};

fn add(name: &str, params: &[f32]) -> u64 {
    let o = &shady::ops::OPS[find(name).unwrap()];
    let mut p: Vec<f32> = o.params.iter().map(|p| p.1).collect();
    for (a, b) in p.iter_mut().zip(params) {
        *a = *b;
    }
    graph::add(find(name).unwrap(), p)
}

fn out(w: u32, h: u32, src: u64) -> (u64, Arc<Mutex<Frame>>) {
    let id = graph::add(find("shady.out").unwrap(), vec![]);
    graph::with(id, |n| {
        n.size = (w, h);
        n.view = 960;
    });
    graph::set_input(id, 0, Some(src));
    (id, graph::with(id, |n| n.frame.clone()).flatten().unwrap())
}

/// a picture network and a points network, added together
fn network() -> u64 {
    let osc = add("shady.osc", &[]);
    let rot = add("shady.rotate", &[30.0, 20.0]);
    graph::set_input(rot, 0, Some(osc));
    let shape = add("shady.shape", &[5.0]);
    let mult = add("shady.mult", &[]);
    graph::set_input(mult, 0, Some(rot));
    graph::set_input(mult, 1, Some(shape));
    let kal = add("shady.kaleid", &[6.0]);
    graph::set_input(kal, 0, Some(mult));
    let grid = add("shady.pgrid", &[]);
    let pn = add("shady.pnoise", &[]);
    graph::set_input(pn, 0, Some(grid));
    let pc = add("shady.pcolor", &[]);
    graph::set_input(pc, 0, Some(pn));
    let pr = add("shady.prender", &[]);
    graph::set_input(pr, 0, Some(pc));
    let sum = add("shady.add", &[]);
    graph::set_input(sum, 0, Some(kal));
    graph::set_input(sum, 1, Some(pr));
    sum
}

#[test]
fn renders() {
    let mut g = match Gpu::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("no GPU here ({}): skipped", e);
            return;
        }
    };
    let top = network();
    // every source and filter on its own too
    let mut singles = vec![];
    for name in ["shady.solid", "shady.noise", "shady.gradient", "shady.scale", "shady.color", "shady.invert", "shady.mix"] {
        let n = add(name, &[]);
        if name == "shady.scale" || name == "shady.color" || name == "shady.invert" || name == "shady.mix" {
            let s = add("shady.noise", &[]);
            graph::set_input(n, 0, Some(s));
        }
        singles.push(out(64, 36, n));
    }
    let (_, f) = out(1920, 1080, top);
    // 8K, saved full size
    let (_, f8) = out(7680, 4320, top);
    let png = std::env::temp_dir().join("shady-8k-test.png");
    let _ = std::fs::remove_file(&png);
    f8.lock().unwrap().save = Some(png.to_string_lossy().into_owned());
    for _ in 0..3 {
        assert!(g.frame());
    }
    for (i, (_, s)) in singles.iter().enumerate() {
        let s = s.lock().unwrap();
        assert!(s.err.is_empty(), "single {}: {}", i, s.err);
        assert!(s.px.iter().any(|&p| p != 0), "single {} is black", i);
    }
    let fr = f.lock().unwrap();
    assert!(fr.err.is_empty(), "{}", fr.err);
    assert_eq!((fr.w, fr.h), (960, 540));
    let lit = fr.px.iter().filter(|&&p| p != 0).count();
    assert!(lit > fr.px.len() / 10, "mostly black: {} of {}", lit, fr.px.len());
    eprintln!("1080p frame: {:.1} ms", fr.ms);
    drop(fr);
    // the points say which attributes are their own
    let infos: Vec<String> = (1..200).filter_map(|id| graph::with(id, |n| n.info.clone())).filter(|s| !s.is_empty()).collect();
    assert!(infos.iter().any(|s| s == "2304 points: Color new, P (r)"), "{:?}", infos);
    assert!(infos.iter().any(|s| s == "2304 points: P new"), "{:?}", infos);
    // the 8K PNG (written on its own thread)
    for _ in 0..200 {
        if f8.lock().unwrap().saved.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let saved = f8.lock().unwrap().saved.take().expect("no save");
    assert!(saved.is_ok(), "{:?}", saved);
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap()));
    let r = dec.read_info().unwrap();
    assert_eq!((r.info().width, r.info().height), (7680, 4320));
    eprintln!("8K frame: {:.1} ms; saved {}", f8.lock().unwrap().ms, png.display());
}

#[test]
fn shader_errors_are_reported_not_fatal() {
    let mut g = match Gpu::new() {
        Ok(g) => g,
        Err(_) => return,
    };
    // points straight into a picture slot: an error on the out, not a crash
    let grid = add("shady.pgrid", &[]);
    let inv = add("shady.invert", &[]);
    graph::set_input(inv, 0, Some(grid));
    let (_, f) = out(64, 36, inv);
    g.frame();
    assert!(f.lock().unwrap().err.contains("prender"), "{}", f.lock().unwrap().err);
}
