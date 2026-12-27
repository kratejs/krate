//! Server rendering of real React islands at build time.
//!
//! A real React island whose props are all known at build time is
//! rendered once per build with React's own server renderer
//! (`react-dom/server`'s `renderToString`), and the browser hydrates that
//! markup with `hydrateRoot`. Whatever `renderToString` returns for the
//! island's tree is its server markup: the browser mounts the same tree
//! (`krate:island-react-tree`, the island in its error boundary) with the
//! same props and the same `identifierPrefix`, so `useId` agrees and
//! React adopts the nodes instead of creating them.
//!
//! Each island is decided on its own. One stays client-only, with its
//! `client:fallback` text and a [`ClientOnlyIsland`] naming the reason,
//! when:
//!
//! - it draws through a react-reconciler renderer (@react-three/fiber,
//!   react-konva, a package built on `react-reconciler`): those render
//!   into a canvas or WebGL context in the browser, and their server
//!   markup is an empty shell;
//! - a prop is only known in the browser (computed at run time, or a
//!   function other than a DOM event handler);
//! - it threw on the server (a browser-only API), at import or while
//!   rendering (also a KR8008 warning, as for Preact islands);
//! - a Suspense boundary in it did not finish (`renderToString` does not
//!   wait for data, and the browser would switch that boundary to a
//!   client render with a recoverable error).
//!
//! The render reuses the hardening of the Preact island render
//! ([`crate::ssr`]): its own work directory, the result in a file named on
//! the command line (never stdout), a deadline, the process group killed
//! when Node exits or times out, and a minimal environment. Each island
//! module is imported dynamically inside its own try, so one that throws
//! at import time leaves the others rendered.

use std::collections::BTreeMap;
use std::sync::Arc;

use krate_diag::{Diagnostic, Severity};
use oxc_allocator::Allocator;

use crate::app::{AliasHook, AppConfig, CompiledPage, IslandUse, write_file};
use crate::bundler::{BundleRequest, Bundler, EntryPoint, FileKind, Platform};
use crate::client::{ClientCompiler, StyleTransform};
use crate::islands::Island;
use crate::ssr::{IslandHtml, IslandResult, deadline, run_node, warning, work_dir};
use crate::tiers::{Tier, TierAnalyzer, is_react_specifier};

/// The module both the browser mount and the server render build the
/// island's tree with.
pub const TREE_SPECIFIER: &str = "krate:island-react-tree";
pub const TREE_JS: &str = include_str!("js/island-react-tree.js");

/// A real React island that the build did not render, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientOnlyIsland {
    pub route: String,
    /// The island id (`data-island`).
    pub island: String,
    /// The module the island's element is in.
    pub module: String,
    pub reason: ClientOnlyReason,
}

/// Why a real React island is rendered in the browser only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientOnlyReason {
    /// It draws through this react-reconciler renderer (a package name).
    Reconciler(String),
    /// A prop is only known in the browser.
    RuntimeProps,
    /// It threw on the server, with this message.
    Threw(String),
    /// A Suspense boundary in it did not finish on the server.
    Suspended,
    /// It is content of a Preact island: React cannot read the context
    /// around it in this render.
    InPreactIsland,
    /// The render as a whole failed (bundle, Node, deadline).
    RenderFailed(String),
}

impl std::fmt::Display for ClientOnlyReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Reconciler(pkg) => write!(
                f,
                "it draws through {pkg}, a react-reconciler renderer that needs the browser"
            ),
            Self::RuntimeProps => f.write_str("a prop is only known in the browser"),
            Self::Threw(msg) => write!(f, "it threw on the server ({msg})"),
            Self::Suspended => {
                f.write_str("a Suspense boundary in it did not finish on the server")
            }
            Self::InPreactIsland => {
                f.write_str("it is inside a Preact island, whose context it may read")
            }
            Self::RenderFailed(msg) => write!(f, "the server render failed ({msg})"),
        }
    }
}

/// Rendered React islands by placeholder key, the warnings of failed
/// renders and the islands left to the browser.
#[derive(Debug, Default)]
pub struct ReactIslandHtml {
    pub html: IslandHtml,
    pub client_only: Vec<ClientOnlyIsland>,
}

/// The `identifierPrefix` of an island use: the island id and the use's
/// ordinal among the uses of that island on the page. Deterministic, the
/// same in the server render and the host (`data-id-prefix`), and unique
/// among the roots of a page; a host the SPA router keeps across pages
/// keeps its prefix, and it never collides with another island's.
pub fn id_prefix(page: &CompiledPage, u: &IslandUse) -> String {
    let ordinal = page
        .islands
        .iter()
        .take_while(|o| o.key != u.key)
        .filter(|o| o.island.id == u.island.id && !o.key.is_empty())
        .count();
    format!("{}-{ordinal}-", u.island.id)
}

/// One island to render.
struct Job<'p> {
    page: &'p CompiledPage,
    use_: &'p IslandUse,
    props: &'p str,
}

/// Renders the real React islands of the pages that React can render on
/// the server (see the module docs). Never fails the build: an island
/// that cannot be rendered stays client-only.
pub fn render_react_islands(
    cfg: &AppConfig,
    pages: &[CompiledPage],
    bundler: &dyn Bundler,
    tiers: &Arc<TierAnalyzer>,
    compiler: &Arc<ClientCompiler>,
) -> ReactIslandHtml {
    let mut out = ReactIslandHtml::default();
    let mut reconcilers: BTreeMap<&str, Option<String>> = BTreeMap::new();
    let mut jobs = Vec::new();
    for page in pages {
        for u in page
            .islands
            .iter()
            .filter(|u| u.island.tier == Tier::React && !u.key.is_empty() && u.id_prefix.is_none())
        {
            let reconciler = reconcilers
                .entry(u.island.id.as_str())
                .or_insert_with(|| reconciler_of(&u.island, tiers));
            let reason = match (reconciler, &u.props) {
                (Some(pkg), _) => ClientOnlyReason::Reconciler(pkg.clone()),
                (None, None) => ClientOnlyReason::RuntimeProps,
                (None, Some(_)) if u.within.is_some() => ClientOnlyReason::InPreactIsland,
                (None, Some(props)) => {
                    jobs.push(Job {
                        page,
                        use_: u,
                        props,
                    });
                    continue;
                }
            };
            out.client_only.push(client_only(page, u, reason));
        }
    }
    if jobs.is_empty() {
        return out;
    }
    let results = match run(cfg, &jobs, bundler, tiers, compiler) {
        Ok(r) => r,
        Err((msg, mut details)) => {
            out.html.warnings.push(warning(format!(
                "real React islands are rendered in the browser only: {msg}"
            )));
            out.html.warnings.append(&mut details);
            for j in &jobs {
                out.client_only.push(client_only(
                    j.page,
                    j.use_,
                    ClientOnlyReason::RenderFailed(msg.clone()),
                ));
            }
            return out;
        }
    };
    for j in &jobs {
        let reason = match results.get(&j.use_.key) {
            Some(IslandResult {
                html: Some(html), ..
            }) if !suspended(html) => {
                out.html.html.insert(j.use_.key.clone(), html.clone());
                continue;
            }
            Some(IslandResult { html: Some(_), .. }) => ClientOnlyReason::Suspended,
            Some(IslandResult { error, .. }) => {
                ClientOnlyReason::Threw(error.clone().unwrap_or_else(|| "unknown error".into()))
            }
            None => ClientOnlyReason::RenderFailed("no result".into()),
        };
        if let ClientOnlyReason::Threw(_) | ClientOnlyReason::RenderFailed(_) = &reason {
            out.html.warnings.push(
                warning(format!(
                    "island {} is rendered in the browser only: {reason}",
                    j.use_.island.id
                ))
                .with_span(&j.use_.island.module, 0, 0),
            );
        }
        out.client_only.push(client_only(j.page, j.use_, reason));
    }
    out
}

fn client_only(page: &CompiledPage, u: &IslandUse, reason: ClientOnlyReason) -> ClientOnlyIsland {
    ClientOnlyIsland {
        route: page.page.route.clone(),
        island: u.island.id.clone(),
        module: u.island.module.clone(),
        reason,
    }
}

/// Whether `renderToString` left a Suspense boundary to the client: a
/// boundary it gave up on (`<!--$!-->`) or one still pending (`<!--$?-->`).
fn suspended(html: &str) -> bool {
    html.contains("<!--$!-->") || html.contains("<!--$?-->")
}

/// The reconciler renderer an island module reaches through its imports.
pub(crate) fn reconciler_of(island: &Island, tiers: &TierAnalyzer) -> Option<String> {
    let alloc = Allocator::default();
    let st = oxc_span::SourceType::tsx();
    let ret = oxc_parser::Parser::new(&alloc, &island.source, st).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let info = krate_frontend::graph::module_info(&ret.program, &island.source, &island.module);
    info.imports.iter().filter(|r| !r.type_only).find_map(|r| {
        if r.specifier == "react-reconciler" || r.specifier.starts_with("react-reconciler/") {
            return Some("react-reconciler".to_owned());
        }
        if is_react_specifier(&r.specifier) {
            return None;
        }
        // Local modules are imported by absolute path (the island
        // module is virtual), packages as written.
        let target = if std::path::Path::new(&r.specifier).is_absolute() {
            r.specifier.clone()
        } else {
            tiers.resolve(&island.module, &r.specifier)?
        };
        tiers.reconciler_reached(&target)
    })
}

/// Bundles the islands with React's server renderer for Node, runs it
/// and reads the results by placeholder key. Err is the reason the whole
/// render failed, with the bundler's diagnostics.
fn run(
    cfg: &AppConfig,
    jobs: &[Job<'_>],
    bundler: &dyn Bundler,
    tiers: &Arc<TierAnalyzer>,
    compiler: &Arc<ClientCompiler>,
) -> Result<BTreeMap<String, IslandResult>, (String, Vec<Diagnostic>)> {
    let mut req = BundleRequest::new(Platform::Node, &cfg.root);
    crate::actions::add_proxies(&mut req, cfg);
    req.resolve_hook = Some(Arc::new(AliasHook::new(tiers.clone())));
    req.transform = Some(Arc::new(StyleTransform {
        compiler: compiler.clone(),
    }));
    crate::client::locate_sources(&mut req, tiers);
    req.minify = false;
    req.jsx_import_source = Some("react".into());
    req.define = vec![("process.env.NODE_ENV".into(), "\"production\"".into())];
    req.virtual_modules
        .insert(TREE_SPECIFIER.into(), TREE_JS.into());
    let mut driver = format!(
        "import {{ renderToString }} from \"react-dom/server\";\nimport {{ islandTree }} from {TREE_SPECIFIER:?};\nconst islands = {{\n"
    );
    let mut seen = Vec::new();
    for j in jobs {
        let island = &j.use_.island;
        if seen.contains(&island.id.as_str()) {
            continue;
        }
        seen.push(&island.id);
        let module = format!("krate:island/{}.tsx", island.id);
        req.virtual_modules
            .insert(module.clone(), island.source.clone());
        driver.push_str(&format!("  {:?}: () => import({module:?}),\n", island.id));
    }
    driver.push_str("};\nconst jobs = [\n");
    for j in jobs {
        driver.push_str(&format!(
            "  [{:?}, {:?}, {:?}, () => ({})],\n",
            j.use_.key,
            j.use_.island.id,
            id_prefix(j.page, j.use_),
            j.props
        ));
    }
    driver.push_str(
        "];\nconst out = {};\nfor (const [key, id, identifierPrefix, props] of jobs) {\n  try {\n    const { default: Island } = await islands[id]();\n    out[key] = { html: renderToString(islandTree(Island, props(), null), { identifierPrefix }) };\n  } catch (e) {\n    out[key] = { error: String((e && e.message) || e) };\n  }\n}\nconst { writeFileSync } = await import(\"node:fs\");\nwriteFileSync(process.argv[2], JSON.stringify(out));\nprocess.exit(0);\n",
    );
    req.virtual_modules
        .insert("krate:react-island-ssr".into(), driver);
    req.entries = vec![EntryPoint {
        name: "react-island-ssr".into(),
        module: "krate:react-island-ssr".into(),
    }];
    req.entry_names = "[name].mjs".into();
    req.chunk_names = "[name]-[hash].mjs".into();
    let bundle = crate::app::bundle_in_session(cfg, "react-island-ssr", &req, bundler);
    let bundle = bundle.map_err(|e| {
        (
            "their server bundle failed".to_owned(),
            e.into_iter()
                .map(|d| d.with_severity(Severity::Warning))
                .collect(),
        )
    })?;
    let run = || run_islands(cfg, &bundle);
    match &cfg.session {
        Some(session) => session.render(&bundle, run),
        None => run(),
    }
}

/// Runs the script of `bundle` in Node; its results by placeholder key.
fn run_islands(
    cfg: &AppConfig,
    bundle: &crate::bundler::BundleOutput,
) -> Result<BTreeMap<String, IslandResult>, (String, Vec<Diagnostic>)> {
    let dir_guard = work_dir(&cfg.root).map_err(|e| (e.to_string(), Vec::new()))?;
    let dir = dir_guard.path().to_path_buf();
    let mut entry = None;
    for f in &bundle.files {
        write_file(&dir.join(&f.path), &f.contents)
            .map_err(|d| ("cannot write the server bundle".to_owned(), d))?;
        if matches!(f.kind, FileKind::Entry { .. }) {
            entry = Some(dir.join(&f.path));
        }
    }
    let entry = entry.ok_or_else(|| ("the server bundle has no entry".to_owned(), Vec::new()))?;
    let result_file = dir.join("result.json");
    let ran = run_node(&entry, &result_file, &cfg.root, deadline());
    let result = std::fs::read(&result_file);
    drop(dir_guard);
    ran.map_err(|msg| (msg, Vec::new()))?;
    let result = result.map_err(|e| (format!("no result ({e})"), Vec::new()))?;
    serde_json::from_slice(&result).map_err(|e| (e.to_string(), Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfinished_suspense_boundaries_are_not_server_markup() {
        assert!(suspended(
            "<div><!--$!--><template></template>x<!--/$--></div>"
        ));
        assert!(suspended("<!--$?-->x<!--/$-->"));
        assert!(!suspended("<div><!--$-->done<!--/$--></div>"));
    }

    #[test]
    fn reasons_read_as_sentences() {
        assert_eq!(
            ClientOnlyReason::Reconciler("@react-three/fiber".into()).to_string(),
            "it draws through @react-three/fiber, a react-reconciler renderer that needs the browser"
        );
        assert_eq!(
            ClientOnlyReason::RuntimeProps.to_string(),
            "a prop is only known in the browser"
        );
    }
}
