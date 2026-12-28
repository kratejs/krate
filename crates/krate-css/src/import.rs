//! Go `import.go`: @import inlining and hoisting.

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use krate_frontend::resolve::fpath;

use crate::goutil::{
    contains, count, eq_fold, go_quote, into_string, join, lossy, rfind, to_lower, trim_left_set,
    trim_prefix, trim_space, trim_suffix,
};
use crate::scan::{
    css_skip_string, has_fold_at, is_css_space, is_word_end, match_paren, parse_url_token,
    skip_comment, stmt_end, unquote_css_string,
};

/// Maximum import nesting depth.
pub const MAX_IMPORT_DEPTH: usize = 256;
/// Maximum number of files read by one inlining pass.
pub const MAX_IMPORT_FILES: usize = 65536;

/// TailwindImportMode selects the handling of Tailwind package imports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TailwindImportMode {
    /// Resolve `tailwindcss` imports like any package (the default).
    #[default]
    Resolve,
    /// Leave them for the Tailwind directive pass.
    Keep,
}

/// MissingImport describes an @import of a local stylesheet that could not be
/// included.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MissingImport {
    pub target: String,
    /// The importing file ("" for the entry sheet).
    pub from: String,
    pub line: usize,
    pub col: usize,
    pub msg: String,
    /// Describes a failure other than a missing path.
    pub hint: String,
}

/// Resolves a package specifier from a directory to a file.
pub type ResolveFn<'a> = dyn FnMut(&str, &str) -> Option<String> + 'a;
/// Rewrites the text of an imported file given its directory.
pub type RewriteFn<'a> = dyn FnMut(&[u8], &str) -> Vec<u8> + 'a;
/// Receives a path.
pub type PathFn<'a> = dyn FnMut(&str) + 'a;

/// ImportOptions configures [`inline_imports_with`].
#[derive(Default)]
pub struct ImportOptions<'a> {
    /// The containment root; empty means the base directory.
    pub root: String,
    /// Extra directories whose .css files may be imported from outside root.
    pub allow_roots: Vec<String>,
    /// Trusted roots for bare package resolver results, including linked dependencies.
    pub package_roots: Vec<String>,
    /// Maps a specifier that is not a relative file (a package path) to an
    /// absolute file, or None.
    pub resolve: Option<Box<ResolveFn<'a>>>,
    /// Applied to the text of every imported file before its own imports are
    /// expanded; the second argument is the file's directory.
    pub rewrite_urls: Option<Box<RewriteFn<'a>>>,
    /// Called with every file that was read.
    pub on_read: Option<Box<PathFn<'a>>>,
    /// Receives a message for every import that could not be honoured.
    pub warn: Option<Box<dyn FnMut(String) + 'a>>,
    /// Receives missing or unreadable local imports instead of warn.
    pub missing: Option<Box<dyn FnMut(MissingImport) + 'a>>,
    /// How `tailwindcss` imports are treated.
    pub tailwind: TailwindImportMode,
}

fn is_tailwind_import(target: &[u8]) -> bool {
    target == b"tailwindcss" || target.starts_with(b"tailwindcss/")
}

/// InlineImports resolves and inlines @import directives; base_path is also
/// the containment root.
pub fn inline_imports(css: &str, base_path: &str) -> String {
    inline_imports_with(
        css,
        base_path,
        ImportOptions {
            root: base_path.to_string(),
            ..Default::default()
        },
    )
}

/// InlineImportsWith inlines top-level @import directives of css. base_dir is
/// the directory of the sheet css came from.
pub fn inline_imports_with(css: &str, base_dir: &str, opts: ImportOptions<'_>) -> String {
    into_string(inline_imports_with_bytes(css.as_bytes(), base_dir, opts))
}

/// InlineImportsWith on bytes.
pub fn inline_imports_with_bytes(
    css: &[u8],
    base_dir: &str,
    mut opts: ImportOptions<'_>,
) -> Vec<u8> {
    if !has_import(css) {
        return hoist_imports_bytes(css);
    }
    if opts.root.is_empty() {
        opts.root = base_dir.to_string();
    }
    let mut st = Importer {
        opts,
        files: 0,
        via_package: false,
        line: 0,
        col: 0,
        from: String::new(),
    };
    let mut out = Vec::with_capacity(css.len());
    let hoisted = st.inline(&mut out, css, base_dir, &[]);
    let body = if hoisted.is_empty() {
        out
    } else {
        let refs: Vec<&[u8]> = hoisted.iter().map(Vec::as_slice).collect();
        let mut b = join(&refs, b"\n");
        b.push(b'\n');
        b.extend_from_slice(&out);
        b
    };
    hoist_imports_bytes(&body)
}

fn has_import(css: &[u8]) -> bool {
    contains(&to_lower(css), b"@import")
}

struct Importer<'a> {
    opts: ImportOptions<'a>,
    files: usize,
    via_package: bool,
    line: usize,
    col: usize,
    from: String,
}

struct ImportStmt {
    target: Vec<u8>,
    prelude: Vec<u8>,
    /// The statement as written, without a trailing ';'.
    text: Vec<u8>,
}

/// parseImport parses the @import statement spanning css[start:end].
fn parse_import(css: &[u8], start: usize, end: usize) -> Option<ImportStmt> {
    let body = trim_suffix(&css[start..end], b";");
    let mut i = 7;
    while i < body.len() {
        if is_css_space(body[i]) {
            i += 1;
        } else if body[i] == b'/' && i + 1 < body.len() && body[i + 1] == b'*' {
            i = skip_comment(body, i);
        } else {
            break;
        }
    }
    if i >= body.len() {
        return None;
    }
    let target;
    if body[i] == b'"' || body[i] == b'\'' {
        let (t, e) = unquote_css_string(body, i);
        target = t;
        i = e;
    } else if has_fold_at(body, i, b"url(") {
        let tok = parse_url_token(body, i)?;
        target = tok.reference;
        i = tok.end;
    } else {
        return None;
    }
    Some(ImportStmt {
        target,
        prelude: trim_space(&body[i..]).to_vec(),
        text: trim_space(body).to_vec(),
    })
}

/// Go's error text for an errno, as printed by *os.PathError.
fn errno_text(e: &std::io::Error) -> String {
    // The numbers below are Unix's; Windows numbers its errors its own way.
    let raw = e.raw_os_error().filter(|_| cfg!(unix));
    match raw {
        Some(1) => "operation not permitted".into(),
        Some(2) => "no such file or directory".into(),
        Some(5) => "input/output error".into(),
        Some(6) => "no such device or address".into(),
        Some(12) => "cannot allocate memory".into(),
        Some(13) => "permission denied".into(),
        Some(19) => "no such device".into(),
        Some(20) => "not a directory".into(),
        Some(21) => "is a directory".into(),
        Some(23) => "too many open files in system".into(),
        Some(24) => "too many open files".into(),
        Some(36) => "file name too long".into(),
        Some(40) => "too many levels of symbolic links".into(),
        Some(n) => format!("errno {n}"),
        None => match e.kind() {
            std::io::ErrorKind::NotFound => "no such file or directory".into(),
            std::io::ErrorKind::PermissionDenied => "permission denied".into(),
            _ => e.to_string(),
        },
    }
}

/// os.ReadFile with Go's error text.
fn read_file(p: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    // Windows refuses to open a directory, and calls it a denied access.
    if std::fs::metadata(p).is_ok_and(|m| m.is_dir()) {
        return Err(format!("read {p}: is a directory"));
    }
    let mut f = std::fs::File::open(p).map_err(|e| format!("open {p}: {}", errno_text(&e)))?;
    let mut data = Vec::new();
    f.read_to_end(&mut data)
        .map_err(|e| format!("read {p}: {}", errno_text(&e)))?;
    Ok(data)
}

fn file_exists(p: &str) -> bool {
    std::fs::metadata(p).is_ok_and(|m| !m.is_dir())
}

/// filepath.Abs.
fn abs_path(p: &str) -> Option<String> {
    if fpath::is_abs(p) {
        return Some(fpath::clean(p));
    }
    let wd = std::env::current_dir().ok()?;
    Some(fpath::join2(&wd.to_string_lossy(), p))
}

/// withinPath reports whether target resolves to a location inside base.
pub fn within_path(base: &str, target: &str) -> bool {
    let Some(base_abs) = abs_path(base) else {
        return false;
    };
    let Ok(rel) = fpath::rel(&base_abs, target) else {
        return false;
    };
    rel != ".." && !rel.starts_with(&format!("..{}", fpath::SEP as char))
}

fn has_dot_dot_segment(spec: &str) -> bool {
    fpath::to_slash(spec).split('/').any(|s| s == "..")
}

/// isExternalImport: URLs and scheme-like targets.
fn is_external_import(p: &[u8]) -> bool {
    let lower = to_lower(trim_space(p));
    [
        &b"http://"[..],
        b"https://",
        b"//",
        b"data:",
        b"file:",
        b"about:",
        b"javascript:",
    ]
    .iter()
    .any(|pre| lower.starts_with(pre))
}

impl Importer<'_> {
    fn warn(&mut self, msg: String) {
        if let Some(w) = self.opts.warn.as_mut() {
            w(msg);
        }
    }

    fn import_failure(&mut self, target: &[u8], hint: &str, msg: String) {
        if let Some(m) = self.opts.missing.as_mut() {
            m(MissingImport {
                target: lossy(target).into_owned(),
                from: self.from.clone(),
                line: self.line,
                col: self.col,
                msg,
                hint: hint.to_string(),
            });
            return;
        }
        self.warn(msg);
    }

    fn inline(
        &mut self,
        out: &mut Vec<u8>,
        css: &[u8],
        dir: &str,
        chain: &[String],
    ) -> Vec<Vec<u8>> {
        let mut hoisted = Vec::new();
        let (mut level, mut i, mut last) = (0i64, 0usize, 0usize);
        while i < css.len() {
            let c = css[i];
            if c == b'/' && i + 1 < css.len() && css[i + 1] == b'*' {
                i = skip_comment(css, i);
            } else if c == b'"' || c == b'\'' {
                i = css_skip_string(css, i);
            } else if c == b'{' {
                level += 1;
                i += 1;
            } else if c == b'}' {
                if level > 0 {
                    level -= 1;
                }
                i += 1;
            } else if c == b'@'
                && level == 0
                && !chain.is_empty()
                && has_fold_at(css, i, b"@charset")
                && is_word_end(css, i + 8)
            {
                let Some(end) = stmt_end(css, i) else {
                    i += 1;
                    continue;
                };
                out.extend_from_slice(&css[last..i]);
                last = end;
                i = end;
            } else if c == b'@'
                && level == 0
                && has_fold_at(css, i, b"@import")
                && is_word_end(css, i + 7)
            {
                let Some(end) = stmt_end(css, i) else {
                    i += 1;
                    continue;
                };
                let Some(stmt) = parse_import(css, i, end) else {
                    let msg = format!(
                        "unsupported @import syntax {} left in place",
                        go_quote(trim_space(&css[i..end]))
                    );
                    self.warn(msg);
                    i = end;
                    continue;
                };
                out.extend_from_slice(&css[last..i]);
                self.line = 1 + count(&css[..i], b"\n");
                self.col = match rfind(&css[..i], b"\n") {
                    Some(k) => i - k,
                    None => i + 1,
                };
                last = end;
                i = end;
                self.from = chain.last().cloned().unwrap_or_default();
                let (hs, keep) = self.expand(out, &stmt, dir, chain);
                hoisted.extend(hs);
                if keep {
                    out.extend_from_slice(&stmt.text);
                    out.push(b';');
                }
            } else {
                i += 1;
            }
        }
        out.extend_from_slice(&css[last..]);
        hoisted
    }

    fn expand(
        &mut self,
        out: &mut Vec<u8>,
        stmt: &ImportStmt,
        dir: &str,
        chain: &[String],
    ) -> (Vec<Vec<u8>>, bool) {
        let tq = go_quote(&stmt.target);
        if stmt.target.contains(&0) {
            self.warn(format!(
                "@import {tq} contains a null byte and was not inlined"
            ));
            return (Vec::new(), true);
        }
        if is_external_import(&stmt.target) {
            let mut t = stmt.text.clone();
            t.push(b';');
            return (vec![t], false);
        }
        if self.opts.tailwind != TailwindImportMode::Resolve && is_tailwind_import(&stmt.target) {
            return (Vec::new(), true);
        }
        let Some(abs) = self.locate(&stmt.target, dir) else {
            return (Vec::new(), true);
        };
        // The importing file, or for the top-level sheet the directory it
        // is in: a package's own sheet may import its siblings.
        let Some(real) = self.allowed(&abs, Some(chain.last().map_or(dir, String::as_str))) else {
            self.warn(format!(
                "@import {tq} resolves to {abs}, outside the project root and the allowed import roots, and was not inlined (add its directory to cssImportRoots in krate.config, or import it through a package in node_modules)"
            ));
            return (Vec::new(), true);
        };
        if chain.contains(&real) {
            self.warn(format!("circular @import of {tq} skipped"));
            return (Vec::new(), false);
        }
        if chain.len() >= MAX_IMPORT_DEPTH || self.files >= MAX_IMPORT_FILES {
            self.import_failure(
                &stmt.target,
                "flatten long import chains or reduce repeated local imports",
                format!(
                    "@import {tq} exceeds the stylesheet expansion limit ({MAX_IMPORT_DEPTH} levels or {MAX_IMPORT_FILES} files)"
                ),
            );
            return (Vec::new(), true);
        }
        self.files += 1;
        let data = match read_file(&real) {
            Ok(d) => d,
            Err(e) => {
                self.import_failure(
                    &stmt.target,
                    "check that the stylesheet exists and is readable",
                    format!("@import {tq} could not be read: {e}"),
                );
                return (Vec::new(), true);
            }
        };
        if let Some(f) = self.opts.on_read.as_mut() {
            f(&abs);
        }
        let idir = fpath::dir(&abs);
        let text = match self.opts.rewrite_urls.as_mut() {
            Some(f) => f(&data, &idir),
            None => data,
        };
        let mut next_chain = chain.to_vec();
        next_chain.push(real);
        if stmt.prelude.is_empty() {
            let hs = self.inline(out, &text, &idir, &next_chain);
            out.push(b'\n');
            return (hs, false);
        }
        let mut nested = Vec::new();
        let hs = self.inline(&mut nested, &text, &idir, &next_chain);
        let (wrapped, cond) = wrap_import_prelude(&stmt.prelude, &nested);
        let hoisted = if cond {
            hs.iter().map(|h| self.condition_hoisted(h, stmt)).collect()
        } else {
            hs
        };
        out.extend_from_slice(&wrapped);
        out.push(b'\n');
        (hoisted, false)
    }

    fn condition_hoisted(&mut self, h: &[u8], outer: &ImportStmt) -> Vec<u8> {
        let Some(inner) = parse_import(h, 0, h.len()) else {
            return h.to_vec();
        };
        if !inner.prelude.is_empty() {
            self.warn(format!(
                "external {} inside conditional import {}: the outer condition cannot be combined and was dropped",
                go_quote(&inner.target),
                go_quote(&outer.target)
            ));
            return h.to_vec();
        }
        let mut v = trim_suffix(h, b";").to_vec();
        v.push(b' ');
        v.extend_from_slice(&outer.prelude);
        v.push(b';');
        v
    }

    fn locate(&mut self, target: &[u8], dir: &str) -> Option<String> {
        self.via_package = false;
        let t = lossy(trim_prefix(target, b"~")).into_owned();
        let tq = go_quote(target);
        // "/x" too: Windows does not count it as absolute.
        if t.starts_with('/') || fpath::is_abs(&fpath::from_slash(&t)) {
            let t = fpath::from_slash(&t);
            if file_exists(&t) {
                return Some(fpath::clean(&t));
            }
            self.import_failure(target, "", format!("@import {tq} not found"));
            return None;
        }
        let p = fpath::join2(dir, &fpath::from_slash(&t));
        if file_exists(&p) {
            return Some(p);
        }
        if let Some(r) = self.opts.resolve.as_mut()
            && let Some(p) = r(&t, dir)
            && !p.is_empty()
        {
            self.via_package = !t.starts_with('.') && !has_dot_dot_segment(&t);
            return Some(p);
        }
        self.import_failure(
            target,
            "",
            format!("@import {tq} not found (looked relative to {dir} and in node_modules)"),
        );
        None
    }

    fn allowed(&self, abs: &str, importer: Option<&str>) -> Option<String> {
        let real = fpath::eval_symlinks(abs).ok()?;
        let contains =
            |root: &String| fpath::eval_symlinks(root).is_ok_and(|base| within_path(&base, &real));
        let trusted = contains(&self.opts.root)
            || self.opts.package_roots.iter().any(|root| {
                fpath::eval_symlinks(root).is_ok_and(|base| {
                    within_path(&base, &real)
                        && (self.via_package
                            || importer.is_some_and(|p| {
                                within_path(
                                    &base,
                                    &fpath::eval_symlinks(p).unwrap_or_else(|_| p.to_owned()),
                                )
                            }))
                })
            })
            || (eq_fold(fpath::ext(&real).as_bytes(), b".css")
                && self.opts.allow_roots.iter().any(contains));
        trusted.then_some(real)
    }
}

/// wrapImportPrelude applies an `@import` prelude (layer, supports, media) to
/// the inlined content as nested at-rules. The flag reports a wrapper.
fn wrap_import_prelude(prelude: &[u8], css: &[u8]) -> (Vec<u8>, bool) {
    let mut p: &[u8] = trim_space(prelude);
    if p.is_empty() {
        return (css.to_vec(), false);
    }
    let mut layer: &[u8] = b"";
    let mut supports: Vec<u8> = Vec::new();
    let mut has_layer = false;
    if has_fold_at(p, 0, b"layer") && (p.len() == 5 || p[5] == b'(' || is_css_space(p[5])) {
        has_layer = true;
        let rest = trim_left_set(&p[5..], b" \t\r\n");
        if rest.starts_with(b"(") {
            if let Some(e) = match_paren(rest, 0)
                && e > 0
            {
                layer = trim_space(&rest[1..e]);
                p = trim_space(&rest[e + 1..]);
            }
        } else {
            p = trim_space(&p[5..]);
        }
    }
    if has_fold_at(p, 0, b"supports")
        && p.len() > 8
        && trim_left_set(&p[8..], b" ").starts_with(b"(")
    {
        let rest = trim_left_set(&p[8..], b" ");
        if let Some(e) = match_paren(rest, 0)
            && e > 0
        {
            supports = supports_condition(trim_space(&rest[1..e]));
            p = trim_space(&rest[e + 1..]);
        }
    }
    let media = p;
    let mut out = css.to_vec();
    if has_layer {
        let mut w = if layer.is_empty() {
            b"@layer{".to_vec()
        } else {
            let mut w = b"@layer ".to_vec();
            w.extend_from_slice(layer);
            w.push(b'{');
            w
        };
        w.extend_from_slice(&out);
        w.push(b'}');
        out = w;
    }
    if !media.is_empty() {
        let mut w = b"@media ".to_vec();
        w.extend_from_slice(media);
        w.push(b'{');
        w.extend_from_slice(&out);
        w.push(b'}');
        out = w;
    }
    if !supports.is_empty() {
        let mut w = b"@supports ".to_vec();
        w.extend_from_slice(&supports);
        w.push(b'{');
        w.extend_from_slice(&out);
        w.push(b'}');
        out = w;
    }
    let cond = has_layer || !media.is_empty() || !supports.is_empty();
    (out, cond)
}

/// supportsCondition turns the inside of `supports(...)` into an @supports
/// prelude: a bare declaration is parenthesised, a condition is kept.
fn supports_condition(inner: &[u8]) -> Vec<u8> {
    let l = to_lower(inner);
    if inner.starts_with(b"(") || l.starts_with(b"not ") || l.starts_with(b"not(") {
        return inner.to_vec();
    }
    if let Some(k) = inner.iter().position(|&c| c == b'(')
        && k > 0
        && !inner[..k].contains(&b':')
    {
        return inner.to_vec();
    }
    let mut v = b"(".to_vec();
    v.extend_from_slice(inner);
    v.push(b')');
    v
}

/// HoistImports on bytes.
pub fn hoist_imports_bytes(css: &[u8]) -> Vec<u8> {
    let lower = to_lower(css);
    if !contains(&lower, b"@import") && !contains(&lower, b"@charset") {
        return css.to_vec();
    }
    let mut charset: Vec<Vec<u8>> = Vec::new();
    let mut moved: Vec<Vec<u8>> = Vec::new();
    let mut out: Vec<u8> = Vec::with_capacity(css.len());
    let mut leading = true;
    let mut lead_end = 0usize;
    let (mut level, mut i, mut last) = (0i64, 0usize, 0usize);
    let flush = |out: &mut Vec<u8>, last: &mut usize, upto: usize| {
        out.extend_from_slice(&css[*last..upto]);
        *last = upto;
    };
    while i < css.len() {
        let c = css[i];
        if is_css_space(c) && level == 0 {
            i += 1;
        } else if c == b'/' && i + 1 < css.len() && css[i + 1] == b'*' {
            i = skip_comment(css, i);
        } else if c == b'"' || c == b'\'' {
            i = css_skip_string(css, i);
        } else if c == b'{' {
            level += 1;
            leading = false;
            i += 1;
        } else if c == b'}' {
            if level > 0 {
                level -= 1;
            }
            i += 1;
        } else if c == b'@' && level == 0 {
            let is_charset = has_fold_at(css, i, b"@charset") && is_word_end(css, i + 8);
            let is_import = has_fold_at(css, i, b"@import") && is_word_end(css, i + 7);
            let is_layer = has_fold_at(css, i, b"@layer") && is_word_end(css, i + 6);
            let end = stmt_end(css, i);
            match end {
                Some(end) if is_charset || is_import => {
                    let mut text = trim_space(&css[i..end]).to_vec();
                    if !text.ends_with(b";") {
                        text.push(b';');
                    }
                    if is_charset {
                        charset.push(text);
                        flush(&mut out, &mut last, i);
                        last = end;
                    } else if leading {
                        flush(&mut out, &mut last, end);
                        lead_end = out.len();
                    } else {
                        moved.push(text);
                        flush(&mut out, &mut last, i);
                        last = end;
                    }
                    i = end;
                }
                Some(end) if is_layer => {
                    if leading {
                        flush(&mut out, &mut last, end);
                        lead_end = out.len();
                    }
                    i = end;
                }
                _ => {
                    leading = false;
                    i += 1;
                }
            }
        } else {
            if level == 0 {
                leading = false;
            }
            i += 1;
        }
    }
    flush(&mut out, &mut last, css.len());
    if charset.is_empty() && moved.is_empty() {
        return css.to_vec();
    }
    let mut head = Vec::with_capacity(out.len() + 64);
    if let Some(cs) = charset.first() {
        head.extend_from_slice(cs);
        head.push(b'\n');
    }
    head.extend_from_slice(&out[..lead_end]);
    if !moved.is_empty() {
        head.push(b'\n');
        let refs: Vec<&[u8]> = moved.iter().map(Vec::as_slice).collect();
        head.extend_from_slice(&join(&refs, b"\n"));
        head.push(b'\n');
    }
    head.extend_from_slice(&out[lead_end..]);
    head
}

/// HoistImports moves @charset and @import statements that appear after other
/// rules to the top of the sheet. Leading @layer statements keep their place.
pub fn hoist_imports(css: &str) -> String {
    into_string(hoist_imports_bytes(css.as_bytes()))
}
