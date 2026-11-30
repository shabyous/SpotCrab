//! Minimal Pango markup support (the subset rofi users actually use):
//! `<b> <i> <u> <s> <small> <big> <tt> <sub> <sup>` and `<span>` with
//! weight/style/size/foreground/background/alpha/underline/strikethrough.

use std::ops::Range;

use crate::rasi::{parse_color, Rgba};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Style {
    pub weight: Option<u16>,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<Rgba>,
    pub alpha: Option<f32>,
    pub scale: Option<f32>,
    pub monospace: bool,
}

impl Style {
    pub fn is_plain(&self) -> bool {
        *self == Style::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Styled {
    pub text: String,
    /// Non-overlapping, ordered byte ranges into `text` with a style.
    pub spans: Vec<(Range<usize>, Style)>,
}

impl Styled {
    pub fn plain(text: impl Into<String>) -> Styled {
        Styled { text: text.into(), spans: Vec::new() }
    }
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn decode_entity(ent: &str) -> Option<char> {
    match ent {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        e if e.starts_with("#x") || e.starts_with("#X") => {
            u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32)
        }
        e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
        _ => None,
    }
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s.trim();
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else { break };
        let key = rest[..eq].trim().to_ascii_lowercase();
        rest = rest[eq + 1..].trim_start();
        let (val, next) = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => {
                let body = &rest[1..];
                match body.find(q) {
                    Some(end) => (&body[..end], &body[end + 1..]),
                    None => (body, ""),
                }
            }
            _ => {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                (&rest[..end], &rest[end..])
            }
        };
        out.push((key, decode_entities(val)));
        rest = next.trim_start();
    }
    out
}

fn decode_entities(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find(';') {
            Some(j) if j <= 10 => match decode_entity(&after[..j]) {
                Some(c) => {
                    out.push(c);
                    rest = &after[j + 1..];
                }
                None => {
                    out.push('&');
                    rest = after;
                }
            },
            _ => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse_weight(v: &str) -> Option<u16> {
    Some(match v.to_ascii_lowercase().as_str() {
        "thin" => 100,
        "ultralight" | "extralight" => 200,
        "light" => 300,
        "semilight" | "book" => 350,
        "normal" | "regular" => 400,
        "medium" => 500,
        "semibold" | "demibold" => 600,
        "bold" => 700,
        "ultrabold" | "extrabold" => 800,
        "heavy" | "black" | "ultraheavy" => 900,
        n => n.parse::<u16>().ok()?,
    })
}

fn parse_size(v: &str, current: f32) -> Option<f32> {
    Some(match v.to_ascii_lowercase().as_str() {
        "xx-small" => 0.58,
        "x-small" => 0.69,
        "small" => 0.83,
        "medium" => 1.0,
        "large" => 1.2,
        "x-large" => 1.44,
        "xx-large" => 1.73,
        "smaller" => current * 0.83,
        "larger" => current * 1.2,
        n if n.ends_with('%') => n.trim_end_matches('%').parse::<f32>().ok()? / 100.0,
        // absolute sizes in 1024ths of a point; assume a 12pt base font.
        n => n.parse::<f32>().ok()? / 1024.0 / 12.0,
    })
}

fn parse_alpha(v: &str) -> Option<f32> {
    if let Some(p) = v.strip_suffix('%') {
        return p.parse::<f32>().ok().map(|x| x / 100.0);
    }
    v.parse::<f32>().ok().map(|x| x / 65535.0)
}

/// Parse markup. Returns `None` if the markup is malformed (callers then
/// show the raw text, like rofi does).
pub fn parse(markup: &str) -> Option<Styled> {
    let mut text = String::with_capacity(markup.len());
    let mut spans: Vec<(Range<usize>, Style)> = Vec::new();
    let mut stack: Vec<(String, Style)> = Vec::new();
    let mut cur = Style::default();
    let mut run_start = 0usize;
    let mut i = 0usize;
    let bytes = markup.as_bytes();

    let flush = |text: &String, run_start: &mut usize, style: Style, spans: &mut Vec<(Range<usize>, Style)>| {
        if text.len() > *run_start && !style.is_plain() {
            spans.push((*run_start..text.len(), style));
        }
        *run_start = text.len();
    };

    while i < bytes.len() {
        let c = bytes[i];
        if c == b'<' {
            let end = markup[i..].find('>')? + i;
            let tag = &markup[i + 1..end];
            i = end + 1;
            flush(&text, &mut run_start, cur, &mut spans);
            if let Some(name) = tag.strip_prefix('/') {
                let name = name.trim().to_ascii_lowercase();
                let (open, prev) = stack.pop()?;
                if open != name {
                    return None;
                }
                cur = prev;
                continue;
            }
            let self_closing = tag.ends_with('/');
            let tag = tag.trim_end_matches('/');
            let (name, attrs) = match tag.find(char::is_whitespace) {
                Some(p) => (&tag[..p], &tag[p..]),
                None => (tag, ""),
            };
            let name = name.to_ascii_lowercase();
            let mut st = cur;
            let base_scale = cur.scale.unwrap_or(1.0);
            match name.as_str() {
                "b" => st.weight = Some(700),
                "i" => st.italic = true,
                "u" => st.underline = true,
                "s" => st.strike = true,
                "small" => st.scale = Some(base_scale * 0.83),
                "big" => st.scale = Some(base_scale * 1.2),
                "tt" => st.monospace = true,
                "sub" | "sup" => st.scale = Some(base_scale * 0.7),
                "span" => {
                    for (k, v) in parse_attrs(attrs) {
                        match k.as_str() {
                            "weight" | "font_weight" => st.weight = parse_weight(&v).or(st.weight),
                            "style" | "font_style" => st.italic = matches!(v.as_str(), "italic" | "oblique"),
                            "size" | "font_size" => st.scale = parse_size(&v, base_scale).or(st.scale),
                            "foreground" | "fgcolor" | "color" => st.color = parse_color(&v).or(st.color),
                            "alpha" | "fgalpha" => st.alpha = parse_alpha(&v).or(st.alpha),
                            "underline" => st.underline = v != "none",
                            "strikethrough" => st.strike = v == "true",
                            "font_family" | "face" => st.monospace = v.to_ascii_lowercase().contains("mono"),
                            _ => {}
                        }
                    }
                }
                "markup" => {}
                _ => return None,
            }
            if !self_closing {
                stack.push((name, cur));
                cur = st;
            }
            continue;
        }
        if c == b'&' {
            let rest = &markup[i + 1..];
            let semi = rest.find(';')?;
            let ch = decode_entity(&rest[..semi])?;
            text.push(ch);
            i += semi + 2;
            continue;
        }
        let ch = markup[i..].chars().next()?;
        text.push(ch);
        i += ch.len_utf8();
    }
    flush(&text, &mut run_start, cur, &mut spans);
    if !stack.is_empty() {
        return None;
    }
    // merge adjacent identical spans
    let mut merged: Vec<(Range<usize>, Style)> = Vec::new();
    for (r, s) in spans {
        if let Some((lr, ls)) = merged.last_mut() {
            if lr.end == r.start && *ls == s {
                lr.end = r.end;
                continue;
            }
        }
        merged.push((r, s));
    }
    Some(Styled { text, spans: merged })
}

/// Parse markup, falling back to the raw string on errors.
pub fn parse_or_plain(markup: &str) -> Styled {
    parse(markup).unwrap_or_else(|| Styled::plain(markup))
}

pub fn strip(markup: &str) -> String {
    parse_or_plain(markup).text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic() {
        let s = parse("Fire<b>fox</b> &amp; <span weight='light' size='small'><i>(Web)</i></span>").unwrap();
        assert_eq!(s.text, "Firefox & (Web)");
        assert_eq!(s.spans.len(), 2);
        assert_eq!(s.spans[0].0, 4..7);
        assert_eq!(s.spans[0].1.weight, Some(700));
        let st = s.spans[1].1;
        assert!(st.italic);
        assert_eq!(st.weight, Some(300));
        assert!((st.scale.unwrap() - 0.83).abs() < 1e-3);
    }

    #[test]
    fn malformed_is_none() {
        assert!(parse("<b>oops").is_none());
        assert!(parse("a < b").is_none());
        assert_eq!(parse_or_plain("a < b").text, "a < b");
    }
}
