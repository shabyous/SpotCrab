//! Layout and painting of the rofi widget tree into a pixmap.
//!
//! The tree is built from the theme (`children`, `orientation`, `expand`,
//! ...) so custom container widgets used by popular rofi themes work. All
//! layout happens in physical pixels (`scale` applied to every distance).

use std::ops::Range;

use resvg::tiny_skia::{FillRule, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Transform};

use crate::icons::Icons;
use crate::markup::{self, Style as MStyle};
use crate::rasi::Rgba;
use crate::text::{self, FontSpec, Text};
use crate::theme::{Dist, DistCtx, Sides, Theme};
use crate::ui::Ui;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    fn inset(&self, s: &Sides<f32>) -> R {
        R { x: self.x + s.left, y: self.y + s.top, w: (self.w - s.h()).max(0.0), h: (self.h - s.v()).max(0.0) }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Box { horizontal: bool },
    Listview,
    Prompt,
    Entry,
    Static(String),
    Textbox,
    ModeSwitcher,
    CaseIndicator,
    NumFiltered,
    NumRows,
    Icon(String),
}

#[derive(Debug, Clone)]
struct Node {
    name: String,
    kind: Kind,
    children: Vec<Node>,
    expand: bool,
    fixed_w: Option<Dist>,
    fixed_h: Option<Dist>,
    rect: R,
}

/// Rectangles for pointer hit testing (physical pixels).
#[derive(Debug, Clone, Default)]
pub struct Hits {
    pub elements: Vec<(usize, R)>,
    pub buttons: Vec<(usize, R)>,
    pub listview: Option<R>,
}

pub struct Renderer<'a> {
    pub theme: &'a Theme,
    pub text: &'a mut Text,
    pub icons: &'a mut Icons,
    pub ui: &'a mut Ui,
    pub scale: f32,
    pub base_font: FontSpec,
    /// Logical output size (for percentages).
    pub output: (f32, f32),
}

const BOX_WIDGETS: &[&str] = &["window", "mainbox", "inputbar", "message", "mode-switcher", "sidebar", "error-message"];

fn default_children(name: &str) -> Vec<String> {
    let v: &[&str] = match name {
        "window" => &["mainbox"],
        "mainbox" => &["inputbar", "message", "listview", "mode-switcher"],
        "inputbar" => &["prompt", "entry", "overlay", "case-indicator"],
        "message" => &["textbox"],
        "error-message" => &["textbox"],
        _ => &[],
    };
    v.iter().map(|s| s.to_string()).collect()
}

fn rrect_path(r: R, rad: f32) -> Option<Path> {
    if r.w <= 0.0 || r.h <= 0.0 {
        return None;
    }
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    if rad < 0.5 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(r.x, r.y, r.w, r.h)?));
    }
    let k = 0.552_284_8 * rad;
    let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
    let mut pb = PathBuilder::new();
    pb.move_to(x0 + rad, y0);
    pb.line_to(x1 - rad, y0);
    pb.cubic_to(x1 - rad + k, y0, x1, y0 + rad - k, x1, y0 + rad);
    pb.line_to(x1, y1 - rad);
    pb.cubic_to(x1, y1 - rad + k, x1 - rad + k, y1, x1 - rad, y1);
    pb.line_to(x0 + rad, y1);
    pb.cubic_to(x0 + rad - k, y1, x0, y1 - rad + k, x0, y1 - rad);
    pb.line_to(x0, y0 + rad);
    pb.cubic_to(x0, y0 + rad - k, x0 + rad - k, y0, x0 + rad, y0);
    pb.close();
    pb.finish()
}

fn paint_of(c: Rgba) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(
        (c.r.clamp(0.0, 1.0) * 255.0) as u8,
        (c.g.clamp(0.0, 1.0) * 255.0) as u8,
        (c.b.clamp(0.0, 1.0) * 255.0) as u8,
        (c.a.clamp(0.0, 1.0) * 255.0) as u8,
    );
    p.anti_alias = true;
    p
}

struct BoxStyle {
    margin: Sides<f32>,
    padding: Sides<f32>,
    border: Sides<f32>,
    radius: f32,
    bg: Option<Rgba>,
    border_color: Option<Rgba>,
    /// Spacing between children laid out left to right (% of output width).
    spacing_h: f32,
    /// Spacing between children laid out top to bottom (% of output height).
    spacing_v: f32,
}

impl Renderer<'_> {
    /// Distance context; percentages are relative to the output width for
    /// horizontal distances and to the output height for vertical ones (like rofi).
    fn ctx(&self, vertical: bool) -> DistCtx {
        let base = if vertical { self.output.1 } else { self.output.0 };
        DistCtx { em: self.base_font.size_px() * self.scale, percent_base: base * self.scale }
    }

    fn px_dir(&self, d: Dist, vertical: bool) -> f32 {
        match d.unit {
            crate::rasi::Unit::Px | crate::rasi::Unit::Mm => d.resolve(self.ctx(vertical)) * self.scale,
            _ => d.resolve(self.ctx(vertical)),
        }
    }

    /// Horizontal distance (widths, left/right, radii, icon sizes).
    fn px(&self, d: Dist) -> f32 {
        self.px_dir(d, false)
    }

    /// Vertical distance (heights, top/bottom).
    fn px_v(&self, d: Dist) -> f32 {
        self.px_dir(d, true)
    }

    fn sides(&self, w: &str, st: Option<&str>, p: &str) -> Sides<f32> {
        let s = self.theme.sides(w, st, p);
        Sides { top: self.px_v(s.top), right: self.px(s.right), bottom: self.px_v(s.bottom), left: self.px(s.left) }
    }

    fn style(&self, w: &str, st: Option<&str>) -> BoxStyle {
        let radius = self.theme.dist(w, st, "border-radius").map(|d| self.px(d)).unwrap_or(0.0);
        BoxStyle {
            margin: self.sides(w, st, "margin"),
            padding: self.sides(w, st, "padding"),
            border: self.sides(w, st, "border"),
            radius,
            bg: self.theme.color(w, st, "background-color"),
            border_color: self.theme.color(w, st, "border-color"),
            spacing_h: self.theme.dist(w, st, "spacing").map(|d| self.px(d)).unwrap_or(0.0),
            spacing_v: self.theme.dist(w, st, "spacing").map(|d| self.px_v(d)).unwrap_or(0.0),
        }
    }

    fn font(&self, w: &str, st: Option<&str>) -> FontSpec {
        match self.theme.string(w, st, "font") {
            Some(f) => text::parse_font(&f),
            None => self.base_font.clone(),
        }
    }

    fn text_color(&self, w: &str, st: Option<&str>) -> Rgba {
        self.theme.color(w, st, "text-color").unwrap_or(Rgba::rgb(0xe8, 0xe4, 0xdf))
    }

    fn line_height(&mut self, font: &FontSpec) -> f32 {
        (font.size_px() * self.scale * 1.25).ceil()
    }

    // ---- tree construction ---------------------------------------------

    fn build(&self, name: &str, depth: u32) -> Option<Node> {
        if depth > 12 {
            return None;
        }
        if self.theme.bool(name, None, "enabled") == Some(false) {
            return None;
        }
        let kind = match name {
            "listview" => Kind::Listview,
            "prompt" => Kind::Prompt,
            "entry" => Kind::Entry,
            "textbox" => Kind::Textbox,
            "mode-switcher" | "sidebar" => Kind::ModeSwitcher,
            "case-indicator" => Kind::CaseIndicator,
            "num-filtered-rows" => Kind::NumFiltered,
            "num-rows" => Kind::NumRows,
            "overlay" => return None,
            n if n.starts_with("textbox") => Kind::Static(self.theme.string(n, None, "str").unwrap_or_default()),
            n if n.starts_with("icon") => Kind::Icon(
                self.theme
                    .string(n, None, "filename")
                    .or_else(|| self.theme.string(n, None, "str"))
                    .unwrap_or_default(),
            ),
            n if n.starts_with("button") => Kind::Static(self.theme.string(n, None, "str").unwrap_or_default()),
            n => {
                let default_h = matches!(n, "inputbar");
                let horizontal = match self.theme.string(n, None, "orientation").as_deref() {
                    Some("horizontal") => true,
                    Some("vertical") => false,
                    _ => default_h,
                };
                Kind::Box { horizontal }
            }
        };
        let mut children = Vec::new();
        if let Kind::Box { .. } = kind {
            let names = self.theme.list(name, None, "children").unwrap_or_else(|| default_children(name));
            for c in names {
                if let Some(n) = self.build(&c, depth + 1) {
                    children.push(n);
                }
            }
        }
        let default_expand = match &kind {
            Kind::Entry | Kind::Listview => true,
            Kind::Box { .. } => !BOX_WIDGETS.contains(&name) || name == "mainbox",
            _ => false,
        };
        Some(Node {
            name: name.to_string(),
            kind,
            children,
            expand: self.theme.bool(name, None, "expand").unwrap_or(default_expand),
            fixed_w: self.theme.dist(name, None, "width"),
            fixed_h: self.theme.dist(name, None, "height"),
            rect: R { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
        })
    }

    // ---- measurement ----------------------------------------------------

    fn text_of(&self, n: &Node) -> Option<String> {
        Some(match &n.kind {
            Kind::Prompt => self.ui.prompt(),
            Kind::Static(s) => s.clone(),
            Kind::CaseIndicator => self.ui.case_indicator().to_string(),
            Kind::NumFiltered => self.ui.filtered.len().to_string(),
            Kind::NumRows => self.ui.entries().len().to_string(),
            _ => return None,
        })
    }

    fn visible(&self, n: &Node) -> bool {
        match &n.kind {
            Kind::Box { .. } if n.name == "message" => self.ui.message().is_some(),
            Kind::ModeSwitcher => self.ui.modes.len() > 1,
            Kind::Listview => self.listview_lines() > 0,
            Kind::Prompt => !self.ui.prompt().is_empty(),
            Kind::Static(s) => !s.is_empty() || n.fixed_w.is_some(),
            _ => true,
        }
    }

    fn listview_lines(&self) -> usize {
        self.theme.number("listview", None, "lines").map(|n| n.max(0.0) as usize).unwrap_or(15)
    }

    fn listview_columns(&self) -> usize {
        self.theme.number("listview", None, "columns").map(|n| n.max(1.0) as usize).unwrap_or(1)
    }

    /// Natural (outer) width of a node in a horizontal box.
    fn natural_w(&mut self, n: &Node) -> f32 {
        let st = self.style(&n.name, None);
        let chrome = st.margin.h() + st.border.h() + st.padding.h();
        if let Some(w) = n.fixed_w {
            return self.px(w) + st.margin.h();
        }
        let inner = match &n.kind {
            Kind::Icon(_) => self
                .theme
                .dist(&n.name, None, "size")
                .map(|d| self.px(d))
                .unwrap_or(self.base_font.size_px() * self.scale),
            Kind::Box { horizontal } => {
                let kids: Vec<Node> = n.children.iter().filter(|c| self.visible(c)).cloned().collect();
                let ws: Vec<f32> = kids.iter().map(|c| self.natural_w(c)).collect();
                if *horizontal {
                    ws.iter().sum::<f32>() + st.spacing_h * (ws.len().saturating_sub(1)) as f32
                } else {
                    ws.iter().cloned().fold(0.0, f32::max)
                }
            }
            Kind::Entry => {
                let font = self.font(&n.name, None);
                let t = if self.ui.input.is_empty() {
                    self.theme.string("entry", None, "placeholder").unwrap_or_default()
                } else {
                    self.ui.input.clone()
                };
                let b = self.text.shape(&t, &[], &font, font.size_px() * self.scale, None, false);
                Text::measure(&b).0
            }
            _ => match self.text_of(n) {
                Some(t) => {
                    let font = self.font(&n.name, None);
                    let b = self.text.shape(&t, &[], &font, font.size_px() * self.scale, None, false);
                    Text::measure(&b).0
                }
                None => 0.0,
            },
        };
        inner.ceil() + chrome
    }

    /// Height of the element rows.
    fn element_height(&mut self, show_icons: bool) -> (f32, f32, f32) {
        let st = self.style("element", Some("normal.normal"));
        let font = self.font("element-text", Some("normal.normal"));
        let lh = self.line_height(&font);
        let text_pad = self.sides("element-text", Some("normal.normal"), "padding");
        let text_h = lh + text_pad.v();
        let icon = if show_icons {
            self.theme
                .dist("element-icon", Some("normal.normal"), "size")
                .map(|d| self.px(d))
                .unwrap_or(font.size_px() * self.scale * 1.25)
        } else {
            0.0
        };
        let vertical = self.theme.string("element", None, "orientation").as_deref() == Some("vertical");
        let content =
            if vertical { icon + if icon > 0.0 { st.spacing_v } else { 0.0 } + text_h } else { icon.max(text_h) };
        (content + st.padding.v() + st.border.v(), icon, text_h)
    }

    /// Lay out a node at (x, y) with width w. Returns the outer height.
    fn layout(&mut self, n: &mut Node, x: f32, y: f32, w: f32, h_avail: Option<f32>) -> f32 {
        let st = self.style(&n.name, None);
        let w = match n.fixed_w {
            Some(fw) if !matches!(n.kind, Kind::Box { .. }) || n.name != "window" => {
                self.px(fw).min(w.max(0.0)) + st.margin.h()
            }
            _ => w,
        };
        let outer = R { x, y, w, h: 0.0 };
        let border_box = R { x: x + st.margin.left, y: y + st.margin.top, w: (w - st.margin.h()).max(0.0), h: 0.0 };
        let inner_x = border_box.x + st.border.left + st.padding.left;
        let inner_y = border_box.y + st.border.top + st.padding.top;
        let inner_w = (border_box.w - st.border.h() - st.padding.h()).max(0.0);
        let chrome_v = st.margin.v() + st.border.v() + st.padding.v();
        let fixed_h = n.fixed_h.map(|d| self.px_v(d));

        let content_h = match n.kind.clone() {
            Kind::Box { horizontal: false } => {
                let mut kids: Vec<usize> = (0..n.children.len()).filter(|&i| self.visible(&n.children[i])).collect();
                if kids.is_empty() {
                    kids.clear();
                }
                let mut heights = Vec::new();
                for &i in &kids {
                    let mut c = n.children[i].clone();
                    heights.push(self.layout(&mut c, inner_x, 0.0, inner_w, None));
                    n.children[i] = c;
                }
                let spacing_total = st.spacing_v * kids.len().saturating_sub(1) as f32;
                let natural: f32 = heights.iter().sum::<f32>() + spacing_total;
                let target = fixed_h.or(h_avail).map(|h| (h - chrome_v).max(0.0));
                let expanders: Vec<usize> =
                    kids.iter().enumerate().filter(|(_, &i)| n.children[i].expand).map(|(k, _)| k).collect();
                let mut alloc = heights.clone();
                if let Some(t) = target {
                    if t > natural + 0.5 && !expanders.is_empty() {
                        // More room than needed: give it to the expanding children.
                        let share = (t - natural) / expanders.len() as f32;
                        for &k in &expanders {
                            alloc[k] += share;
                        }
                    } else if t + 0.5 < natural {
                        // Not enough room (fullscreen / window clamped to the output):
                        // shrink the expanding children, e.g. a listview shows fewer rows.
                        let deficit = natural - t;
                        let total: f32 = expanders.iter().map(|&k| alloc[k]).sum();
                        if total > 0.0 {
                            for &k in &expanders {
                                alloc[k] = (alloc[k] - deficit * alloc[k] / total).max(0.0);
                            }
                        }
                    }
                }
                let mut cy = inner_y;
                for (k, &i) in kids.iter().enumerate() {
                    let mut c = n.children[i].clone();
                    let real = self.layout(&mut c, inner_x, cy, inner_w, Some(alloc[k]));
                    n.children[i] = c;
                    cy += real + st.spacing_v;
                }
                if kids.is_empty() {
                    0.0
                } else {
                    (cy - st.spacing_v - inner_y).max(0.0)
                }
            }
            Kind::Box { horizontal: true } => {
                let kids: Vec<usize> = (0..n.children.len()).filter(|&i| self.visible(&n.children[i])).collect();
                let spacing_total = st.spacing_h * kids.len().saturating_sub(1) as f32;
                let mut widths = Vec::new();
                for &i in &kids {
                    let c = n.children[i].clone();
                    widths.push(if c.expand { None } else { Some(self.natural_w(&c)) });
                }
                let fixed: f32 = widths.iter().flatten().sum();
                let n_exp = widths.iter().filter(|w| w.is_none()).count();
                let rest = (inner_w - fixed - spacing_total).max(0.0);
                let share = if n_exp > 0 { rest / n_exp as f32 } else { 0.0 };
                let mut row_h: f32 = 0.0;
                let mut cx = inner_x;
                let mut placed = Vec::new();
                for (k, &i) in kids.iter().enumerate() {
                    let cw = widths[k].unwrap_or(share);
                    let mut c = n.children[i].clone();
                    let hh = self.layout(&mut c, cx, inner_y, cw, None);
                    row_h = row_h.max(hh);
                    n.children[i] = c;
                    placed.push((i, cx, cw));
                    cx += cw + st.spacing_h;
                }
                let target = fixed_h.or(h_avail).map(|h| (h - chrome_v).max(0.0));
                if let Some(t) = target {
                    row_h = row_h.max(t);
                }
                for (i, cx, cw) in placed {
                    let mut c = n.children[i].clone();
                    self.layout(&mut c, cx, inner_y, cw, Some(row_h));
                    n.children[i] = c;
                }
                row_h
            }
            Kind::Listview => {
                let show_icons = self.ui.show_icons();
                let (row_h, _, _) = self.element_height(show_icons);
                let lines = self.listview_lines();
                let cols = self.listview_columns();
                let fixed_height = self.theme.bool("listview", None, "fixed-height").unwrap_or(true);
                let n_rows = self.ui.filtered.len().div_ceil(cols);
                let mut shown = if fixed_height { lines } else { n_rows.min(lines) };
                let natural = if shown == 0 { 0.0 } else { shown as f32 * row_h + (shown - 1) as f32 * st.spacing_v };
                let target = fixed_h.or(h_avail).map(|h| (h - chrome_v).max(0.0));
                let mut h = natural;
                if let Some(t) = target {
                    // Rows that fit into the space we were given.
                    let fit = ((t + st.spacing_v) / (row_h + st.spacing_v)).floor().max(0.0) as usize;
                    if t > natural + 0.5 {
                        if fixed_height {
                            // Expanded listview (fullscreen themes): show more rows.
                            shown = fit.max(shown);
                        }
                        h = t;
                    } else if t + 0.5 < natural {
                        // Too little room: show as many rows as fit, like rofi.
                        shown = fit.max(1).min(shown.max(1));
                        h = t;
                    }
                }
                let page = shown.max(1) * cols;
                if self.ui.page_size != page || self.ui.lines != shown.max(1) {
                    self.ui.page_size = page;
                    self.ui.lines = shown.max(1);
                    self.ui.fix_scroll();
                }
                h
            }
            Kind::ModeSwitcher => {
                let font = self.font("button", Some("normal"));
                let bst = self.style("button", Some("normal"));
                self.line_height(&font) + bst.padding.v() + bst.border.v()
            }
            Kind::Textbox => {
                let msg = self.ui.message().unwrap_or_default();
                let font = self.font(&n.name, None);
                let styled = markup::parse_or_plain(&msg);
                let b = self.shape_wrapped(&styled.text, &styled.spans, &font, inner_w);
                Text::measure(&b).1
            }
            Kind::Icon(_) => self
                .theme
                .dist(&n.name, None, "size")
                .map(|d| self.px(d))
                .unwrap_or(self.base_font.size_px() * self.scale),
            _ => {
                let font = self.font(&n.name, None);
                self.line_height(&font)
            }
        };
        let mut h = content_h + chrome_v;
        if let Some(fh) = fixed_h {
            h = fh + st.margin.v();
        }
        if let Some(a) = h_avail {
            h = h.max(a);
        }
        n.rect = R { h, ..outer };
        h
    }

    fn shape_wrapped(
        &mut self,
        t: &str,
        spans: &[(Range<usize>, MStyle)],
        font: &FontSpec,
        width: f32,
    ) -> cosmic_text::Buffer {
        let mut b = self.text.shape(t, spans, font, font.size_px() * self.scale, Some(width.max(1.0)), false);
        b.set_wrap(cosmic_text::Wrap::WordOrGlyph);
        b.shape_until_scroll(&mut self.text.fs, false);
        b
    }

    // ---- painting --------------------------------------------------------

    fn paint_box(&self, pix: &mut Pixmap, r: R, st: &BoxStyle, mask: Option<&Mask>) {
        let bb = r.inset(&st.margin);
        if let Some(bg) = st.bg {
            if bg.a > 0.0 {
                if let Some(p) = rrect_path(bb, st.radius) {
                    pix.fill_path(&p, &paint_of(bg), FillRule::Winding, Transform::identity(), mask);
                }
            }
        }
        let b = st.border;
        if b.top > 0.0 || b.left > 0.0 || b.right > 0.0 || b.bottom > 0.0 {
            let color = st.border_color.unwrap_or(Rgba::rgb(0x80, 0x80, 0x80));
            if color.a <= 0.0 {
                return;
            }
            let inner = bb.inset(&b);
            let inner_rad = (st.radius - b.top.max(b.left).max(b.right).max(b.bottom)).max(0.0);
            let mut pb = PathBuilder::new();
            if let Some(o) = rrect_path(bb, st.radius) {
                pb.push_path(&o);
            }
            if let Some(i) = rrect_path(inner, inner_rad) {
                pb.push_path(&i);
            }
            if let Some(p) = pb.finish() {
                pix.fill_path(&p, &paint_of(color), FillRule::EvenOdd, Transform::identity(), mask);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_in(
        &mut self,
        pix: &mut Pixmap,
        r: R,
        t: &str,
        spans: &[(Range<usize>, MStyle)],
        font: &FontSpec,
        color: Rgba,
        halign: f32,
        valign: f32,
    ) -> f32 {
        if r.w <= 0.0 || r.h <= 0.0 {
            return 0.0;
        }
        let buf = self.text.shape(t, spans, font, font.size_px() * self.scale, Some(r.w), true);
        let (tw, th) = Text::measure(&buf);
        let x = r.x + ((r.w - tw) * halign).max(0.0);
        let y = r.y + ((r.h - th) * valign).max(0.0);
        let clip = Rect::from_xywh(r.x, r.y, r.w, r.h).unwrap_or(Rect::from_xywh(0.0, 0.0, 1.0, 1.0).unwrap());
        self.text.draw(&mut pix.as_mut(), &buf, x, y, color, clip, 1.0);
        tw
    }

    fn paint_node(&mut self, pix: &mut Pixmap, n: &Node, hits: &mut Hits, mask: Option<&Mask>) {
        if !self.visible(n) {
            return;
        }
        let st = self.style(&n.name, None);
        if !matches!(n.kind, Kind::ModeSwitcher) || st.bg.is_some() {
            self.paint_box(pix, n.rect, &st, mask);
        }
        let content = n.rect.inset(&st.margin).inset(&st.border).inset(&st.padding);
        let halign = self.theme.number(&n.name, None, "horizontal-align").unwrap_or(0.0);
        let valign = self.theme.number(&n.name, None, "vertical-align").unwrap_or(0.5);
        match &n.kind {
            Kind::Box { .. } => {
                for c in &n.children {
                    self.paint_node(pix, c, hits, mask);
                }
            }
            Kind::Listview => self.paint_listview(pix, content, hits, mask),
            Kind::ModeSwitcher => self.paint_modes(pix, content, &st, hits, mask),
            Kind::Entry => self.paint_entry(pix, content, &n.name),
            Kind::Textbox => {
                let msg = self.ui.message().unwrap_or_default();
                let font = self.font(&n.name, None);
                let styled = markup::parse_or_plain(&msg);
                let mut color = self.text_color(&n.name, None);
                if self.ui.error.is_some() {
                    color = self.theme.color("error-message", None, "text-color").unwrap_or(color);
                }
                let buf = self.shape_wrapped(&styled.text, &styled.spans, &font, content.w);
                let clip = Rect::from_xywh(content.x, content.y, content.w.max(1.0), content.h.max(1.0)).unwrap();
                self.text.draw(&mut pix.as_mut(), &buf, content.x, content.y, color, clip, 1.0);
            }
            Kind::Icon(name) => {
                let size = content.w.min(content.h).max(1.0) as u32;
                if let Some(img) = self.icons.get(name, size) {
                    let x = content.x + (content.w - size as f32) / 2.0;
                    let y = content.y + (content.h - size as f32) / 2.0;
                    pix.draw_pixmap(
                        x.round() as i32,
                        y.round() as i32,
                        img.as_ref().as_ref(),
                        &PixmapPaint::default(),
                        Transform::identity(),
                        mask,
                    );
                }
            }
            _ => {
                if let Some(t) = self.text_of(n) {
                    let font = self.font(&n.name, None);
                    let color = self.text_color(&n.name, None);
                    self.draw_text_in(pix, content, &t, &[], &font, color, halign, valign);
                }
            }
        }
    }

    fn paint_entry(&mut self, pix: &mut Pixmap, r: R, name: &str) {
        let font = self.font(name, None);
        let color = self.text_color(name, None);
        let lh = self.line_height(&font);
        let y = r.y + ((r.h - lh) * 0.5).max(0.0);
        let clip = Rect::from_xywh(r.x, r.y, r.w.max(1.0), r.h.max(1.0)).unwrap();
        if self.ui.input.is_empty() {
            if let Some(ph) = self.theme.string(name, None, "placeholder") {
                let pc = self.theme.color(name, None, "placeholder-color").unwrap_or(color.with_alpha(color.a * 0.5));
                let buf = self.text.shape(&ph, &[], &font, font.size_px() * self.scale, Some(r.w), true);
                self.text.draw(&mut pix.as_mut(), &buf, r.x, y, pc, clip, 1.0);
            }
            self.paint_cursor(pix, r.x, y, lh, name, color);
            return;
        }
        let shown: String =
            if self.ui.password { "•".repeat(self.ui.input.chars().count()) } else { self.ui.input.clone() };
        let cursor_byte = if self.ui.password {
            self.ui.input[..self.ui.cursor].chars().count() * '•'.len_utf8()
        } else {
            self.ui.cursor
        };
        let buf = self.text.shape(&shown, &[], &font, font.size_px() * self.scale, None, false);
        let cx = if cursor_byte >= shown.len() { Text::measure(&buf).0 } else { Text::cursor_x(&buf, cursor_byte) };
        let cursor_w = 2.0 * self.scale;
        let shift = (cx + cursor_w - r.w).max(0.0);
        self.text.draw(&mut pix.as_mut(), &buf, r.x - shift, y, color, clip, 1.0);
        self.paint_cursor(pix, r.x - shift + cx, y, lh, name, color);
    }

    fn paint_cursor(&mut self, pix: &mut Pixmap, x: f32, y: f32, lh: f32, name: &str, color: Rgba) {
        let cc = self.theme.color(name, None, "cursor-color").unwrap_or(color);
        let cw = self.theme.dist(name, None, "cursor-width").map(|d| self.px(d)).unwrap_or(2.0 * self.scale);
        if let Some(rect) = Rect::from_xywh(x.round(), y + lh * 0.15, cw.max(1.0), lh * 0.7) {
            pix.fill_rect(rect, &paint_of(cc), Transform::identity(), None);
        }
    }

    fn paint_modes(&mut self, pix: &mut Pixmap, r: R, st: &BoxStyle, hits: &mut Hits, mask: Option<&Mask>) {
        let labels = self.ui.mode_labels();
        let n = labels.len();
        if n == 0 {
            return;
        }
        let bw = ((r.w - st.spacing_h * (n - 1) as f32) / n as f32).max(0.0);
        for (i, label) in labels.iter().enumerate() {
            let state = if i == self.ui.current { "selected" } else { "normal" };
            let bst = self.style("button", Some(state));
            let br = R { x: r.x + i as f32 * (bw + st.spacing_h), y: r.y, w: bw, h: r.h };
            self.paint_box(pix, br, &bst, mask);
            let inner = br.inset(&bst.margin).inset(&bst.border).inset(&bst.padding);
            let font = self.font("button", Some(state));
            let color = self.text_color("button", Some(state));
            let ha = self.theme.number("button", Some(state), "horizontal-align").unwrap_or(0.5);
            self.draw_text_in(pix, inner, label, &[], &font, color, ha, 0.5);
            hits.buttons.push((i, br));
        }
    }

    fn paint_listview(&mut self, pix: &mut Pixmap, r: R, hits: &mut Hits, mask: Option<&Mask>) {
        hits.listview = Some(r);
        let lst = self.style("listview", None);
        let show_icons = self.ui.show_icons();
        let (row_h, icon_size, _text_h) = self.element_height(show_icons);
        let cols = self.listview_columns();
        let lines = self.ui.lines.max(1);
        let scrollbar = self.theme.bool("listview", None, "scrollbar").unwrap_or(false);
        let sb_w = if scrollbar {
            self.theme.dist("scrollbar", None, "handle-width").map(|d| self.px(d)).unwrap_or(8.0 * self.scale)
        } else {
            0.0
        };
        let sb_gap = if scrollbar { lst.spacing_h.max(4.0 * self.scale) } else { 0.0 };
        let area_w = (r.w - sb_w - sb_gap).max(0.0);
        let col_w = ((area_w - lst.spacing_h * (cols - 1) as f32) / cols as f32).max(0.0);
        let flow_horizontal = self.theme.string("listview", None, "flow").as_deref() == Some("horizontal");
        let vertical_elem = self.theme.string("element", None, "orientation").as_deref() == Some("vertical");
        let multi = self.ui.mode().multi_select();
        let ballot_on = self.ui.cfg.get("ballot-selected-str").to_string();
        let ballot_off = self.ui.cfg.get("ballot-unselected-str").to_string();
        let page = self.ui.page_size.max(1);
        let total = self.ui.filtered.len();

        for k in 0..page {
            let pos = self.ui.offset + k;
            if pos >= total {
                break;
            }
            let (row, col) = if flow_horizontal { (k / cols, k % cols) } else { (k % lines, k / lines) };
            if row >= lines || col >= cols {
                continue;
            }
            let er = R {
                x: r.x + col as f32 * (col_w + lst.spacing_h),
                y: r.y + row as f32 * (row_h + lst.spacing_v),
                w: col_w,
                h: row_h,
            };
            let entry_idx = self.ui.filtered[pos].idx;
            let Some((urgent, active, nonsel)) =
                self.ui.entries().get(entry_idx).map(|e| (e.urgent, e.active, e.nonselectable))
            else {
                continue;
            };
            let sel = if pos == self.ui.selected && !nonsel {
                "selected"
            } else if pos % 2 == 1 {
                "alternate"
            } else {
                "normal"
            };
            let kind = if urgent {
                "urgent"
            } else if active {
                "active"
            } else {
                "normal"
            };
            let state = format!("{sel}.{kind}");
            let est = self.style("element", Some(&state));
            self.paint_box(pix, er, &est, mask);
            hits.elements.push((k, er));
            let inner = er.inset(&est.margin).inset(&est.border).inset(&est.padding);

            // children order
            let children = self
                .theme
                .list("element", Some(&state), "children")
                .unwrap_or_else(|| vec!["element-icon".into(), "element-text".into()]);
            let icon_first = children.iter().position(|c| c == "element-icon").unwrap_or(0)
                < children.iter().position(|c| c == "element-text").unwrap_or(1);
            let has_icon = show_icons && children.iter().any(|c| c == "element-icon");
            let (icon_r, text_r) = if has_icon && icon_size > 0.0 {
                if vertical_elem {
                    let text_h = (inner.h - icon_size - est.spacing_v).max(0.0);
                    let ir = R { x: inner.x + (inner.w - icon_size) / 2.0, y: inner.y, w: icon_size, h: icon_size };
                    let tr = R { x: inner.x, y: inner.y + icon_size + est.spacing_v, w: inner.w, h: text_h };
                    if icon_first {
                        (Some(ir), tr)
                    } else {
                        let tr2 = R { y: inner.y, ..tr };
                        let ir2 = R { y: inner.y + text_h + est.spacing_v, ..ir };
                        (Some(ir2), tr2)
                    }
                } else {
                    let iy = inner.y + (inner.h - icon_size) / 2.0;
                    if icon_first {
                        let ir = R { x: inner.x, y: iy, w: icon_size, h: icon_size };
                        let tr = R {
                            x: inner.x + icon_size + est.spacing_h,
                            y: inner.y,
                            w: (inner.w - icon_size - est.spacing_h).max(0.0),
                            h: inner.h,
                        };
                        (Some(ir), tr)
                    } else {
                        let ir = R { x: inner.x + inner.w - icon_size, y: iy, w: icon_size, h: icon_size };
                        let tr =
                            R { x: inner.x, y: inner.y, w: (inner.w - icon_size - est.spacing_h).max(0.0), h: inner.h };
                        (Some(ir), tr)
                    }
                }
            } else {
                (None, inner)
            };

            if let Some(ir) = icon_r {
                let ist = self.style("element-icon", Some(&state));
                self.paint_box(pix, ir, &ist, mask);
                let icon_name = self.ui.entries().get(entry_idx).and_then(|e| e.icon.clone());
                if let Some(name) = icon_name {
                    let px = icon_size.round().max(1.0) as u32;
                    if let Some(img) = self.icons.get(&name, px) {
                        let x = ir.x + (ir.w - px as f32) / 2.0;
                        let y = ir.y + (ir.h - px as f32) / 2.0;
                        pix.draw_pixmap(
                            x.round() as i32,
                            y.round() as i32,
                            img.as_ref().as_ref(),
                            &PixmapPaint::default(),
                            Transform::identity(),
                            mask,
                        );
                    }
                }
            }

            // text with markup spans + match highlights
            let tst = self.style("element-text", Some(&state));
            self.paint_box(pix, text_r, &tst, mask);
            let tr = text_r.inset(&tst.margin).inset(&tst.border).inset(&tst.padding);
            let font = self.font("element-text", Some(&state));
            let color = self.text_color("element-text", Some(&state));
            let hl = self.theme.highlight("element-text", Some(&state));
            let ranges = self.ui.highlights(entry_idx);
            let Some(entry) = self.ui.entries().get(entry_idx) else { continue };
            let mut text = entry.display.text.clone();
            let mut spans = entry.display.spans.clone();
            let mut ranges = ranges;
            if multi {
                let prefix = if self.ui.marked.contains(&entry_idx) { ballot_on.clone() } else { ballot_off.clone() };
                let off = prefix.len();
                text = format!("{prefix}{text}");
                spans = spans.into_iter().map(|(r, s)| (r.start + off..r.end + off, s)).collect();
                ranges = ranges.into_iter().map(|r| r.start + off..r.end + off).collect();
            }
            let spans = merge_highlights(&text, &spans, &ranges, &hl);
            let ha = self.theme.number("element-text", Some(&state), "horizontal-align").unwrap_or(if vertical_elem {
                0.5
            } else {
                0.0
            });
            let va = self.theme.number("element-text", Some(&state), "vertical-align").unwrap_or(0.5);
            self.draw_text_in(pix, tr, &text, &spans, &font, color, ha, va);
        }

        // scrollbar
        if scrollbar && total > page {
            let track = R { x: r.x + r.w - sb_w, y: r.y, w: sb_w, h: r.h };
            let sst = self.style("scrollbar", None);
            self.paint_box(pix, track, &sst, mask);
            let handle_color =
                self.theme.color("scrollbar", None, "handle-color").unwrap_or(Rgba::rgb(0x80, 0x80, 0x80));
            let frac = page as f32 / total as f32;
            let hh = (track.h * frac).max(sb_w * 2.0).min(track.h);
            let max_off = (total - page) as f32;
            let pos = if max_off > 0.0 { self.ui.offset as f32 / max_off } else { 0.0 };
            let hy = track.y + (track.h - hh) * pos.clamp(0.0, 1.0);
            if let Some(p) = rrect_path(R { x: track.x, y: hy, w: sb_w, h: hh }, sb_w / 2.0) {
                pix.fill_path(&p, &paint_of(handle_color), FillRule::Winding, Transform::identity(), mask);
            }
        }
    }

    /// Compute the window size (physical pixels) for a given logical output size.
    pub fn compute(&mut self, root_w_logical: Option<f32>, root_h_logical: Option<f32>) -> (Node2, f32, f32) {
        let mut root = self.build("window", 0).unwrap_or(Node {
            name: "window".into(),
            kind: Kind::Box { horizontal: false },
            children: vec![],
            expand: true,
            fixed_w: None,
            fixed_h: None,
            rect: R { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
        });
        let w = match root_w_logical {
            Some(w) => w * self.scale,
            None => match root.fixed_w {
                Some(d) => self.px(d),
                None => self.output.0 * 0.5 * self.scale,
            },
        };
        let w = w.min(self.output.0 * self.scale).max(50.0);
        root.fixed_w = None;
        let fixed_h = root_h_logical.map(|h| h * self.scale);
        if fixed_h.is_some() {
            root.fixed_h = None;
        }
        let mut h = self.layout(&mut root, 0.0, 0.0, w, fixed_h);
        // Never be taller than the output: lay out again with the output height so
        // expanding widgets (the listview) shrink instead of overflowing.
        let max_h = self.output.1 * self.scale;
        if fixed_h.is_none() && max_h > 0.0 && h > max_h + 0.5 {
            root.fixed_h = None;
            h = self.layout(&mut root, 0.0, 0.0, w, Some(max_h));
        }
        (Node2(root), w, h)
    }

    pub fn paint(&mut self, pix: &mut Pixmap, root: &Node2) -> Hits {
        let mut hits = Hits::default();
        pix.fill(resvg::tiny_skia::Color::TRANSPARENT);
        let st = self.style("window", None);
        // Clip children to the window's rounded shape.
        let mut mask = None;
        if st.radius > 0.5 {
            let bb = root.0.rect.inset(&st.margin);
            if let (Some(p), Some(mut m)) = (rrect_path(bb, st.radius), Mask::new(pix.width(), pix.height())) {
                m.fill_path(&p, FillRule::Winding, true, Transform::identity());
                mask = Some(m);
            }
        }
        self.paint_node(pix, &root.0, &mut hits, mask.as_ref());
        hits
    }
}

/// Opaque layout tree handle.
pub struct Node2(Node);

/// Overlay match highlight styles onto existing markup spans.
fn merge_highlights(
    text: &str,
    spans: &[(Range<usize>, MStyle)],
    hl: &[Range<usize>],
    style: &crate::theme::Highlight,
) -> Vec<(Range<usize>, MStyle)> {
    if hl.is_empty() {
        return spans.to_vec();
    }
    // Boundaries from both span sets.
    let mut cuts: Vec<usize> = vec![0, text.len()];
    for (r, _) in spans {
        cuts.push(r.start);
        cuts.push(r.end);
    }
    for r in hl {
        cuts.push(r.start);
        cuts.push(r.end);
    }
    cuts.retain(|&c| c <= text.len() && text.is_char_boundary(c));
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<(Range<usize>, MStyle)> = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b {
            continue;
        }
        let mut st = spans.iter().find(|(r, _)| r.start <= a && b <= r.end).map(|(_, s)| *s).unwrap_or_default();
        if hl.iter().any(|r| r.start <= a && b <= r.end) {
            if style.bold {
                st.weight = Some(700);
            }
            if style.italic {
                st.italic = true;
            }
            if style.underline {
                st.underline = true;
            }
            if style.strikethrough {
                st.strike = true;
            }
            if let Some(c) = style.color {
                st.color = Some(c);
            }
        }
        if !st.is_plain() {
            out.push((a..b, st));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::modes::{dmenu::Dmenu, NullPlatform};
    use crate::text::parse_font;

    /// Fullscreen theme with percentage padding, dotted selectors and more
    /// `lines` than fit on the screen (bug report from 2026-11-30).
    #[test]
    fn fullscreen_percentages_selectors_and_shrinking_listview() {
        let mut theme = Theme::default();
        theme
            .parse_into(
                r#"
                * { font: "sans-serif 12"; }
                window { fullscreen: true; }
                mainbox { padding: 25% 30%; spacing: 2%; children: [ inputbar, listview ]; }
                inputbar { padding: 12px; children: [ prompt, entry ]; }
                listview { lines: 12; spacing: 4px; }
                element { padding: 8px; }
                element.selected.normal { background-color: #89b4fa; text-color: #11111b; }
                "#,
            )
            .unwrap();
        assert_eq!(
            theme.color("element", Some("selected.normal"), "background-color"),
            Some(Rgba::rgb(0x89, 0xb4, 0xfa))
        );
        let cfg = Config::defaults();
        let input: String = (0..30).map(|i| format!("row {i}\n")).collect();
        let d = Dmenu::from_input(&input, &cfg);
        let mut ui = Ui::new(cfg, vec![Box::new(d)], 0);
        ui.activate_mode(0, &mut NullPlatform);
        let mut text = Text::new();
        let mut icons = Icons::new(Some("hicolor".into()), 1, |_| {});
        let (tree, h) = {
            let mut r = Renderer {
                theme: &theme,
                text: &mut text,
                icons: &mut icons,
                ui: &mut ui,
                scale: 1.0,
                base_font: parse_font("sans-serif 12"),
                output: (1280.0, 800.0),
            };
            let (tree, _w, h) = r.compute(Some(1280.0), Some(800.0));
            (tree, h)
        };
        assert_eq!(h, 800.0);
        let mainbox = &tree.0.children[0];
        let inputbar = &mainbox.children[0];
        // vertical percentages use the output height, horizontal ones the width
        assert_eq!(inputbar.rect.y, 200.0);
        assert_eq!(inputbar.rect.x, 384.0);
        let listview = &mainbox.children[1];
        assert!(listview.rect.y + listview.rect.h <= 600.5, "listview overflows: {:?}", listview.rect);
        assert!(ui.lines >= 1 && ui.lines < 12, "listview did not shrink: {} lines", ui.lines);
        assert_eq!(ui.page_size, ui.lines);
    }

    /// A normal (non fullscreen) window taller than the output is clamped.
    #[test]
    fn window_is_clamped_to_output_height() {
        let mut theme = Theme::default();
        theme.parse_into("listview { lines: 40; } element { padding: 10px; }").unwrap();
        let cfg = Config::defaults();
        let input: String = (0..60).map(|i| format!("row {i}\n")).collect();
        let mut ui = Ui::new(cfg.clone(), vec![Box::new(Dmenu::from_input(&input, &cfg))], 0);
        ui.activate_mode(0, &mut NullPlatform);
        let mut text = Text::new();
        let mut icons = Icons::new(Some("hicolor".into()), 1, |_| {});
        let h = {
            let mut r = Renderer {
                theme: &theme,
                text: &mut text,
                icons: &mut icons,
                ui: &mut ui,
                scale: 1.0,
                base_font: parse_font("sans-serif 12"),
                output: (1280.0, 600.0),
            };
            r.compute(None, None).2
        };
        assert!(h <= 600.5, "window height {h} exceeds the output");
        assert!(ui.lines < 40);
    }

    #[test]
    fn highlight_merge() {
        let hl = crate::theme::Highlight { bold: true, ..Default::default() };
        let spans = vec![(4..7, MStyle { italic: true, ..Default::default() })];
        let out = merge_highlights("abcdefgh", &spans, &[(2..5)], &hl);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].0, 2..4);
        assert_eq!(out[0].1.weight, Some(700));
        assert_eq!(out[1].0, 4..5);
        assert!(out[1].1.italic && out[1].1.weight == Some(700));
        assert_eq!(out[2].0, 5..7);
        assert!(out[2].1.italic && out[2].1.weight.is_none());
    }
}
