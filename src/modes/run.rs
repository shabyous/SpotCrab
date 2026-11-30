//! `run`: executables from `$PATH` (or `run-list-command`).

use std::collections::{HashMap, HashSet};

use super::{Accept, Action, Mode, Platform, Selection};
use crate::config::Config;
use crate::entry::Entry;
use crate::history::History;
use crate::launch::{self, Spawn};

pub struct Run {
    run_tpl: String,
    shell_tpl: String,
    list_cmd: String,
    terminal: String,
    launch_prefix: String,
    cmds: Vec<String>,
    entries: Vec<Entry>,
    history: History,
}

impl Run {
    pub fn new(cfg: &Config) -> Run {
        Run {
            run_tpl: cfg.get("run-command").to_string(),
            shell_tpl: cfg.get("run-shell-command").to_string(),
            list_cmd: cfg.get("run-list-command").to_string(),
            terminal: cfg.terminal(),
            launch_prefix: cfg.get("launch-prefix").to_string(),
            cmds: Vec::new(),
            entries: Vec::new(),
            history: History::load(
                "run",
                !cfg.bool("disable-history"),
                cfg.int("max-history-size").unwrap_or(25).max(1) as usize,
            ),
        }
    }

    fn scan(&self) -> Vec<String> {
        let mut set = HashSet::new();
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') || set.contains(&name) {
                        continue;
                    }
                    if launch::is_executable(&e.path()) {
                        set.insert(name);
                    }
                }
            }
        }
        if !self.list_cmd.is_empty() {
            if let Ok(out) = std::process::Command::new("sh").arg("-c").arg(&self.list_cmd).output() {
                for l in String::from_utf8_lossy(&out.stdout).lines() {
                    let l = l.trim();
                    if !l.is_empty() {
                        set.insert(l.to_string());
                    }
                }
            }
        }
        set.into_iter().collect()
    }

    fn rebuild(&mut self) {
        let mut cmds = std::mem::take(&mut self.cmds);
        cmds.sort_by(|a, b| self.history.rank(b).cmp(&self.history.rank(a)).then_with(|| a.cmp(b)));
        self.entries = cmds.iter().enumerate().map(|(i, c)| Entry::new(c.clone()).with_id(i)).collect();
        self.cmds = cmds;
    }

    fn exec(&self, cmd: &str, terminal: bool) -> std::io::Result<()> {
        let mut vars = HashMap::new();
        vars.insert("cmd", cmd.to_string());
        vars.insert("terminal", self.terminal.clone());
        if terminal {
            let argv = launch::split_words(&launch::expand_template(&self.shell_tpl, &vars));
            Spawn::new(argv).with_prefix(&self.launch_prefix).run()
        } else {
            // Run through the shell so pipes/arguments typed by the user work.
            Spawn::shell(&launch::expand_template(&self.run_tpl, &vars)).with_prefix(&self.launch_prefix).run()
        }
    }
}

impl Mode for Run {
    fn name(&self) -> &str {
        "run"
    }
    fn display_name(&self) -> String {
        "run".into()
    }
    fn init(&mut self, _p: &mut dyn Platform) {
        self.cmds = self.scan();
        self.rebuild();
    }
    fn entries(&self) -> &[Entry] {
        &self.entries
    }
    fn accept(&mut self, a: Accept, _p: &mut dyn Platform) -> Action {
        let cmd = match a.sel {
            Selection::Entry(i) => match self.cmds.get(i) {
                Some(c) => c.clone(),
                None => return Action::None,
            },
            Selection::Custom => a.input.trim().to_string(),
        };
        if cmd.is_empty() {
            return Action::None;
        }
        match self.exec(&cmd, a.alt) {
            Ok(()) => {
                self.history.bump(&cmd);
                Action::Exit(0)
            }
            Err(e) => Action::Error(format!("{cmd}: {e}")),
        }
    }
    fn delete(&mut self, idx: usize, _p: &mut dyn Platform) -> Action {
        if let Some(c) = self.cmds.get(idx).cloned() {
            self.history.remove(&c);
            self.rebuild();
        }
        Action::Reload { clear_input: false }
    }
    fn complete(&mut self, idx: usize) -> Option<String> {
        self.cmds.get(idx).map(|c| format!("{c} "))
    }
}
