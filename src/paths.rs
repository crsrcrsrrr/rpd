//! Per-user folders, on Linux (XDG), macOS (~/Library) and Windows (%USERPROFILE%,
//! %APPDATA%, %LOCALAPPDATA%).

use std::path::PathBuf;

fn env(k: &str) -> Option<PathBuf> {
    std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The home folder: $HOME, or %USERPROFILE% on Windows.
pub fn home() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env("USERPROFILE").or_else(|| env("HOME"))
    }
    #[cfg(not(windows))]
    {
        env("HOME")
    }
}

/// Where settings go: $XDG_CONFIG_HOME or ~/.config; ~/Library/Application Support on
/// macOS; %APPDATA% on Windows.
pub fn config() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env("XDG_CONFIG_HOME").or_else(|| env("APPDATA")).or_else(|| home().map(|h| h.join("AppData").join("Roaming")))
    }
    #[cfg(target_os = "macos")]
    {
        env("XDG_CONFIG_HOME").or_else(|| home().map(|h| h.join("Library").join("Application Support")))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        env("XDG_CONFIG_HOME").or_else(|| home().map(|h| h.join(".config")))
    }
}

/// Where caches go: $XDG_CACHE_HOME or ~/.cache; ~/Library/Caches on macOS; %LOCALAPPDATA%
/// on Windows.
pub fn cache() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env("XDG_CACHE_HOME").or_else(|| env("LOCALAPPDATA")).or_else(|| home().map(|h| h.join("AppData").join("Local")))
    }
    #[cfg(target_os = "macos")]
    {
        env("XDG_CACHE_HOME").or_else(|| home().map(|h| h.join("Library").join("Caches")))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        env("XDG_CACHE_HOME").or_else(|| home().map(|h| h.join(".cache")))
    }
}

/// The folder rpd.exe / rpd lives in (the Windows build ships its font next to it; in
/// rpd.app it is Contents/MacOS, with the font in ../Resources).
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()))
}
