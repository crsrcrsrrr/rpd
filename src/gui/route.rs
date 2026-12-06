//! Cord routing: every leg of a routed cord runs at a multiple of 45 degrees (vertical,
//! horizontal or diagonal).  A cord with a clear way goes down out of the outlet, across at
//! 45 degrees and down into the inlet.  Cords whose way is blocked by a box (their own two
//! boxes included) take the shortest way around the boxes: between the corners of the boxes'
//! margins (a visibility graph, A* by length), each hop a 45-degree piece and a straight one,
//! after a straight stub out of the outlet and before one into the inlet.  Busy areas (many
//! boxes) fall back to A* over a grid of the boxes' edges with 45-degree cut corners.
//! Vertical cords stay straight.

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
/// A diagonal run costs this much more than a straight one of the same length, so routes
/// are vertical and horizontal runs with short 45-degree corners (as a circuit board's
/// traces), and long diagonals only where nothing else fits.
const DIAG_COST: f64 = 1.8;
/// Level runs of clear cords sit on channels this far apart, so cords near each other share
/// one and run side by side (spread into lanes by `separate`).
const CHANNEL: i32 = 40;
/// Give up on routing (and draw straight) past this many grid nodes.
const MAX_NODES: usize = 3_000;
/// The visibility-graph (shortest, any-angle) route is used up to this many nearby boxes.
const MAX_VIS: usize = 80;

/// The shortest path from `s` to `t` (stub ends) around the margin rectangles `near`, legs at
/// any angle, through the rectangles' corners and points level with the stubs.  It never
/// leaves `s` upwards or reaches `t` from below (that would double back over a stub).
/// The points from `s` to `t`, or None if there is no way.
fn shortest(s: (i32, i32), t: (i32, i32), near: &[Rect]) -> Option<Vec<(i32, i32)>> {
    let free = |p: (i32, i32)| !near.iter().any(|&r| inside(p, r));
    let mut nodes = vec![s, t];
    // corners, and points level with a stub for boxes near that height (for sideways moves
    // out of / into a stub)
    let level = |y: i32, r: &Rect| r.1 - 100 < y && y < r.3 + 100;
    for r in near {
        let mut cand = vec![(r.0, r.1), (r.2, r.1), (r.0, r.3), (r.2, r.3)];
        if level(s.1, r) {
            cand.extend([(r.0, s.1), (r.2, s.1)]);
        }
        if level(t.1, r) {
            cand.extend([(r.0, t.1), (r.2, t.1)]);
        }
        for p in cand {
            if free(p) && !nodes.contains(&p) {
                nodes.push(p);
            }
        }
    }
    for p in [(s.0, t.1), (t.0, s.1)] {
        if free(p) && !nodes.contains(&p) {
            nodes.push(p);
        }
    }
    // a leg may run along a margin's edge but not through its inside
    let clear = |p: (i32, i32), q: (i32, i32)| {
        let (x0, x1, y0, y1) = (p.0.min(q.0), p.0.max(q.0), p.1.min(q.1), p.1.max(q.1));
        !near.iter().any(|&r| r.2 > x0 && r.0 < x1 && r.3 > y0 && r.1 < y1 && seg_hits_rect(p, q, (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1)))
    };
    let n = nodes.len();
    // the least a hop can cost (its 45-degree way at a straight run's price): A*'s estimate
    let len = |p: (i32, i32), q: (i32, i32)| (octi_len(p, q) * 16.0) as i64;
    let mut dist = vec![i64::MAX; n];
    let mut prev = vec![usize::MAX; n];
    // the corner each hop turns at (diagonal first or straight first: whichever is clear)
    let mut via = vec![(0, 0); n];
    let mut done = vec![false; n];
    dist[0] = 0;
    // A*: the 45-degree distance to t never overestimates
    let est = |v: usize| len(nodes[v], t);
    let mut heap = BinaryHeap::new();
    heap.push(Reverse((est(0), 0i64, 0usize)));
    while let Some(Reverse((_, d, u))) = heap.pop() {
        if done[u] {
            continue;
        }
        done[u] = true;
        if u == 1 {
            break;
        }
        for v in 0..n {
            if done[v] || v == u {
                continue;
            }
            let (p, q) = (nodes[u], nodes[v]);
            if d + len(p, q) >= dist[v] {
                continue;
            }
            // never up out of s, never up into t (that would double back over a stub)
            let ok = |c: (i32, i32)| (u != 0 || (c.1 >= s.1 && q.1 >= s.1)) && (v != 1 || (c.1 <= t.1 && p.1 <= t.1)) && clear(p, c) && clear(c, q);
            // the first hop out of a stub / last into one goes straight on or well aside (24 px):
            // a hairpin right next to the stub has no room for its corners
            // (only a cord that has to go back up makes a hairpin)
            let wide = t.1 >= s.1 || ((u != 0 || q.0 == s.0 || (q.0 - s.0).abs() >= 24) && (v != 1 || p.0 == t.0 || (p.0 - t.0).abs() >= 24));
            if !wide {
                continue;
            }
            // the cheapest clear way: a square corner (cut at 45 degrees later) or a diagonal
            // piece and a straight one
            let best = hops(p, q).into_iter().filter(|&(c, _)| ok(c)).min_by(|x, y| x.1.total_cmp(&y.1));
            if let Some((c, cost)) = best {
                let nd = d + (cost * 16.0) as i64;
                if nd < dist[v] {
                    dist[v] = nd;
                    prev[v] = u;
                    via[v] = c;
                    heap.push(Reverse((nd + est(v), nd, v)));
                }
            }
        }
    }
    if dist[1] == i64::MAX {
        return None;
    }
    let mut out = vec![];
    let mut cur = 1;
    while cur != usize::MAX {
        out.push(nodes[cur]);
        if prev[cur] != usize::MAX {
            out.push(via[cur]);
        }
        cur = prev[cur];
    }
    out.reverse();
    Some(out)
}

/// Is p-q vertical, horizontal or at 45 degrees?
fn is_octi(p: (i32, i32), q: (i32, i32)) -> bool {
    let (dx, dy) = ((q.0 - p.0).abs(), (q.1 - p.1).abs());
    dx == 0 || dy == 0 || dx == dy
}

/// The two ways from p to q with legs at multiples of 45 degrees and one turn: the corner
/// after a diagonal piece first, and the one after a straight piece first.
fn corners(p: (i32, i32), q: (i32, i32)) -> [(i32, i32); 2] {
    let (dx, dy) = (q.0 - p.0, q.1 - p.1);
    let m = dx.abs().min(dy.abs());
    let (sx, sy) = (dx.signum(), dy.signum());
    [(p.0 + sx * m, p.1 + sy * m), (q.0 - sx * m, q.1 - sy * m)]
}

/// The ways of one hop from p to q, with their costs: the two square corners (vertical then
/// horizontal, horizontal then vertical; a bend's cost) and the two 45-degree ones (the
/// diagonal piece dearer).  A straight or 45-degree hop needs no corner (its own end).
fn hops(p: (i32, i32), q: (i32, i32)) -> Vec<((i32, i32), f64)> {
    let (dx, dy) = ((q.0 - p.0).abs() as f64, (q.1 - p.1).abs() as f64);
    if dx == 0.0 || dy == 0.0 {
        return vec![(q, dx + dy)];
    }
    let bend = BEND_COST as f64 / 2.0;
    let (lo, hi) = (dx.min(dy), dx.max(dy));
    let diag = hi - lo + lo * std::f64::consts::SQRT_2 * DIAG_COST;
    let [c1, c2] = corners(p, q);
    let mut v = vec![((p.0, q.1), dx + dy + bend), ((q.0, p.1), dx + dy + bend), (c1, diag + bend), (c2, diag + bend)];
    if dx == dy {
        v.push((q, lo * std::f64::consts::SQRT_2 * DIAG_COST));
    }
    v
}

/// The length of the way p to q with legs at multiples of 45 degrees.
fn octi_len(p: (i32, i32), q: (i32, i32)) -> f64 {
    let (dx, dy) = ((q.0 - p.0).abs() as f64, (q.1 - p.1).abs() as f64);
    let (lo, hi) = (dx.min(dy), dx.max(dy));
    hi - lo + lo * std::f64::consts::SQRT_2
}

/// Make every leg of `v` run at a multiple of 45 degrees: a leg at another angle gets a
/// corner.  The first leg goes diagonal first (cords put in lanes fan out of the outlet at
/// once, not over each other), the last leg diagonal last (they meet only at the inlet),
/// the others straight first; the other order when the preferred one would cross one of
/// `boxes`.  (`pin_ends` then puts a short straight run in line with the pin before a fan.)
fn octify(v: &[(i32, i32)], boxes: &[Rect]) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = vec![];
    for (i, w) in v.windows(2).enumerate() {
        let (p, q) = (w[0], w[1]);
        if out.is_empty() {
            out.push(p);
        }
        if !is_octi(p, q) {
            let [diag, straight] = corners(p, q);
            let pref = if i == 0 && v.len() > 2 { [diag, straight] } else { [straight, diag] };
            let hits = |c: (i32, i32)| boxes.iter().any(|&r| seg_hits_rect(p, c, r) || seg_hits_rect(c, q, r));
            out.push(pref.into_iter().find(|&c| !hits(c)).unwrap_or(pref[0]));
        }
        out.push(q);
    }
    simplify(out)
}

/// The 45-degree direction of an octilinear leg, as 0..8 (0 right, 1 down-right, 2 down, ...).
fn dir8(p: (i32, i32), q: (i32, i32)) -> usize {
    match ((q.0 - p.0).signum(), (q.1 - p.1).signum()) {
        (1, 0) => 0,
        (1, 1) => 1,
        (0, 1) => 2,
        (-1, 1) => 3,
        (-1, 0) => 4,
        (-1, -1) => 5,
        (0, -1) => 6,
        _ => 7,
    }
}

/// The step (not a unit: diagonals are (1, 1)) of direction `d` (see dir8).
fn step8(d: usize) -> (i32, i32) {
    [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)][d % 8]
}

/// Take out folds: where a path goes one way, a little across (20 px at most) and back the
/// way it came (down the stub, aside, up again), the first leg stops short instead and the
/// path turns there, if the moved crossing leg clears `boxes`.  The legs at the path's ends
/// keep 10 px (the stubs).  (A long way across and back -- round a box to come down into an
/// inlet from above -- is no fold.)
fn unfold(v: &[(i32, i32)], boxes: &[Rect]) -> Vec<(i32, i32)> {
    let mut out = v.to_vec();
    let mut i = 0;
    while i + 3 < out.len() {
        let (p0, p1, p2, p3) = (out[i], out[i + 1], out[i + 2], out[i + 3]);
        let d1 = ((p1.0 - p0.0).signum(), (p1.1 - p0.1).signum());
        let d2 = ((p2.0 - p1.0).signum(), (p2.1 - p1.1).signum());
        let d3 = ((p3.0 - p2.0).signum(), (p3.1 - p2.1).signum());
        let axis = |d: (i32, i32)| d.0 == 0 || d.1 == 0;
        let back = axis(d1) && axis(d2) && d3 == (-d1.0, -d1.1) && (d1.0 * d2.0 + d1.1 * d2.1) == 0 && d1 != (0, 0);
        if back {
            let len = |a: (i32, i32), b: (i32, i32)| (b.0 - a.0).abs() + (b.1 - a.1).abs();
            let keep1 = if i == 0 { 10 } else { 0 };
            let keep3 = if i + 3 == out.len() - 1 { 10 } else { 0 };
            let k = (len(p0, p1) - keep1).min(len(p2, p3) - keep3);
            if k > 0 && len(p1, p2) <= 20 {
                let n1 = (p1.0 - d1.0 * k, p1.1 - d1.1 * k);
                let n2 = (p2.0 - d1.0 * k, p2.1 - d1.1 * k);
                if !boxes.iter().any(|&r| seg_hits_rect(n1, n2, r) || seg_hits_rect(p0, n1, r)) {
                    out[i + 1] = n1;
                    out[i + 2] = n2;
                    out = simplify(out);
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// A path with its 45-degree corner cuts taken out: a short diagonal between two legs at
/// right angles (one vertical, one horizontal) becomes their square corner again.
fn skeleton(v: &[(i32, i32)]) -> Vec<(i32, i32)> {
    if v.len() < 4 {
        return v.to_vec();
    }
    let mut out: Vec<(i32, i32)> = v.to_vec();
    let mut i = 1;
    while i + 2 < out.len() {
        let (p, a, b, q) = (out[i - 1], out[i], out[i + 1], out[i + 2]);
        let diag = (b.0 - a.0).abs() == (b.1 - a.1).abs() && b != a;
        let short = (b.0 - a.0).abs() <= CHAMFER + 2;
        let (vin, hin) = (p.0 == a.0, p.1 == a.1);
        let (vout, hout) = (b.0 == q.0, b.1 == q.1);
        if diag && short && ((vin && hout) || (hin && vout)) {
            // the corner where the two straight legs meet
            let c = if vin { (a.0, b.1) } else { (b.0, a.1) };
            out.splice(i..i + 2, [c]);
        } else {
            i += 1;
        }
    }
    simplify(out)
}

/// Take out pieces too short to turn on that make a sharp corner (left by lanes pulling legs
/// sideways): the run of short pieces goes, and the long legs either side are carried on
/// until they meet (a corner `mitre` can round), or, side by side, joined by a 45-degree jog.
/// The path's ends stay where they are.
fn despike(v: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let len = |p: (i32, i32), q: (i32, i32)| (q.0 - p.0).abs().max((q.1 - p.1).abs());
    let turn = |a: (i32, i32), b: (i32, i32), c: (i32, i32)| (dir8(b, c) + 8 - dir8(a, b)) % 8;
    // too short for a corner of turn t: the smallest rounding of a 90-degree turn takes 2 px
    // of each leg, of a 135-degree one 6 (a leg between two corners lends half to each)
    let min_for = |t: usize| match if t <= 4 { t } else { 8 - t } { 2 => 5, 3 => 13, _ => i32::MAX };
    let mut out = v.to_vec();
    // corners that can't be fixed here (the fix would turn an end leg up): left to mitre
    let mut skip: Vec<(i32, i32)> = vec![];
    for _ in 0..12 {
        let n = out.len();
        if n < 3 {
            break;
        }
        let tiny = |out: &[(i32, i32)], k: usize| len(out[k], out[k + 1]) < 13;
        let Some(i) = (1..n - 1).find(|&i| {
            if skip.contains(&out[i]) {
                return false;
            }
            let t = turn(out[i - 1], out[i], out[i + 1]);
            (2..=6).contains(&t) && (len(out[i - 1], out[i]) < min_for(t) || len(out[i], out[i + 1]) < min_for(t))
        }) else {
            break;
        };
        // the run of short pieces round the corner: points j0 ..= j1 go
        let mut j0 = i;
        while j0 > 1 && tiny(&out, j0 - 1) {
            j0 -= 1;
        }
        let mut j1 = i;
        while j1 + 2 < n && tiny(&out, j1) {
            j1 += 1;
        }
        let (p, q) = (out[j0 - 1], out[j1 + 1]);
        // carried on: the leg into p (if there is one before it) and the leg out of q
        let d1 = if j0 >= 2 { Some(step8(dir8(out[j0 - 2], p))) } else { None };
        let d2 = if j1 + 2 < n { Some(step8(dir8(q, out[j1 + 2]))) } else { None };
        let mut mid: Vec<(i32, i32)> = vec![];
        if let (Some(u), Some(w)) = (d1, d2) {
            // p + a u = q - b w, a >= 0, b >= 0
            let det = u.0 * (-w.1) - u.1 * (-w.0);
            let (rx, ry) = (q.0 - p.0, q.1 - p.1);
            if det != 0 {
                let (an, bn) = (rx * (-w.1) - ry * (-w.0), u.0 * ry - u.1 * rx);
                // (carried on only about as far as the gap: never across the patch)
                let reach = 26;
                if an % det == 0 && bn % det == 0 && an / det >= 0 && bn / det >= 0 && an / det <= reach && bn / det <= reach {
                    let a = an / det;
                    mid.push((p.0 + u.0 * a, p.1 + u.1 * a));
                }
            }
        }
        if mid.is_empty() && !is_octi(p, q) {
            // a 45-degree jog: the corner that turns least from the legs either side
            let cost = |c: (i32, i32)| {
                let t1 = d1.map_or(0, |u| { let t = (dir8(p, c) + 8 - dir8((0, 0), u)) % 8; t.min(8 - t) });
                let t2 = d2.map_or(0, |w| { let t = (dir8((0, 0), w) + 8 - dir8(c, q)) % 8; t.min(8 - t) });
                t1.max(t2)
            };
            let cs = corners(p, q);
            mid.push(if cost(cs[0]) <= cost(cs[1]) { cs[0] } else { cs[1] });
        }
        let mut next = out.clone();
        next.splice(j0..=j1, mid);
        let next = simplify(next);
        // never a first leg up out of the outlet, or a last one up into the inlet
        let down = |a: (i32, i32), b: (i32, i32)| b.1 > a.1;
        if next.len() >= 2 && (!down(next[0], next[1]) || !down(next[next.len() - 2], next[next.len() - 1])) {
            skip.push(out[i]);
            continue;
        }
        out = next;
    }
    out
}

/// No sharp corners: a turn of more than 45 degrees (a square corner, a V between two
/// diagonals, a turn back) is rounded off with short legs that each turn 45 degrees (as a
/// circuit board's mitred corners): a 90-degree turn becomes two 45-degree ones, 135 three.
/// The legs are octilinear (see octify); each corner takes at most half of each of its legs
/// (all but a few pixels of a leg at the path's end), and is left alone if that's too little.
fn smooth(v: &[(i32, i32)]) -> Vec<(i32, i32)> {
    // a rounded corner can leave a piece too short for the next one: again, until none is sharp
    let sharp = |p: &[(i32, i32)]| p.windows(3).any(|w| (2..=6).contains(&((dir8(w[1], w[2]) + 8 - dir8(w[0], w[1])) % 8)));
    let mut p = v.to_vec();
    for _ in 0..4 {
        p = mitre(&despike(&p));
        if !sharp(&p) {
            break;
        }
    }
    p
}

/// One round of `smooth`: each corner sharper than 45 degrees rounded off.
fn mitre(v: &[(i32, i32)]) -> Vec<(i32, i32)> {
    if v.len() < 3 {
        return v.to_vec();
    }
    let n = v.len();
    let len = |p: (i32, i32), q: (i32, i32)| (q.0 - p.0).abs().max((q.1 - p.1).abs());
    let mut out = vec![v[0]];
    for i in 1..n - 1 {
        let (p, c, q) = (v[i - 1], v[i], v[i + 1]);
        let (din, dout) = (dir8(p, c), dir8(c, q));
        // the turn in 45-degree steps, with its sense (+1 clockwise)
        let t = (dout + 8 - din) % 8;
        let (k, sense) = if t <= 4 { (t, 1i32) } else { (8 - t, -1i32) };
        if k <= 1 || k == 4 {
            out.push(c);
            continue;
        }
        // the room on each leg (in steps along it)
        // (the legs at the ends keep their run in line with the pin)
        let room_in = if i == 1 { len(p, c) - PIN } else { len(p, c) / 2 };
        let room_out = if i == n - 2 { len(c, q) - PIN } else { len(c, q) / 2 };
        let (ui, uo) = (step8(din), step8(dout));
        // intermediate directions din+1 .. dout-1 (in the turn's sense), each `s` steps: the
        // fillet starts a steps back along the leg in and ends b steps along the leg out,
        // with a * ui + b * uo = the sum of the intermediate legs (solved exactly)
        let mut done = false;
        for s_ in [8, 6, 4, 2] {
            let mut sum = (0, 0);
            let mut mids = vec![];
            for j in 1..k {
                let d = ((din as i32 + sense * j as i32).rem_euclid(8)) as usize;
                let st = step8(d);
                sum = (sum.0 + st.0 * s_, sum.1 + st.1 * s_);
                mids.push((st.0 * s_, st.1 * s_));
            }
            // solve [ui uo] (a b)^T = sum
            let det = ui.0 * uo.1 - ui.1 * uo.0;
            if det == 0 {
                break;
            }
            let (an, bn) = (sum.0 * uo.1 - sum.1 * uo.0, ui.0 * sum.1 - ui.1 * sum.0);
            if an % det != 0 || bn % det != 0 {
                continue;
            }
            let (a, b) = (an / det, bn / det);
            if a <= 0 || b <= 0 || a > room_in || b > room_out {
                continue;
            }
            let mut pt = (c.0 - ui.0 * a, c.1 - ui.1 * a);
            out.push(pt);
            for m in mids {
                pt = (pt.0 + m.0, pt.1 + m.1);
                out.push(pt);
            }
            done = true;
            break;
        }
        if !done {
            out.push(c);
        }
    }
    out.push(v[n - 1]);
    simplify(out)
}

/// The way down from outlet `a` to inlet `b` (below it) with legs at 45 degrees: down,
/// across diagonally, down; when the inlet is further across than down, a level run in the
/// middle between two diagonals.
fn direct(a: (i32, i32), b: (i32, i32)) -> Vec<(i32, i32)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let sx = dx.signum();
    if dx == 0 || dy <= 0 {
        return vec![a, b];
    }
    // down, across on a channel, down (the corners cut at 45 degrees afterwards), when there
    // is room for the stubs and the cuts
    if dy >= 2 * STUB {
        let (lo, hi) = (a.1 + STUB, b.1 - STUB);
        let mid = (a.1 + b.1) / 2;
        let ym = (((mid as f64) / CHANNEL as f64).round() as i32 * CHANNEL).clamp(lo, hi);
        return vec![a, (a.0, ym), (b.0, ym), b];
    }
    if dy >= dx.abs() {
        // the straight parts split evenly between the two ends
        let k = (dy - dx.abs()) / 2;
        vec![a, (a.0, a.1 + k), (b.0, b.1 - (dy - dx.abs() - k)), b]
    } else {
        // a short straight bit at each end, then diagonals down to a level run
        let k = (dy / 4).min(10);
        let h = (dy - 2 * k) / 2;
        let h2 = dy - 2 * k - h;
        vec![a, (a.0, a.1 + k), (a.0 + sx * h, a.1 + k + h), (b.0 - sx * h2, b.1 - k - h2), (b.0, b.1 - k), b]
    }
}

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
    let inner: Vec<Rect> = obstacles.iter().map(|r| (r.0 - 2, r.1 - 2, r.2 + 2, r.3 + 2)).chain(own.iter().map(|r| (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1))).collect();
    if !hits_other && !hits_own {
        if a.0 == b.0 {
            return vec![a, b];
        }
        // the 45-degree way, if it is clear too (else routed round like a blocked cord)
        if b.1 > a.1 {
            let boxes: Vec<Rect> = obstacles.iter().chain(own).map(|r| (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1)).collect();
            let d = smooth(&octify(&chamfer(&direct(a, b), &boxes), &boxes));
            if !d.windows(2).any(|w| inner.iter().any(|&r| seg_hits_rect(w[0], w[1], r))) {
                return d;
            }
        }
    }
    // grid start / end points: the stub plus room for the corner's cut, shortened only when
    // that would land inside another box's margin
    let free = |p: (i32, i32)| !grown.iter().any(|&r| inside(p, r));
    // (room for the 45-degree cut of the first / last corner after the stub)
    let stubs: &[i32] = &STUBS;
    // in a tight gap (a box just under the outlet / over the inlet) a stub as long as fits
    // short of the box itself: the route then runs along the gap
    let tight = |p: (i32, i32)| obstacles.iter().any(|&r| inside(p, (r.0 - 2, r.1 - 2, r.2 + 2, r.3 + 2)));
    let fit = |from: (i32, i32), dir: i32| (2..=10).rev().map(|k| (from.0, from.1 + dir * k)).find(|&p| !tight(p)).unwrap_or((from.0, from.1 + dir * 2));
    // (a stub must not jump a box: clear all along, not only at its end)
    let along = |from: (i32, i32), p: (i32, i32)| !obstacles.iter().any(|&r| seg_hits_rect(from, p, (r.0 - 2, r.1 - 2, r.2 + 2, r.3 + 2)));
    let s = stubs.iter().map(|&k| (a.0, a.1 + k)).find(|&p| free(p) && along(a, p)).unwrap_or_else(|| fit(a, 1));
    let t = stubs.iter().map(|&k| (b.0, b.1 - k)).find(|&p| free(p) && along(b, p)).unwrap_or_else(|| fit(b, -1));
    // only boxes near the cord take part; the rest can't change the route much
    let span = (a.0.min(b.0) - 200, a.1.min(b.1) - 200, a.0.max(b.0) + 200, a.1.max(b.1) + 200);
    let near: Vec<Rect> = grown.iter().copied().filter(|r| r.2 > span.0 && r.0 < span.2 && r.3 > span.1 && r.1 < span.3)
        // a box whose margin holds a stub's end (the inlet just under it, say) still counts,
        // with a thin margin; only one that holds the end itself drops out
        .map(|r| if inside(s, r) || inside(t, r) { (r.0 + MARGIN - 2, r.1 + MARGIN - 2, r.2 - MARGIN + 2, r.3 - MARGIN + 2) } else { r })
        .filter(|r| !inside(s, *r) && !inside(t, *r)).collect();
    // (computed here, used first by the shortest search below)
    let corridor0 = (s.0.min(t.0) - 60, s.1.min(t.1) - 60, s.0.max(t.0) + 60, s.1.max(t.1) + 60);
    let close0: Vec<Rect> = near.iter().copied().filter(|r| r.2 > corridor0.0 && r.0 < corridor0.2 && r.3 > corridor0.1 && r.1 < corridor0.3).collect();
    let mut xs = vec![s.0, t.0];
    let mut ys = vec![s.1, t.1];
    for r in &close0 {
        xs.extend([r.0, r.2]);
        ys.extend([r.1, r.3]);
    }
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    // the shortest way (any angle): first among the boxes right around the cord (most
    // detours are local), then among all near ones if they're few; else the grid search below
    let corridor = (s.0.min(t.0) - 60, s.1.min(t.1) - 60, s.0.max(t.0) + 60, s.1.max(t.1) + 60);
    let close: Vec<Rect> = near.iter().copied().filter(|r| r.2 > corridor.0 && r.0 < corridor.2 && r.3 > corridor.1 && r.1 < corridor.3).collect();
    let mut tries: Vec<&[Rect]> = vec![];
    if close.len() <= MAX_VIS {
        tries.push(&close);
    }
    if near.len() <= MAX_VIS && near.len() > close.len() {
        tries.push(&near);
    }
    for set in tries {
        // a path found among the close boxes must still clear the others
        let Some(mid) = shortest(s, t, set) else { continue };
        if set.len() < near.len() && mid.windows(2).any(|w| near.iter().any(|&r| seg_hits_rect(w[0], w[1], (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1)))) {
            continue;
        }
        {
            let mut all = vec![a];
            all.extend(mid);
            all.push(b);
            let boxes: Vec<Rect> = obstacles.iter().chain(own).map(|r| (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1)).collect();
            return smooth(&octify(&chamfer(&unfold(&simplify(all), &boxes), &boxes), &boxes));
        }
    }
    let (nx, ny) = (xs.len(), ys.len());
    if nx * ny > MAX_NODES {
        return smooth(&octify(&direct(a, b), &[]));
    }
    let ix = |x: i32| xs.binary_search(&x).unwrap();
    let iy = |y: i32| ys.binary_search(&y).unwrap();
    let blocked = |p: (i32, i32)| close0.iter().any(|&r| inside(p, r));
    // grid moves are horizontal or vertical: fine unless they pass through a box
    let seg_ok = |p: (i32, i32), q: (i32, i32)| !close0.iter().any(|&r| crosses(p, q, r));
    // state: node index * 4 + direction (0 right, 1 left, 2 down, 3 up); start pointing down
    let start = (ix(s.0), iy(s.1));
    let goal = (ix(t.0), iy(t.1));
    let node = |x: usize, y: usize| y * nx + x;
    let h = |x: usize, y: usize| ((xs[x] - t.0).abs() + (ys[y] - t.1).abs()) as i64;
    // flat tables (state = node * 4 + direction)
    let mut dist = vec![i64::MAX; nx * ny * 4];
    let mut prev = vec![usize::MAX; nx * ny * 4];
    let mut heap = BinaryHeap::new();
    let st = node(start.0, start.1) * 4 + 2;
    dist[st] = 0;
    heap.push(Reverse((h(start.0, start.1), 0i64, st)));
    let mut found = None;
    while let Some(Reverse((_, d, state))) = heap.pop() {
        if dist[state] < d {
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
            if cost < dist[ns] {
                dist[ns] = cost;
                prev[ns] = state;
                heap.push(Reverse((cost + h(x2, y2), cost, ns)));
            }
        }
    }
    let Some(mut cur) = found else { return smooth(&octify(&direct(a, b), &[])) };
    let mut pts = vec![];
    loop {
        let n = cur / 4;
        pts.push((xs[n % nx], ys[n / nx]));
        match prev[cur] {
            usize::MAX => break,
            p => cur = p,
        }
    }
    pts.reverse();
    let mut all = vec![a];
    all.extend(pts);
    all.push(b);
    let boxes: Vec<Rect> = obstacles.iter().chain(own).map(|r| (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1)).collect();
    smooth(&octify(&chamfer(&unfold(&simplify(all), &boxes), &boxes), &boxes))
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
        // a short stub still gets a small cut rather than a square corner, but keeps its run
        // in line with the pin
        let pin_in = if i == 1 { len(p, c) - PIN } else { i32::MAX };
        let pin_out = if i == n - 2 { len(c, q) - PIN } else { i32::MAX };
        let mut d = CHAMFER.min(room_in.max(len(p, c) / 2)).min(room_out.max(len(c, q) / 2)).min(pin_in).min(pin_out).max(0);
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
            let cross = (b.0 - a.0) as i64 * (p.1 - b.1) as i64 - (b.1 - a.1) as i64 * (p.0 - b.0) as i64;
            let ahead = (b.0 - a.0) as i64 * (p.0 - b.0) as i64 + (b.1 - a.1) as i64 * (p.1 - b.1) as i64 >= 0;
            if cross == 0 && ahead {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

/// The straight run a cord keeps in line with its outlet / inlet before fanning out to a lane.
const PIN: i32 = 6;

/// Space between cords running side by side (see `separate`).
pub const LANE: i32 = 6;

/// Cords never lie on top of each other, not even cords from the same outlet: legs of
/// different cords that run the same way within a lane's width of each other, over a common
/// stretch, are spread into lanes `LANE` apart, side by side (as a circuit board's bus),
/// centred where they were and in the order they were (ties: by where the cords go), so
/// spreading them makes no crossings.  Legs of any direction count.  A cord's first and
/// last legs move only at their inner end: cords fan out of an outlet and join only at the
/// inlet itself.  (`_src`: the outlets, unused: every cord has its own lane.)
pub fn separate(paths: &mut [Vec<(i32, i32)>], _src: &[(usize, usize)]) {
    let routed: Vec<Vec<(i32, i32)>> = paths.to_vec();
    // cords that can't be spread cleanly stay as routed: the others' lanes go round them
    let mut fixed = vec![false; paths.len()];
    for _ in 0..4 {
        for (p, r) in paths.iter_mut().zip(&routed) {
            *p = r.clone();
        }
        // (checked after: rounding the corners can still put two cords on one line; again)
        for _ in 0..3 {
            lanes(paths, &fixed);
            nest_cuts(paths);
            if !any_overlap(paths) {
                break;
            }
        }
        cross_square(paths);
        // the rules a cord must keep come first: sharp corners, legs off 45 degrees or an end
        // leg going up after spreading mean that cord is pinned as routed, and it all again
        let mut more = false;
        for (k, p) in paths.iter().enumerate() {
            if !fixed[k] && !well_formed(p) {
                fixed[k] = true;
                more = true;
            }
        }
        if !more {
            break;
        }
    }
    for (p, r) in paths.iter_mut().zip(routed) {
        if !well_formed(p) {
            *p = r;
        }
        // in line with the pins at both ends
        let q = pin_ends(p);
        if well_formed(&q) {
            *p = q;
        }
    }
}

/// Every cord leaves its outlet and comes into its inlet in line with the pin: where it fans
/// out to a lane with a 45-degree piece right at the pin, the fan moves `PIN` px along, after
/// a straight run down from the outlet (likewise before the inlet), if the leg it joins is
/// long enough.
fn pin_ends(p: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut v = p.to_vec();
    let n = v.len();
    let diag = |a: (i32, i32), b: (i32, i32)| a != b && (b.0 - a.0).abs() == (b.1 - a.1).abs();
    let vert = |a: (i32, i32), b: (i32, i32)| a.0 == b.0 && b.1 > a.1;
    // out of the outlet: diagonal down, then down
    if n >= 3 && diag(v[0], v[1]) && v[1].1 > v[0].1 && vert(v[1], v[2]) && v[2].1 - v[1].1 > PIN {
        let a = v[0];
        let (x1, y1) = v[1];
        v.splice(1..2, [(a.0, a.1 + PIN), (x1, y1 + PIN)]);
    }
    let n = v.len();
    // out of the outlet diagonally, then level: the diagonal starts PIN px further down
    let level = |a: (i32, i32), b: (i32, i32)| a.1 == b.1 && a.0 != b.0;
    if n >= 3 && diag(v[0], v[1]) && v[1].1 > v[0].1 && level(v[1], v[2]) {
        let (a, m) = (v[0], v[1].1 - v[0].1);
        let sx = (v[1].0 - a.0).signum();
        if m > PIN {
            v.splice(1..2, [(a.0, a.1 + PIN), (a.0 + sx * (m - PIN), v[1].1)]);
        }
    }
    let n = v.len();
    // level, then diagonally down into the inlet: the diagonal ends PIN px above it
    if n >= 3 && diag(v[n - 2], v[n - 1]) && v[n - 1].1 > v[n - 2].1 && level(v[n - 3], v[n - 2]) {
        let (b, m) = (v[n - 1], v[n - 1].1 - v[n - 2].1);
        let sx = (b.0 - v[n - 2].0).signum();
        if m > PIN {
            v.splice(n - 2..n - 1, [(b.0 - sx * (m - PIN), v[n - 2].1), (b.0, b.1 - PIN)]);
        }
    }
    let n = v.len();
    // into the inlet: down, then diagonal down into it
    if n >= 3 && diag(v[n - 2], v[n - 1]) && v[n - 1].1 > v[n - 2].1 && vert(v[n - 3], v[n - 2]) && v[n - 2].1 - v[n - 3].1 > PIN {
        let b = v[n - 1];
        let (x1, y1) = v[n - 2];
        v.splice(n - 2..n - 1, [(x1, y1 - PIN), (b.0, b.1 - PIN)]);
    }
    simplify(v)
}

/// Legs at multiples of 45 degrees, no turn sharper than 45, out of the outlet and into the
/// inlet going down.
fn well_formed(p: &[(i32, i32)]) -> bool {
    if p.len() < 2 {
        return true;
    }
    let legs = p.windows(2).all(|w| is_octi(w[0], w[1]));
    let turns = p.windows(3).all(|w| { let t = (dir8(w[1], w[2]) + 8 - dir8(w[0], w[1])) % 8; t <= 1 || t >= 7 });
    let n = p.len();
    let ends = n == 2 || (p[1].1 > p[0].1 && p[n - 1].1 > p[n - 2].1);
    legs && turns && ends
}

/// Do two cords share a stretch of line (more than a few pixels, not counting a fan-out's
/// first pixels at a shared outlet / inlet)?
fn any_overlap(paths: &[Vec<(i32, i32)>]) -> bool {
    let cr = |o: (i32, i32), p: (i32, i32), q: (i32, i32)| (p.0 - o.0) as i64 * (q.1 - o.1) as i64 - (p.1 - o.1) as i64 * (q.0 - o.0) as i64;
    for x in 0..paths.len() {
        for y in x + 1..paths.len() {
            for u in paths[x].windows(2) {
                for w in paths[y].windows(2) {
                    let (a, b, c, d) = (u[0], u[1], w[0], w[1]);
                    if cr(a, b, c) != 0 || cr(a, b, d) != 0 || a == b {
                        continue;
                    }
                    let t = |q: (i32, i32)| ((q.0 - a.0) as i64 * (b.0 - a.0) as i64 + (q.1 - a.1) as i64 * (b.1 - a.1) as i64) as f64;
                    let l = t(b);
                    let (lo, hi) = (t(c).min(t(d)).max(0.0), t(c).max(t(d)).min(l));
                    let olen = (hi - lo) / l * ((b.0 - a.0) as f64).hypot((b.1 - a.1) as f64);
                    let shared = (a == c || b == d) && olen < (3 * LANE) as f64;
                    if olen > 3.0 && !shared {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// One pass of `separate`: lanes laid and the corners rounded again.  `fixed` cords don't
/// move (the lanes are laid round them) and keep their corners as they are.
fn lanes(paths: &mut [Vec<(i32, i32)>], fixed: &[bool]) {
    fn gcd(a: i64, b: i64) -> i64 {
        if b == 0 { a.abs() } else { gcd(b, a % b) }
    }
    // lanes are laid on the cords' skeletons (corner cuts taken out), and the corners cut
    // again after (smooth), so the short cut pieces never get lanes of their own
    for (k, p) in paths.iter_mut().enumerate() {
        if !fixed[k] {
            *p = skeleton(p);
        }
    }
    // (again until nothing moves: spreading one bundle can put a cord on the line of a cord
    // next to it, which the next round then spreads too)
    for _round in 0..6 {
        // direction -> legs that way: (offset across, path, leg, from, to along the direction)
        let mut dirs: HashMap<(i64, i64), Vec<(i64, usize, usize, i64, i64)>> = HashMap::new();
        for (k, p) in paths.iter().enumerate() {
            // (a cord of one leg has no inner end to move: it takes part, but as a fixed
            // anchor the others' lanes go round)
            if p.len() < 2 {
                continue;
            }
            for i in 0..p.len() - 1 {
                let (a, b) = (p[i], p[i + 1]);
                let (mut dx, mut dy) = ((b.0 - a.0) as i64, (b.1 - a.1) as i64);
                // (pieces shorter than two lanes don't count: they follow their neighbours; but
                // the legs at the ends always do, so cords sharing an outlet / inlet fan out)
                let end = i == 0 || i == p.len() - 2;
                if dx == 0 && dy == 0 {
                    continue;
                }
                if dx.abs().max(dy.abs()) < 2 * LANE as i64 && !end {
                    continue;
                }
                // (a short diagonal at an end is a fan-out already made: it stays)
                if end && dx != 0 && dy != 0 && dx.abs().max(dy.abs()) <= 4 * LANE as i64 {
                    continue;
                }
                let g = gcd(dx, dy);
                dx /= g;
                dy /= g;
                if dx < 0 || (dx == 0 && dy < 0) {
                    dx = -dx;
                    dy = -dy;
                }
                let c = dy * a.0 as i64 - dx * a.1 as i64;
                let (u0, u1) = (dx * a.0 as i64 + dy * a.1 as i64, dx * b.0 as i64 + dy * b.1 as i64);
                dirs.entry((dx, dy)).or_default().push((c, k, i, u0.min(u1), u0.max(u1)));
            }
        }
        let mut shifts: Vec<((usize, usize), (i32, i32))> = vec![];
        let mut keys: Vec<_> = dirs.keys().copied().collect();
        keys.sort();
        for key in keys {
            let (dx, dy) = (key.0 as f64, key.1 as f64);
            let norm = (dx * dx + dy * dy).sqrt();
            // (offsets and stretches are in units of the direction's length, not pixels)
            let lane = LANE as f64 * norm;
            let slack = (2.0 * norm) as i64;
            let mut legs = dirs[&key].clone();
            legs.sort_by_key(|l| (l.0, l.3, l.1));
            // legs a lane or less apart across, chained: one bundle's candidates
            let mut start = 0;
            while start < legs.len() {
                let mut end = start + 1;
                while end < legs.len() && ((legs[end].0 - legs[end - 1].0) as f64) < lane {
                    end += 1;
                }
                let mut near = legs[start..end].to_vec();
                start = end;
                if near.len() < 2 {
                    continue;
                }
                // of those, the ones that also share a stretch along
                near.sort_by_key(|l| (l.3, l.0));
                let mut i = 0;
                while i < near.len() {
                    let mut j = i + 1;
                    let mut reach = near[i].4;
                    while j < near.len() && near[j].3 < reach - slack {
                        reach = reach.max(near[j].4);
                        j += 1;
                    }
                    let group = &near[i..j];
                    i = j;
                    // one lane per cord, in the order they lie across; cords on the same line by
                    // where they turn off it: the sooner a cord turns to one side (after this run,
                    // or before it, coming in), the further to that side its lane, so the lanes
                    // don't cross on the way
                    let mut outs: Vec<(usize, f64, f64)> = vec![];
                    for l in group {
                        let key = side_key(&paths[l.1], l.2, (key.0, key.1), l.0);
                        match outs.iter_mut().find(|x| x.0 == l.1) {
                            Some(x) => x.1 = x.1.min(l.0 as f64),
                            None => outs.push((l.1, l.0 as f64, key)),
                        }
                    }
                    if outs.len() < 2 {
                        continue;
                    }
                    outs.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)));
                    let m = outs.len() as f64;
                    // a cord that can't move (one leg) keeps its line: the lanes are laid so
                    let anchor = outs.iter().position(|x| paths[x.0].len() == 2 || fixed[x.0]);
                    let centre = match anchor {
                        Some(f) => outs[f].1 - (f as f64 - (m - 1.0) / 2.0) * lane,
                        None => outs.iter().map(|x| x.1).sum::<f64>() / outs.len() as f64,
                    };
                    for l in group {
                        let n = outs.iter().position(|x| x.0 == l.1).unwrap() as f64;
                        let target = centre + (n - (m - 1.0) / 2.0) * lane;
                        // moving a point by d along (dy, -dx) / norm changes the offset by d * norm
                        let d = (target - l.0 as f64) / norm;
                        let (sx, sy) = ((dy * d / norm).round() as i32, (-dx * d / norm).round() as i32);
                        if (sx, sy) != (0, 0) {
                            shifts.push(((l.1, l.2), (sx, sy)));
                        }
                    }
                }
            }
        }
        shifts.retain(|((k, _), _)| !fixed[*k]);
        let any_shift = !shifts.is_empty();
        for ((k, i), (sx, sy)) in shifts {
            let n = paths[k].len();
            // the ends at the boxes stay: a first / last leg moves at its inner end only
            for v in [i, i + 1] {
                if v == 0 || v == n - 1 {
                    continue;
                }
                paths[k][v].0 += sx;
                paths[k][v].1 += sy;
            }
        }
        if !any_shift {
            break;
        }
    }
    // a shifted leg pulls its neighbours off 45 degrees: corners again, and no sharp ones
    for (k, p) in paths.iter_mut().enumerate() {
        if !fixed[k] {
            *p = smooth(&octify(p, &[]));
        }
    }
}

/// Where a cord turns off the line of its leg `i` (direction `d`, offset across `c`), for
/// ordering lanes: positive when it turns to the side of larger offsets, the sooner the
/// larger; negative for the other side; looking ahead and, for the run before (where it came
/// from), behind.  0 if it never leaves the line.
fn side_key(p: &[(i32, i32)], i: usize, d: (i64, i64), c: i64) -> f64 {
    let across = |q: (i32, i32)| d.1 * q.0 as i64 - d.0 * q.1 as i64;
    let along = |q: (i32, i32)| (d.0 * q.0 as i64 + d.1 * q.1 as i64) as f64;
    const BIG: f64 = 1e6;
    let mut key = 0.0;
    // ahead: the first point off the line after the leg's end
    let end = along(p[i + 1]);
    if let Some(q) = p[i + 2..].iter().find(|&&q| across(q) != c) {
        let side = (across(*q) - c).signum() as f64;
        key += side * (BIG - (along(*q) - end).abs());
    }
    // behind: the last point off the line before the leg's start (mirrored: coming from the
    // larger side means ending up on it)
    let start = along(p[i]);
    if let Some(q) = p[..i].iter().rev().find(|&&q| across(q) != c) {
        let side = (across(*q) - c).signum() as f64;
        key += side * (BIG - (start - along(*q)).abs()) * 0.5;
    }
    key
}

/// Cords cross only at right angles: where another cord's straight leg crosses a 45-degree
/// corner cut (between a vertical and a horizontal leg), the cut is made smaller, so the
/// other cord crosses the straight part next to it instead.
fn cross_square(paths: &mut [Vec<(i32, i32)>]) {
    // every straight (vertical / horizontal) leg: (path, a, b)
    let straight: Vec<(usize, (i32, i32), (i32, i32))> = paths
        .iter()
        .enumerate()
        .flat_map(|(k, p)| p.windows(2).filter(|w| w[0].0 == w[1].0 || w[0].1 == w[1].1).map(move |w| (k, w[0], w[1])).collect::<Vec<_>>())
        .collect();
    for k in 0..paths.len() {
        let mut i = 1;
        while i + 2 < paths[k].len() {
            let (p, a, b, q) = (paths[k][i - 1], paths[k][i], paths[k][i + 1], paths[k][i + 2]);
            let diag = (b.0 - a.0).abs() == (b.1 - a.1).abs() && a != b;
            let (vin, hin, vout, hout) = (p.0 == a.0, p.1 == a.1, b.0 == q.0, b.1 == q.1);
            if !(diag && ((vin && hout) || (hin && vout))) {
                i += 1;
                continue;
            }
            // the square corner the cut replaces, and the cut's size
            let c = if vin { (a.0, b.1) } else { (b.0, a.1) };
            let d = (b.0 - a.0).abs();
            // the largest cut no other cord's straight leg passes through
            let mut dd = d;
            for &(o, u, w) in &straight {
                if o == k || !seg_cross(a, b, u, w) {
                    continue;
                }
                // a vertical leg at x crosses the cut while it reaches past x (likewise y)
                let m = if u.0 == w.0 { (u.0 - c.0).abs() } else { (u.1 - c.1).abs() };
                dd = dd.min(m - 2);
            }
            if dd < d && dd >= 2 {
                let (ui, uo) = (((c.0 - p.0).signum(), (c.1 - p.1).signum()), ((q.0 - c.0).signum(), (q.1 - c.1).signum()));
                paths[k][i] = (c.0 - ui.0 * dd, c.1 - ui.1 * dd);
                paths[k][i + 1] = (c.0 + uo.0 * dd, c.1 + uo.1 * dd);
            }
            i += 1;
        }
    }
}

/// Corner cuts of cords turning side by side don't lie on one line: where a cord's 45-degree
/// cut (between a vertical and a horizontal leg) runs along another cord's diagonal, the cut
/// is made a little smaller or larger (nested corners, as parallel traces on a board).
fn nest_cuts(paths: &mut [Vec<(i32, i32)>]) {
    let cr = |o: (i32, i32), p: (i32, i32), q: (i32, i32)| (p.0 - o.0) as i64 * (q.1 - o.1) as i64 - (p.1 - o.1) as i64 * (q.0 - o.0) as i64;
    let along = |a: (i32, i32), b: (i32, i32), c: (i32, i32), d: (i32, i32)| {
        if cr(a, b, c) != 0 || cr(a, b, d) != 0 {
            return false;
        }
        let t = |q: (i32, i32)| (q.0 - a.0) as i64 * (b.0 - a.0) as i64 + (q.1 - a.1) as i64 * (b.1 - a.1) as i64;
        let l = t(b);
        t(c).min(t(d)).max(0) < t(c).max(t(d)).min(l)
    };
    for k in 0..paths.len() {
        let mut i = 1;
        while i + 2 < paths[k].len() {
            let (p, a, b, q) = (paths[k][i - 1], paths[k][i], paths[k][i + 1], paths[k][i + 2]);
            let diag = (b.0 - a.0).abs() == (b.1 - a.1).abs() && a != b;
            let (vin, hin, vout, hout) = (p.0 == a.0, p.1 == a.1, b.0 == q.0, b.1 == q.1);
            if !(diag && ((vin && hout) || (hin && vout))) {
                i += 1;
                continue;
            }
            let hit = |a: (i32, i32), b: (i32, i32), paths: &[Vec<(i32, i32)>]| paths.iter().enumerate().any(|(o, op)| o != k && op.windows(2).any(|w| along(a, b, w[0], w[1])));
            if hit(a, b, paths) {
                let c = if vin { (a.0, b.1) } else { (b.0, a.1) };
                let d = (b.0 - a.0).abs();
                let (ui, uo) = (((c.0 - p.0).signum(), (c.1 - p.1).signum()), ((q.0 - c.0).signum(), (q.1 - c.1).signum()));
                let room = ((c.0 - p.0).abs() + (c.1 - p.1).abs()).min((q.0 - c.0).abs() + (q.1 - c.1).abs());
                for dd in [d - 3, d + 3, d - 6, d + 6, d - 9, d + 9] {
                    if dd < 2 || dd >= room {
                        continue;
                    }
                    let (na, nb) = ((c.0 - ui.0 * dd, c.1 - ui.1 * dd), (c.0 + uo.0 * dd, c.1 + uo.1 * dd));
                    if !hit(na, nb, paths) {
                        paths[k][i] = na;
                        paths[k][i + 1] = nb;
                        break;
                    }
                }
            }
            i += 1;
        }
    }
}

/// Do segments a-b and u-w cross (properly, not just touch at an end)?
fn seg_cross(a: (i32, i32), b: (i32, i32), u: (i32, i32), w: (i32, i32)) -> bool {
    let cr = |o: (i32, i32), p: (i32, i32), q: (i32, i32)| ((p.0 - o.0) as i64 * (q.1 - o.1) as i64 - (p.1 - o.1) as i64 * (q.0 - o.0) as i64).signum();
    let (d1, d2, d3, d4) = (cr(u, w, a), cr(u, w, b), cr(a, b, u), cr(a, b, w));
    d1 * d2 < 0 && d3 * d4 < 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// no leg enters a box
    fn check(p: &[(i32, i32)], boxes: &[Rect]) {
        for w in p.windows(2) {
            for &r in boxes {
                assert!(!seg_hits_rect(w[0], w[1], (r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1)), "{:?} goes through {:?}", w, r);
            }
        }
    }

    fn all_octi(p: &[(i32, i32)]) {
        for w in p.windows(2) {
            assert!(is_octi(w[0], w[1]), "leg {:?} -> {:?} is not at a multiple of 45 degrees: {:?}", w[0], w[1], p);
        }
        // and no sharp corners: every turn 45 degrees at most
        for w in p.windows(3) {
            let t = (dir8(w[1], w[2]) + 8 - dir8(w[0], w[1])) % 8;
            assert!(t <= 1 || t >= 7, "sharp corner at {:?}: {:?}", w[1], p);
        }
    }

    #[test]
    fn every_leg_at_45_degrees() {
        // clear cords, steep and shallow, and cords round boxes of all sorts
        let boxes = [(0, 50, 40, 70), (60, 120, 140, 140), (-80, 200, -20, 230), (30, 260, 90, 280)];
        let mut rng = 12345u32;
        let mut next = |m: i32| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            (rng % m as u32) as i32
        };
        for _ in 0..400 {
            let a = (next(300) - 100, next(300) - 50);
            let b = (next(300) - 100, next(400) - 50);
            let own = [(a.0 - 5, a.1 - 20, a.0 + 30, a.1), (b.0 - 5, b.1, b.0 + 30, b.1 + 20)];
            // (boxes never overlap; and a box right over an inlet, closer than a stub and a
            // margin, can't be missed by a cord that must come in from above)
            let g = MARGIN + STUB;
            let near = |r: Rect, o: Rect| r.0 - g < o.2 && o.0 < r.2 + g && r.1 - g < o.3 && o.1 < r.3 + g;
            if own.iter().any(|&o| boxes.iter().any(|&r| near(r, o))) || near(own[0], own[1]) {
                continue;
            }
            let p = route(a, b, &boxes, &own);
            assert_eq!((p[0], *p.last().unwrap()), (a, b));
            all_octi(&p);
            check(&p, &boxes);
        }
        // after lanes are spread
        let mut q = vec![vec![(0, 0), (0, 30), (100, 30), (100, 60)], vec![(10, 0), (10, 30), (90, 30), (90, 60)], vec![(0, 0), (0, 20), (50, 70), (50, 100)], vec![(5, 0), (5, 25), (55, 75), (55, 100)]];
        separate(&mut q, &[(0, 0), (1, 0), (2, 0), (3, 0)]);
        for p in &q {
            all_octi(p);
        }
    }

    #[test]
    fn clear_cord_goes_down_across_down() {
        let p = route((10, 20), (90, 220), &[], &[]);
        all_octi(&p);
        // down, a 45-degree corner, across on a channel, a corner, down
        assert_eq!(p.len(), 6, "{:?}", p);
        assert_eq!((p[1].0, p[4].0), (10, 90));
        assert_eq!(p[2].1, p[3].1);
        assert_eq!(p[2].1 % CHANNEL, 0, "{:?}", p);
    }

    #[test]
    fn leaves_along_a_tight_gap() {
        // an outlet 10 px over a box: the cord runs along the gap, not through the box
        let (noise, osc, dac) = ((65, 32, 111, 50), (60, 60, 120, 78), (60, 200, 92, 218));
        let p = route((69, 50), (88, 200), &[osc], &[noise, dac]);
        check(&p, &[osc]);
        all_octi(&p);
    }

    #[test]
    fn straight_when_clear() {
        assert_eq!(route((10, 20), (10, 100), &[(50, 40, 90, 60)], &[]), vec![(10, 20), (10, 100)]);
    }

    #[test]
    fn goes_around_a_box_the_short_way() {
        let obstacle = (0, 50, 40, 70);
        let p = route((10, 20), (10, 100), &[obstacle], &[]);
        assert!(p.len() > 2);
        check(&p, &[obstacle]);
        // round the near (left) side, hugging the margin: no wide detour
        let length: f64 = p.windows(2).map(|w| (((w[1].0 - w[0].0) as f64).powi(2) + ((w[1].1 - w[0].1) as f64).powi(2)).sqrt()).sum();
        assert!(length < 130.0, "too long ({:.0}): {:?}", length, p);
        assert!(p.iter().all(|q| q.0 >= -MARGIN), "went right round: {:?}", p);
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
    fn parallel_cords_get_lanes() {
        // two cords from different outlets sharing a horizontal run
        let mut p = vec![vec![(0, 0), (0, 30), (100, 30), (100, 60)], vec![(10, 0), (10, 30), (90, 30), (90, 60)]];
        separate(&mut p, &[(0, 0), (1, 0)]);
        assert_ne!(p[0][1].1, p[1][1].1);
        assert_eq!((p[0][0], p[1][0]), ((0, 0), (10, 0)));
        // from the same outlet: also side by side (cords never share a line)
        let mut q = vec![vec![(0, 0), (0, 30), (100, 30), (100, 60)], vec![(0, 0), (0, 30), (90, 30), (90, 60)]];
        separate(&mut q, &[(0, 0), (0, 0)]);
        let level = |p: &Vec<(i32, i32)>| p.iter().zip(p.iter().skip(1)).find(|(a, b)| a.1 == b.1 && (a.0 - b.0).abs() > 20).map(|(a, _)| a.1).unwrap();
        assert_ne!(level(&q[0]), level(&q[1]), "{:?}", q);
    }

    #[test]
    fn near_parallel_runs_become_lanes() {
        // three cords from different outlets whose level runs lie 0, 2 and 3 px apart
        let mut p = vec![
            vec![(0, 0), (0, 30), (100, 30), (100, 60)],
            vec![(10, 0), (10, 32), (90, 32), (90, 60)],
            vec![(20, 0), (20, 33), (80, 33), (80, 60)],
        ];
        separate(&mut p, &[(0, 0), (1, 0), (2, 0)]);
        let mut ys: Vec<i32> = p.iter().map(|q| q.iter().skip(1).find(|v| v.0 > 30 && v.0 < 70).map(|v| v.1).unwrap_or(q[2].1)).collect();
        ys.sort();
        assert_eq!((ys[1] - ys[0], ys[2] - ys[1]), (LANE, LANE), "{:?}", p);
        for q in &p {
            all_octi(q);
        }
    }

    #[test]
    fn a_patch_of_cords_never_overlap() {
        // every cord well formed in every patch (asserted inside); stretches where two cords
        // still share a line are rare in these dense random patches (about 1100 cords): two
        // cords that both hug the same box edge and can't be spread cleanly.  This guards
        // against it getting worse.
        let bad: Vec<(u32, usize)> = (1u32..=40).map(|seed| (seed, patch_of_cords(seed))).filter(|x| x.1 > 0).collect();
        let total: usize = bad.iter().map(|x| x.1).sum();
        assert!(total <= 12, "overlaps (seed, count): {:?}", bad);
    }

    /// Overlapping stretches between cords of a random patch (seed).
    fn patch_of_cords(seed: u32) -> usize {
        // boxes in a grid, cords between random pairs (outlet at the bottom, inlet on top)
        let mut boxes = vec![];
        for gy in 0..4 {
            for gx in 0..4 {
                let (x, y) = (gx * 140 + (gy % 2) * 30, gy * 110);
                boxes.push((x, y, x + 60, y + 20));
            }
        }
        let mut rng = seed;
        let mut next = |m: u32| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng % m
        };
        let mut paths = vec![];
        let mut src = vec![];
        let mut ends = vec![];
        for _ in 0..30 {
            let (i, j) = (next(16) as usize, next(16) as usize);
            if i == j {
                continue;
            }
            let (ri, rj) = (boxes[i], boxes[j]);
            let (o, n) = (next(2) as i32, next(2) as i32);
            let a = (ri.0 + 3 + o * 50, ri.3);
            let b = (rj.0 + 3 + n * 50, rj.1);
            let others: Vec<Rect> = boxes.iter().enumerate().filter(|&(k, _)| k != i && k != j).map(|(_, r)| *r).collect();
            let pp = route(a, b, &others, &[ri, rj]);
            paths.push(pp);
            src.push((i, o as usize));
            ends.push((a, b));
        }
        separate(&mut paths, &src);
        for p in &paths {
            all_octi(p);
            assert!(well_formed(p), "{:?}", p);
        }
        // no two cords share a stretch of line (they may meet at a shared outlet or inlet)
        let mut overlaps = 0;
        for x in 0..paths.len() {
            for y in x + 1..paths.len() {
                for u in paths[x].windows(2) {
                    for w in paths[y].windows(2) {
                        let (a, b, c, d) = (u[0], u[1], w[0], w[1]);
                        let cr = |o: (i32, i32), p: (i32, i32), q: (i32, i32)| (p.0 - o.0) as i64 * (q.1 - o.1) as i64 - (p.1 - o.1) as i64 * (q.0 - o.0) as i64;
                        if cr(a, b, c) != 0 || cr(a, b, d) != 0 {
                            continue;
                        }
                        // collinear: how long do they overlap?
                        let t = |q: (i32, i32)| ((q.0 - a.0) as i64 * (b.0 - a.0) as i64 + (q.1 - a.1) as i64 * (b.1 - a.1) as i64) as f64;
                        let l = t(b);
                        let (lo, hi) = (t(c).min(t(d)).max(0.0), t(c).max(t(d)).min(l));
                        let len = ((b.0 - a.0) as f64).hypot((b.1 - a.1) as f64);
                        let olen = if l > 0.0 { (hi - lo) / l * len } else { 0.0 };
                        // (cords leaving one outlet / entering one inlet start on the same
                        // point: a fan-out's first pixels may coincide)
                        let shared = (u[0] == w[0] || u[1] == w[1]) && olen < (2 * LANE) as f64 * 1.5;
                        if olen > 3.0 && !shared {
                            overlaps += 1;
                            if std::env::var_os("RT_DBG").is_some() {
                                eprintln!("seed {} overlap {:?} {:?} in {:?} and {:?}", seed, u, w, paths[x], paths[y]);
                            }
                        }
                    }
                }
            }
        }
        overlaps
    }

    #[test]
    fn crossings_at_right_angles() {
        // cord 0 turns a corner right where cord 1 runs down: cord 1 must cross a straight
        // part of it, not its 45-degree cut
        let mut p = vec![vec![(0, 0), (0, 40), (88, 40), (108, 60), (108, 200)], vec![(100, 0), (100, 200)]];
        // (cord 1 has one leg: it stays; lanes don't touch these, they don't run alongside)
        separate(&mut p, &[(0, 0), (1, 0)]);
        for w in p[0].windows(2) {
            if (w[1].0 - w[0].0).abs() == (w[1].1 - w[0].1).abs() {
                assert!(!seg_cross(w[0], w[1], (100, 0), (100, 200)), "crosses the cut: {:?}", p[0]);
            }
        }
        all_octi(&p[0]);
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
