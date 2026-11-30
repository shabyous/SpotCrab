//! `drun`: launch applications from desktop entries.

use std::collections::HashMap;

use super::{Accept, Action, Mode, Platform, Selection};
use crate::config::Config;
use crate::desktop::{self, DesktopEntry};
use crate::entry::Entry;
use crate::history::History;
use crate::launch::{self, ExecCtx, Spawn};
use crate::markup;

struct Item {
    app: usize,
    action: Option<usize>,
}

pub struct Drun {
    display_format: String,
    match_fields: Vec<String>,
    categories: Vec<String>,
    exclude: Vec<String>,
    show_actions: bool,
    terminal: String,
    shell_tpl: String,
    url_launcher: String,
    launch_prefix: String,
    apps: Vec<DesktopEntry>,
    items: Vec<Item>,
    entries: Vec<Entry>,
    history: History,
}

impl Drun {
    pub fn new(cfg: &Config) -> Drun {
        let list = |k: &str| -> Vec<String> {
            cfg.get(k).split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect()
        };
        Drun {
            display_format: cfg.get("drun-display-format").to_string(),
            match_fields: list("drun-match-fields"),
            categories: list("drun-categories"),
            exclude: list("drun-exclude"),
            show_actions: cfg.bool("drun-show-actions"),
            terminal: cfg.terminal(),
            shell_tpl: cfg.get("run-shell-command").to_string(),
            url_launcher: cfg.get("drun-url-launcher").to_string(),
            launch_prefix: cfg.get("launch-prefix").to_string(),
            apps: Vec::new(),
            items: Vec::new(),
            entries: Vec::new(),
            history: History::load(
                "drun",
                !cfg.bool("disable-history"),
                cfg.int("max-history-size").unwrap_or(25).max(1) as usize,
            ),
        }
    }

    fn key(&self, it: &Item) -> String {
        let app = &self.apps[it.app];
        match it.action {
            Some(a) => format!("{}:{}", app.id, app.actions[a].id),
            None => app.id.clone(),
        }
    }

    fn rebuild(&mut self) {
        let desktops = crate::xdg::current_desktops();
        let mut items = Vec::new();
        for (i, app) in self.apps.iter().enumerate() {
            if !app.visible(&desktops) {
                continue;
            }
            if self.exclude.iter().any(|x| app.id.to_lowercase() == *x || app.name.to_lowercase() == *x) {
                continue;
            }
            if !self.categories.is_empty()
                && !app.categories.iter().any(|c| self.categories.contains(&c.to_lowercase()))
            {
                continue;
            }
            items.push(Item { app: i, action: None });
            if self.show_actions {
                for a in 0..app.actions.len() {
                    items.push(Item { app: i, action: Some(a) });
                }
            }
        }
        // History first, then alphabetical.
        let keys: Vec<String> = items.iter().map(|it| self.key(it)).collect();
        let mut order: Vec<usize> = (0..items.len()).collect();
        order.sort_by(|&a, &b| {
            let ra = self.history.rank(&keys[a]);
            let rb = self.history.rank(&keys[b]);
            rb.cmp(&ra).then_with(|| {
                let na = self.apps[items[a].app].name.to_lowercase();
                let nb = self.apps[items[b].app].name.to_lowercase();
                na.cmp(&nb).then(items[a].action.cmp(&items[b].action))
            })
        });
        let mut sorted = Vec::with_capacity(items.len());
        let mut slots: Vec<Option<Item>> = items.into_iter().map(Some).collect();
        for i in order {
            sorted.push(slots[i].take().unwrap());
        }
        self.items = sorted;
        self.entries = self.items.iter().enumerate().map(|(idx, it)| self.make_entry(idx, it)).collect();
    }

    fn make_entry(&self, idx: usize, it: &Item) -> Entry {
        let app = &self.apps[it.app];
        let (name, icon) = match it.action {
            Some(a) => {
                let act = &app.actions[a];
                (format!("{} › {}", app.name, act.name), act.icon.clone().or_else(|| app.icon.clone()))
            }
            None => (app.name.clone(), app.icon.clone()),
        };
        let mut vars: HashMap<&str, String> = HashMap::new();
        vars.insert("name", markup::escape(&name));
        vars.insert("generic", markup::escape(app.generic.as_deref().unwrap_or("")));
        vars.insert("comment", markup::escape(app.comment.as_deref().unwrap_or("")));
        vars.insert("exec", markup::escape(app.exec.as_deref().unwrap_or("")));
        vars.insert("categories", markup::escape(&app.categories.join(", ")));
        vars.insert("keywords", markup::escape(&app.keywords.join(", ")));
        vars.insert("url", markup::escape(app.url.as_deref().unwrap_or("")));
        // Do not repeat the generic name when it equals the name.
        if app.generic.as_deref().map(|g| g.eq_ignore_ascii_case(&app.name)).unwrap_or(false) {
            vars.insert("generic", String::new());
        }
        let shown = launch::expand_template(&self.display_format, &vars);
        let display = markup::parse(shown.trim()).unwrap_or_else(|| markup::Styled::plain(name.clone()));
        let mut meta = Vec::new();
        for f in &self.match_fields {
            match f.as_str() {
                "name" => meta.push(name.clone()),
                "generic" => meta.extend(app.generic.clone()),
                "exec" => meta.extend(app.exec.clone()),
                "categories" => meta.push(app.categories.join(" ")),
                "keywords" => meta.push(app.keywords.join(" ")),
                "comment" => meta.extend(app.comment.clone()),
                "all" => {
                    meta.extend(app.generic.clone());
                    meta.extend(app.exec.clone());
                    meta.push(app.categories.join(" "));
                    meta.push(app.keywords.join(" "));
                    meta.extend(app.comment.clone());
                }
                _ => {}
            }
        }
        Entry { display, meta: meta.join(" "), icon, id: idx, ..Default::default() }
    }

    fn launch(&self, it: &Item, force_terminal: bool) -> Result<(), String> {
        let app = &self.apps[it.app];
        if it.action.is_none() {
            if let Some(url) = &app.url {
                let mut argv = launch::split_words(&self.url_launcher);
                argv.push(url.clone());
                return Spawn::new(argv).run().map_err(|e| e.to_string());
            }
        }
        let (exec, icon) = match it.action {
            Some(a) => (app.actions[a].exec.as_deref().or(app.exec.as_deref()), app.actions[a].icon.as_deref()),
            None => (app.exec.as_deref(), app.icon.as_deref()),
        };
        let exec = exec.ok_or("entry has no Exec")?;
        let ctx =
            ExecCtx { icon: icon.or(app.icon.as_deref()), name: &app.name, desktop_file: Some(&app.path), uris: &[] };
        let mut argv = launch::parse_exec(exec, &ctx);
        if argv.is_empty() {
            return Err("empty Exec".into());
        }
        if app.terminal || force_terminal {
            let cmd = argv.iter().map(|a| launch::shell_quote(a)).collect::<Vec<_>>().join(" ");
            let mut vars = HashMap::new();
            vars.insert("terminal", self.terminal.clone());
            vars.insert("cmd", cmd);
            argv = launch::split_words(&launch::expand_template(&self.shell_tpl, &vars));
        }
        let mut sp = Spawn::new(argv).with_prefix(&self.launch_prefix);
        if let Some(wd) = &app.workdir {
            sp.cwd = Some(crate::xdg::expand_tilde(wd).into());
        }
        sp.run().map_err(|e| format!("failed to launch {}: {e}", app.name))
    }
}

impl Mode for Drun {
    fn name(&self) -> &str {
        "drun"
    }

    fn display_name(&self) -> String {
        "drun".into()
    }

    fn init(&mut self, _p: &mut dyn Platform) {
        self.apps = desktop::load_all();
        self.rebuild();
    }

    fn entries(&self) -> &[Entry] {
        &self.entries
    }

    fn accept(&mut self, a: Accept, _p: &mut dyn Platform) -> Action {
        match a.sel {
            Selection::Entry(i) => {
                let Some(it) = self.items.get(i) else { return Action::None };
                let key = self.key(it);
                match self.launch(it, a.alt) {
                    Ok(()) => {
                        self.history.bump(&key);
                        Action::Exit(0)
                    }
                    Err(e) => Action::Error(e),
                }
            }
            Selection::Custom => {
                if a.input.trim().is_empty() {
                    return Action::None;
                }
                match Spawn::shell(&a.input).with_prefix(&self.launch_prefix).run() {
                    Ok(()) => Action::Exit(0),
                    Err(e) => Action::Error(e.to_string()),
                }
            }
        }
    }

    fn delete(&mut self, idx: usize, _p: &mut dyn Platform) -> Action {
        let Some(it) = self.items.get(idx) else { return Action::None };
        let key = self.key(it);
        self.history.remove(&key);
        self.rebuild();
        Action::Reload { clear_input: false }
    }
}
