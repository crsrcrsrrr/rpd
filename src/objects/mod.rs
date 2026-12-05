use crate::atom::*;
use crate::engine::*;
use std::collections::HashMap;

pub mod afile;
pub mod term;
pub mod clone;
pub mod control;
pub mod delay;
pub mod ds;
pub mod expr;
pub mod extra;
pub mod file;
pub mod text;
pub mod filters;
pub mod gui;
pub mod list;
pub mod math;
pub mod midi;
pub mod net;
pub mod sf;
pub mod sig;
pub mod tables;
pub mod time;

/// Objects that are rpd's own, not Pd's (listed apart in the editor's object list).
/// Add new rpd-only classes here.
pub const RPD_NATIVE: &[&str] = &["afile~", "term"];

pub fn register_all(r: &mut HashMap<&'static str, Ctor>) {
    control::register(r);
    math::register(r);
    time::register(r);
    gui::register(r);
    list::register(r);
    sig::register(r);
    filters::register(r);
    delay::register(r);
    tables::register(r);
    expr::register(r);
    net::register(r);
    sf::register(r);
    midi::register(r);
    extra::register(r);
    file::register(r);
    text::register(r);
    ds::register(r);
    afile::register(r);
    term::register(r);
    crate::gem::objs::register(r);
}

pub fn argf(args: &[Atom], i: usize, def: f32) -> f32 {
    args.get(i).and_then(|a| a.f()).unwrap_or(def)
}

pub fn args_sym(args: &[Atom], i: usize) -> Option<Sym> {
    args.get(i).and_then(|a| a.s().cloned())
}

/// Treat Pd's "empty" / "-" as no name.
pub fn gui_name(a: Option<&Atom>) -> Option<Sym> {
    match a {
        Some(Atom::S(s)) if &**s != "empty" && &**s != "-" && !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// Distribute a list over inlets, Pd style: atoms 1.. go to inlets 1.. (right to left), then
/// atom 0 to inlet 0.  Returns the first atom for the caller to handle as the left inlet.
pub fn distribute<'a>(m: &'a Msg, set: &mut dyn FnMut(usize, &Atom)) -> Option<&'a Atom> {
    for i in (1..m.args.len()).rev() {
        set(i, &m.args[i]);
    }
    m.args.first()
}

pub fn ok<T: Obj + 'static>(o: T) -> Result<Box<dyn Obj>, String> {
    Ok(Box::new(o))
}
