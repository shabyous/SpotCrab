//! `combi`: several modes in one list. `!prefix query` limits to one mode.

use std::collections::HashMap;
use std::ops::Range;

use super::{Accept, Action, Mode, Platform, Selection};
use crate::config::Config;
use crate::entry::Entry;
use crate::launch;
use crate::markup::Styled;

pub struct Combi {
    modes: Vec<Box<dyn Mode>>,
    labels: Vec<String>,
    format: String,
    hide_prefix: bool,
    /// entry index -> (mode, inner index)
    map: Vec<(usize, usize)>,
    ranges: Vec<Range<usize>>,
    entries: Vec<Entry>,
}

impl Combi {
    pub fn new(modes: Vec<Box<dyn Mode>>, cfg: &Config) -> Combi {
        let labels = modes.iter().map(|m| super::label(cfg, m.as_ref())).collect();
        Combi {
            modes,
            labels,
            format: cfg.get("combi-display-format").to_string(),
            hide_prefix: cfg.bool("combi-hide-mode-prefix"),
            map: Vec::new(),
            ranges: Vec::new(),
            entries: Vec::new(),
        }
    }

    fn rebuild(&mut self) {
        self.map.clear();
        self.ranges.clear();
        self.entries.clear();
        let (pre_tpl, post_tpl) = match self.format.find("{text}") {
            Some(i) => (self.format[..i].to_string(), self.format[i + 6..].to_string()),
            None => (String::new(), String::new()),
        };
        for (mi, m) in self.modes.iter().enumerate() {
            let start = self.entries.len();
            let mut vars = HashMap::new();
            vars.insert("mode", self.labels[mi].clone());
            let pre = if self.hide_prefix { String::new() } else { launch::expand_template(&pre_tpl, &vars) };
            let post = if self.hide_prefix { String::new() } else { launch::expand_template(&post_tpl, &vars) };
            for (ii, e) in m.entries().iter().enumerate() {
                let mut ne = e.clone();
                let mut text = pre.clone();
                text.push_str(&e.display.text);
                text.push_str(&post);
                let off = pre.len();
                let spans = e.display.spans.iter().map(|(r, s)| (r.start + off..r.end + off, *s)).collect();
                ne.display = Styled { text, spans };
                ne.id = self.entries.len();
                self.entries.push(ne);
                self.map.push((mi, ii));
            }
            self.ranges.push(start..self.entries.len());
        }
    }

    fn bang_mode(&self, input: &str) -> Option<(usize, String)> {
        let rest = input.strip_prefix('!')?;
        let (word, tail) = match rest.split_once(char::is_whitespace) {
            Some((w, t)) => (w, t.trim_start().to_string()),
            None => (rest, String::new()),
        };
        if word.is_empty() {
            return None;
        }
        let w = word.to_lowercase();
        let idx = self.modes.iter().enumerate().position(|(i, m)| {
            m.name().to_lowercase().starts_with(&w) || self.labels[i].to_lowercase().starts_with(&w)
        })?;
        Some((idx, tail))
    }
}

impl Mode for Combi {
    fn name(&self) -> &str {
        "combi"
    }
    fn display_name(&self) -> String {
        "combi".into()
    }
    fn init(&mut self, p: &mut dyn Platform) {
        for m in &mut self.modes {
            m.init(p);
        }
        self.rebuild();
    }
    fn entries(&self) -> &[Entry] {
        &self.entries
    }
    fn restrict(&self, input: &str) -> Option<(String, Range<usize>)> {
        let (mi, tail) = self.bang_mode(input)?;
        Some((tail, self.ranges[mi].clone()))
    }
    fn message(&self) -> Option<String> {
        let msgs: Vec<String> = self.modes.iter().filter_map(|m| m.message()).collect();
        if msgs.is_empty() {
            None
        } else {
            Some(msgs.join("\n"))
        }
    }
    fn accept(&mut self, a: Accept, p: &mut dyn Platform) -> Action {
        let action = match a.sel {
            Selection::Entry(i) => {
                let Some(&(mi, ii)) = self.map.get(i) else { return Action::None };
                let inner = Accept { sel: Selection::Entry(ii), ..a };
                (mi, self.modes[mi].accept(inner, p))
            }
            Selection::Custom => {
                let (target, input) = match self.bang_mode(&a.input) {
                    Some((mi, tail)) => (Some(mi), tail),
                    None => (self.modes.iter().position(|m| m.allows_custom()), a.input.clone()),
                };
                let Some(mi) = target else { return Action::None };
                (mi, self.modes[mi].accept(Accept { input, ..a }, p))
            }
        };
        if matches!(action.1, Action::Reload { .. }) {
            self.rebuild();
        }
        action.1
    }
    fn delete(&mut self, idx: usize, p: &mut dyn Platform) -> Action {
        let Some(&(mi, ii)) = self.map.get(idx) else { return Action::None };
        let r = self.modes[mi].delete(ii, p);
        if matches!(r, Action::Reload { .. }) {
            self.rebuild();
        }
        r
    }
    fn show_icons(&self, cfg: &Config) -> bool {
        self.modes.iter().any(|m| m.show_icons(cfg))
    }
}
