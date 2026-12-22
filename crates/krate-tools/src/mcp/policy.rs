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

/// How many requests one HTTP client may send per window.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct RateLimitPolicy {
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub requests: i64,
    #[serde(default, rename = "windowSeconds")]
    pub window_seconds: i64,
}

/// Which project paths the MCP tools may touch, from `.krate/mcp.json`
/// (Go's mcp.Policy). With no file, every project file but a small set of
/// sensitive paths is readable and writable.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Policy {
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
    #[serde(default, rename = "readOnly")]
    pub read_only: Vec<String>,
    #[serde(default, rename = "writeRoots")]
    pub write_roots: Vec<String>,
    #[serde(default, rename = "maxFileBytes")]
    pub max_file_bytes: i64,
    #[serde(default, rename = "maxBatchFiles")]
    pub max_batch_files: i64,
    #[serde(default, rename = "allowBinary")]
    pub allow_binary: bool,
    #[serde(default, rename = "readOnlyMode")]
    pub read_only_mode: bool,
    #[serde(default, rename = "allowTasks")]
    pub allow_tasks: Vec<String>,
    #[serde(default)]
    pub tools: String,
    #[serde(default, rename = "auditLog")]
    pub audit_log: String,
    #[serde(default, rename = "rateLimit")]
    pub rate_limit: Option<RateLimitPolicy>,
    #[serde(default, rename = "allowedHosts")]
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub redact: Vec<String>,
    #[serde(skip)]
    root: String,
    #[serde(skip)]
    pub loaded: bool,
    #[serde(skip)]
    invalid: bool,
}

const NOT_PERMITTED: &str = "is not permitted";
const DEFAULT_AUDIT_LOG: &str = ".krate/mcp-audit.jsonl";

const BINARY_EXTENSIONS: &[&str] = &[
    ".avif", ".br", ".eot", ".gif", ".gz", ".ico", ".jpeg", ".jpg", ".mp3", ".mp4", ".ogg", ".otf",
    ".pdf", ".png", ".tar", ".ttf", ".wasm", ".wav", ".webm", ".webp", ".woff", ".woff2", ".zip",
];

pub fn is_binary_path(rel: &str) -> bool {
    let ext = krate_config::paths::ext(rel).to_ascii_lowercase();
    BINARY_EXTENSIONS.contains(&ext.as_str())
}

/// Go's strconvQuote (json.Marshal of a string).
pub fn quote(s: &str) -> String {
    super::super::migrate::go_json_indent(&s)
}

impl Policy {
    /// `<root>/.krate/mcp.json`, or the default; a malformed file fails
    /// closed.
    pub fn load(root: &Path) -> Policy {
        let root_s = root.to_string_lossy().into_owned();
        match std::fs::read_to_string(root.join(".krate/mcp.json")) {
            Err(_) => Policy {
                root: root_s,
                ..Default::default()
            },
            Ok(text) => match serde_json::from_str::<Policy>(&text) {
                Ok(mut p) => {
                    p.root = root_s;
                    p.loaded = true;
                    p
                }
                Err(_) => Policy {
                    root: root_s,
                    invalid: true,
                    ..Default::default()
                },
            },
        }
    }

    /// Whether the policy file failed to parse.
    pub fn is_invalid(&self) -> bool {
        self.invalid
    }

    /// The audit log path, or "" when audit logging is off.
    pub fn audit_log_path(&self) -> String {
        if self.invalid {
            return DEFAULT_AUDIT_LOG.into();
        }
        match self.audit_log.trim().to_lowercase().as_str() {
            "off" | "false" | "none" | "disabled" => return String::new(),
            "" => return DEFAULT_AUDIT_LOG.into(),
            _ => {}
        }
        let rel = normalize(&self.audit_log);
        if Path::new(&self.audit_log).is_absolute()
            || rel.is_empty()
            || rel.starts_with("../")
            || rel == ".."
        {
            return DEFAULT_AUDIT_LOG.into();
        }
        rel
    }

    /// The request budget per client (0 disables rate limiting).
    pub fn rate_limit(&self) -> (i64, std::time::Duration) {
        let (mut limit, mut seconds) = (120, 60);
        if let Some(r) = &self.rate_limit {
            if r.disabled {
                return (0, std::time::Duration::ZERO);
            }
            if r.requests > 0 {
                limit = r.requests;
            }
            if r.window_seconds > 0 {
                seconds = r.window_seconds;
            }
        }
        (limit, std::time::Duration::from_secs(seconds as u64))
    }

    /// Whether an HTTP Host header may reach the MCP handler.
    pub fn allows_host(&self, hostport: &str) -> bool {
        let host = match hostport.rsplit_once(':') {
            Some((h, p))
                if !p.is_empty()
                    && p.bytes().all(|b| b.is_ascii_digit())
                    && (!h.contains(':') || h.starts_with('[')) =>
            {
                h
            }
            _ => hostport,
        };
        let host = host.trim_matches(['[', ']']);
        if host.is_empty()
            || host.eq_ignore_ascii_case("localhost")
            || host == "127.0.0.1"
            || host == "::1"
        {
            return true;
        }
        self.allowed_hosts
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .any(|a| {
                a.eq_ignore_ascii_case(hostport)
                    || a.trim_matches(['[', ']']).eq_ignore_ascii_case(host)
            })
    }

    /// Whether rel is refused for reading and writing (a symlink is judged
    /// by its own name and by its target).
    pub fn denied(&self, rel: &str) -> bool {
        if self.denied_lexical(rel) {
            return true;
        }
        let alias = self.alias_of(rel);
        !alias.is_empty() && self.denied_lexical(&alias)
    }

    fn denied_lexical(&self, rel: &str) -> bool {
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

    /// Whether rel may be written.
    pub fn writable(&self, rel: &str) -> bool {
        if !self.writable_lexical(rel) {
            return false;
        }
        let alias = self.alias_of(rel);
        alias.is_empty() || self.writable_lexical(&alias)
    }

    fn writable_lexical(&self, rel: &str) -> bool {
        if self.read_only_mode || self.denied_lexical(rel) {
            return false;
        }
        let rel = normalize(rel);
        if !self.allow_binary && is_binary_path(&rel) {
            return false;
        }
        if self.read_only.iter().any(|p| glob_match_fold(p, &rel))
            || DEFAULT_WRITE_DENIED
                .iter()
                .any(|p| glob_match_fold(p, &rel))
        {
            return false;
        }
        self.write_roots.is_empty() || self.within_write_roots(&rel)
    }

    fn within_write_roots(&self, rel: &str) -> bool {
        let rel = normalize(rel);
        self.write_roots.iter().any(|root| {
            let root = normalize(root);
            let root = root.trim_matches('/');
            if root.is_empty() || root == "." {
                return true;
            }
            if root.contains(['*', '?', '[']) {
                return glob_match(root, &rel);
            }
            rel == root || rel.starts_with(&format!("{root}/"))
        })
    }

    /// Why a path is denied, in Go's words.
    pub fn denied_reason(&self, rel: &str) -> String {
        let reason = self.reason_lexical(rel);
        if reason == NOT_PERMITTED {
            let alias = self.alias_of(rel);
            if !alias.is_empty() {
                let r = self.reason_lexical(&alias);
                if r != NOT_PERMITTED {
                    return format!("is a link to {alias}, which {r}");
                }
            }
        }
        reason
    }

    fn reason_lexical(&self, rel: &str) -> String {
        if self.invalid {
            return "the project policy file is malformed; fix .krate/mcp.json".into();
        }
        if self.read_only_mode {
            return "is read-only because the project policy enables readOnlyMode".into();
        }
        let rel = normalize(rel);
        if !self.allow_binary && is_binary_path(&rel) {
            return "is a binary file; set allowBinary in .krate/mcp.json to permit writing it"
                .into();
        }
        if let Some(p) = self.deny.iter().find(|p| glob_match_fold(p, &rel)) {
            return format!("matches the project deny rule {}", quote(p));
        }
        if let Some(p) = DEFAULT_DENIED.iter().find(|p| glob_match_fold(p, &rel)) {
            return format!(
                "is a protected path ({}); add it to allow in .krate/mcp.json to permit access",
                quote(p)
            );
        }
        if self.read_only.iter().any(|p| glob_match_fold(p, &rel)) {
            return "is marked read-only in .krate/mcp.json".into();
        }
        if let Some(p) = DEFAULT_WRITE_DENIED
            .iter()
            .find(|p| glob_match_fold(p, &rel))
        {
            return format!(
                "is a generated or output path ({}) and cannot be edited",
                quote(p)
            );
        }
        if !self.write_roots.is_empty() && !self.within_write_roots(&rel) {
            return "is outside writeRoots in .krate/mcp.json".into();
        }
        NOT_PERMITTED.into()
    }

    /// The project-relative path rel names once symlinks resolve ("" when
    /// it is the same path or does not resolve).
    fn alias_of(&self, rel: &str) -> String {
        if self.root.is_empty() || rel.is_empty() {
            return String::new();
        }
        let Ok(root_real) = krate_diag::paths::canonicalize(&self.root) else {
            return String::new();
        };
        let abs = root_real.join(normalize(rel));
        let Some(real) = eval_deepest(&abs) else {
            return String::new();
        };
        let Ok(back) = real.strip_prefix(&root_real) else {
            return String::new();
        };
        let back = back.to_string_lossy().replace('\\', "/");
        if back.is_empty() || back == "." || back == normalize(rel) {
            return String::new();
        }
        back
    }
}

/// Resolves symlinks in the longest existing prefix of p, keeping the rest.
fn eval_deepest(p: &Path) -> Option<std::path::PathBuf> {
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut probe = p.to_path_buf();
    loop {
        if let Ok(real) = krate_diag::paths::canonicalize(&probe) {
            let mut out = real;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return Some(out);
        }
        let name = probe.file_name()?.to_owned();
        rest.push(name);
        if !probe.pop() {
            return None;
        }
    }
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
                    Some('^') => (true, &class[1..]),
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

/// Go's normalizeRel: slashes, without a leading "./".
pub fn normalize(rel: &str) -> String {
    let r = rel.replace('\\', "/");
    r.strip_prefix("./").unwrap_or(&r).to_owned()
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
