//! Backend independent UI state: input line, filtering, selection and
//! key-binding actions.

use std::collections::HashSet;
use std::ops::Range;

use crate::config::Config;
use crate::entry::Entry;
use crate::keys::{Act, Bindings};
use crate::matcher::{MatchOpts, Method, Query};
use crate::modes::{self, Accept, Action, Mode, Platform, Selection};

#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub idx: usize,
    pub score: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Continue,
    Exit(i32),
    FocusWindow(u64),
    CloseWindow(u64),
    Paste { primary: bool },
}

pub struct Ui {
    pub cfg: Config,
    pub modes: Vec<Box<dyn Mode>>,
    initialized: Vec<bool>,
    pub current: usize,
    pub input: String,
    pub cursor: usize,
    pub filtered: Vec<Row>,
    pub selected: usize,
    pub offset: usize,
    pub marked: HashSet<usize>,
    pub error: Option<String>,
    pub opts: MatchOpts,
    pub sort: bool,
    pub bindings: Bindings,
    pub password: bool,
    pub auto_select: bool,
    pub cycle: bool,
    pub page_size: usize,
    pub lines: usize,
    pub scroll_per_page: bool,
    query: Option<Query>,
    input_history: Vec<String>,
}

impl Ui {
    pub fn new(cfg: Config, modes: Vec<Box<dyn Mode>>, start: usize) -> Ui {
        let opts = MatchOpts {
            method: Method::parse(cfg.get("matching")),
            case_sensitive: cfg.bool("case-sensitive"),
            case_smart: cfg.bool("case-smart"),
            tokenize: cfg.bool("tokenize"),
            negate_char: cfg.get("matching-negate-char").chars().next(),
        };
        let n = modes.len();
        let bindings = Bindings::from_config(&cfg);
        let input = cfg.get("filter").to_string();
        Ui {
            sort: cfg.bool("sort"),
            password: cfg.bool("password"),
            auto_select: cfg.bool("auto-select"),
            cycle: cfg.bool("cycle"),
            scroll_per_page: cfg.int("scroll-method").unwrap_or(0) == 0,
            cursor: input.len(),
            input,
            opts,
            bindings,
            modes,
            initialized: vec![false; n],
            current: start.min(n.saturating_sub(1)),
            filtered: Vec::new(),
            selected: 0,
            offset: 0,
            marked: HashSet::new(),
            error: None,
            page_size: 8,
            lines: 8,
            query: None,
            input_history: Vec::new(),
            cfg,
        }
    }

    pub fn mode(&self) -> &dyn Mode {
        self.modes[self.current].as_ref()
    }

    pub fn entries(&self) -> &[Entry] {
        self.modes[self.current].entries()
    }

    pub fn prompt(&self) -> String {
        let m = self.mode();
        m.prompt().unwrap_or_else(|| modes::label(&self.cfg, m))
    }

    pub fn mode_labels(&self) -> Vec<String> {
        self.modes.iter().map(|m| modes::label(&self.cfg, m.as_ref())).collect()
    }

    pub fn message(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(m) = self.mode().message() {
            parts.push(m);
        } else if self.cfg.get("dmenu") != "true" {
            if let Some(m) = self.cfg.opt("mesg") {
                parts.push(m.replace("\\n", "\n"));
            }
        }
        if let Some(e) = &self.error {
            parts.push(e.clone());
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n"))
        }
    }

    pub fn show_icons(&self) -> bool {
        self.mode().show_icons(&self.cfg)
    }

    /// Initialise and show a mode.
    pub fn activate_mode(&mut self, idx: usize, platform: &mut dyn Platform) {
        self.current = idx.min(self.modes.len() - 1);
        if !self.initialized[self.current] {
            self.modes[self.current].init(platform);
            self.initialized[self.current] = true;
        }
        self.marked.clear();
        self.error = None;
        self.refilter();
        if let Some(sel) = self.mode().initial_selection() {
            self.select_entry(sel);
        }
    }

    /// Re-read the current mode's data (e.g. window list changed).
    pub fn reinit_current(&mut self, platform: &mut dyn Platform) {
        let sel = self.selected;
        self.modes[self.current].init(platform);
        self.refilter();
        self.selected = sel.min(self.filtered.len().saturating_sub(1));
        self.fix_scroll();
    }

    fn effective_sort(&self) -> bool {
        self.mode().sort_override().unwrap_or(self.sort)
    }

    pub fn refilter(&mut self) {
        let (text, range) = match self.mode().restrict(&self.input) {
            Some((t, r)) => (t, Some(r)),
            None => (self.input.clone(), None),
        };
        let mut q = Query::new(&text, &self.opts);
        let entries = self.modes[self.current].entries();
        let mut rows = Vec::with_capacity(entries.len());
        let range: Range<usize> = range.unwrap_or(0..entries.len());
        for i in range {
            let Some(e) = entries.get(i) else { break };
            if let Some(m) = q.match_entry(e, false) {
                rows.push(Row { idx: i, score: m.score });
            }
        }
        if self.effective_sort() && !q.is_empty() {
            // Stable: equal scores keep the mode's (history) order.
            rows.sort_by(|a, b| b.score.cmp(&a.score));
        }
        self.query = Some(q);
        self.filtered = rows;
        self.selected = 0;
        self.offset = 0;
        self.skip_nonselectable(1);
        self.fix_scroll();
    }

    /// Highlight ranges for an entry under the current query.
    pub fn highlights(&mut self, entry_idx: usize) -> Vec<Range<usize>> {
        let Some(q) = self.query.as_mut() else { return vec![] };
        if q.is_empty() {
            return vec![];
        }
        let entries = self.modes[self.current].entries();
        match entries.get(entry_idx) {
            Some(e) => q.highlights(e),
            None => vec![],
        }
    }

    pub fn selected_entry(&self) -> Option<usize> {
        self.filtered.get(self.selected).map(|r| r.idx)
    }

    fn select_entry(&mut self, entry_idx: usize) {
        if let Some(p) = self.filtered.iter().position(|r| r.idx == entry_idx) {
            self.selected = p;
            self.fix_scroll();
        }
    }

    fn is_selectable(&self, pos: usize) -> bool {
        self.filtered.get(pos).and_then(|r| self.entries().get(r.idx)).map(|e| !e.nonselectable).unwrap_or(false)
    }

    fn skip_nonselectable(&mut self, dir: isize) {
        let n = self.filtered.len();
        if n == 0 {
            return;
        }
        for _ in 0..n {
            if self.is_selectable(self.selected) {
                return;
            }
            self.selected = ((self.selected as isize + dir).rem_euclid(n as isize)) as usize;
        }
    }

    pub fn fix_scroll(&mut self) {
        let page = self.page_size.max(1);
        let n = self.filtered.len();
        if n == 0 {
            self.offset = 0;
            return;
        }
        self.selected = self.selected.min(n - 1);
        if self.scroll_per_page {
            self.offset = (self.selected / page) * page;
        } else {
            if self.selected < self.offset {
                self.offset = self.selected;
            } else if self.selected >= self.offset + page {
                self.offset = self.selected + 1 - page;
            }
            self.offset = self.offset.min(n.saturating_sub(page));
        }
    }

    pub fn move_by(&mut self, delta: isize) {
        let n = self.filtered.len();
        if n == 0 {
            return;
        }
        let cur = self.selected as isize;
        let mut next = cur + delta;
        if next < 0 || next >= n as isize {
            if self.cycle && delta.abs() == 1 {
                next = next.rem_euclid(n as isize);
            } else {
                next = next.clamp(0, n as isize - 1);
            }
        }
        self.selected = next as usize;
        self.skip_nonselectable(if delta < 0 { -1 } else { 1 });
        self.fix_scroll();
    }

    pub fn select_visible(&mut self, visible_idx: usize) -> bool {
        let pos = self.offset + visible_idx;
        if pos < self.filtered.len() && self.is_selectable(pos) {
            self.selected = pos;
            self.fix_scroll();
            true
        } else {
            false
        }
    }

    pub fn scroll(&mut self, delta: isize) {
        self.move_by(delta);
    }

    // ---- text editing -------------------------------------------------

    fn prev_boundary(&self, i: usize) -> usize {
        self.input[..i].char_indices().next_back().map(|(p, _)| p).unwrap_or(0)
    }

    fn next_boundary(&self, i: usize) -> usize {
        self.input[i..].chars().next().map(|c| i + c.len_utf8()).unwrap_or(i)
    }

    fn word_back(&self, i: usize) -> usize {
        let s = &self.input[..i];
        let trimmed = s.trim_end_matches(|c: char| !c.is_alphanumeric());
        trimmed.char_indices().rev().find(|(_, c)| !c.is_alphanumeric()).map(|(p, c)| p + c.len_utf8()).unwrap_or(0)
    }

    fn word_forward(&self, i: usize) -> usize {
        let s = &self.input[i..];
        let skip = s.len() - s.trim_start_matches(|c: char| !c.is_alphanumeric()).len();
        let rest = &s[skip..];
        let word = rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len());
        i + skip + word
    }

    pub fn insert_text(&mut self, s: &str) {
        let clean: String =
            s.chars().filter(|c| !c.is_control() || *c == '\t').map(|c| if c == '\t' { ' ' } else { c }).collect();
        if clean.is_empty() {
            return;
        }
        self.input.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
        self.input_changed();
    }

    pub fn set_input(&mut self, s: &str) {
        self.input = s.to_string();
        self.cursor = self.input.len();
        self.input_changed();
    }

    fn input_changed(&mut self) {
        self.error = None;
        self.refilter();
    }

    fn delete_range(&mut self, r: Range<usize>) {
        if r.start < r.end {
            self.input.replace_range(r.clone(), "");
            self.cursor = r.start;
            self.input_changed();
        }
    }

    // ---- actions ------------------------------------------------------

    pub fn handle(&mut self, act: Act, platform: &mut dyn Platform) -> Outcome {
        let page = self.page_size.max(1) as isize;
        match act {
            Act::Cancel => return Outcome::Exit(1),
            Act::AcceptEntry => return self.accept(false, false, None, platform),
            Act::AcceptAlt => {
                if self.mode().multi_select() {
                    if let Some(i) = self.selected_entry() {
                        if !self.marked.remove(&i) {
                            self.marked.insert(i);
                        }
                        self.move_by(1);
                    }
                    return Outcome::Continue;
                }
                return self.accept(false, true, None, platform);
            }
            Act::AcceptCustom => return self.accept(true, false, None, platform),
            Act::AcceptCustomAlt => return self.accept(true, true, None, platform),
            Act::Custom(n) => return self.accept(false, false, Some(n as u32), platform),
            Act::Select(n) => {
                let vis = if n == 0 { 9 } else { n as usize - 1 };
                if self.select_visible(vis) {
                    return self.accept(false, false, None, platform);
                }
            }
            Act::DeleteEntry => {
                if let Some(i) = self.selected_entry() {
                    let r = self.modes[self.current].delete(i, platform);
                    return self.apply(r);
                }
            }
            Act::ModeNext => self.switch_mode(1, platform),
            Act::ModePrev => self.switch_mode(-1, platform),
            Act::ModeComplete => {
                if let Some(i) = self.selected_entry() {
                    if let Some(t) = self.modes[self.current].complete(i) {
                        self.set_input(&t);
                    }
                }
            }
            Act::RowUp | Act::ElementPrev => self.move_by(-1),
            Act::RowDown | Act::ElementNext => self.move_by(1),
            Act::RowTab => {
                if self.filtered.len() == 1 {
                    return self.accept(false, false, None, platform);
                } else if self.filtered.is_empty() {
                    self.switch_mode(1, platform);
                } else {
                    self.move_by(1);
                }
            }
            Act::RowLeft => self.move_by(-(self.lines.max(1) as isize)),
            Act::RowRight => self.move_by(self.lines.max(1) as isize),
            Act::PagePrev => self.move_by(-page),
            Act::PageNext => self.move_by(page),
            Act::RowFirst => {
                self.selected = 0;
                self.skip_nonselectable(1);
                self.fix_scroll();
            }
            Act::RowLast => {
                self.selected = self.filtered.len().saturating_sub(1);
                self.skip_nonselectable(-1);
                self.fix_scroll();
            }
            Act::RowSelect => {
                if let Some(t) = self.selected_entry().and_then(|i| self.entries().get(i)).map(|e| e.text().to_string())
                {
                    self.set_input(&t);
                }
            }
            Act::ClearLine => {
                self.input.clear();
                self.cursor = 0;
                self.input_changed();
            }
            Act::MoveFront => self.cursor = 0,
            Act::MoveEnd => self.cursor = self.input.len(),
            Act::MoveCharBack => self.cursor = self.prev_boundary(self.cursor),
            Act::MoveCharForward => self.cursor = self.next_boundary(self.cursor),
            Act::MoveWordBack => self.cursor = self.word_back(self.cursor),
            Act::MoveWordForward => self.cursor = self.word_forward(self.cursor),
            Act::RemoveCharBack => {
                let p = self.prev_boundary(self.cursor);
                self.delete_range(p..self.cursor);
            }
            Act::RemoveCharForward => {
                let n = self.next_boundary(self.cursor);
                self.delete_range(self.cursor..n);
            }
            Act::RemoveWordBack => {
                let p = self.word_back(self.cursor);
                self.delete_range(p..self.cursor);
            }
            Act::RemoveWordForward => {
                let n = self.word_forward(self.cursor);
                self.delete_range(self.cursor..n);
            }
            Act::RemoveToEol => self.delete_range(self.cursor..self.input.len()),
            Act::RemoveToSol => self.delete_range(0..self.cursor),
            Act::PrimaryPaste => return Outcome::Paste { primary: true },
            Act::SecondaryPaste => return Outcome::Paste { primary: false },
            Act::ToggleCaseSensitivity => {
                self.opts.case_sensitive = !self.opts.case_sensitive;
                self.refilter();
            }
            Act::ToggleSort => {
                self.sort = !self.sort;
                self.refilter();
            }
        }
        Outcome::Continue
    }

    pub fn case_indicator(&self) -> &'static str {
        if self.opts.case_sensitive {
            "±"
        } else {
            " "
        }
    }

    pub fn switch_mode(&mut self, delta: isize, platform: &mut dyn Platform) {
        let n = self.modes.len() as isize;
        if n <= 1 {
            return;
        }
        let next = (self.current as isize + delta).rem_euclid(n) as usize;
        self.activate_mode(next, platform);
    }

    pub fn accept(
        &mut self,
        force_custom: bool,
        alt: bool,
        custom_key: Option<u32>,
        platform: &mut dyn Platform,
    ) -> Outcome {
        let sel = if force_custom {
            Selection::Custom
        } else {
            match self.selected_entry() {
                Some(i) => match self.entries().get(i) {
                    Some(e) if !e.nonselectable => Selection::Entry(i),
                    Some(_) => return Outcome::Continue,
                    None => Selection::Custom,
                },
                None => Selection::Custom,
            }
        };
        if sel == Selection::Custom && !self.mode().allows_custom() {
            return Outcome::Continue;
        }
        let input = self.input.clone();
        if !input.is_empty() {
            self.input_history.push(input.clone());
        }
        let mut marked: Vec<usize> = self.marked.iter().copied().collect();
        marked.sort_unstable();
        let a = Accept { sel, input, alt, custom_key, marked };
        let r = self.modes[self.current].accept(a, platform);
        self.apply(r)
    }

    fn apply(&mut self, r: Action) -> Outcome {
        match r {
            Action::None => Outcome::Continue,
            Action::Exit(c) => Outcome::Exit(c),
            Action::FocusWindow(id) => Outcome::FocusWindow(id),
            Action::CloseWindow(id) => Outcome::CloseWindow(id),
            Action::Error(e) => {
                self.error = Some(e);
                Outcome::Continue
            }
            Action::Reload { clear_input } => {
                let keep = self.mode().keep_selection();
                let prev = self.selected;
                let new_input = self.modes[self.current].take_new_input();
                if let Some(t) = new_input {
                    self.input = t;
                } else if clear_input {
                    self.input.clear();
                }
                self.cursor = self.input.len();
                self.marked.clear();
                self.error = None;
                self.refilter();
                if keep {
                    self.selected = prev.min(self.filtered.len().saturating_sub(1));
                    self.fix_scroll();
                } else if let Some(s) = self.mode().initial_selection() {
                    self.select_entry(s);
                }
                Outcome::Continue
            }
        }
    }

    /// After typing: auto-select a single match if requested.
    pub fn maybe_auto_select(&mut self, platform: &mut dyn Platform) -> Outcome {
        if self.auto_select && self.filtered.len() == 1 && !self.input.is_empty() {
            return self.accept(false, false, None, platform);
        }
        Outcome::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::dmenu::Dmenu;
    use crate::modes::NullPlatform;

    fn ui(input: &str, cfg: Config) -> Ui {
        let d = Dmenu::from_input(input, &cfg);
        let mut u = Ui::new(cfg, vec![Box::new(d)], 0);
        u.activate_mode(0, &mut NullPlatform);
        u
    }

    #[test]
    fn filtering_and_navigation() {
        let mut u = ui("apple\nbanana\ncherry\navocado\n", Config::defaults());
        assert_eq!(u.filtered.len(), 4);
        u.insert_text("a");
        assert_eq!(u.filtered.len(), 3);
        u.insert_text("v");
        assert_eq!(u.filtered.len(), 1);
        assert_eq!(u.selected_entry(), Some(3));
        u.handle(Act::RemoveCharBack, &mut NullPlatform);
        assert_eq!(u.input, "a");
        u.handle(Act::RowUp, &mut NullPlatform);
        assert_eq!(u.selected, 2); // cycles
        u.handle(Act::ClearLine, &mut NullPlatform);
        assert_eq!(u.filtered.len(), 4);
    }

    #[test]
    fn word_editing() {
        let mut u = ui("x\n", Config::defaults());
        u.insert_text("hello big world");
        u.handle(Act::RemoveWordBack, &mut NullPlatform);
        assert_eq!(u.input, "hello big ");
        u.handle(Act::MoveWordBack, &mut NullPlatform);
        assert_eq!(u.cursor, 6);
        u.handle(Act::RemoveToEol, &mut NullPlatform);
        assert_eq!(u.input, "hello ");
        u.insert_text("ş");
        u.handle(Act::MoveCharBack, &mut NullPlatform);
        assert_eq!(u.cursor, 6);
    }

    #[test]
    fn nonselectable_rows_are_skipped() {
        let mut u = ui("head\0nonselectable\x1ftrue\none\ntwo\n", Config::defaults());
        assert_eq!(u.selected_entry(), Some(1));
        u.handle(Act::RowUp, &mut NullPlatform);
        assert_eq!(u.selected_entry(), Some(2));
    }
}
