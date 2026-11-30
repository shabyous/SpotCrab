//! Freedesktop icon theme lookup and asynchronous icon loading.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;

use resvg::tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

#[derive(Debug, Clone)]
struct Dir {
    path: String,
    size: u32,
    scale: u32,
    min: u32,
    max: u32,
    threshold: u32,
    kind: DirKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum DirKind {
    Fixed,
    Scalable,
    Threshold,
}

impl Dir {
    fn distance(&self, size: u32, scale: u32) -> u32 {
        let want = size * scale;
        match self.kind {
            DirKind::Fixed => (self.size * self.scale).abs_diff(want),
            DirKind::Scalable => {
                if want < self.min * self.scale {
                    self.min * self.scale - want
                } else {
                    want.saturating_sub(self.max * self.scale)
                }
            }
            DirKind::Threshold => {
                let lo = self.size.saturating_sub(self.threshold) * self.scale;
                let hi = (self.size + self.threshold) * self.scale;
                if want < lo {
                    (self.min * self.scale).saturating_sub(want)
                } else if want > hi {
                    want.saturating_sub(self.max * self.scale)
                } else {
                    0
                }
            }
        }
    }
}

struct ThemeInfo {
    roots: Vec<PathBuf>,
    dirs: Vec<Dir>,
}

pub struct IconTheme {
    bases: Vec<PathBuf>,
    chain: Vec<ThemeInfo>,
}

fn icon_bases() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = crate::xdg::home() {
        v.push(h.join(".icons"));
    }
    for d in crate::xdg::all_data_dirs() {
        v.push(d.join("icons"));
    }
    v
}

fn parse_index(src: &str) -> (Vec<Dir>, Vec<String>) {
    let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut cur = String::new();
    for line in src.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            cur = line[1..line.len() - 1].to_string();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            sections.entry(cur.clone()).or_default().insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    let Some(main) = sections.get("Icon Theme") else { return (vec![], vec![]) };
    let mut names: Vec<String> = Vec::new();
    for key in ["Directories", "ScaledDirectories"] {
        if let Some(d) = main.get(key) {
            names.extend(d.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
        }
    }
    let inherits = main
        .get("Inherits")
        .map(|i| i.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();
    for n in names {
        if !seen.insert(n.clone()) {
            continue;
        }
        let Some(s) = sections.get(&n) else { continue };
        let num = |k: &str| s.get(k).and_then(|v| v.parse::<u32>().ok());
        let Some(size) = num("Size") else { continue };
        let kind = match s.get("Type").map(|s| s.as_str()) {
            Some("Fixed") => DirKind::Fixed,
            Some("Scalable") => DirKind::Scalable,
            _ => DirKind::Threshold,
        };
        dirs.push(Dir {
            path: n,
            size,
            scale: num("Scale").unwrap_or(1),
            min: num("MinSize").unwrap_or(size),
            max: num("MaxSize").unwrap_or(size),
            threshold: num("Threshold").unwrap_or(2),
            kind,
        });
    }
    (dirs, inherits)
}

/// Detect the user's icon theme (GTK settings, then gsettings).
pub fn detect_theme() -> Option<String> {
    let cfg = crate::xdg::config_home()?;
    for f in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        if let Ok(s) = std::fs::read_to_string(cfg.join(f)) {
            for line in s.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    if k.trim() == "gtk-icon-theme-name" {
                        let v = v.trim().trim_matches('"').to_string();
                        if !v.is_empty() {
                            return Some(v);
                        }
                    }
                }
            }
        }
    }
    if let Ok(out) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "icon-theme"])
        .stderr(std::process::Stdio::null())
        .output()
    {
        let v = String::from_utf8_lossy(&out.stdout).trim().trim_matches('\'').to_string();
        if out.status.success() && !v.is_empty() {
            return Some(v);
        }
    }
    None
}

impl IconTheme {
    pub fn new(name: &str) -> IconTheme {
        let bases = icon_bases();
        let mut chain = Vec::new();
        let mut queue = vec![name.to_string()];
        let mut seen = HashSet::new();
        while let Some(t) = queue.first().cloned() {
            queue.remove(0);
            if !seen.insert(t.clone()) {
                continue;
            }
            let roots: Vec<PathBuf> = bases.iter().map(|b| b.join(&t)).filter(|p| p.is_dir()).collect();
            let index = roots.iter().find_map(|r| std::fs::read_to_string(r.join("index.theme")).ok());
            let Some(index) = index else { continue };
            let (dirs, inherits) = parse_index(&index);
            for i in &inherits {
                queue.push(i.clone());
            }
            chain.push(ThemeInfo { roots, dirs });
            if queue.is_empty() && !seen.contains("hicolor") {
                queue.push("hicolor".into());
            }
        }
        IconTheme { bases, chain }
    }

    fn find_in_theme(t: &ThemeInfo, name: &str, size: u32, scale: u32) -> Option<PathBuf> {
        let mut dirs: Vec<&Dir> = t.dirs.iter().collect();
        dirs.sort_by_key(|d| (d.distance(size, scale), u32::MAX - d.size, d.kind != DirKind::Scalable));
        for d in dirs {
            for root in &t.roots {
                for ext in ["svg", "png"] {
                    let p = root.join(&d.path).join(format!("{name}.{ext}"));
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
        None
    }

    pub fn lookup(&self, name: &str, size: u32, scale: u32) -> Option<PathBuf> {
        if name.starts_with('/') {
            let p = PathBuf::from(name);
            return p.is_file().then_some(p);
        }
        if let Some(p) = name.strip_prefix("file://") {
            let p = PathBuf::from(p);
            return p.is_file().then_some(p);
        }
        let mut candidate = name.trim_end_matches(".png").trim_end_matches(".svg").to_string();
        loop {
            for t in &self.chain {
                if let Some(p) = Self::find_in_theme(t, &candidate, size, scale) {
                    return Some(p);
                }
            }
            // unthemed icons
            for b in self.bases.iter().map(|b| b.as_path()).chain([Path::new("/usr/share/pixmaps")]) {
                for ext in ["svg", "png"] {
                    let p = b.join(format!("{candidate}.{ext}"));
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
            // GTK style fallback: foo-bar-baz -> foo-bar -> foo
            match candidate.rfind('-') {
                Some(i) if i > 0 => candidate.truncate(i),
                _ => return None,
            }
        }
    }
}

/// Rasterise an icon file to a `size`x`size` premultiplied pixmap.
pub fn rasterize(path: &Path, size: u32) -> Option<Pixmap> {
    let data = std::fs::read(path).ok()?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "svg" || data.starts_with(b"<?xml") || data.starts_with(b"<svg") {
        let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
        let s = tree.size();
        let scale = (size as f32 / s.width()).min(size as f32 / s.height());
        let mut pm = Pixmap::new(size, size)?;
        let dx = (size as f32 - s.width() * scale) / 2.0;
        let dy = (size as f32 - s.height() * scale) / 2.0;
        resvg::render(&tree, Transform::from_scale(scale, scale).post_translate(dx, dy), &mut pm.as_mut());
        return Some(pm);
    }
    let src = decode_png(&data)?;
    if src.width() == size && src.height() == size {
        return Some(src);
    }
    let mut pm = Pixmap::new(size, size)?;
    let scale = (size as f32 / src.width() as f32).min(size as f32 / src.height() as f32);
    let dx = (size as f32 - src.width() as f32 * scale) / 2.0;
    let dy = (size as f32 - src.height() as f32 * scale) / 2.0;
    let paint = PixmapPaint { quality: FilterQuality::Bicubic, ..Default::default() };
    pm.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_scale(scale, scale).post_translate(dx, dy), None);
    Some(pm)
}

fn decode_png(data: &[u8]) -> Option<Pixmap> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(data));
    dec.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    let bytes = &buf[..info.buffer_size()];
    let mut pm = Pixmap::new(w, h)?;
    let out = pm.data_mut();
    match info.color_type {
        png::ColorType::Rgba => {
            for (i, px) in bytes.chunks_exact(4).enumerate() {
                let a = px[3] as u32;
                out[i * 4] = (px[0] as u32 * a / 255) as u8;
                out[i * 4 + 1] = (px[1] as u32 * a / 255) as u8;
                out[i * 4 + 2] = (px[2] as u32 * a / 255) as u8;
                out[i * 4 + 3] = a as u8;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for (i, px) in bytes.chunks_exact(2).enumerate() {
                let a = px[1] as u32;
                let v = (px[0] as u32 * a / 255) as u8;
                out[i * 4] = v;
                out[i * 4 + 1] = v;
                out[i * 4 + 2] = v;
                out[i * 4 + 3] = a as u8;
            }
        }
        _ => return None,
    }
    Some(pm)
}

pub type IconKey = (String, u32);
pub type IconResult = (IconKey, Option<Arc<Pixmap>>);

/// Cache in the UI thread plus a worker thread doing the lookups.
pub struct Icons {
    tx: mpsc::Sender<IconKey>,
    cache: HashMap<IconKey, Option<Arc<Pixmap>>>,
    pending: HashSet<IconKey>,
}

impl Icons {
    /// `done` is called from the worker thread for each loaded icon.
    pub fn new(theme: Option<String>, scale: u32, done: impl Fn(IconResult) + Send + 'static) -> Icons {
        let (tx, rx) = mpsc::channel::<IconKey>();
        std::thread::spawn(move || {
            let name = theme.or_else(detect_theme).unwrap_or_else(|| "hicolor".into());
            let it = IconTheme::new(&name);
            while let Ok(key) = rx.recv() {
                let (ref icon, size) = key;
                // Request the logical size from the theme, rasterise at pixel size.
                let logical = (size / scale.max(1)).max(1);
                let pm = it.lookup(icon, logical, scale.max(1)).and_then(|p| rasterize(&p, size)).map(Arc::new);
                done((key, pm));
            }
        });
        Icons { tx, cache: HashMap::new(), pending: HashSet::new() }
    }

    /// Returns the icon if loaded; otherwise schedules loading.
    pub fn get(&mut self, name: &str, size: u32) -> Option<Arc<Pixmap>> {
        let key = (name.to_string(), size);
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }
        if self.pending.insert(key.clone()) {
            let _ = self.tx.send(key);
        }
        None
    }

    pub fn insert(&mut self, r: IconResult) {
        self.pending.remove(&r.0);
        self.cache.insert(r.0, r.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_parsing_and_distance() {
        let src = "[Icon Theme]\nName=T\nInherits=hicolor\nDirectories=16x16/apps,scalable/apps\n\n\
                   [16x16/apps]\nSize=16\nType=Fixed\n\n[scalable/apps]\nSize=64\nMinSize=8\nMaxSize=512\nType=Scalable\n";
        let (dirs, inh) = parse_index(src);
        assert_eq!(inh, vec!["hicolor"]);
        assert_eq!(dirs.len(), 2);
        assert_eq!(dirs[0].distance(16, 1), 0);
        assert_eq!(dirs[0].distance(32, 1), 16);
        assert_eq!(dirs[1].distance(32, 1), 0);
    }
}
