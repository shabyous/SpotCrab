//! `keys`: list the active key bindings.

use super::{Accept, Action, Mode, Platform};
use crate::config::Config;
use crate::entry::Entry;
use crate::keys::Bindings;

pub struct Keys {
    entries: Vec<Entry>,
}

impl Keys {
    pub fn new(cfg: &Config) -> Keys {
        let b = Bindings::from_config(cfg);
        let mut rows = b.describe();
        rows.retain(|(_, k)| !k.is_empty());
        let w = rows.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
        let entries =
            rows.into_iter().enumerate().map(|(i, (n, k))| Entry::new(format!("{n:<w$}  {k}")).with_id(i)).collect();
        Keys { entries }
    }
}

impl Mode for Keys {
    fn name(&self) -> &str {
        "keys"
    }
    fn display_name(&self) -> String {
        "keys".into()
    }
    fn entries(&self) -> &[Entry] {
        &self.entries
    }
    fn allows_custom(&self) -> bool {
        false
    }
    fn show_icons(&self, _cfg: &Config) -> bool {
        false
    }
    fn accept(&mut self, _a: Accept, _p: &mut dyn Platform) -> Action {
        Action::None
    }
}
