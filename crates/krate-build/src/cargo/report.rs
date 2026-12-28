//! What cargo and rustc said, as diagnostics at the places of the user.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use krate_diag::{Diagnostic, Severity};
use serde::Deserialize;

use super::{Lines, clean};

#[derive(Deserialize)]
struct Line {
    reason: String,
    target: Option<TargetName>,
    executable: Option<PathBuf>,
    #[serde(default)]
    fresh: bool,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct TargetName {
    name: String,
}

#[derive(Deserialize)]
struct Message {
    message: String,
    level: String,
    #[serde(default)]
    spans: Vec<Span>,
    #[serde(default)]
    children: Vec<Message>,
}

#[derive(Clone, Deserialize)]
struct Span {
    file_name: String,
    line_start: i64,
    column_start: i64,
    is_primary: bool,
    label: Option<String>,
    #[serde(default)]
    text: Vec<SpanText>,
    expansion: Option<Box<Expansion>>,
}

#[derive(Clone, Deserialize)]
struct SpanText {
    text: String,
}

#[derive(Clone, Deserialize)]
struct Expansion {
    span: Span,
}

/// Cargo's messages, with rustc's as diagnostics at the user's files.
#[derive(Default)]
pub struct Report {
    pub executable: Option<PathBuf>,
    /// Cargo had nothing to do.
    pub fresh: bool,
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
}

impl Report {
    pub fn read(stdout: &str, name: &str, root: &Path, host: &Path, lines: &Lines) -> Report {
        let mut out = Report {
            fresh: true,
            ..Report::default()
        };
        let mut seen = BTreeSet::new();
        for l in stdout.lines().filter(|l| l.starts_with('{')) {
            let Ok(l) = serde_json::from_str::<Line>(l) else {
                continue;
            };
            match (l.reason.as_str(), l.message) {
                ("compiler-artifact", _) => {
                    out.fresh &= l.fresh;
                    if l.executable.is_some() && l.target.is_some_and(|t| t.name == name) {
                        out.executable = l.executable;
                    }
                }
                ("compiler-message", Some(m)) => {
                    let error = m.level.starts_with("error");
                    if !error && m.level != "warning" {
                        continue;
                    }
                    let Some(d) = diagnostic(&m, root, host, lines) else {
                        continue;
                    };
                    if !seen.insert((d.file.clone(), d.line, d.col, d.message.clone())) {
                        continue;
                    }
                    if error {
                        out.errors.push(d);
                    } else if !d.file.is_empty() {
                        out.warnings.push(d.with_severity(Severity::Warning));
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// None for rustc's closing lines ("aborting due to 2 previous errors").
fn diagnostic(m: &Message, root: &Path, host: &Path, lines: &Lines) -> Option<Diagnostic> {
    if m.spans.is_empty()
        && (m.message.starts_with("aborting due")
            || m.message.contains("warning emitted")
            || m.message.contains("warnings emitted"))
    {
        return None;
    }
    let krate_dir = root.join(".krate");
    // The place in a user's file: the span itself, the macro call it came
    // from, or the handler a generated line calls.
    let place = |s: &Span| -> Option<Diagnostic> {
        let mut at = Some(s.clone());
        while let Some(s) = at {
            let file = clean(&host.join(&s.file_name));
            if let Some((f, line, col)) = lines.get(&(file.clone(), s.line_start)) {
                let src = std::fs::read_to_string(f).unwrap_or_default();
                return Some(
                    Diagnostic::default()
                        .with_span(f.to_string_lossy(), *line, *col)
                        .with_source(src.lines().nth(*line as usize - 1).unwrap_or("")),
                );
            }
            if file.starts_with(root) && !file.starts_with(&krate_dir) {
                return Some(
                    Diagnostic::default()
                        .with_span(file.to_string_lossy(), s.line_start, s.column_start)
                        .with_source(s.text.first().map_or("", |t| &t.text)),
                );
            }
            at = s.expansion.map(|e| e.span);
        }
        None
    };
    let primary = m.spans.iter().find(|s| s.is_primary);
    let mut d = primary
        .and_then(place)
        .or_else(|| m.spans.iter().find_map(place))
        .or_else(|| m.children.iter().flat_map(|c| &c.spans).find_map(place))
        .unwrap_or_else(|| match primary {
            // A path dependency outside the project, or a crate's own code.
            Some(s) => Diagnostic::default().with_span(
                clean(&host.join(&s.file_name)).to_string_lossy(),
                s.line_start,
                s.column_start,
            ),
            None => Diagnostic::default(),
        });
    d.message = match primary.and_then(|s| s.label.as_deref()) {
        Some(l) if !m.message.contains(l) => format!("{}: {l}", m.message),
        _ => m.message.clone(),
    };
    let notes: Vec<&str> = m
        .children
        .iter()
        .filter(|c| c.level == "help" || c.level == "note")
        .map(|c| c.message.as_str())
        .filter(|t| !t.starts_with("for more information") && !t.contains("on by default"))
        .take(3)
        .collect();
    d.hint = notes.join("\n        ");
    if m.message.starts_with("linking with") || m.message.starts_with("linker `") {
        // What the linker said, without the command, which fills a screen.
        for l in m.children.iter().flat_map(|c| c.message.lines()) {
            let l = l.trim();
            if !l.is_empty() && !l.starts_with('"') && !l.starts_with("some arguments are omitted")
            {
                d.message.push_str("\n  ");
                d.message.push_str(l);
            }
        }
        d.hint = if m.message.ends_with("not found") {
            "Rust needs a C linker: gcc or clang on Linux, `xcode-select --install` on macOS, the C++ Build Tools of Visual Studio on Windows".into()
        } else {
            String::new()
        };
    }
    // A handler is called from another module, so what it takes and returns
    // is seen there too.
    if let Some(name) = m
        .message
        .strip_prefix("type `")
        .and_then(|r| r.strip_suffix("` is private"))
    {
        d.message.clone_from(&m.message);
        d.hint = format!(
            "what a handler or a host function takes and returns is public like it: write `pub` before `{name}` where it is defined"
        );
    }
    Some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiler_messages_point_at_the_user_file() {
        let t = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(t.path()).unwrap();
        let host = root.join(".krate/rust-api/host");
        let api = root.join("src/api/a.rs");
        let lines = Lines::from([((host.join("src/lib.rs"), 9), (api.clone(), 1, 14))]);
        let message = |file: &str, line: i64, text: &str| {
            serde_json::json!({ "reason": "compiler-message", "message": {
                "message": text, "level": "error", "children": [
                    { "message": "try this", "level": "help" },
                    { "message": "for more information", "level": "help" },
                ],
                "spans": [{ "file_name": file, "line_start": line, "column_start": 3, "is_primary": true, "label": "expected `u32`", "text": [{ "text": "  x" }] }],
            }})
            .to_string()
        };
        let out = [
            "   not json".to_owned(),
            message("src/../../../../src/api/a.rs", 4, "mismatched types"),
            message("src/../../../../src/api/a.rs", 4, "mismatched types"),
            message("src/lib.rs", 9, "a handler cannot return `X`"),
            message("src/lib.rs", 9, "type `Input` is private"),
            r#"{"reason":"compiler-message","message":{"message":"aborting due to 2 previous errors","level":"error"}}"#.into(),
            r#"{"reason":"compiler-artifact","target":{"name":"krate-api-host"},"executable":"/t/krate-api-host","fresh":false}"#.into(),
        ]
        .join("\n");
        let r = Report::read(&out, "krate-api-host", &root, &host, &lines);
        assert_eq!(r.errors.len(), 3);
        assert_eq!(r.errors[2].message, "type `Input` is private");
        assert!(r.errors[2].hint.contains("write `pub` before `Input`"));
        assert_eq!(Path::new(&r.errors[0].file), api);
        assert_eq!((r.errors[0].line, r.errors[0].col), (4, 3));
        assert_eq!(r.errors[0].message, "mismatched types: expected `u32`");
        assert_eq!(r.errors[0].hint, "try this");
        assert_eq!((r.errors[1].line, r.errors[1].col), (1, 14));
        assert_eq!(
            r.executable.as_deref(),
            Some(Path::new("/t/krate-api-host"))
        );
        assert!(!r.fresh);
    }

    #[test]
    fn linker_errors_keep_what_the_linker_said() {
        let m = |message: &str, note: &str| {
            let m = serde_json::json!({ "message": message, "level": "error", "children": [{ "message": note, "level": "note" }] });
            let m: Message = serde_json::from_value(m).unwrap();
            diagnostic(&m, Path::new("/p"), Path::new("/p/h"), &Lines::new()).unwrap()
        };
        let d = m(
            "linking with `cc` failed: exit status: 1",
            " \"cc\" \"-m64\" \"x.o\"\n some arguments are omitted. use `--verbose`\n rust-lld: error: undefined symbol: x\n",
        );
        assert_eq!(
            d.message,
            "linking with `cc` failed: exit status: 1\n  rust-lld: error: undefined symbol: x"
        );
        let d = m(
            "linker `cc` not found",
            "No such file or directory (os error 2)",
        );
        assert!(d.hint.contains("C linker"));
    }
}
