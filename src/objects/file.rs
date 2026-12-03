//! [file <subcommand>]: filesystem helpers ported from Pd's x_file.c.
//! Outlet 0 carries results, outlet 1 reports failure (bang or the input).
//! Relative paths are relative to the working directory, as in Pd.

use super::*;
use std::path::{Path, PathBuf};

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("file", |a, cx| {
        let sub = match a.first() {
            Some(Atom::S(s)) => s.to_string(),
            _ => "handle".to_string(),
        };
        const KNOWN: &[&str] = &[
            "which", "glob", "isdirectory", "isfile", "size", "delete", "mkdir", "splitext", "splitname", "join", "split", "copy", "move", "cwd", "patchpath",
        ];
        if !KNOWN.contains(&sub.as_str()) {
            return Err(format!("file {}: not implemented", sub));
        }
        let mut paths = vec![cx.dir.to_path_buf()];
        paths.extend(cx.w.paths.iter().cloned());
        ok(File { sub, dir: cx.dir.to_path_buf(), paths })
    });
}

struct File {
    sub: String,
    dir: PathBuf,
    paths: Vec<PathBuf>,
}

fn expand_home(s: &str) -> String {
    if let Some(rest) = s.strip_prefix('~') {
        if let Ok(h) = std::env::var("HOME") {
            return format!("{}{}", h, rest);
        }
    }
    s.to_string()
}

impl File {
    /// Like Pd, relative paths are relative to the working directory (except for `which`).
    fn resolve(&self, s: &str) -> PathBuf {
        PathBuf::from(expand_home(s))
    }
}

/// Shell-style match of one path component: `*`, `?` and `[...]`.
fn wildmatch(pat: &[char], s: &[char]) -> bool {
    match pat.first() {
        None => s.is_empty(),
        Some('*') => (0..=s.len()).any(|i| wildmatch(&pat[1..], &s[i..])),
        Some('?') => !s.is_empty() && wildmatch(&pat[1..], &s[1..]),
        Some('[') => {
            let Some(close) = pat.iter().position(|&c| c == ']') else {
                return !s.is_empty() && s[0] == '[' && wildmatch(&pat[1..], &s[1..]);
            };
            let Some(&c) = s.first() else { return false };
            let set = &pat[1..close];
            let (neg, set) = match set.first() {
                Some('!') | Some('^') => (true, &set[1..]),
                _ => (false, set),
            };
            let mut hit = false;
            let mut i = 0;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == '-' {
                    hit |= set[i] <= c && c <= set[i + 2];
                    i += 3;
                } else {
                    hit |= set[i] == c;
                    i += 1;
                }
            }
            hit != neg && wildmatch(&pat[close + 1..], &s[1..])
        }
        Some(&p) => !s.is_empty() && s[0] == p && wildmatch(&pat[1..], &s[1..]),
    }
}

impl Obj for File {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        2
    }
    fn msg(&mut self, _: usize, m: &Msg, cx: &mut Cx) {
        if !matches!(&*m.sel, "list" | "float" | "symbol" | "bang") {
            cx.error(&format!("file {}: no method for '{}'", self.sub, m.sel));
            return;
        }
        let list = m.to_list();
        let arg = list.first().map(|a| a.to_string()).unwrap_or_default();
        match self.sub.as_str() {
            "cwd" => {
                let d = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
                cx.outsym(0, sym(&d));
            }
            "patchpath" => cx.outsym(0, sym(&self.dir.display().to_string())),
            "isdirectory" | "isfile" => match std::fs::metadata(self.resolve(&arg)) {
                Ok(md) => cx.outf(0, if self.sub == "isfile" { md.is_file() } else { md.is_dir() } as i32 as f32),
                Err(_) => cx.outb(1),
            },
            "size" => match std::fs::metadata(self.resolve(&arg)) {
                Ok(md) if md.is_file() => cx.outf(0, md.len() as f32),
                Ok(md) if md.is_dir() => cx.outf(0, 0.0),
                Ok(_) => cx.outf(0, -1.0),
                Err(_) => cx.outb(1),
            },
            "delete" => {
                let p = self.resolve(&arg);
                let res = if p.is_dir() { std::fs::remove_dir(&p) } else { std::fs::remove_file(&p) };
                match res {
                    Ok(()) => cx.outsym(0, sym(&p.display().to_string())),
                    Err(_) => cx.outb(1),
                }
            }
            "mkdir" => {
                let p = self.resolve(&arg);
                match std::fs::create_dir_all(&p) {
                    Ok(()) => cx.outsym(0, sym(&p.display().to_string())),
                    Err(e) => {
                        cx.error(&format!("failed to create '{}': {}", p.display(), e));
                        cx.outb(1);
                    }
                }
            }
            "copy" | "move" => {
                if list.len() < 2 {
                    cx.error(&format!("file {}: needs a source and a destination", self.sub));
                    return;
                }
                let (src, dst) = (self.resolve(&arg), self.resolve(&list[1].to_string()));
                let dst = if dst.is_dir() { dst.join(src.file_name().unwrap_or_default()) } else { dst };
                let res = if self.sub == "copy" { std::fs::copy(&src, &dst).map(|_| ()) } else { std::fs::rename(&src, &dst) };
                match res {
                    Ok(()) => cx.outlist(0, vec![Atom::S(sym(&src.display().to_string())), Atom::S(sym(&dst.display().to_string()))]),
                    Err(_) => cx.outlist(1, list.clone()),
                }
            }
            "which" => {
                let name = expand_home(&arg);
                let found = if Path::new(&name).is_absolute() {
                    Path::new(&name).exists().then(|| PathBuf::from(&name))
                } else {
                    self.paths.iter().map(|d| d.join(&name)).find(|p| p.exists())
                };
                match found {
                    Some(p) => cx.outlist(0, vec![Atom::S(sym(&p.display().to_string())), Atom::F(0.0)]),
                    None => cx.outsym(1, sym(&arg)),
                }
            }
            "glob" => {
                let pat = expand_home(&arg);
                let only_dirs = pat.ends_with('/') && pat.len() > 1;
                let pat = pat.trim_end_matches('/').to_string();
                let (dirpart, filepat) = match pat.rfind('/') {
                    Some(i) => (pat[..=i].to_string(), pat[i + 1..].to_string()),
                    None => (String::new(), pat.clone()),
                };
                let base = if dirpart.is_empty() { PathBuf::from(".") } else { self.resolve(&dirpart) };
                let fp: Vec<char> = filepat.chars().collect();
                let mut hits = vec![];
                if let Ok(rd) = std::fs::read_dir(&base) {
                    for ent in rd.flatten() {
                        let name = ent.file_name().to_string_lossy().to_string();
                        if name.starts_with('.') && !filepat.starts_with('.') {
                            continue;
                        }
                        let nc: Vec<char> = name.chars().collect();
                        if !wildmatch(&fp, &nc) {
                            continue;
                        }
                        let isdir = ent.path().is_dir();
                        if only_dirs && !isdir {
                            continue;
                        }
                        hits.push((format!("{}{}", dirpart, name), isdir));
                    }
                }
                if hits.is_empty() {
                    cx.outb(1);
                }
                hits.sort();
                for (p, d) in hits {
                    cx.outlist(0, vec![Atom::S(sym(&p)), Atom::F(d as i32 as f32)]);
                }
            }
            "splitext" => {
                let p = arg.replace('\\', "/");
                let last = p.rfind('/').map(|i| i + 1).unwrap_or(0);
                match p[last..].rfind('.') {
                    Some(i) if !p.ends_with('.') => {
                        let i = last + i;
                        cx.outlist(0, vec![Atom::S(sym(&p[..i])), Atom::S(sym(&p[i + 1..]))]);
                    }
                    _ => cx.outsym(1, sym(&p)),
                }
            }
            "splitname" => {
                let p = arg.replace('\\', "/");
                match p.rfind('/') {
                    Some(i) if i > 0 => {
                        if i + 1 < p.len() {
                            cx.outlist(0, vec![Atom::S(sym(&p[..i])), Atom::S(sym(&p[i + 1..]))]);
                        } else {
                            cx.outsym(0, sym(&p[..i]));
                        }
                    }
                    _ => cx.outsym(1, sym(&p)),
                }
            }
            "join" => {
                // a direct port of Pd's do_joinpath, including its quirk that an element
                // ending in '/' suppresses the separator before itself
                let mut s = String::new();
                let mut need_sep = false;
                for a in &list {
                    let part = a.to_string();
                    if part.is_empty() {
                        continue;
                    }
                    if part.ends_with('/') {
                        need_sep = false;
                    }
                    if need_sep {
                        s.push('/');
                    }
                    need_sep = true;
                    s.push_str(&part);
                }
                // do_pathnormalize: collapse runs of '/'
                while s.contains("//") {
                    s = s.replace("//", "/");
                }
                cx.outsym(0, sym(&s));
            }
            "split" => {
                let p = arg.replace('\\', "/");
                let mut parts: Vec<Atom> = vec![];
                if p.starts_with('/') {
                    parts.push(Atom::S(sym("/")));
                }
                parts.extend(p.split('/').filter(|s| !s.is_empty()).map(|s| Atom::S(sym(s))));
                if p.ends_with('/') && p.len() > 1 {
                    cx.outsym(1, sym("/"));
                } else {
                    cx.outb(1);
                }
                cx.outlist(0, parts);
            }
            _ => {}
        }
    }
}
