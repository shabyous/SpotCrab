//! `window`: switch between toplevel windows (wlr-foreign-toplevel-management).

use std::collections::HashMap;

use super::{Accept, Action, Mode, Platform, Selection, WindowInfo};
use crate::config::Config;
use crate::entry::Entry;
use crate::launch;

pub struct Window {
    format: String,
    match_fields: Vec<String>,
    windows: Vec<WindowInfo>,
    entries: Vec<Entry>,
    apps: Option<HashMap<String, (String, Option<String>)>>,
    supported: bool,
}

impl Window {
    pub fn new(cfg: &Config) -> Window {
        Window {
            format: cfg.get("window-format").to_string(),
            match_fields: cfg.get("window-match-fields").split(',').map(|s| s.trim().to_lowercase()).collect(),
            windows: Vec::new(),
            entries: Vec::new(),
            apps: None,
            supported: true,
        }
    }

    /// (display name, icon) for an app id, via the desktop entries.
    fn app_for(&mut self, app_id: &str) -> (String, Option<String>) {
        if app_id.is_empty() {
            return (String::new(), None);
        }
        let idx = self.apps.get_or_insert_with(|| crate::desktop::app_index(&crate::desktop::load_all()));
        let lower = app_id.to_lowercase();
        match idx.get(&lower).or_else(|| lower.rsplit('.').next().and_then(|l| idx.get(l))) {
            Some((name, icon)) => (name.clone(), icon.clone().or_else(|| Some(app_id.to_string()))),
            None => (app_id.to_string(), Some(app_id.to_string())),
        }
    }
}

impl Mode for Window {
    fn name(&self) -> &str {
        "window"
    }
    fn display_name(&self) -> String {
        "window".into()
    }
    fn init(&mut self, p: &mut dyn Platform) {
        self.supported = p.supports_windows();
        let mut wins = p.windows();
        // The focused window goes last so that the first row switches away from it.
        wins.sort_by_key(|w| w.activated);
        let mut entries = Vec::new();
        for (i, w) in wins.iter().enumerate() {
            let mut vars = HashMap::new();
            let title = if w.title.is_empty() { w.app_id.clone() } else { w.title.clone() };
            let (app_name, icon) = self.app_for(&w.app_id);
            vars.insert("a", app_name.clone());
            vars.insert("c", w.app_id.clone());
            vars.insert("n", w.app_id.clone());
            vars.insert("t", title.clone());
            vars.insert("w", String::new());
            vars.insert("r", String::new());
            let text = launch::expand_template(&self.format, &vars);
            let mut e = Entry::new(text.trim().to_string()).with_id(i);
            e.active = w.activated;
            let mut meta = Vec::new();
            for f in &self.match_fields {
                match f.as_str() {
                    "title" => meta.push(title.clone()),
                    "class" | "name" | "app" => {
                        meta.push(w.app_id.clone());
                        meta.push(app_name.clone());
                    }
                    _ => {}
                }
            }
            e.meta = meta.join(" ");
            e.icon = icon;
            entries.push(e);
        }
        self.windows = wins;
        self.entries = entries;
    }
    fn entries(&self) -> &[Entry] {
        &self.entries
    }
    fn message(&self) -> Option<String> {
        if !self.supported {
            Some("Compositor does not support wlr-foreign-toplevel-management".into())
        } else {
            None
        }
    }
    fn allows_custom(&self) -> bool {
        false
    }
    fn accept(&mut self, a: Accept, _p: &mut dyn Platform) -> Action {
        match a.sel {
            Selection::Entry(i) => match self.windows.get(i) {
                Some(w) => Action::FocusWindow(w.id),
                None => Action::None,
            },
            Selection::Custom => Action::None,
        }
    }
    fn delete(&mut self, idx: usize, _p: &mut dyn Platform) -> Action {
        match self.windows.get(idx) {
            Some(w) => Action::CloseWindow(w.id),
            None => Action::None,
        }
    }
}
