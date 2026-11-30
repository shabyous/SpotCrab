//! Tiny XDG base directory helpers (no external crate needed).

use std::env;
use std::path::PathBuf;

pub fn home() -> Option<PathBuf> {
    env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

fn env_dir(var: &str, fallback: &str) -> Option<PathBuf> {
    match env::var_os(var) {
        Some(v) if !v.is_empty() && PathBuf::from(&v).is_absolute() => Some(PathBuf::from(v)),
        _ => home().map(|h| h.join(fallback)),
    }
}

pub fn config_home() -> Option<PathBuf> {
    env_dir("XDG_CONFIG_HOME", ".config")
}

pub fn data_home() -> Option<PathBuf> {
    env_dir("XDG_DATA_HOME", ".local/share")
}

pub fn cache_home() -> Option<PathBuf> {
    env_dir("XDG_CACHE_HOME", ".cache")
}

pub fn runtime_dir() -> Option<PathBuf> {
    env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn data_dirs() -> Vec<PathBuf> {
    let raw = env::var("XDG_DATA_DIRS").unwrap_or_default();
    let mut v: Vec<PathBuf> =
        raw.split(':').filter(|s| !s.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute()).collect();
    if v.is_empty() {
        v.push(PathBuf::from("/usr/local/share"));
        v.push(PathBuf::from("/usr/share"));
    }
    v
}

/// `$XDG_DATA_HOME` followed by `$XDG_DATA_DIRS`, deduplicated.
pub fn all_data_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = data_home() {
        v.push(d);
    }
    for d in data_dirs() {
        if !v.contains(&d) {
            v.push(d);
        }
    }
    v
}

pub fn expand_tilde(s: &str) -> String {
    if s == "~" {
        return home().map(|h| h.display().to_string()).unwrap_or_else(|| s.to_string());
    }
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(h) = home() {
            return h.join(rest).display().to_string();
        }
    }
    s.to_string()
}

pub fn current_desktops() -> Vec<String> {
    env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}
