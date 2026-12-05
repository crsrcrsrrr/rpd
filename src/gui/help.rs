//! Finding an object's help patch in the Pd installation (rpd has none of its own; Pd's
//! help patches run in rpd).  Pd names many help files after a family rather than the class
//! (dac~ -> adc~_dac~, + -> binops ...): HELP_NAMES is that mapping, taken from Pd's sources
//! (class_sethelpsymbol).

use std::path::{Path, PathBuf};

/// class -> help file name (without "-help.pd") where they differ
const HELP_NAMES: &[(&str, &str)] = &[
    ("!=", "binops-other"),
    ("%", "binops-other"),
    ("&", "binops-other"),
    ("&&", "binops-other"),
    ("*", "binops"),
    ("*~", "binops-tilde"),
    ("+", "binops"),
    ("+~", "binops-tilde"),
    ("-", "binops"),
    ("-~", "binops-tilde"),
    ("/", "binops"),
    ("/~", "binops-tilde"),
    ("<", "binops-other"),
    ("<<", "binops-other"),
    ("<=", "binops-other"),
    ("==", "binops-other"),
    (">", "binops-other"),
    (">=", "binops-other"),
    (">>", "binops-other"),
    ("abs", "unops"),
    ("adc~", "adc~_dac~"),
    ("array", "array-object"),
    ("array define", "array-object"),
    ("array get", "array-object"),
    ("array max", "array-object"),
    ("array min", "array-object"),
    ("array quantile", "array-object"),
    ("array random", "array-object"),
    ("array set", "array-object"),
    ("array size", "array-object"),
    ("array sum", "array-object"),
    ("atan", "trigonometric"),
    ("atan2", "trigonometric"),
    ("b", "bang"),
    ("bendin", "midi"),
    ("bendout", "midi"),
    ("catch~", "throw~-catch~"),
    ("cos", "trigonometric"),
    ("ctlin", "midi"),
    ("ctlout", "midi"),
    ("dac~", "adc~_dac~"),
    ("del", "delay"),
    ("delread4~", "delay-tilde-objects"),
    ("delread~", "delay-tilde-objects"),
    ("delwrite~", "delay-tilde-objects"),
    ("div", "binops-other"),
    ("drawcurve", "draw-shapes"),
    ("drawnumber", "drawtext"),
    ("drawpolygon", "draw-shapes"),
    ("drawsymbol", "drawtext"),
    ("exp", "unops"),
    ("expr~", "expr"),
    ("f", "float"),
    ("fexpr~", "expr"),
    ("file define", "file"),
    ("filledcurve", "draw-shapes"),
    ("filledpolygon", "draw-shapes"),
    ("fswap", "swap"),
    ("fudiformat", "fudi-format-parse"),
    ("fudiparse", "fudi-format-parse"),
    ("gatom", "gui-boxes"),
    ("hdl", "radio"),
    ("hradio", "radio"),
    ("hsl", "sliders"),
    ("hslider", "sliders"),
    ("i", "int"),
    ("ifft~", "fft~"),
    ("inlet", "inlet-outlet"),
    ("inlet~", "inlet-outlet"),
    ("key", "key-input"),
    ("keyname", "key-input"),
    ("keyup", "key-input"),
    ("log", "binops"),
    ("log~", "binops-tilde"),
    ("max", "binops"),
    ("max~", "binops-tilde"),
    ("midiin", "midi"),
    ("midiout", "midi"),
    ("midirealtimein", "midi"),
    ("min", "binops"),
    ("min~", "binops-tilde"),
    ("mod", "binops-other"),
    ("my_canvas", "cnv"),
    ("my_numbox", "nbx"),
    ("netreceive", "netsend-receive"),
    ("netsend", "netsend-receive"),
    ("notein", "midi"),
    ("noteout", "midi"),
    ("oscformat", "osc-format-parse"),
    ("oscparse", "osc-format-parse"),
    ("outlet", "inlet-outlet"),
    ("outlet~", "inlet-outlet"),
    ("page", "canvas"),
    ("pd", "canvas"),
    ("pgmin", "midi"),
    ("pgmout", "midi"),
    ("polytouchin", "midi"),
    ("polytouchout", "midi"),
    ("pow", "binops"),
    ("pow~", "binops-tilde"),
    ("r", "send-receive"),
    ("radiobut", "radio"),
    ("radiobutton", "radio"),
    ("rdb", "radio"),
    ("receive", "send-receive"),
    ("receive~", "send-receive-tilde"),
    ("rfft~", "fft~"),
    ("rifft~", "fft~"),
    ("r~", "send-receive-tilde"),
    ("s", "send-receive"),
    ("scalar", "scalar-object"),
    ("scalar define", "scalar-object"),
    ("sel", "select"),
    ("send", "send-receive"),
    ("send~", "send-receive-tilde"),
    ("sin", "trigonometric"),
    ("sqrt", "unops"),
    ("switch~", "block~"),
    ("sysexin", "midi"),
    ("s~", "send-receive-tilde"),
    ("t", "trigger"),
    ("table", "array-object"),
    ("tabreceive~", "tabsend-receive~"),
    ("tabsend~", "tabsend-receive~"),
    ("tan", "trigonometric"),
    ("text", "text-object"),
    ("text define", "text-object"),
    ("text delete", "text-object"),
    ("text fromlist", "text-object"),
    ("text get", "text-object"),
    ("text insert", "text-object"),
    ("text search", "text-object"),
    ("text sequence", "text-object"),
    ("text set", "text-object"),
    ("text size", "text-object"),
    ("text tolist", "text-object"),
    ("tgl", "toggle"),
    ("throw~", "throw~-catch~"),
    ("touchin", "midi"),
    ("touchout", "midi"),
    ("v", "value"),
    ("vdl", "radio"),
    ("vd~", "delay-tilde-objects"),
    ("vpointer", "pointer"),
    ("vradio", "radio"),
    ("vsl", "sliders"),
    ("vslider", "sliders"),
    ("wrap", "unops"),
    ("|", "binops-other"),
    ("||", "binops-other"),
];

/// Pd's installations: $RPD_PD_DIR (or $PD_DIR) first, then the usual places.
pub(super) fn pd_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["RPD_PD_DIR", "PD_DIR"].iter().filter_map(|k| std::env::var_os(k)).map(PathBuf::from).collect();
    for d in ["/usr/lib/pd", "/usr/local/lib/pd", "/usr/lib/puredata", "/usr/local/lib/puredata", "/opt/homebrew/lib/pd", "/Applications/Pd.app/Contents/Resources"] {
        v.push(PathBuf::from(d));
    }
    // Pd for macOS: /Applications/Pd-0.57-0.app (any Pd*.app, newest name first)
    #[cfg(target_os = "macos")]
    if let Ok(rd) = std::fs::read_dir("/Applications") {
        let mut apps: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("Pd") && n.ends_with(".app"))).collect();
        apps.sort();
        apps.reverse();
        v.extend(apps.into_iter().map(|a| a.join("Contents").join("Resources")));
    }
    // Pd for Windows' installer: %ProgramFiles%\Pd (and the 32-bit folder)
    #[cfg(windows)]
    for k in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(d) = std::env::var_os(k) {
            v.push(PathBuf::from(d).join("Pd"));
        }
    }
    v.into_iter().filter(|d| d.is_dir()).collect()
}

/// Folders holding help patches: doc/5.reference, then each extra/<lib>.
fn help_dirs() -> Vec<PathBuf> {
    let mut v = vec![];
    for d in pd_dirs() {
        v.push(d.join("doc").join("5.reference"));
        if let Ok(rd) = std::fs::read_dir(d.join("extra")) {
            let mut ex: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            ex.sort();
            v.push(d.join("extra"));
            v.extend(ex);
        }
    }
    v.into_iter().filter(|d| d.is_dir()).collect()
}

/// The help patch for class `name`: next to the patch (`local`, for abstractions), then
/// Pd's mapping, then NAME-help.pd, then any help patch that uses the object.
pub fn find(name: &str, local: Option<&Path>) -> Option<PathBuf> {
    let file = |stem: &str| format!("{}-help.pd", stem);
    if let Some(d) = local {
        let p = d.join(file(name));
        if p.is_file() {
            return Some(p);
        }
    }
    // pieces carry their own: NAME-help.pd beside NAME.rpdp
    for d in crate::piece::help_dirs() {
        let p = d.join(file(name));
        if p.is_file() {
            return Some(p);
        }
    }
    let dirs = help_dirs();
    let stems: Vec<&str> = HELP_NAMES.iter().filter(|(n, _)| *n == name).map(|(_, h)| *h).chain(std::iter::once(name)).collect();
    for stem in stems {
        for d in &dirs {
            let p = d.join(file(stem));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // last resort: a help patch with this object in it
    let want = format!(" {}", name);
    for d in &dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with("-help.pd")).collect();
        files.sort();
        for p in files {
            let Ok(t) = std::fs::read_to_string(&p) else { continue };
            let uses = t.lines().any(|l| {
                l.strip_prefix("#X obj ").and_then(|r| r.splitn(3, ' ').nth(2)).map(|r| {
                    let r = format!(" {}", r);
                    r.starts_with(&format!("{} ", want)) || r.starts_with(&format!("{};", want))
                }) == Some(true)
            });
            if uses {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_pd_help() {
        if !std::path::Path::new("/usr/lib/pd/doc/5.reference").is_dir() {
            return;
        }
        for (name, file) in [("osc~", "osc~-help.pd"), ("dac~", "adc~_dac~-help.pd"), ("t", "trigger-help.pd"), ("+", "binops-help.pd"), ("text get", "text-object-help.pd")] {
            let p = super::find(name, None).unwrap_or_else(|| panic!("no help for {}", name));
            assert_eq!(p.file_name().unwrap().to_string_lossy(), file, "{}", name);
        }
    }
}
