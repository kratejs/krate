//! Renderer packages publish separate components for Preact islands.
//! The default entry uses Krate component decorators and DOM bindings.
use krate_bundler::{
    AppConfig, AppOutput, BundleOutput, BundleRequest, Bundler, Platform, bundler::ImportContexts,
};
use krate_diag::Diagnostic;
use std::sync::Arc;

pub(crate) fn build_app(
    app: &AppConfig,
    bundler: &dyn Bundler,
) -> Result<AppOutput, Vec<Diagnostic>> {
    let importer = app.root.join("package.json");
    let entries: Vec<_> = [
        ("@krate/three", "@krate/three/island"),
        ("@krate/three/drei", "@krate/three/island/drei"),
        ("@krate/konva", "@krate/konva/island"),
        ("@krate/motion", "@krate/motion/island"),
    ]
    .into_iter()
    .filter(|(_, target)| {
        app.resolver
            .try_resolve(&importer.to_string_lossy(), target)
            .is_some()
    })
    .collect();
    let hints = app.runtime_dist.join("hints.js");
    // Dev page builds (`app.runtime_url.is_some()`) pass empty `server_routes` so they do
    // not overwrite `.krate/dev-out/.krate/server` (built by `build_server_routes`).
    let middleware = if app.runtime_url.is_none() {
        metadata_middleware(app)
    } else {
        None
    };
    let mut config = app.clone();
    if middleware.is_some() {
        let own = config.server_routes.middleware.as_deref();
        config.embedded.middleware &= !own.is_some_and(krate_bundler::embedded::wants_node);
        config.server_routes.middleware = Some("krate:metadata-middleware".into());
    }
    krate_bundler::build_app(
        &config,
        &IslandResolver {
            bundler,
            middleware,
            root: app.root.clone(),
            resolver: app.resolver.clone(),
            entries,
            hints: hints
                .is_file()
                .then(|| serde_json::to_string(&hints.to_string_lossy()).unwrap()),
        },
    )
}

type Entry = (&'static str, &'static str);
struct IslandResolver<'a> {
    bundler: &'a dyn Bundler,
    root: std::path::PathBuf,
    entries: Vec<Entry>,
    middleware: Option<String>,
    resolver: krate_frontend::Resolver,
    hints: Option<String>,
}

impl Bundler for IslandResolver<'_> {
    fn bundle(&self, req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>> {
        let mut request;
        if let Some(inner) = &req.contexts {
            request = req.clone();
            request.contexts = Some(Arc::new(RendererContexts {
                inner: inner.clone(),
                entries: self.entries.clone(),
                browser: req.platform == Platform::Browser,
            }));
        } else if req.jsx_import_source.as_deref() == Some("preact") {
            request = req.clone();
            request.alias.extend(
                self.entries
                    .iter()
                    .map(|(from, to)| (format!("{from}$"), to.to_string())),
            );
        } else {
            request = req.clone();
        }
        // Migrated packages can still import the Next navigation hooks.
        for spec in ["next/navigation", "next/navigation.js"] {
            request
                .virtual_modules
                .insert(spec.into(), "export * from '@krate/runtime';".into());
        }
        if req.platform == Platform::Browser {
            request.transform = Some(Arc::new(krate_bundler::client::BrowserImports(
                request.transform.take(),
            )));
        }
        if req.platform.is_server() {
            for (id, source) in &mut request.virtual_modules {
                if id.starts_with("krate:server/") {
                    *source = layout_params(source);
                }
            }
            if let Some(code) = &self.middleware {
                request
                    .virtual_modules
                    .insert("krate:metadata-middleware".into(), code.clone());
            }
            request
                .virtual_modules
                .insert("krate:server-only".into(), "export {};".into());
            // Keep private workspace dependencies external, including native
            // addons. The resolver maps their Node entries to file URLs.
            let external = req.platform == Platform::Node;
            if external {
                request.served.push((
                    self.root.join(".krate/private-node"),
                    "file://localhost".into(),
                ));
            }
            request.resolve_hook = Some(Arc::new(ServerPackages {
                node: external.then(node_resolver),
                inner: req.resolve_hook.clone(),
                root: self.root.clone(),
                entries: self.entries.clone(),
                resolver: self.resolver.clone(),
            }));
        }
        // React DOM resource hints use Krate's render scope on the
        // server and append link elements in the browser.
        if let Some(hints) = &self.hints
            && let Some(dom) = request
                .virtual_modules
                .get_mut(krate_bundler::app::PREACT_REACT_DOM)
        {
            dom.push_str(&format!("\nexport {{ preload, preinit, preconnect, prefetchDNS, preloadModule, preinitModule }} from {hints};\n"));
        }
        self.bundler.bundle(&request)
    }
}

struct RendererContexts {
    inner: Arc<dyn ImportContexts>,
    entries: Vec<Entry>,
    browser: bool,
}

impl ImportContexts for RendererContexts {
    fn alias(&self, ctx: Option<&str>, spec: &str) -> Option<String> {
        // Browser islands default to Preact. Server bundles use an
        // explicit Preact context alongside the server and React ones.
        if (ctx == Some("preact") || (self.browser && ctx.is_none()))
            && let Some((_, target)) = self.entries.iter().find(|(from, _)| *from == spec)
        {
            return Some(target.to_string());
        }
        self.inner.alias(ctx, spec)
    }
    fn context_of_virtual(&self, id: &str) -> Option<String> {
        self.inner.context_of_virtual(id)
    }
    fn separate(&self, ctx: &str, path: &str) -> bool {
        self.inner.separate(ctx, path)
    }
    fn external(&self, ctx: &str, spec: &str) -> Option<bool> {
        self.inner.external(ctx, spec)
    }
}

fn layout_params(source: &str) -> String {
    source.replace(
        ", { children: jsx(",
        ", { params: props.params, children: jsx(",
    )
}

#[test]
fn w5a_layout_params() {
    let source = "jsx(L0, { children: jsx(L1, { children: jsx(Page, props) }) })";
    assert_eq!(
        layout_params(source)
            .matches("params: props.params")
            .count(),
        2
    );
}

fn node_resolver() -> oxc_resolver::Resolver {
    oxc_resolver::Resolver::new(oxc_resolver::ResolveOptions {
        condition_names: vec!["node".into(), "import".into(), "default".into()],
        main_fields: vec!["main".into()],
        symlinks: false,
        ..Default::default()
    })
}

struct ServerPackages {
    /// Finds what stays external; None when packages are bundled.
    node: Option<oxc_resolver::Resolver>,
    root: std::path::PathBuf,
    entries: Vec<Entry>,
    inner: Option<Arc<dyn krate_bundler::bundler::ResolveHook>>,
    resolver: krate_frontend::Resolver,
}

impl krate_bundler::bundler::ResolveHook for ServerPackages {
    fn resolve(&self, importer: &str, spec: &str) -> Option<String> {
        if spec == "server-only" {
            return Some("krate:server-only".into());
        }
        if let Some(path) = self.inner.as_ref().and_then(|h| h.resolve(importer, spec)) {
            return Some(path);
        }
        // Workspace packages can publish source with extensionless imports.
        // Bundle those entries so Node only has to load compiled JavaScript.
        if self.entries.iter().any(|(from, _)| *from == spec)
            || !krate_frontend::resolve::is_bare_specifier(spec)
        {
            return None;
        }
        // An external import must resolve from the emitted server bundle.
        // Workspace sources may depend on packages private to their package.
        if let Some(node) = &self.node
            && !krate_frontend::resolve::is_node_builtin(spec)
            && !krate_frontend::resolve::in_node_modules(importer)
            && !std::path::Path::new(importer).starts_with(&self.root)
            && self
                .resolver
                .try_resolve(&self.root.join("package.json").to_string_lossy(), spec)
                .is_none()
        {
            let resolved = node
                .resolve(std::path::Path::new(importer).parent()?, spec)
                .ok()?
                .full_path()
                .to_string_lossy()
                .into_owned();
            if resolved.is_empty() {
                return None;
            }
            if resolved.ends_with(".js") || resolved.ends_with(".cjs") || resolved.ends_with(".mjs")
            {
                let escaped = resolved
                    .replace('\\', "/")
                    .replace('%', "%25")
                    .replace('#', "%23")
                    .replace('?', "%3F")
                    .replace(' ', "%20");
                // Not Path::join: a Windows path (`C:/...`) would replace
                // the directory it is joined to.
                return Some(format!(
                    "{}/{}",
                    self.root.join(".krate/private-node").display(),
                    escaped.trim_start_matches('/')
                ));
            }
            return Some(resolved);
        }
        self.resolver.try_resolve(importer, spec).filter(|path| {
            (path.ends_with(".ts") || path.ends_with(".tsx")) && !path.ends_with(".d.ts")
        })
    }
}

// Request-time metadata shares the site's server middleware entry.
fn metadata_middleware(app: &AppConfig) -> Option<String> {
    use crate::metaroutes::{self, Kind};
    let mut cases = String::new();
    let mut paths = Vec::new();
    for file in metaroutes::find(&app.pages_dir)
        .into_iter()
        .filter(metaroutes::per_request)
    {
        let (name, render, mime) = match file.kind {
            Kind::Robots => ("robots.txt", "renderRobotsTXT", "text/plain"),
            Kind::Sitemap => ("sitemap.xml", "renderSitemapXML", "application/xml"),
            Kind::Manifest => (
                "manifest.webmanifest",
                "renderManifestJSON",
                "application/manifest+json",
            ),
            _ => continue,
        };
        let path = format!("/{name}");
        let url = if file.url_dir.is_empty() {
            path
        } else {
            format!("/{}{path}", file.url_dir)
        };
        let source = serde_json::to_string(&file.path).ok()?;
        paths.push(url.clone());
        let url = serde_json::to_string(&format!("{}{url}", app.base_path)).ok()?;
        cases.push_str(&format!(
            r#"
        case {url}: {{
          const {{default: value}} = await import({source});
          return new Response(runtime.{render}(typeof value === "function" ? await value() : value),
            {{headers: {{"content-type": "{mime}; charset=utf-8"}}}});
        }}"#
        ));
    }
    if cases.is_empty() {
        return None;
    }
    let paths = serde_json::to_string(&paths).ok()?;
    let (setup, fallback) = if let Some(path) = &app.server_routes.middleware {
        let path = serde_json::to_string(path).ok()?;
        (
            format!(
                r#"import * as user from {path};
const matcher = Reflect.get(user, "config")?.matcher;
export const config = matcher == null ? {{}} : {{ matcher: [].concat(matcher, {paths}) }};"#
            ),
            "return (Reflect.get(user, 'middleware') ?? Reflect.get(user, 'default'))(request, event);",
        )
    } else {
        (format!("export const config = {{ matcher: {paths} }};"), "")
    };
    Some(format!(
        r#"import * as runtime from "@krate/runtime/server";
{setup}
export async function middleware(request, event) {{
    switch (new URL(request.url).pathname) {{ {cases} }}
    {fallback}
}}"#
    ))
}

#[test]
fn w5a_workspace_private_server_dependency() {
    use krate_bundler::bundler::ResolveHook;
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("storage/node_modules/sdk");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"sdk","main":"index.js","module":"esm.js"}"#,
    )
    .unwrap();
    std::fs::write(pkg.join("index.js"), "export const test = true").unwrap();
    std::fs::write(pkg.join("esm.js"), "export const test = false").unwrap();
    let resolver = ServerPackages {
        node: Some(node_resolver()),
        root: dir.path().join("app"),
        entries: vec![],
        inner: None,
        resolver: Default::default(),
    };
    let importer = dir.path().join("storage/index.ts");
    assert_eq!(
        resolver.resolve(&importer.to_string_lossy(), "sdk"),
        Some(format!(
            "{}/{}",
            resolver.root.join(".krate/private-node").display(),
            pkg.join("index.js")
                .to_string_lossy()
                .replace('\\', "/")
                .trim_start_matches('/')
        ))
    );
    assert_eq!(
        resolver.resolve(&importer.to_string_lossy(), "node:fs"),
        None
    );
}
