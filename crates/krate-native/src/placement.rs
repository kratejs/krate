//! Which code is host code.
//!
//! Host code runs in the native process. Code of the UI runs in the webview
//! and calls host code as async functions. Six things mark it, the first one
//! that is there counts:
//!
//! 1. a mark on a function: the decorator `@host`, or the string `"@host"` as
//!    the first statement of its body. `@build` marks host code that also runs
//!    while the app is built.
//! 2. the comment `// @host` in the first line of a file
//! 3. the name of a file, as in `db.host.ts`
//! 4. `hostFunctions` in the config: names of functions or paths
//! 5. `hostDirs` in the config
//!
//! A Go or Rust file is always host code. The mark on a function overrides its file for
//! that function only.

use std::collections::BTreeSet;
use std::path::Path;

use krate_config::Config;
use krate_diag::Diagnostic;
use krate_frontend::graph::directives::{
    ComponentClass, FileTier, directive_line, file_tier_sources, has_directive, is_path_in_dirs,
};
use krate_frontend::parse::Parsed;
use krate_jseval::tiers::TierScan;
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use rayon::prelude::*;

use crate::project::{
    Project, SourceFile, is_compiled, is_go, is_host_file_name, is_rust, is_script, names_of,
};
use crate::sites::{Site, collect, is_host_mark};

pub const DIRECTIVE: &str = "@host";
const CONFLICT: &str = "KR7170";
const COMPONENT: &str = "KR7171";
const CAPTURE: &str = "KR7172";

/// Why code is host code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Decorator,
    Body,
    Directive,
    FileName,
    HostFunctions,
    HostDirs,
    GoFile,
    RustFile,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Decorator => "decorator",
            Self::Body => "body string",
            Self::Directive => "directive",
            Self::FileName => "file name",
            Self::HostFunctions => "hostFunctions",
            Self::HostDirs => "hostDirs",
            Self::GoFile => "go file",
            Self::RustFile => "rust file",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFunc {
    pub name: String,
    pub source: Source,
    pub exported: bool,
    /// It is in a module of the UI, so the build has to take it out.
    pub inline: bool,
    /// The declaration in the text of the file, with its decorator and
    /// `export`. Empty for Go and Rust.
    pub range: std::ops::Range<usize>,
    pub line: usize,
    /// Marked with `@build`: it also runs while the app is built.
    pub build: bool,
}

/// A file with host code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostModule {
    pub path: std::path::PathBuf,
    pub rel: String,
    /// Why all of it is host code, when all of it is.
    pub whole: Option<Source>,
    /// For a whole module, the top-level functions that no mark takes out.
    pub funcs: Vec<HostFunc>,
}

#[derive(Debug, Default)]
pub struct Placement {
    /// In the order of their paths.
    pub modules: Vec<HostModule>,
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<String>,
}

impl Placement {
    pub fn module(&self, path: &Path) -> Option<&HostModule> {
        let at = self.modules.binary_search_by(|m| (*m.path).cmp(path));
        at.ok().map(|at| &self.modules[at])
    }
}

/// Decides what is host code in a project.
pub fn analyze(project: &Project<'_>) -> Placement {
    let found: Vec<Found> = project
        .files
        .par_iter()
        .map(|f| analyze_file(project, f))
        .collect();
    let mut all = Placement::default();
    let mut matched = BTreeSet::new();
    for file in found {
        matched.extend(file.matched);
        all.modules.extend(file.module);
        all.errors.extend(file.errors);
    }
    for entry in &project.config.host_functions {
        if !names_a_file(entry) && !matched.contains(entry) {
            all.warnings
                .push(format!("hostFunctions entry {entry:?} matches no function"));
        }
    }
    all
}

#[derive(Default)]
struct Found {
    module: Option<HostModule>,
    errors: Vec<Diagnostic>,
    /// The names of `hostFunctions` that are here.
    matched: BTreeSet<String>,
}

fn names_a_file(entry: &str) -> bool {
    let path = Path::new(entry);
    entry.contains(['/', '\\']) || is_script(path) || is_compiled(path)
}

fn is_entry_for(root: &Path, entry: &str, path: &Path) -> bool {
    let entry = krate_diag::paths::native(root.join(entry));
    let entry: std::path::PathBuf = entry.components().collect();
    entry == path || entry == path.with_extension("")
}

/// What makes the whole file host code, and how to say it.
fn whole_file(project: &Project<'_>, f: &SourceFile) -> Option<(Source, &'static str)> {
    let config: &Config = project.config;
    let listed = |e: &String| names_a_file(e) && is_entry_for(project.root, e, &f.path);
    if is_go(&f.path) {
        let what = "a `.go` file (Go files are always host code)";
        Some((Source::GoFile, what))
    } else if is_rust(&f.path) {
        let what = "a `.rs` file (Rust files are always host code)";
        Some((Source::RustFile, what))
    } else if has_directive(&f.text, DIRECTIVE) {
        Some((Source::Directive, "the `// @host` comment"))
    } else if is_host_file_name(&f.path) {
        Some((Source::FileName, "the `.host` file name"))
    } else if config.host_functions.iter().any(listed) {
        let what = "`hostFunctions` in the config";
        Some((Source::HostFunctions, what))
    } else if is_path_in_dirs(&f.path.to_string_lossy(), &config.host_dirs) {
        Some((Source::HostDirs, "`hostDirs` in the config"))
    } else {
        None
    }
}

/// The tiers that the file as a whole is given.
pub(crate) fn tiers_of(config: &Config, f: &SourceFile) -> Vec<FileTier> {
    file_tier_sources(
        &f.text,
        &f.path.to_string_lossy(),
        &config.server_components,
        &config.runtime_components,
        &config.server_dirs,
        &config.runtime_dirs,
    )
}

const ONE_SOURCE: &str = "a module or function is host code from one source: remove the marker that disagrees. A function-level marker (`@host`, `@client`, ...) overrides the file for that function only";

fn conflict(f: &SourceFile, what: &str, thing: &str, tier: &FileTier) -> Diagnostic {
    let class = tier.class.as_str();
    let message = format!(
        "conflicting placement: {what} makes this {thing} host code, but {} makes it a {class} component",
        tier.what
    );
    f.at_line(tier.line, CONFLICT, message, ONE_SOURCE)
}

fn go_functions(text: &str) -> Vec<HostFunc> {
    let exported = |(at, line): (usize, &str)| {
        let rest = line.strip_prefix("func")?;
        let name = rest.trim_start_matches([' ', '\t']);
        let end = name.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')?;
        let after = name[end..].trim_start_matches([' ', '\t']);
        let good = name.len() < rest.len()
            && name.starts_with(|c: char| c.is_ascii_uppercase())
            && after.starts_with(['(', '[']);
        good.then(|| HostFunc {
            name: name[..end].to_owned(),
            source: Source::GoFile,
            exported: true,
            inline: false,
            range: 0..0,
            line: at + 1,
            build: false,
        })
    };
    text.lines().enumerate().filter_map(exported).collect()
}

fn rust_functions(text: &str) -> Vec<HostFunc> {
    let all = krate_build::rustapi::scan::top_level(text).functions;
    let exported = all.into_iter().filter(|f| f.public).map(|f| HostFunc {
        name: f.name,
        source: Source::RustFile,
        exported: true,
        inline: false,
        range: 0..0,
        line: usize::try_from(f.line).unwrap_or(1),
        build: false,
    });
    exported.collect()
}

fn analyze_file(project: &Project<'_>, f: &SourceFile) -> Found {
    let mut found = Found::default();
    let config = project.config;
    let whole = whole_file(project, f);
    if is_go(&f.path) {
        if f.rel.ends_with("_test.go") {
            return found;
        }
        if let (Some((_, what)), Some(tier)) = (whole, tiers_of(config, f).first()) {
            found.errors.push(conflict(f, what, "file", tier));
        }
        found.module = Some(HostModule {
            path: f.path.clone(),
            rel: f.rel.clone(),
            whole: Some(Source::GoFile),
            funcs: go_functions(&f.text),
        });
        return found;
    }
    if is_rust(&f.path) {
        // API routes are a program of their own.
        if f.rel.starts_with("src/api/") {
            return found;
        }
        if let (Some((_, what)), Some(tier)) = (whole, tiers_of(config, f).first()) {
            found.errors.push(conflict(f, what, "file", tier));
        }
        found.module = Some(HostModule {
            path: f.path.clone(),
            rel: f.rel.clone(),
            whole: Some(Source::RustFile),
            funcs: rust_functions(&f.text),
        });
        return found;
    }
    let listed: Vec<&String> = config
        .host_functions
        .iter()
        .filter(|e| !names_a_file(e) && f.text.contains(&***e))
        .collect();
    let marked = has_marks(&f.text);
    if whole.is_none() && listed.is_empty() && !marked {
        return found;
    }
    f.parsed(|parsed, tiers| {
        let misplaced = tiers.is_some_and(|t| !t.errors.is_empty());
        if parsed.has_errors() || misplaced {
            // The build tells of errors in any other file.
            if whole.is_some() || marked {
                found.errors = syntax_errors(f, parsed, tiers);
            }
            return;
        }
        if let Some((_, what)) = whole {
            let mut all = tiers_of(config, f);
            all.extend(tiers.and_then(|t| {
                Some(FileTier {
                    what: format!("the @{} decorator on the default export", t.module_tier),
                    class: ComponentClass::from_tier(&t.module_tier)?,
                    line: 0,
                })
            }));
            if let Some(tier) = all.first() {
                found.errors.push(conflict(f, what, "module", tier));
            }
        }
        let whole = whole.map(|(source, _)| source);
        let sites = collect(parsed.program, tiers);
        let mut funcs = Vec::new();
        let mut names = None;
        for site in &sites {
            funcs.extend(host_function(f, site, whole, &listed, &mut found));
            if !site.top && whole.is_none() && site.is_host() && !site.is_component() {
                let names = names.get_or_insert_with(|| names_of(parsed.program));
                let errors = captures(f, names, site, &sites);
                found.errors.extend(errors);
            }
        }
        if whole.is_some() || !funcs.is_empty() {
            found.module = Some(HostModule {
                path: f.path.clone(),
                rel: f.rel.clone(),
                whole,
                funcs,
            });
        }
    });
    found
}

/// Whether a text may have marks for host code.
pub(crate) fn has_marks(text: &str) -> bool {
    text.contains("@host") || text.contains("@build")
}

fn syntax_errors(f: &SourceFile, parsed: &Parsed<'_>, tiers: Option<&TierScan>) -> Vec<Diagnostic> {
    let misplaced = tiers.iter().flat_map(|t| &t.errors).map(|e| {
        Diagnostic::new(
            &f.rel,
            e.line.into(),
            e.col.into(),
            &*e.message,
            &*e.hint,
            &*e.line_text,
        )
        .with_code(e.code)
    });
    let syntax = parsed.errors.iter().cloned().map(|mut e| {
        e.file.clone_from(&f.rel);
        e
    });
    misplaced.chain(syntax).collect()
}

/// The host function that a site is, if it is one.
fn host_function(
    f: &SourceFile,
    site: &Site<'_>,
    whole: Option<Source>,
    listed: &[&String],
    found: &mut Found,
) -> Option<HostFunc> {
    let (decorator, body) = (&*site.decorator, site.body_mark());
    let name = &site.name;
    if !decorator.is_empty() && !body.is_empty() && decorator != body {
        let message = format!(
            "conflicting placement on {name}: the @{decorator} decorator and the \"@{body}\" string in its body disagree"
        );
        found
            .errors
            .push(f.at(site.at, CONFLICT, message, ONE_SOURCE));
    }
    let mark = site.mark();
    let mut source = match (decorator, body) {
        ("", "") => None,
        ("", _) => Some(Source::Body),
        _ => Some(Source::Decorator),
    };
    let mut is_host = is_host_mark(mark);
    if site.top && listed.contains(&name) {
        found.matched.insert(name.clone());
        if mark.is_empty() {
            (is_host, source) = (true, Some(Source::HostFunctions));
        } else if !is_host {
            let message = format!(
                "conflicting placement on {name}: `hostFunctions` in the config makes it host code, but its @{mark} marker makes it a {mark} function"
            );
            found
                .errors
                .push(f.at(site.at, CONFLICT, message, ONE_SOURCE));
        }
    }
    is_host |= mark.is_empty() && whole.is_some();
    // What is inside of a function of a whole module goes with it.
    if !is_host || whole.is_some() && !site.top {
        return None;
    }
    let source = source.or(whole)?;
    if site.is_component() {
        let message = format!(
            "{name} is a component and cannot be host code (host code: {})",
            source.as_str()
        );
        let hint = format!(
            "host code runs in the native process and cannot render UI: use @server to render at build time, or keep {name} a client component and call a host function from it"
        );
        found.errors.push(f.at(site.at, COMPONENT, message, &hint));
        return None;
    }
    Some(HostFunc {
        name: name.clone(),
        source,
        exported: site.exported,
        inline: whole.is_none(),
        range: site.range.start as usize..site.range.end as usize,
        line: line_of(&f.text, site.at as usize),
        build: mark == "build",
    })
}

pub(crate) fn line_of(text: &str, at: usize) -> usize {
    let before = &text.as_bytes()[..at.min(text.len())];
    before.iter().filter(|b| **b == b'\n').count() + 1
}

/// An inline host function leaves the functions around it, so it cannot use
/// their variables. Another host function that leaves with it is fine.
fn captures(
    f: &SourceFile,
    semantic: &Semantic<'_>,
    site: &Site<'_>,
    all: &[Site<'_>],
) -> Vec<Diagnostic> {
    let Some(own) = site.fun.scope() else {
        return Vec::new();
    };
    let scoping = semantic.scoping();
    let inside: Span = site.fun.span();
    // What the function itself is bound to is not a variable of others.
    let leaves = |name: &str| all.iter().any(|s| !s.top && s.name == name && s.is_host());
    let mut used: Vec<(u32, &str)> = Vec::new();
    for scope in scoping.scope_ancestors(own).skip(1) {
        if scope == scoping.root_scope_id() {
            break;
        }
        for (name, symbol) in scoping.get_bindings(scope) {
            if leaves(name) {
                continue;
            }
            let uses = scoping.get_resolved_references(*symbol).map(|r| {
                let node = semantic.nodes().get_node(r.node_id());
                node.kind().span()
            });
            let first = uses.filter(|u| inside.contains_inclusive(*u));
            used.extend(first.map(|u| (u.start, &**name)).min());
        }
    }
    used.sort_unstable();
    let error = |(at, variable): (u32, &str)| {
        let name = &site.name;
        let message = format!(
            "host function {name} uses {variable}, which is declared in the enclosing component"
        );
        let hint = format!(
            "host code runs in the native process and cannot see the component's variables or signals: pass the value as an argument, e.g. {name}(..., {variable})"
        );
        f.at(at, CAPTURE, message, &hint)
    };
    used.into_iter().map(error).collect()
}

/// The line of the `// @host` comment.
pub(crate) fn host_comment_line(text: &str) -> usize {
    directive_line(text, DIRECTIVE)
}
