//! Structured compiler diagnostics, the diagnostic code registry and escaping.
//!
//! Port of `packages/compiler/internal/diag` and `internal/escape`.

mod codes_table;
pub mod console;
pub mod docs;
pub mod escape;
pub mod params;
pub mod paths;
pub mod progress;
pub mod report;
pub mod term;
pub mod text;

use std::error::Error;
use std::fmt;

use serde::{Deserialize, Serialize};

pub use codes_table::CODES;

/// Where a prerendered error page shows the digest of a failure: the server
/// puts the digest there. Invisible in a file another server sends as it is.
pub const ERROR_DIGEST: &str = "\u{2063}\u{2064}\u{2063}";

/// Escapes text for HTML bodies and attributes. Alias of [`escape::html`].
pub fn escape_html(input: &str) -> String {
    escape::html(input)
}

/// Seriousness of a [`Diagnostic`]. The default is an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Fails the build (the Go zero value, serialized as absent).
    #[default]
    Error,
    /// Reported but does not fail the build.
    Warning,
}

impl Severity {
    fn is_error(&self) -> bool {
        *self == Severity::Error
    }
}

/// A stable diagnostic identifier such as `KR2001`. Empty means uncatalogued.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Code(pub String);

impl Code {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Code {
    fn from(s: &str) -> Self {
        Code(s.to_string())
    }
}

impl From<String> for Code {
    fn from(s: String) -> Self {
        Code(s)
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Registry entry for a diagnostic code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CodeInfo {
    pub code: &'static str,
    /// Short noun phrase.
    pub title: &'static str,
    /// Why the pattern is reported and what to do instead.
    pub explanation: &'static str,
}

/// Returns the registry entry for `code`.
pub fn lookup(code: &str) -> Option<&'static CodeInfo> {
    CODES
        .binary_search_by(|info| info.code.cmp(code))
        .ok()
        .map(|i| &CODES[i])
}

/// Returns every registered code, sorted.
pub fn codes() -> &'static [CodeInfo] {
    CODES
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// A single source-located diagnostic. The JSON form matches the Go type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Diagnostic {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub line: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub col: i64,
    #[serde(default)]
    pub message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// The offending source line, for caret rendering.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Severity::is_error")]
    pub severity: Severity,
    #[serde(default, skip_serializing_if = "Code::is_empty")]
    pub code: Code,
    /// Variable name of a KR8310 diagnostic. Not serialized.
    #[serde(skip)]
    pub env_name: String,
    /// Object (`process.env` or `import.meta.env`) of a KR8310 diagnostic.
    #[serde(skip)]
    pub env_root: String,
}

impl Diagnostic {
    /// Builds a diagnostic with a source line for caret rendering.
    pub fn new(
        file: impl Into<String>,
        line: i64,
        col: i64,
        message: impl Into<String>,
        hint: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        Self {
            file: file.into(),
            line,
            col,
            message: message.into(),
            hint: hint.into(),
            source: source.into(),
            ..Self::default()
        }
    }

    /// An error carrying only a message.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn with_code(mut self, code: impl Into<Code>) -> Self {
        self.code = code.into();
        self
    }

    pub fn with_span(
        mut self,
        file: impl Into<String>,
        line: impl Into<i64>,
        col: impl Into<i64>,
    ) -> Self {
        self.file = file.into();
        self.line = line.into();
        self.col = col.into();
        self
    }

    /// Sets the object and variable of a KR8310 diagnostic.
    pub fn with_env(mut self, root: &str, name: &str) -> Self {
        self.env_root = root.to_owned();
        self.env_name = name.to_owned();
        self
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    pub fn with_severity(mut self, severity: Severity) -> Self {
        self.severity = severity;
        self
    }

    pub fn is_warning(&self) -> bool {
        self.severity == Severity::Warning
    }

    fn headline(&self) -> String {
        let loc = if self.file.is_empty() {
            String::new()
        } else {
            format!("{}:", self.file)
        };
        let code = if self.code.is_empty() {
            String::new()
        } else {
            format!("[{}] ", self.code)
        };
        // Most messages about a whole file or project have no position.
        if self.line == 0 && self.col == 0 {
            let loc = if loc.is_empty() { loc } else { loc + " " };
            return format!("{loc}{code}{}", self.message);
        }
        format!("{loc}{}:{}: {code}{}", self.line, self.col, self.message)
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.headline())
    }
}

impl Error for Diagnostic {}

/// Extracts a [`Diagnostic`] from an error, walking the source chain. Other
/// errors become a diagnostic carrying only the message, with `false`.
pub fn from_error(err: &(dyn Error + 'static)) -> (Diagnostic, bool) {
    let mut cur: Option<&(dyn Error + 'static)> = Some(err);
    while let Some(e) = cur {
        if let Some(d) = e.downcast_ref::<Diagnostic>() {
            return (d.clone(), true);
        }
        cur = e.source();
    }
    (Diagnostic::error(err.to_string()), false)
}

/// Renders diagnostics with a source line and caret, joined by newlines.
pub fn format_diagnostics(diags: &[Diagnostic]) -> String {
    let mut out = String::new();
    for (i, d) in diags.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        write_diagnostic(&mut out, d);
    }
    out
}

/// Like [`format_diagnostics`] for a mixed list: [`Diagnostic`] values render
/// with a caret, any other error with its `Display` text.
pub fn format_errors(errs: &[&(dyn Error + 'static)]) -> String {
    let mut out = String::new();
    for (i, err) in errs.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        match err.downcast_ref::<Diagnostic>() {
            Some(d) => write_diagnostic(&mut out, d),
            None => out.push_str(&err.to_string()),
        }
    }
    out
}

fn write_diagnostic(out: &mut String, d: &Diagnostic) {
    out.push_str(&d.headline());
    if !d.source.is_empty() {
        out.push('\n');
        out.push_str(&d.source);
        out.push('\n');
        out.push_str(&caret_prefix(&d.source, d.col));
        out.push('^');
    }
    if !d.hint.is_empty() {
        out.push_str("\n  hint: ");
        out.push_str(&d.hint);
    }
}

/// Padding that places a caret under 1-based UTF-16 column `col` of `line`.
/// Tabs are copied so the caret lines up in a terminal.
fn caret_prefix(line: &str, col: i64) -> String {
    let mut out = String::new();
    let mut units: i64 = 0;
    for r in line.chars() {
        if units >= col - 1 {
            break;
        }
        out.push(if r == '\t' { '\t' } else { ' ' });
        units += if (r as u32) >= 0x10000 { 2 } else { 1 };
    }
    while units < col - 1 {
        out.push(' ');
        units += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_with_caret_and_hint() {
        let d = Diagnostic::new("a.tsx", 3, 5, "bad", "fix it", "  <div>").with_code("KR1001");
        assert_eq!(
            format_diagnostics(&[d]),
            "a.tsx:3:5: [KR1001] bad\n  <div>\n    ^\n  hint: fix it"
        );
    }

    #[test]
    fn registry_is_sorted_and_unique() {
        assert!(CODES.windows(2).all(|w| w[0].code < w[1].code));
        assert!(lookup("KR9001").is_some());
        assert!(lookup("KR0000").is_none());
    }

    #[test]
    fn from_error_downcasts() {
        let d = Diagnostic::error("x").with_span("f", 1u32, 2u32);
        let (got, ok) = from_error(&d);
        assert!(ok);
        assert_eq!(got, d);
        let io = std::io::Error::other("nope");
        assert_eq!(from_error(&io), (Diagnostic::error("nope"), false));
    }
}
