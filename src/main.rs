//! SpotCrab — a rofi rewrite in Rust for Wayland.

mod config;
mod desktop;
mod entry;
mod history;
mod icons;
mod keys;
mod launch;
mod markup;
mod matcher;
mod modes;
mod rasi;
mod render;
mod text;
mod theme;
mod ui;
mod wayland;
mod xdg;

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::os::unix::io::AsRawFd;

use config::{Cli, Config};
use entry::Entry;
use modes::{Accept, Action, Mode, NullPlatform, Platform};
use rasi::{Term, Value};
use theme::Theme;
use ui::Ui;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Process start, for `SPOTCRAB_TIMING=1`.
pub static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn main() {
    START.get_or_init(std::time::Instant::now);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match real_main(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("spotcrab: {e:#}");
            1
        }
    };
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}

fn real_main(args: &[String]) -> anyhow::Result<i32> {
    let cli = config::parse_cli(args).map_err(|e| anyhow::anyhow!("{e}\nTry 'spotcrab -help'."))?;
    if cli.help {
        print!("{}", config::HELP);
        return Ok(0);
    }
    if cli.version {
        println!("spotcrab {VERSION}");
        return Ok(0);
    }

    let mut cfg = Config::defaults();
    let mut config_doc = None;
    if !cli.no_config {
        if let Some(path) = Config::find_config_file(cli.config_file.as_deref()) {
            match rasi::parse_file(&path) {
                Ok(doc) => {
                    cfg.apply_rasi(&doc);
                    cfg.config_path = Some(path);
                    config_doc = Some(doc);
                }
                Err(e) => eprintln!("spotcrab: config: {e}"),
            }
        }
    }
    for (k, v) in &cli.opts {
        cfg.set(k, v.clone());
    }
    cfg.theme_strs = cli.theme_strs.clone();

    if cli.dump_config {
        print!("{}", cfg.dump());
        return Ok(0);
    }
    if cli.list_themes {
        for (name, path) in theme::list_themes() {
            if path.as_os_str().is_empty() {
                println!("{name}");
            } else {
                println!("{name}\t{}", path.display());
            }
        }
        return Ok(0);
    }

    let mut theme = build_theme(&cfg, &cli, config_doc.as_ref())?;
    // `configuration {}` blocks inside theme files apply too (rofi does this),
    // but never over options given on the command line.
    let cli_keys: Vec<String> = cli.opts.iter().map(|(k, _)| k.clone()).collect();
    for (k, v) in theme.configuration.clone() {
        if !cli_keys.contains(&k) && k != "theme" {
            cfg.set(&k, v);
        }
    }
    if cli.dump_theme {
        print!("{}", theme.dump());
        return Ok(0);
    }

    // Build the mode list.
    let is_dmenu = cfg.bool("dmenu");
    let error_msg = cfg.opt("e").map(|s| s.to_string());
    let (modes, start): (Vec<Box<dyn Mode>>, usize) = if let Some(msg) = &error_msg {
        theme.set("mainbox", "children", vec![Term::List(vec!["message".into()])]);
        theme.set(
            "window",
            "width",
            theme.get("error-message", None, "width").unwrap_or(vec![Term::Distance(40.0, rasi::Unit::Percent)]),
        );
        let text = if cfg.bool("markup") { msg.clone() } else { markup::escape(msg) };
        (vec![Box::new(MessageMode { msg: text })], 0)
    } else if is_dmenu {
        let d = modes::dmenu::Dmenu::read_stdin(&cfg);
        (vec![Box::new(d)], 0)
    } else {
        let mut spec = cfg.get("modes").to_string();
        let show = cfg.opt("show").map(|s| s.to_string());
        if let Some(s) = &show {
            let names: Vec<&str> = spec.split(',').map(|x| x.trim().split(':').next().unwrap_or("")).collect();
            let wanted = s.split(':').next().unwrap_or("");
            if !names.contains(&wanted) {
                spec = if spec.is_empty() { s.clone() } else { format!("{spec},{s}") };
            }
        }
        let list = modes::build(&spec, &cfg).map_err(|e| anyhow::anyhow!(e))?;
        let start = show
            .as_deref()
            .and_then(|s| {
                let wanted = s.split(':').next().unwrap_or("");
                list.iter().position(|m| m.name() == wanted)
            })
            .unwrap_or(0);
        (list, start)
    };

    // `-dump`: print the filtered rows without showing a window.
    if cfg.bool("dump") {
        let mut ui = Ui::new(cfg, modes, start);
        let cur = ui.current;
        ui.activate_mode(cur, &mut NullPlatform);
        let mut out = std::io::stdout().lock();
        for r in ui.filtered.clone() {
            if let Some(t) = ui.mode().output_text(r.idx) {
                let _ = writeln!(out, "{t}");
            }
        }
        return Ok(0);
    }

    let _lock = match single_instance(&cfg) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("spotcrab: {e}");
            return Ok(1);
        }
    };

    let base_font =
        text::parse_font(&theme.string("window", None, "font").unwrap_or_else(|| cfg.get("font").to_string()));
    let icon_theme = cfg.opt("icon-theme").map(|s| s.to_string());
    let ui = Ui::new(cfg, modes, start);
    wayland::run(wayland::Setup { ui, theme, base_font, icon_theme })
}

fn build_theme(cfg: &Config, cli: &Cli, config_doc: Option<&rasi::Document>) -> anyhow::Result<Theme> {
    let cli_theme = cli.opts.iter().rev().find(|(k, _)| k == "theme").map(|(_, v)| v.clone());
    let doc_theme = config_doc.and_then(|d| d.theme.clone());
    let name = cli_theme.clone().or(doc_theme).or_else(|| cfg.opt("theme").map(|s| s.to_string()));
    let mut theme = match theme::load(name.as_deref()) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("spotcrab: {e}; using the built-in theme");
            Theme::default_theme()
        }
    };
    // Theme sections written directly in the config file layer on top,
    // unless -theme was given explicitly.
    if cli_theme.is_none() {
        if let Some(doc) = config_doc {
            theme.add_document(doc);
        }
    }
    for s in &cfg.theme_strs {
        if let Err(e) = theme.parse_into(s) {
            eprintln!("spotcrab: -theme-str: {e}");
        }
    }
    let num = |s: &str| -> Option<Value> { s.trim().parse::<f32>().ok().map(|n| vec![Term::Number(n)]) };
    if cfg.is_explicit("lines") {
        if let Some(v) = num(cfg.get("lines")) {
            theme.set("listview", "lines", v);
        }
    }
    if cfg.is_explicit("columns") {
        if let Some(v) = num(cfg.get("columns")) {
            theme.set("listview", "columns", v);
        }
    }
    if cfg.is_explicit("width") {
        let v = rasi::parse_value(cfg.get("width"));
        // rofi: a bare number <= 100 is a percentage, larger is pixels
        let v = match v.first() {
            Some(Term::Number(n)) if *n <= 100.0 => vec![Term::Distance(*n, rasi::Unit::Percent)],
            Some(Term::Number(n)) => vec![Term::Distance(*n, rasi::Unit::Px)],
            _ => v,
        };
        theme.set("window", "width", v);
    }
    if cfg.is_explicit("font") {
        theme.set("*", "font", vec![Term::Str(cfg.get("font").to_string())]);
    }
    if cfg.is_explicit("fixed-num-lines") {
        theme.set("listview", "fixed-height", vec![Term::Bool(cfg.bool("fixed-num-lines"))]);
    }
    if cfg.bool("sidebar-mode") {
        // make sure the mode switcher is part of the layout
        let mut kids = theme
            .list("mainbox", None, "children")
            .unwrap_or_else(|| vec!["inputbar".into(), "message".into(), "listview".into()]);
        if !kids.iter().any(|k| k == "mode-switcher" || k == "sidebar") {
            kids.push("mode-switcher".into());
            theme.set("mainbox", "children", vec![Term::List(kids)]);
        }
    }
    Ok(theme)
}

/// rofi-like single instance lock. `-replace` terminates the running one.
fn single_instance(cfg: &Config) -> Result<File, String> {
    let path = match cfg.opt("pid") {
        Some(p) => std::path::PathBuf::from(xdg::expand_tilde(p)),
        None => xdg::runtime_dir().unwrap_or_else(std::env::temp_dir).join("spotcrab.pid"),
    };
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let try_lock = |f: &File| unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 };
    if !try_lock(&f) {
        if !cfg.bool("replace") {
            return Err("spotcrab is already running (use -replace to replace it)".into());
        }
        let mut s = String::new();
        let _ = f.read_to_string(&mut s);
        if let Ok(pid) = s.trim().parse::<i32>() {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
        let start = std::time::Instant::now();
        while !try_lock(&f) {
            if start.elapsed() > std::time::Duration::from_secs(2) {
                return Err("could not replace the running instance".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    let _ = f.set_len(0);
    let _ = f.rewind();
    let _ = writeln!(f, "{}", std::process::id());
    let _ = f.flush();
    Ok(f)
}

/// `-e`: show a message only.
struct MessageMode {
    msg: String,
}

impl Mode for MessageMode {
    fn name(&self) -> &str {
        "message"
    }
    fn display_name(&self) -> String {
        String::new()
    }
    fn entries(&self) -> &[Entry] {
        &[]
    }
    fn message(&self) -> Option<String> {
        Some(self.msg.clone())
    }
    fn prompt(&self) -> Option<String> {
        Some(String::new())
    }
    fn accept(&mut self, _a: Accept, _p: &mut dyn Platform) -> Action {
        Action::Exit(0)
    }
    fn allows_custom(&self) -> bool {
        true
    }
}
