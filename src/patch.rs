//! Loading .pd files.  Subpatches and abstractions are flattened into the engine's object
//! table; a subpatch box is represented by its [inlet]/[outlet] objects.

use crate::atom::*;
use crate::engine::*;
use crate::objects::{self, gui};
use std::path::{Path, PathBuf};

#[derive(Clone)]
enum Entry {
    Obj(ObjId),
    /// subpatch / abstraction box: per inlet and outlet, the object that stands in for it
    /// `insts`: abstraction or clone instance canvases (targets of `#A saved`), `phase`: the
    /// instance `#A saved` goes to (clone's `#A set n`)
    Box { inlets: Vec<ObjId>, outlets: Vec<ObjId>, insts: Vec<CanvasId>, phase: usize },
    /// comment, failed object, scalar...
    Nothing,
}

struct Frame {
    canvas: CanvasId,
    entries: Vec<Entry>,
    args: Vec<Atom>,
    inlets: Vec<(f32, ObjId)>,
    outlets: Vec<(f32, ObjId)>,
    paths: Vec<PathBuf>,
    last_array: Option<Array>,
}

pub fn open_patch(e: &mut Engine, path: &Path, args: &[Atom]) -> Result<CanvasId, String> {
    let path = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    let text = std::fs::read_to_string(&path).map_err(|err| format!("{}: {}", path.display(), err))?;
    open_text(e, &path, &text, args)
}

/// Load patch `text` as a top-level patch named after `path` (which need not exist yet:
/// `pd menunew` makes an empty one this way).
pub fn open_text(e: &mut Engine, path: &Path, text: &str, args: &[Atom]) -> Result<CanvasId, String> {
    let path = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let d0 = e.w.dollar0();
    let canvas = e.new_canvas(None, dir.clone(), &name, d0, false);
    let mut a = vec![Atom::F(d0)];
    a.extend_from_slice(args);
    load(e, canvas, text, a, vec![], 0)?;
    if !e.w.no_loadbang {
        e.loadbang(canvas);
    }
    Ok(canvas)
}

fn atof(a: Option<&TAtom>) -> f32 {
    match a {
        Some(TAtom::F(f)) => *f,
        _ => 0.0,
    }
}

/// Load records into `canvas`.  Returns (inlet objects, outlet objects) sorted by x.
fn load(e: &mut Engine, canvas: CanvasId, text: &str, args: Vec<Atom>, inherited_paths: Vec<PathBuf>, depth: usize) -> Result<(Vec<ObjId>, Vec<ObjId>), String> {
    if depth > 100 {
        return Err("abstraction nesting too deep (recursive abstraction?)".into());
    }
    let recs = parse_records(text);
    let mut stack: Vec<Frame> = vec![];
    let mut result = None;
    for (ri, rec) in recs.iter().enumerate() {
        if rec.len() < 2 {
            continue;
        }
        if rec[0] == TAtom::S(sym("#A")) && matches!(rec[1], TAtom::F(_)) {
            if let (Some(fr), TAtom::F(start)) = (stack.last(), &rec[1]) {
                if let Some(arr) = &fr.last_array {
                    let mut a = arr.borrow_mut();
                    for (i, v) in rec[2..].iter().enumerate() {
                        let idx = *start as usize + i;
                        if idx < a.len() {
                            a[idx] = atof(Some(v));
                        }
                    }
                }
            }
            continue;
        }
        let (TAtom::S(head), TAtom::S(kind)) = (&rec[0], &rec[1]) else { continue };
        match (&**head, &**kind) {
            ("#N", "canvas") => {
                if ri == 0 || stack.is_empty() {
                    stack.push(Frame {
                        canvas,
                        entries: vec![],
                        args: args.clone(),
                        inlets: vec![],
                        outlets: vec![],
                        paths: inherited_paths.clone(),
                        last_array: None,
                    });
                } else {
                    let parent = stack.last().unwrap();
                    let pc = parent.canvas;
                    let name = rec.get(6).map(|a| a.to_text()).unwrap_or_default();
                    let dir = e.canvases[pc].dir.clone();
                    let d0 = e.canvases[pc].dollar0;
                    let c = e.new_canvas(Some(pc), dir, &name, d0, false);
                    let fr = Frame {
                        canvas: c,
                        entries: vec![],
                        args: parent.args.clone(),
                        inlets: vec![],
                        outlets: vec![],
                        paths: parent.paths.clone(),
                        last_array: None,
                    };
                    stack.push(fr);
                }
            }
            ("#N", "struct") => {
                // template declarations at the top of a file (Pd's template_usetemplate)
                let args = match stack.last() {
                    Some(fr) => expand(&rec[2..], &fr.args),
                    None => expand(&rec[2..], &args),
                };
                let mut errs = vec![];
                e.w.ds.use_template(&args, &mut errs);
                for m in errs {
                    e.w.error(&m);
                }
            }
            ("#N", _) => {}
            ("#X", "restore") => {
                if stack.len() < 2 {
                    continue;
                }
                let mut fr = stack.pop().unwrap();
                fr.inlets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
                fr.outlets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
                e.canvases[fr.canvas].outlets = fr.outlets.iter().map(|x| x.1).collect();
                let parent = stack.last_mut().unwrap();
                parent.entries.push(Entry::Box {
                    inlets: fr.inlets.iter().map(|x| x.1).collect(),
                    outlets: fr.outlets.iter().map(|x| x.1).collect(),
                    insts: vec![],
                    phase: 0,
                });
                if let Some(TAtom::S(s)) = rec.get(4) {
                    if &**s == "pd" {
                        let name = rec.get(5).map(|a| a.to_text()).unwrap_or_default();
                        e.rename_canvas(fr.canvas, name);
                    }
                }
            }
            ("#X", "obj") => {
                let fr = stack.last_mut().ok_or("no canvas")?;
                let x = atof(rec.get(2));
                let body = &rec[4.min(rec.len())..];
                let atoms = expand(body, &fr.args);
                let entry = create_obj(e, fr, &atoms, x, depth);
                stack.last_mut().unwrap().entries.push(entry);
            }
            ("#X", "msg") => {
                let fr = stack.last_mut().ok_or("no canvas")?;
                let body = rec[4.min(rec.len())..].to_vec();
                let d0 = e.canvases[fr.canvas].dollar0;
                let obj = gui::MsgBox::new(body, d0);
                let id = e.add(fr.canvas, sym("msg"), Box::new(obj));
                fr.entries.push(Entry::Obj(id));
            }
            ("#X", "floatatom") | ("#X", "symbolatom") | ("#X", "listbox") => {
                let fr = stack.last_mut().ok_or("no canvas")?;
                let atoms = expand(&rec[2..], &fr.args);
                let id = e.next_id();
                let obj = gui::AtomBox::new(kind, &atoms, &mut e.w, id);
                let id = e.add(fr.canvas, kind.clone(), Box::new(obj));
                fr.entries.push(Entry::Obj(id));
            }
            ("#X", "text") => {
                if let Some(fr) = stack.last_mut() {
                    fr.entries.push(Entry::Nothing);
                }
            }
            ("#X", "scalar") => {
                if let Some(fr) = stack.last_mut() {
                    let atoms = expand(&rec[2..], &fr.args);
                    let mut errs = vec![];
                    e.w.ds.read_scalar(fr.canvas, &atoms, &mut 0, &mut errs);
                    for m in errs {
                        e.w.error(&m);
                    }
                    fr.entries.push(Entry::Nothing);
                }
            }
            ("#X", "array") => {
                let fr = stack.last_mut().ok_or("no canvas")?;
                let atoms = expand(&rec[2..], &fr.args);
                let name = atoms.first().and_then(|a| a.s().cloned()).unwrap_or_else(|| sym("array"));
                let size = atoms.get(1).map(|a| a.getf()).unwrap_or(100.0).max(1.0) as usize;
                let id = e.next_id();
                let (obj, arr) = objects::tables::ArrayObj::create(&name, size, &mut e.w, id);
                e.add(fr.canvas, sym("array"), Box::new(obj));
                fr.last_array = Some(arr);
            }
            ("#A", "saved") | ("#A", "set") => {
                let fr = stack.last_mut().ok_or("no canvas")?;
                let args = literal(&rec[2..]);
                if let (Some(Entry::Obj(id)), "set") = (fr.entries.last(), &**kind) {
                    // the newest [text define] / [scalar define] restores its saved contents
                    let id = *id;
                    if matches!(e.name(id), "text" | "scalar") {
                        e.deliver(id, 0, Msg::new(sym("set"), args));
                    }
                } else if let Some(Entry::Box { insts, phase, .. }) = fr.entries.last_mut() {
                    if &**kind == "set" {
                        *phase = args.first().map(|a| a.getf()).unwrap_or(0.0) as usize;
                    } else if let Some(&c) = insts.get(*phase) {
                        e.canvas_saved(c, &args);
                    }
                }
            }
            ("#A", "_state") => {
                // a piece's state kept in the patch: back to the box just made
                let fr = stack.last().ok_or("no canvas")?;
                if let Some(Entry::Obj(id)) = fr.entries.last() {
                    let id = *id;
                    e.deliver(id, 0, Msg::new(sym(rpd_piece::STATE), literal(&rec[2..])));
                    // the state can bring outlets (a field's sensors) before the cords to them
                    e.fit_ports(id);
                }
            }
            ("#A", _) => {
                let fr = stack.last_mut().ok_or("no canvas")?;
                if let (Some(arr), TAtom::F(start)) = (&fr.last_array, &rec[1]) {
                    let mut a = arr.borrow_mut();
                    for (i, v) in rec[2..].iter().enumerate() {
                        let idx = *start as usize + i;
                        if idx < a.len() {
                            a[idx] = atof(Some(v));
                        }
                    }
                }
            }
            ("#X", "connect") => {
                let fr = stack.last().ok_or("no canvas")?;
                let (a, o, b, i) = (atof(rec.get(2)) as usize, atof(rec.get(3)) as usize, atof(rec.get(4)) as usize, atof(rec.get(5)) as usize);
                let src = match fr.entries.get(a) {
                    Some(Entry::Obj(id)) => Some((*id, o)),
                    Some(Entry::Box { outlets, .. }) => outlets.get(o).map(|&id| (id, 0)),
                    _ => None,
                };
                let dst = match fr.entries.get(b) {
                    Some(Entry::Obj(id)) => Some((*id, i)),
                    Some(Entry::Box { inlets, .. }) => inlets.get(i).map(|&id| (id, 0)),
                    _ => None,
                };
                if let (Some((s, so)), Some((d, di))) = (src, dst) {
                    if let Err(err) = e.connect(s, so, d, di) {
                        e.w.error(&err);
                    }
                }
            }
            ("#X", "declare") => {
                let fr = stack.last_mut().ok_or("no canvas")?;
                let atoms = expand(&rec[2..], &fr.args);
                let dir = e.canvases[fr.canvas].dir.clone();
                let mut it = atoms.iter();
                while let Some(a) = it.next() {
                    match a.s().map(|s| &**s) {
                        Some("-path") | Some("-stdpath") => {
                            if let Some(p) = it.next() {
                                let p = PathBuf::from(p.to_string());
                                fr.paths.push(if p.is_absolute() { p } else { dir.join(p) });
                            }
                        }
                        Some("-lib") | Some("-stdlib") => {
                            it.next();
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if stack.len() == 1 && ri == recs.len() - 1 {
            break;
        }
    }
    if let Some(mut fr) = stack.into_iter().next() {
        fr.inlets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        fr.outlets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        result = Some((fr.inlets.iter().map(|x| x.1).collect(), fr.outlets.iter().map(|x| x.1).collect()));
    }
    result.ok_or_else(|| "empty patch".to_string())
}

fn find_abstraction(e: &Engine, fr: &Frame, name: &str) -> Option<PathBuf> {
    locate_abstraction(e, fr.canvas, &fr.paths, name)
}

/// Search the canvas directory, declared paths and global paths for `name.pd`.
pub fn locate_abstraction(e: &Engine, canvas: CanvasId, paths: &[PathBuf], name: &str) -> Option<PathBuf> {
    let file = format!("{}.pd", name);
    let mut dirs: Vec<PathBuf> = vec![e.canvases[canvas].dir.clone()];
    dirs.extend(paths.iter().cloned());
    dirs.extend(e.w.paths.iter().cloned());
    // abstraction packs installed with the pieces manager
    dirs.extend(crate::piece::abstraction_dirs());
    for d in dirs {
        let p = d.join(&file);
        if p.is_file() {
            return Some(p);
        }
        // also allow a library folder holding name/name.pd
        let p = d.join(name).join(&file);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Load an abstraction file into a new canvas.  Returns the box entry.
pub fn load_abstraction(e: &mut Engine, parent: CanvasId, path: &Path, args: &[Atom], depth: usize) -> Result<(CanvasId, Vec<ObjId>, Vec<ObjId>), String> {
    let text = std::fs::read_to_string(path).map_err(|err| format!("{}: {}", path.display(), err))?;
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let d0 = e.w.dollar0();
    let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let c = e.new_canvas(Some(parent), dir, &name, d0, true);
    let mut a = vec![Atom::F(d0)];
    a.extend_from_slice(args);
    let (ins, outs) = load(e, c, &text, a, vec![], depth + 1)?;
    e.canvases[c].outlets = outs.clone();
    Ok((c, ins, outs))
}

fn create_obj(e: &mut Engine, fr: &mut Frame, atoms: &[Atom], x: f32, depth: usize) -> Entry {
    let Some(first) = atoms.first() else {
        return Entry::Nothing;
    };
    let name = first.to_string();
    if name == "clone" {
        let paths = fr.paths.clone();
        return match objects::clone::create_clone(e, fr.canvas, &atoms[1..], &paths, depth) {
            Ok((ins, outs, insts)) => Entry::Box { inlets: ins, outlets: outs, phase: insts.len().saturating_sub(1), insts },
            Err(err) => {
                e.w.error(&format!("clone: {}", err));
                Entry::Nothing
            }
        };
    }
    let piece = !e.registry.contains_key(name.as_str()) && crate::piece::find(&e.w, &e.canvases[fr.canvas].dir, &fr.paths, &name);
    if (!e.registry.contains_key(name.as_str()) && !piece) || name.contains('/') {
        if let Some(p) = find_abstraction(e, fr, &name) {
            return match load_abstraction(e, fr.canvas, &p, &atoms[1..], depth) {
                Ok((c, ins, outs)) => Entry::Box { inlets: ins, outlets: outs, insts: vec![c], phase: 0 },
                Err(err) => {
                    e.w.error(&err);
                    Entry::Nothing
                }
            };
        }
    }
    match e.create(fr.canvas, atoms) {
        Ok(id) => {
            match name.as_str() {
                "inlet" | "inlet~" => fr.inlets.push((x, id)),
                "outlet" | "outlet~" => fr.outlets.push((x, id)),
                _ => {}
            }
            Entry::Obj(id)
        }
        Err(err) => {
            e.w.error(&err);
            Entry::Nothing
        }
    }
}

pub fn find_abstraction_by_canvas(e: &Engine, canvas: CanvasId, name: &str, paths: &[PathBuf]) -> Option<PathBuf> {
    let file = format!("{}.pd", name);
    let mut dirs: Vec<PathBuf> = vec![e.canvases[canvas].dir.clone()];
    dirs.extend(paths.iter().cloned());
    dirs.extend(e.w.paths.iter().cloned());
    dirs.into_iter().map(|d| d.join(&file)).find(|p| p.is_file())
}
