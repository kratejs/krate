//! list_changes, get_history and git_diff (Go's toolListChanges,
//! transactionHistory and gitdiff.go).

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::service::Service;
use super::tools::{
    ToolResult, arg_int, arg_str, decode_cursor, encode_cursor, error, go_map, json_result,
};

const GIT_DIFF_DEFAULT_BYTES: i64 = 20000;

/// Go's execx.Timeout: a duration from the environment (Go syntax such as
/// "45s" or "2m"), else the default.
pub(super) fn env_timeout(name: &str, default: Duration) -> Duration {
    let Ok(v) = std::env::var(name) else {
        return default;
    };
    let v = v.trim();
    let (num, unit) = v
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .map_or((v, "s"), |i| (&v[..i], &v[i..]));
    let Ok(n) = num.parse::<f64>() else {
        return default;
    };
    let secs = match unit {
        "ms" => n / 1000.0,
        "s" => n,
        "m" => n * 60.0,
        "h" => n * 3600.0,
        _ => return default,
    };
    if secs <= 0.0 {
        return default;
    }
    Duration::from_secs_f64(secs)
}

/// Runs a command with a deadline, returning stdout (Go's execx.Output).
pub(super) fn output_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> Result<(String, String), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut s);
        }
        s
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_end(&mut s);
        }
        s
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("signal: killed".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let stdout = String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    if !status.success() {
        return Err(match status.code() {
            Some(c) => format!("exit status {c}"),
            None => "signal: killed".into(),
        });
    }
    Ok((stdout, stderr))
}

/// Runs a command with a deadline and returns its combined output (Go's
/// CombinedOutput); the error names the exit ("not found" when the
/// program is missing) and carries the output so far.
pub(super) fn output_with_timeout_combined(
    cmd: &mut Command,
    timeout: Duration,
) -> Result<String, (String, String)> {
    let mut child = match cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(("not found".into(), String::new()));
        }
        Err(e) => return Err((e.to_string(), String::new())),
    };
    let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut readers = Vec::new();
    let pipes: Vec<Box<dyn Read + Send>> = [
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|e| Box::new(e) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    for mut p in pipes {
        let buf = buf.clone();
        readers.push(std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = p.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buf.lock().expect("output").extend_from_slice(&chunk[..n]);
            }
        }));
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break None,
        }
    };
    for r in readers {
        let _ = r.join();
    }
    let out = String::from_utf8_lossy(&buf.lock().expect("output")).into_owned();
    match status {
        Some(st) if st.success() => Ok(out),
        Some(st) => Err((
            st.code()
                .map_or("signal: killed".into(), |c| format!("exit status {c}")),
            out,
        )),
        None => Err(("signal: killed".into(), out)),
    }
}

/// Go's gitStatusWord.
fn git_status_word(xy: &str) -> &'static str {
    if xy == "??" {
        "untracked"
    } else if xy.contains('D') {
        "deleted"
    } else if xy.contains('R') {
        "renamed"
    } else if xy.contains('A') {
        "added"
    } else if xy.contains('U') {
        "conflicted"
    } else {
        "modified"
    }
}

impl Service {
    /// Go's transactionHistory: the newest transactions first.
    fn transaction_history(&self, limit: usize) -> Result<Vec<Value>, String> {
        let limit = limit.clamp(1, 100);
        let dir = super::tx::transactions_dir(&self.root);
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.to_string()),
        };
        let mut dirs: Vec<String> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        dirs.sort();
        dirs.reverse();
        let mut out = Vec::new();
        for name in dirs {
            if out.len() >= limit {
                break;
            }
            let Ok(data) = std::fs::read(dir.join(&name).join("transaction.json")) else {
                continue;
            };
            let Ok(meta) = serde_json::from_slice::<super::tx::TxMeta>(&data) else {
                continue;
            };
            let files: Vec<&str> = meta.files.iter().map(|f| f.path.as_str()).collect();
            out.push(go_map(vec![
                ("id", json!(meta.id)),
                ("created", json!(meta.created)),
                ("undone", json!(meta.undone)),
                ("files", json!(files)),
            ]));
        }
        Ok(out)
    }

    pub(super) fn list_changes(&self, a: &Value) -> ToolResult {
        let offset = match decode_cursor(&arg_str(a, "cursor")) {
            Ok(o) => o,
            Err(e) => return error(e),
        };
        let mut limit = arg_int(a, "limit", 10);
        if limit <= 0 {
            limit = 10;
        }
        let limit = limit as usize;
        let items = match self.transaction_history(offset + limit + 1) {
            Ok(i) => i,
            Err(e) => return error(e),
        };
        let total = items.len();
        let offset = offset.min(total);
        let end = (offset + limit).min(total);
        let next = if end < total {
            encode_cursor(end)
        } else {
            String::new()
        };
        let page = &items[offset..end];
        json_result(go_map(vec![
            ("transactions", json!(page)),
            ("count", json!(page.len())),
            ("nextCursor", json!(next)),
        ]))
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&self.root)
            .args(["-c", "core.quotepath=off"])
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0");
        output_with_timeout(
            &mut cmd,
            env_timeout("KRATE_GIT_TIMEOUT", Duration::from_secs(30)),
        )
        .map(|(o, _)| o)
    }

    /// Go's dropDeniedDiffSections.
    fn drop_denied_diff_sections(&self, diff: &str) -> String {
        if diff.is_empty() {
            return String::new();
        }
        let mut b = String::new();
        let mut keep = true;
        for line in diff.split_inclusive('\n') {
            if line.starts_with("diff --git ") {
                keep = true;
                for f in line.split_whitespace().skip(2) {
                    let p = f.strip_prefix("a/").unwrap_or(f);
                    let p = p.strip_prefix("b/").unwrap_or(p);
                    if self.policy.denied(p) {
                        keep = false;
                    }
                }
            }
            if keep {
                b.push_str(line);
            }
        }
        b
    }

    pub(super) fn git_diff(&self, a: &Value) -> ToolResult {
        let max_bytes = arg_int(a, "maxBytes", GIT_DIFF_DEFAULT_BYTES).clamp(1000, 200000) as usize;
        let mut scope: Vec<String> = Vec::new();
        let p = arg_str(a, "path");
        if !p.trim().is_empty() {
            match self.resolve_edit_target(p.trim()) {
                Ok((_, rel)) => scope = vec!["--".into(), rel],
                Err(e) => return error(e),
            }
        }
        if self.git(&["rev-parse", "--is-inside-work-tree"]).is_err() {
            return self.list_changes(&json!({"limit": 20.0}));
        }
        let with_scope = |base: &[&str]| -> Vec<String> {
            base.iter()
                .map(|s| s.to_string())
                .chain(scope.iter().cloned())
                .collect()
        };
        let run = |args: Vec<String>| {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            self.git(&refs)
        };
        let head = self
            .git(&["log", "-1", "--format=%h %s"])
            .unwrap_or_default();
        let branch = self
            .git(&["rev-parse", "--abbrev-ref", "HEAD"])
            .unwrap_or_default();
        let status = match run(with_scope(&[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
        ])) {
            Ok(s) => s,
            Err(e) => return error(format!("git status: {e}")),
        };
        let mut changes = Vec::new();
        let mut hidden = Vec::new();
        for line in status.trim_end_matches('\n').split('\n') {
            if line.len() < 4 {
                continue;
            }
            let mut path = line[3..].trim();
            if let Some(i) = path.find(" -> ") {
                path = &path[i + 4..];
            }
            let path = path.trim_matches('"');
            if self.policy.denied(&path.replace('\\', "/")) {
                hidden.push(path.to_string());
                continue;
            }
            changes.push(json!({"path": path, "status": git_status_word(&line[..2])}));
        }
        let diff = run(with_scope(&[
            "diff",
            "HEAD",
            "--no-color",
            "--no-ext-diff",
            "--find-renames",
        ]))
        .or_else(|_| run(with_scope(&["diff", "--no-color", "--no-ext-diff"])))
        .unwrap_or_default();
        let mut diff = self.drop_denied_diff_sections(&diff).into_bytes();
        let truncated = diff.len() > max_bytes;
        diff.truncate(max_bytes);
        let mut out = vec![
            ("branch", json!(branch.trim())),
            ("head", json!(head.trim())),
            ("count", json!(changes.len())),
            ("changes", json!(changes)),
            ("diff", json!(String::from_utf8_lossy(&diff))),
            (
                "note",
                json!("untracked files are listed but not diffed; read them with read_file"),
            ),
        ];
        if truncated {
            out.push(("truncated", json!(true)));
            out.push((
                "hint",
                json!("the diff was cut at maxBytes; pass path to see one file"),
            ));
        }
        if !hidden.is_empty() {
            out.push(("withheld", json!(hidden)));
        }
        json_result(go_map(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_words_and_timeouts() {
        assert_eq!(git_status_word("??"), "untracked");
        assert_eq!(git_status_word(" D"), "deleted");
        assert_eq!(git_status_word("R "), "renamed");
        assert_eq!(git_status_word("A "), "added");
        assert_eq!(git_status_word("UU"), "conflicted");
        assert_eq!(git_status_word(" M"), "modified");
        assert_eq!(
            env_timeout("KRATE_TEST_UNSET_TIMEOUT", Duration::from_secs(3)),
            Duration::from_secs(3)
        );
    }
}
