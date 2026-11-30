//! Parser for rofi's `.rasi` format (used for both config and themes).
//!
//! This is a pragmatic subset: sections with (comma separated) selectors,
//! `name: value;` properties, `@import` / `@theme`, variables (`@name`,
//! `var(name, default)`), colors, distances, strings, lists and booleans.
//! `@media` blocks and unknown functions are skipped gracefully.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
    }
    pub fn with_alpha(self, a: f32) -> Rgba {
        Rgba { a, ..self }
    }
    pub fn to_u8(self) -> [u8; 4] {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        [c(self.r), c(self.g), c(self.b), c(self.a)]
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unit {
    Px,
    Em,
    Ch,
    Percent,
    Mm,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Term {
    Str(String),
    Ident(String),
    Number(f32),
    Distance(f32, Unit),
    Color(Rgba),
    Bool(bool),
    Ref(String, Option<Box<Term>>),
    List(Vec<String>),
    Inherit,
}

pub type Value = Vec<Term>;

#[derive(Debug, Clone, Default)]
pub struct Section {
    pub selectors: Vec<String>,
    pub props: Vec<(String, Value)>,
    /// Nested sections (only used inside `configuration { }`).
    pub children: Vec<Section>,
}

#[derive(Debug, Clone, Default)]
pub struct Document {
    pub sections: Vec<Section>,
    /// Theme requested via `@theme "name"` (last one wins).
    pub theme: Option<String>,
}

#[derive(Debug)]
pub struct ParseError {
    pub file: String,
    pub line: usize,
    pub msg: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.line, self.msg)
    }
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
    file: String,
    base_dir: Option<PathBuf>,
    depth: usize,
}

/// Parse rasi source text. `base` is the file path used to resolve
/// relative `@import` statements.
pub fn parse_str(src: &str, base: Option<&Path>) -> Result<Document, ParseError> {
    parse_inner(src, base, 0)
}

pub fn parse_file(path: &Path) -> Result<Document, ParseError> {
    let src = std::fs::read_to_string(path).map_err(|e| ParseError {
        file: path.display().to_string(),
        line: 0,
        msg: e.to_string(),
    })?;
    parse_inner(&src, Some(path), 0)
}

fn parse_inner(src: &str, base: Option<&Path>, depth: usize) -> Result<Document, ParseError> {
    let mut p = Parser {
        src: src.as_bytes(),
        pos: 0,
        file: base.map(|b| b.display().to_string()).unwrap_or_else(|| "<string>".into()),
        base_dir: base.and_then(|b| b.parent().map(|p| p.to_path_buf())),
        depth,
    };
    p.document()
}

impl<'a> Parser<'a> {
    fn err<T>(&self, msg: impl Into<String>) -> Result<T, ParseError> {
        let line = self.src[..self.pos.min(self.src.len())].iter().filter(|&&c| c == b'\n').count() + 1;
        Err(ParseError { file: self.file.clone(), line, msg: msg.into() })
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        loop {
            while let Some(c) = self.peek() {
                if c.is_ascii_whitespace() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.src[self.pos..].starts_with(b"//") {
                while let Some(c) = self.peek() {
                    self.pos += 1;
                    if c == b'\n' {
                        break;
                    }
                }
                continue;
            }
            if self.src[self.pos..].starts_with(b"/*") {
                self.pos += 2;
                while self.pos < self.src.len() && !self.src[self.pos..].starts_with(b"*/") {
                    self.pos += 1;
                }
                self.pos = (self.pos + 2).min(self.src.len());
                continue;
            }
            break;
        }
    }

    fn read_string(&mut self) -> Result<String, ParseError> {
        // assumes current char is a quote
        let q = self.peek().unwrap();
        self.pos += 1;
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            self.pos += 1;
            if c == b'\\' {
                if let Some(n) = self.peek() {
                    self.pos += 1;
                    match n {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        other => out.push(other),
                    }
                }
                continue;
            }
            if c == q {
                return Ok(String::from_utf8_lossy(&out).into_owned());
            }
            out.push(c);
        }
        self.err("unterminated string")
    }

    fn document(&mut self) -> Result<Document, ParseError> {
        let mut doc = Document::default();
        loop {
            self.skip_ws();
            let Some(c) = self.peek() else { break };
            if c == b'@' {
                self.at_rule(&mut doc)?;
                continue;
            }
            if c == b'}' {
                return self.err("unexpected '}'");
            }
            let section = self.section()?;
            doc.sections.push(section);
        }
        Ok(doc)
    }

    fn ident(&mut self) -> String {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        String::from_utf8_lossy(&self.src[start..self.pos]).into_owned()
    }

    fn at_rule(&mut self, doc: &mut Document) -> Result<(), ParseError> {
        self.pos += 1; // '@'
        let name = self.ident();
        self.skip_ws();
        match name.as_str() {
            "import" | "theme" => {
                let arg = match self.peek() {
                    Some(b'"') | Some(b'\'') => self.read_string()?,
                    _ => {
                        let start = self.pos;
                        while let Some(c) = self.peek() {
                            if c == b';' || c == b'\n' {
                                break;
                            }
                            self.pos += 1;
                        }
                        String::from_utf8_lossy(&self.src[start..self.pos]).trim().to_string()
                    }
                };
                self.skip_ws();
                if self.peek() == Some(b';') {
                    self.pos += 1;
                }
                if name == "theme" {
                    // A theme replaces everything parsed so far that is not configuration.
                    doc.sections.retain(|s| s.selectors.iter().any(|x| x == "configuration"));
                    doc.theme = Some(arg);
                } else if self.depth < 16 {
                    if let Some(path) = resolve_theme_path(&arg, self.base_dir.as_deref()) {
                        match std::fs::read_to_string(&path) {
                            Ok(src) => {
                                let sub = parse_inner(&src, Some(&path), self.depth + 1)?;
                                doc.sections.extend(sub.sections);
                                if sub.theme.is_some() {
                                    doc.theme = sub.theme;
                                }
                            }
                            Err(e) => eprintln!("spotcrab: cannot import {}: {e}", path.display()),
                        }
                    } else {
                        eprintln!("spotcrab: @import \"{arg}\": file not found");
                    }
                }
                Ok(())
            }
            _ => {
                // @media and friends: skip header and a balanced block.
                while let Some(c) = self.peek() {
                    if c == b'{' {
                        break;
                    }
                    if c == b';' {
                        self.pos += 1;
                        return Ok(());
                    }
                    self.pos += 1;
                }
                self.skip_block()
            }
        }
    }

    fn skip_block(&mut self) -> Result<(), ParseError> {
        if self.peek() != Some(b'{') {
            return Ok(());
        }
        let mut depth = 0;
        while let Some(c) = self.peek() {
            match c {
                b'"' | b'\'' => {
                    self.read_string()?;
                    continue;
                }
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        self.pos += 1;
                        return Ok(());
                    }
                }
                _ => {}
            }
            self.pos += 1;
        }
        self.err("unterminated block")
    }

    fn section(&mut self) -> Result<Section, ParseError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == b'{' {
                break;
            }
            if c == b';' || c == b'}' {
                return self.err("expected '{'");
            }
            self.pos += 1;
        }
        if self.peek() != Some(b'{') {
            return self.err("expected '{'");
        }
        let header = String::from_utf8_lossy(&self.src[start..self.pos]).into_owned();
        self.pos += 1;
        let selectors = header.split(',').map(normalize_selector).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        let mut section = Section { selectors, ..Default::default() };
        loop {
            self.skip_ws();
            match self.peek() {
                None => return self.err("unexpected end of file inside section"),
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(b'@') => {
                    // nested at-rule (e.g. @media) inside a section: skip
                    let mut dummy = Document::default();
                    self.at_rule(&mut dummy)?;
                }
                Some(_) => {
                    // property or nested section
                    let save = self.pos;
                    let name = self.prop_name();
                    self.skip_ws();
                    match self.peek() {
                        Some(b':') => {
                            self.pos += 1;
                            let value = self.value()?;
                            section.props.push((name, value));
                        }
                        Some(b'{') => {
                            self.pos = save;
                            let child = self.section()?;
                            section.children.push(child);
                        }
                        _ => {
                            // Tolerate junk until next ';' or '}'.
                            while let Some(c) = self.peek() {
                                if c == b';' {
                                    self.pos += 1;
                                    break;
                                }
                                if c == b'}' {
                                    break;
                                }
                                self.pos += 1;
                            }
                        }
                    }
                }
            }
        }
        Ok(section)
    }

    fn prop_name(&mut self) -> String {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c == b'.' {
                self.pos += 1;
            } else {
                break;
            }
        }
        String::from_utf8_lossy(&self.src[start..self.pos]).to_lowercase()
    }

    /// Read raw value text until ';' (or '}' which ends the section), honouring quotes.
    fn value(&mut self) -> Result<Value, ParseError> {
        let mut raw = String::new();
        let mut depth = 0i32;
        loop {
            let Some(c) = self.peek() else { break };
            match c {
                b'"' | b'\'' => {
                    let s = self.read_string()?;
                    raw.push('"');
                    raw.push_str(&s.replace('"', "\u{1}"));
                    raw.push('"');
                    continue;
                }
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b';' if depth <= 0 => {
                    self.pos += 1;
                    break;
                }
                b'}' if depth <= 0 => break,
                b'\n' if depth <= 0 && raw.trim_end().ends_with(',') => {}
                _ => {}
            }
            // handle utf8 properly by pushing bytes through a small buffer
            let ch_len = utf8_len(c);
            let end = (self.pos + ch_len).min(self.src.len());
            raw.push_str(&String::from_utf8_lossy(&self.src[self.pos..end]));
            self.pos = end;
        }
        Ok(parse_value(raw.trim()))
    }
}

fn utf8_len(first: u8) -> usize {
    match first {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}

/// Normalise a selector to `widget [state]`.
///
/// rofi accepts several spellings for the same thing; all of these become
/// `element selected.normal`:
/// `element selected.normal`, `element.selected.normal`, `#element.selected.normal`
/// and the old full-path form `#window.mainbox.listview.element.selected.normal`.
pub fn normalize_selector(s: &str) -> String {
    const STATES: &[&str] = &["normal", "selected", "alternate", "urgent", "active"];
    let s = s.trim().trim_start_matches('#');
    let mut tokens = s.split_whitespace();
    let Some(first) = tokens.next() else { return String::new() };
    let parts: Vec<&str> = first.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return String::new();
    }
    // First dotted part (after the widget name) that is a state keyword.
    let state_at = parts.iter().skip(1).position(|p| STATES.contains(p)).map(|i| i + 1).unwrap_or(parts.len());
    // In a path like window.mainbox.listview.element the last widget is the target.
    let widget = parts[state_at - 1];
    let mut state: Vec<&str> = parts[state_at..].to_vec();
    for t in tokens {
        state.extend(t.split('.').filter(|p| !p.is_empty()));
    }
    if state.is_empty() {
        widget.to_string()
    } else {
        format!("{widget} {}", state.join("."))
    }
}

/// Split a raw value string into top level terms.
fn split_terms(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0;
    let mut in_str = false;
    for c in raw.chars() {
        if in_str {
            cur.push(c);
            if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                cur.push(c);
            }
            '(' | '[' => {
                depth += 1;
                cur.push(c);
            }
            ')' | ']' => {
                depth -= 1;
                cur.push(c);
            }
            c if (c.is_whitespace() || c == ',') && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn parse_value(raw: &str) -> Value {
    let terms: Vec<Term> = split_terms(raw).iter().filter_map(|t| parse_term(t)).collect();
    // rofi allows `color / alpha`, e.g. `white / 5%` or `#ff0000 / 0.5`.
    let mut out: Vec<Term> = Vec::with_capacity(terms.len());
    let mut i = 0;
    while i < terms.len() {
        if let (Term::Color(c), Some(Term::Ident(slash)), Some(alpha)) = (&terms[i], terms.get(i + 1), terms.get(i + 2))
        {
            if slash == "/" {
                let a = match alpha {
                    Term::Distance(v, Unit::Percent) => Some(v / 100.0),
                    Term::Number(v) => Some(if *v > 1.0 { v / 100.0 } else { *v }),
                    _ => None,
                };
                if let Some(a) = a {
                    out.push(Term::Color(c.with_alpha(c.a * a.clamp(0.0, 1.0))));
                    i += 3;
                    continue;
                }
            }
        }
        out.push(terms[i].clone());
        i += 1;
    }
    out
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches('"').replace('\u{1}', "\"")
}

fn parse_term(t: &str) -> Option<Term> {
    let t = t.trim();
    if t.is_empty() {
        return None;
    }
    if t.starts_with('"') {
        return Some(Term::Str(unquote(t)));
    }
    if let Some(name) = t.strip_prefix('@') {
        return Some(Term::Ref(name.to_lowercase(), None));
    }
    if t.starts_with('[') && t.ends_with(']') {
        let inner = &t[1..t.len() - 1];
        let items = split_terms(inner).into_iter().map(|s| unquote(&s)).collect();
        return Some(Term::List(items));
    }
    if let Some(c) = parse_color(t) {
        return Some(Term::Color(c));
    }
    let lower = t.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("var(").and_then(|s| s.strip_suffix(')')) {
        let mut parts = inner.splitn(2, ',');
        let name = parts.next().unwrap_or("").trim().trim_start_matches('@').to_string();
        let fallback = parts.next().and_then(|f| parse_term(f.trim())).map(Box::new);
        return Some(Term::Ref(name, fallback));
    }
    if lower.starts_with("linear-gradient(") || lower.starts_with("radial-gradient(") {
        // Approximate a gradient by its first color.
        let inner = &t[t.find('(').unwrap() + 1..t.len().saturating_sub(1)];
        for part in split_terms(inner) {
            if let Some(c) = parse_color(&part) {
                return Some(Term::Color(c));
            }
        }
        return None;
    }
    if lower.starts_with("calc(") {
        // Very small subset: calc( a +|- b ) with same units.
        let inner = &t[5..t.len().saturating_sub(1)];
        let parts: Vec<&str> = inner.split_whitespace().collect();
        if parts.len() == 3 {
            if let (Some(Term::Distance(a, ua)), Some(Term::Distance(b, ub))) =
                (parse_term(parts[0]), parse_term(parts[2]))
            {
                if ua == ub {
                    let v = match parts[1] {
                        "+" => a + b,
                        "-" => a - b,
                        "*" => a * b,
                        _ => a,
                    };
                    return Some(Term::Distance(v, ua));
                }
            }
        }
        return None;
    }
    match lower.as_str() {
        "true" => return Some(Term::Bool(true)),
        "false" => return Some(Term::Bool(false)),
        "inherit" => return Some(Term::Inherit),
        _ => {}
    }
    if let Some(d) = parse_distance(&lower) {
        return Some(d);
    }
    Some(Term::Ident(t.to_string()))
}

fn parse_distance(t: &str) -> Option<Term> {
    let num_end = t
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && i == 0)))
        .map(|(i, _)| i)
        .unwrap_or(t.len());
    if num_end == 0 {
        return None;
    }
    let n: f32 = t[..num_end].parse().ok()?;
    let unit = match &t[num_end..] {
        "" => return Some(Term::Number(n)),
        "px" => Unit::Px,
        "em" => Unit::Em,
        "ch" => Unit::Ch,
        "%" => Unit::Percent,
        "mm" => Unit::Mm,
        _ => return None,
    };
    Some(Term::Distance(n, unit))
}

pub fn parse_color(t: &str) -> Option<Rgba> {
    let t = t.trim();
    if let Some(hex) = t.strip_prefix('#') {
        let v = |s: &str| u8::from_str_radix(s, 16).ok();
        let d = |c: char| u8::from_str_radix(&c.to_string(), 16).ok().map(|x| x * 17);
        let cs: Vec<char> = hex.chars().collect();
        let (r, g, b, a) = match cs.len() {
            3 => (d(cs[0])?, d(cs[1])?, d(cs[2])?, 255),
            4 => (d(cs[0])?, d(cs[1])?, d(cs[2])?, d(cs[3])?),
            6 => (v(&hex[0..2])?, v(&hex[2..4])?, v(&hex[4..6])?, 255),
            8 => (v(&hex[0..2])?, v(&hex[2..4])?, v(&hex[4..6])?, v(&hex[6..8])?),
            _ => return None,
        };
        return Some(Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: a as f32 / 255.0 });
    }
    let lower = t.to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("argb:") {
        // legacy argb:AARRGGBB
        if hex.len() == 8 {
            let v = |s: &str| u8::from_str_radix(s, 16).ok();
            let (a, r, g, b) = (v(&hex[0..2])?, v(&hex[2..4])?, v(&hex[4..6])?, v(&hex[6..8])?);
            return Some(Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: a as f32 / 255.0 });
        }
        return None;
    }
    if let Some(open) = lower.find('(') {
        let func = &lower[..open];
        let inner = lower[open + 1..].trim_end_matches(')');
        let args: Vec<&str> =
            inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|s| !s.is_empty()).collect();
        let num = |s: &str, scale: f32| -> Option<f32> {
            if let Some(p) = s.strip_suffix('%') {
                Some(p.parse::<f32>().ok()? / 100.0)
            } else {
                Some(s.trim_end_matches("deg").parse::<f32>().ok()? / scale)
            }
        };
        match func {
            "rgb" | "rgba" if args.len() >= 3 => {
                let a = if args.len() > 3 { num(args[3], 1.0)? } else { 1.0 };
                return Some(Rgba { r: num(args[0], 255.0)?, g: num(args[1], 255.0)?, b: num(args[2], 255.0)?, a });
            }
            "hsl" | "hsla" if args.len() >= 3 => {
                let h = args[0].trim_end_matches("deg").parse::<f32>().ok()?;
                let s = num(args[1], 100.0)?;
                let l = num(args[2], 100.0)?;
                let a = if args.len() > 3 { num(args[3], 1.0)? } else { 1.0 };
                let (r, g, b) = hsl_to_rgb(h, s, l);
                return Some(Rgba { r, g, b, a });
            }
            _ => return None,
        }
    }
    named_color(&lower)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let h = ((h % 360.0) + 360.0) % 360.0 / 360.0;
    if s == 0.0 {
        return (l, l, l);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |mut t: f32| {
        if t < 0.0 {
            t += 1.0
        }
        if t > 1.0 {
            t -= 1.0
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0))
}

fn named_color(n: &str) -> Option<Rgba> {
    Some(match n {
        "transparent" => Rgba::TRANSPARENT,
        "black" => Rgba::rgb(0, 0, 0),
        "white" => Rgba::rgb(255, 255, 255),
        "red" => Rgba::rgb(255, 0, 0),
        "green" => Rgba::rgb(0, 128, 0),
        "lime" => Rgba::rgb(0, 255, 0),
        "blue" => Rgba::rgb(0, 0, 255),
        "yellow" => Rgba::rgb(255, 255, 0),
        "cyan" | "aqua" => Rgba::rgb(0, 255, 255),
        "magenta" | "fuchsia" => Rgba::rgb(255, 0, 255),
        "gray" | "grey" => Rgba::rgb(128, 128, 128),
        "darkgray" | "darkgrey" => Rgba::rgb(169, 169, 169),
        "lightgray" | "lightgrey" => Rgba::rgb(211, 211, 211),
        "silver" => Rgba::rgb(192, 192, 192),
        "maroon" => Rgba::rgb(128, 0, 0),
        "olive" => Rgba::rgb(128, 128, 0),
        "navy" => Rgba::rgb(0, 0, 128),
        "purple" => Rgba::rgb(128, 0, 128),
        "teal" => Rgba::rgb(0, 128, 128),
        "orange" => Rgba::rgb(255, 165, 0),
        "pink" => Rgba::rgb(255, 192, 203),
        "brown" => Rgba::rgb(165, 42, 42),
        "gold" => Rgba::rgb(255, 215, 0),
        "indigo" => Rgba::rgb(75, 0, 130),
        "violet" => Rgba::rgb(238, 130, 238),
        "crimson" => Rgba::rgb(220, 20, 60),
        "coral" => Rgba::rgb(255, 127, 80),
        "salmon" => Rgba::rgb(250, 128, 114),
        "tomato" => Rgba::rgb(255, 99, 71),
        "darkslategray" | "darkslategrey" => Rgba::rgb(47, 79, 79),
        "dimgray" | "dimgrey" => Rgba::rgb(105, 105, 105),
        "slategray" | "slategrey" => Rgba::rgb(112, 128, 144),
        "steelblue" => Rgba::rgb(70, 130, 180),
        "royalblue" => Rgba::rgb(65, 105, 225),
        "dodgerblue" => Rgba::rgb(30, 144, 255),
        "skyblue" => Rgba::rgb(135, 206, 235),
        "seagreen" => Rgba::rgb(46, 139, 87),
        "forestgreen" => Rgba::rgb(34, 139, 34),
        "darkgreen" => Rgba::rgb(0, 100, 0),
        "darkred" => Rgba::rgb(139, 0, 0),
        "darkblue" => Rgba::rgb(0, 0, 139),
        "beige" => Rgba::rgb(245, 245, 220),
        "ivory" => Rgba::rgb(255, 255, 240),
        "khaki" => Rgba::rgb(240, 230, 140),
        "lavender" => Rgba::rgb(230, 230, 250),
        "turquoise" => Rgba::rgb(64, 224, 208),
        "tan" => Rgba::rgb(210, 180, 140),
        "wheat" => Rgba::rgb(245, 222, 179),
        "orchid" => Rgba::rgb(218, 112, 214),
        "plum" => Rgba::rgb(221, 160, 221),
        "chocolate" => Rgba::rgb(210, 105, 30),
        "firebrick" => Rgba::rgb(178, 34, 34),
        "gainsboro" => Rgba::rgb(220, 220, 220),
        "whitesmoke" => Rgba::rgb(245, 245, 245),
        "snow" => Rgba::rgb(255, 250, 250),
        "honeydew" => Rgba::rgb(240, 255, 240),
        "mintcream" => Rgba::rgb(245, 255, 250),
        "aliceblue" => Rgba::rgb(240, 248, 255),
        _ => return None,
    })
}

/// Directories that are searched for theme files, in priority order.
pub fn theme_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(cfg) = crate::xdg::config_home() {
        v.push(cfg.join("spotcrab/themes"));
        v.push(cfg.join("rofi/themes"));
        v.push(cfg.join("rofi"));
    }
    if let Some(data) = crate::xdg::data_home() {
        v.push(data.join("spotcrab/themes"));
        v.push(data.join("rofi/themes"));
    }
    for d in crate::xdg::data_dirs() {
        v.push(d.join("spotcrab/themes"));
        v.push(d.join("rofi/themes"));
    }
    v
}

/// Resolve a theme name or path the way rofi does.
pub fn resolve_theme_path(name: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let expanded = crate::xdg::expand_tilde(name);
    let p = PathBuf::from(&expanded);
    let with_ext = |p: &Path| -> Vec<PathBuf> {
        if p.extension().is_some() {
            vec![p.to_path_buf()]
        } else {
            vec![p.with_extension("rasi"), p.to_path_buf()]
        }
    };
    if p.is_absolute() {
        return with_ext(&p).into_iter().find(|c| c.is_file());
    }
    if let Some(base) = base_dir {
        for c in with_ext(&base.join(&p)) {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    for dir in theme_dirs() {
        for c in with_ext(&dir.join(&p)) {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    // relative to the current directory as a last resort
    with_ext(&p).into_iter().find(|c| c.is_file())
}

/// Flattened `configuration { ... }` values: `name -> raw value`.
/// Nested sections become `section.name`.
pub fn collect_configuration(doc: &Document) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    fn walk(prefix: &str, s: &Section, out: &mut HashMap<String, Value>) {
        for (k, v) in &s.props {
            let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            out.insert(key, v.clone());
        }
        for c in &s.children {
            for sel in &c.selectors {
                let p = if prefix.is_empty() { sel.clone() } else { format!("{prefix}.{sel}") };
                walk(&p, c, out);
            }
        }
    }
    for s in &doc.sections {
        if s.selectors.iter().any(|x| x == "configuration") {
            walk("", s, &mut out);
        }
    }
    out
}

/// Render a value back to a plain string (used for config values).
pub fn value_to_string(v: &Value) -> String {
    v.iter()
        .map(|t| match t {
            Term::Str(s) | Term::Ident(s) => s.clone(),
            Term::Number(n) => trim_float(*n),
            Term::Distance(n, u) => format!(
                "{}{}",
                trim_float(*n),
                match u {
                    Unit::Px => "px",
                    Unit::Em => "em",
                    Unit::Ch => "ch",
                    Unit::Percent => "%",
                    Unit::Mm => "mm",
                }
            ),
            Term::Bool(b) => b.to_string(),
            Term::List(l) => l.join(","),
            Term::Ref(r, _) => format!("@{r}"),
            Term::Color(c) => {
                let [r, g, b, a] = c.to_u8();
                format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
            }
            Term::Inherit => "inherit".into(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn trim_float(n: f32) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_and_values() {
        let src = r#"
            /* comment */
            * { bg: #1e1e2eff; fg: rgba(255, 255, 255, 50%); font: "Mono 12"; }
            window, #mainbox { width: 40%; padding: 5px 10px; border: 0 0 2px 0; }
            element selected.normal { background-color: @bg; text-color: var(fg, #fff); }
            listview { lines: 8; scrollbar: false; children: [ "a", b ]; }
            configuration { modi: "drun,run"; show-icons: true; filebrowser { directory: "~"; } }
            @media (max-width: 100px) { window { width: 10px; } }
        "#;
        let doc = parse_str(src, None).unwrap();
        assert_eq!(doc.sections.len(), 5);
        assert_eq!(doc.sections[1].selectors, vec!["window", "mainbox"]);
        let star = &doc.sections[0].props;
        assert_eq!(star[0].1, vec![Term::Color(Rgba { r: 30.0 / 255.0, g: 30.0 / 255.0, b: 46.0 / 255.0, a: 1.0 })]);
        assert!(matches!(star[1].1[0], Term::Color(c) if (c.a - 0.5).abs() < 0.01));
        assert_eq!(star[2].1, vec![Term::Str("Mono 12".into())]);
        let w = &doc.sections[1].props;
        assert_eq!(w[0].1, vec![Term::Distance(40.0, Unit::Percent)]);
        assert_eq!(w[1].1.len(), 2);
        assert_eq!(w[2].1.len(), 4);
        assert_eq!(doc.sections[2].selectors[0], "element selected.normal");
        assert!(matches!(&doc.sections[2].props[1].1[0], Term::Ref(n, Some(_)) if n == "fg"));
        assert_eq!(doc.sections[3].props[2].1, vec![Term::List(vec!["a".into(), "b".into()])]);
        let cfg = collect_configuration(&doc);
        assert_eq!(value_to_string(&cfg["modi"]), "drun,run");
        assert_eq!(value_to_string(&cfg["filebrowser.directory"]), "~");
    }

    #[test]
    fn dotted_selectors() {
        assert_eq!(normalize_selector("element selected.normal"), "element selected.normal");
        assert_eq!(normalize_selector("element.selected.normal"), "element selected.normal");
        assert_eq!(normalize_selector("#element.selected.normal"), "element selected.normal");
        assert_eq!(normalize_selector("#window.mainbox.listview.element.selected.normal"), "element selected.normal");
        assert_eq!(normalize_selector("element.alternate.active"), "element alternate.active");
        assert_eq!(normalize_selector("button.selected"), "button selected");
        assert_eq!(normalize_selector("element-text.selected"), "element-text selected");
        assert_eq!(normalize_selector("  #mainbox.listview "), "listview");
        assert_eq!(normalize_selector("textbox-prompt-colon"), "textbox-prompt-colon");
        assert_eq!(normalize_selector("*"), "*");
        assert_eq!(normalize_selector("element.selected normal"), "element selected.normal");
    }

    #[test]
    fn color_with_alpha_suffix() {
        let v = parse_value("white / 5%");
        assert_eq!(v.len(), 1);
        assert!(matches!(v[0], Term::Color(c) if (c.a - 0.05).abs() < 1e-3 && c.r == 1.0));
    }

    #[test]
    fn theme_directive_resets_sections() {
        let doc = parse_str("window { width: 1px; } configuration { a: 1; } @theme \"x\"", None).unwrap();
        assert_eq!(doc.sections.len(), 1);
        assert_eq!(doc.theme.as_deref(), Some("x"));
    }
}
