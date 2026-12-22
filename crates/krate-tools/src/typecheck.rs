//! Runs the project's TypeScript compiler for `krate typecheck` and the MCP
//! typecheck tool. tsc reports tier decorators (`@server function Stats()
//! {}`) as errors, since only Krate knows them, so those are removed from its
//! output. Everything else, including a misspelled decorator, is kept.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One `--pretty false` diagnostic:
/// `file(line,col): error|warning TSnnnn: message`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub file: String,
    pub line: i64,
    pub col: i64,
    pub severity: String,
    pub code: String,
    pub message: String,
}

pub fn parse_line(line: &str) -> Option<Line> {
    let (head, rest) = line.split_once("): ")?;
    let open = head.rfind('(')?;
    let (file, pos) = (&head[..open], &head[open + 1..]);
    let (l, c) = pos.split_once(',')?;
    let (sev, rest) = rest.split_once(' ')?;
    if sev != "error" && sev != "warning" {
        return None;
    }
    let (code, msg) = rest.split_once(": ")?;
    let digits = code.strip_prefix("TS")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Line {
        file: file.replace('\\', "/"),
        line: l.parse().ok()?,
        col: c.parse().ok()?,
        severity: sev.into(),
        code: code.into(),
        message: msg.into(),
    })
}

/// Whether a tsc error comes from a tier decorator: "Decorators are not
/// valid here", `static` being a reserved word, or "Cannot find name" for
/// the decorator's own name.
fn is_tier_diagnostic(code: &str, message: &str, line: &str, col: i64) -> bool {
    let t = line.trim_start_matches([' ', '\t']);
    let Some(rest) = t.strip_prefix('@') else {
        return false;
    };
    let name_len = rest.bytes().take_while(|b| b.is_ascii_lowercase()).count();
    let (name, after) = rest.split_at(name_len);
    if !matches!(
        name,
        "server" | "static" | "runtime" | "client" | "host" | "renderer"
    ) || !(after.is_empty() || after.starts_with([' ', '\t']) || after == "\r")
    {
        return false;
    }
    let start = line.find('@').map_or(0, |i| i + 1) as i64;
    if col != start && col != start + 1 {
        return false;
    }
    match code {
        "TS1206" | "TS1212" | "TS1213" | "TS1214" => true,
        "TS2304" => message.contains(&format!("'{name}'")),
        _ => false,
    }
}

/// tsc's output without the tier decorator errors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filtered {
    pub text: String,
    /// Errors left in the text, with or without a file.
    pub remaining: usize,
    pub dropped: usize,
}

/// Filters tsc's plain output. `read` returns a file's text.
pub fn filter(output: &str, read: impl Fn(&str) -> Option<String>) -> Filtered {
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut out = Filtered::default();
    let mut skipping = false;
    for line in output.split_inclusive('\n') {
        // Continuation lines of an error are indented.
        if line.starts_with(' ') {
            if !skipping {
                out.text.push_str(line);
            }
            continue;
        }
        skipping = false;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(d) = parse_line(trimmed).filter(|d| d.severity == "error") {
            let lines = files.entry(d.file.clone()).or_insert_with(|| {
                read(&d.file)
                    .map(|s| s.split('\n').map(str::to_owned).collect())
                    .unwrap_or_default()
            });
            let source = usize::try_from(d.line - 1)
                .ok()
                .and_then(|i| lines.get(i))
                .map_or("", String::as_str);
            if is_tier_diagnostic(&d.code, &d.message, source, d.col) {
                out.dropped += 1;
                skipping = true;
                continue;
            }
        }
        out.remaining += usize::from(trimmed.contains("error TS"));
        out.text.push_str(line);
    }
    out
}

/// The TypeScript compiler installed for `root`: `typescript`, or the native
/// preview (tsgo) where only that is installed. The nearest node_modules of
/// the project and its parents wins.
pub fn find_compiler(root: &Path) -> Option<PathBuf> {
    const SCRIPTS: [&str; 2] = [
        "node_modules/typescript/bin/tsc",
        "node_modules/@typescript/native-preview/bin/tsgo.js",
    ];
    root.ancestors()
        .flat_map(|dir| SCRIPTS.map(|s| dir.join(s)))
        .find(|p| p.is_file())
}

#[derive(Debug)]
pub enum Error {
    /// The project has no TypeScript compiler installed.
    NotInstalled,
    Run(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotInstalled => write!(f, "typescript is not installed in this project"),
            Error::Run(e) if e.kind() == std::io::ErrorKind::NotFound => {
                write!(f, "running tsc: node was not found on PATH")
            }
            Error::Run(e) => write!(f, "running tsc: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// What a type check found.
#[derive(Debug)]
pub struct Outcome {
    pub output: Filtered,
    /// No errors, or none but the dropped ones.
    pub ok: bool,
}

/// Runs `tsc --noEmit` in the project.
pub fn run(root: &Path) -> Result<Outcome, Error> {
    let tsc = find_compiler(root).ok_or(Error::NotInstalled)?;
    let out = Command::new("node")
        .arg(&tsc)
        .args(["--noEmit", "--pretty", "false"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(Error::Run)?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let output = filter(&text, |f| std::fs::read_to_string(root.join(f)).ok());
    let ok = out.status.success() || (output.remaining == 0 && output.dropped > 0);
    Ok(Outcome { output, ok })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str =
        "@renderer\nexport function Canvas() { return null; }\nconst x: string = 1;\n";

    #[test]
    fn tier_decorator_errors_are_dropped() {
        let out = "a.tsx(1,2): error TS1206: Decorators are not valid here.\n\
                   a.tsx(1,2): error TS2304: Cannot find name 'renderer'.\n  more about it\n\
                   a.tsx(3,7): error TS2322: Type 'number' is not assignable to type 'string'.\n  why\n";
        let f = filter(out, |_| Some(SOURCE.into()));
        assert_eq!((f.remaining, f.dropped), (1, 2), "{}", f.text);
        assert_eq!(
            f.text,
            "a.tsx(3,7): error TS2322: Type 'number' is not assignable to type 'string'.\n  why\n"
        );
    }

    #[test]
    fn other_errors_are_kept() {
        let src = "@sever\n  @server function A() {}\r\n@server\n";
        let read = |_: &str| Some(src.to_owned());
        for (line, dropped) in [
            ("a.tsx(1,2): error TS2304: Cannot find name 'sever'.", 0),
            (
                "a.tsx(2,3): error TS1206: Decorators are not valid here.",
                1,
            ),
            (
                "a.tsx(2,20): error TS1206: Decorators are not valid here.",
                0,
            ),
            ("a.tsx(3,2): error TS2304: Cannot find name 'other'.", 0),
            ("error TS5023: Unknown compiler option 'x'.", 0),
        ] {
            let f = filter(&format!("{line}\r\n"), read);
            assert_eq!((f.dropped, f.remaining), (dropped, 1 - dropped), "{line}");
        }
    }

    #[test]
    fn windows_paths_have_their_position_parsed() {
        let d = parse_line(r"C:\my app (1)\a.tsx(12,3): error TS2304: x").unwrap();
        assert_eq!((d.file.as_str(), d.line), ("C:/my app (1)/a.tsx", 12));
        assert_eq!(parse_line("Found 2 errors in the same file"), None);
    }

    #[test]
    fn the_nearest_compiler_is_used() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("apps/web");
        std::fs::create_dir_all(&app).unwrap();
        assert!(!find_compiler(&app).is_some_and(|p| p.starts_with(t.path())));
        let put = |dir: &Path, rel: &str| {
            let p = dir.join("node_modules").join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "").unwrap();
            p
        };
        let go = put(t.path(), "@typescript/native-preview/bin/tsgo.js");
        assert_eq!(find_compiler(&app), Some(go));
        let ts = put(t.path(), "typescript/bin/tsc");
        assert_eq!(find_compiler(&app), Some(ts));
        let near = put(&app, "typescript/bin/tsc");
        assert_eq!(find_compiler(&app), Some(near));
    }
}
