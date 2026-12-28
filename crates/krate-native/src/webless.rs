//! What an app uses that the native renderer, which has no web engine, cannot
//! provide. Two groups: what only a web engine has (KR7320, an error) and what
//! is not written yet (KR7321, a warning).
//!
//! A use that the code checks for first is its own handling and is not told.
//! Where that cannot be decided, an error becomes a warning. Code of packages
//! is not read; the known drawing libraries are told by their import.

mod detect;

use std::collections::BTreeMap;

use krate_config::native::NativeConfig;
use krate_diag::{Diagnostic, Severity};
use rayon::prelude::*;

use crate::placement::Placement;
use crate::project::{Project, SourceFile, is_go, is_script};

/// Needs a web engine.
pub const ENGINE: &str = "KR7320";
/// Not written yet.
pub const MISSING: &str = "KR7321";

/// Whether an app with these settings is checked.
pub fn wanted(native: &NativeConfig) -> bool {
    native.renderer == "native"
}

/// Errors and warnings in the order of files and lines: for each file, one for
/// each thing it uses, at the first place.
pub fn check(
    project: &Project<'_>,
    native: &NativeConfig,
    placement: &Placement,
    os: &str,
) -> Vec<Diagnostic> {
    let mut files: BTreeMap<String, SourceFile> = project
        .page_sources()
        .into_iter()
        .map(|f| (f.rel.clone(), f))
        .collect();
    for f in &project.files {
        files.entry(f.rel.clone()).or_insert_with(|| f.clone());
    }
    let files: Vec<SourceFile> = files.into_values().filter(|f| !is_test(&f.rel)).collect();
    let found: Vec<Vec<Diagnostic>> = files
        .par_iter()
        .map(|f| {
            if is_go(&f.path) {
                detect::go(f)
            } else if is_script(&f.path) {
                // Host code runs in the shell or a runtime, not in a page.
                let host = placement.module(&f.path).is_some_and(|m| m.whole.is_some());
                detect::script(f, host)
            } else {
                Vec::new()
            }
        })
        .collect();
    let mut out = config(project, native, os);
    out.extend(found.into_iter().flatten());
    ignore(&mut out, &native.lean.ignore);
    out.sort_by(|a, b| {
        let key = |d: &Diagnostic| (d.severity != Severity::Error, d.file.clone(), d.line);
        key(a).cmp(&key(b))
    });
    out
}

/// `native.lean.ignore` has the last word, for a use that the app handles in a
/// way this cannot see: errors of a listed code are warnings, and its warnings
/// are not told.
fn ignore(out: &mut Vec<Diagnostic>, codes: &[String]) {
    let listed = |d: &Diagnostic| {
        let code = d.code.as_str();
        codes.iter().any(|c| c.trim().eq_ignore_ascii_case(code))
    };
    out.retain(|d| !(d.is_warning() && listed(d)));
    for d in out.iter_mut().filter(|d| listed(d)) {
        d.severity = Severity::Warning;
    }
}

fn is_test(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.contains(".test.") || name.contains(".spec.") || name.ends_with("_test.go")
}

/// What the config asks of a window or a web engine.
fn config(project: &Project<'_>, native: &NativeConfig, os: &str) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    if !native.extensions.is_empty() {
        let message = "native.extensions: browser extensions are loaded by a web engine";
        let hint = "remove native.extensions, or set native.renderer to \"webview\"";
        out.push(project.in_config(ENGINE, message, hint));
    }
    let mut missing = |set: bool, name: &str, what: &str| {
        if set {
            let message = format!("{name}: the native renderer has no {what} yet");
            let hint = format!("remove {name}, or set native.renderer to \"webview\"");
            let mut d = project.in_config(MISSING, &message, &hint);
            d.severity = Severity::Warning;
            out.push(d);
        }
    };
    // The native renderer draws these on macOS and Windows.
    if os == "linux" {
        let window = &native.window;
        missing(
            window.transparent,
            "native.window.transparent",
            "transparent windows on Linux",
        );
        missing(
            !window.backdrop.is_empty(),
            "native.window.backdrop",
            "window backdrops on Linux",
        );
        missing(
            !window.vibrancy.is_empty(),
            "native.window.vibrancy",
            "vibrancy on Linux",
        );
    }
    missing(
        native.automation.is_some(),
        "native.automation",
        "automation endpoint",
    );
    out
}
