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

/// The wrapper that renders `page` with `props` (a JSON object): its path
/// and source.
pub(crate) fn props_wrapper(page: &Path, props: &str) -> Result<(String, String), Box<Diagnostic>> {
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
        "import KratePage from {};\nexport default function KratePageProps() {{ return <KratePage{attrs} />; }}\n",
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
    let page_str = page.to_string_lossy();
    let source = compiler
        .read(&page_str)
        .map(|s| compiler.prepare(&page_str, s))
        .map_err(|_| Box::new(at("cannot evaluate generateStaticParams".into())))?;
    let slice = crate::slice::slice_module(page, &source, &["generateStaticParams"]);
    let mut js_error = None;
    if let Some(slice) = &slice {
        if let Ok(value) = static_eval(page, Some(&slice.source), tiers, compiler, hosts)
            && let Ok(list) = param_list(page, &value)
        {
            return Ok(list);
        }
        match script_eval(page, Some(slice), hosts, script) {
            Ok(value) => return param_list(page, &value),
            Err(e) => js_error = Some(e),
        }
    } else if let Ok(value) = static_eval(page, None, tiers, compiler, hosts)
        && let Ok(list) = param_list(page, &value)
    {
        return Ok(list);
    }
    match script_eval(page, None, hosts, script) {
        Ok(value) => param_list(page, &value),
        Err(e) => {
            let e = js_error.unwrap_or(e);
            Err(Box::new(
                at(format!("generateStaticParams could not be evaluated at build time: {e}"))
                    .with_hint(
                        "return an array of params objects computed from literals, imports of the project and other build-time values",
                    ),
            ))
        }
    }
}

/// What build-time JavaScript sees: its `process.env`, and how project
/// imports resolve (path aliases).
#[derive(Clone, Default)]
pub struct ScriptEnv {
    pub env: std::collections::HashMap<String, String>,
    pub resolver: Option<std::sync::Arc<krate_frontend::Resolver>>,
}

/// Evaluates `generateStaticParams` with the static evaluator: of the
/// page's `slice` (standing at the page's place), or imported from the
/// page itself.
fn static_eval(
    page: &Path,
    slice: Option<&str>,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
) -> Result<serde_json::Value, String> {
    let ctx = IrContext::default();
    let alloc = Allocator::default();
    let mut set = ModuleSet::new();
    let module = match slice {
        Some(s) => s.to_owned(),
        None => format!(
            "import {{ generateStaticParams }} from {};\n",
            import_of(page).map_err(|e| e.message)?
        ),
    };
    let src = format!(
        "{module}\nconst __krateStaticParams = generateStaticParams({{ params: {{}} }});\nexport default function KrateStaticParams() {{ return <template data-json={{JSON.stringify(__krateStaticParams)}} />; }}\n"
    );
    let path = wrapper_path(page, "params");
    let id = set
        .add_entry(&alloc, &path, &src, &ctx.tiers)
        .map_err(|_| "the page does not parse".to_owned())?;
    set.load_imports(&alloc, &ctx.tiers, &KrateLoader { tiers, compiler });
    let host_modules = hosts.map(|h| h.for_page(&format!("params:{}", page.display())));
    let ir = krate_ir::compile_page_with(&ctx, &alloc, &set, id, &[], host_modules.as_deref())
        .map_err(|e| e.to_string())?;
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
    hosts: Option<&dyn crate::sources::HostProvider>,
    script: &ScriptEnv,
) -> Result<serde_json::Value, String> {
    let dir = page.parent().unwrap_or(Path::new("")).to_path_buf();
    let target = slice.map_or(page, |s| s.path.as_path());
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let spec = serde_json::to_string(&format!("./{name}")).map_err(|e| e.to_string())?;
    let source = format!(
        "import * as mod from {spec};\nconst fn = mod.generateStaticParams || (mod.default && mod.default.generateStaticParams);\nif (typeof fn !== \"function\") throw new Error(\"generateStaticParams is not a function\");\nPromise.resolve(fn({{ params: {{}} }})).then((r) => {{ globalThis.{result} = r === undefined ? null : r; }}, (e) => {{ globalThis.{error} = String((e && e.message) || e); }});\n",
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
    // generateStaticParams renders nothing: JSX in the modules it loads
    // compiles to a stub instead of the server renderer and its imports.
    let jsx = dir.join("__krate_jsx_stub__.js");
    virtual_files.insert(jsx.clone(), JSX_STUB.into());
    host_paths.push((format!("{JSX_STUB_SOURCE}/jsx-runtime"), jsx.clone()));
    host_paths.push((format!("{JSX_STUB_SOURCE}/jsx-dev-runtime"), jsx));
    let resolver = script.resolver.clone();
    let hook: krate_jseval::ResolveHook =
        std::sync::Arc::new(move |importer: &Path, spec: &str| {
            if let Some((_, p)) = host_paths.iter().find(|(s, _)| s == spec) {
                return Some(p.clone());
            }
            if spec.starts_with('.') || spec.starts_with('/') {
                return None;
            }
            // Only aliases into the project; packages resolve as Node does.
            let r = resolver
                .as_ref()?
                .try_resolve(&importer.to_string_lossy(), spec)?;
            (!r.contains("/node_modules/")).then(|| r.into())
        });
    krate_jseval::eval(&krate_jseval::Options {
        source,
        resolve_dir: dir,
        sourcefile: Some("__krate_static_params.ts".into()),
        env: script.env.clone(),
        await_jobs: true,
        node_shims: true,
        jsx_import_source: Some(JSX_STUB_SOURCE.into()),
        virtual_files,
        resolve_import: Some(hook),
        ..Default::default()
    })
    .map_err(|e| e.to_string())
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
    };
    static_params(page, &tiers, &compiler, cfg.hosts.as_deref(), &script)
}
