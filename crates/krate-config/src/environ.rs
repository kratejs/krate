//! Project `.env` loading and environment modes (Go internal/environ).
//! Precedence (increasing): `.env`, `.env.<mode>`, `.env.local`,
//! `.env.<mode>.local`. The shell environment always wins over files.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

/// The shell environment, where .env files are read from and what was
/// loaded. The shell is a snapshot, so a CLI flag can set a variable (such as
/// KRATE_ENV for --mode) without changing the process environment.
#[derive(Debug, Clone, Default)]
pub struct Environ {
    /// The shell environment.
    pub shell: BTreeMap<String, String>,
    /// envDir: read .env files here instead of the project root.
    pub dir: Option<String>,
    /// Mode of the most recent load.
    pub loaded_mode: Option<String>,
    /// Logs which files were loaded (never values).
    pub verbose: bool,
}

impl Environ {
    /// A snapshot of the process environment.
    pub fn from_process() -> Self {
        let mut shell = BTreeMap::new();
        for (k, v) in std::env::vars_os() {
            let k = k.to_string_lossy().into_owned();
            if !k.is_empty() {
                shell.insert(k, v.to_string_lossy().into_owned());
            }
        }
        Environ {
            shell,
            ..Default::default()
        }
    }

    /// Sets a shell variable (Go's os.Setenv in the CLI).
    pub fn set_shell(&mut self, key: &str, value: &str) {
        self.shell.insert(key.to_string(), value.to_string());
    }

    fn getenv(&self, key: &str) -> String {
        self.shell.get(key).cloned().unwrap_or_default()
    }

    /// The environment mode: KRATE_ENV, then NODE_ENV, then the default.
    pub fn mode(&self, default_mode: &str) -> String {
        for key in ["KRATE_ENV", "NODE_ENV"] {
            let v = self.getenv(key);
            if !v.is_empty() {
                return v;
            }
        }
        default_mode.to_string()
    }

    /// Reads the project's .env files for mode and returns the merged values.
    pub fn load(&mut self, root: &str, mode: &str) -> Result<BTreeMap<String, String>, String> {
        self.loaded_mode = Some(mode.to_string());
        let root = self.dir.clone().unwrap_or_else(|| root.to_string());
        let mut merged = BTreeMap::new();
        let files = [
            ".env".to_string(),
            format!(".env.{mode}"),
            ".env.local".to_string(),
            format!(".env.{mode}.local"),
        ];
        for rel in &files {
            let path = Path::new(&root).join(rel);
            let data = match krate_jseval::read_regular(&path) {
                Ok(d) => d,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    return Err(format!(
                        "reading {rel}: {}",
                        crate::load::go_io_error("open", &path.to_string_lossy(), &e)
                    ));
                }
            };
            if self.verbose {
                krate_diag::errln!("env: loaded {rel}");
            }
            self.parse(&String::from_utf8_lossy(&data), &mut merged);
        }
        Ok(merged)
    }

    /// Go's environ.Merge: the shell environment overlaid with the files
    /// (shell wins), plus NODE_ENV when the shell does not set it.
    pub fn merge(&self, files: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut out = self.shell.clone();
        for (k, v) in files {
            out.entry(k.clone()).or_insert_with(|| v.clone());
        }
        if out.get("NODE_ENV").is_none_or(String::is_empty) {
            let m = self
                .loaded_mode
                .clone()
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| self.mode("production"));
            let v = if m == "development" {
                "development"
            } else {
                "production"
            };
            out.insert("NODE_ENV".into(), v.into());
        }
        out
    }
}

static EXPAND_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}|\$([A-Za-z_][A-Za-z0-9_]*)").expect("regex")
});

/// strings.TrimSpace (ASCII and Unicode white space).
fn go_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace())
}

impl Environ {
    /// Applies one file's KEY=VALUE lines onto merged; shell variables win.
    fn parse(&self, data: &str, merged: &mut BTreeMap<String, String>) {
        for line in data.split('\n') {
            let mut line = go_trim(line);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("export ") {
                line = go_trim(rest);
            }
            let Some(eq) = line.find('=') else { continue };
            let key = go_trim(&line[..eq]);
            if key.is_empty() || self.shell.contains_key(key) {
                continue;
            }
            let v = self.parse_value(go_trim(&line[eq + 1..]), merged);
            merged.insert(key.to_string(), v);
        }
    }

    fn parse_value(&self, raw: &str, merged: &BTreeMap<String, String>) -> String {
        if raw.is_empty() {
            return String::new();
        }
        let b = raw.as_bytes();
        match b[0] {
            b'\'' => {
                if b.len() >= 2 && b[b.len() - 1] == b'\'' {
                    raw[1..raw.len() - 1].to_string()
                } else {
                    raw.to_string()
                }
            }
            b'"' => {
                if b.len() >= 2 && b[b.len() - 1] == b'"' {
                    self.expand(&raw[1..raw.len() - 1], merged)
                } else {
                    raw.to_string()
                }
            }
            _ => {
                let raw = match raw.find(" #") {
                    Some(i) => go_trim(&raw[..i]),
                    None => raw,
                };
                self.expand(raw, merged)
            }
        }
    }

    fn expand(&self, s: &str, merged: &BTreeMap<String, String>) -> String {
        EXPAND_RE
            .replace_all(s, |c: &regex::Captures<'_>| {
                let name = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
                if let Some(v) = merged.get(name) {
                    return v.clone();
                }
                self.getenv(name)
            })
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_values() {
        let mut m = BTreeMap::new();
        Environ::default().parse(
            "# c\nKRATE_T_A=1\nexport KRATE_T_B=\"x $KRATE_T_A\"\nKRATE_T_C='$KRATE_T_A'\nKRATE_T_D=u#v #c\n",
            &mut m,
        );
        assert_eq!(m["KRATE_T_A"], "1");
        assert_eq!(m["KRATE_T_B"], "x 1");
        assert_eq!(m["KRATE_T_C"], "$KRATE_T_A");
        assert_eq!(m["KRATE_T_D"], "u#v");
    }
}
