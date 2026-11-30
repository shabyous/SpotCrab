//! Font loading (through fontconfig, so startup stays fast even with
//! thousands of installed fonts) and text shaping/drawing via cosmic-text.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use cosmic_text::{
    fontdb, Attrs, Buffer, Color, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, PhysicalGlyph,
    Renderer, Shaping, Style, SwashCache, SwashContent, TextDecoration, UnderlineStyle, Weight, Wrap,
};
use fontconfig::{Fontconfig, Pattern, UnicodeCoverage};
use resvg::tiny_skia::{PixmapMut, Rect};

use crate::markup::Style as MStyle;
use crate::rasi::Rgba;

#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    pub family: String,
    pub size_pt: f32,
    pub weight: u16,
    pub italic: bool,
}

/// Parse a Pango style font description: `"JetBrains Mono Bold Italic 12"`.
pub fn parse_font(desc: &str) -> FontSpec {
    let mut words: Vec<&str> = desc.split_whitespace().collect();
    let mut size_pt = 12.0;
    if let Some(last) = words.last() {
        let l = last.trim_end_matches("px");
        if let Ok(n) = l.parse::<f32>() {
            size_pt = if last.ends_with("px") { n * 72.0 / 96.0 } else { n };
            words.pop();
        }
    }
    let mut weight = 400;
    let mut italic = false;
    loop {
        let Some(last) = words.last() else { break };
        let w = last.trim_end_matches(',').to_ascii_lowercase();
        let consumed = match w.as_str() {
            "bold" => {
                weight = 700;
                true
            }
            "semibold" | "demibold" => {
                weight = 600;
                true
            }
            "medium" => {
                weight = 500;
                true
            }
            "light" => {
                weight = 300;
                true
            }
            "thin" => {
                weight = 100;
                true
            }
            "heavy" | "black" | "extrabold" | "ultrabold" => {
                weight = 800;
                true
            }
            "italic" | "oblique" => {
                italic = true;
                true
            }
            "regular" | "normal" | "book" => true,
            _ => false,
        };
        if !consumed {
            break;
        }
        words.pop();
    }
    let family = words.join(" ").trim_end_matches(',').to_string();
    FontSpec { family: if family.is_empty() { "sans-serif".into() } else { family }, size_pt, weight, italic }
}

impl FontSpec {
    pub fn size_px(&self) -> f32 {
        self.size_pt * 96.0 / 72.0
    }
}

pub struct Text {
    pub fs: FontSystem,
    cache: SwashCache,
    fc: Option<Fontconfig>,
    loaded_files: HashSet<String>,
    /// requested family (lowercase) -> family name present in the db
    resolved: HashMap<String, String>,
    mono: Option<String>,
}

fn locale() -> String {
    let raw = std::env::var("LC_ALL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("LANG").ok())
        .unwrap_or_else(|| "en_US".into());
    let base = raw.split(['.', '@']).next().unwrap_or("en_US");
    if base == "C" || base == "POSIX" || base.is_empty() {
        "en-US".into()
    } else {
        base.replace('_', "-")
    }
}

impl Text {
    pub fn new() -> Text {
        let db = fontdb::Database::new();
        let fs = FontSystem::new_with_locale_and_db(locale(), db);
        let mut t = Text {
            fs,
            cache: SwashCache::new(),
            fc: Fontconfig::new(),
            loaded_files: HashSet::new(),
            resolved: HashMap::new(),
            mono: None,
        };
        // Generic fallbacks so that any script/emoji has a chance to render.
        for fam in ["sans-serif", "emoji"] {
            t.load_family(fam, 400, false, 8);
        }
        if t.fs.db().is_empty() {
            // No fontconfig? Fall back to scanning the system (slow but works).
            t.fs.db_mut().load_system_fonts();
        }
        t
    }

    fn load_file(&mut self, path: &str) -> bool {
        if !self.loaded_files.insert(path.to_string()) {
            return true;
        }
        self.fs.db_mut().load_font_file(path).is_ok()
    }

    /// Ask fontconfig for the best fonts for `family` and load them.
    /// Returns the db family name of the best match.
    fn load_family(&mut self, family: &str, weight: u16, italic: bool, n: usize) -> Option<String> {
        let fc = self.fc.as_ref()?;
        let fam_c = std::ffi::CString::new(family).ok()?;
        let mut files: Vec<(String, i32)> = Vec::new();
        {
            let mut pat = Pattern::new(fc).ok()?;
            pat.add_string(fontconfig::FC_FAMILY, &fam_c).ok()?;
            // fontconfig weights: 80 regular, 200 bold; slant 100 = italic
            let fcw = match weight {
                0..=150 => 0,
                151..=250 => 40,
                251..=350 => 50,
                351..=450 => 80,
                451..=550 => 100,
                551..=650 => 180,
                651..=750 => 200,
                _ => 205,
            };
            pat.add_integer(fontconfig::FC_WEIGHT, fcw).ok()?;
            if italic {
                pat.add_integer(fontconfig::FC_SLANT, 100).ok()?;
            }
            // NOTE: in fontconfig-rs 0.11 `NoTrim` is the variant that maps to FcTrue (trim).
            let set = pat.sort_fonts(UnicodeCoverage::NoTrim).ok()?;
            for p in set.iter().take(n) {
                if let Ok(f) = p.filename() {
                    files.push((f.to_string(), p.face_index().unwrap_or(0)));
                }
            }
        }
        let first = files.first().cloned();
        for (f, _) in &files {
            self.load_file(f);
        }
        let (path, index) = first?;
        // Find the family name fontdb assigned to that face.
        let db = self.fs.db();
        for face in db.faces() {
            if let fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) = &face.source {
                if p.to_string_lossy() == path && face.index as i32 == index {
                    return face.families.first().map(|(n, _)| n.clone());
                }
            }
        }
        None
    }

    /// Make sure a family (and its bold/italic variants) is available and
    /// return the name to use in `Attrs`.
    pub fn family(&mut self, family: &str) -> String {
        let key = family.to_lowercase();
        if let Some(r) = self.resolved.get(&key) {
            return r.clone();
        }
        let name = self.load_family(family, 400, false, 10).unwrap_or_else(|| family.to_string());
        self.load_family(family, 700, false, 1);
        self.load_family(family, 400, true, 1);
        self.load_family(family, 700, true, 1);
        self.load_family(family, 300, false, 1);
        self.resolved.insert(key, name.clone());
        name
    }

    pub fn monospace(&mut self) -> String {
        if let Some(m) = &self.mono {
            return m.clone();
        }
        let m = self.family("monospace");
        self.mono = Some(m.clone());
        m
    }

    /// Shape text. `spans` style byte ranges of `text`.
    #[allow(clippy::too_many_arguments)]
    pub fn shape(
        &mut self,
        text: &str,
        spans: &[(Range<usize>, MStyle)],
        font: &FontSpec,
        size_px: f32,
        max_width: Option<f32>,
        ellipsize: bool,
    ) -> Buffer {
        let family = self.family(&font.family);
        let mono = if spans.iter().any(|(_, s)| s.monospace) { Some(self.monospace()) } else { None };
        let line_h = (size_px * 1.25).ceil();
        let mut buf = Buffer::new(&mut self.fs, Metrics::new(size_px, line_h));
        buf.set_wrap(Wrap::None);
        if ellipsize {
            buf.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
        }
        buf.set_size(max_width, None);
        let base = Attrs::new().family(Family::Name(&family)).weight(Weight(font.weight)).style(if font.italic {
            Style::Italic
        } else {
            Style::Normal
        });
        if spans.is_empty() {
            buf.set_text(text, &base, Shaping::Advanced, None);
        } else {
            // Every piece gets an explicit span (metadata 1) so that cosmic-text's
            // ASCII fast path cannot shape a whole word with the first span's font.
            let plain = base.clone().metadata(1);
            let mut pieces: Vec<(&str, Attrs)> = Vec::new();
            let mut pos = 0;
            for (r, st) in spans {
                if r.start > pos {
                    pieces.push((&text[pos..r.start], plain.clone()));
                }
                let mut a = plain.clone();
                if let Some(w) = st.weight {
                    a = a.weight(Weight(w));
                }
                if st.italic {
                    a = a.style(Style::Italic);
                }
                if st.monospace {
                    if let Some(m) = &mono {
                        a = a.family(Family::Name(m));
                    }
                }
                if let Some(c) = st.color {
                    let c = match st.alpha {
                        Some(al) => c.with_alpha(c.a * al),
                        None => c,
                    };
                    a = a.color(to_ct(c));
                }
                if let Some(scale) = st.scale {
                    a = a.metrics(Metrics::new(size_px * scale, line_h));
                }
                if st.underline || st.strike {
                    let mut d = TextDecoration::new();
                    if st.underline {
                        d.underline = UnderlineStyle::Single;
                    }
                    d.strikethrough = st.strike;
                    a.text_decoration = d;
                }
                pieces.push((&text[r.start.min(text.len())..r.end.min(text.len())], a));
                pos = r.end;
            }
            if pos < text.len() {
                pieces.push((&text[pos..], plain.clone()));
            }
            buf.set_rich_text(pieces, &base, Shaping::Advanced, None);
        }
        buf.shape_until_scroll(&mut self.fs, false);
        buf
    }

    /// (width, height) of a shaped buffer.
    pub fn measure(buf: &Buffer) -> (f32, f32) {
        let mut w: f32 = 0.0;
        let mut h: f32 = 0.0;
        for run in buf.layout_runs() {
            w = w.max(run.line_w);
            h = h.max(run.line_top + run.line_height);
        }
        if h == 0.0 {
            h = buf.metrics().line_height;
        }
        (w, h)
    }

    /// x offset of a byte index in a single line buffer (for the cursor).
    pub fn cursor_x(buf: &Buffer, byte: usize) -> f32 {
        let mut x = 0.0;
        for run in buf.layout_runs() {
            for g in run.glyphs {
                if g.start >= byte {
                    return g.x;
                }
                x = g.x + g.w;
            }
        }
        x
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, pix: &mut PixmapMut, buf: &Buffer, x: f32, y: f32, color: Rgba, clip: Rect, opacity: f32) {
        let default = to_ct(color);
        let mut r = Blitter {
            pix,
            cache: &mut self.cache,
            fs: &mut self.fs,
            ox: x.round() as i32,
            oy: y.round() as i32,
            clip,
            opacity,
        };
        for run in buf.layout_runs() {
            for glyph in run.glyphs {
                let pg = glyph.physical((0., run.line_y), 1.0);
                let c = glyph.color_opt.unwrap_or(default);
                r.glyph(pg, c);
            }
            cosmic_text::render_decoration(&mut r, &run, default);
        }
    }
}

fn to_ct(c: Rgba) -> Color {
    let [r, g, b, a] = c.to_u8();
    Color::rgba(r, g, b, a)
}

struct Blitter<'a, 'b> {
    pix: &'a mut PixmapMut<'b>,
    cache: &'a mut SwashCache,
    fs: &'a mut FontSystem,
    ox: i32,
    oy: i32,
    clip: Rect,
    opacity: f32,
}

/// Blend a straight-alpha color into a premultiplied RGBA pixmap.
#[inline]
#[allow(clippy::too_many_arguments)]
fn blend(pix: &mut PixmapMut, clip: &Rect, opacity: f32, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
    if a == 0 {
        return;
    }
    let (fx, fy) = (x as f32, y as f32);
    if fx < clip.left() || fx >= clip.right() || fy < clip.top() || fy >= clip.bottom() {
        return;
    }
    let w = pix.width() as i32;
    let h = pix.height() as i32;
    if x < 0 || y < 0 || x >= w || y >= h {
        return;
    }
    let a = (a as f32 * opacity) as u32;
    let idx = ((y * w + x) * 4) as usize;
    let data = pix.data_mut();
    let inv = 255 - a;
    let sr = r as u32 * a / 255;
    let sg = g as u32 * a / 255;
    let sb = b as u32 * a / 255;
    data[idx] = (sr + data[idx] as u32 * inv / 255) as u8;
    data[idx + 1] = (sg + data[idx + 1] as u32 * inv / 255) as u8;
    data[idx + 2] = (sb + data[idx + 2] as u32 * inv / 255) as u8;
    data[idx + 3] = (a + data[idx + 3] as u32 * inv / 255) as u8;
}

impl Renderer for Blitter<'_, '_> {
    fn rectangle(&mut self, x: i32, y: i32, w: u32, h: u32, color: Color) {
        let (r, g, b, a) = (color.r(), color.g(), color.b(), color.a());
        for yy in y..y + h as i32 {
            for xx in x..x + w as i32 {
                blend(self.pix, &self.clip, self.opacity, self.ox + xx, self.oy + yy, r, g, b, a);
            }
        }
    }

    fn glyph(&mut self, g: PhysicalGlyph, color: Color) {
        let Some(img) = self.cache.get_image(self.fs, g.cache_key).as_ref() else { return };
        let (pw, ph) = (img.placement.width as i32, img.placement.height as i32);
        let bx = self.ox + g.x + img.placement.left;
        let by = self.oy + g.y - img.placement.top;
        let (r, gg, b, a) = (color.r(), color.g(), color.b(), color.a() as u32);
        for yy in 0..ph {
            for xx in 0..pw {
                match img.content {
                    SwashContent::Mask => {
                        let cov = img.data[(yy * pw + xx) as usize] as u32;
                        if cov > 0 {
                            blend(
                                self.pix,
                                &self.clip,
                                self.opacity,
                                bx + xx,
                                by + yy,
                                r,
                                gg,
                                b,
                                (cov * a / 255) as u8,
                            );
                        }
                    }
                    SwashContent::Color => {
                        let i = ((yy * pw + xx) * 4) as usize;
                        let d = &img.data;
                        let ca = (d[i + 3] as u32 * a / 255) as u8;
                        blend(self.pix, &self.clip, self.opacity, bx + xx, by + yy, d[i], d[i + 1], d[i + 2], ca);
                    }
                    SwashContent::SubpixelMask => {
                        let i = ((yy * pw + xx) * 4) as usize;
                        let d = &img.data;
                        let cov = (d[i] as u32 + d[i + 1] as u32 + d[i + 2] as u32) / 3;
                        if cov > 0 {
                            blend(
                                self.pix,
                                &self.clip,
                                self.opacity,
                                bx + xx,
                                by + yy,
                                r,
                                gg,
                                b,
                                (cov * a / 255) as u8,
                            );
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_descriptions() {
        let f = parse_font("JetBrainsMono Nerd Font Bold 11");
        assert_eq!(f.family, "JetBrainsMono Nerd Font");
        assert_eq!(f.weight, 700);
        assert_eq!(f.size_pt, 11.0);
        let f = parse_font("Iosevka 10.5");
        assert_eq!(f.family, "Iosevka");
        assert_eq!(f.size_pt, 10.5);
        assert_eq!(parse_font("monospace").family, "monospace");
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;

    /// Regression: a bold highlight on the start of a word must not make the whole word bold.
    #[test]
    fn mid_word_bold_only_affects_span() {
        let mut t = Text::new();
        if t.fs.db().is_empty() {
            return;
        }
        let font = parse_font("sans-serif 12");
        let st = MStyle { weight: Some(700), ..Default::default() };
        let b = t.shape("Files", &[(0..2, st)], &font, 16.0, None, false);
        let ids: Vec<_> = b.layout_runs().flat_map(|r| r.glyphs.iter().map(|g| g.font_id)).collect();
        let bold_face = t.fs.db().face(ids[0]).map(|f| f.weight.0).unwrap_or(400);
        if bold_face >= 600 {
            assert_ne!(ids[0], ids[2], "rest of the word used the bold face");
        }
    }
}
