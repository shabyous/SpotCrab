//! Theme model on top of parsed rasi documents.
//!
//! Lookups follow rofi semantics closely enough for real-world themes:
//! state-qualified selectors (`element selected.normal`), `inherit`,
//! variables (`@var`, `var()`), and the global `*` section.

use std::collections::HashMap;

use crate::rasi::{self, Document, Rgba, Term, Unit, Value};

pub const DEFAULT_THEME: &str = include_str!("../themes/crab.rasi");

#[derive(Debug, Clone, Default)]
pub struct Theme {
    map: HashMap<String, HashMap<String, Value>>,
    /// `configuration { }` values found in theme files, in load order.
    pub configuration: Vec<(String, String)>,
}

/// Properties that flow from parent to child when a widget does not set them.
fn inheritable(prop: &str) -> bool {
    matches!(prop, "text-color" | "font" | "highlight" | "placeholder-color" | "cursor-color")
}

pub fn parent_of(widget: &str) -> Option<&'static str> {
    Some(match widget {
        "window" => return None,
        "mainbox" | "error-message" => "window",
        "inputbar" | "message" | "listview" | "mode-switcher" | "sidebar" => "mainbox",
        "prompt"
        | "entry"
        | "case-indicator"
        | "num-filtered-rows"
        | "num-rows"
        | "textbox-num-sep"
        | "textbox-prompt-colon"
        | "overlay" => "inputbar",
        "textbox" => "message",
        "element" | "scrollbar" => "listview",
        "element-icon" | "element-text" | "element-index" => "element",
        "button" => "mode-switcher",
        w if w.starts_with("textbox-") || w.starts_with("icon-") => "inputbar",
        _ => "mainbox",
    })
}

impl Theme {
    pub fn add_document(&mut self, doc: &Document) {
        let mut cfg: Vec<(String, String)> =
            rasi::collect_configuration(doc).into_iter().map(|(k, v)| (k, rasi::value_to_string(&v))).collect();
        cfg.sort();
        self.configuration.extend(cfg);
        for s in &doc.sections {
            for sel in &s.selectors {
                if sel == "configuration" {
                    continue;
                }
                let entry = self.map.entry(sel.clone()).or_default();
                for (k, v) in &s.props {
                    entry.insert(k.clone(), v.clone());
                }
            }
        }
    }

    pub fn parse_into(&mut self, src: &str) -> Result<(), rasi::ParseError> {
        let doc = rasi::parse_str(src, None)?;
        self.add_document(&doc);
        Ok(())
    }

    pub fn default_theme() -> Theme {
        let mut t = Theme::default();
        t.parse_into(DEFAULT_THEME).expect("built-in theme parses");
        t
    }

    fn raw(&self, sel: &str, prop: &str) -> Option<&Value> {
        self.map.get(sel).and_then(|m| m.get(prop))
    }

    fn state_candidates(widget: &str, state: Option<&str>) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(st) = state {
            v.push(format!("{widget} {st}"));
            let mut parts = st.splitn(2, '.');
            let first = parts.next().unwrap_or("");
            let second = parts.next();
            if second.is_some() {
                v.push(format!("{widget} {first}"));
            }
            if first == "alternate" {
                if let Some(sec) = second {
                    v.push(format!("{widget} normal.{sec}"));
                }
                v.push(format!("{widget} normal"));
            }
        }
        v.push(widget.to_string());
        v
    }

    /// Find a property set directly on the widget (not via `*` or parents).
    fn direct(&self, widget: &str, state: Option<&str>, prop: &str) -> Option<&Value> {
        for sel in Self::state_candidates(widget, state) {
            if let Some(v) = self.raw(&sel, prop) {
                return Some(v);
            }
        }
        None
    }

    /// Full lookup with inheritance and variable resolution.
    pub fn get(&self, widget: &str, state: Option<&str>, prop: &str) -> Option<Value> {
        self.get_depth(widget, state, prop, 0)
    }

    fn get_depth(&self, widget: &str, state: Option<&str>, prop: &str, depth: u32) -> Option<Value> {
        if depth > 24 {
            return None;
        }
        if let Some(v) = self.direct(widget, state, prop) {
            if matches!(v.first(), Some(Term::Inherit)) {
                if prop == "background-color" {
                    // The parent already painted it: inheriting means "transparent".
                    return Some(vec![Term::Color(Rgba::TRANSPARENT)]);
                }
                return parent_of(widget).and_then(|p| self.get_depth(p, state, prop, depth + 1));
            }
            return Some(self.resolve(v, widget, state, depth));
        }
        if inheritable(prop) {
            let mut w = widget;
            while let Some(p) = parent_of(w) {
                if let Some(v) = self.direct(p, state, prop) {
                    if !matches!(v.first(), Some(Term::Inherit)) {
                        return Some(self.resolve(v, p, state, depth));
                    }
                }
                w = p;
            }
        }
        self.raw("*", prop).map(|v| self.resolve(v, widget, state, depth))
    }

    fn resolve(&self, v: &Value, widget: &str, state: Option<&str>, depth: u32) -> Value {
        let mut out = Vec::with_capacity(v.len());
        for t in v {
            match t {
                Term::Ref(name, fallback) => {
                    let r = self
                        .get_depth(widget, state, name, depth + 1)
                        .or_else(|| self.raw("*", name).map(|v| self.resolve(v, "*", None, depth + 1)));
                    match r {
                        Some(r) => out.extend(r),
                        None => {
                            if let Some(f) = fallback {
                                out.extend(self.resolve(&vec![(**f).clone()], widget, state, depth + 1));
                            }
                        }
                    }
                }
                other => out.push(other.clone()),
            }
        }
        out
    }

    // ---- typed helpers ------------------------------------------------

    pub fn color(&self, widget: &str, state: Option<&str>, prop: &str) -> Option<Rgba> {
        self.get(widget, state, prop)?.iter().find_map(|t| match t {
            Term::Color(c) => Some(*c),
            _ => None,
        })
    }

    pub fn dist(&self, widget: &str, state: Option<&str>, prop: &str) -> Option<Dist> {
        self.get(widget, state, prop)?.iter().find_map(Dist::from_term)
    }

    pub fn sides(&self, widget: &str, state: Option<&str>, prop: &str) -> Sides<Dist> {
        let Some(v) = self.get(widget, state, prop) else { return Sides::all(Dist::ZERO) };
        let d: Vec<Dist> = v.iter().filter_map(Dist::from_term).collect();
        match d.len() {
            0 => Sides::all(Dist::ZERO),
            1 => Sides::all(d[0]),
            2 => Sides { top: d[0], right: d[1], bottom: d[0], left: d[1] },
            3 => Sides { top: d[0], right: d[1], bottom: d[2], left: d[1] },
            _ => Sides { top: d[0], right: d[1], bottom: d[2], left: d[3] },
        }
    }

    pub fn bool(&self, widget: &str, state: Option<&str>, prop: &str) -> Option<bool> {
        self.get(widget, state, prop)?.iter().find_map(|t| match t {
            Term::Bool(b) => Some(*b),
            Term::Ident(s) => match s.as_str() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
            _ => None,
        })
    }

    pub fn number(&self, widget: &str, state: Option<&str>, prop: &str) -> Option<f32> {
        self.get(widget, state, prop)?.iter().find_map(|t| match t {
            Term::Number(n) => Some(*n),
            Term::Distance(n, Unit::Px) => Some(*n),
            _ => None,
        })
    }

    pub fn string(&self, widget: &str, state: Option<&str>, prop: &str) -> Option<String> {
        let v = self.get(widget, state, prop)?;
        let parts: Vec<String> = v
            .iter()
            .filter_map(|t| match t {
                Term::Str(s) | Term::Ident(s) => Some(s.clone()),
                Term::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" "))
        }
    }

    pub fn list(&self, widget: &str, state: Option<&str>, prop: &str) -> Option<Vec<String>> {
        self.get(widget, state, prop)?.iter().find_map(|t| match t {
            Term::List(l) => Some(l.clone()),
            _ => None,
        })
    }

    pub fn highlight(&self, widget: &str, state: Option<&str>) -> Highlight {
        let mut h = Highlight::default();
        let Some(v) = self.get(widget, state, "highlight") else {
            h.bold = true;
            h.underline = true;
            return h;
        };
        for t in v {
            match t {
                Term::Ident(s) => match s.to_ascii_lowercase().as_str() {
                    "bold" => h.bold = true,
                    "underline" => h.underline = true,
                    "italic" => h.italic = true,
                    "strikethrough" => h.strikethrough = true,
                    _ => {}
                },
                Term::Color(c) => h.color = Some(c),
                _ => {}
            }
        }
        h
    }

    /// Generic setter used for command line overrides (`-lines`, `-width`, ...).
    pub fn set(&mut self, selector: &str, prop: &str, value: Value) {
        self.map.entry(selector.to_string()).or_default().insert(prop.to_string(), value);
    }

    /// Dump the theme as rasi.
    pub fn dump(&self) -> String {
        let mut sels: Vec<&String> = self.map.keys().collect();
        sels.sort_by_key(|s| (s.as_str() != "*", s.to_string()));
        let mut out = String::new();
        for s in sels {
            out.push_str(&format!("{s} {{\n"));
            let mut props: Vec<_> = self.map[s].iter().collect();
            props.sort_by_key(|(k, _)| k.to_string());
            for (k, v) in props {
                out.push_str(&format!("    {k}: {};\n", dump_value(v)));
            }
            out.push_str("}\n");
        }
        out
    }
}

fn dump_value(v: &Value) -> String {
    v.iter()
        .map(|t| match t {
            Term::Str(s) => format!("\"{}\"", s.replace('"', "\\\"")),
            Term::List(l) => format!("[ {} ]", l.join(", ")),
            Term::Ref(r, None) => format!("@{r}"),
            Term::Ref(r, Some(f)) => format!("var({r}, {})", dump_value(&vec![(**f).clone()])),
            other => rasi::value_to_string(&vec![other.clone()]),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Highlight {
    pub bold: bool,
    pub underline: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub color: Option<Rgba>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dist {
    pub value: f32,
    pub unit: Unit,
}

/// Context needed to turn a distance into logical pixels.
#[derive(Debug, Clone, Copy)]
pub struct DistCtx {
    pub em: f32,
    pub percent_base: f32,
}

impl Dist {
    pub const ZERO: Dist = Dist { value: 0.0, unit: Unit::Px };

    fn from_term(t: &Term) -> Option<Dist> {
        match t {
            Term::Distance(v, u) => Some(Dist { value: *v, unit: *u }),
            Term::Number(v) => Some(Dist { value: *v, unit: Unit::Px }),
            _ => None,
        }
    }

    pub fn resolve(&self, ctx: DistCtx) -> f32 {
        match self.unit {
            Unit::Px => self.value,
            Unit::Em => self.value * ctx.em,
            Unit::Ch => self.value * ctx.em * 0.5,
            Unit::Percent => self.value / 100.0 * ctx.percent_base,
            Unit::Mm => self.value * 96.0 / 25.4,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sides<T> {
    pub top: T,
    pub right: T,
    pub bottom: T,
    pub left: T,
}

impl<T: Copy> Sides<T> {
    pub fn all(v: T) -> Self {
        Sides { top: v, right: v, bottom: v, left: v }
    }
    pub fn map<U>(self, f: impl Fn(T) -> U) -> Sides<U> {
        Sides { top: f(self.top), right: f(self.right), bottom: f(self.bottom), left: f(self.left) }
    }
}

impl Sides<f32> {
    pub fn h(&self) -> f32 {
        self.left + self.right
    }
    pub fn v(&self) -> f32 {
        self.top + self.bottom
    }
}

/// Load a theme by name or path. `None` means the built-in default theme.
pub fn load(name: Option<&str>) -> Result<Theme, String> {
    let Some(name) = name else { return Ok(Theme::default_theme()) };
    if name == "default" || name == "crab" {
        return Ok(Theme::default_theme());
    }
    if name == "/dev/null" {
        return Ok(Theme::default());
    }
    let path = rasi::resolve_theme_path(name, None).ok_or_else(|| format!("theme '{name}' not found"))?;
    let doc = rasi::parse_file(&path).map_err(|e| e.to_string())?;
    let mut t = Theme::default();
    if let Some(inner) = &doc.theme {
        // A theme file may itself start with @theme.
        t = load(Some(inner))?;
    }
    t.add_document(&doc);
    Ok(t)
}

/// List theme files found in the theme directories.
pub fn list_themes() -> Vec<(String, std::path::PathBuf)> {
    let mut out: Vec<(String, std::path::PathBuf)> = vec![("crab (built-in)".into(), "".into())];
    for dir in rasi::theme_dirs() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|e| e.to_str()) == Some("rasi")
                    && p.file_name().map(|n| n != "config.rasi").unwrap_or(true)
                {
                    let name = p.file_stem().unwrap().to_string_lossy().to_string();
                    if !out.iter().any(|(n, _)| *n == name) {
                        out.push((name, p));
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_semantics() {
        let mut t = Theme::default();
        t.parse_into(
            r#"
            * { fg: #ffffff; sel: #ff0000; text-color: @fg; background-color: transparent; }
            element selected.normal { background-color: @sel; text-color: #000000; }
            element alternate.normal { background-color: #111111; }
            element-text { background-color: inherit; }
            listview { lines: 7; padding: 1px 2px; }
            inputbar { text-color: #00ff00; }
            "#,
        )
        .unwrap();
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        assert_eq!(t.color("element", Some("selected.normal"), "background-color"), Some(red));
        // element-text inherits text color from the selected element, not from *
        assert_eq!(t.color("element-text", Some("selected.normal"), "text-color"), Some(Rgba::rgb(0, 0, 0)));
        assert_eq!(t.color("element-text", Some("normal.normal"), "text-color"), Some(Rgba::rgb(255, 255, 255)));
        assert_eq!(t.color("element-text", Some("selected.normal"), "background-color"), Some(Rgba::TRANSPARENT));
        // alternate falls back to its own then normal
        assert_eq!(t.color("element", Some("alternate.normal"), "background-color"), Some(Rgba::rgb(17, 17, 17)));
        assert_eq!(t.number("listview", None, "lines"), Some(7.0));
        let p = t.sides("listview", None, "padding");
        assert_eq!(p.left.value, 2.0);
        assert_eq!(p.top.value, 1.0);
        assert_eq!(t.color("prompt", None, "text-color"), Some(Rgba::rgb(0, 255, 0)));
    }

    #[test]
    fn default_theme_parses() {
        let t = Theme::default_theme();
        assert!(t.color("window", None, "background-color").is_some());
    }
}
