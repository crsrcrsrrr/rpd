//! Per-user folders, on Linux (XDG) and Windows (%USERPROFILE%, %APPDATA%, %LOCALAPPDATA%).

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

/// Where settings go: $XDG_CONFIG_HOME or ~/.config; %APPDATA% on Windows.
pub fn config() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env("XDG_CONFIG_HOME").or_else(|| env("APPDATA")).or_else(|| home().map(|h| h.join("AppData").join("Roaming")))
    }
    #[cfg(not(windows))]
    {
        env("XDG_CONFIG_HOME").or_else(|| home().map(|h| h.join(".config")))
    }
}

/// Where caches go: $XDG_CACHE_HOME or ~/.cache; %LOCALAPPDATA% on Windows.
pub fn cache() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env("XDG_CACHE_HOME").or_else(|| env("LOCALAPPDATA")).or_else(|| home().map(|h| h.join("AppData").join("Local")))
    }
    #[cfg(not(windows))]
    {
        env("XDG_CACHE_HOME").or_else(|| home().map(|h| h.join(".cache")))
    }
}

/// The folder rpd.exe / rpd lives in (Windows builds ship their font and help next to it).
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()))
}
