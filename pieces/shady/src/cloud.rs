//! Point clouds from files, for [shady.pcloud]: PLY (ascii, binary little / big endian),
//! OBJ vertices (`v x y z [r g b]`) and text (XYZ / PTS / CSV / TXT: x y z [r g b] a line).

use std::path::Path;

#[derive(Debug, Default, Clone)]
pub struct Cloud {
    /// x y z 1 a point
    pub p: Vec<[f32; 4]>,
    /// r g b 1 a point (0..1), if the file has colours
    pub c: Option<Vec<[f32; 4]>>,
}

impl Cloud {
    /// Centre it and scale it so its longest side spans -1..1.
    pub fn fit(&mut self) {
        if self.p.is_empty() {
            return;
        }
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for q in &self.p {
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
        let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
        let side = (0..3).map(|k| hi[k] - lo[k]).fold(0.0f32, f32::max);
        let s = if side > 0.0 { 2.0 / side } else { 1.0 };
        for q in &mut self.p {
            for k in 0..3 {
                q[k] = (q[k] - mid[k]) * s;
            }
        }
    }

    /// At most `n` points, every k-th kept.
    pub fn thin(&mut self, n: usize) {
        if self.p.len() <= n || n == 0 {
            return;
        }
        let step = self.p.len().div_ceil(n);
        self.p = self.p.iter().step_by(step).copied().collect();
        if let Some(c) = &mut self.c {
            *c = c.iter().step_by(step).copied().collect();
        }
    }
}

pub fn load(path: &Path) -> Result<Cloud, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let c = if data.starts_with(b"ply") {
        ply(&data)?
    } else if ext == "obj" {
        obj(&String::from_utf8_lossy(&data))
    } else {
        text(&String::from_utf8_lossy(&data))
    };
    if c.p.is_empty() {
        return Err("no points in it".into());
    }
    Ok(c)
}

fn rgb(v: [f32; 3]) -> [f32; 4] {
    // 0..255 colours to 0..1
    let s = if v.iter().any(|&x| x > 1.0) { 1.0 / 255.0 } else { 1.0 };
    [v[0] * s, v[1] * s, v[2] * s, 1.0]
}

fn obj(s: &str) -> Cloud {
    let mut c = Cloud::default();
    let mut cols = vec![];
    for l in s.lines() {
        let mut w = l.split_whitespace();
        if w.next() != Some("v") {
            continue;
        }
        let n: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
        if n.len() >= 3 {
            c.p.push([n[0], n[1], n[2], 1.0]);
            cols.push((n.len() >= 6).then(|| rgb([n[3], n[4], n[5]])));
        }
    }
    if !cols.is_empty() && cols.iter().all(Option::is_some) {
        c.c = Some(cols.into_iter().flatten().collect());
    }
    c
}

fn text(s: &str) -> Cloud {
    let mut c = Cloud::default();
    let mut cols = vec![];
    for l in s.lines() {
        let n: Vec<f32> = l.split([' ', '\t', ',', ';']).filter(|x| !x.is_empty()).map_while(|x| x.parse().ok()).collect();
        if n.len() < 3 {
            continue;
        }
        c.p.push([n[0], n[1], n[2], 1.0]);
        // x y z r g b, or x y z intensity r g b (PTS)
        cols.push(match n.len() {
            6 => Some(rgb([n[3], n[4], n[5]])),
            7.. => Some(rgb([n[4], n[5], n[6]])),
            _ => None,
        });
    }
    if !cols.is_empty() && cols.iter().all(Option::is_some) {
        c.c = Some(cols.into_iter().flatten().collect());
    }
    c
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ty {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

fn ty(s: &str) -> Result<Ty, String> {
    Ok(match s {
        "char" | "int8" => Ty::I8,
        "uchar" | "uint8" => Ty::U8,
        "short" | "int16" => Ty::I16,
        "ushort" | "uint16" => Ty::U16,
        "int" | "int32" => Ty::I32,
        "uint" | "uint32" => Ty::U32,
        "float" | "float32" => Ty::F32,
        "double" | "float64" => Ty::F64,
        _ => return Err(format!("PLY type {}", s)),
    })
}

fn size(t: Ty) -> usize {
    match t {
        Ty::I8 | Ty::U8 => 1,
        Ty::I16 | Ty::U16 => 2,
        Ty::I32 | Ty::U32 | Ty::F32 => 4,
        Ty::F64 => 8,
    }
}

enum Prop {
    One(Ty, String),
    List(Ty, Ty),
}

struct Elem {
    name: String,
    n: usize,
    props: Vec<Prop>,
}

/// Reads binary values in the file's byte order.
struct Bin<'a> {
    d: &'a [u8],
    at: usize,
    big: bool,
}

impl Bin<'_> {
    fn get(&mut self, t: Ty) -> Result<f64, String> {
        let n = size(t);
        let b = self.d.get(self.at..self.at + n).ok_or("the PLY file ends early")?;
        self.at += n;
        let mut a = [0u8; 8];
        a[..n].copy_from_slice(b);
        if self.big {
            a[..n].reverse();
        }
        Ok(match t {
            Ty::I8 => a[0] as i8 as f64,
            Ty::U8 => a[0] as f64,
            Ty::I16 => i16::from_le_bytes([a[0], a[1]]) as f64,
            Ty::U16 => u16::from_le_bytes([a[0], a[1]]) as f64,
            Ty::I32 => i32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
            Ty::U32 => u32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
            Ty::F32 => f32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
            Ty::F64 => f64::from_le_bytes(a),
        })
    }
}

fn ply(d: &[u8]) -> Result<Cloud, String> {
    let end = d.windows(10).position(|w| w == b"end_header").ok_or("no PLY header end")?;
    let body = end + 10 + d[end + 10..].iter().position(|&b| b == b'\n').ok_or("no PLY body")? + 1;
    let head = String::from_utf8_lossy(&d[..end]);
    let mut format = "";
    let mut elems: Vec<Elem> = vec![];
    for l in head.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w.as_slice() {
            ["format", f, ..] => format = f,
            ["element", name, n] => elems.push(Elem { name: name.to_string(), n: n.parse().map_err(|_| "bad PLY element count")?, props: vec![] }),
            ["property", "list", a, b, _] => elems.last_mut().ok_or("PLY property before element")?.props.push(Prop::List(ty(a)?, ty(b)?)),
            ["property", t, name] => elems.last_mut().ok_or("PLY property before element")?.props.push(Prop::One(ty(t)?, name.to_string())),
            _ => {}
        }
    }
    // owned copy: `format` borrows `head`
    let format = format.to_string();
    let mut c = Cloud::default();
    let mut cols = vec![];
    let want = |e: &Elem, n: &str| e.props.iter().position(|p| matches!(p, Prop::One(_, m) if m == n));
    match format.as_str() {
        "ascii" => {
            let text = String::from_utf8_lossy(&d[body..]);
            let mut lines = text.lines();
            for e in &elems {
                let (x, y, z) = (want(e, "x"), want(e, "y"), want(e, "z"));
                let (r, g, b) = (want(e, "red").or(want(e, "r")), want(e, "green").or(want(e, "g")), want(e, "blue").or(want(e, "b")));
                for _ in 0..e.n {
                    let l = lines.next().ok_or("the PLY file ends early")?;
                    if e.name != "vertex" {
                        continue;
                    }
                    let v: Vec<f32> = l.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                    let at = |k: Option<usize>| k.and_then(|k| v.get(k)).copied().unwrap_or(0.0);
                    c.p.push([at(x), at(y), at(z), 1.0]);
                    if r.is_some() && g.is_some() && b.is_some() {
                        cols.push(color(&e.props, r, at(r), at(g), at(b)));
                    }
                }
            }
        }
        "binary_little_endian" | "binary_big_endian" => {
            let mut rd = Bin { d: &d[body..], at: 0, big: format == "binary_big_endian" };
            for e in &elems {
                let (x, y, z) = (want(e, "x"), want(e, "y"), want(e, "z"));
                let (r, g, b) = (want(e, "red").or(want(e, "r")), want(e, "green").or(want(e, "g")), want(e, "blue").or(want(e, "b")));
                let mut v = vec![0f32; e.props.len()];
                for _ in 0..e.n {
                    for (k, p) in e.props.iter().enumerate() {
                        match p {
                            Prop::One(t, _) => v[k] = rd.get(*t)? as f32,
                            Prop::List(nt, it) => {
                                let n = rd.get(*nt)? as usize;
                                rd.at += n * size(*it);
                            }
                        }
                    }
                    if e.name == "vertex" {
                        let at = |k: Option<usize>| k.map(|k| v[k]).unwrap_or(0.0);
                        c.p.push([at(x), at(y), at(z), 1.0]);
                        if r.is_some() && g.is_some() && b.is_some() {
                            cols.push(color(&e.props, r, at(r), at(g), at(b)));
                        }
                    }
                }
                if e.name == "vertex" {
                    break;
                }
            }
        }
        f => return Err(format!("PLY format {}", f)),
    }
    if !cols.is_empty() && cols.len() == c.p.len() {
        c.c = Some(cols);
    }
    Ok(c)
}

/// a PLY colour: integer types are 0..255, float ones 0..1
fn color(props: &[Prop], r: Option<usize>, a: f32, b: f32, c: f32) -> [f32; 4] {
    let float = matches!(r.and_then(|k| props.get(k)), Some(Prop::One(Ty::F32 | Ty::F64, _)));
    let s = if float { 1.0 } else { 1.0 / 255.0 };
    [a * s, b * s, c * s, 1.0]
}

/// A binary PLY of points with colours (for the help's sample cloud and the tests).
pub fn write_ply(path: &Path, p: &[[f32; 3]], c: &[[u8; 3]]) -> std::io::Result<()> {
    let mut d = format!(
        "ply\nformat binary_little_endian 1.0\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n",
        p.len()
    )
    .into_bytes();
    for (q, k) in p.iter().zip(c) {
        for v in q {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(k);
    }
    std::fs::write(path, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ply_ascii_with_faces() {
        let s = b"ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n1 2 3 255 0 0\n-1 0 0.5 0 255 0\n3 0 1 2\n";
        let c = ply(s).unwrap();
        assert_eq!(c.p, vec![[1.0, 2.0, 3.0, 1.0], [-1.0, 0.0, 0.5, 1.0]]);
        assert_eq!(c.c.unwrap()[1], [0.0, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn ply_binary_roundtrip() {
        let f = std::env::temp_dir().join("shady-cloud-test.ply");
        write_ply(&f, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]], &[[255, 0, 0], [0, 0, 255]]).unwrap();
        let mut c = load(&f).unwrap();
        assert_eq!(c.p[1], [4.0, 5.0, 6.0, 1.0]);
        assert_eq!(c.c.as_ref().unwrap()[0], [1.0, 0.0, 0.0, 1.0]);
        c.fit();
        assert_eq!(c.p[0], [-1.0, -1.0, -1.0, 1.0]);
        assert_eq!(c.p[1], [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn ply_binary_with_normals_big_endian() {
        let mut d = b"ply\nformat binary_big_endian 1.0\nelement vertex 1\nproperty double x\nproperty double y\nproperty double z\nproperty float nx\nend_header\n".to_vec();
        for v in [1.5f64, -2.0, 0.25] {
            d.extend_from_slice(&v.to_be_bytes());
        }
        d.extend_from_slice(&9.0f32.to_be_bytes());
        let c = ply(&d).unwrap();
        assert_eq!(c.p, vec![[1.5, -2.0, 0.25, 1.0]]);
        assert!(c.c.is_none());
    }

    #[test]
    fn obj_and_text() {
        let c = obj("# x\nv 1 2 3 1 0 0\nv 4 5 6 0 1 0\nf 1 2 3\nvn 0 0 1\n");
        assert_eq!(c.p.len(), 2);
        assert_eq!(c.c.unwrap()[1], [0.0, 1.0, 0.0, 1.0]);
        let c = text("3\n1,2,3,255,128,0\n4,5,6,0,0,255\n");
        assert_eq!(c.p.len(), 2);
        assert!((c.c.unwrap()[0][1] - 128.0 / 255.0).abs() < 1e-6);
        let mut c = text("0 0 0\n1 1 1\n2 2 2\n3 3 3\n");
        assert!(c.c.is_none());
        c.thin(2);
        assert_eq!(c.p.len(), 2);
    }
}
