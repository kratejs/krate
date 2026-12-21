//! Resolve project aliases when a params export needs Node built-ins.
use krate_bundler::{
    AppConfig, BundleOutput, BundleRequest, Bundler, RolldownBundler, TierAnalyzer,
    node_eval::NodeEval,
    slice::{ModuleSlice, slice_module},
};
use krate_diag::Diagnostic;
use serde_json::{Map, Value};
use std::{path::Path, sync::Arc};

pub(crate) fn evaluate(
    app: &AppConfig,
    page: &Path,
) -> Result<Vec<Map<String, Value>>, Box<Diagnostic>> {
    use krate_bundler::{
        client::{AssetRoots, ClientCompiler},
        params::{ScriptEnv, static_params},
    };
    let tiers = Arc::new(
        TierAnalyzer::new(app.resolver.clone(), app.react_islands.clone())
            .with_sources(app.module_source.clone()),
    );
    let entries = std::iter::once(page.to_string_lossy().into_owned()).collect();
    let compiler = ClientCompiler::new(tiers.clone(), entries, None)
        .with_asset_roots(AssetRoots::for_project(&app.root))
        .with_host_globals(app.hosts.as_ref().map_or(&[][..], |h| h.globals()))
        .with_defines(app.env_defines.clone());
    // Keep the tier resolver for the Node pass as well as the embedded pass.
    let script = ScriptEnv {
        root: Some(app.root.clone()),
        env: app.script_env.clone().into_iter().collect(),
        resolver: Some(Arc::new(app.resolver.clone())),
        node: None,
    };
    let embedded = match static_params(page, &tiers, &compiler, app.hosts.as_deref(), &script) {
        Ok(params) => return Ok(params),
        Err(d) if krate_bundler::node_eval::needs_node(&d.message) => d,
        Err(d) => return Err(d),
    };
    let at = |msg: String| {
        Box::new(
            Diagnostic::error(format!("generateStaticParams: {msg}")).with_span(
                page.to_string_lossy(),
                0,
                0,
            ),
        )
    };
    let source = std::fs::read_to_string(page).map_err(|e| at(e.to_string()))?;
    let slice = slice_module(page, &source, &["generateStaticParams"]);
    let target = slice.as_ref().map_or(page, |s| s.path.as_path());
    let driver = format!(
        "import * as mod from {}; export default async function run() {{ const f = mod.generateStaticParams ?? mod.default?.generateStaticParams; return f({{ params: {{}} }}); }}",
        serde_json::to_string(&target.to_string_lossy()).unwrap()
    );

    let result = NodeEval {
        root: &app.root,
        runtime_dist: &app.runtime_dist,
        tiers: Some(tiers),
        env: &app.script_env,
        bundler: &ParamsBundle(slice),
    }
    .run(page.parent().unwrap_or(&app.root), &driver)
    .map_err(|e| at(format!("{e} (on Node after {})", embedded.message)))?;
    serde_json::from_value(result)
        .map_err(|e| at(format!("expected an array of params objects: {e}")))
}

// Keep the slice beside the page for relative imports without creating
// a second file in the project's source tree.
struct ParamsBundle(Option<ModuleSlice>);

impl Bundler for ParamsBundle {
    fn bundle(&self, req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>> {
        let mut req = req.clone();
        if let Some(slice) = &self.0 {
            req.virtual_modules.insert(
                slice.path.to_string_lossy().into_owned(),
                slice.source.clone(),
            );
        }
        RolldownBundler.bundle(&req)
    }
}
