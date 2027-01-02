//! The client compiler: a module's React components into components that
//! run once on @krate/runtime.
//!
//! ```text
//! parse        oxc, in the module's own arena
//! strip TS     oxc_transformer (TypeScript only; JSX stays)
//! analyze      API imports, components and hooks, reassigned bindings
//! lower        lower.rs (bodies), hooks.rs, jsx.rs, class.rs
//! print        oxc_codegen
//! ```
//!
//! Compiled modules import the runtime as `krate:runtime` (its exports,
//! as `$name`) and the client helpers as `krate:client` (`$$name`, see
//! prelude.js and ids.js). The bundler maps both specifiers; the names each module
//! imports are reported, which is what runtime trimming works from.

mod api;
mod build;
mod class;
pub mod compact;
pub mod direct;
mod hook_exports;
mod hook_values;
mod hooks;
mod inert;
mod jsx;
mod live;
mod lower;
mod scan;
pub mod share;
mod state;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use krate_diag::Diagnostic;
use oxc_allocator::CloneIn;
use oxc_ast::ast::*;
use oxc_ast_visit::VisitMut;
use oxc_codegen::Codegen;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{SPAN, SourceType};
use oxc_transformer::{TransformOptions, Transformer};

pub use api::{Api, is_api_source, is_hook_name, is_runtime_api_source};
pub use hook_exports::{HookExport, HookExports, hook_exports};
pub use inert::{Export as InertExport, Exports as InertExports, Keys, inert_exports};
pub use live::{Live, live_exports, mentions_live};
pub use scan::{ReactiveExports, reactive_exports};
pub use state::{context_named, created_by};

/// The specifier compiled modules import the runtime from.
pub const RUNTIME_SPECIFIER: &str = "krate:runtime";
/// The specifier of the client helpers (prelude.js).
pub const CLIENT_SPECIFIER: &str = "krate:client";
/// The client helpers module: prelude.js, then the useId helpers of
/// ids.js.
pub const PRELUDE: &str = concat!(
    include_str!("prelude.js"),
    include_str!("css-scope.js"),
    include_str!("ids.js")
);
/// Starts the string that stands for an icon in a compiled module (see
/// [`ClientModule::icon_names`]).
const ICON_MARKER: &str = "krate:icon/";

/// Whether a string can name an icon (krate-build's icons checks it again).
fn is_icon_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

fn icon_marker(name: &str) -> String {
    format!("{ICON_MARKER}{name}")
}

/// `code` with a value in place of each icon it names: `value` gives its
/// JavaScript, or None for the name itself.
pub fn replace_icons<'c>(
    code: &'c str,
    mut value: impl FnMut(&str) -> Option<String>,
) -> std::borrow::Cow<'c, str> {
    let quoted = format!("\"{ICON_MARKER}");
    let mut out = String::new();
    let mut pos = 0;
    for (start, _) in code.match_indices(&quoted) {
        let from = start + quoted.len();
        let Some(end) = code[from..].find('"').map(|i| from + i) else {
            break;
        };
        let name = &code[from..end];
        if !is_icon_name(name) {
            continue;
        }
        out.push_str(&code[pos..start]);
        out.push_str(&value(name).unwrap_or_else(|| format!("\"{name}\"")));
        pos = end + 1;
    }
    if pos == 0 {
        return code.into();
    }
    out.push_str(&code[pos..]);
    out.into()
}

/// The helpers module with the pictures `<Icon name={computed}>` can show:
/// `table` is a JavaScript object, by name.
pub fn with_icon_table(prelude: &str, table: &str) -> String {
    const EMPTY: &str = "const iconAssets = new Map();";
    debug_assert!(prelude.contains(EMPTY));
    let filled = format!("const iconAssets = /* @__PURE__ */ new Map(Object.entries({table}));");
    prelude.replacen(EMPTY, &filled, 1)
}

/// The id prefix of the virtual modules that hold static inner HTML.
pub const LAZY_HTML_PREFIX: &str = "krate:html-";

/// The source of a lazy HTML module ([`ClientModule::lazy_html`]).
pub fn lazy_html_module(html: &str) -> String {
    format!("export default {}", serde_json::Value::from(html))
}

/// A compiled client module.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClientModule {
    pub code: String,
    /// The icons written on an `<Icon>`: `code` has a marker for each, which
    /// the bundler replaces ([`replace_icons`]).
    pub icon_names: BTreeSet<String>,
    /// Static inner HTML moved out of the module: the virtual module id
    /// the module imports lazily ([`LAZY_HTML_PREFIX`]) to the HTML.
    #[serde(default)]
    pub lazy_html: BTreeMap<String, String>,
    /// Runtime exports the module imports.
    pub runtime: BTreeSet<String>,
    /// Client helpers the module imports.
    pub client: BTreeSet<String>,
    /// Warnings (and errors for unsupported patterns).
    pub diagnostics: Vec<Diagnostic>,
    /// Names the module reads as `globalThis.<name>`: a package that uses
    /// the page's runtime through the global object (as Go's runtime
    /// script provides it) finds the runtime exports among them there.
    #[serde(default)]
    pub globals: BTreeSet<String>,
}

/// The names read as members of the global `globalThis` (not shadowed).
fn global_reads(program: &Program<'_>, semantic: &oxc_semantic::Semantic<'_>) -> BTreeSet<String> {
    struct V<'s> {
        scoping: &'s oxc_semantic::Scoping,
        out: BTreeSet<String>,
    }
    impl<'a> oxc_ast_visit::Visit<'a> for V<'_> {
        fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
            if let Expression::Identifier(id) = m.object.without_parentheses()
                && id.name == "globalThis"
                && id
                    .reference_id
                    .get()
                    .is_none_or(|r| self.scoping.get_reference(r).symbol_id().is_none())
            {
                self.out.insert(m.property.name.to_string());
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, m);
        }
    }
    let mut v = V {
        scoping: semantic.scoping(),
        out: BTreeSet::new(),
    };
    oxc_ast_visit::Visit::visit_program(&mut v, program);
    v.out
}

// Match the frontend's JSX support for JavaScript source modules.
fn client_source_type(path: &str) -> SourceType {
    let st = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
    st.with_jsx(st.is_jsx() || st.is_javascript())
}

/// Scans `source` for unshadowed `globalThis.<name>` reads without running the
/// client transform. Used for `krate.vendor` modules that read runtime globals.
pub fn scan_global_reads(path: &str, source: &str) -> BTreeSet<String> {
    if !source.contains("globalThis") {
        return BTreeSet::new();
    }
    krate_frontend::with_allocator(|alloc| {
        let st = client_source_type(path);
        let ret = Parser::new(alloc, source, st).parse();
        if ret.diagnostics.has_errors() {
            return BTreeSet::new();
        }
        let semantic = SemanticBuilder::new().build(&ret.program).semantic;
        global_reads(&ret.program, &semantic)
    })
}

impl ClientModule {
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| !d.is_warning())
    }
}

/// A parse or transform error at its line and column, with the line and
/// the parser's help.
fn syntax_error(path: &str, source: &str, e: &oxc_diagnostics::OxcDiagnostic) -> Diagnostic {
    let labels: &[oxc_diagnostics::LabeledSpan] = e.labels.as_ref();
    let offset = labels
        .first()
        .map_or(0, |l| l.offset() as usize)
        .min(source.len());
    let line_start = source[..offset].rfind('\n').map_or(0, |i| i + 1);
    let line_end = source[offset..]
        .find('\n')
        .map_or(source.len(), |i| offset + i);
    let line = source[..offset].matches('\n').count() as i64 + 1;
    let col = source[line_start..offset].encode_utf16().count() as i64 + 1;
    let mut d = Diagnostic::new(
        path,
        line,
        col,
        e.message.to_string(),
        e.help.as_deref().unwrap_or(""),
        &source[line_start..line_end],
    )
    .with_code("KR1001");
    if d.hint.is_empty()
        && let Some(second) = labels.get(1)
    {
        let at = (second.offset() as usize).min(source.len());
        let l = source[..at].matches('\n').count() + 1;
        let c = source[source[..at].rfind('\n').map_or(0, |i| i + 1)..at]
            .encode_utf16()
            .count()
            + 1;
        d.hint = match second.label() {
            Some("Opened here") => {
                let end = (at + second.len() as usize).min(source.len());
                opened_here(source.get(at..end).unwrap_or(""), l, c)
            }
            label => format!("{} ({l}:{c})", label.unwrap_or("related")),
        };
    }
    d
}

/// The hint for a tag or bracket without its end, from the text the parser
/// points at: a tag's name, or the bracket.
fn opened_here(text: &str, line: usize, col: usize) -> String {
    let (open, close) = match text.chars().next() {
        Some('<') => ("<>".to_owned(), "</>".to_owned()),
        Some('(') => ("(".to_owned(), ")".to_owned()),
        Some('[') => ("[".to_owned(), "]".to_owned()),
        Some('{') => ("{".to_owned(), "}".to_owned()),
        Some(c) if c.is_alphabetic() || matches!(c, '_' | '$') => {
            (format!("<{text}>"), format!("</{text}>"))
        }
        _ => return format!("opened here ({line}:{col})"),
    };
    format!("{open} was opened here ({line}:{col}); close it with {close}")
}

/// Compiles one module (`.tsx`, `.ts`, `.jsx`, `.js`) for the browser.
/// The createContext call-site prefix of a module: a number derived from
/// its root-relative path (FNV-1a), so no build-machine path reaches the
/// browser. Island builds key their copies of a module the same way.
pub fn context_site(root: &Path, path: &str) -> String {
    let root = krate_diag::paths::canonicalize(&root).unwrap_or_else(|_| root.to_path_buf());
    let p = Path::new(path);
    let p = krate_diag::paths::canonicalize(&p).unwrap_or_else(|_| p.to_path_buf());
    let rel = p.strip_prefix(&root).unwrap_or(&p);
    let rel = rel.to_string_lossy().replace('\\', "/");
    let mut h: u32 = 0x811c_9dc5;
    for b in rel.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h.to_string()
}

pub fn compile_module(path: &str, source: &str) -> Result<ClientModule, Vec<Diagnostic>> {
    compile_module_in(Path::new(""), path, source)
}

pub fn compile_module_in(
    root: &Path,
    path: &str,
    source: &str,
) -> Result<ClientModule, Vec<Diagnostic>> {
    compile_module_with(root, path, source, &BTreeSet::new())
}

/// [`compile_module_in`] knowing which local names this module imports
/// are module-level signal or memo getters of other modules (see
/// [`reactive_exports`]), so reading one renders reactively, or functions
/// that create state ([`created_by`]), which a component calls once, or
/// contexts ([`context_named`]).
pub fn compile_module_with(
    root: &Path,
    path: &str,
    source: &str,
    reactive_imports: &BTreeSet<String>,
) -> Result<ClientModule, Vec<Diagnostic>> {
    let imports = ImportFacts {
        reactive: reactive_imports.clone(),
        ..Default::default()
    };
    compile_module_full(root, path, source, &imports)
}

/// What the bundler knows about a module's imports.
#[derive(Clone, Debug, Default)]
pub struct ImportFacts {
    /// Local names of module-level signal and memo getters.
    pub reactive: BTreeSet<String>,
    /// Local names that are or hold live values (see [`live_exports`]).
    pub live: BTreeMap<String, Live>,
    /// What it imports that is shown to hold and read nothing that can
    /// change ([`inert_exports`], followed): local names, or `ns.member` for
    /// a namespace, with the keys of an object literal. Everything else it
    /// imports is live.
    pub inert: BTreeMap<String, Keys>,
    /// Local names of renderer boundary components, declared or imported.
    pub renderers: BTreeSet<String>,
    /// What the specifiers resolve to; None: decided by their text.
    pub resolved: Option<ResolvedImports>,
}

/// The imports that are compiled as this module is, by what they resolve
/// to: an alias can name project source, and a package can ship source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedImports {
    /// The specifiers of modules compiled here.
    pub source: BTreeSet<String>,
    /// The names that are custom hooks compiled here (`useCart`, `ns.useCart`
    /// for a namespace import), with the arguments they need.
    pub hooks: BTreeMap<String, usize>,
}

/// [`compile_module_with`] also knowing which local names it imports are
/// or hold live values (see [`live_exports`]), and which are renderer
/// boundary components (`@renderer`, `"use renderer"`, declared here or
/// imported): their call-site children are a scene description the
/// renderer evaluates, passed as `children: sceneChildren(() => [...])`.
pub fn compile_module_full(
    root: &Path,
    path: &str,
    source: &str,
    imported: &ImportFacts,
) -> Result<ClientModule, Vec<Diagnostic>> {
    krate_frontend::with_allocator(|alloc| {
    let source_type = client_source_type(path);
    let ret = Parser::new(alloc, source, source_type).parse();
    if ret.diagnostics.has_errors() {
        return Err(ret
            .diagnostics
            .errors()
            .map(|e| syntax_error(path, source, e))
            .collect());
    }
    let mut program = ret.program;
    // The TypeScript transform needs evaluated enum members.
    let scoping = SemanticBuilder::new()
        .with_enum_eval(true)
        .build(&program)
        .semantic
        .into_scoping();

    // TypeScript only: JSX is lowered below.
    let mut options = TransformOptions::default();
    options.jsx.jsx_plugin = false;
    options.jsx.display_name_plugin = false;
    options.jsx.refresh = None;
    let tr = Transformer::new(alloc, Path::new(path), &options)
        .build_with_scoping(scoping, &mut program);
    if tr.diagnostics.has_errors() {
        return Err(tr
            .diagnostics
            .errors()
            .map(|e| syntax_error(path, source, e))
            .collect());
    }

    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&program)
        .semantic;
    let globals = global_reads(&program, &semantic);
    let imports = api::ApiImports::collect(&program);
    let mut fns = scan::scan(&program, &semantic, &imports);
    fns.id_sites = krate_ir::ir::id_sites(root, path, &semantic, |e| {
        imports.api_of(semantic.scoping(), e) == Some(api::Api::UseId)
    });
    let creators = state::Creators::collect(&semantic, &imports, |name| {
        imported.reactive.contains(&created_by(name))
    });
    let mutable = scan::mutable_module_bindings(&semantic);
    let mut contexts = scan::context_bindings(&program, &semantic, &imports);
    let scope = semantic.scoping();
    contexts.extend(scope.iter_bindings_in(scope.root_scope_id()).filter(|&s| {
        scope
            .symbol_flags(s)
            .contains(oxc_syntax::symbol::SymbolFlags::Import)
            && imported
                .reactive
                .contains(&context_named(scope.symbol_name(s)))
    }));
    let plain = scan::plain_bindings(&semantic, &imports);
    let hook_imports = hook_bindings(&program, imported.resolved.as_ref());
    let mut inherited = rustc_hash::FxHashMap::default();
    let mut row_functions = rustc_hash::FxHashMap::default();
    let scope = semantic.scoping();
    for node in semantic.nodes().iter() {
        if let oxc_ast::AstKind::Class(class) = node.kind()
            && let Some(Expression::Identifier(id)) = class
                .heritage
                .as_ref()
                .map(|h| h.expression.without_parentheses())
            && let Some(sym) = id
                .reference_id
                .get()
                .and_then(|r| scope.get_reference(r).symbol_id())
            && let oxc_ast::AstKind::Class(base) =
                semantic.nodes().kind(scope.symbol_declaration(sym))
            && let Some(&pure) = fns.classes.get(&base.span.start)
        {
            fns.classes.insert(class.span.start, pure);
            let mut members = Vec::new();
            for member in base
                .body
                .body
                .iter()
                .chain(inherited.get(&base.span.start).into_iter().flatten())
            {
                let Some(name) = member.static_name() else {
                    continue;
                };
                if class.body.body.iter().any(|own| {
                        own.r#static() == member.r#static()
                            && own.static_name().as_ref() == Some(&name)
                }) {
                    continue;
                }
                members.push(member.clone_in_with_semantic_ids(alloc));
            }
            inherited.insert(class.span.start, members);
        }
        if let oxc_ast::AstKind::JSXElement(el) = node.kind()
            && node.scope_id() == scope.root_scope_id()
        {
            fns.module_elements.insert(el.span.start);
        }
        if let oxc_ast::AstKind::JSXElement(el) = node.kind()
            && matches!(el.opening_element.name.get_identifier_name().as_deref(), Some("title" | "meta" | "link"))
            && semantic.nodes().ancestor_kinds(node.id()).any(|ancestor| {
                matches!(ancestor, oxc_ast::AstKind::JSXElement(parent) if matches!(parent.opening_element.name.get_identifier_name().as_deref(), Some("svg" | "math" | "noscript")))
            })
        {
            fns.foreign_metadata.insert(el.span.start);
        }
        let oxc_ast::AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        let Some(member) = call.callee.as_member_expression() else {
            continue;
        };
        if member.static_property_name().and_then(|n| n.as_str()) != Some("map") {
            continue;
        }
        let [Argument::Identifier(id)] = call.arguments.as_slice() else {
            continue;
        };
        let Some(sym) = id
            .reference_id
            .get()
            .and_then(|r| scope.get_reference(r).symbol_id())
        else {
            continue;
        };
        if row_functions.contains_key(&sym) {
            continue;
        }
        if scope.symbol_is_mutated(sym) {
            continue;
        }
        let decl = semantic.nodes().kind(scope.symbol_declaration(sym));
        let callback = match decl {
            oxc_ast::AstKind::Function(f) if !f.r#async && !f.generator && f.body.is_some() => {
                let body = f.body.as_ref().expect("body");
                if !matches!(body.statements.as_slice(), [Statement::ReturnStatement(_)]) {
                    continue;
                }
                Expression::new_arrow_function_expression(
                    f.span,
                    false,
                    None,
                    f.params.clone_in_with_semantic_ids(alloc),
                    None,
                    ArrowFunctionBody::FunctionBody(body.clone_in_with_semantic_ids(alloc)),
                    &build::Gen::new(alloc),
                )
            }
            oxc_ast::AstKind::VariableDeclarator(d) => {
                let Some(e @ Expression::ArrowFunctionExpression(_)) = d.init.as_ref() else {
                    continue;
                };
                e.clone_in_with_semantic_ids(alloc)
            }
            _ => continue,
        };
        row_functions.insert(sym, callback);
    }
    let mut reactive = scan::reactive_module_bindings(&program);
    for stmt in &program.body {
        if let Statement::ImportDeclaration(d) = stmt {
            for spec in d.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportSpecifier(s) = spec
                    && (imported.reactive.contains(s.local.name.as_str())
                        // Reads the route's signal.
                        || (s.imported.name() == "krateCurrentRoute"
                            && d.source.value == "@krate/runtime"))
                    && let Some(sym) = s.local.symbol_id.get()
                {
                    reactive.insert(sym);
                }
            }
        }
    }
    let inert = inert::Inert::of_module(&program, &semantic, &fns, &imported.inert, &reactive);
    let scoping = semantic.into_scoping();
    let live = live::LiveValues::scan(&program, &scoping, imported);

    let mut lw = lower::Lower::new(
        build::Gen::new(alloc),
        &scoping,
        &imports,
        &fns,
        &mutable,
        &contexts,
        path,
        source,
    );
    lw.creators = creators;
    lw.plain = plain;
    lw.inherited = inherited;
    lw.row_functions = row_functions;
    lw.reactive = reactive;
    for (at, name) in &inert.hidden {
        lw.warning(
            "KR8301",
            *at,
            format!("{name} is fixed data where it is exported, so a component that shows it does not follow the signal this reads. Make this part of {name} in the module that exports it, or keep {name} in a signal"),
        );
    }
    lw.inert = inert;
    for sym in live.objects() {
        lw.binds.insert(sym, lower::Bind::Source);
    }
    lw.live = live;
    lw.hook_imports = hook_imports;
    lw.renderers = imported.renderers.clone();
    if !root.as_os_str().is_empty() {
        lw.context_site = Some(context_site(root, path));
    }
    lw.visit_program(&mut program);

    let runtime: BTreeSet<String> = lw.runtime.iter().map(|s| (*s).to_owned()).collect();
    let client: BTreeSet<String> = lw.client.iter().map(|s| (*s).to_owned()).collect();
    let mut head = Vec::new();
    if !runtime.is_empty() {
        let names: Vec<(String, String)> = runtime
            .iter()
            .map(|n| (n.clone(), format!("{}{n}", lw.prefix)))
            .collect();
        let refs: Vec<(&str, &str)> = names
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        head.push(lw.g.import(RUNTIME_SPECIFIER, &refs));
    }
    if !client.is_empty() {
        let names: Vec<(String, String)> = client
            .iter()
            .map(|n| (n.clone(), format!("{}${n}", lw.prefix)))
            .collect();
        let refs: Vec<(&str, &str)> = names
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        head.push(lw.g.import(CLIENT_SPECIFIER, &refs));
    }
    let icon_names = std::mem::take(&mut lw.icon_names);
    let lazy_html = std::mem::take(&mut lw.lazy_html);
    let diagnostics = std::mem::take(&mut lw.diagnostics);
    let mut body = lw.g.vec_from(head);
    body.extend(program.body.drain(..));
    program.body = body;
    let code = Codegen::new().build(&program).code;
    let output = Parser::new(alloc, &code, SourceType::mjs()).parse();
    let mut diagnostics_out = output.diagnostics;
    if !diagnostics_out.has_errors() {
        diagnostics_out = SemanticBuilder::new()
            .with_check_syntax_error(true)
            .build(&output.program)
            .diagnostics;
    }
    if diagnostics_out.has_errors() {
        return Err(diagnostics_out.errors().map(invalid_output(path)).collect());
    }
    Ok(ClientModule {
        icon_names,
        lazy_html,
        code,
        runtime,
        client,
        diagnostics,
        globals,
    })
    })
}

/// The hydration entry of a page: hydrates `#root` with the default
/// export of `page_specifier`, adopting the server-rendered markup.
pub fn hydration_entry(page_specifier: &str) -> ClientModule {
    hydration_entry_with_ids(page_specifier, None)
}

/// [`hydration_entry`] for a page whose server render called `useId`:
/// `ids` are the server ids in call order ([`krate_ir::PageIr::ids`]), which
/// the same calls take while hydrating, so the markup keeps them.
pub fn hydration_entry_with_ids(page_specifier: &str, ids: Option<&[String]>) -> ClientModule {
    krate_frontend::with_allocator(|alloc| {
    let g = build::Gen::new(alloc);
    let page = ImportDeclarationSpecifier::new_import_default_specifier(
        SPAN,
        BindingIdentifier::new(SPAN, g.ident("$Page"), &g),
        &g,
    );
    let import_page = Statement::ImportDeclaration(ImportDeclaration::boxed(
        SPAN,
        Some(g.vec_from([page])),
        StringLiteral::new(
            SPAN,
            oxc_str::JSStr::from_str_in(page_specifier, &g),
            None,
            &g,
        ),
        None,
        None,
        ImportOrExportKind::Value,
        &g,
    ));
    let ids = ids.filter(|ids| !ids.is_empty());
    let mut helpers = vec![("hydrateRoot", "$$hydrateRoot")];
    if ids.is_some() {
        helpers.push(("krateHydrateIds", "$$krateHydrateIds"));
    }
    let import_client = g.import(CLIENT_SPECIFIER, &helpers);
    let mut call = g.call(
        g.id("$$hydrateRoot"),
        vec![g.id("$Page"), g.object(vec![]), g.str("root")],
    );
    if let Some(ids) = ids {
        call = g.call(
            g.id("$$krateHydrateIds"),
            vec![
                g.array(ids.iter().map(|id| g.str(id)).collect()),
                g.arrow(&[], call),
            ],
        );
    }
    let program = Program::new(
        SPAN,
        SourceType::mjs(),
        "",
        g.vec(),
        None,
        g.vec(),
        g.vec_from([import_page, import_client, g.expr_stmt(call)]),
        &g,
    );
    ClientModule {
        icon_names: BTreeSet::new(),
        lazy_html: BTreeMap::new(),
        code: Codegen::new().build(&program).code,
        runtime: BTreeSet::new(),
        client: helpers.iter().map(|(n, _)| (*n).to_owned()).collect(),
        diagnostics: Vec::new(),
        globals: BTreeSet::new(),
    }
    })
}

/// The custom hooks a module imports and the arguments they need: by local
/// binding, and by member name for namespace imports.
#[derive(Debug, Default)]
pub(crate) struct HookImports {
    pub named: rustc_hash::FxHashMap<oxc_syntax::symbol::SymbolId, usize>,
    pub members: rustc_hash::FxHashMap<oxc_syntax::symbol::SymbolId, BTreeMap<String, usize>>,
}

fn hook_bindings(program: &Program<'_>, resolved: Option<&ResolvedImports>) -> HookImports {
    let mut out = HookImports::default();
    for s in &program.body {
        let Statement::ImportDeclaration(d) = s else {
            continue;
        };
        for spec in d.specifiers.iter().flatten() {
            let local = spec.local();
            let Some(sym) = local.symbol_id.get() else {
                continue;
            };
            let name = local.name.as_str();
            let Some(resolved) = resolved else {
                let src = d.source.value.as_str().unwrap_or("");
                if is_hook_name(name) && krate_diag::paths::is_path_specifier(src) {
                    out.named.insert(sym, 0);
                }
                continue;
            };
            if let ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) = spec {
                let prefix = format!("{name}.");
                let members: BTreeMap<String, usize> = resolved
                    .hooks
                    .iter()
                    .filter_map(|(n, args)| Some((n.strip_prefix(&prefix)?.to_owned(), *args)))
                    .collect();
                if !members.is_empty() {
                    out.members.insert(sym, members);
                }
            } else if let Some(args) = resolved.hooks.get(name) {
                out.named.insert(sym, *args);
            }
        }
    }
    out
}

/// The error for client code the compiler generated but cannot parse: an
/// internal limitation, uncoded with Go's hint as Go's code generator
/// reports it (KR5004 is the controlled-field lint).
fn invalid_output(path: &str) -> impl Fn(&oxc_diagnostics::OxcDiagnostic) -> Diagnostic + '_ {
    move |e| {
        Diagnostic::error(format!("{path}: invalid generated module: {}", e.message)).with_hint(
            "this is an internal compiler limitation; please report it with the snippet, and rewrite the construct with plain expressions meanwhile",
        )
    }
}

#[cfg(test)]
mod invalid_output_tests {
    #[test]
    fn a_tag_or_bracket_left_open_is_named() {
        let hint = |src: &str| {
            let alloc = oxc_allocator::Allocator::default();
            let ret = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
            let e = ret.diagnostics.errors().next().expect("a syntax error");
            super::syntax_error("a.tsx", src, e).hint
        };
        for (src, expected) in [
            (
                "const a = (\n  <h1 id=\"x\">Prices</h2>\n);",
                "<h1> was opened here (2:4); close it with </h1>",
            ),
            (
                "const a = <Tabs.Item>x</Tabs>;",
                "<Tabs.Item> was opened here (1:12); close it with </Tabs.Item>",
            ),
            (
                "const a = <>x</p>;",
                "<> was opened here (1:11); close it with </>",
            ),
            (
                "const a = [1, 2;",
                "[ was opened here (1:11); close it with ]",
            ),
        ] {
            assert_eq!(hint(src), expected, "{src}");
        }
    }

    // KR5004 is "controlled form field without onChange"; generated code
    // that does not parse is an internal error with Go's hint instead.
    #[test]
    fn invalid_generated_code_is_not_kr5004() {
        let d = super::invalid_output("a.tsx")(&oxc_diagnostics::OxcDiagnostic::error("bad"));
        assert!(d.code.is_empty());
        assert_eq!(d.message, "a.tsx: invalid generated module: bad");
        assert!(
            d.hint
                .starts_with("this is an internal compiler limitation")
        );
    }

    #[test]
    fn preserves_krate_package_side_effect_css_imports() {
        let src = r#"
import "react";
import "@krate/components/src/select/select.css";
export function Demo() {
    return <div>hi</div>;
}
"#;
        let out = super::compile_module("demo.tsx", src).expect("compile");
        assert!(
            out.code
                .contains(r#"import "@krate/components/src/select/select.css";"#),
            "expected side-effect CSS import from @krate/components to be preserved, got:\n{}",
            out.code
        );
        assert!(
            !out.code.contains(r#"import "react";"#),
            "expected bare runtime API side-effect import to be stripped, got:\n{}",
            out.code
        );
    }

    #[test]
    fn icons_are_markers_and_only_computed_names_use_the_table() {
        let compile = |tag: &str| {
            let src = format!(
                "import {{ Icon, createSignal }} from '@krate/runtime';\nexport function A(p: any) {{ const [on] = createSignal(false); return <div onClick={{p.go}}>{tag}</div>; }}"
            );
            super::compile_module("a.tsx", &src).expect("compile")
        };
        for (tag, names) in [
            (r#"<Icon name="lucide:a" size={20} />"#, "lucide:a"),
            (r#"<Icon name={(on() ? "b" : "c") as string} />"#, "b c"),
            (r#"<Icon name={on() && "b"} />"#, "b"),
            (r#"{on() ? <Icon name="b" class="x" /> : <Icon name="c" />}"#, "b c"),
        ] {
            let m = compile(tag);
            let found: Vec<&str> = m.icon_names.iter().map(String::as_str).collect();
            assert_eq!(found.join(" "), names, "{tag}");
            assert!(m.client.contains("icon") && !m.client.contains("iconNamed"), "{tag}");
            let filled = super::replace_icons(&m.code, |n| (n != "c").then(|| format!("[{n:?}]")));
            assert!(!filled.contains(super::ICON_MARKER), "{filled}");
            for name in names.split(' ') {
                let shown = if name == "c" { "\"c\"".into() } else { format!("[{name:?}]") };
                assert!(filled.contains(&shown), "{filled}");
            }
        }
        for (tag, names) in [
            ("<Icon name={p.icon} />", ""),
            (r#"<Icon name="b" {...p} />"#, "b"),
            (r#"<Icon name={p.icon || "b"} />"#, "b"),
            (r#"{on() ? <Icon name="b" /> : <Icon name={p.icon} />}"#, "b"),
        ] {
            let m = compile(tag);
            let found: Vec<&str> = m.icon_names.iter().map(String::as_str).collect();
            assert_eq!(found.join(" "), names, "{tag}");
            assert!(m.client.contains("iconNamed") && !m.client.contains("icon"), "{tag}");
        }
        let names = ["iconNamed".to_owned()].into();
        let (prelude, _) = crate::runtime::trimmed_prelude(&names);
        let filled = super::with_icon_table(&prelude, "{ a: 1 }");
        assert!(filled.contains("Object.entries({ a: 1 })"));
    }
}
