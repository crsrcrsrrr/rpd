//! Wave function collapse learned from an example: the overlapping model (PN x PN
//! patches) and, as a fallback, the simple tiled model: which tiles
//! occur (and how often), and which tile may sit next to which, in each of the four
//! directions, as seen in the example.  An output grid starts with every tile possible in
//! every cell; the cell with the least entropy collapses to one tile (picked by weight),
//! and the choice propagates to the neighbours until nothing changes.  A contradiction (a
//! cell with no tile left) restarts the run, up to `tries` times.

/// neighbour steps: right, down, left, up (opposite of d is (d + 2) % 4)
const STEP: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

/// pattern size of the overlapping model
const PN: usize = 3;

/// A grid of `ow` x `oh` tile numbers in the style of `sample` (`sw` x `sh` tile numbers
/// below `n`): the overlapping model first (every PN x PN patch of the example, so shapes
/// such as wall corners stay whole), the simple tiled model if that finds nothing.
pub fn generate(sample: &[usize], sw: usize, sh: usize, n: usize, ow: usize, oh: usize, rand: &mut dyn FnMut() -> f32, tries: usize) -> Option<Vec<usize>> {
    overlapping(sample, sw, sh, ow, oh, rand, tries).or_else(|| simple(sample, sw, sh, n, ow, oh, rand, tries))
}

/// The overlapping model: patterns are the example's PN x PN patches (no wrapping), two
/// patterns may sit side by side when they agree where they overlap.  Patterns are placed
/// on an (ow - PN + 1) x (oh - PN + 1) grid; each output cell takes its tile from the
/// pattern covering it.
fn overlapping(sample: &[usize], sw: usize, sh: usize, ow: usize, oh: usize, rand: &mut dyn FnMut() -> f32, tries: usize) -> Option<Vec<usize>> {
    if sw < PN || sh < PN || ow < PN || oh < PN || sample.len() != sw * sh {
        return None;
    }
    let mut pats: Vec<Vec<usize>> = Vec::new();
    let mut weight: Vec<f64> = Vec::new();
    for y in 0..=sh - PN {
        for x in 0..=sw - PN {
            let p: Vec<usize> = (0..PN * PN).map(|i| sample[(y + i / PN) * sw + x + i % PN]).collect();
            match pats.iter().position(|q| *q == p) {
                Some(k) => weight[k] += 1.0,
                None => {
                    pats.push(p);
                    weight.push(1.0);
                }
            }
        }
    }
    let np = pats.len();
    // allow[d][a * np + b]: pattern b one step in direction d from a agrees on the overlap
    let mut allow = vec![vec![false; np * np]; 4];
    for (d, (dx, dy)) in STEP.iter().enumerate() {
        for a in 0..np {
            for b in 0..np {
                let mut ok = true;
                'o: for y in 0..PN as i32 {
                    for x in 0..PN as i32 {
                        let (bx, by) = (x - dx, y - dy);
                        if bx < 0 || by < 0 || bx >= PN as i32 || by >= PN as i32 {
                            continue;
                        }
                        if pats[a][y as usize * PN + x as usize] != pats[b][by as usize * PN + bx as usize] {
                            ok = false;
                            break 'o;
                        }
                    }
                }
                allow[d][a * np + b] = ok;
            }
        }
    }
    let (gw, gh) = (ow - PN + 1, oh - PN + 1);
    for _ in 0..tries.max(1) {
        if let Some(g) = run(np, gw, gh, &weight, &allow, rand) {
            // each output cell: from the pattern at the nearest grid position covering it
            return Some(
                (0..ow * oh)
                    .map(|i| {
                        let (x, y) = (i % ow, i / ow);
                        let (px, py) = (x.min(gw - 1), y.min(gh - 1));
                        pats[g[py * gw + px]][(y - py) * PN + (x - px)]
                    })
                    .collect(),
            );
        }
    }
    None
}

/// A grid of `ow` x `oh` tile numbers in the style of `sample` (`sw` x `sh` tile numbers
/// below `n`), or None if every try ran into a contradiction.  `rand` gives 0..1.
fn simple(sample: &[usize], sw: usize, sh: usize, n: usize, ow: usize, oh: usize, rand: &mut dyn FnMut() -> f32, tries: usize) -> Option<Vec<usize>> {
    if n == 0 || sample.len() != sw * sh {
        return None;
    }
    // weights: how often each tile occurs
    let mut weight = vec![0f64; n];
    for &t in sample {
        weight[t] += 1.0;
    }
    // allow[d][a * n + b]: b may sit in direction d of a
    let mut allow = vec![vec![false; n * n]; 4];
    let mut seen = vec![[false; 4]; n];
    for y in 0..sh {
        for x in 0..sw {
            let a = sample[y * sw + x];
            for (d, (dx, dy)) in STEP.iter().enumerate() {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx < 0 || ny < 0 || nx >= sw as i32 || ny >= sh as i32 {
                    continue;
                }
                let b = sample[ny as usize * sw + nx as usize];
                allow[d][a * n + b] = true;
                allow[(d + 2) % 4][b * n + a] = true;
                seen[a][d] = true;
                seen[b][(d + 2) % 4] = true;
            }
        }
    }
    // a tile never seen with a neighbour that way (only at the example's border) takes any
    for a in 0..n {
        for d in 0..4 {
            if !seen[a][d] {
                for b in 0..n {
                    allow[d][a * n + b] = true;
                    allow[(d + 2) % 4][b * n + a] = true;
                }
            }
        }
    }
    for _ in 0..tries.max(1) {
        if let Some(g) = run(n, ow, oh, &weight, &allow, rand) {
            return Some(g);
        }
    }
    None
}

/// One run; None on a contradiction.  Possible tiles per cell are bit sets; a cell's
/// weight sums (for its entropy) are kept up to date as tiles are ruled out.
fn run(n: usize, ow: usize, oh: usize, weight: &[f64], allow: &[Vec<bool>], rand: &mut dyn FnMut() -> f32) -> Option<Vec<usize>> {
    let cells = ow * oh;
    let words = n.div_ceil(64);
    // mask[d][a]: the tiles that may sit in direction d of tile a
    let mask: Vec<Vec<Vec<u64>>> = (0..4)
        .map(|d| {
            (0..n)
                .map(|a| {
                    let mut m = vec![0u64; words];
                    for b in 0..n {
                        if allow[d][a * n + b] {
                            m[b / 64] |= 1 << (b % 64);
                        }
                    }
                    m
                })
                .collect()
        })
        .collect();
    // tiles that never occur are never possible
    let mut start = vec![0u64; words];
    for t in (0..n).filter(|&t| weight[t] > 0.0) {
        start[t / 64] |= 1 << (t % 64);
    }
    let wl: Vec<f64> = weight.iter().map(|&w| if w > 0.0 { w * w.ln() } else { 0.0 }).collect();
    let (sw0, swl0): (f64, f64) = (weight.iter().sum(), wl.iter().sum());
    let left0 = start.iter().map(|w| w.count_ones() as usize).sum::<usize>();
    let mut dom = vec![start; cells];
    let mut left = vec![left0; cells];
    let mut sw = vec![sw0; cells];
    let mut swl = vec![swl0; cells];
    let bits = |m: &[u64]| -> Vec<usize> { (0..n).filter(|&t| m[t / 64] >> (t % 64) & 1 == 1).collect() };
    let mut stack: Vec<usize> = Vec::new();
    loop {
        // the undecided cell with the least entropy (a little noise breaks ties)
        let mut best: Option<(f64, usize)> = None;
        for i in 0..cells {
            if left[i] == 0 {
                return None;
            }
            if left[i] == 1 {
                continue;
            }
            let e = sw[i].ln() - swl[i] / sw[i] + rand() as f64 * 1e-6;
            if best.map_or(true, |(b, _)| e < b) {
                best = Some((e, i));
            }
        }
        let Some((_, i)) = best else { break };
        // collapse it: a tile by weight
        let have = bits(&dom[i]);
        let mut r = rand() as f64 * sw[i];
        let mut pick = *have.last()?;
        for &t in &have {
            r -= weight[t];
            if r <= 0.0 {
                pick = t;
                break;
            }
        }
        dom[i].iter_mut().for_each(|w| *w = 0);
        dom[i][pick / 64] |= 1 << (pick % 64);
        left[i] = 1;
        sw[i] = weight[pick];
        swl[i] = wl[pick];
        stack.push(i);
        // propagate: a neighbour keeps only tiles some tile here allows
        let mut union = vec![0u64; words];
        while let Some(c) = stack.pop() {
            let (cx, cy) = ((c % ow) as i32, (c / ow) as i32);
            let here = bits(&dom[c]);
            for (d, (dx, dy)) in STEP.iter().enumerate() {
                let (nx, ny) = (cx + dx, cy + dy);
                if nx < 0 || ny < 0 || nx >= ow as i32 || ny >= oh as i32 {
                    continue;
                }
                let j = ny as usize * ow + nx as usize;
                union.iter_mut().for_each(|w| *w = 0);
                for &a in &here {
                    for (u, m) in union.iter_mut().zip(&mask[d][a]) {
                        *u |= *m;
                    }
                }
                let mut changed = false;
                for k in 0..words {
                    let gone = dom[j][k] & !union[k];
                    if gone == 0 {
                        continue;
                    }
                    changed = true;
                    dom[j][k] &= union[k];
                    let mut g = gone;
                    while g != 0 {
                        let t = k * 64 + g.trailing_zeros() as usize;
                        g &= g - 1;
                        left[j] -= 1;
                        sw[j] -= weight[t];
                        swl[j] -= wl[t];
                    }
                }
                if left[j] == 0 {
                    return None;
                }
                if changed {
                    stack.push(j);
                }
            }
        }
    }
    Some((0..cells).map(|i| bits(&dom[i]).first().copied().unwrap_or(0)).collect())
}
