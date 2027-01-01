//! [`Bundler`] on Rolldown.
//!
//! Rolldown is oxc-based (the same oxc release as the rest of the
//! workspace), does ESM and CommonJS interop for npm packages, code
//! splitting, tree shaking and minification with `oxc_minifier`, and
//! names chunks by content hash. Krate's parts plug in through one
//! plugin: virtual modules, the source transform, and externals.
//!
//! Rolldown is async and runs its parallel stages on rayon. A build runs
//! on its own thread with a current-thread tokio runtime, inside a rayon
//! pool of its own (sized by [`RolldownBundler::threads`]), never on the
//! caller's pool: a caller that occupies every worker of the global pool
//! (pages compiling in parallel, each waiting on a bundle) cannot starve
//! the bundler's parallel work, and the bundler cannot take workers the
//! caller's jobs wait for.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use arcstr::ArcStr;
use krate_diag::Diagnostic;
use krate_diag::paths::{canonicalize, strip_verbatim, strip_verbatim_str};
use rolldown::plugin::{
    HookLoadArgs, HookLoadOutput, HookLoadReturn, HookResolveIdArgs, HookResolveIdOutput,
    HookResolveIdReturn, HookUsage, Plugin, PluginContext, SharedLoadPluginContext,
};
use rolldown::{
    BundlerOptions, ChunkFilenamesOutputOption, InputItem, ModuleType, OutputFormat,
    RawMinifyOptions, ResolveOptions,
};
use rolldown_common::{Output, ResolvedExternal};

use crate::bundler::{
    BundleOutput, BundleRequest, Bundler, FileKind, OutputFile, Platform, ScriptForm,
    SourceTransform,
};
use crate::embedded::Foreign;

/// The Rolldown bundler.
#[derive(Clone, Copy, Debug, Default)]
pub struct RolldownBundler;

impl RolldownBundler {
    /// The number of threads a bundle runs on: `KRATE_BUNDLER_THREADS`
    /// when set to a positive number, else the available parallelism.
    pub fn threads() -> usize {
        std::env::var("KRATE_BUNDLER_THREADS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
    }
}

impl RolldownBundler {
    /// The bundler on exactly `threads` threads (at least 1), whatever the
    /// environment says.
    pub fn with_threads(threads: usize) -> RolldownThreads {
        RolldownThreads(threads.max(1))
    }

    /// The bundler scaling threads per request from `1` up to `max_threads`
    /// based on entry and virtual-module count, so small bundles avoid worker
    /// contention and idle arena overhead while large bundles scale out.
    pub fn with_adaptive_threads(max_threads: usize) -> RolldownAdaptive {
        RolldownAdaptive(max_threads.max(1))
    }

    /// Computes the adaptive worker count for a bundle of `entries` entry
    /// points and `virtual_modules` virtual modules, bounded by `max_threads`.
    pub fn adaptive_threads(max_threads: usize, entries: usize, virtual_modules: usize) -> usize {
        let target = if entries <= 1 && virtual_modules <= 16 {
            1
        } else if entries <= 4 && virtual_modules <= 32 {
            2
        } else if entries <= 24 {
            3
        } else {
            4
        };
        target.min(max_threads.max(1)).max(1)
    }
}

/// [`RolldownBundler`] on a fixed number of threads.
#[derive(Clone, Copy, Debug)]
pub struct RolldownThreads(pub usize);

/// [`RolldownBundler`] scaling threads per request up to an upper bound.
#[derive(Clone, Copy, Debug)]
pub struct RolldownAdaptive(pub usize);

impl Bundler for RolldownBundler {
    fn bundle(&self, req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>> {
        bundle_on(Self::threads(), req)
    }
}

impl Bundler for RolldownThreads {
    fn bundle(&self, req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>> {
        bundle_on(self.0.max(1), req)
    }
}

impl Bundler for RolldownAdaptive {
    fn bundle(&self, req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>> {
        let threads =
            RolldownBundler::adaptive_threads(self.0, req.entries.len(), req.virtual_modules.len());
        bundle_on(threads, req)
    }
}

struct BundlerSlot {
    pool: rayon::ThreadPool,
    rt: tokio::runtime::Runtime,
}

fn idle_pools() -> &'static std::sync::Mutex<std::collections::HashMap<usize, Vec<BundlerSlot>>> {
    static IDLE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<usize, Vec<BundlerSlot>>>,
    > = std::sync::OnceLock::new();
    IDLE.get_or_init(std::sync::Mutex::default)
}

struct PooledRayon {
    threads: usize,
    slot: Option<BundlerSlot>,
}

impl PooledRayon {
    fn checkout(threads: usize) -> Result<Self, Vec<Diagnostic>> {
        if let Some(slot) = idle_pools()
            .lock()
            .expect("bundler pools")
            .get_mut(&threads)
            .and_then(Vec::pop)
        {
            return Ok(Self {
                threads,
                slot: Some(slot),
            });
        }
        // One more worker than the parallelism asked for: the worker that
        // `install` runs `run` on blocks in the runtime until the bundle is
        // done, and Rolldown's parallel stages need the others (with one
        // worker in all, a bundle never finished).
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads + 1)
            .thread_name(|i| format!("krate-bundler-{i}"))
            .build()
            .map_err(|e| vec![Diagnostic::error(format!("bundler threads: {e}"))])?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| vec![Diagnostic::error(format!("bundler runtime: {e}"))])?;
        Ok(Self {
            threads,
            slot: Some(BundlerSlot { pool, rt }),
        })
    }
}

impl Drop for PooledRayon {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            let mut guard = idle_pools().lock().expect("bundler pools");
            let slots = guard.entry(self.threads).or_default();
            // Keep at most 1 idle pool per small thread count to bound idle thread memory.
            if self.threads <= 4 && slots.is_empty() {
                slots.push(slot);
            } else {
                drop(guard);
                let BundlerSlot { pool, rt } = slot;
                // Avoid panicking if dropped from inside an async Tokio runtime.
                rt.shutdown_background();
                drop(pool);
            }
        }
    }
}

fn bundle_on(threads: usize, req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>> {
    let pooled = PooledRayon::checkout(threads)?;
    let slot = pooled.slot.as_ref().expect("pool");
    if rayon::current_thread_index().is_none() {
        let run = || slot.pool.install(|| slot.rt.block_on(generate(req)));
        return std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
            .unwrap_or_else(|_| Err(vec![Diagnostic::error("the bundler panicked")]));
    }
    // A plain thread, not a worker of any pool: it blocks on the
    // dedicated pool without stealing the caller's pool's jobs.
    std::thread::scope(|s| {
        s.spawn(|| slot.pool.install(|| slot.rt.block_on(generate(req))))
            .join()
            .unwrap_or_else(|_| Err(vec![Diagnostic::error("the bundler panicked")]))
    })
}

/// Bundles a request. A browser bundle is made again without what the pass
/// before showed to be server code ([`ServerCode`]); a Node built-in that is
/// still in it is used by code of the browser.
async fn generate(req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>> {
    if req.platform != Platform::Browser {
        return generate_once(req, None).await;
    }
    let mut code = Arc::new(ServerCode::default());
    let read = |id: &str| match req.virtual_modules.get(id) {
        Some(code) => Some(code.clone()),
        None => std::fs::read_to_string(id).ok(),
    };
    loop {
        let out = generate_once(req, Some(code.clone())).await?;
        if let Some(next) = code.next() {
            code = Arc::new(next);
            continue;
        }
        let errors = code.builtin_errors(read);
        if !errors.is_empty() {
            return Err(errors);
        }
        let env_reads = std::mem::take(&mut code.found.lock().expect("server code").env_reads);
        if env_reads.values().all(BTreeSet::is_empty) {
            return Ok(out);
        }
        let plain = Arc::new(ServerCode {
            plain: true,
            server: code.server.clone(),
            kept: code.kept.clone(),
            ..Default::default()
        });
        let mut out = generate_once(req, Some(plain)).await?;
        out.env_reads = env_reads;
        return Ok(out);
    }
}

async fn generate_once(
    req: &BundleRequest,
    browser: Option<Arc<ServerCode>>,
) -> Result<BundleOutput, Vec<Diagnostic>> {
    // KRATE_BUNDLE_DUMP=<dir> writes every request's virtual modules there.
    if let Ok(dir) = std::env::var("KRATE_BUNDLE_DUMP")
        && !dir.is_empty()
    {
        for (id, code) in &req.virtual_modules {
            let name: String = id
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '.' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(std::path::Path::new(&dir).join(name), code);
        }
    }
    let errors: Arc<std::sync::Mutex<Vec<Diagnostic>>> = Arc::default();
    let graph: Arc<std::sync::Mutex<BTreeMap<String, Vec<String>>>> = Arc::default();
    let foreign: Arc<std::sync::Mutex<BTreeSet<Foreign>>> = Arc::default();
    let plugin = KratePlugin {
        errors: errors.clone(),
        browser: browser.clone(),
        define: req.define.clone(),
        virtual_modules: req
            .virtual_modules
            .iter()
            .map(|(k, v)| (k.clone(), ArcStr::from(v.as_str())))
            .collect(),
        transform: req.transform.clone(),
        resolve_hook: req.resolve_hook.clone(),
        contexts: req.contexts.clone(),
        external: req.external.clone(),
        served: req
            .served
            .iter()
            .flat_map(|(dir, url)| {
                let real = strip_verbatim(canonicalize(&dir).unwrap_or_else(|_| dir.clone()));
                [
                    (strip_verbatim(dir.clone()), url.clone()),
                    (real, url.clone()),
                ]
            })
            .collect(),
        alias: {
            // Longest first, so `react/jsx-runtime` wins over `react`.
            let mut a = req.alias.clone();
            a.sort_by(|x, y| y.0.len().cmp(&x.0.len()).then(x.0.cmp(&y.0)));
            a
        },
        importer: strip_verbatim(req.cwd.clone())
            .join("package.json")
            .to_string_lossy()
            .into_owned(),
        platform: req.platform,
        self_resolve: req.self_resolve.clone(),
        external_packages: req.external_packages.clone(),
        graph: req.script.is_some().then(|| graph.clone()),
        foreign: foreign.clone(),
    };
    let define: rolldown_utils::indexmap::FxIndexMap<String, String> =
        req.define.iter().cloned().collect();
    let cwd = strip_verbatim(req.cwd.clone());
    let options = BundlerOptions {
        input: Some(
            req.entries
                .iter()
                .map(|e| InputItem {
                    name: Some(e.name.clone()),
                    import: strip_verbatim_str(&e.module).into_owned(),
                })
                .collect(),
        ),
        cwd: Some(cwd),
        platform: Some(match req.platform {
            Platform::Browser => rolldown::Platform::Browser,
            Platform::Node => rolldown::Platform::Node,
            Platform::Worker | Platform::Embedded => rolldown::Platform::Neutral,
        }),
        code_splitting: req
            .single_file
            .then_some(rolldown_common::CodeSplittingMode::Bool(false)),
        format: Some(match req.script.as_ref().map(|s| s.form) {
            Some(ScriptForm::Enclosed) => OutputFormat::Iife,
            Some(ScriptForm::CommonJs) => OutputFormat::Cjs,
            _ => OutputFormat::Esm,
        }),
        sourcemap: (req.script.is_some() || crate::names::dir().is_some())
            .then_some(rolldown::SourceMapType::Hidden),
        banner: req
            .script
            .as_ref()
            .filter(|s| !s.banner.is_empty())
            .map(|s| rolldown::AddonOutputOption::String(Some(s.banner.clone()))),
        dir: Some("out".into()),
        entry_filenames: Some(ChunkFilenamesOutputOption::String(req.entry_names.clone())),
        chunk_filenames: Some(ChunkFilenamesOutputOption::String(req.chunk_names.clone())),
        asset_filenames: Some(rolldown::AssetFilenamesOutputOption::String(
            req.asset_names.clone(),
        )),
        minify: Some(if req.minify {
            RawMinifyOptions::Bool(true)
        } else {
            RawMinifyOptions::DeadCodeEliminationOnly
        }),
        transform: (req.jsx_import_source.is_some() || req.script.is_some()).then(|| {
            rolldown_common::BundlerTransformOptions {
                jsx: req.jsx_import_source.as_ref().map(|src| {
                    rolldown_common::Either::Right(rolldown_common::JsxOptions {
                        runtime: Some("automatic".into()),
                        import_source: Some(src.clone()),
                        ..Default::default()
                    })
                }),
                target: req
                    .script
                    .as_ref()
                    .map(|s| rolldown_common::Either::Left(s.target.clone())),
                ..Default::default()
            }
        }),
        resolve: Some(ResolveOptions {
            condition_names: Some(match req.platform {
                _ if req.script.is_some() => req
                    .script
                    .as_ref()
                    .map(|s| s.conditions.clone())
                    .unwrap_or_default(),
                Platform::Browser => vec!["browser".into(), "import".into(), "default".into()],
                Platform::Node => vec!["node".into(), "import".into(), "default".into()],
                // Code for servers that are not Node, and not for a browser.
                Platform::Embedded => vec![
                    "edge-light".into(),
                    "worker".into(),
                    "import".into(),
                    "default".into(),
                ],
                Platform::Worker => vec![
                    "workerd".into(),
                    "worker".into(),
                    "browser".into(),
                    "import".into(),
                    "default".into(),
                ],
            }),
            main_fields: match &req.script {
                Some(s) => s.main_fields.clone(),
                None => matches!(req.platform, Platform::Worker | Platform::Embedded)
                    .then(|| vec!["module".into(), "main".into()]),
            },
            ..Default::default()
        }),
        define: (!define.is_empty()).then_some(define),
        ..Default::default()
    };
    // Errors of the source transform carry the compiler's diagnostics;
    // they are reported instead of Rolldown's summary of them.
    let fail = |e| {
        let mut own = std::mem::take(&mut *errors.lock().expect("errors"));
        if own.is_empty() {
            own = to_diagnostics(e, &req.cwd);
        }
        own
    };
    let mut bundler = rolldown::BundlerBuilder::default()
        .with_options(options)
        .with_plugins(vec![rolldown::plugin::__inner::Pluginable::new_shared(
            plugin,
        )])
        .build()
        .map_err(fail)?;
    let out = bundler.generate().await.map_err(fail)?;
    let _ = bundler.close().await;

    let mut files = Vec::new();
    let mut watch = BTreeSet::new();
    let mut published = BTreeSet::new();
    let env_modules = browser
        .as_ref()
        .map(|b| b.found.lock().expect("server code").env.clone())
        .unwrap_or_default();
    let mut builtins = BTreeSet::new();
    let mut env_reads: BTreeMap<String, BTreeSet<String>> = Default::default();
    // Hidden source maps are inputs to name extraction. Use Rolldown's
    // filenames so server chunks and custom extensions are covered too.
    let mut private_maps = BTreeSet::new();
    if req.script.is_none() {
        for asset in &out.assets {
            if let Output::Chunk(chunk) = asset
                && let Some(name) = &chunk.sourcemap_filename
            {
                private_maps.insert(name.clone());
            }
        }
    }
    for o in out.assets {
        match o {
            Output::Chunk(c) => {
                for (id, module) in c.modules.keys.iter().zip(&c.modules.values) {
                    if crate::node_builtins::importer(id.as_str()).is_some()
                        && module.code().is_some_and(|c| c.contains("Object("))
                    {
                        builtins.insert(id.to_string());
                    }
                    if env_modules.contains(id.as_str())
                        && let Some(code) = module.code()
                    {
                        let names = crate::defines::shipped_env_reads(&code);
                        let path = split_ctx(id.as_str()).0;
                        env_reads.entry(path.to_owned()).or_default().extend(names);
                    }
                }
                let modules: Vec<String> = c.module_ids.iter().map(|m| m.to_string()).collect();
                for m in &modules {
                    if std::path::Path::new(m).is_absolute() {
                        let file = krate_frontend::resolve::file_of_module(m);
                        if file != m {
                            published.insert(m.clone());
                        }
                        watch.insert(file.to_owned());
                    }
                }
                let kind = if c.is_entry {
                    FileKind::Entry {
                        name: c.name.to_string(),
                    }
                } else {
                    FileKind::Chunk {
                        dynamic: c.is_dynamic_entry,
                    }
                };
                let path = c.filename.to_string();
                let names = match &c.map {
                    Some(map) if req.script.is_none() => crate::names::names(&c.code, map),
                    _ => String::new(),
                };
                let imports: Vec<String> = c.imports.iter().map(ToString::to_string).collect();
                let dynamic_imports: Vec<String> =
                    c.dynamic_imports.iter().map(ToString::to_string).collect();
                let contents = match Arc::try_unwrap(c) {
                    Ok(owned) => owned.code.into_bytes(),
                    Err(shared) => shared.code.as_bytes().to_vec(),
                };
                files.push(OutputFile {
                    path,
                    contents,
                    kind,
                    imports,
                    dynamic_imports,
                    modules,
                    names,
                });
            }
            Output::Asset(a) if private_maps.contains(a.filename.as_str()) => {}
            Output::Asset(a) => files.push(OutputFile {
                path: a.filename.to_string(),
                contents: a.source.as_bytes().to_vec(),
                kind: FileKind::Asset,
                imports: Vec::new(),
                dynamic_imports: Vec::new(),
                modules: a.original_file_names.clone(),
                names: String::new(),
            }),
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(b) = &browser {
        let mut found = b.found.lock().expect("server code");
        found.builtins = builtins;
        found.env_reads = std::mem::take(&mut env_reads);
    }
    // Directives the bundle cannot keep ("use client" in packages) and
    // tsconfig JSX settings the build overrides on purpose are not news.
    let warnings = out
        .warnings
        .iter()
        .filter(|w| {
            !matches!(
                w.kind(),
                rolldown_error::EventKind::ModuleLevelDirective
                    | rolldown_error::EventKind::ConfigurationFieldConflict
            )
        })
        .map(|w| to_diagnostic(w, &req.cwd).with_severity(krate_diag::Severity::Warning))
        .collect();
    Ok(BundleOutput {
        files,
        watch_files: watch.into_iter().collect(),
        data_modules: published.into_iter().collect(),
        env_reads,
        graph: std::mem::take(&mut *graph.lock().expect("graph")),
        foreign: std::mem::take(&mut *foreign.lock().expect("foreign"))
            .into_iter()
            .collect(),
        warnings,
    })
}

fn to_diagnostics(e: rolldown_error::BatchedBuildDiagnostic, cwd: &Path) -> Vec<Diagnostic> {
    e.into_vec()
        .into_iter()
        .map(|d| to_diagnostic(&d, cwd))
        .collect()
}

/// The line, column and text of the first import of `binding` in a
/// source file (the module the bundler saw was compiled from it).
fn import_site(file: &Path, binding: &str) -> Option<(i64, i64, String)> {
    let source = std::fs::read_to_string(file).ok()?;
    for (i, line) in source.lines().enumerate() {
        if !line.trim_start().starts_with("import") {
            continue;
        }
        let mut from = 0;
        while let Some(at) = line[from..].find(binding) {
            let at = from + at;
            let before = line[..at].chars().last();
            let after = line[at + binding.len()..].chars().next();
            let word =
                |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$');
            if !word(before) && !word(after) {
                return Some((
                    i as i64 + 1,
                    line[..at].chars().count() as i64 + 1,
                    line.to_owned(),
                ));
            }
            from = at + binding.len();
        }
    }
    None
}

/// A bundler error as a Krate diagnostic: the user's file, line and column
/// (not a generated module's), the message and a hint for the common cases.
fn to_diagnostic(d: &rolldown_error::BuildDiagnostic, cwd: &Path) -> Diagnostic {
    use rolldown_error::EventKind;
    let opts = rolldown_error::DiagnosticOptions {
        cwd: cwd.to_path_buf(),
    };
    let message = d.to_message_with(&opts);
    let rendered = d.to_diagnostic_with(&opts);
    let location = rendered.get_primary_location();
    let generated = |f: &str| f.starts_with("krate:") || f.contains('\0');
    let abs = |f: &str| {
        let p = Path::new(f);
        let p = if p.is_absolute() {
            p.to_path_buf()
        } else {
            cwd.join(p)
        };
        krate_diag::paths::canonicalize(&p).unwrap_or(p)
    };
    let mut out = Diagnostic::error(message.clone());
    match d.kind() {
        EventKind::JsonParseError => {
            if let Some((file, line, col, _)) = &location {
                out = out.with_span(abs(file).to_string_lossy(), *line as i64, *col as i64 + 1);
                if let Some(text) = std::fs::read_to_string(abs(file))
                    .ok()
                    .and_then(|t| t.lines().nth(line.saturating_sub(1)).map(str::to_owned))
                {
                    out.source = text;
                }
            }
            out.hint = "fix the JSON syntax (no comments or trailing commas), or import a .js/.ts module instead".into();
        }
        EventKind::MissingExportError => {
            // `"x" is not exported by "a", imported by "b".`
            let quoted: Vec<&str> = message.split('"').skip(1).step_by(2).collect();
            let (binding, exporter, importer) = (
                quoted.first().copied().unwrap_or(""),
                quoted.get(1).copied().unwrap_or(""),
                quoted.get(2).copied().unwrap_or(""),
            );
            if generated(importer) && binding == "default" {
                // A page entry imports the page's default export.
                return Diagnostic::error(format!(
                    "page {} has no entry module (no default export found); a page must export a default component",
                    abs(exporter).display()
                ))
                .with_code("KR1003")
                .with_span(abs(exporter).to_string_lossy(), 0, 0)
                .with_hint("export the page component as default: export default function Page() { ... }");
            }
            let from = exporter.replace('\\', "/");
            let runtime = from.contains("packages/runtime/") || from.contains("@krate/runtime");
            out = if runtime {
                Diagnostic::error(format!(
                    "\"{binding}\" is not exported by \"@krate/runtime\""
                ))
                .with_code("KR7124")
                .with_hint(
                    "check the runtime API reference for the names \"@krate/runtime\" exports",
                )
            } else {
                Diagnostic::error(format!("\"{binding}\" is not exported by \"{exporter}\""))
                    .with_code("KR7128")
                    .with_hint(format!(
                        "export {binding} from that module, or fix the import path"
                    ))
            };
            let file = abs(importer);
            match import_site(&file, binding) {
                Some((line, col, text)) => {
                    out = out.with_span(file.to_string_lossy(), line, col);
                    out.source = text;
                }
                None => out = out.with_span(file.to_string_lossy(), 0, 0),
            }
        }
        _ => {
            if let Some((file, line, col, _)) = &location
                && !generated(file)
            {
                out = out.with_span(abs(file).to_string_lossy(), *line as i64, *col as i64 + 1);
            }
            if matches!(d.kind(), EventKind::UnresolvedImport) {
                let node = message
                    .split(['\'', '"'])
                    .nth(1)
                    .is_some_and(krate_frontend::resolve::is_node_builtin);
                (out.code, out.hint) = if node {
                    (
                        "KR1009".into(),
                        "browsers do not have this module; move the code that uses it to a server action, an API route or an async server component".into(),
                    )
                } else {
                    (
                        "KR1002".into(),
                        "install the package, or check the path and its file extension".into(),
                    )
                };
            }
        }
    }
    out
}

/// A file loaded as it is (a module id with a context tag is not a path
/// the bundler reads itself).
fn load_file(path: &str) -> Option<HookLoadOutput> {
    let code = std::fs::read_to_string(path).ok()?;
    Some(HookLoadOutput {
        code: code.into(),
        module_type: Some(source_type_of(path).unwrap_or(ModuleType::Json)),
        ..Default::default()
    })
}

// Next and the frontend both accept JSX in application .js files.
fn project_js(path: &str) -> bool {
    path.ends_with(".js") && !krate_frontend::resolve::in_node_modules(path)
}

/// The module type of a source file by its extension (a `.json` file is
/// None: what a transform makes of it is JavaScript).
fn source_type_of(path: &str) -> Option<ModuleType> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    Some(match ext {
        "tsx" => ModuleType::Tsx,
        "ts" | "mts" | "cts" => ModuleType::Ts,
        "jsx" => ModuleType::Jsx,
        "js" if project_js(path) => ModuleType::Jsx,
        "json" => return None,
        _ => ModuleType::Js,
    })
}

/// A package specifier (not relative, absolute, virtual or a URL).
fn is_bare(spec: &str) -> bool {
    !(spec.starts_with('.')
        || spec.starts_with('/')
        || spec.starts_with('\0')
        || spec.contains(':'))
}

#[inline]
fn matches_pkg(spec: &str, pkg: &str) -> bool {
    spec == pkg || (spec.starts_with(pkg) && spec.as_bytes().get(pkg.len()) == Some(&b'/'))
}

/// Krate's virtual modules, transform and externals.
struct KratePlugin {
    alias: Vec<(String, String)>,
    self_resolve: Vec<(String, std::path::PathBuf)>,
    external_packages: Option<Vec<String>>,
    /// Where aliased packages resolve from.
    importer: String,
    platform: Platform,
    errors: Arc<std::sync::Mutex<Vec<Diagnostic>>>,
    virtual_modules: BTreeMap<String, ArcStr>,
    transform: Option<Arc<dyn SourceTransform>>,
    resolve_hook: Option<Arc<dyn crate::bundler::ResolveHook>>,
    contexts: Option<Arc<dyn crate::bundler::ImportContexts>>,
    external: Vec<String>,
    served: Vec<(std::path::PathBuf, String)>,
    define: Vec<(String, String)>,
    /// Set for a browser bundle.
    browser: Option<Arc<ServerCode>>,
    /// Gets the modules of a script and their imports.
    graph: Option<Arc<std::sync::Mutex<BTreeMap<String, Vec<String>>>>>,
    /// Gets what a bundle for the engine leaves out.
    foreign: Arc<std::sync::Mutex<BTreeSet<Foreign>>>,
}

/// The server code a browser bundle meets. A module of the project that
/// reads private variables or needs Node is there because a barrel or a page
/// also names it: the browser gets what client code uses of it, and what it
/// does when it loads (it opens a database, say) is no reason to keep it.
#[derive(Default)]
struct ServerCode {
    /// Reads of the environment have their final values: the pass before
    /// said which are in the bundle.
    plain: bool,
    /// Modules without side effects, from the pass before.
    server: BTreeSet<String>,
    /// Modules some code imports for what they do (`import "./init"`).
    kept: BTreeSet<String>,
    found: std::sync::Mutex<Found>,
}

/// What one pass learns.
#[derive(Default)]
struct Found {
    loaded: BTreeSet<String>,
    /// Modules that read the environment, and what is read in the bundle.
    env: BTreeSet<String>,
    env_reads: BTreeMap<String, BTreeSet<String>>,
    /// Those of them taken to have no side effects.
    inert: BTreeSet<String>,
    /// The modules of `inert` that are imported for what they do.
    effects: BTreeSet<String>,
    /// The importers of each module, and the modules that export something.
    importers: BTreeMap<String, BTreeSet<String>>,
    exports: BTreeSet<String>,
    /// The Node built-ins in the bundle (see [`crate::node_builtins`]).
    builtins: BTreeSet<String>,
}

impl ServerCode {
    /// The next pass, when this one says the bundle can do better.
    fn next(&self) -> Option<ServerCode> {
        let found = self.found.lock().expect("server code");
        let mut kept = self.kept.clone();
        kept.extend(found.effects.iter().cloned());
        // The modules of the project behind a built-in: through the packages
        // that import it.
        let mut server = self.server.clone();
        let mut pending: Vec<&str> = found
            .builtins
            .iter()
            .filter_map(|id| crate::node_builtins::importer(id))
            .collect();
        let mut seen: BTreeSet<&str> = pending.iter().copied().collect();
        while let Some(module) = pending.pop() {
            if !krate_frontend::resolve::in_node_modules(module) {
                if found.exports.contains(module) && !kept.contains(module) {
                    server.insert(module.to_owned());
                }
                continue;
            }
            for importer in found.importers.get(module).into_iter().flatten() {
                if seen.insert(importer) {
                    pending.push(importer);
                }
            }
        }
        (server != self.server || kept != self.kept).then(|| ServerCode {
            server,
            kept,
            ..Default::default()
        })
    }

    /// The error for each Node built-in the bundle uses, at the import of the
    /// project that leads to it.
    fn builtin_errors(&self, read: impl Fn(&str) -> Option<String>) -> Vec<Diagnostic> {
        let found = self.found.lock().expect("server code");
        let mut errors = Vec::new();
        for id in &found.builtins {
            let Some(importer) = crate::node_builtins::importer(id) else {
                continue;
            };
            // The shortest way back to a module of the project.
            let mut queue = std::collections::VecDeque::from([importer]);
            let mut seen = BTreeSet::from([importer]);
            let mut project = None;
            while let Some(module) = queue.pop_front() {
                if !krate_frontend::resolve::in_node_modules(module) && read(module).is_some() {
                    project = Some(module);
                    break;
                }
                for next in found.importers.get(module).into_iter().flatten() {
                    if seen.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
            errors.extend(crate::node_builtins::error(id, project, &read));
        }
        errors
    }
}

/// The query that tags a module id with its import context.
const CTX_QUERY: &str = "?krate-ctx=";

/// The file and context of a module id.
fn split_ctx(id: &str) -> (&str, Option<&str>) {
    match id.find(CTX_QUERY) {
        Some(i) => (&id[..i], Some(&id[i + CTX_QUERY.len()..])),
        None => (id, None),
    }
}

impl std::fmt::Debug for KratePlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KratePlugin")
            .field("virtual_modules", &self.virtual_modules.keys())
            .finish_non_exhaustive()
    }
}

fn external(spec: &str) -> HookResolveIdOutput {
    HookResolveIdOutput {
        id: spec.into(),
        external: Some(ResolvedExternal::Bool(true)),
        ..Default::default()
    }
}

impl KratePlugin {
    /// A resolved file in a context: tagged when it needs its own copy.
    fn tag(&self, context: Option<&str>, path: String) -> HookResolveIdOutput {
        match (context, &self.contexts) {
            (Some(c), Some(cx)) if cx.separate(c, &path) => {
                HookResolveIdOutput::from_id(format!("{path}{CTX_QUERY}{c}").as_str())
            }
            _ => HookResolveIdOutput::from_id(path.as_str()),
        }
    }

    /// The alias target of a specifier.
    fn aliased(&self, spec: &str) -> Option<String> {
        self.alias.iter().find_map(|(from, to)| {
            if let Some(exact) = from.strip_suffix('$') {
                (spec == exact).then(|| to.clone())
            } else if spec == from {
                Some(to.clone())
            } else {
                spec.strip_prefix(from.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
                    .map(|rest| format!("{to}/{rest}"))
            }
        })
    }

    /// The URL a file is served at when it is not bundled.
    fn served(&self, path: &str) -> Option<HookResolveIdOutput> {
        let p = std::path::Path::new(path);
        self.served.iter().find_map(|(dir, url)| {
            let rel = p.strip_prefix(dir).ok()?;
            Some(external(&format!(
                "{}/{}",
                url.trim_end_matches('/'),
                rel.to_string_lossy().replace('\\', "/")
            )))
        })
    }

    /// The module of a `?raw` or `?url` import: its file's path with the
    /// query. It never depends on the import context, and is bundled where
    /// the file's package stays external.
    async fn resolve_data(
        &self,
        ctx: &PluginContext,
        spec: &str,
        importer: Option<&str>,
    ) -> HookResolveIdReturn {
        let Some((file, _)) = krate_frontend::resolve::data_query(spec) else {
            return Ok(None);
        };
        let query = &spec[file.len()..];
        if let (Some(hook), Some(importer)) = (&self.resolve_hook, importer)
            && std::path::Path::new(importer).is_absolute()
            && let Some(path) = hook.resolve(importer, file)
        {
            return Ok(Some(HookResolveIdOutput::from_id(
                format!("{path}{query}").as_str(),
            )));
        }
        let opts = rolldown::plugin::PluginContextResolveOptions {
            skip_self: true,
            ..Default::default()
        };
        let from = importer.unwrap_or(&self.importer).to_owned();
        Ok(match ctx.resolve(file, Some(&from), Some(opts)).await? {
            Ok(r) if !r.external.is_external() => Some(HookResolveIdOutput::from_id(
                format!("{}{query}", r.id).as_str(),
            )),
            // Rolldown reports what does not resolve.
            _ => None,
        })
    }

    fn record_transform_errors(&self, path: &str, diags: Vec<Diagnostic>) -> anyhow::Error {
        let msg: Vec<String> = diags
            .iter()
            .map(|d| format!("{path}: {}", d.message))
            .collect();
        let mut errors = self.errors.lock().expect("errors");
        for d in diags {
            let d = if d.file.is_empty() {
                d.with_span(path, 0, 0)
            } else {
                d
            };
            errors.push(d);
        }
        anyhow::anyhow!(msg.join("\n"))
    }

    /// The code of a browser module when it reads the environment.
    fn server_code(&self, id: &str, path: &str, code: &str) -> Option<crate::defines::Blanked> {
        let browser = self.browser.as_ref()?;
        if krate_frontend::resolve::in_node_modules(path) || !crate::tiers::is_script(path) {
            return None;
        }
        let blanked = crate::defines::blank_env(path, code, &self.define, !browser.plain)?;
        let mut found = browser.found.lock().expect("server code");
        found.env.insert(id.to_owned());
        if blanked.exports && !browser.kept.contains(path) {
            found.inert.insert(path.to_owned());
        }
        Some(blanked)
    }

    /// The source of a module as written, for a diagnostic or its imports.
    fn written(&self, id: &str) -> Option<String> {
        match self.virtual_modules.get(id) {
            Some(code) => Some(code.to_string()),
            None => std::fs::read_to_string(id).ok(),
        }
    }

    fn is_external(&self, spec: &str) -> bool {
        if spec.starts_with('/') && !std::path::Path::new(spec).exists() {
            // A URL of the site (an asset or a chunk of another build).
            return true;
        }
        self.external.iter().any(|e| {
            if let Some(prefix) = e.strip_suffix('*') {
                spec.starts_with(prefix)
            } else if e.ends_with('/') {
                spec.starts_with(e.as_str())
            } else {
                matches_pkg(spec, e)
            }
        })
    }

    async fn resolve(
        &self,
        ctx: &PluginContext,
        args: &HookResolveIdArgs<'_>,
    ) -> HookResolveIdReturn {
        let (importer_path, tagged) = match args.importer {
            Some(i) => {
                let (p, c) = split_ctx(i);
                (Some(p), c)
            }
            None => (None, None),
        };
        // A module's other forms import what it does.
        let direct = importer_path.and_then(crate::compact::source_of);
        let importer_path = direct.or(importer_path);
        if krate_frontend::resolve::data_query(args.specifier).is_some() {
            return self.resolve_data(ctx, args.specifier, importer_path).await;
        }
        if self.platform == Platform::Embedded
            && let Some(importer) = importer_path
            && (krate_frontend::resolve::is_node_builtin(args.specifier)
                || args.specifier.ends_with(".node")
                || self.is_external(args.specifier))
        {
            self.foreign.lock().expect("foreign").insert(Foreign {
                importer: importer.to_owned(),
                spec: args.specifier.to_owned(),
                lazy: args.kind == rolldown_common::ImportKind::DynamicImport,
            });
            return Ok(Some(external(args.specifier)));
        }
        let context: Option<String> = match (&self.contexts, tagged, args.importer) {
            (_, Some(c), _) => Some(c.to_owned()),
            (Some(cx), None, Some(i)) => cx.context_of_virtual(i),
            _ => None,
        };
        if let (Some(hook), Some(importer)) = (&self.resolve_hook, importer_path)
            && std::path::Path::new(importer).is_absolute()
            && let Some(path) = hook.resolve(importer, args.specifier)
        {
            if let Some(out) = self.served(&path) {
                return Ok(Some(out));
            }
            return Ok(Some(self.tag(context.as_deref(), path)));
        }
        let aliased = match &self.contexts {
            Some(cx) => cx.alias(context.as_deref(), args.specifier),
            None => self.aliased(args.specifier),
        };
        let spec = aliased.as_deref().unwrap_or(args.specifier);
        if std::path::Path::new(spec).is_absolute()
            && let Some(out) = self.served(spec)
        {
            return Ok(Some(out));
        }
        if self.virtual_modules.contains_key(spec) {
            return Ok(Some(HookResolveIdOutput::from_id(spec)));
        }
        // Marker packages in Node server/API/prerender bundles: Go treats
        // `server-only` (and `client-only`) as empty no-op modules on the
        // server so unbundled Node loads without `--conditions=react-server`
        // do not throw "This module cannot be imported from a Client Component".
        if self.platform.is_server() && matches!(spec, "server-only" | "client-only") {
            return Ok(Some(HookResolveIdOutput::from_id("\0krate:empty-marker")));
        }
        if self.platform.is_server() && spec == "cloudflare:workers" {
            return Ok(Some(external("@krate/runtime/cloudflare-workers")));
        }
        if self.platform.is_server() && spec.starts_with("cloudflare:") {
            return Ok(Some(external(spec)));
        }
        if self.platform.is_server() && krate_frontend::resolve::is_node_builtin(spec) {
            return Ok(Some(external(spec)));
        }
        if self.browser.is_some()
            && krate_frontend::resolve::is_node_builtin(spec)
            && args.kind == rolldown_common::ImportKind::Import
            && !self.is_external(spec)
            && let Some(importer) = importer_path
        {
            // A package of that name (`buffer`, `events`) or the importing
            // package's browser field wins.
            let opts = rolldown::plugin::PluginContextResolveOptions {
                import_kind: args.kind,
                skip_self: true,
                ..Default::default()
            };
            return Ok(match ctx.resolve(spec, Some(importer), Some(opts)).await? {
                Ok(r) if !r.external.is_external() => {
                    Some(HookResolveIdOutput::from_resolved_id(r))
                }
                _ => Some(HookResolveIdOutput::from_id(
                    crate::node_builtins::id(spec, importer).as_str(),
                )),
            });
        }
        if std::path::Path::new(spec).is_absolute() && aliased.is_some() {
            return Ok(Some(self.tag(context.as_deref(), spec.to_owned())));
        }
        if let Some((_, dir)) = self
            .self_resolve
            .iter()
            .find(|(name, _)| matches_pkg(spec, name))
        {
            let importer = dir.join("package.json").to_string_lossy().into_owned();
            if let Ok(r) = ctx.resolve(spec, Some(&importer), None).await? {
                if let Some(out) = self.served(r.id.as_str()) {
                    return Ok(Some(out));
                }
                return Ok(Some(HookResolveIdOutput::from_resolved_id(r)));
            }
        }
        let in_context = match (&context, &self.contexts) {
            (Some(c), Some(cx)) if is_bare(spec) => cx.external(c, spec),
            _ => None,
        };
        match in_context {
            Some(true) => return Ok(Some(external(spec))),
            Some(false) => {}
            None => {
                if let Some(keep) = &self.external_packages
                    && is_bare(spec)
                    && !keep.iter().any(|k| matches_pkg(spec, k))
                {
                    // Workspace packages whose entrypoints are raw TypeScript
                    // or JSX (e.g. `@dd/db` exporting `./src/index.ts` with
                    // extensionless relative imports) cannot be loaded raw by
                    // Node; bundle them instead of marking them external.
                    let from = importer_path.unwrap_or(&self.importer).to_owned();
                    let make_opts = || rolldown::plugin::PluginContextResolveOptions {
                        import_kind: args.kind,
                        skip_self: true,
                        ..Default::default()
                    };
                    if let Ok(Ok(r)) = ctx.resolve(spec, Some(&from), Some(make_opts())).await
                        && !r.external.is_external()
                    {
                        let path = r.id.to_string();
                        if is_ts_or_jsx_path(&path) {
                            if let Some(out) = self.served(&path) {
                                return Ok(Some(out));
                            }
                            return Ok(Some(HookResolveIdOutput::from_resolved_id(r)));
                        }
                        // Non-hoisted pnpm transitive dependencies of bundled
                        // workspace packages (e.g. `@aws-sdk/client-s3` or
                        // `@fastpkg/image` inside `packages/storage`) cannot be
                        // resolved from the app's output directory at runtime.
                        // Emit their resolved file:// URL so Node loads them
                        // directly from their store path (preserving native addons).
                        if importer_path.is_some_and(|imp| imp != self.importer)
                            && ctx
                                .resolve(spec, Some(&self.importer), Some(make_opts()))
                                .await
                                .is_ok_and(|res| res.is_err())
                        {
                            return Ok(Some(external(&path_to_file_url(&path))));
                        }
                    }
                    return Ok(Some(external(spec)));
                }
            }
        }
        if self.is_external(spec) {
            return Ok(Some(external(spec)));
        }
        // Aliased packages resolve from the project; imports in a context
        // (and from a tagged module, whose id is not a path) resolve here,
        // so the result can be tagged.
        if aliased.is_none() && context.is_none() && direct.is_none() {
            return Ok(None);
        }
        let from = if aliased.is_some() {
            self.importer.clone()
        } else {
            importer_path.unwrap_or(&self.importer).to_owned()
        };
        let opts = rolldown::plugin::PluginContextResolveOptions {
            import_kind: args.kind,
            skip_self: true,
            ..Default::default()
        };
        match ctx.resolve(spec, Some(&from), Some(opts)).await? {
            Ok(r) => {
                if r.external.is_external() {
                    return Ok(Some(HookResolveIdOutput::from_resolved_id(r)));
                }
                let path = r.id.to_string();
                if let Some(out) = self.served(&path) {
                    return Ok(Some(out));
                }
                let mut out = HookResolveIdOutput::from_resolved_id(r);
                if let Some(c) = &context
                    && self
                        .contexts
                        .as_ref()
                        .is_some_and(|cx| cx.separate(c, &path))
                {
                    out.id = format!("{path}{CTX_QUERY}{c}").into();
                }
                Ok(Some(out))
            }
            Err(_) => Ok(None),
        }
    }
}

impl Plugin for KratePlugin {
    fn name(&self) -> Cow<'static, str> {
        Cow::Borrowed("krate")
    }

    fn register_hook_usage(&self) -> HookUsage {
        HookUsage::ResolveId | HookUsage::Load | HookUsage::BuildEnd
    }

    /// Records the module graph of a script, and that of a browser bundle for
    /// [`ServerCode::next`].
    async fn build_end(
        &self,
        ctx: &PluginContext,
        _args: Option<&rolldown::plugin::HookBuildEndArgs<'_>>,
    ) -> rolldown::plugin::HookNoopReturn {
        if let Some(graph) = &self.graph {
            let mut graph = graph.lock().expect("graph");
            let ids: Vec<String> = graph.keys().cloned().collect();
            for id in ids {
                if let Some(info) = ctx.get_module_info(&id) {
                    let imports = info.imported_ids.iter();
                    let imports = imports.chain(info.dynamically_imported_ids.iter());
                    let imports = imports.map(|i| i.to_string()).collect();
                    graph.insert(id, imports);
                }
            }
        }
        let Some(browser) = &self.browser else {
            return Ok(());
        };
        let (inert, loaded) = {
            let mut found = browser.found.lock().expect("server code");
            (found.inert.clone(), std::mem::take(&mut found.loaded))
        };
        let mut effects = BTreeSet::new();
        let mut importers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut exports = BTreeSet::new();
        for id in loaded {
            let Some(info) = ctx.get_module_info(&id) else {
                continue;
            };
            let path = split_ctx(&id).0;
            if !info.exports.is_empty() {
                exports.insert(path.to_owned());
            }
            let mut near_inert = false;
            for target in info.imported_ids.iter() {
                let target = split_ctx(target.as_str()).0;
                near_inert |= inert.contains(target);
                importers
                    .entry(target.to_owned())
                    .or_default()
                    .insert(path.to_owned());
            }
            if near_inert && let Some(code) = &info.code {
                for spec in crate::node_builtins::effect_imports(path, code) {
                    if let Ok(Ok(r)) = ctx.resolve(&spec, Some(&id), None).await {
                        let target = split_ctx(r.id.as_str()).0;
                        if inert.contains(target) {
                            effects.insert(target.to_owned());
                        }
                    }
                }
            }
        }
        let mut found = browser.found.lock().expect("server code");
        found.effects = effects;
        found.importers = importers;
        found.exports = exports;
        Ok(())
    }

    async fn resolve_id(
        &self,
        ctx: &PluginContext,
        args: &HookResolveIdArgs<'_>,
    ) -> HookResolveIdReturn {
        let Some(importer) = args
            .importer
            .filter(|i| crate::compact::source_of(i).is_some())
        else {
            return self.resolve(ctx, args).await;
        };
        // A module for pages without the whole runtime imports others for them.
        if let Some(id) = crate::compact::compact_import(importer, args.specifier) {
            return Ok(Some(HookResolveIdOutput::from_id(id)));
        }
        let mut out = self.resolve(ctx, args).await?;
        if let Some(out) = &mut out {
            let id = crate::compact::beside(importer, &out.id);
            if self.virtual_modules.contains_key(&id) {
                out.id = id.into();
            }
        }
        Ok(out)
    }

    async fn load(&self, _ctx: SharedLoadPluginContext, args: &HookLoadArgs<'_>) -> HookLoadReturn {
        if let Some(browser) = &self.browser {
            let mut found = browser.found.lock().expect("server code");
            found.loaded.insert(args.id.to_owned());
        }
        if let Some(graph) = &self.graph {
            let mut graph = graph.lock().expect("graph");
            graph.insert(args.id.to_owned(), Vec::new());
        }
        if args.id == "\0krate:empty-marker" {
            return Ok(Some(HookLoadOutput {
                code: ArcStr::from("export {};\n"),
                module_type: Some(ModuleType::Js),
                ..Default::default()
            }));
        }
        if let Some(code) = crate::node_builtins::module(args.id, |m| self.written(m)) {
            return Ok(Some(HookLoadOutput {
                code: code.into(),
                module_type: Some(ModuleType::Js),
                side_effects: Some(rolldown_common::side_effects::HookSideEffects::False),
                ..Default::default()
            }));
        }
        if let Some(code) = self
            .virtual_modules
            .get(args.id)
            .or_else(|| self.virtual_modules.get(split_ctx(args.id).0))
        {
            let module_type = if args.id.ends_with(".tsx") {
                ModuleType::Tsx
            } else if args.id.ends_with(".ts") {
                ModuleType::Ts
            } else if args.id.ends_with(".jsx") {
                ModuleType::Jsx
            } else {
                ModuleType::Js
            };
            // The other forms of a module are of the project too.
            let blanked = crate::compact::source_of(args.id)
                .and_then(|_| self.server_code(args.id, args.id, code));
            let inert = self.browser.as_ref().is_some_and(|b| {
                b.server.contains(args.id)
                    || (blanked.as_ref().is_some_and(|b| b.exports) && !b.kept.contains(args.id))
            });
            return Ok(Some(HookLoadOutput {
                code: blanked.map_or_else(|| code.clone(), |b| b.code.into()),
                module_type: Some(module_type),
                side_effects: inert
                    .then_some(rolldown_common::side_effects::HookSideEffects::False),
                ..Default::default()
            }));
        }
        let (path, tagged) = split_ctx(args.id);
        let data = krate_frontend::resolve::data_query(path);
        let Some(t) = &self.transform else {
            if let Some((file, krate_frontend::resolve::DataQuery::Raw)) = data
                && let Ok(bytes) = std::fs::read(file)
            {
                let text = serde_json::to_string(&String::from_utf8_lossy(&bytes))?;
                return Ok(Some(HookLoadOutput {
                    code: format!("export default {text};\n").into(),
                    module_type: Some(ModuleType::Js),
                    ..Default::default()
                }));
            }
            return Ok((tagged.is_some() || project_js(path))
                .then(|| load_file(path))
                .flatten());
        };
        if !std::path::Path::new(path).is_absolute() {
            return Ok(None);
        }
        // The transform reads imported files itself.
        if data.is_some() || is_binary_asset_ext(path) {
            return match t.transform(path, "") {
                None => Ok(None),
                Some(Ok(code)) => Ok(Some(HookLoadOutput {
                    code: code.into(),
                    module_type: Some(ModuleType::Js),
                    ..Default::default()
                })),
                Some(Err(diags)) => Err(self.record_transform_errors(path, diags)),
            };
        }
        let Ok(bytes) = std::fs::read(path) else {
            return Ok(None);
        };
        let source = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(e) => String::from_utf8_lossy(&e.into_bytes()).into_owned(),
        };
        let transformed = t.transform(path, &source);
        let blanked = match &transformed {
            Some(Err(_)) => None,
            Some(Ok(code)) => self.server_code(args.id, path, code),
            None => self.server_code(args.id, path, &source),
        };
        let inert = self.browser.as_ref().is_some_and(|b| {
            b.server.contains(path)
                || (blanked.as_ref().is_some_and(|b| b.exports) && !b.kept.contains(path))
        });
        let no_effects = inert.then_some(rolldown_common::side_effects::HookSideEffects::False);
        match transformed {
            None if blanked.is_some() || tagged.is_some() || inert || project_js(path) => {
                Ok(Some(HookLoadOutput {
                    code: blanked.map_or(source, |b| b.code).into(),
                    module_type: Some(source_type_of(path).unwrap_or(ModuleType::Json)),
                    side_effects: no_effects,
                    ..Default::default()
                }))
            }
            None => Ok(None),
            Some(Ok(code)) => Ok(Some(HookLoadOutput {
                code: match &blanked {
                    Some(b) => b.code.as_str().into(),
                    None => code.into(),
                },
                // A transformed source file keeps its syntax (TypeScript,
                // JSX); stylesheets and assets become JavaScript.
                module_type: Some(source_type_of(path).unwrap_or(ModuleType::Js)),
                // A stylesheet stays in the module graph (and so in the
                // chunk's module list) even when nothing reads its exports.
                side_effects: match path.ends_with(".css") {
                    true => Some(rolldown_common::side_effects::HookSideEffects::NoTreeshake),
                    false => no_effects,
                },
                ..Default::default()
            })),
            Some(Err(diags)) => Err(self.record_transform_errors(path, diags)),
        }
    }
}

fn path_to_file_url(path: &str) -> String {
    // Strip Windows extended-length verbatim prefixes (`\\?\C:\...`, `\\?\UNC\...`)
    // before splitting on query `?`, since `\\?\` contains a literal `?`.
    let stripped = if let Some(unc) = path
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix("//?/UNC/"))
    {
        format!("//{unc}")
    } else if let Some(rest) = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"))
    {
        rest.to_owned()
    } else {
        path.to_owned()
    };
    let clean = stripped.split(['?', '#']).next().unwrap_or(&stripped);
    let mut out = String::from("file://");
    let normalized = clean.replace('\\', "/");
    if !normalized.starts_with('/') {
        out.push('/');
    }
    for b in normalized.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'/'
            | b'-'
            | b'_'
            | b'.'
            | b'~'
            | b':'
            | b'@' => out.push(b as char),
            _ => {
                use std::fmt::Write;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

fn is_ts_or_jsx_path(path: &str) -> bool {
    let clean = path.split(['?', '#']).next().unwrap_or(path);
    if clean.ends_with(".d.ts") || clean.ends_with(".d.mts") || clean.ends_with(".d.cts") {
        return false;
    }
    matches!(
        std::path::Path::new(clean)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("ts" | "tsx" | "mts" | "cts" | "jsx")
    )
}

pub(crate) fn is_binary_asset_ext(path: &str) -> bool {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "avif"
            | "ico"
            | "woff"
            | "woff2"
            | "ttf"
            | "otf"
            | "eot"
            | "mp4"
            | "webm"
            | "mp3"
            | "ogg"
            | "wav"
            | "pdf"
            | "wasm"
    )
}

#[cfg(test)]
mod tests {
    use super::path_to_file_url;

    #[test]
    fn migrate_jsx_in_project_js_only() {
        use super::{ModuleType, source_type_of};
        assert!(matches!(
            source_type_of("/app/data.js"),
            Some(ModuleType::Jsx)
        ));
        assert!(matches!(
            source_type_of("/app/node_modules/lib/index.js"),
            Some(ModuleType::Js)
        ));
        assert!(matches!(
            source_type_of("/app/data.mjs"),
            Some(ModuleType::Js)
        ));
    }

    #[test]
    fn path_to_file_url_handles_windows_and_verbatim_paths() {
        assert_eq!(
            path_to_file_url("/home/dev/app/index.mjs"),
            "file:///home/dev/app/index.mjs"
        );
        assert_eq!(
            path_to_file_url(r"C:\Users\dev\my app\index.mjs"),
            "file:///C:/Users/dev/my%20app/index.mjs"
        );
        assert_eq!(
            path_to_file_url(r"\\?\C:\Users\dev\app\index.mjs"),
            "file:///C:/Users/dev/app/index.mjs"
        );
        assert_eq!(
            path_to_file_url(r"\\?\UNC\server\share\app\index.mjs"),
            "file:////server/share/app/index.mjs"
        );
    }
}
