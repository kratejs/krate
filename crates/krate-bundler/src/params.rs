//! Page props and route params evaluated at build time.
//!
//! A page with props (a dynamic route's `params`) is compiled through a
//! small wrapper module beside it that renders it with those props, so
//! the page sees them exactly as the browser passes them. The params of a
//! dynamic route come from its `generateStaticParams` export, evaluated
//! with the same build-time evaluator through a wrapper that writes them
//! as JSON into its render.

use std::path::Path;

use krate_diag::Diagnostic;
use krate_ir::{IrContext, ModuleSet};
use oxc_allocator::Allocator;

use crate::app::KrateLoader;
use crate::client::ClientCompiler;
use crate::tiers::TierAnalyzer;

/// The name of a page's wrapper module (beside the page, so its relative
/// import resolves like the page's own).
fn wrapper_path(page: &Path, kind: &str) -> String {
    let dir = page.parent().unwrap_or(Path::new(""));
    let name = page
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    dir.join(format!("__krate_{kind}__{name}"))
        .to_string_lossy()
        .into_owned()
}

fn import_of(page: &Path) -> Result<String, Box<Diagnostic>> {
    let name = page
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| {
            Box::new(Diagnostic::error(format!(
                "{} has no file name",
                page.display()
            )))
        })?;
    serde_json::to_string(&format!("./{name}"))
        .map_err(|e| Box::new(Diagnostic::error(format!("{}: {e}", page.display()))))
}

/// The wrapper that renders `page` with `props` (a JSON object) and the
/// attributes `handlers`: its path and source.
pub(crate) fn props_wrapper(
    page: &Path,
    props: &str,
    handlers: &str,
) -> Result<(String, String), Box<Diagnostic>> {
    let value: serde_json::Value = serde_json::from_str(props).map_err(|e| {
        Box::new(Diagnostic::error(format!(
            "page props of {}: {e}",
            page.display()
        )))
    })?;
    let obj = value.as_object().ok_or_else(|| {
        Diagnostic::error(format!(
            "page props of {} are not an object",
            page.display()
        ))
    })?;
    let mut attrs = String::new();
    for (k, v) in obj {
        if !k
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
            || k.starts_with(|c: char| c.is_ascii_digit())
        {
            return Err(Box::new(Diagnostic::error(format!(
                "page prop {k:?} of {} is not an identifier",
                page.display()
            ))));
        }
        attrs.push_str(&format!(" {k}={{{v}}}"));
    }
    let src = format!(
        "import KratePage from {};\nexport default function KratePageProps() {{ return <KratePage{attrs}{handlers} />; }}\n",
        import_of(page)?
    );
    Ok((wrapper_path(page, "props"), src))
}

/// The params `generateStaticParams` returns for a dynamic route page,
/// each a JSON object of strings (or string arrays for catch-alls).
///
/// As in Go, only the function and what it depends on run: the page is
/// sliced to that closure, so its component and imports only the
/// component uses never load. The slice is evaluated statically first;
/// when that cannot decide (an async function, an API the static
/// evaluator lacks), it runs on the embedded JavaScript engine, and when
/// the page cannot be sliced, the whole page does.
pub fn static_params(
    page: &Path,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
    script: &ScriptEnv,
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, Box<Diagnostic>> {
    let at = |msg: String| Diagnostic::error(msg).with_span(page.to_string_lossy(), 0, 0);
    let ev = Evaluation {
        page,
        tiers,
        compiler,
        hosts,
        script,
    };
    match ev.export("generateStaticParams", Some("{ params: {} }"), &|v| {
        param_list(page, v).is_ok()
    }) {
        Ok(value) => param_list(page, &value),
        // QuickJS may release the failed allocation before the heap check.
        // A user can also explicitly throw null, so avoid claiming OOM.
        Err(e) if e == "null" => Err(Box::new(
            at("generateStaticParams failed with a null exception".into()).with_hint(
                "check for a thrown null value. Large route lists can exhaust the embedded JavaScript heap. Reduce the route count or set KRATE_JS_MEMORY_MB for this build",
            ),
        )),
        Err(e) => Err(Box::new(
            at(format!(
                "generateStaticParams could not be evaluated at build time: {e}"
            ))
            .with_code("KR1006")
            .with_hint(
                "return an array of params objects computed from literals, imports of the project and other build-time values",
            ),
        )),
    }
}

/// A build-time evaluation of exports of one module (a page or layout).
pub(crate) struct Evaluation<'e> {
    pub page: &'e Path,
    pub tiers: &'e TierAnalyzer,
    pub compiler: &'e ClientCompiler,
    pub hosts: Option<&'e dyn crate::sources::HostProvider>,
    pub script: &'e ScriptEnv,
}

impl Evaluation<'_> {
    /// The value of export `name` (called with `args`, a JavaScript
    /// expression, when given; a Promise is awaited). As in Go, only the
    /// export and what it depends on run: the module is sliced to that
    /// closure and evaluated statically; when that cannot decide (an
    /// async function, an API the static evaluator lacks) or `accept`
    /// rejects its result, the slice runs on the embedded JavaScript
    /// engine, and when the module cannot be sliced, the whole module.
    pub(crate) fn export(
        &self,
        name: &str,
        args: Option<&str>,
        accept: &dyn Fn(&serde_json::Value) -> bool,
    ) -> Result<serde_json::Value, String> {
        let page = self.page;
        let page_str = page.to_string_lossy();
        let source = self
            .compiler
            .read(&page_str)
            .map(|s| self.compiler.prepare(&page_str, s))
            .map_err(|_| format!("cannot read {}", page.display()))?;
        let slice = crate::slice::slice_module(page, &source, &[name]);
        let call = |base: &str| match args {
            Some(a) => format!("{base}({a})"),
            None => base.to_owned(),
        };
        let statically = |slice: Option<&str>| {
            static_eval(
                page,
                slice,
                name,
                &call(name),
                self.tiers,
                self.compiler,
                self.hosts,
                None,
            )
            .ok()
            .filter(|v| accept(v))
        };
        let js = format!(
            "(mod[{q}] !== undefined ? mod[{q}] : mod.default && mod.default[{q}])",
            q = serde_json::to_string(name).unwrap_or_default()
        );
        let js = match args {
            Some(a) => format!(
                "(() => {{ const f = {js}; if (typeof f !== \"function\") throw new Error({}); return f({a}); }})()",
                serde_json::to_string(&format!("{name} is not a function")).unwrap_or_default()
            ),
            None => js,
        };
        let root = self
            .script
            .node
            .as_ref()
            .map(|(root, _)| root.as_path())
            .or_else(|| self.compiler.project_root());
        let mut js_error = None;
        if let Some(slice) = &slice {
            if let Some(v) = statically(Some(&slice.source)) {
                return Ok(v);
            }
            match script_eval(page, Some(slice), &js, self.hosts, self.script, root) {
                Ok(v) => return Ok(v),
                Err(e) if crate::node_eval::needs_node(&e) => {
                    return match &self.script.node {
                        Some((root, runtime_dist)) => self
                            .node_eval(root, runtime_dist, Some(slice), &js)
                            .map_err(|ne| {
                                format!("{ne} (on Node, after the embedded engine failed: {e})")
                            }),
                        None => Err(e),
                    };
                }
                Err(e) => js_error = Some(e),
            }
        } else if let Some(v) = statically(None) {
            return Ok(v);
        }
        let err = match script_eval(page, None, &js, self.hosts, self.script, root) {
            Ok(v) => return Ok(v),
            Err(e) => js_error.unwrap_or(e),
        };
        match &self.script.node {
            Some((root, runtime_dist)) if crate::node_eval::needs_node(&err) => self
                .node_eval(root, runtime_dist, slice.as_ref(), &js)
                .map_err(|e| format!("{e} (on Node, after the embedded engine failed: {err})")),
            _ => Err(err),
        }
    }

    /// The export evaluated on Node (of the slice when there is one).
    fn node_eval(
        &self,
        root: &Path,
        runtime_dist: &Path,
        slice: Option<&crate::slice::ModuleSlice>,
        js: &str,
    ) -> Result<serde_json::Value, String> {
        let target = slice.map_or(self.page, |s| s.path.as_path());
        let dir = target.parent().unwrap_or(root);
        let source = format!(
            "import * as mod from {:?};\nexport default async function run() {{ return await {js}; }}\n",
            target.to_string_lossy()
        );
        let env: std::collections::BTreeMap<String, String> =
            self.script.env.clone().into_iter().collect();
        // Keep the slice virtual beside the page so relative imports resolve
        // without ever writing `.krate-slice-*` into the project's source tree.
        struct SliceBundle<'a>(Option<&'a crate::slice::ModuleSlice>);
        impl crate::bundler::Bundler for SliceBundle<'_> {
            fn bundle(
                &self,
                req: &crate::bundler::BundleRequest,
            ) -> Result<crate::bundler::BundleOutput, Vec<krate_diag::Diagnostic>> {
                let mut req = req.clone();
                if let Some(s) = self.0 {
                    req.virtual_modules
                        .insert(s.path.to_string_lossy().into_owned(), s.source.clone());
                }
                crate::RolldownBundler.bundle(&req)
            }
        }
        crate::node_eval::NodeEval {
            root,
            runtime_dist,
            // The virtual slice still imports the project's modules.
            // Preserve tsconfig aliases on the Node fallback too.
            tiers: Some(self.compiler.tiers().clone()),
            env: &env,
            bundler: &SliceBundle(slice),
        }
        .run(dir, &source)
    }
}

/// What build-time JavaScript sees: its `process.env`, and how project
/// imports resolve (path aliases).
#[derive(Clone, Default)]
pub struct ScriptEnv {
    pub env: std::collections::HashMap<String, String>,
    pub resolver: Option<std::sync::Arc<krate_frontend::Resolver>>,
    /// The project root and runtime, for a module the embedded engine
    /// cannot run (it fetches or needs a Node built-in): it then runs on
    /// Node, as in Go. None leaves such a module unevaluated.
    pub node: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// Modules that evaluations with clones of this environment share.
    pub modules: krate_jseval::ModuleCache,
}

/// What `generateMetadata` of the module at `path` returns for a route's
/// fallback template (`route` and `params` hold placeholders), when it does no
/// more with a param than write it. None when it does, or when the static
/// evaluator cannot tell (a fetch, searchParams): then only a call with the
/// request's params is right.
pub(crate) fn template_metadata(
    path: &Path,
    route: &krate_ir::PageRoute,
    params: &serde_json::Value,
    parent: &serde_json::Map<String, serde_json::Value>,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    const NAME: &str = "generateMetadata";
    let name = path.to_string_lossy();
    let source = compiler.prepare(&name, compiler.read(&name).ok()?);
    let slice = crate::slice::slice_module(path, &source, &[NAME])?;
    let source = without_async(&name, &slice.source);
    let parent = serde_json::to_string(parent).ok()?;
    let call = format!("{NAME}({{ params: {params} }}, {parent})");
    match static_eval(
        path,
        Some(&source),
        NAME,
        &call,
        tiers,
        compiler,
        hosts,
        Some(route),
    ) {
        Ok(serde_json::Value::Object(m)) => Some(m),
        _ => None,
    }
}

/// `source` without the `async` of its functions and its `await`s. With
/// values that are no promises both run the same; what does wait (an imported
/// async function, `.then()`) the static evaluator declines.
fn without_async(path: &str, source: &str) -> String {
    use oxc_ast::ast::{ArrowFunctionExpression, AwaitExpression, Function};
    use oxc_ast_visit::{Visit, walk};
    struct Words<'s>(&'s str, Vec<(usize, usize)>);
    impl Words<'_> {
        fn drop(&mut self, at: u32, word: &str) {
            let at = at as usize;
            if self.0[at..].starts_with(word) {
                self.1.push((at, at + word.len()));
            }
        }
    }
    impl<'a> Visit<'a> for Words<'_> {
        fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
            if f.r#async && !f.generator {
                self.drop(f.span.start, "async");
            }
            walk::walk_function(self, f, flags);
        }
        fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
            if f.r#async {
                self.drop(f.span.start, "async");
            }
            walk::walk_arrow_function_expression(self, f);
        }
        fn visit_await_expression(&mut self, e: &AwaitExpression<'a>) {
            self.drop(e.span.start, "await");
            walk::walk_await_expression(self, e);
        }
    }
    let alloc = Allocator::default();
    let st = oxc_span::SourceType::from_path(path)
        .unwrap_or_default()
        .with_module(true);
    let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
    let mut words = Words(source, Vec::new());
    words.visit_program(&ret.program);
    let mut out = source.to_owned();
    words.1.sort_unstable();
    for (start, end) in words.1.into_iter().rev() {
        out.replace_range(start..end, "");
    }
    out
}

/// Evaluates `generateStaticParams` with the static evaluator: of the
/// page's `slice` (standing at the page's place), or imported from the
/// page itself. With the `route` of a fallback template it fails when the
/// value depends on what a param says.
#[allow(clippy::too_many_arguments)]
fn static_eval(
    page: &Path,
    slice: Option<&str>,
    name: &str,
    expr: &str,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
    route: Option<&krate_ir::PageRoute>,
) -> Result<serde_json::Value, String> {
    let ctx = IrContext::default();
    let alloc = Allocator::default();
    let mut set = ModuleSet::new();
    let module = match slice {
        Some(s) => s.to_owned(),
        None => format!(
            "import {{ {name} }} from {};\n",
            import_of(page).map_err(|e| e.message)?
        ),
    };
    let src = format!(
        "{module}\nconst __krateStaticParams = {expr};\nexport default function KrateStaticParams() {{ return <template data-json={{JSON.stringify(__krateStaticParams)}} />; }}\n"
    );
    let path = wrapper_path(page, "params");
    let id = set
        .add_entry(&alloc, &path, &src, &ctx.tiers)
        .map_err(|_| "the page does not parse".to_owned())?;
    set.load_imports(&alloc, &ctx.tiers, &KrateLoader { tiers, compiler });
    let host_modules = hosts.map(|h| h.for_page(&format!("params:{}", page.display())));
    let ir = krate_ir::compile_page_routed(
        &ctx,
        &alloc,
        &set,
        id,
        &[],
        host_modules.as_deref(),
        route.cloned(),
    )
    .map_err(|e| e.to_string())?;
    if ir.examines_params {
        return Err("it depends on what a param says".to_owned());
    }
    let html = krate_ir::html::render_page(&ir, Default::default());
    let unknown = || "unknown at build time".to_owned();
    let start = html.find("data-json=\"").ok_or_else(unknown)? + "data-json=\"".len();
    let end = start + html[start..].find('"').ok_or_else(unknown)?;
    serde_json::from_str(&unescape_attr(&html[start..end])).map_err(|_| unknown())
}

/// Runs `generateStaticParams` on the embedded JavaScript engine and
/// awaits it: of `slice` when given (in place of the page), else of the
/// page itself.
fn script_eval(
    page: &Path,
    slice: Option<&crate::slice::ModuleSlice>,
    expr: &str,
    hosts: Option<&dyn crate::sources::HostProvider>,
    script: &ScriptEnv,
    root: Option<&Path>,
) -> Result<serde_json::Value, String> {
    let dir = page.parent().unwrap_or(Path::new("")).to_path_buf();
    let target = slice.map_or(page, |s| s.path.as_path());
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let spec = serde_json::to_string(&format!("./{name}")).map_err(|e| e.to_string())?;
    let source = format!(
        "import * as mod from {spec};\nPromise.resolve().then(() => {expr}).then((r) => {{ globalThis.{result} = r === undefined ? null : r; }}, (e) => {{ globalThis.{error} = String((e && e.message) || e); }});\n",
        result = krate_jseval::RESULT_GLOBAL,
        error = krate_jseval::ERROR_GLOBAL,
    );
    let mut virtual_files = std::collections::HashMap::new();
    if let Some(s) = slice {
        virtual_files.insert(s.path.clone(), s.source.clone());
    }
    // Host modules (krate/content) become virtual files with all their
    // data; path aliases resolve as the build resolves them.
    let mut host_paths = Vec::new();
    if let Some(h) = hosts {
        for spec in h.specifiers() {
            if let Some(module) = h.eval_module(spec) {
                let path = dir.join(format!(
                    "__krate_host__{}.js",
                    spec.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
                ));
                virtual_files.insert(path.clone(), module);
                host_paths.push(((*spec).to_owned(), path));
            }
        }
    }
    // generateStaticParams / metadata run on the server/build side: JSX
    // compiles to a stub and `server-only` is a no-op (Go's MarkerPackagesPlugin).
    let jsx = dir.join("__krate_jsx_stub__.js");
    virtual_files.insert(jsx.clone(), JSX_STUB.into());
    host_paths.push((format!("{JSX_STUB_SOURCE}/jsx-runtime"), jsx.clone()));
    host_paths.push((format!("{JSX_STUB_SOURCE}/jsx-dev-runtime"), jsx));
    let server_only = dir.join("__krate_server_only__.js");
    virtual_files.insert(server_only.clone(), "export {};\n".into());
    host_paths.push(("server-only".into(), server_only));
    let resolver = script.resolver.clone();
    let hook: krate_jseval::ResolveHook =
        std::sync::Arc::new(move |importer: &Path, spec: &str| {
            if let Some((_, p)) = host_paths.iter().find(|(s, _)| s == spec) {
                return Some(p.clone());
            }
            if spec.starts_with('.') || krate_diag::paths::is_path_specifier(spec) {
                return None;
            }
            // Only aliases into the project; packages resolve as Node does.
            let r = resolver
                .as_ref()?
                .try_resolve(&importer.to_string_lossy(), spec)?;
            (!krate_frontend::resolve::in_node_modules(&r)).then(|| r.into())
        });
    krate_jseval::eval(&krate_jseval::Options {
        source,
        // Keep imports next to the entry while process.cwd() and
        // relative fs reads use the same project root as Node.
        resolve_dir: root.unwrap_or(&dir).to_path_buf(),
        sourcefile: Some(
            std::path::absolute(dir.join("__krate_static_params.ts"))
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .into_owned(),
        ),
        env: script.env.clone(),
        await_jobs: true,
        node_shims: true,
        jsx_import_source: Some(JSX_STUB_SOURCE.into()),
        virtual_files,
        resolve_import: Some(hook),
        modules: Some(script.modules.clone()),
        ..Default::default()
    })
    .map_err(|e| e.to_string())
}

/// Result of attempting static build-time evaluation of a module export.
pub(crate) enum StaticExportOutcome {
    Evaluated(serde_json::Value),
    NeedsJs(Option<crate::slice::ModuleSlice>),
}

/// Slices `page` for export `name` and attempts pure static evaluation.
/// Returns `NeedsJs(slice)` when embedded JS evaluation is required.
pub(crate) fn try_static_export(
    page: &Path,
    name: &str,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
    accept: &dyn Fn(&serde_json::Value) -> bool,
) -> Result<StaticExportOutcome, String> {
    let page_str = page.to_string_lossy();
    let source = compiler
        .read(&page_str)
        .map(|s| compiler.prepare(&page_str, s))
        .map_err(|_| format!("cannot read {}", page.display()))?;
    let slice = crate::slice::slice_module(page, &source, &[name]);
    let statically = |s: Option<&str>| {
        static_eval(page, s, name, name, tiers, compiler, hosts, None)
            .ok()
            .filter(|v| accept(v))
    };
    if let Some(s) = &slice {
        if let Some(v) = statically(Some(&s.source)) {
            return Ok(StaticExportOutcome::Evaluated(v));
        }
    } else if let Some(v) = statically(None) {
        return Ok(StaticExportOutcome::Evaluated(v));
    }
    Ok(StaticExportOutcome::NeedsJs(slice))
}

/// One item for `batch_script_eval`: a module path, export name, optional JS
/// call arguments (for functions like `generateMetadata`), and optional slice.
pub(crate) struct BatchEvalItem<'a> {
    pub page: &'a Path,
    pub name: &'a str,
    pub args: Option<&'a str>,
    pub slice: Option<&'a crate::slice::ModuleSlice>,
}

/// Evaluates multiple module exports (static values or async functions) in a
/// single QuickJS runtime so shared dependencies (e.g. `zod`, env/site-url
/// helpers) and dynamic-route modules are resolved, transpiled, and
/// initialized once across the entire build.
pub(crate) fn batch_script_eval(
    items: &[BatchEvalItem<'_>],
    hosts: Option<&dyn crate::sources::HostProvider>,
    script: &ScriptEnv,
    root: &Path,
) -> Result<Vec<Result<serde_json::Value, String>>, String> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let mut virtual_files = std::collections::HashMap::new();
    let mut host_paths: Vec<(String, std::path::PathBuf)> = Vec::new();
    if let Some(h) = hosts {
        for spec in h.specifiers() {
            if let Some(module) = h.eval_module(spec) {
                let path = root.join(format!(
                    "__krate_host__{}.js",
                    spec.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
                ));
                virtual_files.insert(path.clone(), module);
                host_paths.push(((*spec).to_owned(), path));
            }
        }
    }
    let jsx = root.join("__krate_jsx_stub__.js");
    virtual_files.insert(jsx.clone(), JSX_STUB.into());
    host_paths.push((format!("{JSX_STUB_SOURCE}/jsx-runtime"), jsx.clone()));
    host_paths.push((format!("{JSX_STUB_SOURCE}/jsx-dev-runtime"), jsx));
    let server_only = root.join("__krate_server_only__.js");
    virtual_files.insert(server_only.clone(), "export {};\n".into());
    host_paths.push(("server-only".into(), server_only));

    // Deduplicate identical `(page, name)` modules so dynamic routes with many
    // `generateStaticParams` entries share one imported ESM module in QuickJS.
    let mut module_specs: std::collections::HashMap<(std::path::PathBuf, String), String> =
        std::collections::HashMap::new();
    let mut imports_js = String::from("const __out = {};\nPromise.all([\n");
    for (idx, item) in items.iter().enumerate() {
        let key = (item.page.to_path_buf(), item.name.to_owned());
        let spec = module_specs
            .entry(key)
            .or_insert_with(|| {
                let spec = format!("__krate_batch_{idx}__");
                let target = if let Some(s) = item.slice {
                    let base = item
                        .page
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "mod.tsx".into());
                    let vpath = item
                        .page
                        .with_file_name(format!(".krate-slice-{idx}-{base}"));
                    virtual_files.insert(vpath.clone(), s.source.clone());
                    vpath
                } else {
                    item.page.to_path_buf()
                };
                host_paths.push((spec.clone(), target));
                spec
            })
            .clone();
        let q = serde_json::to_string(item.name).map_err(|e| e.to_string())?;
        if let Some(args) = item.args {
            let not_fn = serde_json::to_string(&format!("{} is not a function", item.name))
                .map_err(|e| e.to_string())?;
            imports_js.push_str(&format!(
                "  import({spec:?}).then((mod) => {{\n    const f = mod[{q}] !== undefined ? mod[{q}] : mod.default && mod.default[{q}];\n    if (typeof f !== \"function\") throw new Error({not_fn});\n    return f({args});\n  }}).then((v) => {{\n    __out[{idx}] = {{ ok: true, value: v === undefined ? null : v }};\n  }}, (e) => {{\n    __out[{idx}] = {{ ok: false, error: String((e && e.message) || e) }};\n  }}),\n"
            ));
        } else {
            imports_js.push_str(&format!(
                "  import({spec:?}).then((mod) => {{\n    try {{\n      const v = mod[{q}] !== undefined ? mod[{q}] : mod.default && mod.default[{q}];\n      __out[{idx}] = {{ ok: true, value: v === undefined ? null : v }};\n    }} catch (e) {{\n      __out[{idx}] = {{ ok: false, error: String((e && e.message) || e) }};\n    }}\n  }}, (e) => {{\n    __out[{idx}] = {{ ok: false, error: String((e && e.message) || e) }};\n  }}),\n"
            ));
        }
    }
    imports_js.push_str(&format!(
        "]).then(() => {{ globalThis.{result} = __out; }}, (e) => {{ globalThis.{error} = String((e && e.message) || e); }});\n",
        result = krate_jseval::RESULT_GLOBAL,
        error = krate_jseval::ERROR_GLOBAL,
    ));

    let resolver = script.resolver.clone();
    let hook: krate_jseval::ResolveHook =
        std::sync::Arc::new(move |importer: &Path, spec: &str| {
            if let Some((_, p)) = host_paths.iter().find(|(s, _)| s == spec) {
                return Some(p.clone());
            }
            if spec.starts_with('.') || krate_diag::paths::is_path_specifier(spec) {
                return None;
            }
            let r = resolver
                .as_ref()?
                .try_resolve(&importer.to_string_lossy(), spec)?;
            (!krate_frontend::resolve::in_node_modules(&r)).then(|| r.into())
        });
    let val = krate_jseval::eval(&krate_jseval::Options {
        source: imports_js,
        resolve_dir: root.to_path_buf(),
        sourcefile: Some(
            std::path::absolute(root.join("__krate_meta_batch.ts"))
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .into_owned(),
        ),
        env: script.env.clone(),
        await_jobs: true,
        node_shims: true,
        jsx_import_source: Some(JSX_STUB_SOURCE.into()),
        virtual_files,
        resolve_import: Some(hook),
        modules: Some(script.modules.clone()),
        ..Default::default()
    })
    .map_err(|e| e.to_string())?;

    let map = val
        .as_object()
        .ok_or_else(|| "batch metadata evaluation did not return an object".to_owned())?;
    let mut results = Vec::with_capacity(items.len());
    for idx in 0..items.len() {
        let entry = map.get(&idx.to_string()).and_then(|v| v.as_object());
        match entry {
            Some(obj) if obj.get("ok").and_then(|v| v.as_bool()) == Some(true) => {
                results.push(Ok(obj
                    .get("value")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null)));
            }
            Some(obj) => {
                let err = obj
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("batch metadata evaluation failed")
                    .to_owned();
                results.push(Err(err));
            }
            None => results.push(Err("missing batch metadata result".into())),
        }
    }
    Ok(results)
}

/// The JSX import source of build-time params evaluation, and its module.
const JSX_STUB_SOURCE: &str = "krate-static-params";
const JSX_STUB: &str = "export const Fragment = Symbol.for(\"krate.fragment\");\nexport function jsx(type, props) { return { type, props }; }\nexport { jsx as jsxs, jsx as jsxDEV };\n";

/// The params objects of a `generateStaticParams` result.
fn param_list(
    page: &Path,
    value: &serde_json::Value,
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, Box<Diagnostic>> {
    let at = |msg: String| Diagnostic::error(msg).with_span(page.to_string_lossy(), 0, 0);
    let list = value.as_array().ok_or_else(|| {
        Box::new(
            at(format!(
                "generateStaticParams returned {value}, not an array"
            ))
            .with_hint("return an array such as [{ id: \"a\" }, { id: \"b\" }]"),
        )
    })?;
    let mut out = Vec::new();
    for item in list {
        let obj = item.as_object().ok_or_else(|| {
            at(format!(
                "generateStaticParams returned {item} in its array, not an object"
            ))
        })?;
        out.push(obj.clone());
    }
    Ok(out)
}

fn unescape_attr(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// [`static_params`] for a project: its tier analysis and module
/// compiler made for the one evaluation.
pub fn static_params_for(
    cfg: &crate::AppConfig,
    page: &Path,
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, Box<Diagnostic>> {
    let tiers = std::sync::Arc::new(
        TierAnalyzer::new(cfg.resolver.clone(), cfg.react_islands.clone())
            .with_sources(cfg.module_source.clone()),
    );
    let entries = std::iter::once(page.to_string_lossy().into_owned()).collect();
    let compiler = ClientCompiler::new(tiers.clone(), entries, None)
        .with_asset_roots(crate::client::AssetRoots::for_project(&cfg.root))
        .with_host_globals(cfg.hosts.as_ref().map_or(&[][..], |h| h.globals()))
        .with_defines(cfg.env_defines.clone());
    let script = ScriptEnv {
        env: cfg.script_env.clone().into_iter().collect(),
        resolver: Some(std::sync::Arc::new(cfg.resolver.clone())),
        node: Some((cfg.root.clone(), cfg.runtime_dist.clone())),
        modules: Default::default(),
    };
    static_params(page, &tiers, &compiler, cfg.hosts.as_deref(), &script)
}
