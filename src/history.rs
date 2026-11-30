//! Per-mode usage history (frecency-lite: use counts, most recent on ties).
//! Stored in `$XDG_CACHE_HOME/spotcrab/<mode>.history` as `count<TAB>key`.

use std::collections::HashMap;
use std::path::PathBuf;

pub struct History {
    path: Option<PathBuf>,
    /// key -> (count, recency rank; higher = more recent)
    items: HashMap<String, (u32, u32)>,
    max: usize,
    enabled: bool,
}

impl History {
    pub fn load(mode: &str, enabled: bool, max: usize) -> History {
        let path = crate::xdg::cache_home().map(|c| c.join("spotcrab").join(format!("{}.history", sanitize(mode))));
        let mut items = HashMap::new();
        if enabled {
            if let Some(p) = &path {
                if let Ok(s) = std::fs::read_to_string(p) {
                    let lines: Vec<&str> = s.lines().collect();
                    let n = lines.len() as u32;
                    for (i, line) in lines.iter().enumerate() {
                        if let Some((c, k)) = line.split_once('\t') {
                            if let Ok(c) = c.parse::<u32>() {
                                items.insert(k.to_string(), (c, n - i as u32));
                            }
                        }
                    }
                }
            }
        }
        History { path, items, max: max.max(1), enabled }
    }

    /// Sort key: higher is better.
    pub fn rank(&self, key: &str) -> (u32, u32) {
        self.items.get(key).copied().unwrap_or((0, 0))
    }

    pub fn bump(&mut self, key: &str) {
        if !self.enabled || key.is_empty() || key.contains('\n') {
            return;
        }
        let top = self.items.values().map(|v| v.1).max().unwrap_or(0) + 1;
        let e = self.items.entry(key.to_string()).or_insert((0, 0));
        e.0 = e.0.saturating_add(1);
        e.1 = top;
        self.save();
    }

    pub fn remove(&mut self, key: &str) {
        if self.items.remove(key).is_some() {
            self.save();
        }
    }

    fn save(&mut self) {
        let Some(path) = &self.path else { return };
        let mut v: Vec<(&String, &(u32, u32))> = self.items.iter().collect();
        // most recent first, keep the `max` most relevant by count then recency
        v.sort_by(|a, b| b.1 .1.cmp(&a.1 .1));
        let mut by_count = v.clone();
        by_count.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(b.1 .1.cmp(&a.1 .1)));
        let keep: std::collections::HashSet<&String> = by_count.iter().take(self.max).map(|x| x.0).collect();
        let mut out = String::new();
        for (k, (c, _)) in v {
            if keep.contains(k) {
                out.push_str(&format!("{c}\t{k}\n"));
            }
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, out).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}
