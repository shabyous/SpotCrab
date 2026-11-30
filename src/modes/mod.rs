//! Modes (rofi "modi"): sources of entries plus what happens on accept.

pub mod combi;
pub mod dmenu;
pub mod drun;
pub mod filebrowser;
pub mod keys;
pub mod run;
pub mod script;
pub mod ssh;
pub mod window;

use crate::config::Config;
use crate::entry::Entry;

#[derive(Debug, Clone, Default)]
pub struct WindowInfo {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    pub activated: bool,
}

/// Services the UI backend provides to modes.
pub trait Platform {
    fn windows(&mut self) -> Vec<WindowInfo>;
    fn supports_windows(&self) -> bool;
}

/// A no-op platform (used by `-dump` and tests).
pub struct NullPlatform;
impl Platform for NullPlatform {
    fn windows(&mut self) -> Vec<WindowInfo> {
        Vec::new()
    }
    fn supports_windows(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    /// Index into `Mode::entries()`.
    Entry(usize),
    /// Use the typed input as-is.
    Custom,
}

#[derive(Debug, Clone)]
pub struct Accept {
    pub sel: Selection,
    pub input: String,
    /// kb-accept-alt (Shift+Return): e.g. run in a terminal.
    pub alt: bool,
    /// kb-custom-N (1..=19).
    pub custom_key: Option<u32>,
    /// Marked rows (multi-select), entry indices.
    pub marked: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Nothing changed; keep running.
    None,
    /// Entries changed; refilter. `clear_input` resets the filter text.
    Reload { clear_input: bool },
    /// Quit with an exit code.
    Exit(i32),
    /// Focus a toplevel window (handled by the backend), then exit.
    FocusWindow(u64),
    /// Close a toplevel window and keep running.
    CloseWindow(u64),
    /// Show an error message and keep running.
    Error(String),
}

pub trait Mode {
    /// Internal name ("drun", "run", script name, ...).
    fn name(&self) -> &str;
    /// Prompt / mode-switcher label.
    fn display_name(&self) -> String;
    /// Load data; called the first time the mode is shown.
    fn init(&mut self, _platform: &mut dyn Platform) {}
    fn entries(&self) -> &[Entry];
    fn accept(&mut self, a: Accept, platform: &mut dyn Platform) -> Action;
    /// kb-delete-entry (Shift+Delete).
    fn delete(&mut self, _idx: usize, _platform: &mut dyn Platform) -> Action {
        Action::None
    }
    /// kb-mode-complete (Control+l): replacement text for the input.
    fn complete(&mut self, _idx: usize) -> Option<String> {
        None
    }
    /// Optional message shown above the list.
    fn message(&self) -> Option<String> {
        None
    }
    /// Prompt override (script/dmenu).
    fn prompt(&self) -> Option<String> {
        None
    }
    /// Whether typed text can be accepted when nothing matches.
    fn allows_custom(&self) -> bool {
        true
    }
    /// Force sorting on/off (dmenu keeps input order by default).
    fn sort_override(&self) -> Option<bool> {
        None
    }
    fn show_icons(&self, cfg: &Config) -> bool {
        cfg.bool("show-icons")
    }
    fn multi_select(&self) -> bool {
        false
    }
    /// Initially selected entry index.
    fn initial_selection(&self) -> Option<usize> {
        None
    }
    /// Keep the selected row when reloading (script `keep-selection`).
    fn keep_selection(&self) -> bool {
        false
    }
    /// The input is replaced by this after a reload (script mode).
    fn take_new_input(&mut self) -> Option<String> {
        None
    }
    /// The text printed by `-dump` for an entry (dmenu: the original line).
    fn output_text(&self, idx: usize) -> Option<String> {
        self.entries().get(idx).map(|e| e.text().to_string())
    }
    /// Combi "bang" support: `!dr fire` → filter text plus the allowed entry range.
    fn restrict(&self, _input: &str) -> Option<(String, std::ops::Range<usize>)> {
        None
    }
}

/// Build the mode list from a comma separated spec like `drun,run,name:script`.
pub fn build(spec: &str, cfg: &Config) -> Result<Vec<Box<dyn Mode>>, String> {
    let mut v: Vec<Box<dyn Mode>> = Vec::new();
    for item in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let m = build_one(item, cfg)?;
        if !v.iter().any(|x| x.name() == m.name()) {
            v.push(m);
        }
    }
    if v.is_empty() {
        return Err("no modes enabled".into());
    }
    Ok(v)
}

pub fn build_one(item: &str, cfg: &Config) -> Result<Box<dyn Mode>, String> {
    if let Some((name, script)) = item.split_once(':') {
        return Ok(Box::new(script::Script::new(name, &crate::xdg::expand_tilde(script), cfg)));
    }
    Ok(match item {
        "drun" => Box::new(drun::Drun::new(cfg)),
        "run" => Box::new(run::Run::new(cfg)),
        "window" | "windowcd" => Box::new(window::Window::new(cfg)),
        "ssh" => Box::new(ssh::Ssh::new(cfg)),
        "filebrowser" => Box::new(filebrowser::FileBrowser::new(cfg)),
        "keys" => Box::new(keys::Keys::new(cfg)),
        "combi" => {
            let inner = cfg.get("combi-modes");
            let mut modes = Vec::new();
            for m in inner.split(',').map(str::trim).filter(|s| !s.is_empty() && *s != "combi") {
                modes.push(build_one(m, cfg)?);
            }
            Box::new(combi::Combi::new(modes, cfg))
        }
        other => {
            // A bare path to an executable acts as a script mode too.
            let expanded = crate::xdg::expand_tilde(other);
            if crate::launch::which(&expanded).is_some() && expanded.contains('/') {
                let name = std::path::Path::new(&expanded)
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                return Ok(Box::new(script::Script::new(&name, &expanded, cfg)));
            }
            return Err(format!("unknown mode: {other}"));
        }
    })
}

/// The prompt shown for a mode honouring `display-<mode>`.
pub fn label(cfg: &Config, m: &dyn Mode) -> String {
    cfg.display_name(m.name()).map(|s| s.to_string()).unwrap_or_else(|| m.display_name())
}
