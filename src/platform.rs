//! Platforms: what this rpd runs on, what a piece library was built for, and whether one
//! runs on the other.  A platform is `<os>-<arch>` as the piece server's index spells it:
//! `macos-aarch64`, `macos-x86_64`, `linux-x86_64`, `linux-aarch64`, `windows-x86_64` ...
//! A piece's platform may also be just an OS (`linux`: any CPU), `<os>-universal`, or
//! `any` (no native code, e.g. abstractions).

/// This rpd's platform.
pub fn this() -> String {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    format!("{}-{}", os, std::env::consts::ARCH)
}

fn os_name(s: &str) -> String {
    match s {
        "darwin" | "mac" | "macosx" | "osx" | "apple" => "macos".into(),
        "win" | "win32" | "win64" | "mingw" | "msvc" => "windows".into(),
        "gnu" => "linux".into(),
        s => s.into(),
    }
}

fn arch_name(s: &str) -> String {
    match s {
        "arm64" | "armv8" | "aarch64" => "aarch64".into(),
        "amd64" | "x64" | "x86-64" | "x86_64" | "intel" => "x86_64".into(),
        "i386" | "i686" | "x86" | "ia32" => "x86".into(),
        "fat" | "all" | "any" => "universal".into(),
        s => s.into(),
    }
}

/// A platform name in the index's spelling (`Darwin-arm64` -> `macos-aarch64`).
pub fn normalize(s: &str) -> String {
    let s = s.trim().to_ascii_lowercase();
    if s.is_empty() || s == "any" || s == "all" {
        return "any".into();
    }
    match s.split_once(['-', '_', '/']) {
        // x86_64 alone has an underscore in it
        Some((os, arch)) if !matches!(s.as_str(), "x86_64" | "x86-64") => format!("{}-{}", os_name(os), arch_name(arch)),
        _ => os_name(&s),
    }
}

/// Does a piece built for `piece` run on `me`?
pub fn matches(piece: &str, me: &str) -> bool {
    let (p, m) = (normalize(piece), normalize(me));
    if p == "any" || p == m {
        return true;
    }
    let (mo, ma) = m.split_once('-').unwrap_or((&m, ""));
    match p.split_once('-') {
        // just an OS: any CPU of it
        None => p == mo,
        Some((po, pa)) => po == mo && (pa == "universal" || pa == ma),
    }
}

/// The platforms a library file runs on, from its header (several for a macOS universal
/// binary); None if it isn't a library rpd knows.  `b`: the file, or at least its first 4 KB.
pub fn of_library(b: &[u8]) -> Option<Vec<String>> {
    let le16 = |at: usize| b.get(at..at + 2).map(|x| u16::from_le_bytes([x[0], x[1]]));
    let le32 = |at: usize| b.get(at..at + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    let be32 = |at: usize| b.get(at..at + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]));
    let mach = |cpu: u32| match cpu {
        0x0100_000c => "aarch64",
        0x0100_0007 => "x86_64",
        7 => "x86",
        12 => "arm",
        _ => "unknown",
    };
    match b {
        [0x7f, b'E', b'L', b'F', ..] => {
            // e_machine, in the file's byte order (EI_DATA 1: little endian)
            let m = if b.get(5) == Some(&2) { b.get(18..20).map(|x| u16::from_be_bytes([x[0], x[1]])) } else { le16(18) };
            let arch = match m? {
                0x3e => "x86_64",
                0xb7 => "aarch64",
                0x03 => "x86",
                0x28 => "arm",
                0xf3 => "riscv64",
                _ => "unknown",
            };
            Some(vec![format!("linux-{}", arch)])
        }
        [b'M', b'Z', ..] => {
            let pe = le32(0x3c)? as usize;
            if b.get(pe..pe + 4)? != b"PE\0\0" {
                return None;
            }
            let arch = match le16(pe + 4)? {
                0x8664 => "x86_64",
                0xaa64 => "aarch64",
                0x014c => "x86",
                _ => "unknown",
            };
            Some(vec![format!("windows-{}", arch)])
        }
        // Mach-O, 64 / 32 bit, little endian: cputype after the magic
        [0xcf, 0xfa, 0xed, 0xfe, ..] | [0xce, 0xfa, 0xed, 0xfe, ..] => Some(vec![format!("macos-{}", mach(le32(4)?))]),
        // universal: a big-endian table of the binaries inside
        [0xca, 0xfe, 0xba, 0xbe, ..] => {
            let n = be32(4)? as usize;
            if n == 0 || n > 16 {
                return None;
            }
            Some((0..n).filter_map(|k| be32(8 + k * 20)).map(|c| format!("macos-{}", mach(c))).collect())
        }
        _ => None,
    }
}

/// Ok if the library `b` runs here; else why not, in words.
pub fn check_library(b: &[u8]) -> Result<(), String> {
    let me = this();
    match of_library(b) {
        None => Err("not a piece library (no Linux, Windows or macOS library header)".into()),
        Some(ps) if ps.iter().any(|p| matches(p, &me)) => Ok(()),
        Some(ps) => Err(format!("built for {}; this is {}", ps.join(" + "), me)),
    }
}

/// The first bytes of a file: enough for `of_library`.
pub fn head(p: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut b = vec![0u8; 4096];
    let n = std::fs::File::open(p)?.read(&mut b)?;
    b.truncate(n);
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(normalize("Darwin-arm64"), "macos-aarch64");
        assert_eq!(normalize("win64-amd64"), "windows-x86_64");
        assert_eq!(normalize("linux_x86_64"), "linux-x86_64");
        assert_eq!(normalize("macos-fat"), "macos-universal");
        assert_eq!(normalize(""), "any");
        assert_eq!(normalize("osx"), "macos");
        assert!(this().contains('-'));
    }

    #[test]
    fn matching() {
        assert!(matches("macos-aarch64", "macos-aarch64"));
        assert!(matches("macos-arm64", "macos-aarch64"));
        assert!(!matches("macos-x86_64", "macos-aarch64"));
        assert!(matches("macos-universal", "macos-x86_64"));
        assert!(!matches("macos-universal", "linux-x86_64"));
        assert!(matches("linux", "linux-aarch64"));
        assert!(!matches("linux", "windows-x86_64"));
        assert!(matches("any", "windows-aarch64"));
        assert!(!matches("windows-x86_64", "windows-aarch64"));
    }

    fn macho(cpu: u32) -> Vec<u8> {
        let mut b = vec![0xcf, 0xfa, 0xed, 0xfe];
        b.extend_from_slice(&cpu.to_le_bytes());
        b
    }

    #[test]
    fn library_headers() {
        assert_eq!(of_library(&macho(0x0100_000c)).unwrap(), vec!["macos-aarch64"]);
        assert_eq!(of_library(&macho(0x0100_0007)).unwrap(), vec!["macos-x86_64"]);
        // universal: x86_64 + arm64
        let mut fat = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2];
        for cpu in [0x0100_0007u32, 0x0100_000c] {
            fat.extend_from_slice(&cpu.to_be_bytes());
            fat.extend_from_slice(&[0; 16]);
        }
        assert_eq!(of_library(&fat).unwrap(), vec!["macos-x86_64", "macos-aarch64"]);
        let mut elf = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0];
        elf.resize(18, 0);
        elf.extend_from_slice(&0xb7u16.to_le_bytes());
        assert_eq!(of_library(&elf).unwrap(), vec!["linux-aarch64"]);
        let mut pe = vec![0u8; 0x80];
        pe[0] = b'M';
        pe[1] = b'Z';
        pe[0x3c] = 0x40;
        pe[0x40..0x44].copy_from_slice(b"PE\0\0");
        pe[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
        assert_eq!(of_library(&pe).unwrap(), vec!["windows-x86_64"]);
        assert!(of_library(b"hello").is_none());
        // a real one: this test program
        let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(check_library(&me).is_ok(), "{:?}", of_library(&me));
        assert!(check_library(&elf).is_err() || cfg!(all(target_os = "linux", target_arch = "aarch64")));
    }
}
