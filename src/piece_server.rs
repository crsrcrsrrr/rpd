//! The piece server: pieces published online, which the pieces manager lists and installs.
//!
//! The server is any folder reachable by URL holding `pieces.txt` and the files it names.
//! rpd's own is a GitHub release (tag `pieces`) of the rpd repository; `pieces/publish.sh`
//! builds and uploads it.  `RPD_PIECE_SERVER` (or `pieceserver <url>` in gui.conf) points rpd
//! at another one, e.g. `file:///some/folder` for testing.
//!
//! `pieces.txt`: one line per piece and platform, tab-separated
//!     name  version  category  platform  file  about
//! where platform is `linux-x86_64`, `windows-x86_64`, `macos-aarch64`, `macos-x86_64`...
//! and file is a `.rpdp` or a `.zip` (the piece plus its help files), relative to the index.
//! `#` starts a comment line.
//!
//! Downloads go through the system's `curl` (Linux, macOS and Windows 10+ have it), so rpd
//! needs no TLS library of its own.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const DEFAULT: &str = "https://github.com/crsrcrsrrr/rpd/releases/download/pieces";
pub const INDEX: &str = "pieces.txt";

/// A piece the server offers (for one platform).
#[derive(Clone, Debug)]
pub struct Remote {
    pub name: String,
    pub version: String,
    pub category: String,
    pub platform: String,
    pub file: String,
    pub about: String,
}

/// The server's URL: `RPD_PIECE_SERVER`, else the gui.conf setting, else rpd's own.
pub fn base(conf: Option<String>) -> String {
    let u = std::env::var("RPD_PIECE_SERVER").ok().filter(|s| !s.is_empty()).or(conf.filter(|s| !s.is_empty())).unwrap_or_else(|| DEFAULT.into());
    u.trim_end_matches('/').to_string()
}

/// This build's platform name, as the index spells it.
pub fn platform() -> String {
    crate::platform::this()
}

/// What the server has for a piece here: the build for this platform, or why there's none.
#[derive(Clone, Debug)]
pub enum Offer {
    Here(Remote),
    /// no build for this platform: the platforms it is built for
    Elsewhere(Remote, Vec<String>),
}

/// The index's pieces matched to platform `me`, one offer a name (in the index's order):
/// an exact build first, else one that runs here (universal, OS-only, any).
pub fn offers(all: &[Remote], me: &str) -> Vec<Offer> {
    let mut names: Vec<&str> = vec![];
    for r in all {
        if !names.contains(&r.name.as_str()) {
            names.push(&r.name);
        }
    }
    let me_n = crate::platform::normalize(me);
    names
        .into_iter()
        .map(|n| {
            let builds: Vec<&Remote> = all.iter().filter(|r| r.name == n).collect();
            let exact = builds.iter().find(|r| crate::platform::normalize(&r.platform) == me_n);
            match exact.or_else(|| builds.iter().find(|r| crate::platform::matches(&r.platform, me))) {
                Some(r) => Offer::Here((*r).clone()),
                None => {
                    let mut ps: Vec<String> = builds.iter().map(|r| r.platform.clone()).collect();
                    ps.dedup();
                    Offer::Elsewhere(builds[0].clone(), ps)
                }
            }
        })
        .collect()
}

pub fn parse_index(text: &str) -> Vec<Remote> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 5 {
                return None;
            }
            Some(Remote {
                name: f[0].trim().into(),
                version: f[1].trim().into(),
                category: f[2].trim().into(),
                platform: f[3].trim().into(),
                file: f[4].trim().into(),
                about: f.get(5).map(|s| s.trim().to_string()).unwrap_or_default(),
            })
        })
        .collect()
}

/// Fetch `url` into `dest` with curl.
pub fn download(url: &str, dest: &Path) -> Result<(), String> {
    let mut c = std::process::Command::new("curl");
    c.args(["-fsSL", "--retry", "2", "--connect-timeout", "15", "-o"]).arg(dest).arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashing up
    }
    match c.output() {
        Err(e) => Err(format!("can't run curl ({}): downloads need curl installed", e)),
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => {
            let _ = std::fs::remove_file(dest);
            let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
            Err(format!("{}: {}", url, if msg.is_empty() { format!("curl failed ({})", o.status) } else { msg }))
        }
    }
}

/// Where downloads are kept until they're installed.
pub fn download_dir() -> PathBuf {
    let d = crate::paths::cache().unwrap_or_else(std::env::temp_dir).join("rpd").join("downloads");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// The index, fetched on a thread: None while it runs, then what it offers here (see
/// `offers`) or why it couldn't be read.
#[derive(Clone)]
pub struct Fetch {
    pub base: String,
    pub result: Arc<Mutex<Option<Result<Vec<Offer>, String>>>>,
}

impl Fetch {
    pub fn start(base: String) -> Fetch {
        let result = Arc::new(Mutex::new(None));
        let (r, b) = (result.clone(), base.clone());
        std::thread::spawn(move || {
            let dest = download_dir().join(format!("{}.{}", INDEX, std::process::id()));
            let res = download(&format!("{}/{}", b, INDEX), &dest)
                .map_err(|e| if e.contains("404") { format!("no pieces published at {} yet", b) } else { e })
                .and_then(|_| {
                let t = std::fs::read_to_string(&dest).map_err(|e| e.to_string())?;
                let _ = std::fs::remove_file(&dest);
                Ok(offers(&parse_index(&t), &platform()))
            });
            *r.lock().unwrap() = Some(res);
        });
        Fetch { base, result }
    }
    pub fn done(&self) -> bool {
        self.result.lock().unwrap().is_some()
    }
}

/// A `+` on an online piece: the URL that `piece::start_install` downloads first.
pub fn url_of(base: &str, r: &Remote) -> String {
    format!("{}/{}", base, r.file)
}

/// true for a path that is really a URL to download (see `url_of`).
pub fn is_url(p: &Path) -> bool {
    let s = p.to_string_lossy();
    s.starts_with("https://") || s.starts_with("http://") || s.starts_with("file://")
}

/// Download a piece file; the local copy to install (named like the server's file).
pub fn fetch_piece(url: &str) -> Result<PathBuf, String> {
    let name = url.rsplit('/').next().filter(|n| !n.is_empty()).ok_or("bad piece URL")?;
    let dest = download_dir().join(name);
    download(url, &dest)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index() {
        let t = "# rpd pieces\nfield\t0.1.0\taudio\tlinux-x86_64\tfield-linux-x86_64.zip\tA rhythm field\n\nbad line\n";
        let v = parse_index(t);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].file, "field-linux-x86_64.zip");
        assert_eq!(v[0].about, "A rhythm field");
    }

    #[test]
    fn offers_match_platform() {
        let t = "a\t1\taudio\tmacos-aarch64\ta-mac.zip\t\na\t1\taudio\tlinux-x86_64\ta-lin.zip\t\n\
                 b\t1\taudio\tlinux-x86_64\tb.zip\t\nb\t1\taudio\twindows-x86_64\tbw.zip\t\n\
                 c\t1\taudio\tmacos-universal\tc.zip\t\nd\t1\tabstraction\tany\td.zip\t\n";
        let o = offers(&parse_index(t), "macos-aarch64");
        assert_eq!(o.len(), 4);
        assert!(matches!(&o[0], Offer::Here(r) if r.file == "a-mac.zip"));
        assert!(matches!(&o[1], Offer::Elsewhere(r, ps) if r.name == "b" && ps == &vec!["linux-x86_64".to_string(), "windows-x86_64".to_string()]));
        assert!(matches!(&o[2], Offer::Here(r) if r.file == "c.zip"));
        assert!(matches!(&o[3], Offer::Here(r) if r.file == "d.zip"));
        let o = offers(&parse_index(t), "linux-x86_64");
        assert!(matches!(&o[0], Offer::Here(r) if r.file == "a-lin.zip"));
        assert!(matches!(&o[2], Offer::Elsewhere(..)));
    }

    #[test]
    fn local_server() {
        let d = std::env::temp_dir().join(format!("rpd-pserver-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("x.txt"), "hello").unwrap();
        let out = d.join("y.txt");
        download(&format!("file://{}/x.txt", d.display()), &out).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "hello");
        assert!(download(&format!("file://{}/missing", d.display()), &d.join("z")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
