//! Desktop entry (`.desktop`) discovery and parsing.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::launch::desktop_unescape;

#[derive(Debug, Clone, Default)]
pub struct DesktopAction {
    pub id: String,
    pub name: String,
    pub exec: Option<String>,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DesktopEntry {
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub generic: Option<String>,
    pub comment: Option<String>,
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
    pub exec: Option<String>,
    pub try_exec: Option<String>,
    pub workdir: Option<String>,
    pub terminal: bool,
    pub icon: Option<String>,
    pub wm_class: Option<String>,
    pub url: Option<String>,
    pub no_display: bool,
    pub hidden: bool,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    pub actions: Vec<DesktopAction>,
}

fn locale_keys() -> Vec<String> {
    let raw = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    // lang_COUNTRY.ENCODING@MODIFIER
    let (base, modifier) = match raw.split_once('@') {
        Some((b, m)) => (b.to_string(), Some(m.to_string())),
        None => (raw.clone(), None),
    };
    let base = base.split('.').next().unwrap_or("").to_string();
    let (lang, country) = match base.split_once('_') {
        Some((l, c)) => (l.to_string(), Some(c.to_string())),
        None => (base.clone(), None),
    };
    let mut keys = Vec::new();
    if lang.is_empty() || lang == "C" || lang == "POSIX" {
        return keys;
    }
    if let (Some(c), Some(m)) = (&country, &modifier) {
        keys.push(format!("{lang}_{c}@{m}"));
    }
    if let Some(c) = &country {
        keys.push(format!("{lang}_{c}"));
    }
    if let Some(m) = &modifier {
        keys.push(format!("{lang}@{m}"));
    }
    keys.push(lang);
    keys
}

struct Group {
    plain: HashMap<String, String>,
    localized: HashMap<(String, String), String>,
}

impl Group {
    fn get(&self, key: &str, locales: &[String]) -> Option<String> {
        for l in locales {
            if let Some(v) = self.localized.get(&(key.to_string(), l.clone())) {
                return Some(desktop_unescape(v));
            }
        }
        self.plain.get(key).map(|v| desktop_unescape(v))
    }
    fn raw(&self, key: &str) -> Option<&str> {
        self.plain.get(key).map(|s| s.as_str())
    }
    fn bool(&self, key: &str) -> bool {
        self.raw(key).map(|v| v.trim() == "true").unwrap_or(false)
    }
    fn list(&self, key: &str, locales: &[String]) -> Vec<String> {
        self.get(key, locales)
            .map(|v| v.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default()
    }
}

fn parse_groups(src: &str) -> HashMap<String, Group> {
    let mut groups: HashMap<String, Group> = HashMap::new();
    let mut current: Option<String> = None;
    for line in src.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].to_string();
            groups.entry(name.clone()).or_insert_with(|| Group { plain: HashMap::new(), localized: HashMap::new() });
            current = Some(name);
            continue;
        }
        let Some(g) = current.as_ref().and_then(|c| groups.get_mut(c)) else { continue };
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim();
        let v = v.trim().to_string();
        if let Some(open) = k.find('[') {
            if k.ends_with(']') {
                let base = k[..open].to_string();
                let loc = k[open + 1..k.len() - 1].to_string();
                g.localized.entry((base, loc)).or_insert(v);
                continue;
            }
        }
        g.plain.entry(k.to_string()).or_insert(v);
    }
    groups
}

pub fn parse(path: &Path, id: &str, src: &str, locales: &[String]) -> Option<DesktopEntry> {
    let groups = parse_groups(src);
    let main = groups.get("Desktop Entry")?;
    let kind = main.raw("Type").unwrap_or("Application");
    let mut e = DesktopEntry {
        id: id.to_string(),
        path: path.to_path_buf(),
        name: main.get("Name", locales)?,
        generic: main.get("GenericName", locales).filter(|s| !s.is_empty()),
        comment: main.get("Comment", locales).filter(|s| !s.is_empty()),
        keywords: main.list("Keywords", locales),
        categories: main.list("Categories", &[]),
        exec: main.get("Exec", &[]).filter(|s| !s.trim().is_empty()),
        try_exec: main.get("TryExec", &[]),
        workdir: main.get("Path", &[]).filter(|s| !s.is_empty()),
        terminal: main.bool("Terminal"),
        icon: main.get("Icon", &[]).filter(|s| !s.is_empty()),
        wm_class: main.get("StartupWMClass", &[]),
        url: None,
        no_display: main.bool("NoDisplay"),
        hidden: main.bool("Hidden"),
        only_show_in: main.list("OnlyShowIn", &[]),
        not_show_in: main.list("NotShowIn", &[]),
        actions: Vec::new(),
    };
    match kind {
        "Application" => {}
        "Link" => e.url = main.get("URL", &[]),
        _ => return None,
    }
    for a in main.list("Actions", &[]) {
        if let Some(g) = groups.get(&format!("Desktop Action {a}")) {
            if let Some(name) = g.get("Name", locales) {
                e.actions.push(DesktopAction {
                    id: a.clone(),
                    name,
                    exec: g.get("Exec", &[]).filter(|s| !s.trim().is_empty()),
                    icon: g.get("Icon", &[]),
                });
            }
        }
    }
    Some(e)
}

impl DesktopEntry {
    /// Whether the entry should be shown in the launcher.
    pub fn visible(&self, desktops: &[String]) -> bool {
        if self.no_display || self.hidden {
            return false;
        }
        if self.exec.is_none() && self.url.is_none() {
            return false;
        }
        let lower: Vec<String> = desktops.iter().map(|d| d.to_ascii_lowercase()).collect();
        if !self.only_show_in.is_empty() && !self.only_show_in.iter().any(|d| lower.contains(&d.to_ascii_lowercase())) {
            return false;
        }
        if self.not_show_in.iter().any(|d| lower.contains(&d.to_ascii_lowercase())) {
            return false;
        }
        if let Some(t) = &self.try_exec {
            if crate::launch::which(t).is_none() {
                return false;
            }
        }
        true
    }
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>, depth: u32) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut items: Vec<_> = rd.flatten().collect();
    items.sort_by_key(|e| e.file_name());
    for e in items {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let ft = match e.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        let is_dir = ft.is_dir() || (ft.is_symlink() && p.is_dir());
        if is_dir {
            walk(&p, &format!("{prefix}{name}-"), out, depth + 1);
        } else if name.ends_with(".desktop") {
            out.push((format!("{prefix}{}", &name[..name.len() - 8]), p));
        }
    }
}

/// Load all desktop entries (first match per desktop file id wins).
/// Hidden/NoDisplay entries are included; callers filter with `visible()`.
pub fn load_all() -> Vec<DesktopEntry> {
    let locales = locale_keys();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for base in crate::xdg::all_data_dirs() {
        let mut files = Vec::new();
        walk(&base.join("applications"), "", &mut files, 0);
        for (id, path) in files {
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(src) = std::fs::read_to_string(&path) else { continue };
            if let Some(e) = parse(&path, &id, &src, &locales) {
                out.push(e);
            }
        }
    }
    out
}

/// Map lowercase identifiers (app_id, wm class, file id, exec name) to
/// `(application name, icon)`.
pub fn app_index(entries: &[DesktopEntry]) -> HashMap<String, (String, Option<String>)> {
    let mut m = HashMap::new();
    for e in entries {
        let icon = &e.icon;
        let mut keys = vec![e.id.to_lowercase()];
        if let Some(last) = e.id.rsplit('.').next() {
            keys.push(last.to_lowercase());
        }
        if let Some(c) = &e.wm_class {
            keys.push(c.to_lowercase());
        }
        if let Some(exec) = &e.exec {
            if let Some(first) = crate::launch::split_words(exec).first() {
                if let Some(base) = Path::new(first).file_name() {
                    keys.push(base.to_string_lossy().to_lowercase());
                }
            }
        }
        for k in keys {
            m.entry(k).or_insert_with(|| (e.name.clone(), icon.clone()));
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_entry() {
        let src = "[Desktop Entry]\nType=Application\nName=Files\nName[tr]=Dosyalar\nGenericName=File Manager\n\
                   Exec=nautilus --new-window %U\nIcon=org.gnome.Nautilus\nKeywords=folder;manager;\n\
                   Actions=new-window;\n\n[Desktop Action new-window]\nName=New Window\nExec=nautilus --new-window\n";
        let e = parse(Path::new("/x.desktop"), "org.gnome.Nautilus", src, &["tr".into()]).unwrap();
        assert_eq!(e.name, "Dosyalar");
        assert_eq!(e.generic.as_deref(), Some("File Manager"));
        assert_eq!(e.keywords, vec!["folder", "manager"]);
        assert_eq!(e.actions.len(), 1);
        assert_eq!(e.actions[0].name, "New Window");
        assert!(e.visible(&["niri".into()]));
    }
}
