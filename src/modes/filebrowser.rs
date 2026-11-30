//! `filebrowser`: walk directories and open files.

use std::path::{Path, PathBuf};

use super::{Accept, Action, Mode, Platform, Selection};
use crate::config::Config;
use crate::entry::Entry;
use crate::launch::{self, Spawn};

struct Item {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

pub struct FileBrowser {
    dir: PathBuf,
    show_hidden: bool,
    dirs_first: bool,
    command: String,
    items: Vec<Item>,
    entries: Vec<Entry>,
}

fn file_icon(name: &str) -> &'static str {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "tif" | "tiff" | "avif" | "heic" => "image-x-generic",
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => "audio-x-generic",
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" => "video-x-generic",
        "pdf" => "application-pdf",
        "zip" | "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" => "package-x-generic",
        "html" | "htm" => "text-html",
        "sh" | "bash" | "zsh" | "fish" | "py" | "rs" | "c" | "h" | "cpp" | "js" | "ts" | "go" | "java" | "kt"
        | "lua" => "text-x-script",
        "doc" | "docx" | "odt" => "x-office-document",
        "xls" | "xlsx" | "ods" | "csv" => "x-office-spreadsheet",
        "ppt" | "pptx" | "odp" => "x-office-presentation",
        _ => "text-x-generic",
    }
}

impl FileBrowser {
    pub fn new(cfg: &Config) -> FileBrowser {
        let dir = cfg
            .opt("filebrowser.directory")
            .map(|d| PathBuf::from(crate::xdg::expand_tilde(d)))
            .or_else(crate::xdg::home)
            .unwrap_or_else(|| PathBuf::from("/"));
        FileBrowser {
            dir,
            show_hidden: cfg.bool("filebrowser.show-hidden"),
            dirs_first: cfg.bool("filebrowser.directories-first"),
            command: cfg.get("filebrowser.command").to_string(),
            items: Vec::new(),
            entries: Vec::new(),
        }
    }

    fn load(&mut self) {
        let mut items = Vec::new();
        if let Some(parent) = self.dir.parent() {
            items.push(Item { name: "..".into(), path: parent.to_path_buf(), is_dir: true });
        }
        let mut list = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if !self.show_hidden && name.starts_with('.') {
                    continue;
                }
                let path = e.path();
                let is_dir = path.is_dir();
                list.push(Item { name, path, is_dir });
            }
        }
        let dirs_first = self.dirs_first;
        list.sort_by(|a, b| {
            let d = if dirs_first { b.is_dir.cmp(&a.is_dir) } else { std::cmp::Ordering::Equal };
            d.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        items.extend(list);
        self.entries = items
            .iter()
            .enumerate()
            .map(|(i, it)| {
                let icon = if it.name == ".." {
                    "go-up"
                } else if it.is_dir {
                    "folder"
                } else {
                    file_icon(&it.name)
                };
                let label = if it.is_dir && it.name != ".." { format!("{}/", it.name) } else { it.name.clone() };
                let mut e = Entry::new(label).with_id(i).with_icon(Some(icon.to_string()));
                e.permanent = it.name == "..";
                e
            })
            .collect();
        self.items = items;
    }

    fn open(&self, p: &Path) -> Action {
        let mut argv = launch::split_words(&self.command);
        argv.push(p.display().to_string());
        match Spawn::new(argv).run() {
            Ok(()) => Action::Exit(0),
            Err(e) => Action::Error(e.to_string()),
        }
    }

    fn enter(&mut self, p: PathBuf) -> Action {
        self.dir = p.canonicalize().unwrap_or(p);
        self.load();
        Action::Reload { clear_input: true }
    }
}

impl Mode for FileBrowser {
    fn name(&self) -> &str {
        "filebrowser"
    }
    fn display_name(&self) -> String {
        "filebrowser".into()
    }
    fn prompt(&self) -> Option<String> {
        let s = self.dir.display().to_string();
        let home = crate::xdg::home().map(|h| h.display().to_string()).unwrap_or_default();
        Some(if !home.is_empty() && s.starts_with(&home) { format!("~{}", &s[home.len()..]) } else { s })
    }
    fn init(&mut self, _p: &mut dyn Platform) {
        self.load();
    }
    fn initial_selection(&self) -> Option<usize> {
        // Start on the first real entry rather than "..".
        (self.items.len() > 1 && self.items[0].name == "..").then_some(1)
    }
    fn entries(&self) -> &[Entry] {
        &self.entries
    }
    fn accept(&mut self, a: Accept, _p: &mut dyn Platform) -> Action {
        match a.sel {
            Selection::Entry(i) => {
                let Some(it) = self.items.get(i) else { return Action::None };
                if it.is_dir && !a.alt {
                    let p = it.path.clone();
                    self.enter(p)
                } else {
                    self.open(&it.path.clone())
                }
            }
            Selection::Custom => {
                let t = crate::xdg::expand_tilde(a.input.trim());
                if t.is_empty() {
                    return Action::None;
                }
                let p = if t.starts_with('/') { PathBuf::from(&t) } else { self.dir.join(&t) };
                if p.is_dir() {
                    self.enter(p)
                } else if p.exists() {
                    self.open(&p)
                } else {
                    Action::Error(format!("{}: no such file or directory", p.display()))
                }
            }
        }
    }
    fn complete(&mut self, idx: usize) -> Option<String> {
        let it = self.items.get(idx)?;
        Some(if it.is_dir { format!("{}/", it.name) } else { it.name.clone() })
    }
}
