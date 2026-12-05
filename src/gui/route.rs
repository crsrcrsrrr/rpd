//! Cord routing: cords whose straight line would cross a box (their own two boxes included)
//! are routed around boxes (A* over a sparse grid built from the boxes' edges, with a cost
//! per bend), and the route's corners are cut at 45 degrees.  Cords with a clear straight line
//! stay straight, as in Pd.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

/// Space kept around boxes.
const MARGIN: i32 = 12;
/// Straight run leaving an outlet / entering an inlet before the first turn starts: three
/// editor grid steps (10 px each).
const STUB: i32 = 30;
/// Shorter stubs tried when the full one would end inside another box's margin.
const STUBS: [i32; 3] = [STUB + CHAMFER, STUB, 10];
const BEND_COST: i64 = 40;
/// Space kept around the cord's own two boxes: less than STUB, so the stubs are outside it.
const OWN_MARGIN: i32 = 6;
/// Length (along each side) of the 45-degree cut at a corner: no corner stays square.
/// At most 20 so the cut still clears a box the route goes round (margin 12).
const CHAMFER: i32 = 20;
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

/// Path from outlet point `a` to inlet point `b` avoiding `obstacles` (the other boxes) and
/// `own` (the cord's source and destination boxes: `a` is on the bottom edge of one, `b` on
/// the top edge of the other).  Returns the corner points, `a` first and `b` last.
pub fn route(a: (i32, i32), b: (i32, i32), obstacles: &[Rect], own: &[Rect]) -> Vec<(i32, i32)> {
    let mut grown: Vec<Rect> = obstacles.iter().map(|r| (r.0 - MARGIN, r.1 - MARGIN, r.2 + MARGIN, r.3 + MARGIN)).collect();
    grown.extend(own.iter().map(|r| (r.0 - OWN_MARGIN, r.1 - OWN_MARGIN, r.2 + OWN_MARGIN, r.3 + OWN_MARGIN)));
    // a cord that only grazes a box's margin stays straight; its own boxes count only if it
    // goes through them (leaving an outlet upwards, say)
    let hits_other = obstacles.iter().any(|&r| seg_hits_rect(a, b, (r.0 - 2, r.1 - 2, r.2 + 2, r.3 + 2)));
    let hits_own = own.iter().any(|&r| seg_hits_rect(a, b, (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1)));
    if !hits_other && !hits_own {
        return vec![a, b];
    }
    // grid start / end points: the stub plus room for the corner's cut, shortened only when
    // that would land inside another box's margin
    let free = |p: (i32, i32)| !grown.iter().any(|&r| inside(p, r));
    let s = STUBS.iter().map(|&k| (a.0, a.1 + k)).find(|&p| free(p)).unwrap_or((a.0, a.1 + 10));
    let t = STUBS.iter().map(|&k| (b.0, b.1 - k)).find(|&p| free(p)).unwrap_or((b.0, b.1 - 10));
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
            // arrive heading down into the inlet stub; sideways costs a bend; arriving from
            // below would double back over the stub, so pass through and come round instead
            if dir == 2 {
                found = Some(state);
                break;
            }
            if dir != 3 {
                found = found.or(Some(state));
                continue;
            }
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
    let boxes: Vec<Rect> = obstacles.iter().chain(own).map(|r| (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1)).collect();
    chamfer(&simplify(all), &boxes)
}

/// Cut each right-angle corner with a 45-degree segment (CHAMFER long on each side, less
/// only where a neighbouring segment is short: half of a middle segment, and the stub's
/// first STUB px out of an outlet / into an inlet stay straight).
fn chamfer(v: &[(i32, i32)], boxes: &[Rect]) -> Vec<(i32, i32)> {
    if v.len() < 3 {
        return v.to_vec();
    }
    let mut out = vec![v[0]];
    for i in 1..v.len() - 1 {
        let (p, c, q) = (v[i - 1], v[i], v[i + 1]);
        let axis = |u: (i32, i32), w: (i32, i32)| u.0 == w.0 || u.1 == w.1;
        let turn = axis(p, c) && axis(c, q) && ((p.0 == c.0) != (c.0 == q.0));
        if !turn {
            out.push(c);
            continue;
        }
        let len = |u: (i32, i32), w: (i32, i32)| (u.0 - w.0).abs() + (u.1 - w.1).abs();
        let n = v.len();
        let room_in = if i == 1 { len(p, c) - STUB } else { len(p, c) / 2 };
        let room_out = if i == n - 2 { len(c, q) - STUB } else { len(c, q) / 2 };
        // a short stub still gets a small cut rather than a square corner
        let mut d = CHAMFER.min(room_in.max(len(p, c) / 2)).min(room_out.max(len(c, q) / 2));
        if d == 0 {
            out.push(c);
            continue;
        }
        let dir = |u: (i32, i32), w: (i32, i32)| ((w.0 - u.0).signum(), (w.1 - u.1).signum());
        let (d1, d2) = (dir(p, c), dir(c, q));
        // a corner close to a box (the cord's own boxes have a thin margin) gets a smaller cut
        let cut = |d: i32| ((c.0 - d1.0 * d, c.1 - d1.1 * d), (c.0 + d2.0 * d, c.1 + d2.1 * d));
        while d > 2 && boxes.iter().any(|&r| { let (u, w) = cut(d); seg_hits_rect(u, w, r) }) {
            d -= 2;
        }
        let (u, w) = cut(d);
        if out.last() != Some(&u) {
            out.push(u);
        }
        out.push(w);
    }
    out.push(v[v.len() - 1]);
    out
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

    /// every segment horizontal, vertical or at 45 degrees, and none entering a box
    fn check(p: &[(i32, i32)], boxes: &[Rect]) {
        for w in p.windows(2) {
            let (dx, dy) = ((w[1].0 - w[0].0).abs(), (w[1].1 - w[0].1).abs());
            assert!(dx == 0 || dy == 0 || dx == dy, "{:?} is neither straight nor 45 degrees", w);
            for &r in boxes {
                assert!(!seg_hits_rect(w[0], w[1], (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1)), "{:?} goes through {:?}", w, r);
            }
        }
    }

    #[test]
    fn straight_when_clear() {
        assert_eq!(route((10, 20), (10, 100), &[(50, 40, 90, 60)], &[]), vec![(10, 20), (10, 100)]);
    }

    #[test]
    fn goes_around_a_box_with_45_degree_turns() {
        let obstacle = (0, 50, 40, 70);
        let p = route((10, 20), (10, 100), &[obstacle], &[]);
        assert!(p.len() > 2);
        check(&p, &[obstacle]);
        assert!(p.windows(2).any(|w| (w[1].0 - w[0].0).abs() == (w[1].1 - w[0].1).abs()), "no 45 degree segment: {:?}", p);
        assert_eq!(p[0], (10, 20));
        assert_eq!(*p.last().unwrap(), (10, 100));
    }

    #[test]
    fn avoids_its_own_boxes() {
        // outlet at the bottom of the lower box, inlet on top of the upper one: the straight
        // line would run back up through both
        let src = (100, 200, 160, 220);
        let dst = (100, 60, 160, 80);
        let (a, b) = ((105, 220), (150, 60));
        let p = route(a, b, &[], &[src, dst]);
        assert!(p.len() > 2, "{:?}", p);
        check(&p, &[src, dst]);
        assert_eq!((p[0], *p.last().unwrap()), (a, b));
    }

    #[test]
    fn three_grid_steps_straight_before_turning() {
        let obstacle = (0, 100, 40, 120);
        let p = route((10, 20), (10, 220), &[obstacle], &[]);
        check(&p, &[obstacle]);
        assert!(p[1].0 == 10 && p[1].1 - 20 >= STUB, "outlet stub too short: {:?}", p);
        let n = p.len();
        assert!(p[n - 2].0 == 10 && 220 - p[n - 2].1 >= STUB, "inlet stub too short: {:?}", p);
        // no square corners
        for w in p.windows(3) {
            let h = |u: (i32, i32), v: (i32, i32)| u.1 == v.1;
            let vt = |u: (i32, i32), v: (i32, i32)| u.0 == v.0;
            assert!(!((h(w[0], w[1]) && vt(w[1], w[2])) || (vt(w[0], w[1]) && h(w[1], w[2]))), "90 degree turn at {:?}", w[1]);
        }
    }
}
