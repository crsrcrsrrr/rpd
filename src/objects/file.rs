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
            "which", "glob", "isdirectory", "isfile", "size", "delete", "mkdir", "splitext", "splitname", "join", "split", "copy", "move", "cwd", "patchpath", "stat", "normalize", "isabsolute",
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
        if let Some(h) = crate::paths::home() {
            return format!("{}{}", h.display(), rest);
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
            "isabsolute" => {
                let p = expand_home(&arg);
                cx.outf(0, (p.starts_with('/') || p.starts_with('~')) as i32 as f32);
            }
            "normalize" => {
                let mut notes = vec![];
                let (check, out) = normalize(&expand_home(&arg).replace('\\', "/"), &mut notes);
                for n in notes {
                    cx.post(&n);
                }
                cx.outf(1, check as f32);
                cx.outsym(0, sym(&out));
            }
            "stat" => match stat(&expand_home(&arg)) {
                Some(v) => {
                    for (sel, args) in v {
                        cx.out(0, Msg::anything(sel, args));
                    }
                }
                None => cx.outb(1),
            },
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

/// Pd's do_checkpathname: 1 (and a note) if a component would be a problem on Windows
/// (Pd only warns on other systems), else 0.
fn check_component(p: &str, notes: &mut Vec<String>) -> i32 {
    if let Some(c) = p.chars().find(|&c| matches!(c, ':' | '\\' | '<' | '>' | '|' | '"' | '?' | '*') || (c as u32) < 32) {
        let ill = if c == ':' || c == '\\' { "reserved" } else { "illegal" };
        notes.push(format!("cross-platform issue: the path \"{}\" contains the character '{}', which is {} on MSW.", p, c, ill));
        return 1;
    }
    let b = p.as_bytes();
    if b.len() >= 3 && p.is_char_boundary(3) {
        let up = p[..3].to_ascii_uppercase();
        let after = |i: usize| b.get(i).is_none_or(|&c| c == b'.');
        if ["AUX", "CON", "NUL", "PRN"].contains(&up.as_str()) && after(3) {
            notes.push(format!("cross-platform issue: the path \"{}\" contains the name '{}' which is reserved on MSW.", p, up));
            return 1;
        }
        if ["COM", "LPT"].contains(&up.as_str()) && b.get(3).is_some_and(|c| (b'1'..=b'9').contains(c)) && after(4) {
            notes.push(format!("cross-platform issue: the path \"{}\" contains the name '{}[1-9]' which is reserved on MSW.", p, up));
            return 1;
        }
    }
    0
}

/// [file normalize] (x_file.c file_normalize_symbol): (check level, normalized path).
fn normalize(path: &str, notes: &mut Vec<String>) -> (i32, String) {
    let isabs = path.starts_with('/') || path.starts_with('~');
    let isabs_n = isabs as usize;
    // do_splitpath
    let mut parts: Vec<Option<String>> = vec![];
    if path.starts_with('/') {
        parts.push(Some("/".into()));
    }
    let trimmed_end = path.ends_with('/');
    parts.extend(path.split('/').filter(|x| !x.is_empty()).map(|x| Some(x.to_string())));
    let suffix = trimmed_end || path.is_empty();
    // (Pd's isabs for "~..." is set but there's no "/" element; it skips element 0 all the same)
    for p in parts.iter_mut().skip(isabs_n) {
        if p.as_deref() == Some(".") {
            *p = None;
        }
    }
    loop {
        let mut changed = false;
        let mut last: Option<usize> = None;
        for i in isabs_n..parts.len() {
            let Some(s) = parts[i].clone() else { continue };
            if s == ".." {
                if let Some(l) = last {
                    parts[l] = None;
                    parts[i] = None;
                    changed = true;
                }
                last = None;
            } else {
                last = Some(i);
            }
        }
        if !changed {
            break;
        }
    }
    if isabs {
        for i in isabs_n..parts.len() {
            match parts[i].as_deref() {
                None => continue,
                Some("..") => parts[i] = None,
                _ => break,
            }
        }
    }
    // do_joinpath
    let mut buf = String::new();
    let mut need_sep = false;
    for p in parts.iter().flatten() {
        if p.is_empty() {
            continue;
        }
        if p.ends_with('/') {
            need_sep = false;
        }
        if need_sep {
            buf.push('/');
        }
        need_sep = true;
        buf.push_str(p);
    }
    if suffix {
        buf.push('/');
    }
    while buf.contains("//") {
        buf = buf.replace("//", "/");
    }
    let check = parts.iter().flatten().map(|p| check_component(p, notes)).max().unwrap_or(0);
    let out = if !buf.is_empty() {
        if !isabs && buf == "/" {
            "./".to_string()
        } else {
            buf
        }
    } else if suffix {
        "./".into()
    } else {
        ".".into()
    };
    (check, out)
}

#[cfg(unix)]
#[repr(C)]
struct Tm {
    sec: i32,
    min: i32,
    hour: i32,
    mday: i32,
    mon: i32,
    year: i32,
    wday: i32,
    yday: i32,
    isdst: i32,
    gmtoff: std::ffi::c_long,
    zone: *const std::ffi::c_char,
}
#[cfg(unix)]
extern "C" {
    fn access(path: *const std::ffi::c_char, mode: i32) -> i32;
    fn geteuid() -> u32;
    fn localtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm;
}

/// [file stat] (x_file.c file_stat_symbol): the messages it outputs, or None on failure.
#[cfg(unix)]
fn stat(path: &str) -> Option<Vec<(&'static str, Vec<Atom>)>> {
    use std::os::unix::fs::MetadataExt;
    let md = std::fs::metadata(path).ok()?;
    let is_link = std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false);
    let c = std::ffi::CString::new(path).ok()?;
    let acc = |m: i32| (unsafe { access(c.as_ptr(), m) } == 0) as i32 as f32;
    let (r, w, x) = (acc(4), acc(2), acc(1));
    let owned = (unsafe { geteuid() } == md.uid()) as i32 as f32;
    let fmt = md.mode() & 0o170000;
    let size = match fmt {
        0o100000 | 0o120000 => md.size() as i32 as f32,
        0o040000 => 0.0,
        _ => -1.0,
    };
    let ty = match fmt {
        0o100000 => "file",
        0o040000 => "directory",
        0o060000 => "blockdevice",
        0o020000 => "characterdevice",
        0o010000 => "pipe",
        0o120000 => "symlink",
        0o140000 => "socket",
        _ => "unknown",
    };
    let f = |v: f32| vec![Atom::F(v)];
    let time = |t: i64| -> Vec<Atom> {
        let mut tm: Tm = unsafe { std::mem::zeroed() };
        unsafe { localtime_r(&t, &mut tm) };
        [tm.year + 1900, tm.mon + 1, tm.mday, tm.hour, tm.min, tm.sec, tm.isdst].iter().map(|v| Atom::F(*v as f32)).collect()
    };
    Some(vec![
        ("size", f(size)),
        ("readable", f(r)),
        ("writable", f(w)),
        ("executable", f(x)),
        ("owned", f(owned)),
        ("isfile", f(md.is_file() as i32 as f32)),
        ("isdirectory", f(md.is_dir() as i32 as f32)),
        ("issymlink", f(is_link as i32 as f32)),
        ("uid", f(md.uid() as i32 as f32)),
        ("gid", f(md.gid() as i32 as f32)),
        ("permissions", f((md.mode() & 0o777) as f32)),
        ("type", vec![Atom::S(sym(ty))]),
        ("atime", time(md.atime())),
        ("mtime", time(md.mtime())),
    ])
}

/// [file stat] on Windows, as Pd there reports it (_stat): no owners, permissions from
/// the read-only flag, times in local time.
#[cfg(windows)]
fn stat(path: &str) -> Option<Vec<(&'static str, Vec<Atom>)>> {
    #[repr(C)]
    struct Tm([i32; 9]); // sec min hour mday mon year wday yday isdst
    extern "C" {
        fn _localtime64_s(tm: *mut Tm, t: *const i64) -> i32;
    }
    let md = std::fs::metadata(path).ok()?;
    let is_link = std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false);
    let ro = md.permissions().readonly();
    let exe = md.is_dir()
        || std::path::Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| ["exe", "com", "bat", "cmd"].contains(&e.to_ascii_lowercase().as_str()));
    let (r, w, x) = (1.0, (!ro) as i32 as f32, exe as i32 as f32);
    let size = if md.is_file() { md.len() as i32 as f32 } else if md.is_dir() { 0.0 } else { -1.0 };
    let ty = if is_link { "symlink" } else if md.is_file() { "file" } else if md.is_dir() { "directory" } else { "unknown" };
    let mut perm = 0o444 | if ro { 0 } else { 0o222 };
    if exe {
        perm |= 0o111;
    }
    let f = |v: f32| vec![Atom::F(v)];
    let secs = |t: std::io::Result<std::time::SystemTime>| -> i64 {
        t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
    };
    let time = |t: i64| -> Vec<Atom> {
        let mut tm = Tm([0; 9]);
        unsafe { _localtime64_s(&mut tm, &t) };
        let v = tm.0;
        [v[5] + 1900, v[4] + 1, v[3], v[2], v[1], v[0], v[8]].iter().map(|v| Atom::F(*v as f32)).collect()
    };
    Some(vec![
        ("size", f(size)),
        ("readable", f(r)),
        ("writable", f(w)),
        ("executable", f(x)),
        ("owned", f(1.0)),
        ("isfile", f(md.is_file() as i32 as f32)),
        ("isdirectory", f(md.is_dir() as i32 as f32)),
        ("issymlink", f(is_link as i32 as f32)),
        ("uid", f(0.0)),
        ("gid", f(0.0)),
        ("permissions", f(perm as f32)),
        ("type", vec![Atom::S(sym(ty))]),
        ("atime", time(secs(md.accessed()))),
        ("mtime", time(secs(md.modified()))),
    ])
}
