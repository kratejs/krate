//! `krate native package`: what people install, made of what a release built.

pub mod icons;
pub mod meta;
pub mod tree;

use krate_diag::Diagnostic;

type Result<T, E = Vec<Diagnostic>> = std::result::Result<T, E>;

/// An error of packaging, with the setting or the file it is about.
fn problem(
    code: &'static str,
    at: &str,
    message: impl Into<String>,
    hint: impl Into<String>,
) -> Vec<Diagnostic> {
    vec![Diagnostic::new(at, 1, 1, message, hint, "").with_code(code)]
}
