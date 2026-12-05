//! [term <cols> <rows>]: a terminal in the patch.  The editor runs a shell for each [term]
//! box and draws it there (src/gui/term.rs); without the editor it does nothing.
//!
//! Inlet: any message is typed into the shell as one line (its text plus Return).
//! Outlet: each line the shell prints, as a list (words as symbols, numbers as floats).

use crate::atom::{Atom, Msg};
use crate::engine::{Cx, Obj};
use crate::objects::{ok, Ctor};
use std::collections::HashMap;

pub fn register(r: &mut HashMap<&'static str, Ctor>) {
    r.insert("term", |_, _| ok(Term));
}

pub struct Term;

/// A message as the text Pd would show for it.
fn msg_text(m: &Msg) -> String {
    let args: Vec<String> = m.args.iter().map(|a| a.to_string()).collect();
    match &*m.sel {
        "bang" => String::new(),
        "float" | "list" | "symbol" => args.join(" "),
        s => std::iter::once(s.to_string()).chain(args).collect::<Vec<_>>().join(" "),
    }
}

impl Obj for Term {
    fn ninlets(&self) -> usize {
        1
    }
    fn noutlets(&self) -> usize {
        1
    }
    fn msg(&mut self, _inlet: usize, m: &Msg, cx: &mut Cx) {
        if &*m.sel == "__termline" {
            if !m.args.is_empty() {
                cx.out(0, Msg::list(m.args.clone()));
            }
            return;
        }
        let me = cx.me;
        cx.w.term_in.push((me, msg_text(m)));
    }
}

/// A printed line as atoms: numbers become floats.
pub fn line_atoms(line: &str) -> Vec<Atom> {
    line.split_whitespace()
        .map(|w| match w.parse::<f32>() {
            Ok(f) if f.is_finite() => Atom::F(f),
            _ => Atom::S(crate::atom::sym(w)),
        })
        .collect()
}
