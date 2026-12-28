//! What a native build cannot do: it has no server, so nothing renders per
//! request, and there are no API routes, middleware and server actions.

use std::path::Path;

use krate_diag::Diagnostic;
use krate_frontend::graph::directives::{ComponentClass, has_directive, program_is_use_server};
use krate_jseval::tiers::TierScan;
use oxc_ast::ast::{
    BindingPattern, Declaration, Expression, ObjectPropertyKind, Program, Statement,
};
use oxc_span::GetSpan;
use rayon::prelude::*;

use crate::placement::{DIRECTIVE, has_marks, host_comment_line, tiers_of};
use crate::project::{Project, SourceFile, is_host_file_name, is_rust, is_script};
use crate::sites::collect;

const IN_WEB_BUILD: &str = "KR7173";
const SERVER_RENDERING: &str = "KR7174";
const API_ROUTE: &str = "KR7175";
const PLUGINS: &str = "KR7256";
const MIDDLEWARE: &str = "KR7176";
const RUNTIME_COMPONENT: &str = "KR7177";
const SERVER_ACTION: &str = "KR7178";

const API_DIR: &str = "src/api/";
const INSTEAD_OF_RUNTIME: &str =
    "use @server (build-time rendering) or a client component that loads its data from host code";
const INSTEAD_OF_ACTION: &str =
    "call an @host function (or a Go function) from the UI instead of a server action";
const PRERENDERED: &str =
    "remove it: every route is prerendered in a native build; load per-request data from host code";

/// Reports everything in a project that needs a server.
pub fn check(project: &Project<'_>) -> Vec<Diagnostic> {
    let config = project.config;
    let mut out = Vec::new();
    for (set, code, message, hint) in [
        (
            config.ssr.streaming,
            SERVER_RENDERING,
            "ssr.streaming is set, but a native build has no server",
            "remove ssr.streaming: every route is prerendered in a native build; load per-request data from host code",
        ),
        (
            config.ppr,
            SERVER_RENDERING,
            "ppr is set, but a native build has no server",
            "remove ppr: every route is prerendered in a native build",
        ),
        (
            !config.runtime_components.is_empty(),
            RUNTIME_COMPONENT,
            "runtimeComponents is set, but a native build renders no component per request",
            "remove runtimeComponents, or use serverComponents for build-time rendering",
        ),
        (
            !config.runtime_dirs.is_empty(),
            RUNTIME_COMPONENT,
            "runtimeDirs is set, but a native build renders no component per request",
            "remove runtimeDirs, or use serverDirs for build-time rendering",
        ),
    ] {
        if set {
            out.push(project.in_config(code, message, hint));
        }
    }
    let native = config.native.as_ref();
    if native.is_some_and(|n| !n.plugins.is_empty()) {
        let message = "native.plugins is set, but native plugins are Go packages that were linked into the shell, and this version compiles its shells ahead";
        let hint = "move the Go code of the plugin into host code of the app (src/lib/*.go) and remove native.plugins; see https://krate.js.org/docs/native/plugins/";
        out.push(project.in_config(PLUGINS, message, hint));
    }
    for name in [
        "middleware.ts",
        "middleware.js",
        "src/middleware.ts",
        "src/middleware.js",
    ] {
        if project.root.join(name).is_file() {
            let message = "middleware runs in front of a server, and a native build has no server";
            let hint = format!("remove {name}; do the check in host code or in the UI");
            out.push(Diagnostic::new(name, 1, 1, message, hint, "").with_code(MIDDLEWARE));
        }
    }
    let pages = project.pages_dir();
    let files = project.files.par_iter();
    out.par_extend(files.flat_map_iter(|f| check_file(project, f, pages.as_deref())));
    out
}

fn check_file(project: &Project<'_>, f: &SourceFile, pages: Option<&Path>) -> Vec<Diagnostic> {
    // Routes in Rust are a program of their own, for the site that the project
    // also is. Nothing of them is in the app.
    if is_rust(&f.path) {
        return Vec::new();
    }
    if f.rel.starts_with(API_DIR) {
        let name = f.rel.rsplit('/').next().unwrap_or_default();
        if name.starts_with('_') || name.ends_with("_test.go") {
            return Vec::new();
        }
        let message = format!(
            "API route {} has nothing to serve it: a native build has no HTTP server",
            f.rel
        );
        let hint = "move the logic into host code (a .rs or .go file or an @host function) and call it from the UI";
        return vec![Diagnostic::new(&f.rel, 1, 1, message, hint, "").with_code(API_ROUTE)];
    }
    if !is_script(&f.path) {
        return Vec::new();
    }
    let runtime = |t: &_| matches!(t, ComponentClass::Runtime);
    let mut out: Vec<Diagnostic> = tiers_of(project.config, f)
        .iter()
        .filter(|t| runtime(&t.class))
        .map(|t| {
            let message = format!(
                "runtime component: {} makes this file render per request, and a native build has no server",
                t.what
            );
            f.at_line(t.line, RUNTIME_COMPONENT, message, INSTEAD_OF_RUNTIME)
        })
        .collect();
    let in_pages = pages.is_some_and(|dir| f.path.starts_with(dir));
    let may_matter = ["@runtime", "use server", "async"];
    if in_pages || may_matter.iter().any(|m| f.text.contains(m)) {
        f.parsed(|parsed, tiers| {
            if !parsed.has_errors() {
                check_functions(f, parsed.program, tiers, &mut out);
                if in_pages {
                    page_options(f, parsed.program, &mut out);
                }
            }
        });
    }
    out
}

fn check_functions(
    f: &SourceFile,
    program: &Program<'_>,
    tiers: Option<&TierScan>,
    out: &mut Vec<Diagnostic>,
) {
    if tiers.is_some_and(|t| t.module_tier == "runtime") {
        let message = "runtime component: the @runtime decorator makes this file render per request, and a native build has no server";
        out.push(f.at_line(1, RUNTIME_COMPONENT, message.into(), INSTEAD_OF_RUNTIME));
    }
    if program_is_use_server(program, &|_| false) {
        let message = "server actions: this \"use server\" module is called through a server, and a native build has no server";
        out.push(f.at_line(1, SERVER_ACTION, message.into(), INSTEAD_OF_ACTION));
    }
    for site in collect(program, tiers) {
        let name = &site.name;
        let runtime = site.decorator == "runtime" || site.body_mark() == "runtime";
        if runtime {
            let message =
                format!("{name} is a runtime component, and a native build has no server");
            out.push(f.at(site.at, RUNTIME_COMPONENT, message, INSTEAD_OF_RUNTIME));
        } else if site.top && site.fun.is_async() && site.mark().is_empty() && site.is_component() {
            let message = format!(
                "{name} is an async component, which renders per request, and a native build has no server"
            );
            let hint = "make it synchronous and load data from host code, or use @server for build-time rendering";
            out.push(f.at(site.at, RUNTIME_COMPONENT, message, hint));
        }
        if site.is_action() {
            let message = format!(
                "server actions: {name} has a \"use server\" directive, and a native build has no server"
            );
            out.push(f.at(site.at, SERVER_ACTION, message, INSTEAD_OF_ACTION));
        }
    }
}

/// The exports of a page that ask for rendering per request.
fn page_options(f: &SourceFile, program: &Program<'_>, out: &mut Vec<Diagnostic>) {
    for statement in &program.body {
        let Statement::ExportDeclaration(export) = statement else {
            continue;
        };
        let Declaration::VariableDeclaration(variables) = &export.declaration else {
            continue;
        };
        for d in &variables.declarations {
            let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else {
                continue;
            };
            let init = init.get_inner_expression();
            let asks: Vec<String> = match &*id.name {
                "dynamic" => match init {
                    Expression::StringLiteral(s) if s.value == "force-dynamic" => {
                        vec!["dynamic = \"force-dynamic\"".into()]
                    }
                    _ => Vec::new(),
                },
                "revalidate" if !never_again(init) => vec!["revalidate".into()],
                "config" => config_options(init),
                _ => Vec::new(),
            };
            out.extend(asks.into_iter().map(|what| {
                let message = format!(
                    "`export const {what}` asks for request-time rendering, and a native build has no server"
                );
                f.at(export.span().start, SERVER_RENDERING, message, PRERENDERED)
            }));
        }
    }
}

/// `false` and `Infinity` keep a page as it was built.
fn never_again(e: &Expression<'_>) -> bool {
    match e {
        Expression::BooleanLiteral(b) => !b.value,
        Expression::Identifier(id) => id.name == "Infinity",
        _ => false,
    }
}

fn config_options(e: &Expression<'_>) -> Vec<String> {
    let Expression::ObjectExpression(object) = e else {
        return Vec::new();
    };
    let asks = |p: &ObjectPropertyKind<'_>| {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return None;
        };
        let key = p.key.static_name()?;
        let key = key.as_str()?;
        match (key, p.value.get_inner_expression()) {
            ("ssr" | "isr" | "streaming", Expression::BooleanLiteral(b)) if b.value => {
                Some(format!("config = {{ {key}: true }}"))
            }
            ("revalidate", Expression::NumericLiteral(n)) if n.value > 0.0 => {
                Some("config = { revalidate }".into())
            }
            _ => None,
        }
    };
    object.properties.iter().filter_map(asks).collect()
}

/// Reports marks for host code in a build for the web, where nothing runs it.
pub fn check_web_build(project: &Project<'_>) -> Vec<Diagnostic> {
    const HINT: &str =
        "host code only runs in a native build: remove the marker, or build with `krate native`";
    let mut out = Vec::new();
    for (list, message) in [
        (
            &project.config.host_functions,
            "hostFunctions is set, but this is a web build",
        ),
        (
            &project.config.host_dirs,
            "hostDirs is set, but this is a web build",
        ),
    ] {
        if !list.is_empty() {
            out.push(project.in_config(IN_WEB_BUILD, message, HINT));
        }
    }
    let scripts = project.files.par_iter().filter(|f| is_script(&f.path));
    out.par_extend(scripts.flat_map_iter(|f| {
        if is_host_file_name(&f.path) {
            let message = "the `.host` file name marks host code, but this is a web build";
            return vec![f.at_line(1, IN_WEB_BUILD, message.into(), HINT)];
        }
        if !has_marks(&f.text) {
            return Vec::new();
        }
        if has_directive(&f.text, DIRECTIVE) {
            let message = "the `// @host` comment marks host code, but this is a web build";
            let line = host_comment_line(&f.text);
            return vec![f.at_line(line, IN_WEB_BUILD, message.into(), HINT)];
        }
        f.parsed(|parsed, tiers| {
            if parsed.has_errors() {
                return Vec::new();
            }
            let sites = collect(parsed.program, tiers);
            let marked = sites.iter().filter(|s| s.is_host());
            let error = |s: &crate::sites::Site<'_>| {
                let message = format!(
                    "{} is marked @{}, but this is a web build",
                    s.name,
                    s.mark()
                );
                f.at(s.at, IN_WEB_BUILD, message, HINT)
            };
            marked.map(error).collect()
        })
    }));
    out
}
