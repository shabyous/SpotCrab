//! Key bindings with rofi's action names and defaults.

use xkbcommon::xkb::{self, Keysym};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Act {
    AcceptEntry,
    AcceptCustom,
    AcceptCustomAlt,
    AcceptAlt,
    Cancel,
    DeleteEntry,
    ModeNext,
    ModePrev,
    ModeComplete,
    RowUp,
    RowDown,
    RowLeft,
    RowRight,
    RowFirst,
    RowLast,
    RowTab,
    RowSelect,
    PagePrev,
    PageNext,
    ElementNext,
    ElementPrev,
    ClearLine,
    MoveFront,
    MoveEnd,
    MoveWordBack,
    MoveWordForward,
    MoveCharBack,
    MoveCharForward,
    RemoveWordBack,
    RemoveWordForward,
    RemoveCharForward,
    RemoveCharBack,
    RemoveToEol,
    RemoveToSol,
    PrimaryPaste,
    SecondaryPaste,
    ToggleCaseSensitivity,
    ToggleSort,
    Custom(u8),
    Select(u8),
}

const CTRL: u8 = 1;
const ALT: u8 = 2;
const SHIFT: u8 = 4;
const SUPER: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

impl Mods {
    fn bits(self) -> u8 {
        ((self.ctrl as u8) * CTRL)
            | ((self.alt as u8) * ALT)
            | ((self.shift as u8) * SHIFT)
            | ((self.logo as u8) * SUPER)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    mods: u8,
    sym: u32,
}

fn base_table() -> Vec<(String, Act, String)> {
    let mut v: Vec<(String, Act, String)> = [
        ("kb-primary-paste", Act::PrimaryPaste, "Control+V,Shift+Insert"),
        ("kb-secondary-paste", Act::SecondaryPaste, "Control+v,Insert"),
        ("kb-clear-line", Act::ClearLine, "Control+w"),
        ("kb-move-front", Act::MoveFront, "Control+a"),
        ("kb-move-end", Act::MoveEnd, "Control+e"),
        ("kb-move-word-back", Act::MoveWordBack, "Alt+b,Control+Left"),
        ("kb-move-word-forward", Act::MoveWordForward, "Alt+f,Control+Right"),
        ("kb-move-char-back", Act::MoveCharBack, "Left,Control+b"),
        ("kb-move-char-forward", Act::MoveCharForward, "Right,Control+f"),
        ("kb-remove-word-back", Act::RemoveWordBack, "Control+Alt+h,Control+BackSpace"),
        ("kb-remove-word-forward", Act::RemoveWordForward, "Control+Alt+d"),
        ("kb-remove-char-forward", Act::RemoveCharForward, "Delete,Control+d"),
        ("kb-remove-char-back", Act::RemoveCharBack, "BackSpace,Shift+BackSpace,Control+h"),
        ("kb-remove-to-eol", Act::RemoveToEol, "Control+k"),
        ("kb-remove-to-sol", Act::RemoveToSol, "Control+u"),
        ("kb-accept-entry", Act::AcceptEntry, "Control+j,Control+m,Return,KP_Enter"),
        ("kb-accept-custom", Act::AcceptCustom, "Control+Return"),
        ("kb-accept-custom-alt", Act::AcceptCustomAlt, "Control+Shift+Return"),
        ("kb-accept-alt", Act::AcceptAlt, "Shift+Return"),
        ("kb-delete-entry", Act::DeleteEntry, "Shift+Delete"),
        ("kb-mode-next", Act::ModeNext, "Shift+Right,Control+Tab"),
        ("kb-mode-previous", Act::ModePrev, "Shift+Left,Control+ISO_Left_Tab"),
        ("kb-mode-complete", Act::ModeComplete, "Control+l"),
        ("kb-row-left", Act::RowLeft, "Control+Page_Up"),
        ("kb-row-right", Act::RowRight, "Control+Page_Down"),
        ("kb-row-up", Act::RowUp, "Up,Control+p"),
        ("kb-row-down", Act::RowDown, "Down,Control+n"),
        ("kb-row-tab", Act::RowTab, ""),
        ("kb-element-next", Act::ElementNext, "Tab"),
        ("kb-element-prev", Act::ElementPrev, "ISO_Left_Tab"),
        ("kb-page-prev", Act::PagePrev, "Page_Up"),
        ("kb-page-next", Act::PageNext, "Page_Down"),
        ("kb-row-first", Act::RowFirst, "Home,KP_Home"),
        ("kb-row-last", Act::RowLast, "End,KP_End"),
        ("kb-row-select", Act::RowSelect, "Control+space"),
        ("kb-toggle-case-sensitivity", Act::ToggleCaseSensitivity, "grave,dead_grave"),
        ("kb-toggle-sort", Act::ToggleSort, "Alt+grave"),
        ("kb-cancel", Act::Cancel, "Escape,Control+g,Control+bracketleft"),
    ]
    .iter()
    .map(|(n, a, d)| (n.to_string(), *a, d.to_string()))
    .collect();
    let custom = [
        "Alt+1",
        "Alt+2",
        "Alt+3",
        "Alt+4",
        "Alt+5",
        "Alt+6",
        "Alt+7",
        "Alt+8",
        "Alt+9",
        "Alt+0",
        "Alt+exclam",
        "Alt+at",
        "Alt+numbersign",
        "Alt+dollar",
        "Alt+percent",
        "Alt+dead_circumflex",
        "Alt+ampersand",
        "Alt+asterisk",
        "Alt+parenleft",
    ];
    for (i, d) in custom.iter().enumerate() {
        v.push((format!("kb-custom-{}", i + 1), Act::Custom(i as u8 + 1), d.to_string()));
    }
    for i in 1..=10u8 {
        v.push((format!("kb-select-{i}"), Act::Select(i), format!("Super+{}", i % 10)));
    }
    v
}

fn lower_letter(sym: u32) -> u32 {
    // Latin-1 uppercase letters map to lowercase by adding 0x20.
    if (0x41..=0x5a).contains(&sym) || (0xc0..=0xde).contains(&sym) && sym != 0xd7 {
        sym + 0x20
    } else {
        sym
    }
}

fn is_upper_letter(sym: u32) -> bool {
    lower_letter(sym) != sym
}

pub fn parse_combo(s: &str) -> Option<Combo> {
    let s = s.trim();
    if s.is_empty() || s.starts_with("Mouse") {
        return None;
    }
    let mut mods = 0u8;
    let parts: Vec<&str> = s.split('+').collect();
    let (key, modifiers) = parts.split_last()?;
    for m in modifiers {
        match m.trim().to_ascii_lowercase().as_str() {
            "control" | "ctrl" => mods |= CTRL,
            "alt" | "mod1" | "meta" => mods |= ALT,
            "shift" => mods |= SHIFT,
            "super" | "mod4" | "logo" | "hyper" | "win" => mods |= SUPER,
            _ => return None,
        }
    }
    let key = key.trim();
    let mut sym = xkb::keysym_from_name(key, xkb::KEYSYM_NO_FLAGS);
    if sym.raw() == 0 {
        sym = xkb::keysym_from_name(key, xkb::KEYSYM_CASE_INSENSITIVE);
    }
    if sym.raw() == 0 {
        return None;
    }
    let mut raw = sym.raw();
    if is_upper_letter(raw) {
        mods |= SHIFT;
        raw = lower_letter(raw);
    }
    Some(Combo { mods, sym: raw })
}

fn shift_consumed(sym: u32) -> bool {
    if sym == 0xfe20 {
        // ISO_Left_Tab
        return true;
    }
    match Keysym::new(sym).key_char() {
        Some(c) => !c.is_alphanumeric() && !c.is_whitespace(),
        None => false,
    }
}

pub struct Bindings {
    list: Vec<(String, Act, Vec<Combo>)>,
}

impl Bindings {
    pub fn from_config(cfg: &crate::config::Config) -> Bindings {
        let mut list: Vec<(String, Act, Vec<Combo>)> = base_table()
            .into_iter()
            .map(|(n, a, d)| {
                let combos = d.split(',').filter_map(parse_combo).collect();
                (n, a, combos)
            })
            .collect();
        // User overrides: replace the action's keys and steal them from other actions.
        let mut overrides: Vec<(String, String)> = cfg
            .with_prefix("kb-")
            .filter(|(k, _)| cfg.is_explicit(k))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        overrides.sort();
        for (name, val) in overrides {
            let combos: Vec<Combo> = val.split(',').filter_map(parse_combo).collect();
            for (n, _, cs) in list.iter_mut() {
                if *n != name {
                    cs.retain(|c| !combos.contains(c));
                }
            }
            match list.iter_mut().find(|(n, _, _)| *n == name) {
                Some(slot) => slot.2 = combos,
                None => eprintln!("spotcrab: warning: unknown key binding {name}"),
            }
        }
        Bindings { list }
    }

    pub fn lookup(&self, sym: Keysym, mods: Mods) -> Option<Act> {
        let raw = sym.raw();
        let ev_sym = lower_letter(raw);
        let ev_mods = mods.bits();
        for (_, act, combos) in &self.list {
            for c in combos {
                if c.sym != ev_sym {
                    continue;
                }
                let mut m = ev_mods;
                if c.mods & SHIFT == 0 && m & SHIFT != 0 && shift_consumed(raw) {
                    m &= !SHIFT;
                }
                if c.mods == m {
                    return Some(*act);
                }
            }
        }
        None
    }

    /// (binding name, keys) pairs for the `keys` mode.
    pub fn describe(&self) -> Vec<(String, String)> {
        self.list
            .iter()
            .map(|(n, _, cs)| {
                let keys: Vec<String> = cs.iter().map(combo_name).collect();
                (n.clone(), keys.join(", "))
            })
            .collect()
    }
}

fn combo_name(c: &Combo) -> String {
    let mut s = String::new();
    if c.mods & CTRL != 0 {
        s.push_str("Control+");
    }
    if c.mods & ALT != 0 {
        s.push_str("Alt+");
    }
    if c.mods & SHIFT != 0 {
        s.push_str("Shift+");
    }
    if c.mods & SUPER != 0 {
        s.push_str("Super+");
    }
    s.push_str(&xkb::keysym_get_name(Keysym::new(c.sym)));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn sym(name: &str) -> Keysym {
        xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS)
    }

    #[test]
    fn default_lookups() {
        let b = Bindings::from_config(&Config::defaults());
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..Default::default() };
        let shift = Mods { shift: true, ..Default::default() };
        let ctrl_shift = Mods { ctrl: true, shift: true, ..Default::default() };
        let alt_shift = Mods { alt: true, shift: true, ..Default::default() };
        assert_eq!(b.lookup(sym("Return"), none), Some(Act::AcceptEntry));
        assert_eq!(b.lookup(sym("Return"), shift), Some(Act::AcceptAlt));
        assert_eq!(b.lookup(sym("Return"), ctrl), Some(Act::AcceptCustom));
        assert_eq!(b.lookup(sym("Return"), ctrl_shift), Some(Act::AcceptCustomAlt));
        assert_eq!(b.lookup(sym("ISO_Left_Tab"), ctrl_shift), Some(Act::ModePrev));
        assert_eq!(b.lookup(sym("ISO_Left_Tab"), shift), Some(Act::ElementPrev));
        assert_eq!(b.lookup(sym("v"), ctrl), Some(Act::SecondaryPaste));
        assert_eq!(b.lookup(sym("V"), ctrl_shift), Some(Act::PrimaryPaste));
        assert_eq!(b.lookup(sym("exclam"), alt_shift), Some(Act::Custom(11)));
        assert_eq!(b.lookup(sym("a"), none), None);
    }

    #[test]
    fn overrides_steal_keys() {
        let mut cfg = Config::defaults();
        cfg.set("kb-row-up", "Up,Control+k");
        cfg.set("kb-remove-to-eol", "");
        let b = Bindings::from_config(&cfg);
        let ctrl = Mods { ctrl: true, ..Default::default() };
        assert_eq!(b.lookup(sym("k"), ctrl), Some(Act::RowUp));
        assert_eq!(b.lookup(sym("p"), ctrl), None);
    }
}
