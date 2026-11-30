//! dmenu mode: read rows from stdin, print the selection to stdout.

use std::io::{Read, Write};

use super::script::{apply_row_options, parse_index_list};
use super::{Accept, Action, Mode, Platform, Selection};
use crate::config::Config;
use crate::entry::Entry;
use crate::markup;

pub struct Dmenu {
    prompt: String,
    format: String,
    message: Option<String>,
    no_custom: bool,
    multi: bool,
    sort: Option<bool>,
    show_icons: Option<bool>,
    initial: Option<usize>,
    lines: Vec<String>,
    entries: Vec<Entry>,
}

impl Dmenu {
    pub fn read_stdin(cfg: &Config) -> Dmenu {
        let mut raw = Vec::new();
        let _ = std::io::stdin().lock().read_to_end(&mut raw);
        Dmenu::from_input(&String::from_utf8_lossy(&raw), cfg)
    }

    pub fn from_input(input: &str, cfg: &Config) -> Dmenu {
        let sep = {
            let s = cfg.get("sep").replace("\\n", "\n").replace("\\t", "\t").replace("\\0", "\0");
            s.chars().next().unwrap_or('\n')
        };
        let markup_rows = cfg.bool("markup-rows");
        let columns: Vec<usize> = parse_index_list(cfg.get("display-columns")).into_iter().filter(|c| *c > 0).collect();
        let col_sep = cfg.get("display-column-separator").replace("\\t", "\t");
        let mut parts: Vec<&str> = input.split(sep).collect();
        if parts.last().map(|l| l.is_empty()).unwrap_or(false) {
            parts.pop();
        }
        let urgent = parse_index_list(cfg.get("u"));
        let active = parse_index_list(cfg.get("a"));
        let mut lines = Vec::with_capacity(parts.len());
        let mut entries = Vec::with_capacity(parts.len());
        for (i, part) in parts.into_iter().enumerate() {
            let (text, opts) = match part.split_once('\0') {
                Some((t, o)) => (t, Some(o)),
                None => (part, None),
            };
            let text = text.strip_suffix('\r').unwrap_or(text);
            let shown = if columns.is_empty() {
                text.to_string()
            } else {
                let cols: Vec<&str> =
                    if col_sep.is_empty() { vec![text] } else { text.split(col_sep.as_str()).collect() };
                columns.iter().filter_map(|c| cols.get(c - 1)).copied().collect::<Vec<_>>().join(" ")
            };
            let mut e = if markup_rows {
                Entry { display: markup::parse_or_plain(&shown), ..Default::default() }
            } else {
                Entry::new(shown)
            };
            e.id = i;
            if let Some(o) = opts {
                let mut info = None;
                apply_row_options(&mut e, o, markup_rows, &mut info);
            }
            e.urgent |= urgent.contains(&i);
            e.active |= active.contains(&i);
            lines.push(text.to_string());
            entries.push(e);
        }
        let mut initial = cfg.int("selected-row").filter(|r| *r >= 0).map(|r| r as usize);
        if let Some(sel) = cfg.opt("select") {
            let sel_l = sel.to_lowercase();
            initial = lines.iter().position(|l| l.to_lowercase().contains(&sel_l)).or(initial);
        }
        Dmenu {
            prompt: cfg.opt("p").unwrap_or("dmenu").to_string(),
            format: cfg.get("format").to_string(),
            message: cfg.opt("mesg").map(|s| s.replace("\\n", "\n")),
            no_custom: cfg.bool("no-custom") || cfg.bool("only-match"),
            multi: cfg.bool("multi-select"),
            sort: if cfg.is_explicit("sort") { Some(cfg.bool("sort")) } else { Some(false) },
            show_icons: if cfg.is_explicit("show-icons") { Some(cfg.bool("show-icons")) } else { None },
            initial,
            lines,
            entries,
        }
    }

    /// Format a selected row following `-format`.
    pub fn format_row(&self, idx: Option<usize>, text: &str, filter: &str) -> String {
        let fmt = if self.format.is_empty() { "s" } else { self.format.as_str() };
        let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let mut out = String::new();
        for c in fmt.chars() {
            match c {
                's' => out.push_str(text),
                'i' => out.push_str(&idx.map(|i| i.to_string()).unwrap_or_else(|| "-1".into())),
                'd' => out.push_str(&idx.map(|i| (i + 1).to_string()).unwrap_or_else(|| "0".into())),
                'q' => out.push_str(&quote(text)),
                'p' => out.push_str(&markup::strip(text)),
                'f' => out.push_str(filter),
                'F' => out.push_str(&quote(filter)),
                other => out.push(other),
            }
        }
        out
    }

    #[cfg(test)]
    pub fn line(&self, idx: usize) -> Option<&str> {
        self.lines.get(idx).map(|s| s.as_str())
    }
}

impl Mode for Dmenu {
    fn name(&self) -> &str {
        "dmenu"
    }
    fn display_name(&self) -> String {
        self.prompt.clone()
    }
    fn entries(&self) -> &[Entry] {
        &self.entries
    }
    fn prompt(&self) -> Option<String> {
        Some(self.prompt.clone())
    }
    fn message(&self) -> Option<String> {
        self.message.clone()
    }
    fn allows_custom(&self) -> bool {
        !self.no_custom
    }
    fn sort_override(&self) -> Option<bool> {
        self.sort
    }
    fn show_icons(&self, _cfg: &Config) -> bool {
        // rofi only shows dmenu icons with -show-icons
        self.show_icons.unwrap_or_else(|| self.entries.iter().any(|e| e.icon.is_some()))
    }
    fn multi_select(&self) -> bool {
        self.multi
    }
    fn initial_selection(&self) -> Option<usize> {
        self.initial
    }
    fn output_text(&self, idx: usize) -> Option<String> {
        self.lines.get(idx).cloned()
    }
    fn accept(&mut self, a: Accept, _p: &mut dyn Platform) -> Action {
        let mut out = String::new();
        if self.multi && !a.marked.is_empty() {
            let mut marked = a.marked.clone();
            marked.sort_unstable();
            for i in marked {
                if let Some(l) = self.lines.get(i) {
                    out.push_str(&self.format_row(Some(i), l, &a.input));
                    out.push('\n');
                }
            }
        } else {
            match a.sel {
                Selection::Entry(i) => {
                    let Some(l) = self.lines.get(i) else { return Action::None };
                    out.push_str(&self.format_row(Some(i), l, &a.input));
                }
                Selection::Custom => {
                    if self.no_custom {
                        return Action::None;
                    }
                    out.push_str(&self.format_row(None, &a.input, &a.input));
                }
            }
            out.push('\n');
        }
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(out.as_bytes());
        let _ = stdout.flush();
        Action::Exit(a.custom_key.map(|k| 9 + k as i32).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format() {
        let mut cfg = Config::defaults();
        cfg.set("a", "1");
        cfg.set("format", "i:s");
        let d = Dmenu::from_input("alpha\nbeta\0icon\x1ffolder\ngamma\n", &cfg);
        assert_eq!(d.entries.len(), 3);
        assert!(d.entries[1].active);
        assert_eq!(d.entries[1].icon.as_deref(), Some("folder"));
        assert_eq!(d.entries[1].text(), "beta");
        assert_eq!(d.format_row(Some(1), "beta", ""), "1:beta");
        assert_eq!(d.format_row(None, "zzz", ""), "-1:zzz");
    }

    #[test]
    fn display_columns() {
        let mut cfg = Config::defaults();
        cfg.set("display-columns", "2");
        cfg.set("display-column-separator", ",");
        let d = Dmenu::from_input("a,Apple\nb,Banana\n", &cfg);
        assert_eq!(d.entries[0].text(), "Apple");
        assert_eq!(d.line(0), Some("a,Apple"));
    }
}
