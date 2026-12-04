//! Cord routing: cords whose straight line would cross a box are routed around boxes with
//! horizontal and vertical segments (A* over a sparse grid built from the boxes' edges, with
//! a cost per bend).  Cords with a clear straight line stay straight, as in Pd.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

/// Space kept around boxes.
const MARGIN: i32 = 12;
/// Length of the straight bits leaving an outlet / entering an inlet.
const STUB: i32 = 10;
const BEND_COST: i64 = 40;
/// Give up on routing (and draw straight) past this many grid nodes.
const MAX_NODES: usize = 40_000;

pub type Rect = (i32, i32, i32, i32); // x0, y0, x1, y1 (exclusive)

fn seg_hits_rect(a: (i32, i32), b: (i32, i32), r: Rect) -> bool {
    // Liang-Barsky clip of segment a-b against the open rectangle
    let (x0, y0, x1, y1) = (r.0 as f32, r.1 as f32, r.2 as f32, r.3 as f32);
    let (ax, ay) = (a.0 as f32, a.1 as f32);
    let (dx, dy) = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
    let mut t0 = 0.0f32;
    let mut t1 = 1.0f32;
    for (p, q) in [(-dx, ax - x0), (dx, x1 - ax), (-dy, ay - y0), (dy, y1 - ay)] {
        if p == 0.0 {
            if q <= 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
            if t0 >= t1 {
                return false;
            }
        }
    }
    true
}

fn inside(p: (i32, i32), r: Rect) -> bool {
    p.0 > r.0 && p.0 < r.2 && p.1 > r.1 && p.1 < r.3
}

/// Path from outlet point `a` to inlet point `b` avoiding `obstacles` (the boxes other than
/// the cord's own two).  Returns the corner points, `a` first and `b` last.
pub fn route(a: (i32, i32), b: (i32, i32), obstacles: &[Rect]) -> Vec<(i32, i32)> {
    let grown: Vec<Rect> = obstacles.iter().map(|r| (r.0 - MARGIN, r.1 - MARGIN, r.2 + MARGIN, r.3 + MARGIN)).collect();
    // a cord that only grazes a box's margin stays straight
    if !obstacles.iter().any(|&r| seg_hits_rect(a, b, (r.0 - 2, r.1 - 2, r.2 + 2, r.3 + 2))) {
        return vec![a, b];
    }
    let s = (a.0, a.1 + STUB);
    let t = (b.0, b.1 - STUB);
    // only boxes near the cord take part; the rest can't change the route much
    let span = (a.0.min(b.0) - 200, a.1.min(b.1) - 200, a.0.max(b.0) + 200, a.1.max(b.1) + 200);
    let near: Vec<Rect> = grown.iter().copied().filter(|r| r.2 > span.0 && r.0 < span.2 && r.3 > span.1 && r.1 < span.3).filter(|r| !inside(s, *r) && !inside(t, *r)).collect();
    let mut xs = vec![s.0, t.0];
    let mut ys = vec![s.1, t.1];
    for r in &near {
        xs.extend([r.0, r.2]);
        ys.extend([r.1, r.3]);
    }
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    let (nx, ny) = (xs.len(), ys.len());
    if nx * ny > MAX_NODES {
        return vec![a, b];
    }
    let ix = |x: i32| xs.binary_search(&x).unwrap();
    let iy = |y: i32| ys.binary_search(&y).unwrap();
    let blocked = |p: (i32, i32)| near.iter().any(|&r| inside(p, r));
    // grid moves are horizontal or vertical: fine unless they pass through a box
    let seg_ok = |p: (i32, i32), q: (i32, i32)| !near.iter().any(|&r| crosses(p, q, r));
    // state: node index * 4 + direction (0 right, 1 left, 2 down, 3 up); start pointing down
    let start = (ix(s.0), iy(s.1));
    let goal = (ix(t.0), iy(t.1));
    let node = |x: usize, y: usize| y * nx + x;
    let h = |x: usize, y: usize| ((xs[x] - t.0).abs() + (ys[y] - t.1).abs()) as i64;
    let mut dist: HashMap<usize, i64> = HashMap::new();
    let mut prev: HashMap<usize, usize> = HashMap::new();
    let mut heap = BinaryHeap::new();
    let st = node(start.0, start.1) * 4 + 2;
    dist.insert(st, 0);
    heap.push(Reverse((h(start.0, start.1), 0i64, st)));
    let mut found = None;
    while let Some(Reverse((_, d, state))) = heap.pop() {
        if dist.get(&state).copied().unwrap_or(i64::MAX) < d {
            continue;
        }
        let (n, dir) = (state / 4, state % 4);
        let (x, y) = (n % nx, n / nx);
        if (x, y) == goal {
            // arrive heading down into the inlet stub (a bend otherwise)
            found = Some(state);
            if dir == 2 {
                break;
            }
            continue;
        }
        for nd in 0..4usize {
            let (x2, y2) = match nd {
                0 if x + 1 < nx => (x + 1, y),
                1 if x > 0 => (x - 1, y),
                2 if y + 1 < ny => (x, y + 1),
                3 if y > 0 => (x, y - 1),
                _ => continue,
            };
            // never go straight back
            if (dir ^ 1) == nd && dir / 2 == nd / 2 {
                continue;
            }
            let (p, q) = ((xs[x], ys[y]), (xs[x2], ys[y2]));
            if blocked(q) || !seg_ok(p, q) {
                continue;
            }
            let cost = d + ((q.0 - p.0).abs() + (q.1 - p.1).abs()) as i64 + if nd != dir { BEND_COST } else { 0 };
            let ns = node(x2, y2) * 4 + nd;
            if cost < dist.get(&ns).copied().unwrap_or(i64::MAX) {
                dist.insert(ns, cost);
                prev.insert(ns, state);
                heap.push(Reverse((cost + h(x2, y2), cost, ns)));
            }
        }
    }
    let Some(mut cur) = found else { return vec![a, b] };
    let mut pts = vec![];
    loop {
        let n = cur / 4;
        pts.push((xs[n % nx], ys[n / nx]));
        match prev.get(&cur) {
            Some(&p) => cur = p,
            None => break,
        }
    }
    pts.reverse();
    let mut all = vec![a];
    all.extend(pts);
    all.push(b);
    simplify(all)
}

/// Does segment p-q pass through the inside of r (not just along its edge)?
fn crosses(p: (i32, i32), q: (i32, i32), r: Rect) -> bool {
    if p.0 == q.0 {
        p.0 > r.0 && p.0 < r.2 && p.1.min(q.1) < r.3 && p.1.max(q.1) > r.1
    } else if p.1 == q.1 {
        p.1 > r.1 && p.1 < r.3 && p.0.min(q.0) < r.2 && p.0.max(q.0) > r.0
    } else {
        true
    }
}

/// Drop repeated points and the middle of straight runs.
fn simplify(v: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = vec![];
    for p in v {
        if out.last() == Some(&p) {
            continue;
        }
        if out.len() >= 2 {
            let (a, b) = (out[out.len() - 2], out[out.len() - 1]);
            if (a.0 == b.0 && b.0 == p.0) || (a.1 == b.1 && b.1 == p.1) {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_when_clear() {
        assert_eq!(route((10, 20), (10, 100), &[(50, 40, 90, 60)]), vec![(10, 20), (10, 100)]);
    }

    #[test]
    fn goes_around_a_box() {
        let obstacle = (0, 50, 40, 70);
        let p = route((10, 20), (10, 100), &[obstacle]);
        assert!(p.len() > 2);
        let g = (obstacle.0 - MARGIN, obstacle.1 - MARGIN, obstacle.2 + MARGIN, obstacle.3 + MARGIN);
        for w in p.windows(2) {
            assert!(w[0].0 == w[1].0 || w[0].1 == w[1].1, "{:?} not axis-aligned", w);
            assert!(!crosses(w[0], w[1], g), "{:?} crosses the box", w);
        }
        assert_eq!(p[0], (10, 20));
        assert_eq!(*p.last().unwrap(), (10, 100));
    }
}
