//! `krate mcp install`: writes MCP client config files that start
//! `krate mcp`. Existing files are merged (other servers and keys kept); a
//! file that cannot be merged safely is left alone and the snippet to add
//! is returned instead.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// One client config file.
#[derive(Debug, Clone, Copy)]
pub struct Target {
    pub client: &'static str,
    pub rel_path: &'static str,
    /// The key path to the servers object (unused for TOML).
    pub servers_path: &'static [&'static str],
    pub toml: bool,
    /// Lives under the home directory; written only when named.
    pub user_level: bool,
    /// Written when --client is not given.
    pub default: bool,
    /// "" (no type), "stdio", or "opencode" (one command array).
    pub shape: &'static str,
}

pub const TARGETS: &[Target] = &[
    Target {
        client: "claude",
        rel_path: ".mcp.json",
        servers_path: &["mcpServers"],
        toml: false,
        user_level: false,
        default: true,
        shape: "",
    },
    Target {
        client: "cursor",
        rel_path: ".cursor/mcp.json",
        servers_path: &["mcpServers"],
        toml: false,
        user_level: false,
        default: true,
        shape: "",
    },
    Target {
        client: "vscode",
        rel_path: ".vscode/mcp.json",
        servers_path: &["servers"],
        toml: false,
        user_level: false,
        default: true,
        shape: "stdio",
    },
    Target {
        client: "gemini",
        rel_path: ".gemini/settings.json",
        servers_path: &["mcpServers"],
        toml: false,
        user_level: false,
        default: false,
        shape: "",
    },
    Target {
        client: "opencode",
        rel_path: "opencode.json",
        servers_path: &["mcp", "servers"],
        toml: false,
        user_level: false,
        default: false,
        shape: "opencode",
    },
    Target {
        client: "codex",
        rel_path: ".codex/config.toml",
        servers_path: &[],
        toml: true,
        user_level: false,
        default: false,
        shape: "",
    },
    Target {
        client: "windsurf",
        rel_path: ".codeium/windsurf/mcp_config.json",
        servers_path: &["mcpServers"],
        toml: false,
        user_level: true,
        default: false,
        shape: "",
    },
];

/// The gated task names --allow-tasks accepts.
pub const TASKS: &[&str] = &["dev", "browser", "typecheck", "format", "test"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Created,
    Updated,
    Overwritten,
    Unchanged,
    Conflict,
    Snippet,
}

#[derive(Debug, Clone)]
pub struct InstallResult {
    pub client: &'static str,
    pub rel_path: &'static str,
    pub abs_path: PathBuf,
    pub status: Status,
    pub content: Vec<u8>,
    pub display: String,
    pub snippet: String,
}

/// An install error: optional file, line, col, source line, message, hint.
#[derive(Debug, Clone)]
pub struct InstallError {
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub source: String,
    pub message: String,
    pub hint: String,
}

impl InstallError {
    fn plain(message: String, hint: String) -> Self {
        InstallError {
            file: String::new(),
            line: 0,
            col: 0,
            source: String::new(),
            message,
            hint,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub client: String,
    pub dry_run: bool,
    pub force: bool,
    pub command: String,
    pub args: Vec<String>,
    pub allow_tasks: Vec<String>,
    pub home: Option<PathBuf>,
}

fn client_names() -> String {
    TARGETS
        .iter()
        .map(|t| t.client)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The command a client runs: `npx --no krate mcp` when krate is a project
/// dependency (or not on PATH), `krate mcp` when it is.
pub fn launcher(root: &Path) -> (String, Vec<String>) {
    let npx = || {
        if cfg!(windows) {
            (
                "cmd".to_owned(),
                ["/c", "npx", "--no", "krate", "mcp"]
                    .map(String::from)
                    .to_vec(),
            )
        } else {
            (
                "npx".to_owned(),
                ["--no", "krate", "mcp"].map(String::from).to_vec(),
            )
        }
    };
    if root.join("node_modules/@krate/core/package.json").exists() {
        return npx();
    }
    let on_path = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("krate").is_file()));
    if on_path {
        return ("krate".into(), vec!["mcp".into()]);
    }
    npx()
}

/// --client: empty for the defaults, "all" for every project client, or
/// a comma list (user-level clients only by name).
pub fn select(client: &str) -> Result<Vec<Target>, InstallError> {
    match client {
        "" => return Ok(TARGETS.iter().filter(|t| t.default).copied().collect()),
        "all" => return Ok(TARGETS.iter().filter(|t| !t.user_level).copied().collect()),
        _ => {}
    }
    let mut out: Vec<Target> = Vec::new();
    for name in client.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if out.iter().any(|t| t.client == name) {
            continue;
        }
        let Some(t) = TARGETS.iter().find(|t| t.client == name) else {
            return Err(InstallError::plain(
                format!("unknown MCP client {name:?}"),
                format!("pass --client with {}, or all", client_names()),
            ));
        };
        out.push(*t);
    }
    if out.is_empty() {
        return Err(InstallError::plain(
            "empty --client value".into(),
            format!("pass --client with {}, or all", client_names()),
        ));
    }
    Ok(out)
}

fn normalize_tasks(tasks: &[String]) -> Result<Vec<String>, InstallError> {
    let mut out: Vec<String> = Vec::new();
    for t in tasks.iter().map(|t| t.trim()) {
        if t.is_empty() || out.iter().any(|o| o == t) {
            continue;
        }
        if !TASKS.contains(&t) {
            return Err(InstallError::plain(
                format!("unknown task {t:?} for --allow-tasks"),
                format!("use a comma list of: {}", TASKS.join(", ")),
            ));
        }
        out.push(t.to_owned());
    }
    Ok(out)
}

fn entry(shape: &str, command: &str, args: &[String]) -> Value {
    match shape {
        "opencode" => {
            let mut cmd = vec![command.to_owned()];
            cmd.extend(args.iter().cloned());
            json!({ "type": "local", "command": cmd })
        }
        "" => json!({ "command": command, "args": args }),
        typ => json!({ "type": typ, "command": command, "args": args }),
    }
}

/// Plans (and unless dry-run, writes) the client configs.
pub fn install(root: &Path, opts: &Options) -> Result<Vec<InstallResult>, Vec<InstallError>> {
    let targets = select(&opts.client).map_err(|e| vec![e])?;
    let tasks = normalize_tasks(&opts.allow_tasks).map_err(|e| vec![e])?;
    let (command, mut args) = if opts.command.is_empty() {
        ("krate".to_owned(), vec!["mcp".to_owned()])
    } else {
        (opts.command.clone(), opts.args.clone())
    };
    if !tasks.is_empty() {
        args.push("--allow-tasks".into());
        args.push(tasks.join(","));
    }
    let mut results = Vec::new();
    let mut errs = Vec::new();
    for t in targets {
        let base = if t.user_level {
            match opts
                .home
                .clone()
                .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            {
                Some(h) => h,
                None => {
                    errs.push(InstallError::plain(
                        format!("cannot find the home directory for the {} config", t.client),
                        format!("set HOME, or drop {} from --client", t.client),
                    ));
                    continue;
                }
            }
        } else {
            root.to_path_buf()
        };
        let res = if t.toml {
            plan_toml(&base, t, &command, &args, opts.force)
        } else {
            plan_json(&base, t, &entry(t.shape, &command, &args), opts.force)
        };
        match res {
            Ok(mut r) => {
                if t.user_level {
                    r.display = format!("~/{}", t.rel_path);
                }
                results.push(r);
            }
            Err(e) => errs.push(e),
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    if opts.dry_run {
        return Ok(results);
    }
    for r in &results {
        if matches!(
            r.status,
            Status::Unchanged | Status::Conflict | Status::Snippet
        ) {
            continue;
        }
        let write = || -> std::io::Result<()> {
            if let Some(d) = r.abs_path.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(&r.abs_path, &r.content)
        };
        if let Err(e) = write() {
            return Err(vec![InstallError {
                file: r.rel_path.into(),
                line: 0,
                col: 0,
                source: String::new(),
                message: format!("writing {}: {e}", r.rel_path),
                hint: format!(
                    "check directory permissions for {} and re-run `krate mcp install`",
                    r.rel_path
                ),
            }]);
        }
    }
    Ok(results)
}

fn safe_join(root: &Path, rel: &str) -> Result<PathBuf, InstallError> {
    let p = root.join(rel);
    let mut probe = p.clone();
    loop {
        if let Ok(real) = krate_diag::paths::canonicalize(&probe) {
            let root_real =
                krate_diag::paths::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            if !real.starts_with(&root_real) {
                return Err(InstallError {
                    file: rel.into(),
                    line: 0,
                    col: 0,
                    source: String::new(),
                    message: format!("path {rel:?} escapes the project root via a symlink"),
                    hint: format!(
                        "ensure {rel} stays inside the project root without symlinks pointing outside"
                    ),
                });
            }
            return Ok(p);
        }
        if !probe.pop() {
            return Ok(p);
        }
    }
}

fn first_line(data: &str) -> String {
    data.lines()
        .next()
        .unwrap_or("")
        .trim_end_matches('\r')
        .to_owned()
}

/// Sorts an object's keys (Go encodes maps sorted).
fn sorted(m: Map<String, Value>) -> Map<String, Value> {
    let mut e: Vec<(String, Value)> = m.into_iter().collect();
    e.sort_by(|a, b| a.0.cmp(&b.0));
    e.into_iter().collect()
}

fn format_json(v: &Value) -> Vec<u8> {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s = s
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026");
    s.push('\n');
    s.into_bytes()
}

fn plan_json(
    root: &Path,
    t: Target,
    entry: &Value,
    force: bool,
) -> Result<InstallResult, InstallError> {
    let abs = safe_join(root, t.rel_path)?;
    let mut res = InstallResult {
        client: t.client,
        rel_path: t.rel_path,
        abs_path: abs.clone(),
        status: Status::Created,
        content: Vec::new(),
        display: t.rel_path.into(),
        snippet: String::new(),
    };
    let existing = match std::fs::read_to_string(&abs) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut top = json!({ "krate": entry });
            for k in t.servers_path.iter().rev() {
                let mut m = Map::new();
                m.insert((*k).to_owned(), top);
                top = Value::Object(m);
            }
            res.content = format_json(&top);
            return Ok(res);
        }
        Err(e) => {
            return Err(InstallError {
                file: t.rel_path.into(),
                line: 0,
                col: 0,
                source: String::new(),
                message: format!("reading {}: {e}", t.rel_path),
                hint: format!(
                    "check permissions on {} and re-run `krate mcp install`",
                    t.rel_path
                ),
            });
        }
    };
    let top: Value = serde_json::from_str(&existing).map_err(|e| {
        let line = e.line().max(1);
        InstallError {
            file: t.rel_path.into(),
            line,
            col: e.column().max(1),
            source: existing.lines().nth(line - 1).unwrap_or("").to_owned(),
            message: format!("invalid JSON in {}: {e}", t.rel_path),
            hint: format!(
                "fix the JSON syntax in {} and re-run `krate mcp install`",
                t.rel_path
            ),
        }
    })?;
    let Value::Object(top) = top else {
        return Err(InstallError {
            file: t.rel_path.into(),
            line: 1,
            col: 1,
            source: first_line(&existing),
            message: format!("expected a JSON object at top level of {}", t.rel_path),
            hint: format!(
                "replace {} with a JSON object (such as `{{}}`) and re-run `krate mcp install`",
                t.rel_path
            ),
        });
    };
    let mut top = sorted(top);
    let status = merge(&mut top, t, t.servers_path, entry, force, &existing)?;
    res.status = status;
    if !matches!(status, Status::Unchanged | Status::Conflict) {
        res.content = format_json(&Value::Object(top));
    }
    Ok(res)
}

fn merge(
    obj: &mut Map<String, Value>,
    t: Target,
    path: &[&str],
    entry: &Value,
    force: bool,
    existing: &str,
) -> Result<Status, InstallError> {
    let key = path[0];
    let mut child = match obj.get(key) {
        Some(Value::Object(m)) => sorted(m.clone()),
        Some(_) => {
            return Err(InstallError {
                file: t.rel_path.into(),
                line: 1,
                col: 1,
                source: first_line(existing),
                message: format!("{key:?} in {} must be a JSON object", t.rel_path),
                hint: format!(
                    "fix {key:?} in {} so it is a JSON object, then re-run `krate mcp install`",
                    t.rel_path
                ),
            });
        }
        None => Map::new(),
    };
    let mut status = Status::Updated;
    if path.len() > 1 {
        status = merge(&mut child, t, &path[1..], entry, force, existing)?;
        if matches!(status, Status::Unchanged | Status::Conflict) {
            return Ok(status);
        }
    } else {
        if let Some(cur) = child.get("krate") {
            if cur == entry {
                return Ok(Status::Unchanged);
            }
            if !force {
                return Ok(Status::Conflict);
            }
            status = Status::Overwritten;
        }
        child.insert("krate".into(), entry.clone());
        child = sorted(child);
    }
    obj.insert(key.to_owned(), Value::Object(child));
    let taken = std::mem::take(obj);
    *obj = sorted(taken);
    Ok(status)
}

fn toml_string(s: &str) -> String {
    let mut b = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => b.push_str("\\\""),
            '\\' => b.push_str("\\\\"),
            '\n' => b.push_str("\\n"),
            '\t' => b.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                b.push_str(&format!("\\u{:04X}", c as u32))
            }
            c => b.push(c),
        }
    }
    b.push('"');
    b
}

fn codex_block(command: &str, args: &[String]) -> String {
    let quoted: Vec<String> = args.iter().map(|a| toml_string(a)).collect();
    format!(
        "[mcp_servers.krate]\ncommand = {}\nargs = [{}]\n",
        toml_string(command),
        quoted.join(", ")
    )
}

fn meaningful(s: &str) -> Vec<String> {
    s.replace("\r\n", "\n")
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// `[mcp_servers.krate]` or a sub-table of it.
fn is_krate_header(l: &str) -> bool {
    let Some(inner) = l.trim().strip_prefix('[') else {
        return false;
    };
    let Some(end) = inner.find(']') else {
        return false;
    };
    let rest = inner[end + 1..].trim();
    if !(rest.is_empty() || rest.starts_with('#')) {
        return false;
    }
    let parts: Vec<&str> = inner[..end].split('.').map(str::trim).collect();
    parts.len() >= 2
        && parts[0] == "mcp_servers"
        && (parts[1] == "krate" || parts[1] == "\"krate\"")
}

fn is_any_header(l: &str) -> bool {
    l.trim_start().starts_with('[')
}

/// A bare `[mcp_servers]` table, or a dotted or inline `mcp_servers` key.
fn is_opaque_mcp(l: &str) -> bool {
    let t = l.trim_start();
    if let Some(inner) = t.strip_prefix('[') {
        return inner.trim_start().starts_with("mcp_servers")
            && inner.trim_start()["mcp_servers".len()..]
                .trim_start()
                .starts_with(']');
    }
    t.strip_prefix("mcp_servers")
        .is_some_and(|r| r.trim_start().starts_with(['.', '=']))
}

fn plan_toml(
    root: &Path,
    t: Target,
    command: &str,
    args: &[String],
    force: bool,
) -> Result<InstallResult, InstallError> {
    let abs = safe_join(root, t.rel_path)?;
    let block = codex_block(command, args);
    let mut res = InstallResult {
        client: t.client,
        rel_path: t.rel_path,
        abs_path: abs.clone(),
        status: Status::Created,
        content: block.clone().into_bytes(),
        display: t.rel_path.into(),
        snippet: String::new(),
    };
    let text = match std::fs::read_to_string(&abs) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(res),
        Err(e) => {
            return Err(InstallError {
                file: t.rel_path.into(),
                line: 0,
                col: 0,
                source: String::new(),
                message: format!("reading {}: {e}", t.rel_path),
                hint: format!(
                    "check permissions on {} and re-run `krate mcp install`",
                    t.rel_path
                ),
            });
        }
    };
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let norm = text.replace("\r\n", "\n");
    let lines: Vec<&str> = norm.split('\n').collect();
    let mut unsafe_ = text.contains("\"\"\"") || text.contains("'''");
    let mut first = None;
    for (i, l) in lines.iter().enumerate() {
        if is_opaque_mcp(l) {
            unsafe_ = true;
        }
        if is_krate_header(l) && first.is_none() {
            first = Some(i);
        }
    }
    let snippet = |mut r: InstallResult| {
        r.status = Status::Snippet;
        r.snippet.clone_from(&block);
        r.content.clear();
        r
    };
    if unsafe_ {
        return Ok(snippet(res));
    }
    let Some(first) = first else {
        let mut out = text.clone();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(nl);
        }
        if !out.trim().is_empty() {
            out.push_str(nl);
        }
        out.push_str(&block.replace('\n', nl));
        res.status = Status::Updated;
        res.content = out.into_bytes();
        return Ok(res);
    };
    let mut end = first + 1;
    while end < lines.len() && (!is_any_header(lines[end]) || is_krate_header(lines[end])) {
        end += 1;
    }
    if lines[end..].iter().any(|l| is_krate_header(l)) {
        return Ok(snippet(res));
    }
    if meaningful(&lines[first..end].join("\n")) == meaningful(&block) {
        res.status = Status::Unchanged;
        res.content.clear();
        return Ok(res);
    }
    if !force {
        res.status = Status::Conflict;
        res.content.clear();
        return Ok(res);
    }
    let mut kept: Vec<String> = lines[..first].iter().map(|s| (*s).to_owned()).collect();
    kept.extend(block.trim_end_matches('\n').split('\n').map(str::to_owned));
    kept.push(String::new());
    kept.extend(lines[end..].iter().map(|s| (*s).to_owned()));
    res.status = Status::Overwritten;
    res.content = kept.join(nl).into_bytes();
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(client: &str) -> Options {
        Options {
            client: client.into(),
            command: "krate".into(),
            args: vec!["mcp".into()],
            ..Default::default()
        }
    }

    #[test]
    fn creates_merges_and_detects_conflicts() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join(".mcp.json"),
            r#"{"mcpServers":{"other":{"command":"x","args":[]}},"z":1,"a":2}"#,
        )
        .unwrap();
        let r = install(d.path(), &opts("")).unwrap();
        let st: Vec<Status> = r.iter().map(|r| r.status).collect();
        assert_eq!(st, [Status::Updated, Status::Created, Status::Created]);
        let mcp = std::fs::read_to_string(d.path().join(".mcp.json")).unwrap();
        assert_eq!(
            mcp,
            "{\n  \"a\": 2,\n  \"mcpServers\": {\n    \"krate\": {\n      \"command\": \"krate\",\n      \"args\": [\n        \"mcp\"\n      ]\n    },\n    \"other\": {\n      \"command\": \"x\",\n      \"args\": []\n    }\n  },\n  \"z\": 1\n}\n"
        );
        let vs = std::fs::read_to_string(d.path().join(".vscode/mcp.json")).unwrap();
        assert!(vs.contains("\"type\": \"stdio\""));
        let again = install(d.path(), &opts("")).unwrap();
        assert!(again.iter().all(|r| r.status == Status::Unchanged));
        let mut o = opts("claude");
        o.allow_tasks = vec!["dev".into()];
        assert_eq!(install(d.path(), &o).unwrap()[0].status, Status::Conflict);
        o.force = true;
        assert_eq!(
            install(d.path(), &o).unwrap()[0].status,
            Status::Overwritten
        );
        assert!(install(d.path(), &opts("nope")).is_err());
    }

    #[test]
    fn codex_toml_appends_and_guards() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".codex")).unwrap();
        std::fs::write(d.path().join(".codex/config.toml"), "model = \"x\"\n").unwrap();
        let r = install(d.path(), &opts("codex")).unwrap();
        assert_eq!(r[0].status, Status::Updated);
        let t = std::fs::read_to_string(d.path().join(".codex/config.toml")).unwrap();
        assert_eq!(
            t,
            "model = \"x\"\n\n[mcp_servers.krate]\ncommand = \"krate\"\nargs = [\"mcp\"]\n"
        );
        assert_eq!(
            install(d.path(), &opts("codex")).unwrap()[0].status,
            Status::Unchanged
        );
        std::fs::write(d.path().join(".codex/config.toml"), "mcp_servers = {}\n").unwrap();
        assert_eq!(
            install(d.path(), &opts("codex")).unwrap()[0].status,
            Status::Snippet
        );
    }
}
