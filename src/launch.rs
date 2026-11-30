//! Process launching helpers: PATH lookup, command templates, desktop
//! entry `Exec` parsing and fully detached spawning.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn which(cmd: &str) -> Option<PathBuf> {
    if cmd.contains('/') {
        let p = PathBuf::from(crate::xdg::expand_tilde(cmd));
        return is_executable(&p).then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(cmd)).find(|p| is_executable(p))
}

pub fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

/// POSIX-shell-like word splitting (quotes and backslashes, no expansion).
pub fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut have = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                have = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                have = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.peek() {
                            Some(&n @ ('"' | '\\' | '$' | '`')) => {
                                cur.push(n);
                                chars.next();
                            }
                            _ => cur.push('\\'),
                        },
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                have = true;
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() => {
                if have {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            c => {
                have = true;
                cur.push(c);
            }
        }
    }
    if have {
        out.push(cur);
    }
    out
}

/// Quote a string for use inside a shell command line.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Expand rofi style templates: `{key}` is replaced by the value, and
/// `[ ... ]` sections are dropped unless every key inside is non-empty.
pub fn expand_template(tpl: &str, vars: &HashMap<&str, String>) -> String {
    fn subst(s: &str, vars: &HashMap<&str, String>) -> (String, bool) {
        let mut out = String::new();
        let mut all_present = true;
        let mut rest = s;
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            let after = &rest[i + 1..];
            match after.find('}') {
                Some(j) => {
                    let key = &after[..j];
                    match vars.get(key) {
                        Some(v) if !v.is_empty() => out.push_str(v),
                        Some(_) => all_present = false,
                        None => {
                            out.push('{');
                            out.push_str(key);
                            out.push('}');
                        }
                    }
                    rest = &after[j + 1..];
                }
                None => {
                    out.push('{');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        (out, all_present)
    }
    let mut out = String::new();
    let mut rest = tpl;
    while let Some(i) = rest.find('[') {
        let (head, _) = subst(&rest[..i], vars);
        out.push_str(&head);
        let after = &rest[i + 1..];
        match after.find(']') {
            Some(j) => {
                let (inner, ok) = subst(&after[..j], vars);
                if ok {
                    out.push_str(&inner);
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(&subst(rest, vars).0);
    out
}

pub struct Spawn {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
}

impl Spawn {
    pub fn new(argv: Vec<String>) -> Spawn {
        Spawn { argv, env: Vec::new(), cwd: None }
    }

    pub fn shell(cmd: &str) -> Spawn {
        Spawn::new(vec!["sh".into(), "-c".into(), cmd.to_string()])
    }

    /// Prepend a launch prefix such as `uwsm app --` or `systemd-run --user --scope`.
    pub fn with_prefix(mut self, prefix: &str) -> Spawn {
        let p = split_words(prefix);
        if !p.is_empty() {
            let mut v = p;
            v.extend(self.argv);
            self.argv = v;
        }
        self
    }

    /// Start the process in its own session, detached from our stdio.
    pub fn run(self) -> std::io::Result<()> {
        let Some((prog, args)) = self.argv.split_first() else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "empty command"));
        };
        let mut cmd = Command::new(OsString::from(prog));
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        // Do not leak our own single-instance / dmenu state into children.
        cmd.env_remove("ROFI_RETV").env_remove("ROFI_INFO").env_remove("ROFI_DATA");
        match &self.cwd {
            Some(d) => {
                cmd.current_dir(d);
            }
            None => {
                if let Some(h) = crate::xdg::home() {
                    cmd.current_dir(h);
                }
            }
        }
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        // Reap in a background thread so we never leave zombies while still running.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

/// Unescape a desktop entry string value (`\s \n \t \r \\`).
pub fn desktop_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(';') => out.push(';'),
                Some(o) => {
                    out.push('\\');
                    out.push(o);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub struct ExecCtx<'a> {
    pub icon: Option<&'a str>,
    pub name: &'a str,
    pub desktop_file: Option<&'a Path>,
    pub uris: &'a [String],
}

/// Parse an `Exec=` value (already string-unescaped) into argv, expanding
/// field codes per the Desktop Entry spec.
pub fn parse_exec(exec: &str, ctx: &ExecCtx) -> Vec<String> {
    // 1. split into quoted words following the spec's quoting rules
    let mut words: Vec<(String, bool)> = Vec::new(); // (word, was_quoted)
    let mut cur = String::new();
    let mut have = false;
    let mut quoted = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                have = true;
                quoted = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(n) = chars.next() {
                                cur.push(n);
                            }
                        }
                        c => cur.push(c),
                    }
                }
            }
            ' ' | '\t' => {
                if have {
                    words.push((std::mem::take(&mut cur), quoted));
                    have = false;
                    quoted = false;
                }
            }
            c => {
                have = true;
                cur.push(c);
            }
        }
    }
    if have {
        words.push((cur, quoted));
    }
    // 2. expand field codes
    let mut argv = Vec::new();
    for (w, _quoted) in words {
        match w.as_str() {
            "%f" | "%u" => {
                if let Some(u) = ctx.uris.first() {
                    argv.push(u.clone());
                }
                continue;
            }
            "%F" | "%U" => {
                argv.extend(ctx.uris.iter().cloned());
                continue;
            }
            "%i" => {
                if let Some(icon) = ctx.icon {
                    argv.push("--icon".into());
                    argv.push(icon.to_string());
                }
                continue;
            }
            _ => {}
        }
        let mut out = String::new();
        let mut it = w.chars();
        while let Some(c) = it.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match it.next() {
                Some('%') => out.push('%'),
                Some('c') => out.push_str(ctx.name),
                Some('k') => {
                    if let Some(p) = ctx.desktop_file {
                        out.push_str(&p.display().to_string());
                    }
                }
                Some('f') | Some('u') => {
                    if let Some(u) = ctx.uris.first() {
                        out.push_str(u);
                    }
                }
                // %F %U %i %d %D %n %N %v %m inside words, or unknown: dropped
                Some(_) | None => {}
            }
        }
        if !out.is_empty() {
            argv.push(out);
        }
    }
    argv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates() {
        let mut v = HashMap::new();
        v.insert("terminal", "kitty".to_string());
        v.insert("ssh-client", "ssh".to_string());
        v.insert("host", "box".to_string());
        v.insert("port", String::new());
        assert_eq!(expand_template("{terminal} -e {ssh-client} {host} [-p {port}]", &v), "kitty -e ssh box ");
        v.insert("port", "2222".into());
        assert_eq!(expand_template("{terminal} -e {ssh-client} {host} [-p {port}]", &v), "kitty -e ssh box -p 2222");
    }

    #[test]
    fn words() {
        assert_eq!(split_words(r#"a "b c" 'd e' f\ g"#), vec!["a", "b c", "d e", "f g"]);
        assert_eq!(split_words(r#"echo "a \"q\" b""#), vec!["echo", "a \"q\" b"]);
    }

    #[test]
    fn exec_field_codes() {
        let ctx = ExecCtx { icon: Some("firefox"), name: "Firefox", desktop_file: None, uris: &[] };
        assert_eq!(parse_exec("/usr/lib/firefox/firefox %u", &ctx), vec!["/usr/lib/firefox/firefox"]);
        assert_eq!(parse_exec("app %i --name=%c", &ctx), vec!["app", "--icon", "firefox", "--name=Firefox"]);
        assert_eq!(parse_exec(r#"sh -c "echo \"hi\" 100%%""#, &ctx), vec!["sh", "-c", "echo \"hi\" 100%"]);
    }
}
