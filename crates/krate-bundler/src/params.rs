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
pub fn static_params(
    page: &Path,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, Box<Diagnostic>> {
    let ctx = IrContext::default();
    let alloc = Allocator::default();
    let mut set = ModuleSet::new();
    let src = format!(
        "import {{ generateStaticParams as gsp }} from {};\nconst params = gsp({{ params: {{}} }});\nexport default function KrateStaticParams() {{ return <template data-json={{JSON.stringify(params)}} />; }}\n",
        import_of(page)?
    );
    let path = wrapper_path(page, "params");
    let at = |msg: String| Diagnostic::error(msg).with_span(page.to_string_lossy(), 0, 0);
    let id = set
        .add_entry(&alloc, &path, &src, &ctx.tiers)
        .map_err(|_| Box::new(at("cannot evaluate generateStaticParams".into())))?;
    set.load_imports(&alloc, &ctx.tiers, &KrateLoader { tiers, compiler });
    let host_modules = hosts.map(|h| h.for_page(&format!("params:{}", page.display())));
    let ir = krate_ir::compile_page_with(&ctx, &alloc, &set, id, &[], host_modules.as_deref())
        .map_err(|e| Box::new(at(e.to_string())))?;
    let html = krate_ir::html::render_page(&ir, Default::default());
    let unknown = || {
        Box::new(
            at("generateStaticParams could not be evaluated at build time".into()).with_hint(
                "return an array of params objects computed from literals, imports of the project and other build-time values; a function that fetches or awaits runs at request time",
            ),
        )
    };
    let start = html.find("data-json=\"").ok_or_else(unknown)? + "data-json=\"".len();
    let end = start + html[start..].find('"').ok_or_else(unknown)?;
    let json = unescape_attr(&html[start..end]);
    let value: serde_json::Value = serde_json::from_str(&json).map_err(|_| unknown())?;
    let list = value.as_array().ok_or_else(|| {
        Box::new(
            at(format!("generateStaticParams returned {json}, not an array"))
                .with_hint("return an array such as [{ id: \"a\" }, { id: \"b\" }]; an async function is not supported in static builds"),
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
        .with_host_globals(cfg.hosts.as_ref().map_or(&[][..], |h| h.globals()));
    static_params(page, &tiers, &compiler, cfg.hosts.as_deref())
}
