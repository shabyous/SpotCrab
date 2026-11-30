//! Script mode: rofi-script(5) protocol.
//!
//! The script is called without arguments first (`ROFI_RETV=0`), and with the
//! selected entry as `$1` afterwards. Output lines are entries; lines starting
//! with `\0key\x1fvalue` set mode options, and `text\0icon\x1fname\x1f...`
//! sets row options.

use std::process::{Command, Stdio};

use super::{Accept, Action, Mode, Platform, Selection};
use crate::config::Config;
use crate::entry::Entry;
use crate::markup;

#[derive(Default)]
struct Opts {
    prompt: Option<String>,
    message: Option<String>,
    markup_rows: bool,
    urgent: Vec<usize>,
    active: Vec<usize>,
    no_custom: bool,
    use_hot_keys: bool,
    keep_selection: bool,
    keep_filter: bool,
    new_selection: Option<usize>,
    data: Option<String>,
}

pub struct Script {
    name: String,
    path: String,
    delim: char,
    opts: Opts,
    texts: Vec<String>,
    infos: Vec<Option<String>>,
    entries: Vec<Entry>,
    pending_input: Option<String>,
}

/// Parse a "0,2,5-7" style list of row indices.
pub fn parse_index_list(s: &str) -> Vec<usize> {
    let mut v = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if let Some((a, b)) = part.split_once(['-', ':']) {
            if let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
                v.extend(a.min(b)..=a.max(b));
            }
        } else if let Ok(n) = part.parse::<usize>() {
            v.push(n);
        }
    }
    v
}

/// Apply rofi row options (`text\0icon\x1fname\x1fmeta\x1f...`) to an entry.
pub fn apply_row_options(e: &mut Entry, opts: &str, markup_rows: bool, info: &mut Option<String>) {
    let parts: Vec<&str> = opts.split('\x1f').collect();
    for kv in parts.chunks(2) {
        let (k, v) = (kv[0], kv.get(1).copied().unwrap_or(""));
        match k {
            "icon" => e.icon = Some(v.to_string()).filter(|s| !s.is_empty()),
            "display" => {
                e.display = if markup_rows { markup::parse_or_plain(v) } else { markup::Styled::plain(v) };
            }
            "meta" => e.meta = v.to_string(),
            "nonselectable" => e.nonselectable = v == "true",
            "permanent" => e.permanent = v == "true",
            "urgent" => e.urgent = v == "true",
            "active" => e.active = v == "true",
            "info" => *info = Some(v.to_string()),
            _ => {}
        }
    }
}

impl Script {
    pub fn new(name: &str, path: &str, _cfg: &Config) -> Script {
        Script {
            name: name.to_string(),
            path: path.to_string(),
            delim: '\n',
            opts: Opts::default(),
            texts: Vec::new(),
            infos: Vec::new(),
            entries: Vec::new(),
            pending_input: None,
        }
    }

    fn run(&mut self, retv: u32, arg: Option<&str>, info: Option<&str>) -> Result<bool, String> {
        let mut cmd = Command::new(&self.path);
        if let Some(a) = arg {
            cmd.arg(a);
        }
        cmd.env("ROFI_RETV", retv.to_string());
        cmd.env("SPOTCRAB_RETV", retv.to_string());
        match info {
            Some(i) => cmd.env("ROFI_INFO", i),
            None => cmd.env_remove("ROFI_INFO"),
        };
        match &self.opts.data {
            Some(d) => cmd.env("ROFI_DATA", d),
            None => cmd.env_remove("ROFI_DATA"),
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit());
        let out = cmd.output().map_err(|e| format!("{}: {e}", self.path))?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        Ok(self.parse_output(&text))
    }

    /// Parse script output; returns true if there are entries to show.
    fn parse_output(&mut self, text: &str) -> bool {
        // Mode options persist only for one round except data.
        let data = self.opts.data.take();
        self.opts = Opts { data, ..Default::default() };
        self.delim = '\n';
        self.texts.clear();
        self.infos.clear();
        let mut rows: Vec<(String, Option<String>)> = Vec::new();
        // Options may change the delimiter, so process lines lazily.
        let mut rest = text;
        while !rest.is_empty() {
            let (line, next) = match rest.find(self.delim) {
                Some(i) => (&rest[..i], &rest[i + self.delim.len_utf8()..]),
                None => (rest, ""),
            };
            rest = next;
            if let Some(opt) = line.strip_prefix('\0') {
                let (k, v) = opt.split_once('\x1f').unwrap_or((opt, ""));
                let v = v.to_string();
                match k {
                    "prompt" => self.opts.prompt = Some(v),
                    "message" => self.opts.message = Some(v).filter(|s| !s.is_empty()),
                    "markup-rows" => self.opts.markup_rows = v == "true",
                    "urgent" => self.opts.urgent = parse_index_list(&v),
                    "active" => self.opts.active = parse_index_list(&v),
                    "delim" => {
                        let d = v.replace("\\n", "\n").replace("\\t", "\t");
                        self.delim = d.chars().next().unwrap_or('\n');
                    }
                    "no-custom" => self.opts.no_custom = v == "true",
                    "use-hot-keys" => self.opts.use_hot_keys = v == "true",
                    "keep-selection" => self.opts.keep_selection = v == "true",
                    "keep-filter" => self.opts.keep_filter = v == "true",
                    "new-selection" => self.opts.new_selection = v.parse().ok(),
                    "data" => self.opts.data = Some(v),
                    _ => {}
                }
                continue;
            }
            if line.is_empty() && next.is_empty() {
                break;
            }
            match line.split_once('\0') {
                Some((t, o)) => rows.push((t.to_string(), Some(o.to_string()))),
                None => rows.push((line.to_string(), None)),
            }
        }
        let mut entries = Vec::with_capacity(rows.len());
        for (i, (t, o)) in rows.into_iter().enumerate() {
            let mut e = if self.opts.markup_rows {
                Entry { display: markup::parse_or_plain(&t), ..Default::default() }
            } else {
                Entry::new(t.clone())
            };
            e.id = i;
            let mut info = None;
            if let Some(o) = o {
                apply_row_options(&mut e, &o, self.opts.markup_rows, &mut info);
            }
            if self.opts.urgent.contains(&i) {
                e.urgent = true;
            }
            if self.opts.active.contains(&i) {
                e.active = true;
            }
            self.texts.push(t);
            self.infos.push(info);
            entries.push(e);
        }
        self.entries = entries;
        !self.entries.is_empty()
    }
}

impl Mode for Script {
    fn name(&self) -> &str {
        &self.name
    }
    fn display_name(&self) -> String {
        self.name.clone()
    }
    fn init(&mut self, _p: &mut dyn Platform) {
        if let Err(e) = self.run(0, None, None) {
            self.opts.message = Some(e);
        }
    }
    fn entries(&self) -> &[Entry] {
        &self.entries
    }
    fn prompt(&self) -> Option<String> {
        self.opts.prompt.clone()
    }
    fn message(&self) -> Option<String> {
        self.opts.message.clone()
    }
    fn allows_custom(&self) -> bool {
        !self.opts.no_custom
    }
    fn keep_selection(&self) -> bool {
        self.opts.keep_selection
    }
    fn initial_selection(&self) -> Option<usize> {
        self.opts.new_selection
    }
    fn take_new_input(&mut self) -> Option<String> {
        self.pending_input.take()
    }
    fn accept(&mut self, a: Accept, _p: &mut dyn Platform) -> Action {
        if a.custom_key.is_some() && !self.opts.use_hot_keys {
            return Action::None;
        }
        let (retv, arg, info) = match a.sel {
            Selection::Entry(i) => {
                let Some(t) = self.texts.get(i).cloned() else { return Action::None };
                let r = a.custom_key.map(|k| 9 + k).unwrap_or(1);
                (r, t, self.infos.get(i).cloned().flatten())
            }
            Selection::Custom => {
                let r = a.custom_key.map(|k| 9 + k).unwrap_or(2);
                (r, a.input.clone(), None)
            }
        };
        let keep_filter = self.opts.keep_filter;
        match self.run(retv, Some(&arg), info.as_deref()) {
            Ok(true) => {
                if keep_filter {
                    self.pending_input = Some(a.input);
                }
                Action::Reload { clear_input: !keep_filter }
            }
            Ok(false) => Action::Exit(0),
            Err(e) => Action::Error(e),
        }
    }
    fn delete(&mut self, idx: usize, _p: &mut dyn Platform) -> Action {
        let Some(t) = self.texts.get(idx).cloned() else { return Action::None };
        let info = self.infos.get(idx).cloned().flatten();
        match self.run(3, Some(&t), info.as_deref()) {
            Ok(true) => Action::Reload { clear_input: false },
            Ok(false) => Action::Exit(0),
            Err(e) => Action::Error(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_parsing() {
        let mut s = Script::new("t", "/bin/true", &Config::defaults());
        let out = "\0prompt\x1fPick\n\0message\x1fhello\n\0active\x1f1\nfirst\0icon\x1ffirefox\x1finfo\x1fid-1\nsecond\nthird\0nonselectable\x1ftrue\n";
        assert!(s.parse_output(out));
        assert_eq!(s.prompt().as_deref(), Some("Pick"));
        assert_eq!(s.message().as_deref(), Some("hello"));
        assert_eq!(s.entries.len(), 3);
        assert_eq!(s.entries[0].icon.as_deref(), Some("firefox"));
        assert_eq!(s.infos[0].as_deref(), Some("id-1"));
        assert!(s.entries[1].active);
        assert!(s.entries[2].nonselectable);
        assert_eq!(parse_index_list("0,2-4"), vec![0, 2, 3, 4]);
    }
}
