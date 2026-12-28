//! Finds the route files under `src/api` and what they export, without a
//! Rust parser: only the top-level functions and `MAX_DURATION` matter, and
//! rustc reports everything else better.

use std::path::{Path, PathBuf};

use krate_diag::Diagnostic;

pub const METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];
/// The function that takes every method without one of its own.
const ANY: &str = "ANY";

/// A top-level function of a source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    pub public: bool,
    pub is_async: bool,
    pub has_args: bool,
    pub line: i64,
    pub col: i64,
}

#[derive(Clone, Debug)]
pub struct Route {
    /// `/api/users/[id]`.
    pub pattern: String,
    pub file: PathBuf,
    pub handlers: Vec<Function>,
    /// `pub const MAX_DURATION`, in seconds.
    pub max_duration: Option<u64>,
}

/// Every `.rs` file and folder of the API directory.
#[derive(Debug, Default)]
pub struct Tree {
    pub files: Vec<(String, PathBuf)>,
    pub dirs: Vec<(String, Tree)>,
}

impl Tree {
    pub fn read(dir: &Path) -> Tree {
        let mut out = Tree::default();
        let Ok(rd) = std::fs::read_dir(dir) else {
            return out;
        };
        for e in rd.flatten() {
            let (name, p) = (e.file_name().to_string_lossy().into_owned(), e.path());
            if p.is_dir() {
                if name == "node_modules"
                    || name == "target"
                    || (name.starts_with('.') && name != ".well-known")
                {
                    continue;
                }
                let sub = Tree::read(&p);
                if !sub.is_empty() {
                    out.dirs.push((name, sub));
                }
            } else if let Some(stem) = name.strip_suffix(".rs").filter(|s| !s.starts_with('.')) {
                out.files.push((stem.to_owned(), p));
            }
        }
        out.files.sort();
        out.dirs.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.dirs.is_empty()
    }

    /// The route files: neither they nor a folder above them starts with `_`.
    pub fn route_files(&self) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        self.collect("/api", &mut out);
        out
    }

    fn collect(&self, at: &str, out: &mut Vec<(String, PathBuf)>) {
        for (stem, p) in self.files.iter().filter(|(s, _)| !s.starts_with('_')) {
            let pattern = if stem == "index" {
                at.to_owned()
            } else {
                format!("{at}/{stem}")
            };
            out.push((pattern, p.clone()));
        }
        for (name, t) in self.dirs.iter().filter(|(n, _)| !n.starts_with('_')) {
            t.collect(&format!("{at}/{name}"), out);
        }
    }
}

/// `src` with comments, strings and character literals blanked, positions
/// kept.
fn code_only(src: &str) -> Vec<char> {
    let c: Vec<char> = src.chars().collect();
    let mut out = c.clone();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut i = 0;
    while i < c.len() {
        let next = c.get(i + 1).copied();
        let end = match c[i] {
            '/' if next == Some('/') => {
                let mut j = i;
                while j < c.len() && c[j] != '\n' {
                    j += 1;
                }
                j
            }
            '/' if next == Some('*') => {
                let (mut j, mut depth) = (i + 2, 1);
                while j < c.len() && depth > 0 {
                    match (c[j], c.get(j + 1)) {
                        ('/', Some('*')) => {
                            depth += 1;
                            j += 1;
                        }
                        ('*', Some('/')) => {
                            depth -= 1;
                            j += 1;
                        }
                        _ => {}
                    }
                    j += 1;
                }
                j
            }
            '"' => string_end(&c, i),
            // r"..", r#".."#, br#".."#; r#name is an identifier.
            'r' if (i == 0 || !word(c[i - 1]) || matches!(c[i - 1], 'b' | 'c'))
                && matches!(next, Some('"' | '#')) =>
            {
                let hashes = c[i + 1..].iter().take_while(|x| **x == '#').count();
                let open = i + 1 + hashes;
                if c.get(open) != Some(&'"') {
                    i += 1;
                    continue;
                }
                let mut j = open + 1;
                while j < c.len()
                    && !(c[j] == '"'
                        && c[j + 1..].iter().take_while(|x| **x == '#').count() >= hashes)
                {
                    j += 1;
                }
                (j + 1 + hashes).min(c.len())
            }
            // 'a' and '\n', not the lifetime 'a.
            '\'' => match (next, c.get(i + 2)) {
                (Some('\\'), _) => {
                    let mut j = i + 3;
                    while j < c.len() && c[j] != '\'' && c[j] != '\n' {
                        j += 1;
                    }
                    (j + 1).min(c.len())
                }
                (Some(_), Some('\'')) => i + 3,
                _ => i + 1,
            },
            _ => {
                i += 1;
                continue;
            }
        };
        for x in &mut out[i..end] {
            if *x != '\n' {
                *x = ' ';
            }
        }
        i = end;
    }
    out
}

fn string_end(c: &[char], start: usize) -> usize {
    let mut j = start + 1;
    while j < c.len() && c[j] != '"' {
        if c[j] == '\\' {
            j += 1;
        }
        j += 1;
    }
    (j + 1).min(c.len())
}

/// What a source has at its top level.
#[derive(Debug, Default)]
pub struct TopLevel {
    pub functions: Vec<Function>,
    /// The text of `MAX_DURATION`'s value, with its position.
    max_duration: Option<(String, i64, i64)>,
}

pub fn top_level(src: &str) -> TopLevel {
    let c = code_only(src);
    let mut out = TopLevel::default();
    let (mut depth, mut line, mut line_start) = (0i32, 1i64, 0usize);
    // The words since the last item ended.
    let mut item: Vec<String> = Vec::new();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\n' => {
                line += 1;
                line_start = i + 1;
            }
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => {
                depth -= 1;
                if depth == 0 && c[i] != ')' {
                    item.clear();
                }
            }
            ';' if depth == 0 => item.clear(),
            x if depth == 0 && (x.is_alphabetic() || x == '_') => {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
                let word: String = c[start..i].iter().collect();
                let col = (start - line_start + 1) as i64;
                match item.last().map(String::as_str) {
                    Some("fn") => out.functions.push(Function {
                        public: item.iter().any(|w| w == "pub"),
                        is_async: item.iter().any(|w| w == "async"),
                        has_args: has_args(&c[i..]),
                        name: word.clone(),
                        line,
                        col,
                    }),
                    Some("const") if word == "MAX_DURATION" => {
                        let rest: String = c[i..].iter().take_while(|x| **x != ';').collect();
                        let value = rest.split_once('=').map_or("", |x| x.1).trim();
                        out.max_duration = Some((value.to_owned(), line, col));
                    }
                    _ => {}
                }
                item.push(word);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// Whether the parameter list that follows a function's name has any.
fn has_args(after: &[char]) -> bool {
    after
        .iter()
        .skip_while(|c| **c != '(')
        .skip(1)
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| *c != ')')
}

/// `60`, `5 * 60`, `90u64`, `1_000`: a whole number of seconds up to an hour.
fn seconds(text: &str) -> Option<u64> {
    text.split('*')
        .map(|n| {
            let n = n.trim().replace('_', "");
            let n = n.strip_suffix("u64").unwrap_or(&n);
            n.parse::<u64>().ok()
        })
        .try_fold(1u64, |a, n| a.checked_mul(n?))
        .filter(|n| (1..=3600).contains(n))
}

/// Reads one route file.
pub fn route(pattern: String, file: &Path, src: &str) -> Result<Route, Diagnostic> {
    let top = top_level(src);
    let at = |line: i64, col: i64, msg: String, hint: &str| {
        let text = src.lines().nth((line - 1).max(0) as usize).unwrap_or("");
        Diagnostic::new(file.to_string_lossy(), line, col, msg, hint, text)
    };
    let mut handlers = Vec::new();
    for f in &top.functions {
        if !METHODS.contains(&f.name.as_str()) && f.name != ANY {
            continue;
        }
        if !f.public {
            return Err(at(
                f.line,
                f.col,
                format!("the handler {} is private", f.name),
                "write `pub` before it",
            ));
        }
        handlers.push(f.clone());
    }
    if handlers.is_empty() {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Err(at(
            1,
            1,
            format!("this API route has no handler, so nothing serves {pattern}"),
            &format!(
                "export a function named after a method, such as `pub async fn GET(req: Request) -> Result<Response>`, or rename the file to _{name} when it is a helper"
            ),
        ));
    }
    let max_duration = match &top.max_duration {
        None => None,
        Some((text, line, col)) => Some(seconds(text).ok_or_else(|| {
            at(
                *line,
                *col,
                format!("MAX_DURATION is {text:?}, which Krate cannot read"),
                "write a whole number of seconds from 1 to 3600, such as `60` or `5 * 60`",
            )
        })?),
    };
    Ok(Route {
        pattern,
        file: file.to_path_buf(),
        handlers,
        max_duration,
    })
}

/// A pattern without its parameter names: two routes with the same one
/// serve the same URLs. Takes Go's `{id}` too.
pub fn shape(pattern: &str) -> String {
    pattern
        .split('/')
        .map(|s| {
            if s.starts_with("[[...") {
                "[[...]]"
            } else if s.starts_with("[...") {
                "[...]"
            } else if s.starts_with('[') || s.starts_with('{') {
                "[]"
            } else {
                s
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(src: &str) -> Vec<(String, bool, bool)> {
        top_level(src)
            .functions
            .into_iter()
            .map(|f| (f.name, f.is_async, f.has_args))
            .collect()
    }

    #[test]
    fn top_level_functions() {
        let src = r##"
//! pub fn GET() in a comment /* "
/* nested /* pub fn PUT() {} */ still */
use krate::prelude::*;
const TEXT: &str = "} pub fn POST() { \" ";
const RAW: &str = r#"pub fn POST() { " "#;
const QUOTE: char = '"';
const BRACE: char = '{';
const ESC: char = '\'';
fn helper<'a>(s: &'a str) -> &'a str { s }
#[doc = "x"]
pub async fn GET(req: Request) -> Result<Response> { fn DELETE() {} todo!() }
pub(crate) fn PATCH( ) -> &'static str { "" }
pub async fn r#PUT<T>(
    // the request
    mut req: Request,
) {}
mod tests { pub fn HEAD() {} }
impl X { pub fn OPTIONS(&self) {} }
"##;
        assert_eq!(
            names(src),
            [
                ("helper".into(), false, true),
                ("GET".into(), true, true),
                ("PATCH".into(), false, false),
                ("r".into(), true, true),
            ]
        );
        let f = &top_level("\n  pub fn GET() {}").functions[0];
        assert_eq!((f.line, f.col, f.public), (2, 10, true));
    }

    #[test]
    fn budgets() {
        assert_eq!(seconds("60"), Some(60));
        assert_eq!(seconds("5 * 60u64"), Some(300));
        assert_eq!(seconds("3_600"), Some(3600));
        for bad in ["0", "3601", "1.5", "LIMIT", ""] {
            assert_eq!(seconds(bad), None, "{bad}");
        }
        let src = "pub const MAX_DURATION: u64 = 2 * 60;\npub fn ANY() {}\n";
        let r = route("/api/x".into(), Path::new("x.rs"), src).unwrap();
        assert_eq!(r.max_duration, Some(120));
    }

    #[test]
    fn files_without_a_public_handler_are_errors() {
        let e = route("/api/x".into(), Path::new("x.rs"), "async fn GET() {}").unwrap_err();
        assert_eq!(
            (e.line, e.col, e.message.as_str()),
            (1, 10, "the handler GET is private")
        );
        let e = route("/api/x".into(), Path::new("x.rs"), "pub fn get() {}").unwrap_err();
        assert!(e.hint.contains("_x.rs"), "{}", e.hint);
    }

    #[test]
    fn shapes_ignore_parameter_names() {
        assert_eq!(shape("/api/a/[id]"), shape("/api/a/{slug}"));
        assert_ne!(shape("/api/a/[id]"), shape("/api/a/[...id]"));
        assert_ne!(shape("/api/[...id]"), shape("/api/[[...id]]"));
    }
}
