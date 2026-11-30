//! `ssh`: hosts from ~/.ssh/config, known_hosts and optionally /etc/hosts.

use std::collections::{HashMap, HashSet};

use super::{Accept, Action, Mode, Platform, Selection};
use crate::config::Config;
use crate::entry::Entry;
use crate::history::History;
use crate::launch::{self, Spawn};

struct Host {
    name: String,
    port: Option<String>,
}

pub struct Ssh {
    tpl: String,
    client: String,
    terminal: String,
    parse_hosts: bool,
    parse_known: bool,
    hosts: Vec<Host>,
    entries: Vec<Entry>,
    history: History,
}

impl Ssh {
    pub fn new(cfg: &Config) -> Ssh {
        Ssh {
            tpl: cfg.get("ssh-command").to_string(),
            client: cfg.get("ssh-client").to_string(),
            terminal: cfg.terminal(),
            parse_hosts: cfg.bool("parse-hosts"),
            parse_known: cfg.bool("parse-known-hosts"),
            hosts: Vec::new(),
            entries: Vec::new(),
            history: History::load(
                "ssh",
                !cfg.bool("disable-history"),
                cfg.int("max-history-size").unwrap_or(25).max(1) as usize,
            ),
        }
    }

    fn read_config(path: &std::path::Path, out: &mut Vec<String>, depth: u32) {
        if depth > 4 {
            return;
        }
        let Ok(s) = std::fs::read_to_string(path) else { return };
        for line in s.lines() {
            let line = line.trim();
            let mut parts = line.splitn(2, |c: char| c.is_whitespace() || c == '=');
            let key = parts.next().unwrap_or("").to_ascii_lowercase();
            let val = parts.next().unwrap_or("").trim();
            match key.as_str() {
                "host" => {
                    for h in val.split_whitespace() {
                        if !h.contains(['*', '?', '!']) {
                            out.push(h.to_string());
                        }
                    }
                }
                "include" => {
                    for inc in val.split_whitespace() {
                        let p = crate::xdg::expand_tilde(inc);
                        let p = if p.starts_with('/') {
                            std::path::PathBuf::from(p)
                        } else {
                            crate::xdg::home().unwrap_or_default().join(".ssh").join(p)
                        };
                        // simple glob support for Include ~/.ssh/config.d/*
                        if let Some(dir) = p.to_str().and_then(|s| s.strip_suffix("/*")) {
                            if let Ok(rd) = std::fs::read_dir(dir) {
                                let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
                                files.sort();
                                for f in files {
                                    Self::read_config(&f, out, depth + 1);
                                }
                            }
                        } else {
                            Self::read_config(&p, out, depth + 1);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn scan(&self) -> Vec<Host> {
        let mut seen = HashSet::new();
        let mut hosts = Vec::new();
        let home = crate::xdg::home().unwrap_or_default();
        let mut names = Vec::new();
        Self::read_config(&home.join(".ssh/config"), &mut names, 0);
        for n in names {
            if seen.insert(n.clone()) {
                hosts.push(Host { name: n, port: None });
            }
        }
        if self.parse_known {
            if let Ok(s) = std::fs::read_to_string(home.join(".ssh/known_hosts")) {
                for line in s.lines() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') || line.starts_with('|') || line.starts_with('@') {
                        continue;
                    }
                    let field = line.split_whitespace().next().unwrap_or("");
                    for h in field.split(',') {
                        let (name, port) = if let Some(rest) = h.strip_prefix('[') {
                            match rest.split_once("]:") {
                                Some((n, p)) => (n.to_string(), Some(p.to_string())),
                                None => (rest.trim_end_matches(']').to_string(), None),
                            }
                        } else {
                            (h.to_string(), None)
                        };
                        if name.is_empty() || name.contains(['*', '?']) {
                            continue;
                        }
                        let key = format!("{name}:{}", port.clone().unwrap_or_default());
                        if seen.insert(name.clone()) || (port.is_some() && seen.insert(key)) {
                            hosts.push(Host { name, port });
                        }
                    }
                }
            }
        }
        if self.parse_hosts {
            if let Ok(s) = std::fs::read_to_string("/etc/hosts") {
                for line in s.lines() {
                    let line = line.split('#').next().unwrap_or("");
                    for name in line.split_whitespace().skip(1) {
                        if seen.insert(name.to_string()) {
                            hosts.push(Host { name: name.to_string(), port: None });
                        }
                    }
                }
            }
        }
        hosts
    }

    fn label(h: &Host) -> String {
        match &h.port {
            Some(p) => format!("{}:{}", h.name, p),
            None => h.name.clone(),
        }
    }

    fn rebuild(&mut self) {
        let mut hosts = std::mem::take(&mut self.hosts);
        hosts.sort_by(|a, b| {
            self.history
                .rank(&Self::label(b))
                .cmp(&self.history.rank(&Self::label(a)))
                .then_with(|| a.name.cmp(&b.name))
        });
        self.entries = hosts.iter().enumerate().map(|(i, h)| Entry::new(Self::label(h)).with_id(i)).collect();
        self.hosts = hosts;
    }

    fn connect(&self, host: &str, port: Option<&str>) -> std::io::Result<()> {
        let mut vars = HashMap::new();
        vars.insert("terminal", self.terminal.clone());
        vars.insert("ssh-client", self.client.clone());
        vars.insert("host", host.to_string());
        vars.insert("port", port.unwrap_or("").to_string());
        Spawn::new(launch::split_words(&launch::expand_template(&self.tpl, &vars))).run()
    }
}

impl Mode for Ssh {
    fn name(&self) -> &str {
        "ssh"
    }
    fn display_name(&self) -> String {
        "ssh".into()
    }
    fn init(&mut self, _p: &mut dyn Platform) {
        self.hosts = self.scan();
        self.rebuild();
    }
    fn entries(&self) -> &[Entry] {
        &self.entries
    }
    fn accept(&mut self, a: Accept, _p: &mut dyn Platform) -> Action {
        let (host, port, key) = match a.sel {
            Selection::Entry(i) => match self.hosts.get(i) {
                Some(h) => (h.name.clone(), h.port.clone(), Self::label(h)),
                None => return Action::None,
            },
            Selection::Custom => {
                let t = a.input.trim().to_string();
                if t.is_empty() {
                    return Action::None;
                }
                (t.clone(), None, t)
            }
        };
        match self.connect(&host, port.as_deref()) {
            Ok(()) => {
                self.history.bump(&key);
                Action::Exit(0)
            }
            Err(e) => Action::Error(e.to_string()),
        }
    }
    fn delete(&mut self, idx: usize, _p: &mut dyn Platform) -> Action {
        if let Some(h) = self.hosts.get(idx) {
            let k = Self::label(h);
            self.history.remove(&k);
            self.rebuild();
        }
        Action::Reload { clear_input: false }
    }
}
