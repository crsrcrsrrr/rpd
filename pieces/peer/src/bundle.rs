//! What goes with a patch when it is sent: the patch, the abstractions it uses (found beside
//! it, or in the folders its [declare -path] names, recursively) and the files it names
//! (sounds, tables, texts, pictures, models) -- everything under the patch's folder.
//! And the other way: where received files go, safely.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// files a patch may name that travel with it
const MEDIA: &[&str] = &["wav", "aif", "aiff", "flac", "mp3", "ogg", "txt", "json", "mid", "midi", "png", "jpg", "jpeg", "gif", "ts", "coll", "seq", "glsl", "frag", "vert", "lua"];

/// One file of a bundle: its path relative to the patch's folder (with /), and its bytes.
#[derive(Clone, Debug)]
pub struct Item {
    pub rel: String,
    pub data: Vec<u8>,
}

impl Item {
    pub fn sha256(&self) -> String {
        hex(&Sha256::digest(&self.data))
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

/// the words of a patch file (atoms, with Pd's escapes undone)
fn words(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut esc = false;
    for c in text.chars() {
        if esc {
            cur.push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c.is_whitespace() || c == ';' || c == ',' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn rel_of(root: &Path, p: &Path) -> Option<String> {
    let r = p.strip_prefix(root).ok()?;
    let mut parts = vec![];
    for c in r.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The patch at `main` and what it uses.  The first item is the patch.
pub fn gather(main: &Path) -> Result<Vec<Item>, String> {
    let root = main.parent().ok_or("no folder")?.canonicalize().map_err(|e| e.to_string())?;
    let main = main.canonicalize().map_err(|e| format!("{}: {e}", main.display()))?;
    let mut found: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut order = vec![];
    let mut todo = vec![main.clone()];
    while let Some(p) = todo.pop() {
        let Some(rel) = rel_of(&root, &p) else { continue };
        if found.contains_key(&rel) {
            continue;
        }
        found.insert(rel.clone(), p.clone());
        order.push(rel);
        if p.extension().map(|e| e == "pd").unwrap_or(false) {
            let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let here = p.parent().unwrap().to_path_buf();
            let ws = words(&text);
            // [declare -path x]: more folders to look in
            let mut dirs = vec![here.clone()];
            for w in ws.windows(2) {
                if w[0] == "-path" || w[0] == "-stdpath" {
                    dirs.push(here.join(&w[1]));
                }
            }
            for w in &ws {
                if w.len() > 200 || w.starts_with('#') || w.parse::<f64>().is_ok() {
                    continue;
                }
                for d in &dirs {
                    let abs = d.join(format!("{w}.pd"));
                    if abs.is_file() {
                        if let Ok(c) = abs.canonicalize() {
                            todo.push(c);
                        }
                    }
                    let f = d.join(w);
                    let media = f.extension().and_then(|e| e.to_str()).map(|e| MEDIA.contains(&e.to_ascii_lowercase().as_str())).unwrap_or(false);
                    if media && f.is_file() {
                        if let Ok(c) = f.canonicalize() {
                            todo.push(c);
                        }
                    }
                }
            }
        }
    }
    order
        .into_iter()
        .map(|rel| {
            let p = &found[&rel];
            std::fs::read(p).map(|data| Item { rel, data }).map_err(|e| format!("{}: {e}", p.display()))
        })
        .collect()
}

/// A received file's relative path, if it is safe: plain names only, no .. or roots.
pub fn safe_rel(rel: &str) -> Option<PathBuf> {
    let mut p = PathBuf::new();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains('\\') || part.contains(':') || part.starts_with('~') {
            return None;
        }
        p.push(part);
    }
    (!p.as_os_str().is_empty()).then_some(p)
}

/// a name safe as one folder name
pub fn safe_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect();
    let t = t.trim_matches('.').to_string();
    if t.is_empty() {
        "peer".into()
    } else {
        t
    }
}

/// Where a bundle from `from` with main file `main` goes: <root>/<from>/<patch name>[-n].
pub fn destination(root: &Path, from: &str, main: &str) -> PathBuf {
    let stem = Path::new(main).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "patch".into());
    let base = root.join(safe_name(from));
    let mut d = base.join(safe_name(&stem));
    let mut k = 2;
    while d.exists() {
        d = base.join(format!("{}-{k}", safe_name(&stem)));
        k += 1;
    }
    d
}

/// ~/Documents/Pd/peer
pub fn inbox() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    std::env::var_os("RPD_PEER_INBOX").map(PathBuf::from).unwrap_or_else(|| home.join("Documents").join("Pd").join("peer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gathers_abstractions_and_sounds() {
        let d = std::env::temp_dir().join(format!("peer-gather-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("abs")).unwrap();
        std::fs::write(d.join("main.pd"), "#N canvas 0 0 400 300 12;\n#X declare -path abs;\n#X obj 10 10 voice 3;\n#X msg 10 40 read -resize kick.wav k;\n#X obj 10 70 osc~ 440;\n").unwrap();
        std::fs::write(d.join("abs/voice.pd"), "#N canvas 0 0 400 300 12;\n#X obj 10 10 inner;\n").unwrap();
        std::fs::write(d.join("abs/inner.pd"), "#N canvas 0 0 400 300 12;\n").unwrap();
        std::fs::write(d.join("kick.wav"), b"RIFF").unwrap();
        std::fs::write(d.join("other.pd"), "#N canvas 0 0 400 300 12;\n").unwrap();
        let v = gather(&d.join("main.pd")).unwrap();
        let names: Vec<&str> = v.iter().map(|i| i.rel.as_str()).collect();
        assert_eq!(names[0], "main.pd");
        for n in ["abs/voice.pd", "abs/inner.pd", "kick.wav"] {
            assert!(names.contains(&n), "{names:?}");
        }
        assert!(!names.contains(&"other.pd"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unsafe_paths_refused() {
        for bad in ["../x.pd", "/etc/passwd", "a/../../b", "", "a//b", "C:\\x", "~/x"] {
            assert!(safe_rel(bad).is_none(), "{bad}");
        }
        assert_eq!(safe_rel("abs/voice.pd").unwrap(), PathBuf::from("abs").join("voice.pd"));
    }
}
