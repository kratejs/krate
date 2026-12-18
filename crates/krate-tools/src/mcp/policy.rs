//! The MCP file policy: what agents may read and write. Credentials and
//! VCS state are always denied unless `.krate/mcp.json` allows them; build
//! output and dependencies are never written.

use std::path::Path;

const DEFAULT_DENIED: &[&str] = &[
    ".env",
    ".env.*",
    "*.env",
    ".envrc",
    ".dev.vars",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "*.jks",
    "*.keystore",
    "*.p8",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    "credentials.json",
    "service-account*.json",
    ".aws",
    ".aws/**",
    ".docker",
    ".docker/config.json",
    ".git",
    ".git/**",
    ".krate",
    ".krate/**",
    ".krate/mcp.json",
    "*.npmrc",
    "*.pypirc",
    "*.netrc",
];

const DEFAULT_WRITE_DENIED: &[&str] = &[
    "node_modules",
    "node_modules/**",
    "dist",
    "dist/**",
    "build",
    "build/**",
    ".krate",
    ".krate/**",
];

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Policy {
    #[serde(default)]
    pub deny: Vec<String>,
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default, rename = "readOnly")]
    pub read_only: bool,
    #[serde(skip)]
    invalid: bool,
}

impl Policy {
    /// `<root>/.krate/mcp.json`, or the default; a malformed file denies
    /// everything.
    pub fn load(root: &Path) -> Policy {
        match std::fs::read_to_string(root.join(".krate/mcp.json")) {
            Err(_) => Policy::default(),
            Ok(text) => serde_json::from_str(&text).unwrap_or(Policy {
                invalid: true,
                ..Default::default()
            }),
        }
    }

    pub fn denied(&self, rel: &str) -> bool {
        if self.invalid {
            return true;
        }
        let rel = normalize(rel);
        if self.deny.iter().any(|p| glob_match_fold(p, &rel)) {
            return true;
        }
        if self.allow.iter().any(|p| glob_match(p, &rel)) {
            return false;
        }
        DEFAULT_DENIED.iter().any(|p| glob_match_fold(p, &rel))
    }

    pub fn denied_reason(&self, _rel: &str) -> String {
        if self.invalid {
            return "is denied: .krate/mcp.json is not valid JSON".into();
        }
        "matches the MCP deny policy (.krate/mcp.json or the default sensitive-file list)".into()
    }

    pub fn writable(&self, rel: &str) -> bool {
        !self.read_only
            && !self.denied(rel)
            && !DEFAULT_WRITE_DENIED
                .iter()
                .any(|p| glob_match(p, &normalize(rel)))
    }
}

fn normalize(rel: &str) -> String {
    rel.replace('\\', "/")
        .trim_start_matches("./")
        .trim_matches('/')
        .to_owned()
}

/// Go's path.Match for one segment: `*`, `?` and `[...]` classes.
pub fn path_match(pattern: &str, name: &str) -> bool {
    fn m(p: &[char], n: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|i| !n[..i].contains(&'/') && m(&p[1..], &n[i..])),
            Some('?') => !n.is_empty() && n[0] != '/' && m(&p[1..], &n[1..]),
            Some('[') => {
                let Some(close) = p.iter().position(|c| *c == ']') else {
                    return false;
                };
                let Some(&c) = n.first() else { return false };
                let class = &p[1..close];
                let (neg, class) = match class.first() {
                    Some('^' | '!') => (true, &class[1..]),
                    _ => (false, class),
                };
                let mut hit = false;
                let mut i = 0;
                while i < class.len() {
                    if i + 2 < class.len() && class[i + 1] == '-' {
                        hit |= class[i] <= c && c <= class[i + 2];
                        i += 3;
                    } else {
                        hit |= class[i] == c;
                        i += 1;
                    }
                }
                hit != neg && m(&p[close + 1..], &n[1..])
            }
            Some('\\') if p.len() > 1 => n.first() == Some(&p[1]) && m(&p[2..], &n[1..]),
            Some(c) => n.first() == Some(c) && m(&p[1..], &n[1..]),
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    m(&p, &n)
}

fn match_segments(pat: &[&str], name: &[&str]) -> bool {
    let Some(first) = pat.first() else {
        return name.is_empty();
    };
    if *first == "**" {
        return (0..=name.len()).any(|i| match_segments(&pat[1..], &name[i..]));
    }
    let Some(n) = name.first() else {
        return false;
    };
    path_match(first, n) && match_segments(&pat[1..], &name[1..])
}

/// Go's globMatch: `**` across segments; a slash-less pattern also
/// matches the basename or any one segment.
pub fn glob_match(pattern: &str, rel: &str) -> bool {
    let pattern = normalize(pattern);
    let rel = normalize(rel);
    if pattern.is_empty() || rel.is_empty() {
        return false;
    }
    let pat: Vec<&str> = pattern.split('/').collect();
    let name: Vec<&str> = rel.split('/').collect();
    if match_segments(&pat, &name) {
        return true;
    }
    if !pattern.contains('/') {
        return name.iter().any(|seg| path_match(&pattern, seg));
    }
    false
}

pub fn glob_match_fold(pattern: &str, rel: &str) -> bool {
    glob_match(&pattern.to_lowercase(), &rel.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_denies() {
        let p = Policy::default();
        assert!(p.denied(".env"));
        assert!(p.denied("config/.env.local"));
        assert!(p.denied(".git/config"));
        assert!(p.denied("keys/server.PEM"));
        assert!(!p.denied("src/pages/index.tsx"));
        assert!(!p.writable("dist/index.html"));
        assert!(p.writable("src/x.ts"));
    }

    #[test]
    fn globs() {
        assert!(glob_match("src/**/*.tsx", "src/a/b/c.tsx"));
        assert!(glob_match("*.tsx", "src/a.tsx"));
        assert!(!glob_match("src/*.tsx", "src/a/b.tsx"));
        assert!(path_match("[a-c]x", "bx"));
    }
}
