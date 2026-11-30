//! Runtime configuration: defaults, `configuration { }` from config.rasi and
//! rofi-compatible command line options (single dash long options).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::rasi;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Bool,
    Str,
}

/// Known options with their kind and default value.
const OPTIONS: &[(&str, Kind, &str)] = &[
    ("modes", Kind::Str, "drun,run,window"),
    ("show", Kind::Str, ""),
    ("font", Kind::Str, "sans-serif 12"),
    ("terminal", Kind::Str, ""),
    ("ssh-client", Kind::Str, "ssh"),
    ("ssh-command", Kind::Str, "{terminal} -e {ssh-client} {host} [-p {port}]"),
    ("run-command", Kind::Str, "{cmd}"),
    ("run-shell-command", Kind::Str, "{terminal} -e {cmd}"),
    ("run-list-command", Kind::Str, ""),
    ("window-format", Kind::Str, "{a}  {t}"),
    ("window-match-fields", Kind::Str, "title,class"),
    ("drun-display-format", Kind::Str, "{name} [<span weight='light' size='small'><i>({generic})</i></span>]"),
    ("drun-match-fields", Kind::Str, "name,generic,exec,categories,keywords"),
    ("drun-categories", Kind::Str, ""),
    ("drun-show-actions", Kind::Bool, "false"),
    ("drun-url-launcher", Kind::Str, "xdg-open"),
    ("drun-exclude", Kind::Str, ""),
    ("launch-prefix", Kind::Str, ""),
    ("show-icons", Kind::Bool, "true"),
    ("icon-theme", Kind::Str, ""),
    ("matching", Kind::Str, "normal"),
    ("matching-negate-char", Kind::Str, "-"),
    ("tokenize", Kind::Bool, "true"),
    ("case-sensitive", Kind::Bool, "false"),
    ("case-smart", Kind::Bool, "false"),
    ("sort", Kind::Bool, "true"),
    ("sorting-method", Kind::Str, "fzf"),
    ("disable-history", Kind::Bool, "false"),
    ("max-history-size", Kind::Str, "25"),
    ("cycle", Kind::Bool, "true"),
    ("hover-select", Kind::Bool, "false"),
    ("auto-select", Kind::Bool, "false"),
    ("sidebar-mode", Kind::Bool, "false"),
    ("scroll-method", Kind::Str, "0"),
    ("combi-modes", Kind::Str, "drun,run"),
    ("combi-display-format", Kind::Str, "{mode} {text}"),
    ("combi-hide-mode-prefix", Kind::Bool, "false"),
    ("parse-hosts", Kind::Bool, "false"),
    ("parse-known-hosts", Kind::Bool, "true"),
    ("filter", Kind::Str, ""),
    ("monitor", Kind::Str, ""),
    ("location", Kind::Str, ""),
    ("xoffset", Kind::Str, ""),
    ("yoffset", Kind::Str, ""),
    ("lines", Kind::Str, ""),
    ("columns", Kind::Str, ""),
    ("width", Kind::Str, ""),
    ("fixed-num-lines", Kind::Bool, "true"),
    ("theme", Kind::Str, ""),
    ("layer-namespace", Kind::Str, "spotcrab"),
    ("layer", Kind::Str, "overlay"),
    ("pid", Kind::Str, ""),
    ("replace", Kind::Bool, "false"),
    ("markup", Kind::Bool, "false"),
    ("mesg", Kind::Str, ""),
    ("normal-window", Kind::Bool, "false"),
    ("steal-focus", Kind::Bool, "false"),
    ("click-to-exit", Kind::Bool, "true"),
    ("filebrowser.directory", Kind::Str, ""),
    ("filebrowser.directories-first", Kind::Bool, "true"),
    ("filebrowser.show-hidden", Kind::Bool, "false"),
    ("filebrowser.command", Kind::Str, "xdg-open"),
    // dmenu specific
    ("dmenu", Kind::Bool, "false"),
    ("p", Kind::Str, ""),
    ("format", Kind::Str, "s"),
    ("sep", Kind::Str, "\n"),
    ("select", Kind::Str, ""),
    ("selected-row", Kind::Str, ""),
    ("a", Kind::Str, ""),
    ("u", Kind::Str, ""),
    ("no-custom", Kind::Bool, "false"),
    ("only-match", Kind::Bool, "false"),
    ("password", Kind::Bool, "false"),
    ("multi-select", Kind::Bool, "false"),
    ("markup-rows", Kind::Bool, "false"),
    ("display-columns", Kind::Str, ""),
    ("display-column-separator", Kind::Str, "\t"),
    ("ballot-selected-str", Kind::Str, "☑ "),
    ("ballot-unselected-str", Kind::Str, "☐ "),
    ("keep-selection", Kind::Bool, "false"),
    ("dump", Kind::Bool, "false"),
    ("sync", Kind::Bool, "false"),
    ("no-lazy-grab", Kind::Bool, "false"),
    ("window-title", Kind::Str, "spotcrab"),
    ("async-pre-read", Kind::Str, "25"),
    ("e", Kind::Str, ""),
    ("timeout.delay", Kind::Str, "0"),
    ("timeout.action", Kind::Str, "kb-cancel"),
];

fn kind_of(name: &str) -> Option<Kind> {
    if name.starts_with("kb-") || name.starts_with("display-") || name.starts_with("me-") || name.starts_with("ml-") {
        return Some(Kind::Str);
    }
    OPTIONS.iter().find(|(n, _, _)| *n == name).map(|(_, k, _)| *k)
}

/// Normalise aliases to their canonical option name.
fn canonical(name: &str) -> &str {
    match name {
        "modi" => "modes",
        "combi-modi" => "combi-modes",
        "l" => "lines",
        "m" => "monitor",
        "w" => "width",
        "x-offset" => "xoffset",
        "y-offset" => "yoffset",
        "message" => "mesg",
        other => other,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Config {
    vals: HashMap<String, String>,
    explicit: HashSet<String>,
    /// `-theme-str` snippets in order.
    pub theme_strs: Vec<String>,
    pub config_path: Option<PathBuf>,
}

impl Config {
    pub fn defaults() -> Config {
        let mut c = Config::default();
        for (n, _, d) in OPTIONS {
            c.vals.insert((*n).to_string(), (*d).to_string());
        }
        c
    }

    pub fn get(&self, key: &str) -> &str {
        self.vals.get(canonical(key)).map(|s| s.as_str()).unwrap_or("")
    }

    pub fn opt(&self, key: &str) -> Option<&str> {
        let v = self.get(key);
        if v.is_empty() {
            None
        } else {
            Some(v)
        }
    }

    pub fn bool(&self, key: &str) -> bool {
        matches!(self.get(key).to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on")
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.get(key).trim().parse().ok()
    }

    pub fn is_explicit(&self, key: &str) -> bool {
        self.explicit.contains(canonical(key))
    }

    pub fn set(&mut self, key: &str, val: impl Into<String>) {
        let k = canonical(key).to_string();
        self.explicit.insert(k.clone());
        self.vals.insert(k, val.into());
    }

    /// All keys starting with a prefix (used for kb-* and display-*).
    pub fn with_prefix<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        self.vals.iter().filter(move |(k, _)| k.starts_with(prefix)).map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn display_name(&self, mode: &str) -> Option<&str> {
        self.vals.get(&format!("display-{mode}")).map(|s| s.as_str())
    }

    /// Apply a `configuration { }` block.
    pub fn apply_rasi(&mut self, doc: &rasi::Document) {
        for (k, v) in rasi::collect_configuration(doc) {
            let s = rasi::value_to_string(&v);
            self.set(&k, s);
        }
    }

    /// Locate the config file (spotcrab first, rofi as a fallback).
    pub fn find_config_file(explicit: Option<&str>) -> Option<PathBuf> {
        if let Some(p) = explicit {
            return Some(PathBuf::from(crate::xdg::expand_tilde(p)));
        }
        let cfg = crate::xdg::config_home()?;
        for c in [cfg.join("spotcrab/config.rasi"), cfg.join("rofi/config.rasi")] {
            if c.is_file() {
                return Some(c);
            }
        }
        None
    }

    pub fn terminal(&self) -> String {
        if let Some(t) = self.opt("terminal") {
            return t.to_string();
        }
        if let Ok(t) = std::env::var("TERMINAL") {
            if !t.is_empty() {
                return t;
            }
        }
        for t in
            ["kitty", "foot", "alacritty", "wezterm", "ghostty", "konsole", "gnome-terminal", "xfce4-terminal", "xterm"]
        {
            if crate::launch::which(t).is_some() {
                return t.to_string();
            }
        }
        "xterm".to_string()
    }

    /// Dump the effective configuration as a rasi `configuration {}` block.
    pub fn dump(&self) -> String {
        let mut keys: Vec<&String> = self.vals.keys().collect();
        keys.sort();
        let mut out = String::from("configuration {\n");
        for k in keys {
            let v = &self.vals[k];
            if k.contains('.') || ["dmenu", "dump", "e", "show", "p", "a", "u", "select"].contains(&k.as_str()) {
                continue;
            }
            let commented = if self.explicit.contains(k) { "" } else { "/* " };
            let close = if commented.is_empty() { "" } else { " */" };
            let val = match kind_of(k) {
                Some(Kind::Bool) => v.clone(),
                _ => format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")),
            };
            out.push_str(&format!("    {commented}{k}: {val};{close}\n"));
        }
        out.push_str("}\n");
        out
    }
}

/// Things requested on the command line that are not plain options.
#[derive(Debug, Default)]
pub struct Cli {
    pub help: bool,
    pub version: bool,
    pub dump_config: bool,
    pub dump_theme: bool,
    pub list_themes: bool,
    pub config_file: Option<String>,
    pub no_config: bool,
    /// Options in command line order (already canonicalised).
    pub opts: Vec<(String, String)>,
    pub theme_strs: Vec<String>,
}

pub fn parse_cli(args: &[String]) -> Result<Cli, String> {
    let mut cli = Cli::default();
    let mut i = 0;
    while i < args.len() {
        let raw = &args[i];
        i += 1;
        let name = raw.trim_start_matches('-');
        if !raw.starts_with('-') || name.is_empty() {
            return Err(format!("unexpected argument: {raw}"));
        }
        match name {
            "h" | "help" => {
                cli.help = true;
                continue;
            }
            "v" | "version" => {
                cli.version = true;
                continue;
            }
            "dump-config" => {
                cli.dump_config = true;
                continue;
            }
            "dump-theme" => {
                cli.dump_theme = true;
                continue;
            }
            "list-themes" => {
                cli.list_themes = true;
                continue;
            }
            "no-config" => {
                cli.no_config = true;
                continue;
            }
            "i" => {
                cli.opts.push(("case-sensitive".into(), "false".into()));
                continue;
            }
            _ => {}
        }
        let mut take_value = |cli: &mut Cli| -> Result<String, String> {
            if i < args.len() {
                i += 1;
                Ok(args[i - 1].clone())
            } else {
                let _ = cli;
                Err(format!("option -{name} requires a value"))
            }
        };
        if name == "config" {
            cli.config_file = Some(take_value(&mut cli)?);
            continue;
        }
        if name == "theme-str" {
            let v = take_value(&mut cli)?;
            cli.theme_strs.push(v);
            continue;
        }
        let canon = canonical(name);
        match kind_of(canon) {
            Some(Kind::Bool) => cli.opts.push((canon.to_string(), "true".into())),
            Some(Kind::Str) => {
                let v = take_value(&mut cli)?;
                cli.opts.push((canon.to_string(), v));
            }
            None => {
                if let Some(base) = canon.strip_prefix("no-") {
                    let base = canonical(base);
                    if kind_of(base) == Some(Kind::Bool) {
                        cli.opts.push((base.to_string(), "false".into()));
                        continue;
                    }
                }
                eprintln!("spotcrab: warning: unknown option -{name}");
                // Unknown option: swallow a following value if it does not look like an option.
                if i < args.len() && !args[i].starts_with('-') {
                    i += 1;
                }
            }
        }
    }
    Ok(cli)
}

pub const HELP: &str = "\
spotcrab - a rofi rewrite in Rust (Wayland)

Usage:
  spotcrab -show MODE [-modes LIST] [options]
  command | spotcrab -dmenu [dmenu options]
  spotcrab -e MESSAGE

Modes: drun, run, window, ssh, filebrowser, combi, keys, or a script
       (\"name:/path/to/script\" in -modes).

General options:
  -modes LIST          Enabled modes, comma separated (alias -modi)
  -show MODE           Mode to show first
  -theme NAME|FILE     Theme to use (.rasi)
  -theme-str STRING    Extra theme snippet, e.g. 'window { width: 40%; }'
  -config FILE         Config file (default ~/.config/spotcrab/config.rasi,
                       falls back to ~/.config/rofi/config.rasi)
  -no-config           Ignore the config file
  -font \"Family 12\"    Font
  -terminal CMD        Terminal used by run/ssh/drun Terminal=true
  -matching METHOD     normal | fuzzy | regex | glob | prefix
  -[no-]sort           Sort matches by score
  -[no-]show-icons     Show icons
  -icon-theme NAME     Icon theme (default: GTK setting, then hicolor)
  -[no-]case-sensitive Case sensitive matching (-i: insensitive)
  -filter STRING       Pre-set the filter
  -mesg STRING         Show a message box
  -monitor NAME|INDEX  Output to show on
  -location 0-8        Window location (0 = center, 1 = north-west, ...)
  -xoffset / -yoffset  Window offset in pixels
  -lines N / -l N      Number of rows
  -columns N           Number of columns
  -width W             Window width (px, %, em)
  -kb-<action> KEYS    Key binding override, e.g. -kb-row-up \"Up,Control+k\"
  -display-<mode> STR  Prompt text for a mode
  -replace             Replace an already running instance
  -dump-config         Print the effective configuration
  -dump-theme          Print the effective theme
  -list-themes         List installed themes
  -e MESSAGE           Show a message and exit

dmenu options:
  -p PROMPT -l LINES -i -mesg MSG -format FMT (s,i,d,q,f,F,p)
  -sep CHAR -selected-row N -select STR -a ROWS -u ROWS
  -no-custom -only-match -password -multi-select -markup-rows
  -display-columns N -display-column-separator SEP -dump -sync

Exit codes: 0 accept, 1 cancel, 10-28 custom keys (kb-custom-1..19).
";

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn cli_parsing() {
        let cli = parse_cli(&s(&[
            "-show",
            "drun",
            "-modi",
            "drun,run",
            "-no-show-icons",
            "-i",
            "-l",
            "5",
            "-theme-str",
            "a{}",
            "-kb-row-up",
            "Up",
            "-display-drun",
            "Apps",
        ]))
        .unwrap();
        let m: HashMap<_, _> = cli.opts.iter().cloned().collect();
        assert_eq!(m["show"], "drun");
        assert_eq!(m["modes"], "drun,run");
        assert_eq!(m["show-icons"], "false");
        assert_eq!(m["case-sensitive"], "false");
        assert_eq!(m["lines"], "5");
        assert_eq!(m["kb-row-up"], "Up");
        assert_eq!(m["display-drun"], "Apps");
        assert_eq!(cli.theme_strs, vec!["a{}"]);
    }
}
