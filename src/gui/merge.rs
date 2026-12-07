//! Three-way merge of patches, for editing one patch together (src/doctap.rs, [peer]).
//!
//! `merge(base, ours, theirs)`: both sides started from `base`; the result keeps both sides'
//! changes to the top-level canvas, box by box.  Boxes are matched by what they are (their
//! record without the position), so a box moved on one side is still the same box.  A box
//! deleted on either side is gone; a box changed on one side takes that change (on both
//! sides: ours); boxes added on either side are all kept (ours in place, theirs after; a
//! box added on both sides with the very same record is one box).
//! Connections follow their boxes: ours, minus the ones they cut, plus the ones they made.
//! A subpatch is one box (its contents are part of what it is).

/// One record of a .pd file at the top level: an object (counted for connections), or
/// something else kept in its place.
#[derive(Clone, Debug)]
struct Entry {
    /// the records as written (a subpatch: all of its lines; an array: its #A lines too)
    text: String,
    /// what the box is, for matching: the text without the box's position
    key: String,
}

struct Patch {
    head: String,
    boxes: Vec<Entry>,
    /// (from box, outlet, to box, inlet)
    conns: Vec<(usize, usize, usize, usize)>,
    /// records that aren't boxes or connections (#X coords, #X declare ...), kept as written
    rest: Vec<String>,
}

/// Split a .pd file into its records (each ending with an unescaped `;`), each with its `;`.
fn records(text: &str) -> Vec<String> {
    let mut v = vec![];
    let mut cur = String::new();
    let mut esc = false;
    for ch in text.chars() {
        if cur.is_empty() && ch.is_whitespace() {
            continue;
        }
        cur.push(ch);
        if esc {
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else if ch == ';' {
            v.push(std::mem::take(&mut cur));
        }
    }
    if !cur.trim().is_empty() {
        v.push(cur);
    }
    v
}

fn words(r: &str) -> Vec<&str> {
    r.trim_end_matches(';').split_whitespace().collect()
}

/// the record without its position (words 2 and 3 of a box record)
fn unplaced(r: &str) -> String {
    let w = words(r);
    w.iter().enumerate().filter(|(i, _)| !(*i == 2 || *i == 3)).map(|(_, s)| *s).collect::<Vec<_>>().join(" ")
}

const BOX: &[&str] = &["obj", "msg", "text", "floatatom", "symbolatom", "listbox", "scalar"];

fn parse(text: &str) -> Option<Patch> {
    let recs = records(text);
    let mut it = recs.into_iter();
    let head = it.next()?;
    if !head.starts_with("#N canvas") {
        return None;
    }
    let mut p = Patch { head, boxes: vec![], conns: vec![], rest: vec![] };
    let mut block: Option<(String, usize)> = None;
    for r in it {
        let w = words(&r);
        if let Some((b, depth)) = &mut block {
            b.push('\n');
            b.push_str(&r);
            if r.starts_with("#N canvas") {
                *depth += 1;
            } else if r.starts_with("#X restore") {
                *depth -= 1;
                if *depth == 0 {
                    let (b, _) = block.take().unwrap();
                    // a subpatch is what it holds and its name, not where its box sits
                    let mut lines: Vec<&str> = b.lines().collect();
                    let last = unplaced(lines.pop().unwrap_or_default());
                    let key = format!("{}\n{last}", lines.join("\n"));
                    p.boxes.push(Entry { text: b, key });
                }
            }
            continue;
        }
        if r.starts_with("#N canvas") {
            block = Some((r, 1));
        } else if r.starts_with("#X connect") && w.len() >= 6 {
            let n: Vec<usize> = w[2..6].iter().filter_map(|x| x.parse().ok()).collect();
            if n.len() == 4 {
                p.conns.push((n[0], n[1], n[2], n[3]));
            }
        } else if r.starts_with("#A") && !p.boxes.is_empty() {
            // an array's data belongs to the array before it
            let e = p.boxes.last_mut().unwrap();
            e.text.push('\n');
            e.text.push_str(&r);
            e.key.push('\n');
            e.key.push_str(&r);
        } else if w.len() >= 2 && w[0] == "#X" && BOX.contains(&w[1]) {
            p.boxes.push(Entry { key: unplaced(&r), text: r });
        } else {
            p.rest.push(r);
        }
    }
    if block.is_some() {
        return None;
    }
    Some(p)
}

/// For each element of `b`, its match in `a` (longest common subsequence of keys).
fn lcs(a: &[Entry], b: &[Entry]) -> Vec<Option<usize>> {
    let (n, m) = (a.len(), b.len());
    let mut t = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[i][j] = if a[i].key == b[j].key { t[i + 1][j + 1] + 1 } else { t[i + 1][j].max(t[i][j + 1]) };
        }
    }
    let mut out = vec![None; m];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i].key == b[j].key {
            out[j] = Some(i);
            i += 1;
            j += 1;
        } else if t[i + 1][j] >= t[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Merge `ours` and `theirs`, both edited from `base`.  None if one can't be read (then
/// the caller takes `theirs` as it is).
pub fn merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let (b, o, t) = (parse(base)?, parse(ours)?, parse(theirs)?);
    // which base box each of ours / theirs is
    let o_of = lcs(&b.boxes, &o.boxes);
    let t_of = lcs(&b.boxes, &t.boxes);
    let mut b_in_t = vec![None; b.boxes.len()];
    for (j, m) in t_of.iter().enumerate() {
        if let Some(i) = m {
            b_in_t[*i] = Some(j);
        }
    }
    // the result: our boxes they didn't delete, then the ones they added
    let mut out: Vec<String> = vec![];
    let mut from_o = vec![None; o.boxes.len()];
    let mut from_t = vec![None; t.boxes.len()];
    for (j, e) in o.boxes.iter().enumerate() {
        match o_of[j] {
            Some(i) => {
                let Some(tj) = b_in_t[i] else { continue };
                // unchanged here (same record as the base): their version, e.g. a move
                let text = if e.text == b.boxes[i].text { t.boxes[tj].text.clone() } else { e.text.clone() };
                from_o[j] = Some(out.len());
                from_t[tj] = Some(out.len());
                out.push(text);
            }
            None => {
                from_o[j] = Some(out.len());
                out.push(e.text.clone());
            }
        }
    }
    for (j, e) in t.boxes.iter().enumerate() {
        if t_of[j].is_none() {
            // added on both sides, record for record: the same box (e.g. ours, come back
            // to us inside their merge)
            let twin = o.boxes.iter().enumerate().find(|(k, oe)| o_of[*k].is_none() && oe.text == e.text && !from_t.contains(&from_o[*k]));
            if let Some((k, _)) = twin {
                from_t[j] = from_o[k];
                continue;
            }
            from_t[j] = Some(out.len());
            out.push(e.text.clone());
        }
    }
    // connections, in base terms where they can be: cut by them = in base and theirs lost it
    let base_idx = |of: &[Option<usize>], k: usize| of.get(k).copied().flatten();
    let t_base: Vec<(Option<usize>, usize, Option<usize>, usize)> = t.conns.iter().map(|&(a, x, c, y)| (base_idx(&t_of, a), x, base_idx(&t_of, c), y)).collect();
    let cut = |a: usize, x: usize, c: usize, y: usize| b.conns.contains(&(a, x, c, y)) && !t_base.contains(&(Some(a), x, Some(c), y));
    let mut conns: Vec<(usize, usize, usize, usize)> = vec![];
    for &(a, x, c, y) in &o.conns {
        let (Some(ra), Some(rc)) = (from_o.get(a).copied().flatten(), from_o.get(c).copied().flatten()) else { continue };
        if let (Some(ba), Some(bc)) = (base_idx(&o_of, a), base_idx(&o_of, c)) {
            if cut(ba, x, bc, y) {
                continue;
            }
        }
        if !conns.contains(&(ra, x, rc, y)) {
            conns.push((ra, x, rc, y));
        }
    }
    let o_base: Vec<(Option<usize>, usize, Option<usize>, usize)> = o.conns.iter().map(|&(a, x, c, y)| (base_idx(&o_of, a), x, base_idx(&o_of, c), y)).collect();
    for (k, &(a, x, c, y)) in t.conns.iter().enumerate() {
        // made by them (not in the base) ...
        let (ba, bc) = (t_base[k].0, t_base[k].2);
        let in_base = matches!((ba, bc), (Some(ba), Some(bc)) if b.conns.contains(&(ba, x, bc, y)));
        // ... and not cut by us
        if in_base && !o_base.contains(&(ba, x, bc, y)) {
            continue;
        }
        let (Some(ra), Some(rc)) = (from_t.get(a).copied().flatten(), from_t.get(c).copied().flatten()) else { continue };
        if !conns.contains(&(ra, x, rc, y)) {
            conns.push((ra, x, rc, y));
        }
    }
    let mut s = o.head.clone();
    s.push('\n');
    for e in &out {
        s.push_str(e);
        s.push('\n');
    }
    for (a, x, c, y) in conns {
        s.push_str(&format!("#X connect {a} {x} {c} {y};\n"));
    }
    for r in &o.rest {
        s.push_str(r);
        s.push('\n');
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "#N canvas 0 0 400 300 12;\n#X obj 10 10 osc~ 440;\n#X obj 10 50 *~ 0.1;\n#X obj 10 90 dac~;\n#X connect 0 0 1 0;\n#X connect 1 0 2 0;\n";

    #[test]
    fn both_add_a_box() {
        let ours = format!("{BASE}#X obj 100 10 noise~;\n");
        let theirs = format!("{BASE}#X msg 200 10 bang;\n");
        let m = merge(BASE, &ours, &theirs).unwrap();
        assert!(m.contains("noise~") && m.contains("msg 200 10 bang"), "{m}");
        assert_eq!(m.matches("#X connect").count(), 2, "{m}");
    }

    #[test]
    fn their_move_and_our_new_connection() {
        // they move osc~; we add a box connected to *~
        let theirs = BASE.replace("#X obj 10 10 osc~ 440;", "#X obj 60 20 osc~ 440;");
        let ours = BASE.replace("#X connect 0 0 1 0;", "#X connect 0 0 1 0;\n#X connect 3 0 1 1;") + "";
        let ours = ours.replacen("#X obj 10 90 dac~;", "#X obj 10 90 dac~;\n#X obj 200 10 sig~ 0.5;", 1);
        let m = merge(BASE, &ours, &theirs).unwrap();
        assert!(m.contains("#X obj 60 20 osc~ 440;"), "{m}");
        assert!(m.contains("#X connect 3 0 1 1;") && m.contains("sig~ 0.5"), "{m}");
    }

    #[test]
    fn deleted_on_one_side_takes_its_connections() {
        // they delete *~ (and its connections); we change osc~'s text
        let theirs = "#N canvas 0 0 400 300 12;\n#X obj 10 10 osc~ 440;\n#X obj 10 90 dac~;\n";
        let ours = BASE.replace("osc~ 440", "osc~ 220");
        let m = merge(BASE, &ours, theirs).unwrap();
        assert!(!m.contains("*~") && m.contains("osc~ 220") && !m.contains("connect"), "{m}");
    }

    #[test]
    fn a_cut_connection_stays_cut() {
        let theirs = BASE.replace("#X connect 1 0 2 0;\n", "");
        let ours = format!("{BASE}#X obj 100 10 noise~;\n");
        let m = merge(BASE, &ours, &theirs).unwrap();
        assert!(m.contains("#X connect 0 0 1 0;") && !m.contains("#X connect 1 0 2 0;") && m.contains("noise~"), "{m}");
    }

    #[test]
    fn subpatches_and_escapes() {
        let base = "#N canvas 0 0 400 300 12;\n#N canvas 0 0 200 200 sub 0;\n#X obj 10 10 inlet;\n#X restore 10 10 pd sub;\n#X msg 10 50 a \\; b;\n";
        let ours = base.replace("#X restore 10 10 pd sub;", "#X restore 80 80 pd sub;");
        let theirs = format!("{base}#X obj 10 90 print;\n#X connect 0 0 2 0;\n");
        let m = merge(base, &ours, &theirs).unwrap();
        assert!(m.contains("#X restore 80 80 pd sub;") && m.contains("a \\; b;") && m.contains("#X connect 0 0 2 0;"), "{m}");
    }

    #[test]
    fn the_same_box_added_on_both_sides_is_one() {
        let ours = format!("{BASE}#X obj 100 10 noise~;\n#X connect 3 0 1 1;\n");
        let theirs = format!("{BASE}#X obj 100 10 noise~;\n#X msg 200 10 bang;\n#X connect 3 0 1 1;\n");
        let m = merge(BASE, &ours, &theirs).unwrap();
        assert_eq!(m.matches("noise~").count(), 1, "{m}");
        assert_eq!(m.matches("#X connect 3 0 1 1;").count(), 1, "{m}");
        assert!(m.contains("bang"), "{m}");
    }

    #[test]
    fn unchanged_ours_is_theirs() {
        let theirs = BASE.replace("#X connect 0 0 1 0;", "#X obj 100 10 noise~;\n#X connect 0 0 1 0;") + "#X connect 3 0 1 1;\n";
        assert_eq!(merge(BASE, BASE, &theirs).unwrap(), theirs);
    }
}
