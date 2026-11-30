//! Filtering and scoring of entries.
//!
//! Matching methods follow rofi: `normal` (substring per token), `fuzzy`,
//! `regex`, `glob` and `prefix` (word prefixes). Tokens starting with the
//! negate character (`-` by default) exclude matching rows.

use std::ops::Range;

use nucleo_matcher::{Config as NConfig, Matcher, Utf32Str};
use regex::{Regex, RegexBuilder};

use crate::entry::Entry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Normal,
    Fuzzy,
    Regex,
    Glob,
    Prefix,
}

impl Method {
    pub fn parse(s: &str) -> Method {
        match s.trim().to_ascii_lowercase().as_str() {
            "fuzzy" => Method::Fuzzy,
            "regex" => Method::Regex,
            "glob" => Method::Glob,
            "prefix" => Method::Prefix,
            _ => Method::Normal,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MatchOpts {
    pub method: Method,
    pub case_sensitive: bool,
    pub case_smart: bool,
    pub tokenize: bool,
    pub negate_char: Option<char>,
}

impl Default for MatchOpts {
    fn default() -> Self {
        MatchOpts {
            method: Method::Normal,
            case_sensitive: false,
            case_smart: false,
            tokenize: true,
            negate_char: Some('-'),
        }
    }
}

#[derive(Debug)]
struct Token {
    /// Needle as chars (lowercased when matching case-insensitively).
    chars: Vec<char>,
    negate: bool,
    case_sensitive: bool,
    regex: Option<Regex>,
}

pub struct Query {
    tokens: Vec<Token>,
    method: Method,
    matcher_ci: Matcher,
    matcher_cs: Matcher,
    hay_buf: Vec<char>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MatchResult {
    pub score: u32,
    /// Byte ranges in the display text to highlight.
    pub highlights: Vec<Range<usize>>,
}

fn glob_to_regex(glob: &str) -> String {
    let mut r = String::new();
    for c in glob.chars() {
        match c {
            '*' => r.push_str(".*"),
            '?' => r.push('.'),
            c => r.push_str(&regex::escape(&c.to_string())),
        }
    }
    r
}

impl Query {
    pub fn new(input: &str, opts: &MatchOpts) -> Query {
        let raw_tokens: Vec<String> = if opts.tokenize && opts.method != Method::Regex {
            input.split_whitespace().map(|s| s.to_string()).collect()
        } else if input.trim().is_empty() {
            vec![]
        } else {
            vec![input.to_string()]
        };
        let mut tokens = Vec::new();
        for mut t in raw_tokens {
            let mut negate = false;
            if let Some(nc) = opts.negate_char {
                if t.len() > nc.len_utf8() && t.starts_with(nc) {
                    negate = true;
                    t = t[nc.len_utf8()..].to_string();
                }
            }
            let case_sensitive = opts.case_sensitive || (opts.case_smart && t.chars().any(|c| c.is_uppercase()));
            let regex = match opts.method {
                Method::Regex => RegexBuilder::new(&t)
                    .case_insensitive(!case_sensitive)
                    .build()
                    .or_else(|_| RegexBuilder::new(&regex::escape(&t)).case_insensitive(!case_sensitive).build())
                    .ok(),
                Method::Glob => RegexBuilder::new(&glob_to_regex(&t)).case_insensitive(!case_sensitive).build().ok(),
                _ => None,
            };
            let chars: Vec<char> =
                if case_sensitive { t.chars().collect() } else { t.chars().flat_map(|c| c.to_lowercase()).collect() };
            tokens.push(Token { chars, negate, case_sensitive, regex });
        }
        let mut ci = NConfig::DEFAULT;
        ci.ignore_case = true;
        ci.normalize = false;
        let mut cs = NConfig::DEFAULT;
        cs.ignore_case = false;
        cs.normalize = false;
        Query {
            tokens,
            method: opts.method,
            matcher_ci: Matcher::new(ci),
            matcher_cs: Matcher::new(cs),
            hay_buf: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// Match one haystack against one token, returning score and char indices.
    fn match_token(&mut self, tok_idx: usize, hay: &str, want_indices: bool) -> Option<(u32, Vec<u32>)> {
        let tok = &self.tokens[tok_idx];
        if let Some(re) = &tok.regex {
            let m = re.find(hay)?;
            let mut idx = Vec::new();
            if want_indices {
                let start_char = hay[..m.start()].chars().count() as u32;
                let len = m.as_str().chars().count() as u32;
                idx.extend(start_char..start_char + len);
            }
            // Prefer early and short matches.
            let score = 200u32.saturating_sub(m.start().min(150) as u32) + if m.start() == 0 { 50 } else { 0 };
            return Some((score, idx));
        }
        if self.method == Method::Prefix {
            return prefix_match(hay, &tok.chars, tok.case_sensitive, want_indices);
        }
        if self.method != Method::Fuzzy {
            return substring_match(hay, &tok.chars, tok.case_sensitive, want_indices);
        }
        self.hay_buf.clear();
        self.hay_buf.extend(hay.chars());
        let haystack = Utf32Str::Unicode(&self.hay_buf);
        let needle = Utf32Str::Unicode(&tok.chars);
        let matcher = if tok.case_sensitive { &mut self.matcher_cs } else { &mut self.matcher_ci };
        let mut idx = Vec::new();
        let score = if want_indices {
            matcher.fuzzy_indices(haystack, needle, &mut idx)?
        } else {
            matcher.fuzzy_match(haystack, needle)?
        };
        // Bonus for matching at the very start of the string.
        let starts = self.hay_buf.len() >= tok.chars.len()
            && self.hay_buf[..tok.chars.len()].iter().zip(&tok.chars).all(|(a, b)| fold(*a, tok.case_sensitive) == *b);
        Some((score as u32 + if starts { 30 } else { 0 }, idx))
    }

    /// Match an entry. `None` means filtered out.
    pub fn match_entry(&mut self, e: &Entry, want_highlights: bool) -> Option<MatchResult> {
        if self.tokens.is_empty() || e.permanent {
            return Some(MatchResult::default());
        }
        let display = e.display.text.as_str();
        let mut total = 0u32;
        let mut char_idx: Vec<u32> = Vec::new();
        for i in 0..self.tokens.len() {
            let negate = self.tokens[i].negate;
            let in_display = self.match_token(i, display, want_highlights && !negate);
            let found = match in_display {
                Some((s, idx)) => {
                    if !negate {
                        total += s;
                        char_idx.extend(idx);
                    }
                    true
                }
                None => {
                    if !e.meta.is_empty() {
                        match self.match_token(i, &e.meta, false) {
                            Some((s, _)) => {
                                if !negate {
                                    total += s / 3;
                                }
                                true
                            }
                            None => false,
                        }
                    } else {
                        false
                    }
                }
            };
            if found == negate {
                return None;
            }
        }
        let highlights = if want_highlights { char_indices_to_ranges(display, char_idx) } else { Vec::new() };
        Some(MatchResult { score: total, highlights })
    }

    /// Recompute highlights only (for visible rows).
    pub fn highlights(&mut self, e: &Entry) -> Vec<Range<usize>> {
        self.match_entry(e, true).map(|m| m.highlights).unwrap_or_default()
    }
}

fn fold(c: char, cs: bool) -> char {
    if cs {
        c
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// Case-(in)sensitive substring search preferring word starts.
fn substring_match(hay: &str, needle: &[char], cs: bool, want: bool) -> Option<(u32, Vec<u32>)> {
    if needle.is_empty() {
        return Some((0, vec![]));
    }
    let chars: Vec<char> = hay.chars().map(|c| fold(c, cs)).collect();
    if needle.len() > chars.len() {
        return None;
    }
    let mut best: Option<(u32, usize)> = None;
    for start in 0..=chars.len() - needle.len() {
        if chars[start..start + needle.len()] != *needle {
            continue;
        }
        let boundary = start == 0 || !chars[start - 1].is_alphanumeric();
        let camel = start > 0 && hay.chars().nth(start).map(|c| c.is_uppercase()).unwrap_or(false);
        let mut score = 100 + needle.len() as u32 * 16;
        if start == 0 {
            score += 60;
        } else if boundary {
            score += 40;
        } else if camel {
            score += 20;
        }
        score = score.saturating_sub(start.min(40) as u32);
        if start + needle.len() == chars.len() && start == 0 {
            score += 40; // exact match
        }
        if best.map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, start));
        }
        if start == 0 {
            break;
        }
    }
    let (score, start) = best?;
    let idx = if want { (start as u32..(start + needle.len()) as u32).collect() } else { vec![] };
    Some((score, idx))
}

fn prefix_match(hay: &str, needle: &[char], cs: bool, want: bool) -> Option<(u32, Vec<u32>)> {
    if needle.is_empty() {
        return Some((0, vec![]));
    }
    let chars: Vec<char> = hay.chars().collect();
    let eq = |a: char, b: char| if cs { a == b } else { a.to_lowercase().eq(b.to_lowercase()) };
    for start in 0..chars.len() {
        let at_word = start == 0 || !chars[start - 1].is_alphanumeric();
        if !at_word || start + needle.len() > chars.len() {
            continue;
        }
        if chars[start..start + needle.len()].iter().zip(needle).all(|(a, b)| eq(*a, *b)) {
            let score = 100 + if start == 0 { 50 } else { 0 } + needle.len() as u32 * 8;
            let idx = if want { (start as u32..(start + needle.len()) as u32).collect() } else { vec![] };
            return Some((score, idx));
        }
    }
    None
}

/// Turn char indices into merged byte ranges.
pub fn char_indices_to_ranges(s: &str, mut idx: Vec<u32>) -> Vec<Range<usize>> {
    if idx.is_empty() {
        return vec![];
    }
    idx.sort_unstable();
    idx.dedup();
    let offsets: Vec<(usize, usize)> = s.char_indices().map(|(b, c)| (b, b + c.len_utf8())).collect();
    let mut out: Vec<Range<usize>> = Vec::new();
    for i in idx {
        let Some(&(start, end)) = offsets.get(i as usize) else { continue };
        if let Some(last) = out.last_mut() {
            if last.end == start {
                last.end = end;
                continue;
            }
        }
        out.push(start..end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str) -> Entry {
        Entry::new(s)
    }

    #[test]
    fn normal_tokens_and_negation() {
        let opts = MatchOpts::default();
        let mut q = Query::new("fire fox", &opts);
        assert!(q.match_entry(&e("Firefox Web Browser"), false).is_some());
        assert!(q.match_entry(&e("Chromium"), false).is_none());
        let mut q = Query::new("web -fire", &opts);
        assert!(q.match_entry(&e("Firefox Web Browser"), false).is_none());
        assert!(q.match_entry(&e("GNOME Web"), false).is_some());
    }

    #[test]
    fn highlights_are_byte_ranges() {
        let mut q = Query::new("şar", &MatchOpts::default());
        let m = q.match_entry(&e("Müzik Şarkı"), true).unwrap();
        assert_eq!(m.highlights.len(), 1);
        let r = m.highlights[0].clone();
        assert_eq!(&"Müzik Şarkı"[r], "Şar");
    }

    #[test]
    fn fuzzy_and_prefix() {
        let mut opts = MatchOpts { method: Method::Fuzzy, ..Default::default() };
        let mut q = Query::new("ffx", &opts);
        assert!(q.match_entry(&e("Firefox"), false).is_some());
        opts.method = Method::Prefix;
        let mut q = Query::new("bro", &opts);
        assert!(q.match_entry(&e("Web Browser"), false).is_some());
        let mut q = Query::new("row", &opts);
        assert!(q.match_entry(&e("Web Browser"), false).is_none());
    }

    #[test]
    fn regex_glob_and_meta() {
        let mut q = Query::new("^fi.*x$", &MatchOpts { method: Method::Regex, ..Default::default() });
        assert!(q.match_entry(&e("Firefox"), false).is_some());
        let mut q = Query::new("f*x", &MatchOpts { method: Method::Glob, ..Default::default() });
        assert!(q.match_entry(&e("firefox"), false).is_some());
        let mut q = Query::new("internet", &MatchOpts::default());
        let mut ent = e("Firefox");
        assert!(q.match_entry(&ent, false).is_none());
        ent.meta = "Network;WebBrowser;internet".into();
        assert!(q.match_entry(&ent, false).is_some());
    }

    #[test]
    fn case_sensitivity() {
        let mut q = Query::new("Fire", &MatchOpts { case_sensitive: true, ..Default::default() });
        assert!(q.match_entry(&e("firefox"), false).is_none());
        let mut q = Query::new("Fire", &MatchOpts { case_smart: true, ..Default::default() });
        assert!(q.match_entry(&e("firefox"), false).is_none());
        let mut q = Query::new("fire", &MatchOpts { case_smart: true, ..Default::default() });
        assert!(q.match_entry(&e("Firefox"), false).is_some());
    }
}
