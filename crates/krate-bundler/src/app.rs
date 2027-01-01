//! Building an app's pages with the bundler boundary (the Stage 6 part of
//! the static build; Stage 7 adds the document shell, images and the
//! rest).
//!
//! ```text
//! pages      discover src/pages, layouts by directory
//! compile    per page on rayon, in its own arena: the modules it reaches
//!            (krate-ir), the server HTML, the client modules (cached
//!            across pages), the islands found in them
//! islands    one bundle per island tier, one entry per page; islands
//!            with build-time props are server-rendered in Node (Preact
//!            with preact-render-to-string, real React with react-dom)
//! client     one bundle of every page's hydration entry: shared chunks,
//!            the trimmed runtime, content-hashed names
//! write      HTML with module preloads and stylesheets, the bundles
//! server     <out>/.krate/server-bundles for pages rendered per request
//! publish    the staged output swapped in as one generation
//! ```
//!
//! Output depends only on the inputs: pages are compiled in parallel but
//! collected in route order, and bundling is deterministic.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use krate_diag::{Diagnostic, Severity};
use krate_frontend::Resolver;
use krate_frontend::resolve::in_node_modules;
use krate_ir::{IrContext, ModuleSet, SourceLoader};
use krate_renderer::html::{Hooks, HtmlOptions};
use krate_renderer::runtime::RuntimeManifest;
use oxc_allocator::Allocator;
use rayon::prelude::*;
use sha2::{Digest, Sha256};

use crate::bundler::{BundleOutput, BundleRequest, Bundler, EntryPoint, Platform};
use crate::client::{
    ClientCompiler, ISLANDS_JS, KrateTransform, StyleTransform, runtime_facade, runtime_usage,
};
use crate::fonts::{FontPreload, SheetFonts, shows_code, with_font_display};
use crate::islands::{Island, island_id};
use crate::tiers::{Tier, TierAnalyzer};

#[path = "css_plan.rs"]
mod css_plan;
#[path = "lazy_dedup.rs"]
mod lazy_dedup;

/// What to build.
#[derive(Clone, Debug)]
pub struct AppConfig {
    /// The project root (where node_modules is).
    pub root: PathBuf,
    pub pages_dir: PathBuf,
    pub out_dir: PathBuf,
    /// @krate/runtime's dist directory (its ES modules and
    /// krate-features.json).
    pub runtime_dist: PathBuf,
    pub minify: bool,
    /// Minify the server bundles too: they are deployed. Elsewhere they stay
    /// readable, for the stack traces.
    pub minify_server: bool,
    pub spa: bool,
    /// Middleware, redirects or rewrites may answer another query of a
    /// page's URL differently, so the client router asks the server.
    pub url_rules: bool,
    /// `react.islands`: packages that run on real React.
    pub react_islands: Vec<String>,
    /// Write `.krate/server-bundles` for pages rendered per request.
    pub server_bundles: bool,
    /// The output goes to a host that runs no code of the site.
    pub static_host: bool,
    /// The site is the UI of a desktop app.
    pub native: bool,
    /// Pages that can do without a runtime do (see compact.rs).
    pub direct: bool,
    /// Render Preact and real React islands on the server (needs Node).
    pub island_ssr: bool,
    /// Module resolution (tsconfig paths and Krate's package rules).
    pub resolver: Resolver,
    /// The pages to build, when the caller discovered them (dynamic
    /// routes with their params, segment pages); else `pages_dir` is
    /// scanned (see [`discover_pages`]).
    pub pages: Option<Vec<Page>>,
    /// Built-in tag markup and the document shell (see [`PageHooks`]).
    pub hooks: Option<Arc<dyn PageHooks>>,
    /// Build into a staging directory and swap it in for `out_dir` when
    /// everything is written (see [`crate::publish`]). When false the
    /// build writes into `out_dir` directly: the caller staged it.
    pub publish: bool,
    /// The path the site is served under: "" or "/docs" (no trailing
    /// slash). Every URL the build generates starts with it; files are
    /// written without it.
    pub base_path: String,
    /// The public directory, whose files `url()` references in
    /// stylesheets may name (they get the base path too).
    pub public_dir: Option<PathBuf>,
    /// Modules that are not read as they are (Markdown pages).
    pub module_source: Option<Arc<dyn crate::sources::ModuleSource>>,
    /// The build's server action modules (see [`crate::actions`]).
    pub actions: Option<Arc<crate::actions::ActionRegistry>>,
    /// Host modules (`krate/content`).
    pub hosts: Option<Arc<dyn crate::sources::HostProvider>>,
    /// The `fonts` config: `font-display` and the preloads of web fonts.
    pub fonts: crate::fonts::FontOptions,
    /// CSS every page that renders highlighted code (`class="chroma"`)
    /// links, before its own.
    pub code_css: Option<String>,
    /// `compat.mode`: how CSS signals style browsers without `:has()`.
    pub compat: krate_css::signals::StyleMode,
    /// `compat.userAgent` in hybrid mode: pages with CSS signals also get
    /// `index.modern.html` and `index.legacy.html` (Go's UA siblings).
    pub ua_documents: bool,
    /// The project's Tailwind state (also when Tailwind is off: the
    /// directive pass strips `@tailwind`).
    pub tailwind: Option<Arc<krate_css::TailwindProject>>,
    /// Directories outside the project stylesheets may `@import` from.
    pub css_import_roots: Vec<PathBuf>,
    /// Where imported files' URLs are recorded (for `<Image>`).
    pub asset_index: Option<crate::client::AssetIndex>,
    /// Earlier builds' pages, modules and bundles.
    pub cache: Option<Arc<dyn crate::cache::BuildCache>>,
    /// API routes (`/api/users/[id]` and their module) and the middleware
    /// module, bundled for the server's sidecar.
    pub server_routes: crate::server::ServerRoutes,
    /// Which server code runs in the server's own process.
    pub embedded: crate::embedded::Embedded,
    /// `serverExternalPackages`: packages that are not bundled.
    pub server_external_packages: Vec<String>,
    /// Serve the whole runtime, untrimmed, as its own ES modules at this
    /// URL instead of bundling it into each page (`/_krate/runtime-v1`).
    /// The dev server builds pages one at a time: each bundles only its
    /// own code, and the browser fetches the runtime once.
    pub runtime_url: Option<String>,
    /// Environment reads replaced at compile time (Go's
    /// `publicEnvDefines`); see [`crate::defines::public_env`].
    pub env_defines: crate::defines::Defines,
    /// The `process.env` of build-time JavaScript (generateStaticParams):
    /// the shell overlaid with the project's .env values, the shell winning.
    pub script_env: BTreeMap<String, String>,
    /// The `auth` config as JSON, which every server bundle hands to
    /// `@krate/auth` (Go's authBanner); None without one.
    pub auth_config: Option<String>,
    /// What metadata route files (opengraph-image, twitter-image)
    /// contribute to the metadata of the pages below them.
    pub meta_files: Option<Arc<crate::metadata::MetaFiles>>,
    /// Compiles `@krate/3d` custom shaders. With None the 3D scene passes
    /// do not run (the runtime Canvas renders every scene).
    pub scenes: Option<Arc<dyn crate::scene3d::ShaderCompiler>>,
    /// Dev builds only: mark component instances for the dev overlay's
    /// component inspector (`data-kd` and the component table, see
    /// krate_renderer::devmarks). Never set for a production build.
    pub dev_inspect: bool,
    /// Dev builds only: the project's JSX names its source in the page, for
    /// visual editors (see [`krate_frontend::jsxsrc`]). Never set for a
    /// production build or an app.
    pub source_locations: bool,
    /// Optional shared tier analyzer reused across dev page builds.
    pub tiers: Option<Arc<TierAnalyzer>>,
    /// Optional preloaded runtime manifest reused across dev page builds.
    pub manifest: Option<Arc<RuntimeManifest>>,
    /// What the builds of a dev session share. Its bundles and modules are
    /// kept there, not in `cache`.
    pub session: Option<Arc<crate::session::Session>>,
    /// A directory the caller moves the output to: files that are the same
    /// there already are not written again.
    pub published: Option<PathBuf>,
}

impl AppConfig {
    /// The publication rules for this project: the output may not hold
    /// the project or its pages.
    pub fn publish_options(&self) -> crate::publish::PublishOptions {
        let mut not_inside = vec![self.pages_dir.clone()];
        not_inside.extend(self.public_dir.iter().cloned());
        crate::publish::PublishOptions {
            protected: std::iter::once(self.root.clone())
                .chain(not_inside.iter().cloned())
                .collect(),
            not_inside,
            base_path: self.base_path.clone(),
            ..Default::default()
        }
    }

    /// The defaults for a project: src/pages, dist, the runtime from the
    /// project's node_modules (or `runtime_dist`).
    pub fn for_project(root: impl Into<PathBuf>, runtime_dist: impl Into<PathBuf>) -> Self {
        let root = krate_diag::paths::native(root);
        AppConfig {
            pages_dir: krate_diag::paths::native(root.join("src/pages")),
            out_dir: root.join("dist"),
            runtime_dist: krate_diag::paths::native(runtime_dist),
            root,
            minify: true,
            minify_server: false,
            spa: true,
            url_rules: false,
            react_islands: Vec::new(),
            server_bundles: true,
            static_host: false,
            native: false,
            direct: true,
            island_ssr: true,
            resolver: Resolver::new(),
            pages: None,
            env_defines: Default::default(),
            script_env: Default::default(),
            auth_config: None,
            meta_files: None,
            scenes: Some(Arc::new(crate::scene3d::matc::Matc::from_env())),
            dev_inspect: false,
            source_locations: false,
            tiers: None,
            manifest: None,
            session: None,
            published: None,
            hooks: None,
            publish: true,
            base_path: String::new(),
            public_dir: None,
            module_source: None,
            actions: None,
            hosts: None,
            fonts: Default::default(),
            code_css: None,
            compat: Default::default(),
            ua_documents: false,
            tailwind: None,
            css_import_roots: Vec::new(),
            asset_index: None,
            cache: None,
            server_routes: Default::default(),
            embedded: Default::default(),
            server_external_packages: Vec::new(),
            runtime_url: None,
        }
    }

    /// The project whose JSX names its source, with source locations.
    pub fn located_root(&self) -> Option<PathBuf> {
        self.source_locations.then(|| self.root.clone())
    }

    /// Whether a specifier names one of the host modules.
    pub fn is_host_specifier(&self, specifier: &str) -> bool {
        self.hosts
            .as_ref()
            .is_some_and(|h| h.specifiers().contains(&specifier))
    }

    /// `url` (root-relative) under the base path.
    pub fn url(&self, url: &str) -> String {
        format!("{}{url}", self.base_path)
    }
}

/// An `error.tsx` around a page: a boundary for what is thrown below it in
/// the browser (see `js/error-boundary.js`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ErrorBoundary {
    /// How many of the page's layouts are around it.
    pub layouts: usize,
    pub source: PathBuf,
}

/// A page of the app.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Page {
    /// The URL path ("/", "/about/").
    pub route: String,
    /// The name used for its bundles ("index", "about", "blog-post").
    pub slug: String,
    pub source: PathBuf,
    /// Layout modules, outermost first.
    pub layouts: Vec<PathBuf>,
    /// The error boundaries around it, outermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<ErrorBoundary>,
    /// The HTML file, relative to the output directory.
    pub html_file: String,
    /// The props the page component is rendered with, as a JSON object
    /// (`{"params":{"id":"abc"}}` for a dynamic route); None for `{}`.
    pub props: Option<String>,
    /// For the pages of a dynamic route (its listed param sets and its
    /// fallback template), its pattern (`/video/[id]`): the browser reads
    /// the params from the URL, so the pages share one hydration entry.
    pub pattern: Option<String>,
}

impl Page {
    /// The page of an `error.tsx`. The server renders it without `reset`
    /// and `retry`: in the browser they reload the page.
    pub(crate) fn is_error_page(&self) -> bool {
        Path::new(&self.html_file)
            .file_name()
            .is_some_and(|f| f == "500.html")
    }

    /// The attributes a page gets besides its props.
    pub(crate) fn handlers(&self) -> &'static str {
        if self.is_error_page() {
            " reset={() => location.reload()} retry={() => location.reload()}"
        } else {
            ""
        }
    }

    /// An error page (`404.html`, `docs/500.html`): it answers URLs that
    /// match no route, so no link is the current page on it.
    pub fn is_status_page(&self) -> bool {
        std::path::Path::new(&self.html_file)
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<u16>().ok())
            .is_some_and(|code| (400..600).contains(&code))
    }
}

/// What a build asks its caller for while rendering pages. Called from
/// the rayon workers that compile pages, so it must be `Send + Sync`.
pub trait PageHooks: Send + Sync + std::fmt::Debug {
    /// The markup of a built-in tag (`<Image>`, `<Icon>`): Ok(None) keeps
    /// the tag's own render, Err fails the page.
    fn builtin(
        &self,
        page: &Page,
        tag: &krate_ir::ir::Builtin<'_>,
    ) -> Result<Option<String>, Box<Diagnostic>>;

    /// Sanitized SVG for icons that can mount in the browser.
    fn client_icon(&self, _name: &str) -> Option<serde_json::Value> {
        None
    }

    /// An icon for the server bundle of `pages` (see the `server_icons`
    /// module): Ok(None) without icons, Err when it does not exist.
    fn server_icon(
        &self,
        _pages: &[&Page],
        _name: &str,
    ) -> Result<Option<crate::ServerIcon>, String> {
        Ok(None)
    }

    /// Take responsibility for a final, minified document in this generation.
    /// Returning false leaves the usual on-disk write in place.
    fn defer_html(&self, _page: &Page, _html: &str) -> bool {
        false
    }

    /// The HTML document of a page.
    fn document(&self, page: &Page, doc: &Document<'_>) -> String;

    /// The page's own HTML, before its layouts wrap it (plugins'
    /// AfterRender, and AfterMarkdownParse for Markdown pages): it may
    /// replace `html`, and returns head markup and stylesheets to add.
    fn rendered(&self, _page: &Page, _html: &mut String, _has_js: bool) -> RenderedEdit {
        RenderedEdit::default()
    }
}

/// What [`PageHooks::rendered`] adds to a page.
#[derive(Clone, Debug, Default)]
pub struct RenderedEdit {
    /// Markup added to the page's head content.
    pub head: String,
    /// Stylesheet paths relative to the output (no leading `/`).
    pub stylesheets: Vec<String>,
}

/// The parts of a page's document.
#[derive(Clone, Debug)]
pub struct Document<'d> {
    /// The rendered `<Head>` content of the page and its layouts: the
    /// page's first, then its layouts' from the innermost out.
    pub head: &'d str,
    /// The same by owner: `heads[0]` is the page's, `heads[1..]` its
    /// layouts', innermost first. Within one owner a later tag overrides
    /// an earlier one; across owners the page's wins.
    pub heads: &'d [String],
    /// The content of `<div id="root">`.
    pub body: &'d str,
    /// Stylesheet URLs.
    pub stylesheets: &'d [String],
    /// The web fonts the page preloads.
    pub fonts: &'d [crate::fonts::FontPreload],
    /// Module preload URLs of the head.
    pub preloads: &'d [String],
    /// The script tags at the end of the body.
    pub scripts: &'d str,
}

/// The link that preloads a module.
pub fn module_preload(url: &str) -> String {
    format!(
        "<link rel=\"modulepreload\" href=\"{}\">",
        krate_diag::escape::html_attr(url)
    )
}

/// The document a build writes without hooks: the head content, the
/// stylesheets and preloads, the root and the scripts.
pub fn default_document(doc: &Document<'_>) -> String {
    let mut head = String::new();
    if !doc.head.contains("<title") {
        head.push_str("<title>Krate App</title>\n");
    }
    if !doc.head.is_empty() {
        head.push_str(doc.head);
        head.push('\n');
    }
    for s in doc.stylesheets {
        head.push_str(&format!(
            "<link rel=\"stylesheet\" href=\"{s}\" data-krate-style>\n"
        ));
    }
    for f in doc.fonts {
        head.push_str(&f.link());
        head.push('\n');
    }
    for s in doc.preloads {
        head.push_str(&module_preload(s));
        head.push('\n');
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"UTF-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n{head}</head>\n<body>\n<div id=\"root\">{}</div>\n{}</body>\n</html>\n",
        doc.body, doc.scripts
    )
}

/// Finds the pages under `pages_dir`. Files starting with `_` (layouts)
/// and dynamic routes (`[slug]`, which need their params) are not pages
/// here; `skipped` lists the dynamic ones.
pub fn discover_pages(pages_dir: &Path) -> (Vec<Page>, Vec<PathBuf>) {
    let mut files = Vec::new();
    walk(pages_dir, &mut files);
    files.sort();
    let mut pages = Vec::new();
    let mut skipped = Vec::new();
    for f in files {
        let rel = f.strip_prefix(pages_dir).unwrap_or(&f);
        let rel_s = rel.to_string_lossy().replace('\\', "/");
        let Some(stem) = rel_s
            .strip_suffix(".tsx")
            .or_else(|| rel_s.strip_suffix(".jsx"))
        else {
            continue;
        };
        let name = stem.rsplit('/').next().unwrap_or(stem);
        if name.starts_with('_') || stem.contains(".server") || stem.contains(".runtime") {
            continue;
        }
        if stem.contains('[') {
            skipped.push(f.clone());
            continue;
        }
        let (route, html_file) = if stem == "index" {
            ("/".to_owned(), "index.html".to_owned())
        } else if stem == "404" {
            ("/404".to_owned(), "404.html".to_owned())
        } else if let Some(dir) = stem.strip_suffix("/index") {
            (format!("/{dir}/"), format!("{dir}/index.html"))
        } else {
            (format!("/{stem}/"), format!("{stem}/index.html"))
        };
        let slug = stem.replace('/', "-");
        // Layouts: _layout.tsx in the page's directory and its parents.
        let mut layouts = Vec::new();
        let mut dir = f.parent();
        while let Some(d) = dir {
            for ext in ["tsx", "jsx"] {
                let l = d.join(format!("_layout.{ext}"));
                if l.is_file() {
                    layouts.push(l);
                    break;
                }
            }
            if d == pages_dir {
                break;
            }
            dir = d.parent();
        }
        layouts.reverse();
        pages.push(Page {
            route,
            slug,
            source: f,
            layouts,
            errors: Vec::new(),
            html_file,
            props: None,
            pattern: None,
        });
    }
    (pages, skipped)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// An island used on a page.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct IslandUse {
    pub island: Island,
    pub react_key: Option<String>,
    /// The placeholder in the page's HTML.
    pub key: String,
    /// The call site in a dev build with source locations, or ""
    /// ([`krate_ir::ir::External::call`]).
    #[serde(default)]
    pub call: String,
    /// The captured bindings as a JavaScript object, when all are known at
    /// build time (the island can then be server-rendered).
    pub props: Option<String>,
    /// The island use whose slot this one is in, and the slot's id (see
    /// [`crate::island_slots`]): it renders under the context there.
    #[serde(default)]
    pub within: Option<(String, String)>,
    /// For an island of a server component, what its host carries for the
    /// browser (`data-krate-cap`): JSON with `\u` escapes for `<`, `>`,
    /// `&` and `'` (see [`crate::server_islands`]).
    pub cap: Option<String>,
    /// The id prefix of an island its server component's prerender
    /// rendered (with its slots), as that render wrote it ("" for none).
    #[serde(default)]
    pub id_prefix: Option<String>,
    /// The content of an unrendered host of such an island: the slots it
    /// waits with, as templates.
    #[serde(default)]
    pub waiting: Option<String>,
    /// Only an error page of the page renders it.
    #[serde(default)]
    pub on_error: bool,
}

/// A page after compilation, before bundling.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct CompiledPage {
    pub page: Page,
    /// The root's server HTML, with island placeholders.
    pub body: String,
    /// The `<Head>` content and hoisted metadata, rendered: the page's,
    /// then its layouts' from the innermost out.
    pub head: String,
    /// [`Self::head`] by owner: `heads[0]` is the page's, `heads[1..]` its
    /// layouts', innermost first.
    pub heads: Vec<String>,
    pub ids: Option<Vec<String>>,
    /// The icons the page's HTML has: the module of the tag, and the name.
    pub rendered_icons: BTreeSet<(String, String)>,
    /// Project modules the page reaches through Krate code.
    pub modules: Vec<String>,
    pub islands: Vec<IslandUse>,
    /// Pages rendered per request get a server bundle.
    pub request_time: bool,
    /// The page renders per request (SSR, ISR, streaming), so its document
    /// is a shell whose body the server fills in: the build-time render
    /// stays between `<!--krate:hole:page-->` markers as the fallback.
    pub per_request: bool,
    /// Runtime components the server renders per request into the page's
    /// shell (the page itself stays prerendered). Empty when the whole
    /// page renders per request.
    pub holes: Vec<krate_renderer::html::RuntimeHole>,
    /// The page streams because it renders runtime components.
    pub streaming: bool,
    /// An async page (server component): no hydration entry of its own.
    pub server_only: bool,
    /// See [`BuiltPage::dynamic`].
    #[serde(default)]
    pub dynamic: bool,
    /// For an async page, its islands (see [`crate::server_islands`]).
    pub server_islands: Option<crate::server_islands::AsyncIslands>,
    /// For each layout: it takes its children as its parameter
    /// (`function Layout(children)`).
    pub layout_children: Vec<bool>,
    /// For each layout: it gets a `params` prop
    /// ([`krate_ir::layout_takes_params`]).
    pub layout_params: Vec<bool>,
    pub diagnostics: Vec<Diagnostic>,
    /// The stylesheet of the CSS scopes whose parts are in other
    /// components, and whether they need the keyboard and ARIA enhancer.
    #[serde(default)]
    pub scope_css: String,
    #[serde(default)]
    pub scope_aria: bool,
    /// The rendered loading.tsx the router shows during a slow navigation.
    #[serde(default)]
    pub loading_html: String,
    /// Global stylesheets reached by the page and layouts, in import order.
    #[serde(default)]
    pub stylesheets: Vec<String>,
    /// Stylesheets plugins added to the page ([`PageHooks::rendered`]).
    #[serde(default)]
    pub plugin_styles: Vec<String>,
    /// Nothing on the page runs in the browser (no events, refs, effects,
    /// state-dependent content or islands): it ships no hydration code.
    #[serde(default)]
    pub client_static: bool,
    /// Every file the compilation read (sources, stylesheets, assets),
    /// sorted.
    #[serde(default)]
    pub inputs: Vec<String>,
    /// The modules the page keeps (see [`crate::reach`]): their CSS
    /// signal styles ship with the page. Empty in an older cache entry,
    /// which then uses `modules`.
    #[serde(default)]
    pub reached: Vec<String>,
    /// A module the page keeps has CSS signal styles.
    #[serde(default)]
    pub signal_styles: bool,
    /// The page's error boundaries, when it has code that can throw in the
    /// browser (see [`Page::errors`]).
    #[serde(default)]
    pub errors: Vec<ErrorBoundary>,
}

impl CompiledPage {
    /// The modules whose CSS signal styles ship with the page.
    pub(crate) fn kept_modules(&self) -> &[String] {
        if self.reached.is_empty() {
            &self.modules
        } else {
            &self.reached
        }
    }
}

/// How many pages are compiled before what they no longer need is
/// released. Sites smaller than this are one window.
const PAGE_WINDOW: usize = 1024;

fn has_errors(c: &CompiledPage) -> bool {
    c.diagnostics.iter().any(|d| d.severity == Severity::Error)
}

/// Whether nothing of the page's module is needed once its HTML is
/// rendered: it ships no hydration entry or island, and the server renders
/// nothing of it per request.
fn settles(c: &CompiledPage) -> bool {
    !ships_entry(c)
        && !c.server_only
        && !c.request_time
        && c.server_islands.is_none()
        && c.holes.is_empty()
        && !has_errors(c)
}

/// Drops what only bundling reads from a page that is in no bundle, adds
/// the modules it shares with other pages to `shared`, and returns its own
/// module's path.
fn settle(c: &mut CompiledPage, shared: &mut BTreeSet<String>) -> String {
    let own = c.page.source.to_string_lossy().into_owned();
    for m in &c.modules {
        if *m != own && !shared.contains(m) {
            shared.insert(m.clone());
        }
    }
    // The stylesheets of CSS signals are looked up by module.
    if !c.signal_styles {
        c.reached = Vec::new();
    } else if c.reached.is_empty() {
        c.reached = std::mem::take(&mut c.modules);
    }
    c.modules = Vec::new();
    c.ids = None;
    c.rendered_icons = BTreeSet::new();
    c.layout_children = Vec::new();
    c.layout_params = Vec::new();
    c.body.shrink_to_fit();
    own
}

/// The built app.
#[derive(Debug, Default)]
pub struct AppOutput {
    pub pages: Vec<BuiltPage>,
    pub client: BundleOutput,
    /// The island bundle (Preact and React islands), when a page has one.
    pub islands: Option<BundleOutput>,
    pub server_bundles: Vec<crate::server::ServerBundle>,
    /// The bundled API routes and middleware, relative to the output.
    pub server_routes: crate::server::BuiltServerRoutes,
    /// Real React islands left to the browser, with the reason.
    pub client_only_islands: Vec<crate::react_ssr::ClientOnlyIsland>,
    pub diagnostics: Vec<Diagnostic>,
    pub timings: Vec<(&'static str, Duration)>,
    /// Pages compiled in an earlier build and reused, and pages compiled.
    pub cache_hits: usize,
    pub cache_misses: usize,
}

/// A written page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltPage {
    pub route: String,
    pub html_file: String,
    /// The page's entry script and every script it loads up front.
    pub scripts: Vec<String>,
    /// Island entries it loads when its islands mount.
    pub island_scripts: Vec<String>,
    /// The island ids each island entry mounts (the dev route panel).
    pub island_ids: BTreeMap<String, Vec<String>>,
    pub stylesheets: Vec<String>,
    /// Islands by tier.
    pub islands: BTreeMap<Tier, usize>,
    /// The page streams because it renders runtime components.
    pub streaming: bool,
    /// A page whose source states no request-time mode but whose build-time
    /// render read a request API: it renders per request (Go's "uses X
    /// during prerender -> ssr").
    pub dynamic: bool,
    /// Every file the page's compilation read, sorted (its dependencies).
    pub inputs: Vec<String>,
}

#[cfg(test)]
#[test]
fn hydration_markers_are_stripped_and_other_comments_kept() {
    assert_eq!(
        strip_hydration_markers(
            "<main><!--k:s0;1--><h1>a</h1><!--/k:s0;1--><!--krate:plugin--><!--k:3:row-1-->b<!--/k:3:row-1--><!-- note --></main>"
        ),
        "<main><h1>a</h1><!--krate:plugin-->b<!-- note --></main>"
    );
}

/// Whether a module renders a `<Suspense>` element.
/// Whether a page renders `<Suspense>` (Go's usesSuspense). One inside the
/// children of a renderer component (`renderers`) is the renderer's own
/// boundary and does not count.
fn uses_suspense(program: &oxc_ast::ast::Program<'_>, renderers: &BTreeSet<String>) -> bool {
    use oxc_ast_visit::Visit;
    struct Find<'r>(bool, &'r BTreeSet<String>);
    impl<'a> Visit<'a> for Find<'_> {
        fn visit_jsx_element(&mut self, el: &oxc_ast::ast::JSXElement<'a>) {
            if self.1.contains(&el.opening_element.name.to_string()) {
                self.visit_jsx_opening_element(&el.opening_element);
                return;
            }
            oxc_ast_visit::walk::walk_jsx_element(self, el);
        }
        fn visit_jsx_opening_element(&mut self, el: &oxc_ast::ast::JSXOpeningElement<'a>) {
            if matches!(
                el.name.to_string().as_str(),
                "Suspense" | "suspense" | "React.Suspense"
            ) {
                self.0 = true;
            }
            oxc_ast_visit::walk::walk_jsx_opening_element(self, el);
        }
    }
    let mut f = Find(false, renderers);
    f.visit_program(program);
    f.0
}

/// The runtime module server action proxies import `__krateAction` from.
pub(crate) fn action_runtime(cfg: &AppConfig) -> String {
    cfg.runtime_dist
        .join("actions.js")
        .to_string_lossy()
        .into_owned()
}

/// Loads the project modules that run on the Krate runtime; packages and
/// island modules stay out (their components are left to the islands).
/// CSS modules load as their class maps, so `styles.card` folds.
pub(crate) struct KrateLoader<'t> {
    pub(crate) tiers: &'t TierAnalyzer,
    pub(crate) compiler: &'t ClientCompiler,
}

impl SourceLoader for KrateLoader<'_> {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        let path = self.tiers.resolve(importer, specifier)?;
        // The component library ships Krate source, including its barrel exports.
        let path = if in_node_modules(&path) {
            if !crate::client::is_krate_package_source(self.tiers, &path) {
                return None;
            }
            // Match the client resolver's module identity for scoped CSS.
            krate_diag::paths::canonicalize(path)
                .ok()?
                .to_string_lossy()
                .into_owned()
        } else {
            path
        };
        // JSON imports are data the page renders at build time.
        if path.ends_with(".module.css")
            || crate::client::is_asset(&path)
            || path.ends_with(".json")
        {
            return Some(path);
        }
        if !(krate_ir::modules::is_source_path(&path) || crate::sources::is_markdown(&path))
            || self.tiers.module_tier(&path) != Tier::Krate
        {
            return None;
        }
        Some(path)
    }

    fn load(&self, path: &str) -> Option<String> {
        if let Some(reg) = self.tiers.actions()
            && let Some(m) = reg.get(path)
        {
            return Some(reg.url_module(m));
        }
        if crate::client::is_asset(path) {
            // A refused asset is reported by the build (asset_errors).
            return self.compiler.asset_module(path).ok();
        }
        if path.ends_with(".css") {
            let sheet = self.compiler.stylesheet(path)?;
            return Some(crate::client::stylesheet_module(&sheet));
        }
        if path.ends_with(".json") {
            return json_module(&std::fs::read_to_string(path).ok()?);
        }
        self.compiler
            .read(path)
            .ok()
            .map(|source| self.compiler.prepare(path, source))
    }
}

/// The module of a JSON file: its value as the default export, and the keys
/// of an object by name. None when it is not well-formed JSON.
fn json_module(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let literal = serde_json::to_string(text).ok()?;
    let mut out = format!("const data = JSON.parse({literal});\nexport default data;\n");
    for (i, (key, _)) in value.as_object().into_iter().flatten().enumerate() {
        if key != "default" && oxc_syntax::identifier::is_identifier_name(key) {
            out.push_str(&format!(
                "const v{i} = data.{key};\nexport {{ v{i} as {key} }};\n"
            ));
        }
    }
    Some(out)
}

/// Builds the app: compiles, bundles and writes it to `cfg.out_dir`, as
/// one generation when `cfg.publish` is set: a failed build leaves the
/// previous output as it was.
pub fn build_app(cfg: &AppConfig, bundler: &dyn Bundler) -> Result<AppOutput, Vec<Diagnostic>> {
    if !cfg.publish {
        return build_into(cfg, bundler);
    }
    let generation = crate::publish::Generation::begin(&cfg.out_dir, &cfg.publish_options())?;
    let mut staged = cfg.clone();
    staged.out_dir = generation.dir().to_path_buf();
    let out = build_into(&staged, bundler)?;
    generation.publish()?;
    Ok(out)
}

/// [`build_app`] writing into `cfg.out_dir` as it goes.
fn build_into(cfg: &AppConfig, bundler: &dyn Bundler) -> Result<AppOutput, Vec<Diagnostic>> {
    let mut timings = Vec::new();
    let t0 = Instant::now();
    let discovered;
    let pages: &[Page] = match &cfg.pages {
        Some(p) => p,
        None => {
            discovered = discover_pages(&cfg.pages_dir).0;
            &discovered
        }
    };
    // Modules are looked up by the path the bundler reports.
    let native: Vec<Page>;
    let pages = if cfg!(windows) {
        let one = |p: &PathBuf| krate_diag::paths::native(p);
        native = pages
            .iter()
            .map(|p| Page {
                source: one(&p.source),
                layouts: p.layouts.iter().map(one).collect(),
                errors: p
                    .errors
                    .iter()
                    .map(|e| ErrorBoundary {
                        source: one(&e.source),
                        ..e.clone()
                    })
                    .collect(),
                ..p.clone()
            })
            .collect();
        &native
    } else {
        pages
    };
    if pages.is_empty() {
        return Err(vec![Diagnostic::error(format!(
            "no pages in {}",
            cfg.pages_dir.display()
        ))]);
    }
    let manifest = match &cfg.manifest {
        Some(m) => m.clone(),
        None => {
            let manifest_text = std::fs::read_to_string(
                cfg.runtime_dist.join("krate-features.json"),
            )
            .map_err(|e| {
                vec![
                    Diagnostic::error(format!(
                        "the runtime is not built ({}: {e})",
                        cfg.runtime_dist.display()
                    ))
                    .with_hint(
                        "build @krate/runtime (pnpm build) or point runtime_dist at its dist",
                    ),
                ]
            })?;
            let manifest =
                RuntimeManifest::parse(&manifest_text).map_err(|e| vec![Diagnostic::error(e)])?;
            let manifest = match std::fs::read_to_string(cfg.runtime_dist.join("index.js")) {
                Ok(index) => manifest.with_index(&index),
                Err(_) => manifest,
            };
            Arc::new(manifest)
        }
    };

    let tiers = match &cfg.tiers {
        Some(t) => t.clone(),
        None => Arc::new(
            TierAnalyzer::new(cfg.resolver.clone(), cfg.react_islands.clone())
                .with_sources(cfg.module_source.clone())
                .with_actions(cfg.actions.clone(), action_runtime(cfg))
                .with_root(&cfg.root)
                .with_source_locations(cfg.located_root())
                .with_source_memo(),
        ),
    };
    // Pages and layouts run on the Krate runtime whatever they import.
    let entries: BTreeSet<String> = pages
        .iter()
        .flat_map(|p| {
            let errors = p.errors.iter().map(|e| &e.source);
            p.layouts
                .iter()
                .chain(std::iter::once(&p.source))
                .chain(errors)
        })
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let asset_roots = || crate::client::AssetRoots::for_project(&cfg.root);
    let compiler = Arc::new(
        ClientCompiler::new(tiers.clone(), entries, Some(manifest.clone()))
            .with_root(&cfg.root)
            .with_asset_roots(match &cfg.session {
                Some(session) => session.asset_roots(asset_roots),
                None => asset_roots(),
            })
            .with_base_path(&cfg.base_path)
            .with_cache(cfg.cache.clone())
            .with_session(cfg.session.clone())
            .with_host_globals(cfg.hosts.as_ref().map_or(&[][..], |h| h.globals()))
            .with_defines(cfg.env_defines.clone())
            .with_compat(cfg.compat)
            .with_css(cfg.tailwind.clone(), &cfg.css_import_roots)
            .with_asset_index(cfg.asset_index.clone())
            .with_scenes(cfg.scenes.clone()),
    );
    // A mapped collection spends steps on the callback, field access and
    // JSX for every row. Keep ordinary projects at the default and cap
    // the allowance independently of the number of collection reads.
    let rows = cfg.hosts.as_ref().map_or(0, |h| h.largest_collection());
    let mut limits = krate_eval::EvalLimits::default();
    limits.max_steps = limits.max_steps.max(32 * rows.min(250_000) as u64);
    let ctx = IrContext {
        eval: krate_eval::EvalContext::new(krate_eval::BuildClock::from_env(), limits),
        root: cfg.root.clone(),
        ..Default::default()
    };

    // Pages, in parallel; results in route order. Each Rayon worker keeps a
    // bounded per-worker `ModuleCache` + `Allocator` (capped at 24 MiB) so
    // shared layouts and imported modules are parsed and analyzed once per
    // worker instead of once per page, and every worker drops its arena
    // immediately when page compilation finishes (before Rolldown bundling).
    //
    // The pages go in windows. After each one, a page that ships no client
    // or server code keeps only what its document needs, and the compiler
    // forgets its module (see `settle`): what stays in memory for a page
    // is its HTML, not the analysis that produced it.
    const MAX_WORKER_ARENA_BYTES: usize = 24 * 1024 * 1024;
    // A dev session shares its analyzer and builds the same pages again.
    let release = cfg.tiers.is_none();
    let loading = LoadingModules::new(&cfg.pages_dir);
    let mut compiled: Vec<CompiledPage> = Vec::with_capacity(pages.len());
    let mut cache_hits = 0;
    // Modules the bundles may load, beyond those of the pages in `compiled`.
    let mut shared_modules: BTreeSet<String> = BTreeSet::new();
    let mut settled: BTreeSet<String> = BTreeSet::new();
    let mut t_meta_elapsed = Duration::ZERO;
    let doing = krate_diag::progress::phase("pages", Some(pages.len()));
    for window in pages.chunks(PAGE_WINDOW) {
        let meta_flags = std::sync::Mutex::new(BTreeMap::new());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<std::sync::Mutex<Option<(CompiledPage, bool)>>> = (0..window.len())
            .map(|_| std::sync::Mutex::new(None))
            .collect();
        let work = || {
            let mut alloc = Allocator::default();
            loop {
                let mut done = false;
                {
                    let mut cache = krate_ir::modules::ModuleCache::new();
                    loop {
                        let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(p) = window.get(idx) else {
                            done = true;
                            break;
                        };
                        let _item = doing.item(&p.route);
                        let item = if let Some(hit) = cfg.cache.as_ref().and_then(|c| c.page(p)) {
                            (hit, true)
                        } else {
                            let c = compile_page_in(
                                &alloc,
                                Some(&mut cache),
                                p,
                                &ctx,
                                &tiers,
                                &compiler,
                                cfg,
                                loading.of(&p.source).as_deref(),
                                &meta_flags,
                            );
                            (c, false)
                        };
                        *slots[idx].lock().expect("page result slot") = Some(item);
                        if alloc.capacity() > MAX_WORKER_ARENA_BYTES {
                            break;
                        }
                    }
                }
                if done {
                    break;
                }
                // Drop the overgrown arena so slabs return to the allocator
                // instead of staying pinned at the high-water mark.
                alloc = Allocator::default();
            }
        };
        // One page takes one worker. The others would only be woken to find
        // nothing, and waited for, which takes long on a busy machine.
        if window.len() == 1 {
            work();
        } else {
            rayon::broadcast(|_| work());
        }
        let (mut part, hit_flags): (Vec<CompiledPage>, Vec<bool>) = slots
            .into_iter()
            .map(|slot| {
                slot.into_inner()
                    .expect("page result slot")
                    .expect("every page compiled")
            })
            .unzip();
        let t_meta = Instant::now();
        let meta_flags = meta_flags.into_inner().expect("metadata flags");
        crate::metadata::apply_all(&mut part, &hit_flags, &meta_flags, cfg, &tiers, &compiler);
        t_meta_elapsed += t_meta.elapsed();
        for (c, _) in part.iter_mut().zip(&hit_flags).filter(|(_, hit)| !**hit) {
            c.signal_styles = compiler.has_signal_styles(c.kept_modules());
        }
        if let Some(bc) = &cfg.cache {
            part.par_iter()
                .zip(&hit_flags)
                .filter(|(c, hit)| !**hit && !has_errors(c))
                .for_each(|(c, _)| {
                    bc.store_page(&c.page, c, &c.inputs.iter().cloned().collect());
                });
        }
        cache_hits += hit_flags.iter().filter(|hit| **hit).count();
        // Modules a cached page did not compile. A page that will settle
        // needs its own only for its CSS signal styles.
        let mut hit_modules: BTreeSet<&str> = BTreeSet::new();
        let mut hit_krate_islands: BTreeMap<String, &str> = BTreeMap::new();
        for (c, _) in part.iter().zip(&hit_flags).filter(|(_, hit)| **hit) {
            let own = (release && settles(c) && !c.signal_styles)
                .then(|| c.page.source.to_string_lossy());
            hit_modules.extend(
                c.modules
                    .iter()
                    .map(String::as_str)
                    .filter(|m| own.as_deref() != Some(m)),
            );
            if let Some(server) = &c.server_islands {
                for island in &server.islands {
                    if island.tier == Tier::Krate {
                        hit_krate_islands
                            .entry(crate::server_islands::island_module_path(island))
                            .or_insert(&island.source);
                    }
                }
            }
        }
        let mods: Vec<&str> = hit_modules.into_iter().collect();
        mods.par_iter().for_each(|m| {
            if let Ok(src) = compiler.read(m) {
                compiler.compile(m, &src);
            }
        });
        let islands: Vec<(String, &str)> = hit_krate_islands.into_iter().collect();
        islands.par_iter().for_each(|(path, src)| {
            compiler.compile(path, src);
        });
        if release {
            let mut done: BTreeSet<String> = BTreeSet::new();
            for c in part.iter_mut().filter(|c| settles(c)) {
                done.insert(settle(c, &mut shared_modules));
            }
            compiler.release(done.iter().map(String::as_str));
            settled.extend(done);
        }
        compiled.extend(part);
    }
    drop(doing);
    let doing = krate_diag::progress::phase("shared modules", None);
    // A settled page's module that another page imports is part of that
    // page's code: compile it again if it was released before or after.
    shared_modules.extend(compiled.iter().flat_map(|c| &c.modules).cloned());
    settled.retain(|m| shared_modules.contains(m));
    settled.par_iter().for_each(|m| {
        compiler.compile_path(m);
    });
    drop(settled);
    let t_pages_done = t0.elapsed();
    // Precompile transitive imports once across all unique page modules
    // rather than repeating the walk per page.
    let t_pre = Instant::now();
    if !shared_modules.is_empty() {
        let all_modules: Vec<String> = shared_modules.into_iter().collect();
        precompile_imports(&all_modules, &tiers, &compiler);
    }
    let t_pre_elapsed = t_pre.elapsed();
    let cache_misses = compiled.len() - cache_hits;
    // Async pages rendered at build time, with their islands' props.
    let t_prerender = Instant::now();
    drop(doing);
    let doing = compiled
        .iter()
        .any(|c| c.server_islands.is_some())
        .then(|| krate_diag::progress::phase("async pages", None));
    let krate_islands =
        crate::server_islands::prerender(cfg, &mut compiled, bundler, &tiers, &compiler, &ctx);
    let t_prerender_elapsed = t_prerender.elapsed();
    drop(doing);
    if std::env::var("KRATE_PROFILE_COMPILE").is_ok_and(|v| !v.is_empty()) {
        krate_diag::errln!(
            "  [compile breakdown] pages={t_pages_done:.1?} meta_batch={t_meta_elapsed:.1?} precompile={t_pre_elapsed:.1?} prerender={t_prerender_elapsed:.1?}"
        );
    }
    timings.push(("compile", t0.elapsed()));
    // An asset that may not be published fails the build.
    let refused = compiler.asset_errors();
    if !refused.is_empty() {
        return Err(refused);
    }

    // A page with errors is reported and left out; the others build.
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut reported: std::collections::HashSet<&Diagnostic> = Default::default();
    for d in compiled.iter().flat_map(|c| &c.diagnostics) {
        if reported.insert(d) {
            diagnostics.push(d.clone());
        }
    }
    drop(reported);
    compiled.retain(|c| !has_errors(c));
    let compiled = compiled;
    if compiled.is_empty() {
        return Err(diagnostics);
    }

    // Server bundles and API/middleware routes only depend on `compiled`,
    // `compiler`, and `tiers`; run them in parallel with the browser
    // islands, client bundle, Tailwind sheet, and HTML writes.
    let (built, client, island_out, client_only_islands, server_bundles, server_routes) =
        std::thread::scope(|scope| {
            let t_srv = Instant::now();
            // A page without server code needs no threads, which would only
            // be started and waited for.
            let per_request = compiled.iter().any(|c| c.request_time);
            let srv_bundles_handle = Side::start(scope, cfg.server_bundles && per_request, || {
                if cfg.server_bundles {
                    let _doing = krate_diag::progress::phase("server code", None);
                    crate::server::build_server_bundles(cfg, &compiled, &compiler, bundler, &tiers)
                } else {
                    Ok(Default::default())
                }
            });
            let routes = &cfg.server_routes;
            let has_routes =
                cfg.actions.is_some() || !routes.api.is_empty() || routes.middleware.is_some();
            let srv_routes_handle = Side::start(scope, has_routes, || {
                let _doing = (!cfg.server_routes.api.is_empty())
                    .then(|| krate_diag::progress::phase("API routes", None));
                crate::server::build_server_routes(cfg, &compiler, bundler, &tiers)
            });

            // Island bundle: both tiers in one, so modules without React are
            // shared by both kinds of island.
            let t1 = Instant::now();
            let users: Vec<&CompiledPage> = compiled
                .iter()
                .filter(|c| c.islands.iter().any(|u| u.island.tier != Tier::Krate))
                .collect();
            let island_out = if users.is_empty() {
                None
            } else {
                let _doing = krate_diag::progress::phase("island bundle", None);
                let mut req = island_request(cfg, &users, &compiler, &tiers);
                req.resolve_hook = Some(Arc::new(AliasHook::new(tiers.clone())));
                let out = bundle_cached(cfg, "islands", &req, bundler, &compiler)?;
                // react-reconciler outside the React context: a package pulled it
                // into a Preact island.
                if let Some(m) = out.files.iter().flat_map(|f| f.modules.iter()).find(|m| {
                    m.replace('\\', "/")
                        .contains("/node_modules/react-reconciler/")
                        && !m.contains("?krate-ctx=react")
                        && tiers.reaches_react(m)
                }) {
                    return Err(vec![
                Diagnostic::error(format!(
                    "a Preact island pulls in react-reconciler ({m}), which needs real React"
                ))
                .with_code("KR8009")
                .with_hint(
                    "list the package that uses it in krate.config.ts: react: { islands: [\"package-name\"] }",
                ),
            ]);
                }
                diagnostics.extend(out.warnings.iter().cloned());
                Some(out)
            };
            // Server-rendered islands: the Preact and the real React render run
            // side by side (their keys are distinct).
            let mut client_only_islands = Vec::new();
            let ssr = if cfg.island_ssr {
                let _doing = (!users.is_empty())
                    .then(|| krate_diag::progress::phase("island rendering", None));
                let any_react = users
                    .iter()
                    .any(|c| c.islands.iter().any(|u| u.island.tier == Tier::React));
                let (preact, react) = std::thread::scope(|s| {
                    let react = Side::start(s, any_react, || {
                        crate::react_ssr::render_react_islands(
                            cfg, &compiled, bundler, &tiers, &compiler,
                        )
                    });
                    let preact =
                        crate::ssr::render_islands(cfg, &compiled, bundler, &tiers, &compiler);
                    (
                        preact,
                        react.join().expect("the React island render panicked"),
                    )
                });
                let mut html = match preact {
                    Ok(r) => {
                        diagnostics.extend(r.warnings);
                        r.html
                    }
                    Err(w) => {
                        diagnostics.extend(w);
                        BTreeMap::new()
                    }
                };
                html.extend(react.html.html);
                diagnostics.extend(react.html.warnings);
                client_only_islands = react.client_only;
                html
            } else {
                BTreeMap::new()
            };
            let mut ssr = ssr;
            ssr.extend(krate_islands);
            timings.push(("islands", t1.elapsed()));

            // The Krate client bundle.
            let t2 = Instant::now();
            let doing = krate_diag::progress::phase("client bundle", None);
            let any_islands = compiled.iter().any(|c| !c.islands.is_empty());
            let compiled_modules = compiler.compiled();
            // The island entry of an async page also gives a Krate island in a
            // Preact island's slot that island's context (provide, createSignal).
            let server_islands = compiled.iter().any(|c| c.server_islands.is_some());
            let mut always = vec!["hydrateRoot", "el", "krateHydrateIds", "fixed"];
            if server_islands {
                always.extend(["provide", "createSignal"]);
            }
            let mut usage = runtime_usage(
                compiled_modules.values().map(|m| &m.client),
                &always,
                any_islands,
            );
            // The dev server builds pages one at a time: numbers would repeat
            // across them, so it keeps the long names.
            let names = Arc::new(if cfg.runtime_url.is_some() {
                crate::scope_names::ScopeNames::default()
            } else {
                scope_names(&compiled, &compiler)
            });
            let icons = Arc::new(match &cfg.hooks {
                Some(hooks) => crate::client_icons::ClientIcons::collect(
                    &compiled,
                    &compiled_modules,
                    &tiers,
                    &compiler,
                    hooks.as_ref(),
                ),
                None => Default::default(),
            });
            let (mut prelude, prelude_names) =
                krate_renderer::runtime::trimmed_prelude(&usage.names);
            if let Some(table) = &icons.table {
                prelude = krate_renderer::client::with_icon_table(&prelude, table);
            }
            usage.names.extend(prelude_names);
            // A served runtime is whole: every page imports the same modules. The
            // page's own helpers above stay trimmed.
            if cfg.runtime_url.is_some() {
                usage.names.extend(manifest.esm.values().flatten().cloned());
            }
            let spa = cfg.spa
                && crate::compact::navigates(
                    cfg,
                    &compiled,
                    &usage,
                    &manifest,
                    any_islands || server_islands,
                );
            if spa {
                usage.names.insert("disposeNode".into());
            }
            // Runtime exports a package reads from the global object (an engine
            // bundled like an npm dependency uses the page's runtime that way).
            let mut globals: BTreeSet<String> = compiled_modules
                .values()
                .flat_map(|m| &m.client.globals)
                .filter(|n| manifest.module_of(n).is_some())
                .cloned()
                .collect();
            // Renderer children (`sceneChildren`) render the page's components
            // with the renderer's `h`: the facade's `h` defers to it.
            if compiled_modules
                .values()
                .any(|m| m.client.client.contains("sceneChildren"))
            {
                globals.insert("h".into());
            }
            usage.names.extend(globals.iter().cloned());
            compiler.seal_facade(usage.names.clone());
            // A package that swaps `globalThis.h` (a renderer evaluating its scene
            // children) gets the elements compiled code creates meanwhile: the
            // facade's `h` defers to it (see global_runtime).
            let swaps_h = globals.contains("h");
            let mut facade_usage = usage.clone();
            if swaps_h {
                facade_usage.names.remove("h");
            }
            // An older runtime release lacks helpers this compiler's client code
            // calls: those come from the compatibility module (built on what the
            // release exports); anything else missing fails the build.
            let compat_module = crate::runtime_compat::module(&manifest, &cfg.runtime_dist);
            let facade = match runtime_facade(&facade_usage, &manifest, &cfg.runtime_dist) {
                Ok(f) => f,
                Err(missing) => {
                    let (shimmed, rest): (Vec<String>, Vec<String>) =
                        missing.into_iter().partition(|n| {
                            crate::runtime_compat::provides(n) && compat_module.is_some()
                        });
                    if !rest.is_empty() {
                        return Err(vec![
                    Diagnostic::error(format!(
                        "the runtime at {} is older than this compiler: it does not export {}",
                        cfg.runtime_dist.display(),
                        rest.join(", ")
                    ))
                    .with_hint(
                        "install the @krate/runtime release that matches this compiler, or set KRATE_RUNTIME_DIST to a matching runtime's dist directory",
                    ),
                ]);
                    }
                    let mut usage = facade_usage.clone();
                    usage.names.retain(|n| !shimmed.contains(n));
                    let mut f =
                        runtime_facade(&usage, &manifest, &cfg.runtime_dist).map_err(|m| {
                            vec![Diagnostic::error(format!(
                                "runtime exports missing: {}",
                                m.join(", ")
                            ))]
                        })?;
                    f.push_str(&format!(
                        "export {{ {} }} from {:?};\n",
                        shimmed.join(", "),
                        crate::runtime_compat::SPECIFIER
                    ));
                    f
                }
            };
            let facade = facade + &global_runtime(&globals, &manifest, &cfg.runtime_dist);
            let mut req = BundleRequest::new(Platform::Browser, &cfg.root);
            req.minify = cfg.minify;
            crate::actions::add_proxies(&mut req, cfg);
            let mut dedup =
                lazy_dedup::optimize_client_modules(&compiled, &compiled_modules, &names, &icons);
            for code in dedup.overrides.values_mut() {
                if let Some(less) = krate_renderer::client::compact::without_unused(code) {
                    *code = less;
                }
            }
            // The dev server serves the modules of its pages one by one.
            let settled = if cfg.runtime_url.is_some() || cfg.native {
                BTreeMap::new()
            } else {
                crate::compact::settled(&compiled, &compiled_modules, &tiers)
            };
            let sources = crate::compact::DirectSources {
                modules: &compiled_modules,
                overrides: &dedup.overrides,
                settled: &settled,
                tiers: &tiers,
                manifest: &manifest,
                dist: &cfg.runtime_dist,
                proxies: req.virtual_modules.clone(),
                hosts: cfg.hosts.as_ref().map_or(&[], |h| h.specifiers()),
            };
            let shares = crate::compact::shares(&compiled, &sources);
            let direct = crate::compact::direct_pages(cfg, &compiled, &sources, &shares, spa);
            let mut entry_sources: BTreeMap<String, String> = BTreeMap::new();
            for c in compiled.iter().filter(|c| ships_entry(c)) {
                let island_entries: BTreeMap<Tier, String> = [Tier::Preact, Tier::React]
                    .into_iter()
                    .filter_map(|t| {
                        let f = island_out.as_ref()?.entry(&format!(
                            "islands-{}-{}",
                            t.as_str(),
                            c.page.slug
                        ))?;
                        Some((t, cfg.url(&format!("/{}", f.path))))
                    })
                    .collect();
                let source = if c.server_only {
                    crate::server_islands::client_entry(c, &island_entries, spa)
                } else {
                    hydration_entry(c, &island_entries, spa, &cfg.base_path)
                };
                entry_sources.insert(c.page.slug.clone(), source);
            }
            req.virtual_modules
                .insert(krate_renderer::client::RUNTIME_SPECIFIER.into(), facade);
            // Only the island entries of async pages read the context registry
            // (its Provider `value` prop would otherwise keep the form runtime).
            if server_islands {
                req.virtual_modules.insert(
                    crate::context_keys::SPECIFIER.into(),
                    crate::context_keys::SOURCE.into(),
                );
            }
            req.virtual_modules
                .insert(krate_renderer::client::CLIENT_SPECIFIER.into(), prelude);
            if let Some(compat) = &compat_module {
                req.virtual_modules
                    .insert(crate::runtime_compat::SPECIFIER.into(), compat.clone());
            }
            req.virtual_modules
                .insert("krate:islands".into(), ISLANDS_JS.into());
            req.virtual_modules.insert(
                "krate:table-hosts".into(),
                include_str!("js/table-hosts.js").into(),
            );
            if compiled.iter().any(|c| !c.errors.is_empty()) {
                req.virtual_modules.insert(
                    ERROR_BOUNDARY.into(),
                    error_boundary_module(&manifest, &cfg.runtime_dist),
                );
            }
            for (id, code) in &dedup.shared_modules {
                req.virtual_modules.insert(id.clone(), code.clone());
            }
            req.virtual_modules.extend(
                direct.virtual_modules(|code| icons.apply(&names.apply(code)).into_owned()),
            );
            for (id, html) in compiled_modules.values().flat_map(|m| &m.client.lazy_html) {
                if !dedup.used_lazy_html.contains(id) {
                    continue;
                }
                req.virtual_modules.insert(
                    id.clone(),
                    krate_renderer::client::lazy_html_module(&names.apply(html)),
                );
            }
            req.self_resolve = runtime_self_resolve(&cfg.runtime_dist);
            if let Some(url) = &cfg.runtime_url {
                req.served = vec![(cfg.runtime_dist.clone(), url.clone())];
            }
            req.alias = krate_compat_alias();
            req.define = client_defines(cfg);
            // Host modules the client code imports: each importer gets one built
            // for what it and the modules it reaches read, so a page's chunks do
            // not change when content only other pages read changes. Equal
            // modules are one (their id is their content's hash).
            let mut host_ids: BTreeMap<(String, String), String> = BTreeMap::new();
            if let Some(hosts) = &cfg.hosts {
                for (path, m) in &compiled_modules {
                    for spec in hosts.specifiers() {
                        let quoted = [format!("\"{spec}\""), format!("'{spec}'")];
                        if !quoted.iter().any(|q| m.client.code.contains(q.as_str())) {
                            continue;
                        }
                        let mut seen = BTreeSet::from([path.clone()]);
                        let mut queue = vec![path.clone()];
                        while let Some(p) = queue.pop() {
                            for t in tiers.import_targets(&p) {
                                if compiled_modules.contains_key(&t) && seen.insert(t.clone()) {
                                    queue.push(t);
                                }
                            }
                        }
                        let names = client_names(
                            seen.iter()
                                .filter_map(|p| compiled_modules.get(p))
                                .map(|m| m.client.code.as_str()),
                        );
                        if let Some(code) = hosts.client_module(spec, &names) {
                            let id = format!("krate:host-{}.js", content_hash(code.as_bytes()));
                            req.virtual_modules.insert(id.clone(), code);
                            host_ids.insert((path.clone(), (*spec).to_owned()), id);
                        }
                    }
                }
            }
            req.resolve_hook = Some(Arc::new(AliasHook::with_hosts(tiers.clone(), host_ids)));
            for a in compiled.iter().filter_map(|c| c.server_islands.as_ref()) {
                for (id, code) in &a.krate_modules {
                    req.virtual_modules.insert(
                        crate::server_islands::krate_module_id(id),
                        icons.apply(&names.apply(code)).into_owned(),
                    );
                }
            }
            if spa && !entry_sources.is_empty() {
                // The boot module mounts the page; it imports the router lazily.
                req.virtual_modules
                    .insert("krate:boot".into(), include_str!("js/boot.js").into());
                req.virtual_modules
                    .insert("krate:router".into(), include_str!("js/router.js").into());
                req.entries.push(EntryPoint {
                    name: "krate-boot".into(),
                    module: "krate:boot".into(),
                });
            }
            let finish = |code: &str| icons.apply(&names.apply(code)).into_owned();
            // What the bundle shows of packages, for the next try.
            let mut not = BTreeSet::new();
            let mut used = BTreeSet::new();
            let (mut client, entry_of) = loop {
                let compact = crate::compact::compact_pages(
                    cfg,
                    &compiled,
                    &sources,
                    &shares,
                    spa,
                    &direct,
                    &entry_sources,
                    &not,
                    &used,
                );
                let mut req = req.clone();
                let mut settled = settled.clone();
                let mut overrides = dedup.overrides.clone();
                let neutral = crate::compact::neutral(&direct, &compact);
                for path in &neutral {
                    if let Ok(Some(code)) =
                        krate_renderer::client::direct::Sources::code(&sources, path)
                    {
                        let code = krate_renderer::client::share::with_state(code);
                        overrides.remove(path);
                        settled.insert(path.clone(), code);
                    }
                }
                let full = crate::compact::full(&compiled, &direct, &compact, &shares);
                if cfg.runtime_url.is_none() && !cfg.native {
                    for path in full.iter().filter(|p| !neutral.contains(*p)) {
                        let code = overrides
                            .get_mut(path)
                            .or_else(|| settled.get_mut(path))
                            .map(|c| (c.clone(), Some(c)))
                            .or_else(|| {
                                Some((compiled_modules.get(path)?.client.code.clone(), None))
                            });
                        if let Some((code, to)) = code
                            && let Some(code) = krate_renderer::client::compact::with_fixed(&code)
                        {
                            match to {
                                Some(to) => *to = code,
                                None => drop(settled.insert(path.clone(), code)),
                            }
                        }
                    }
                }
                if !neutral.is_empty() {
                    req.virtual_modules
                        .extend(crate::compact::state_modules(cfg));
                }
                req.virtual_modules.extend(compact.virtual_modules(finish));
                let settled = Arc::new(settled);
                let inner_transform = KrateTransform {
                    compiler: compiler.clone(),
                    names: names.clone(),
                    icons: icons.clone(),
                    settled: settled.clone(),
                };
                req.transform = if overrides.is_empty() {
                    Some(Arc::new(inner_transform))
                } else {
                    Some(Arc::new(lazy_dedup::DedupTransform {
                        inner: inner_transform,
                        overrides,
                    }))
                };
                req.transform_key = format!("{} {}", names.key(), icons.key());
                for (path, code) in settled.iter() {
                    let hash = content_hash(code.as_bytes());
                    req.transform_key.push_str(&format!(" {path} {hash}"));
                }
                crate::client::locate_sources(&mut req, &tiers);
                // Pages whose entries are the same module (the pages of one
                // dynamic route read their params from the URL) share one
                // entry chunk, so a route with thousands of param sets costs
                // one entry.
                let mut entry_of: BTreeMap<String, String> = BTreeMap::new();
                let mut by_source: BTreeMap<String, String> = BTreeMap::new();
                let mut entries = Vec::new();
                for c in compiled.iter().filter(|c| ships_entry(c)) {
                    let slug = &c.page.slug;
                    let source = crate::compact::entry(
                        c,
                        &entry_sources[slug],
                        &direct,
                        &compact,
                        &shares,
                        &icons,
                        &mut req.virtual_modules,
                    );
                    if let Some(name) = by_source.get(&source) {
                        entry_of.insert(slug.clone(), name.clone());
                        continue;
                    }
                    let id = format!("krate:entry/{slug}");
                    by_source.insert(source.clone(), slug.clone());
                    entry_of.insert(slug.clone(), slug.clone());
                    req.virtual_modules.insert(id.clone(), source);
                    entries.push(EntryPoint {
                        name: slug.clone(),
                        module: id,
                    });
                }
                req.entries.splice(0..0, entries);
                let out = if req.entries.is_empty() {
                    Ok(BundleOutput::default())
                } else if cfg.runtime_url.is_some() {
                    bundle_cached(cfg, "client", &req, bundler, &compiler)
                } else {
                    bundle_lean(cfg, &req, bundler, &compiler, &facade_usage, &full)
                };
                match out {
                    // One that fails to bundle fails again, with its errors.
                    Err(e) if !compact.is_empty() => {
                        if std::env::var_os("KRATE_DIRECT_REPORT").is_some() {
                            eprintln!("the compact runtime fails to bundle: {e:?}");
                        }
                        not.extend(compiled.iter().map(|c| c.page.slug.clone()));
                    }
                    Err(e) => return Err(e),
                    Ok(out) => {
                        let (more, features) =
                            crate::compact::surprises(cfg, &out, &compiler, &compact);
                        if more.is_empty() && features.is_empty() {
                            break (out, entry_of);
                        }
                        not.extend(more);
                        used.extend(features);
                    }
                }
            };
            crate::compact::name_sources(&mut client);
            diagnostics.extend(client.warnings.iter().cloned());
            timings.push(("client", t2.elapsed()));
            // The environment reads in the code the browser gets (KR8310).
            for (module, names) in std::iter::once(&client)
                .chain(island_out.as_ref())
                .flat_map(|out| &out.env_reads)
            {
                let Ok(written) = tiers.read_module(module) else {
                    continue;
                };
                let defines = &cfg.env_defines;
                for d in crate::defines::unexposed_env_reads(module, &written, defines, names) {
                    if !diagnostics.contains(&d) {
                        diagnostics.push(d);
                    }
                }
            }
            drop(doing);
            let doing = krate_diag::progress::phase("styles", None);

            // Every stylesheet the bundles import, processed before the shared
            // Tailwind sheet is generated: their directives configure it.
            for out in std::iter::once(&client).chain(island_out.as_ref()) {
                for f in &out.files {
                    for m in f.modules.iter().filter(|m| m.ends_with(".css")) {
                        compiler.stylesheet(m);
                    }
                }
            }
            for c in &compiled {
                for s in &c.stylesheets {
                    compiler.stylesheet(s);
                }
            }
            let style_errors = compiler.style_errors();
            if !style_errors.is_empty() {
                return Err(style_errors);
            }
            for w in compiler.style_warnings() {
                if !diagnostics.contains(&w) {
                    diagnostics.push(w);
                }
            }
            // A custom shader that does not compile fails the build; the scene
            // fallbacks are warnings.
            let scene = compiler.scene_diagnostics();
            if scene.iter().any(|d| d.severity == Severity::Error) {
                return Err(scene
                    .into_iter()
                    .filter(|d| d.severity == Severity::Error)
                    .collect());
            }
            for w in scene {
                if !diagnostics.contains(&w) {
                    diagnostics.push(w);
                }
            }
            let t_tw = Instant::now();
            let global_css = match &cfg.tailwind {
                Some(tw) => {
                    let mut sources: Vec<String> = compiler.compiled().into_keys().collect();
                    sources.extend(
                        compiled
                            .iter()
                            .flat_map(|c| {
                                c.page.layouts.iter().chain(std::iter::once(&c.page.source))
                            })
                            .map(|p| p.to_string_lossy().into_owned()),
                    );
                    for out in std::iter::once(&client).chain(island_out.as_ref()) {
                        for f in &out.files {
                            sources.extend(f.modules.iter().cloned());
                        }
                    }
                    let sheet = tw.global_sheet(&sources);
                    for w in sheet.warnings {
                        let d = Diagnostic::error(w).with_severity(Severity::Warning);
                        if !diagnostics.contains(&d) {
                            diagnostics.push(d);
                        }
                    }
                    if let Some((file, found)) = tw.disabled_use() {
                        let file = Path::new(&file)
                            .strip_prefix(&cfg.root)
                            .map_or(file.clone(), |r| r.to_string_lossy().into_owned());
                        diagnostics.push(
                    Diagnostic::error(format!("{found} found but Tailwind is not enabled, so no Tailwind CSS (preflight or utilities) is generated"))
                        .with_severity(Severity::Warning)
                        .with_code("KR7140")
                        .with_span(file, 1, 1)
                        .with_hint("set `tailwind: { enabled: true }` in krate.config.ts, or remove the Tailwind config and directives if you do not use it"),
                );
                    }
                    let css = with_font_display(cfg, sheet.css);
                    let fonts = SheetFonts::read(&css);
                    let css = if cfg.minify {
                        krate_css::minify(&css)
                    } else {
                        css
                    };
                    if css.trim().is_empty() {
                        None
                    } else {
                        let mut css = prefix_css_urls(cfg, &css);
                        if any_islands || server_islands {
                            // Forward sibling spacing (`space-y-*` / `space-x-*`)
                            // margins across `display:contents` island wrappers without
                            // overriding explicit utility or author margins.
                            css.push_str(
                        "\n@layer components{:where(krate-island>:first-child){margin-block-start:inherit;margin-inline-start:inherit}:where(krate-island>:last-child){margin-block-end:inherit;margin-inline-end:inherit}}\n",
                    );
                        }
                        let name =
                            format!("assets/styles-{}.css", &full_hash(css.as_bytes())[..16]);
                        write_output(cfg, &name, css.as_bytes())?;
                        Some((name, fonts))
                    }
                }
                None => None,
            };
            timings.push(("tailwind", t_tw.elapsed()));
            drop(doing);

            // Write.
            let t3 = Instant::now();
            write_bundle(cfg, &client)?;
            if let Some(out) = &island_out {
                write_bundle(cfg, out)?;
            }
            // Plan and write deduplicated CSS stylesheets across all pages before
            // writing HTML in parallel.
            let planned_css = css_plan::plan_and_write_all(
                cfg,
                &compiled,
                &entry_of,
                &client,
                island_out.as_ref(),
                &compiler,
                global_css
                    .as_ref()
                    .map(|(name, fonts)| (name.as_str(), fonts)),
                &names,
                &mut diagnostics,
            )?;
            let mut built = Vec::new();
            // Pages are written in parallel; the results keep route order.
            let writer = PageWriter {
                cfg,
                client: &client,
                islands: island_out.as_ref(),
                ssr: &ssr,
                names: &names,
                direct: &direct,
            };
            let doing = krate_diag::progress::phase("writing pages", Some(compiled.len()));
            let pages: Vec<Result<BuiltPage, Vec<Diagnostic>>> = compiled
                .par_iter()
                .zip(planned_css.par_iter())
                .map(|(c, css_plan)| {
                    let _item = doing.item(&c.page.route);
                    let entry = entry_of
                        .get(&c.page.slug)
                        .map_or(c.page.slug.as_str(), String::as_str);
                    write_page(&writer, c, entry, css_plan)
                })
                .collect();
            drop(doing);
            // The first failing page in route order reports, whatever finished first.
            for page in pages {
                built.push(page?);
            }
            // A cached bundle first resolves relative CSS URLs while writing pages.
            for asset in compiler.assets().values() {
                write_output(cfg, asset.url.trim_start_matches('/'), &asset.bytes)?;
            }
            timings.push(("write", t3.elapsed()));

            let server_bundles = srv_bundles_handle
                .join()
                .expect("server bundles thread panicked")?;
            let server_routes = srv_routes_handle
                .join()
                .expect("server routes thread panicked")?;
            timings.push(("server", t_srv.elapsed()));
            let (server_bundles, warnings) = server_bundles;
            diagnostics.extend(warnings);
            Ok::<_, Vec<Diagnostic>>((
                built,
                client,
                island_out,
                client_only_islands,
                server_bundles,
                server_routes,
            ))
        })?;
    diagnostics.sort_by(|a, b| {
        (&a.file, a.line, a.col, &a.message).cmp(&(&b.file, b.line, b.col, &b.message))
    });
    diagnostics.dedup();
    Ok(AppOutput {
        pages: built,
        client,
        islands: island_out,
        server_bundles,
        server_routes,
        client_only_islands,
        diagnostics,
        timings,
        cache_hits,
        cache_misses,
    })
}

/// Work beside the calling thread's: on a thread of its own, or done at once
/// when there is little of it.
enum Side<'s, T> {
    Done(T),
    Running(std::thread::ScopedJoinHandle<'s, T>),
}

impl<'s, T: Send + 's> Side<'s, T> {
    fn start<'e>(
        scope: &'s std::thread::Scope<'s, 'e>,
        apart: bool,
        work: impl FnOnce() -> T + Send + 's,
    ) -> Self {
        if apart {
            Side::Running(scope.spawn(work))
        } else {
            Side::Done(work())
        }
    }

    fn join(self) -> std::thread::Result<T> {
        match self {
            Side::Done(out) => Ok(out),
            Side::Running(handle) => handle.join(),
        }
    }
}

/// The API routes and middleware alone, into `cfg.out_dir` (the dev
/// server bundles them once, apart from the pages it builds on demand).
pub fn build_server_routes(
    cfg: &AppConfig,
    bundler: &dyn Bundler,
) -> Result<crate::server::BuiltServerRoutes, Vec<Diagnostic>> {
    let routes = &cfg.server_routes;
    if routes.api.is_empty() && routes.middleware.is_none() {
        return Ok(Default::default());
    }
    let tiers = Arc::new(
        TierAnalyzer::new(cfg.resolver.clone(), cfg.react_islands.clone())
            .with_sources(cfg.module_source.clone()),
    );
    let compiler = Arc::new(
        ClientCompiler::new(tiers.clone(), BTreeSet::new(), None)
            .with_root(&cfg.root)
            .with_asset_roots(crate::client::AssetRoots::for_project(&cfg.root))
            .with_base_path(&cfg.base_path)
            .with_cache(cfg.cache.clone()),
    );
    crate::server::build_server_routes(cfg, &compiler, bundler, &tiers)
}

/// A bundle from the cache when its request and the files it read are
/// unchanged, else bundled (and kept). The assets a cached bundle's
/// modules import are registered again, so they are published.
/// Statements of the runtime facade that put `names` on the global
/// object, where packages that read `globalThis.createSignal` find them.
fn global_runtime(
    names: &BTreeSet<String>,
    manifest: &krate_renderer::runtime::RuntimeManifest,
    dist: &Path,
) -> String {
    let mut by_module: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for n in names {
        if let Some(m) = manifest.module_of(n) {
            by_module.entry(m).or_default().push(n);
        }
    }
    let mut out = String::new();
    let mut assign = Vec::new();
    for (module, names) in by_module {
        let specs: Vec<String> = names
            .iter()
            .map(|n| {
                assign.push(format!("{n}: __kg_{n}"));
                format!("{n} as __kg_{n}")
            })
            .collect();
        out.push_str(&format!(
            "import {{ {} }} from {:?};\n",
            specs.join(", "),
            format!("{}/{module}", dist.to_string_lossy())
        ));
    }
    if !assign.is_empty() {
        out.push_str(&format!(
            "Object.assign(globalThis, {{ {} }});\n",
            assign.join(", ")
        ));
    }
    if names.contains("h") {
        // `__kdom` tells the page's own `h` from a renderer's (prelude.js).
        out.push_str(
            "__kg_h.__kdom = 1;\nexport function h(...args) {\n  const g = globalThis.h;\n  return g !== __kg_h && typeof g === 'function' ? g(...args) : __kg_h(...args);\n}\n",
        );
    }
    out
}

pub(crate) fn bundle_cached(
    cfg: &AppConfig,
    name: &str,
    req: &BundleRequest,
    bundler: &dyn Bundler,
    compiler: &ClientCompiler,
) -> Result<BundleOutput, Vec<Diagnostic>> {
    if let Some(session) = &cfg.session {
        return session.bundle(name, req, bundler);
    }
    let Some(cache) = &cfg.cache else {
        let out = bundler.bundle(req)?;
        crate::names::save(&out);
        return Ok(out);
    };
    let key = crate::cache::request_key(req);
    if let Some(out) = cache.bundle(name, &key) {
        for f in out.watch_files.iter().chain(&out.data_modules) {
            if crate::client::is_asset(f) {
                let _ = compiler.asset_module(f);
            }
        }
        crate::names::save(&out);
        return Ok(out);
    }
    let out = bundler.bundle(req)?;
    if out.warnings.iter().all(|w| w.severity != Severity::Error) {
        cache.store_bundle(name, &key, &out);
    }
    crate::names::save(&out);
    Ok(out)
}

/// A bundle that only a dev session keeps.
pub(crate) fn bundle_in_session(
    cfg: &AppConfig,
    name: &str,
    req: &BundleRequest,
    bundler: &dyn Bundler,
) -> Result<BundleOutput, Vec<Diagnostic>> {
    match &cfg.session {
        Some(session) => session.bundle(name, req, bundler),
        None => bundler.bundle(req),
    }
}

/// A server bundle file as written: scripts start by publishing the `auth`
/// config, on the first line so that the others keep their numbers.
pub(crate) fn server_file<'a>(cfg: &AppConfig, path: &str, contents: &'a [u8]) -> Cow<'a, [u8]> {
    match &cfg.auth_config {
        Some(json) if path.ends_with(".mjs") => {
            let mut out = format!("globalThis.__KRATE_AUTH_CONFIG__={json};").into_bytes();
            out.extend_from_slice(contents);
            Cow::Owned(out)
        }
        _ => Cow::Borrowed(contents),
    }
}

/// The client bundle with the runtime features no client code uses left
/// out (see [`crate::lean_runtime`]). Code the build only sees in the
/// bundle (packages) is checked afterwards; when it uses a feature that
/// was left out, the bundle is made again with it. `full`: the modules of
/// the pages that have this runtime.
fn bundle_lean(
    cfg: &AppConfig,
    req: &BundleRequest,
    bundler: &dyn Bundler,
    compiler: &ClientCompiler,
    usage: &krate_renderer::runtime::RuntimeUsage,
    full: &BTreeSet<String>,
) -> Result<BundleOutput, Vec<Diagnostic>> {
    use crate::lean_runtime as lean;
    let mut used = lean::used_by_names(&usage.names);
    let compiled = compiler.compiled();
    let mut codes: Vec<&str> = Vec::with_capacity(compiled.len() + req.virtual_modules.len());
    for (_, m) in compiled.iter().filter(|(p, _)| full.contains(*p)) {
        codes.push(&m.client.code);
        used.extend(m.client.client.iter().flat_map(|h| lean::used_by_helper(h)));
    }
    for (id, code) in &req.virtual_modules {
        // The facade and the helpers are covered by the names above.
        // The built-in island host uses "value" in property descriptors,
        // not as a controlled field. User island entries are still scanned.
        if id != krate_renderer::client::RUNTIME_SPECIFIER
            && id != krate_renderer::client::CLIENT_SPECIFIER
            && !(id == "krate:islands" && code == ISLANDS_JS)
            && !crate::compact::own(id)
        {
            codes.push(code);
        }
    }
    used.par_extend(codes.into_par_iter().flat_map_iter(lean::used_by));
    let dist =
        krate_diag::paths::canonicalize(&cfg.runtime_dist).unwrap_or(cfg.runtime_dist.clone());
    for _ in 0..lean::ALL.len() {
        let left: BTreeSet<lean::Feature> = lean::ALL
            .into_iter()
            .filter(|f| !used.contains(f))
            .collect();
        let Some(stand_ins) = (!left.is_empty())
            .then(|| lean::virtual_modules(&cfg.runtime_dist, &left))
            .flatten()
        else {
            break;
        };
        let mut lean_req = req.clone();
        lean_req.virtual_modules.extend(stand_ins);
        let out = bundle_cached(cfg, "client", &lean_req, bundler, compiler)?;
        let compiled = compiler.compiled();
        let modules: Vec<&String> = out.files.iter().flat_map(|f| &f.modules).collect();
        let used_by_module = |m: &String| {
            let path = Path::new(m);
            if !path.is_absolute() {
                return BTreeSet::new();
            }
            if let Ok(rel) = path
                .strip_prefix(&dist)
                .or_else(|_| path.strip_prefix(&cfg.runtime_dist))
            {
                std::fs::read_to_string(path).map_or_else(
                    |_| BTreeSet::new(),
                    |text| {
                        let rel = rel.to_string_lossy().replace('\\', "/");
                        lean::used_by_runtime_module(&rel, &text)
                    },
                )
            } else if let Some(c) = compiled.get(m) {
                if !full.contains(m) {
                    return BTreeSet::new();
                }
                lean::used_by(&c.client.code)
            } else {
                std::fs::read_to_string(path)
                    .map_or_else(|_| BTreeSet::new(), |text| lean::used_by(&text))
            }
        };
        let found: BTreeSet<lean::Feature> = modules
            .into_par_iter()
            .flat_map_iter(used_by_module)
            .collect();
        if found.is_disjoint(&left) {
            return Ok(out);
        }
        used.extend(found);
    }
    bundle_cached(cfg, "client", req, bundler, compiler)
}

/// The app's scope class numbering, in route order, from the stylesheets
/// the build generated for each page (every scope has rules there, and
/// nothing else is in them that could look like a scope class).
fn scope_names(
    compiled: &[CompiledPage],
    compiler: &ClientCompiler,
) -> crate::scope_names::ScopeNames {
    let signal_css = compiler.signal_css.lock().expect("signal styles");
    let sheets = compiled.iter().flat_map(|c| {
        c.kept_modules()
            .iter()
            .filter_map(|p| signal_css.get(p).map(String::as_str))
            .chain(std::iter::once(c.scope_css.as_str()))
    });
    crate::scope_names::ScopeNames::collect(sheets)
}

/// Every identifier-like word of the client modules (names and the words
/// of strings), for host modules to leave out what no code reads.
fn client_names<'c>(codes: impl Iterator<Item = &'c str>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for code in codes {
        for w in code.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
            if w.starts_with(|c: char| !c.is_ascii_digit()) && !out.contains(w) {
                out.insert(w.to_owned());
            }
        }
    }
    out
}

/// tsconfig `paths` aliases resolve with Krate's resolver in every bundle.
pub(crate) struct AliasHook(pub Arc<TierAnalyzer>, BTreeMap<(String, String), String>);

impl AliasHook {
    pub(crate) fn new(tiers: Arc<TierAnalyzer>) -> Self {
        AliasHook(tiers, BTreeMap::new())
    }

    /// With the host modules each importer gets.
    fn with_hosts(tiers: Arc<TierAnalyzer>, hosts: BTreeMap<(String, String), String>) -> Self {
        AliasHook(tiers, hosts)
    }
}

impl crate::bundler::ResolveHook for AliasHook {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        if let Some(id) = self.1.get(&(importer.to_owned(), specifier.to_owned())) {
            return Some(id.clone());
        }
        if self.0.resolver().matches_path_alias(specifier).is_some() {
            return self.0.resolve(importer, specifier);
        }
        let lower = specifier.to_ascii_lowercase();
        if lower.ends_with(".css") && !lower.ends_with(".module.css") {
            let from_dir = std::path::Path::new(importer)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            return crate::client::resolve_css_specifier(&self.0, specifier, &from_dir);
        }
        None
    }
}

/// `@krate/runtime` (and its subpaths) resolve to the runtime the facade
/// re-exports from, so there is one copy of it.
pub fn runtime_self_resolve(dist: &Path) -> Vec<(String, PathBuf)> {
    let dir = dist.parent().unwrap_or(dist).to_path_buf();
    vec![("@krate/runtime".into(), dir)]
}

/// Whether a page loads a client entry: every page but an async one
/// without islands.
pub(crate) fn ships_entry(c: &CompiledPage) -> bool {
    (!c.server_only && !c.client_static) || !c.islands.is_empty()
}

/// Runtime and helper names that run code in the browser after the page
/// renders (effects, lifecycles, subscriptions, actions). Refs, events
/// and spreads are judged per element by the IR.
const CLIENT_WORK: &[&str] = &[
    "createEffect",
    "createEffectDeps",
    "createRenderEffect",
    "createEffectEvent",
    "createExternalStore",
    "createResource",
    "onMount",
    "onCleanup",
    "krateHook",
    "useTransition",
    "layoutEffect",
    "imperativeHandle",
    "portal",
    "classInstance",
    "lazy",
    "suspense",
    "actionState",
    "optimistic",
    "autoFocus",
];

/// Returns true when a compiled module uses a runtime/client helper that
/// performs real browser-side work after render. `krate-renderer` synthesizes
/// `createEffect` around pure imperative statements (`if`/`for`) in component
/// bodies so dynamic re-renders re-run them; when the source itself never
/// invokes an effect API and the page IR evaluates statically, that
/// compiler-synthesized `createEffect` does not require shipping client JS.
pub(crate) fn module_has_client_work(source: &str, c: &crate::client::CompiledModule) -> bool {
    c.client.runtime.iter().chain(&c.client.client).any(|n| {
        let name = n.as_str();
        if !CLIENT_WORK.contains(&name) {
            return false;
        }
        if name == "createEffect" {
            return source.contains("createEffect")
                || source.contains("useEffect")
                || source.contains("useLayoutEffect")
                || source.contains("useInsertionEffect");
        }
        true
    })
}

#[allow(clippy::too_many_arguments)]
fn compile_page_in<'a>(
    alloc: &'a Allocator,
    mut cache: Option<&mut krate_ir::modules::ModuleCache<'a>>,
    page: &Page,
    ctx: &IrContext,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    cfg: &AppConfig,
    loading: Option<&Path>,
    meta_flags: &std::sync::Mutex<BTreeMap<PathBuf, crate::metadata::MetadataExportFlags>>,
) -> CompiledPage {
    let hooks = cfg.hooks.as_deref();
    let hosts = cfg.hosts.as_deref();
    let mut diagnostics = Vec::new();
    let host_modules = hosts.map(|h| h.for_page(&page.html_file));
    let is_host = |spec: &str| hosts.is_some_and(|h| h.specifiers().contains(&spec));
    let mut set = ModuleSet::new();
    let mut layout_ids = Vec::new();
    let mut entry = None;
    for (i, path) in page
        .layouts
        .iter()
        .chain(std::iter::once(&page.source))
        .enumerate()
    {
        let p = path.to_string_lossy().into_owned();
        let is_layout = i < page.layouts.len();
        let added = if is_layout
            && let Some(c) = cache.as_deref_mut()
            && let Some(cached) = c.get(&p)
        {
            match cached.clone() {
                Ok(_) => {
                    // Already parsed in worker cache; reuse without re-reading.
                    set.add_cached_entry(alloc, c, &p, "", &ctx.tiers)
                }
                Err(e) => Err(e),
            }
        } else {
            let src = match compiler.read(&p) {
                Ok(s) => s,
                Err(d) => {
                    diagnostics.extend(d);
                    continue;
                }
            };
            let src = compiler.prepare(&p, src);
            if is_layout && let Some(c) = cache.as_deref_mut() {
                set.add_cached_entry(alloc, c, &p, &src, &ctx.tiers)
            } else {
                set.add_entry(alloc, &p, &src, &ctx.tiers)
            }
        };
        match added {
            Ok(id) if is_layout => layout_ids.push(id),
            Ok(id) => entry = Some(id),
            // The client compiler reports syntax errors with positions.
            Err(_) => {}
        }
    }
    // The nearest loading.tsx, shown by the router while a navigation
    // from this page is pending.
    let loading_id = loading.and_then(|path| {
        let p = path.to_string_lossy().into_owned();
        if let Some(c) = cache.as_deref_mut()
            && c.get(&p).is_some()
        {
            return set.add_cached_entry(alloc, c, &p, "", &ctx.tiers).ok();
        }
        let src = compiler.read(&p).ok()?;
        let src = compiler.prepare(&p, src);
        if let Some(c) = cache.as_deref_mut() {
            set.add_cached_entry(alloc, c, &p, &src, &ctx.tiers).ok()
        } else {
            set.add_entry(alloc, &p, &src, &ctx.tiers).ok()
        }
    });
    // A page with props renders through a wrapper module that passes
    // them, so the page is evaluated as it is called in the browser.
    let wrapper = match (&page.props, entry) {
        (Some(props), Some(_)) => {
            match crate::params::props_wrapper(&page.source, props, page.handlers()) {
                Ok((path, src)) => set.add_entry(alloc, &path, &src, &ctx.tiers).ok(),
                Err(d) => {
                    diagnostics.push(*d);
                    None
                }
            }
        }
        _ => None,
    };
    if let Some(c) = cache.as_deref_mut() {
        set.load_imports_cached(alloc, c, &ctx.tiers, &KrateLoader { tiers, compiler });
    } else {
        set.load_imports(alloc, &ctx.tiers, &KrateLoader { tiers, compiler });
    }
    // An async page is a server component: it renders on the server and
    // ships no hydration code of its own. So does a page under an async
    // layout (`await` in a layout), whose layout runs on the server only.
    let is_async = |i: usize| {
        let m = set.get(i);
        match m.components.entry() {
            Some(id) => m.components.get(id).function.is_async(),
            // It has no JSX: a page that only redirects.
            None => default_is_async(m.program),
        }
    };
    // A page rendered per request that does nothing in the browser itself
    // and reaches server code (a database, a private variable) is a server
    // component too: the browser cannot run it again.
    let runs_on_server = |i: usize| {
        let m = set.get(i);
        Some(i) == entry
            && krate_frontend::graph::route_exports(m.program, m.source, m.path)
                .render_mode
                .0
                != krate_frontend::graph::RenderMode::Ssg
            && m.components
                .entry()
                .is_some_and(|id| !m.components.get(id).hydrates())
            && (tiers.reaches_server_only(m.path)
                || tiers.needs_server(m.path, compiler.env_defines()))
    };
    let is_server_entry = |i: usize| {
        let m = set.get(i);
        is_async(i)
            || component_class(m.path, m.source) == "server"
            || tiers.reaches_server_marker(m.path)
            || runs_on_server(i)
    };
    let server_layouts: Vec<usize> = layout_ids
        .iter()
        .copied()
        .filter(|&i| is_server_entry(i))
        .collect();
    let has_async = entry.is_some_and(is_async) || layout_ids.iter().copied().any(is_async);
    let server_only = entry.is_some_and(|e| is_server_entry(e) || !server_layouts.is_empty());

    let server_islands = match entry {
        Some(e) if server_only => Some(crate::server_islands::analyze(
            page,
            &set,
            e,
            wrapper,
            has_async,
            tiers,
            &ctx.tiers,
            compiler,
            &mut diagnostics,
        )),
        _ => None,
    };

    // The error pages around it are client code of its entry. They are not
    // part of what it renders, and no reason to load an entry: whether it
    // does is decided without them.
    let own_modules = set.modules().len();
    let mut error_ids = Vec::new();
    for e in &page.errors {
        let p = e.source.to_string_lossy().into_owned();
        let Ok(src) = compiler.read(&p) else { continue };
        let src = compiler.prepare(&p, src);
        let added = match cache.as_deref_mut() {
            Some(c) => set.add_cached_entry(alloc, c, &p, &src, &ctx.tiers),
            None => set.add_entry(alloc, &p, &src, &ctx.tiers),
        };
        match added {
            Ok(id) => error_ids.push(id),
            Err(_) => diagnostics.extend(compiler.compile_path(&p).diagnostics.iter().cloned()),
        }
    }
    if !error_ids.is_empty() {
        let loader = KrateLoader { tiers, compiler };
        set.load_added_imports(alloc, cache, &ctx.tiers, &loader, own_modules);
    }
    let mut error_modules = Vec::new();

    // Client modules (and their islands), for every module the page
    // reaches through Krate code.
    let mut islands: BTreeMap<(String, u32), Island> = BTreeMap::new();
    let mut modules = Vec::new();
    let mut client_work_modules: BTreeSet<String> = BTreeSet::new();
    // Only modules the page keeps can run code in the browser: importing
    // one component from a barrel does not bring in the effects of the
    // others.
    let roots: Vec<usize> = layout_ids.iter().copied().chain(entry).collect();
    let reached = crate::reach::reach(&set, &roots, tiers);
    let client_page = server_islands
        .as_ref()
        .is_some_and(crate::server_islands::AsyncIslands::has_krate_page);
    for (i, m) in set.modules().iter().enumerate() {
        if m.path.ends_with(".css")
            || m.path.ends_with(".json")
            || crate::client::is_asset(m.path)
            || (server_only && Some(i) == entry && !client_page)
            || server_layouts.contains(&i)
            || Some(i) == wrapper
            || Some(i) == loading_id
        {
            continue;
        }
        let c = compiler.compile_path(m.path);
        if reached.modules.contains(&i) && module_has_client_work(m.source, &c) {
            client_work_modules.insert(m.path.to_owned());
        }
        diagnostics.extend(c.diagnostics.iter().cloned());
        if i >= own_modules {
            error_modules.push(m.path.to_owned());
            continue;
        }
        for i in &c.islands {
            islands.insert((i.module.clone(), i.start), i.clone());
        }
        modules.push(m.path.to_owned());
    }
    // What the browser mounts as an island is one in the HTML too: a client
    // component of the project whose own imports need Preact is not inlined.
    if server_islands.is_none() {
        for (module, start) in islands.keys() {
            if let Some(i) = set.index_of(module) {
                set.keep_external(i, *start);
            }
        }
    }
    // Go's composition rule: a client or static module cannot import a
    // server or runtime component (it can render one passed as children).
    'rule: for (i, m) in set.modules().iter().enumerate() {
        if Some(i) == wrapper || !matches!(component_class(m.path, m.source), "client" | "static") {
            continue;
        }
        let info = compiler.module_info(m.program, m.source, m.path);
        for r in &info.imports {
            if r.type_only {
                continue;
            }
            let Some(t) = tiers.resolve(m.path, &r.specifier) else {
                continue;
            };
            let Some(i) = set.index_of(&t) else { continue };
            let target = set.get(i);
            let class = component_class(target.path, target.source);
            if matches!(class, "server" | "runtime") {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "composition rule violation: client component {} cannot import {class} component {}",
                        m.path, target.path
                    ))
                    .with_span(m.path, m.line_of(r.start) as i64, m.col_of(r.start) as i64)
                    .with_hint("Server/runtime components can only be imported by other server/runtime components, or rendered as children via props."),
                );
                break 'rule;
            }
        }
    }
    // Go components were removed with the Go compiler (see the plan's
    // principles); a page that imports one does not build.
    // Local files the modules import are inputs too: an island module is
    // not loaded, but its tier decides what the page renders.
    let mut imported: Vec<String> = Vec::new();
    for (i, m) in set.modules().iter().enumerate() {
        if Some(i) == wrapper {
            continue;
        }
        let info = compiler.module_info(m.program, m.source, m.path);
        for r in &info.imports {
            if let Some(t) = tiers.resolve(m.path, &r.specifier)
                && !in_node_modules(&t)
            {
                imported.push(krate_frontend::resolve::file_of_module(&t).to_owned());
            }
            let dynamic = r.kind == krate_frontend::graph::ImportKind::Dynamic;
            // An import only types refer to is erased, never resolved.
            if !r.type_only
                && !r.elided
                && !r.template
                && r.kind != krate_frontend::graph::ImportKind::Require
                && !r.specifier.starts_with("krate:")
                && !is_host(&r.specifier)
                && !r.specifier.ends_with(".go")
                // React and Krate APIs are compiled away (or are the runtime).
                && !krate_renderer::client::is_api_source(&r.specifier)
                && krate_frontend::resolve::react_compat_specifier(&r.specifier).is_none()
                && !r.specifier.starts_with("react/")
                // Node built-ins and the server-only/client-only markers
                // are not files; where they may be used is checked when
                // the client bundle is built.
                && !krate_frontend::resolve::is_node_builtin(&r.specifier)
                && !matches!(r.specifier.as_str(), "server-only" | "client-only")
                && tiers.resolve(m.path, &r.specifier).is_none()
            {
                let hint = if krate_diag::paths::is_path_specifier(&r.specifier) {
                    "no file matches that path (tried .tsx, .ts, .jsx, .js, .css, .json and index files); check the spelling and the file extension"
                } else {
                    "install the package (it is not in node_modules), or check the spelling of its name"
                };
                let d = Diagnostic::error(format!("could not resolve {:?}", r.specifier))
                    .with_code("KR1002")
                    .with_span(
                        m.path,
                        m.line_of(r.specifier_start) as i64,
                        m.col_of(r.specifier_start) as i64,
                    )
                    .with_hint(hint);
                // A lazy import that is missing fails when it runs.
                diagnostics.push(if dynamic {
                    d.with_severity(Severity::Warning)
                } else {
                    d
                });
            }
            let rust = |p: &str| p.ends_with(".rs");
            if !cfg.native
                && (rust(&r.specifier)
                    || tiers
                        .resolve(m.path, &r.specifier)
                        .is_some_and(|p| rust(&p)))
            {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "{} is Rust host code, which only a native app has",
                        r.specifier
                    ))
                    .with_code("KR7260")
                    .with_span(m.path, m.line_of(r.start) as i64, 0)
                    .with_hint("build the app with `krate native`, or serve the function on the web as an API route in src/api/*.rs"),
                );
            }
            // In an app it is host code, which has a stub in its place.
            if !cfg.native
                && (r.specifier.ends_with(".go")
                    || tiers
                        .resolve(m.path, &r.specifier)
                        .is_some_and(|p| p.ends_with(".go")))
            {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "{} is a Go component; Go components are not supported by the Rust compiler",
                        r.specifier
                    ))
                    .with_code("KR8010")
                    .with_span(m.path, m.line_of(r.start) as i64, 0)
                    .with_hint("rewrite it as a TSX component, or an async server component"),
                );
            }
        }
    }
    // Transitive imports are precompiled once across all pages in build_app.
    for (path, errs) in &set.errors {
        let source = std::fs::read_to_string(path).unwrap_or_default();
        for e in errs {
            let at = (e.span.start as usize).min(source.len());
            let line = source[..at].matches('\n').count() as i64 + 1;
            let col = source[source[..at].rfind('\n').map_or(0, |i| i + 1)..at]
                .chars()
                .count() as i64
                + 1;
            diagnostics.push(
                Diagnostic::error(e.message.clone())
                    .with_code("KR1001")
                    .with_span(path.as_str(), line, col),
            );
        }
    }
    // A page that failed to parse is compiled by the client compiler for
    // its diagnostics.
    if entry.is_none() {
        let p = page.source.to_string_lossy();
        let src = compiler.read(&p).unwrap_or_default();
        let c = compiler.compile(&p, &src);
        diagnostics.extend(c.diagnostics.iter().cloned());
        if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
            diagnostics.push(Diagnostic::error("the page does not parse").with_span(p, 0, 0));
        }
    }

    let layout_params: Vec<bool> = layout_ids
        .iter()
        .map(|&id| krate_ir::layout_takes_params(page.pattern.is_some(), set.get(id).source))
        .collect();
    let layout_children: Vec<bool> = layout_ids
        .iter()
        .map(|&id| {
            let m = set.get(id);
            m.components
                .entry()
                .is_some_and(|c| m.components.get(c).function.takes_children())
        })
        .collect();
    let mut uses = Vec::new();
    let mut body = String::new();
    let mut head = String::new();
    let mut env_reads: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut heads = Vec::new();
    let mut ids = None;
    let rendered_icons = std::cell::RefCell::new(BTreeSet::new());
    let mut request_time = false;
    let mut per_request = false;
    let mut examines_params = false;
    let mut holes = Vec::new();
    let mut streaming = false;
    let mut scope_css = String::new();
    let mut scope_aria = false;
    let mut client_static = false;
    let mut loading_html = String::new();
    let mut plugin_styles = Vec::new();
    if let Some(entry) = entry {
        let m = set.get(entry);
        let route = krate_frontend::graph::route_exports(m.program, m.source, m.path);
        per_request = route.render_mode.0 != krate_frontend::graph::RenderMode::Ssg;
        // A page that uses <Suspense> and states no mode streams (Go's
        // usesSuspense), decided once its runtime holes are known.
        let suspense = !route.render_mode.2
            && uses_suspense(m.program, &{
                // The source as written: decorators are blanked in m.source.
                let original = compiler
                    .read(m.path)
                    .unwrap_or_else(|_| m.source.to_owned());
                compiler.renderer_imports(m.path, &original)
            });
        request_time = per_request || has_async;
        match krate_ir::compile_page_routed(
            ctx,
            alloc,
            &set,
            wrapper.unwrap_or(entry),
            &layout_ids,
            host_modules.as_deref(),
            page_route(page).map(|r| krate_ir::PageRoute {
                prerendered: !request_time,
                ..r
            }),
        ) {
            Ok(ir) => {
                // A fallback template that depends on what a param says is
                // rendered per request. Not one the build could not wholly
                // evaluate: it may need the browser (localStorage), and
                // gets its params there.
                // So is one whose generateMetadata does.
                let evaluated = ir.unresolved == 0 && ir.declined.is_empty();
                if evaluated
                    && !per_request
                    && !has_async
                    && cfg.server_bundles
                    && page_route(page).is_some_and(|r| r.is_template())
                    && (ir.examines_params
                        || crate::metadata::template_needs_request(
                            page, tiers, compiler, hosts, cfg,
                        ))
                {
                    if cfg.static_host {
                        // As a file: the browser renders it with the params.
                        diagnostics.push(template_on_static_host(page, cfg.native));
                    } else {
                        per_request = true;
                        request_time = true;
                        examines_params = true;
                    }
                }
                let uses_cell = std::cell::RefCell::new(Vec::new());
                let failed = std::cell::RefCell::new(Vec::new());
                let browser_only = std::cell::RefCell::new(Vec::new());
                let external = |x: &krate_ir::ir::External<'_>| {
                    let island = islands.get(&(x.module.to_owned(), x.span.start))?;
                    let key = format!("{}-{}", page.slug, uses_cell.borrow().len());
                    let props = server_props(island, x, true);
                    if x.wraps_page && props.is_none() && island.tier == Tier::Preact {
                        browser_only.borrow_mut().push(browser_only_page(page, &set, x));
                    }
                    uses_cell.borrow_mut().push(IslandUse {
                        island: island.clone(),
                        react_key: x.key.map(str::to_owned),
                        key: key.clone(),
                        call: x.call.to_owned(),
                        props,
                        within: None,
                        cap: None,
                        id_prefix: None,
                        waiting: None,
                        on_error: false,
                    });
                    Some(crate::island_slots::placeholder(&key))
                };
                let builtin = |b: &krate_ir::ir::Builtin<'_>| match hooks?.builtin(page, b) {
                    Ok(html) => {
                        if let krate_ir::ir::BuiltinData::Icon { name: Some(name) } = b.data {
                            rendered_icons
                                .borrow_mut()
                                .insert((b.module.to_owned(), name.to_owned()));
                        }
                        html
                    }
                    Err(d) => {
                        failed.borrow_mut().push(*d);
                        None
                    }
                };
                let error_layouts: Vec<usize> = page.errors.iter().map(|e| e.layouts).collect();
                let render_hooks_of = Hooks {
                    external: &external,
                    builtin: &builtin,
                    errors: &error_layouts,
                };
                let (html, parts) = krate_renderer::html::render_document_parts(
                    ir.root,
                    HtmlOptions {
                        runtime_holes: true,
                        island_slots: true,
                        dev_inspect: cfg.dev_inspect,
                        ..HtmlOptions::default()
                    },
                    render_hooks_of,
                    ir.page,
                    layout_ids.len(),
                );
                body = html;
                if let Some(l) = loading_id
                    && let Ok(lir) = krate_ir::compile_page_with(
                        ctx,
                        alloc,
                        &set,
                        l,
                        &[],
                        host_modules.as_deref(),
                    )
                {
                    loading_html = krate_renderer::html::render_document_parts(
                        lir.root,
                        HtmlOptions::default(),
                        Hooks {
                            errors: &[],
                            ..render_hooks_of
                        },
                        lir.page,
                        0,
                    )
                    .0;
                }
                // Runtime components make a prerendered page a streaming one:
                // only they render per request, unless one cannot be
                // rendered on its own (then the whole page does).
                if !parts.holes.is_empty() && !per_request && !has_async {
                    per_request = true;
                    request_time = true;
                    streaming = true;
                    // The IR shell inlines client components without their
                    // island hosts. Stream the server tree in that case so
                    // the browser has hosts and captured props to hydrate,
                    // foregoing per-hole caching only on these mixed pages.
                    if server_islands.as_ref().is_none_or(|a| a.islands.is_empty())
                        && parts
                            .holes
                            .iter()
                            .all(krate_renderer::html::RuntimeHole::standalone)
                    {
                        holes = parts.holes.clone();
                    }
                } else if suspense && !per_request && !has_async {
                    // Without runtime holes the page renders per request:
                    // fallbacks go out first, boundaries as they finish.
                    per_request = true;
                    request_time = true;
                    streaming = true;
                }
                heads = parts.parts;
                head = heads.concat();
                diagnostics.extend(failed.into_inner());
                uses = uses_cell.into_inner();
                let mut nesting = crate::island_slots::nesting(&body);
                for u in &mut uses {
                    u.within = nesting.remove(&u.key);
                }
                ids = ir.ids().map(<[String]>::to_vec);
                (scope_css, scope_aria) = crate::scope_parts::stylesheet(&ir.css_scopes);
                // What the build left out (a page rendered per request
                // renders it then).
                if !per_request {
                    diagnostics.extend(browser_only.into_inner());
                    diagnostics.extend(crate::ir_notes::page(&ir, &set, cfg.native));
                }
                for (module, at) in &ir.env_reads {
                    let name = set
                        .index_of(module)
                        .and_then(|i| set.get(i).source.get(*at as usize..))
                        .and_then(crate::defines::env_read_at);
                    if let Some(name) = name {
                        env_reads.entry(module.clone()).or_default().insert(name);
                    }
                }
                // A page rendered per request computes its head then.
                for h in ir.deferred_heads().into_iter().filter(|_| !per_request) {
                    diagnostics.push(
                        Diagnostic::error("a value in <Head> cannot be evaluated at build time, so crawlers will not see it")
                            .with_severity(Severity::Warning)
                            .with_code("KR8353")
                            .with_span(h.module, h.line, h.col)
                            .with_hint("compute it from plain values the build can run (strings, templates, URL, calls to project functions), or pass it as a prop"),
                    );
                }
                diagnostics.extend(ir.diagnostics.iter().cloned());
                // CSS signal errors of the components the page renders.
                {
                    let errors = compiler.signal_errors.lock().expect("signal errors");
                    for inst in &ir.instances {
                        let (Some(errs), Some(cid)) = (errors.get(inst.module), inst.component)
                        else {
                            continue;
                        };
                        let Some(m) = set.index_of(inst.module) else {
                            continue;
                        };
                        let name = set.get(m).components.get(cid).name;
                        for e in errs.iter().filter(|e| e.component == name) {
                            if !diagnostics.contains(&e.diagnostic) {
                                diagnostics.push(e.diagnostic.clone());
                            }
                        }
                    }
                }
                for f in &ir.boundary_fallbacks {
                    diagnostics.push(
                        Diagnostic::error(format!(
                            "a component inside <ErrorBoundary> threw while the page was built: {}; <ErrorBoundary> renders its error fallback",
                            f.message
                        ))
                        .with_severity(Severity::Warning)
                        .with_code("KR3009")
                        .with_span(f.module.clone(), f.line, f.col)
                        .with_hint("fix the error, or keep the fallback if it is expected; componentDidCatch receives the error when the page hydrates"),
                    );
                }
                let client_work = !client_work_modules.is_empty()
                    && (roots
                        .iter()
                        .any(|&r| client_work_modules.contains(set.get(r).path))
                        || ir
                            .instances
                            .iter()
                            .any(|inst| client_work_modules.contains(inst.module)));
                client_static = !client_work && !ir.needs_client();
                if let (Some(h), Some(range)) = (hooks, parts.page_range.clone())
                    && let Some(own) = body.get(range.clone())
                {
                    let mut own = own.to_owned();
                    let edit = h.rendered(page, &mut own, !client_static);
                    body.replace_range(range, &own);
                    if !edit.head.is_empty() {
                        if let Some(p) = heads.first_mut() {
                            p.push_str(&edit.head);
                        }
                        head = heads.concat();
                    }
                    plugin_styles = edit.stylesheets;
                }
            }
            // A default export that is not a component the build can run
            // (a function that only throws, say) renders in the browser,
            // as Go's build leaves it.
            Err(krate_ir::CompileError::NoEntry { .. })
                if krate_frontend::graph::module_info(m.program, m.source, m.path)
                    .exports
                    .has_default => {}
            Err(krate_ir::CompileError::NoEntry { path }) => diagnostics.push(
                Diagnostic::error("this page has no default-exported component to render")
                    .with_code("KR1003")
                    .with_span(path, 0, 0)
                    .with_hint("add `export default function Page() { ... }`, or move the file out of the pages directory"),
            ),
            Err(e) => diagnostics.push(Diagnostic::error(e.to_string()).with_span(
                page.source.to_string_lossy(),
                0,
                0,
            )),
        }
    }
    // An async page's islands are its server modules' (it is prerendered
    // later, or rendered per request).
    if let Some(a) = &server_islands {
        uses = a
            .islands
            .iter()
            .map(|i| IslandUse {
                island: i.clone(),
                react_key: None,
                key: String::new(),
                call: String::new(),
                props: None,
                within: None,
                cap: None,
                id_prefix: None,
                waiting: None,
                on_error: false,
            })
            .collect();
        islands.clear();
    }
    // Islands of client-only regions still load with the page.
    for i in islands.values() {
        if !uses.iter().any(|u| u.island.id == i.id) {
            uses.push(IslandUse {
                island: i.clone(),
                react_key: None,
                key: String::new(),
                call: String::new(),
                props: None,
                within: None,
                cap: None,
                id_prefix: None,
                waiting: None,
                on_error: false,
            });
        }
    }
    let _ = island_id;
    // The error boundaries, on a page with code that can throw: its entry,
    // or a Krate island of a server page.
    let catches = !page.errors.is_empty()
        && match &server_islands {
            Some(a) => !a.krate_modules.is_empty(),
            None => !client_static || !uses.is_empty(),
        };
    let mut stylesheets = reached.stylesheets;
    let mut kept: Vec<String> = reached
        .modules
        .iter()
        .map(|&i| set.get(i).path.to_owned())
        .collect();
    if catches {
        modules.append(&mut error_modules);
        let of_errors = crate::reach::reach(&set, &error_ids, tiers);
        for &i in &of_errors.modules {
            let path = set.get(i).path;
            if kept.iter().all(|k| k != path) {
                kept.push(path.to_owned());
            }
            if !modules.iter().any(|m| m == path) {
                continue;
            }
            for island in &compiler.compile_path(path).islands {
                if !uses.iter().any(|u| u.island.id == island.id) {
                    uses.push(IslandUse {
                        island: island.clone(),
                        react_key: None,
                        key: String::new(),
                        call: String::new(),
                        props: None,
                        within: None,
                        cap: None,
                        id_prefix: None,
                        waiting: None,
                        on_error: true,
                    });
                }
            }
        }
        for s in of_errors.stylesheets {
            if !stylesheets.contains(&s) {
                stylesheets.push(s);
            }
        }
    } else if !page.errors.is_empty() {
        for n in 0..page.errors.len() {
            body = body.replace(&krate_renderer::html::error_open(n), "");
        }
        body = body.replace(krate_renderer::html::ERROR_CLOSE, "");
    }
    // Environment reads the static render ran into (KR8310): the HTML has
    // none of them. Those of browser code are found in the bundle.
    if !server_only && !request_time && server_islands.is_none() {
        for (module, names) in &env_reads {
            if !in_node_modules(module)
                && let Ok(written) = compiler.read(module)
            {
                let defines = compiler.env_defines();
                diagnostics.extend(crate::defines::unexposed_env_reads(
                    module, &written, defines, names,
                ));
            }
        }
    }
    // Record AST metadata export flags from the already-parsed ModuleSet so
    // `metadata::apply_all` can batch static Opon evaluations once across
    // all pages without re-parsing layouts or pages.
    crate::metadata::record_flags_from_set(page, &set, compiler, meta_flags);
    let mut inputs: Vec<String> = set
        .modules()
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != wrapper)
        .map(|(_, m)| krate_frontend::resolve::file_of_module(m.path).to_owned())
        .collect();
    inputs.extend(tiers.local_inputs(imported));
    inputs.sort();
    inputs.dedup();
    // A page that loads no script has no reader for hydration markers:
    // Go writes none there, and the bytes would only weigh on the page.
    if client_static && uses.is_empty() && holes.is_empty() && !request_time {
        body = strip_hydration_markers(&body);
    }
    CompiledPage {
        inputs,
        signal_styles: false,
        reached: kept,
        errors: if catches {
            page.errors.clone()
        } else {
            Vec::new()
        },
        page: page.clone(),
        body,
        head,
        heads,
        ids,
        rendered_icons: rendered_icons.into_inner(),
        modules,
        islands: uses,
        request_time,
        per_request,
        holes,
        streaming,
        server_only,
        dynamic: examines_params,
        server_islands,
        layout_children,
        layout_params,
        diagnostics,
        scope_css,
        scope_aria,
        client_static,
        loading_html,
        plugin_styles,
        stylesheets,
    }
}

/// Whether the default export of a module is an async function.
fn default_is_async(program: &oxc_ast::ast::Program<'_>) -> bool {
    use oxc_ast::ast::{ExportDefaultDeclarationKind as Kind, Expression, Statement};
    let of = |e: &Expression<'_>| match e.get_inner_expression() {
        Expression::FunctionExpression(f) => f.r#async,
        Expression::ArrowFunctionExpression(a) => a.r#async,
        _ => false,
    };
    program.body.iter().any(|s| match s {
        Statement::ExportDefaultDeclaration(d) => match &d.declaration {
            Kind::FunctionDeclaration(f) => f.r#async,
            // `const Page = async () => ...; export default Page`.
            Kind::Identifier(id) => program.body.iter().any(|s| match s {
                Statement::FunctionDeclaration(f) => {
                    f.r#async && f.id.as_ref().is_some_and(|n| n.name == id.name)
                }
                Statement::VariableDeclaration(v) => v.declarations.iter().any(|d| {
                    d.id.get_identifier_name() == Some(id.name) && d.init.as_ref().is_some_and(of)
                }),
                _ => false,
            }),
            other => other.as_expression().is_some_and(of),
        },
        _ => false,
    })
}

/// `html` without the region and list markers of hydration
/// (`<!--k:s0;1-->`, `<!--/k:3:key-->`).
fn strip_hydration_markers(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("<!--") {
        let after = &rest[at + 4..];
        let marker = after.strip_prefix('/').unwrap_or(after);
        if let Some(body) = marker.strip_prefix("k:")
            && let Some(end) = body.find("-->")
            && body[..end]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_;:-.".contains(&b))
        {
            out.push_str(&rest[..at]);
            let consumed = at + 4 + (after.len() - marker.len()) + 2 + end + 3;
            rest = &rest[consumed..];
            continue;
        }
        out.push_str(&rest[..at + 4]);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The component class of a module, as Go classifies it: a `@server`,
/// `@runtime`, `@static` or `@client` directive, else the file name
/// (`x.server.tsx`, `x.runtime.tsx`, `x.static.tsx`), else "client".
pub(crate) fn component_class(path: &str, source: &str) -> &'static str {
    for class in ["server", "runtime", "static"] {
        if has_directive_comment(source, &format!("@{class}")) {
            return class;
        }
    }
    match krate_jseval::tiers::module_tier(Path::new(path), source).as_str() {
        "server" => return "server",
        "runtime" => return "runtime",
        "static" => return "static",
        "client" => return "client",
        _ => {}
    }
    let stem = Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if stem.ends_with(".server") {
        "server"
    } else if stem.ends_with(".runtime") || crate::client::is_runtime_module(path, source) {
        "runtime"
    } else if stem.ends_with(".static") {
        "static"
    } else {
        "client"
    }
}

/// Whether the first comment block of a module (its first ten lines) is
/// or starts with the directive (`// @server`, `/* @runtime */`).
fn has_directive_comment(source: &str, directive: &str) -> bool {
    let matches = |c: &str| {
        c.eq_ignore_ascii_case(directive)
            || c.to_ascii_lowercase().starts_with(&format!("{directive} "))
    };
    for line in source.splitn(10, '\n') {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(c) = t.strip_prefix("//") {
            let c = c.trim();
            if matches(c) {
                return true;
            }
            if !c.starts_with('@') {
                return false;
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("/*") {
            match rest.find("*/") {
                Some(end) => {
                    let inner = rest[..end].trim().trim_start_matches('*').trim();
                    if matches(inner) {
                        return true;
                    }
                    continue;
                }
                None => return false,
            }
        }
        break;
    }
    false
}

/// The nearest loading.tsx (or .ts, .jsx, .js) from a page's directory up
/// to the pages directory, looked up once per directory.
struct LoadingModules<'p> {
    pages_dir: &'p Path,
    known: std::sync::RwLock<rustc_hash::FxHashMap<PathBuf, Option<PathBuf>>>,
}

impl<'p> LoadingModules<'p> {
    fn new(pages_dir: &'p Path) -> Self {
        LoadingModules {
            pages_dir,
            known: Default::default(),
        }
    }

    fn of(&self, page: &Path) -> Option<PathBuf> {
        let dir = page.parent()?;
        if let Some(found) = self.known.read().expect("loading modules").get(dir) {
            return found.clone();
        }
        let found = loading_module(dir, self.pages_dir);
        self.known
            .write()
            .expect("loading modules")
            .insert(dir.to_path_buf(), found.clone());
        found
    }
}

fn loading_module(dir: &Path, pages_dir: &Path) -> Option<PathBuf> {
    let mut dir = Some(dir);
    while let Some(d) = dir {
        for ext in ["tsx", "ts", "jsx", "js"] {
            let f = d.join(format!("loading.{ext}"));
            if f.is_file() {
                return Some(f);
            }
        }
        if d == pages_dir || !d.starts_with(pages_dir) {
            break;
        }
        dir = d.parent();
    }
    None
}

/// Compiles, transitively, the project and workspace source modules that
/// `start` imports and the Krate client bundle will load (by their real
/// paths, as the bundler sees them).
fn precompile_imports(start: &[String], tiers: &TierAnalyzer, compiler: &ClientCompiler) {
    let mut frontier: Vec<String> = start.to_vec();
    let mut seen: BTreeSet<String> = start.iter().cloned().collect();
    while !frontier.is_empty() {
        let imports_of = |path: &String| {
            let mut found = Vec::new();
            let info = if let Some(cached) = compiler.cached_module_info(path) {
                cached
            } else {
                let Ok(source) = compiler.read(path) else {
                    return found;
                };
                let parsed = krate_frontend::with_allocator(|alloc| {
                    let st = oxc_span::SourceType::from_path(path)
                        .unwrap_or_else(|_| oxc_span::SourceType::tsx());
                    let ret = oxc_parser::Parser::new(alloc, &source, st).parse();
                    if ret.diagnostics.has_errors() {
                        return None;
                    }
                    Some(compiler.module_info(&ret.program, &source, path))
                });
                let Some(info) = parsed else {
                    return found;
                };
                info
            };
            for r in &info.imports {
                if r.type_only
                    || krate_renderer::client::is_api_source(&r.specifier)
                        && !crate::client::is_krate_source_package(crate::client::package_name(
                            &r.specifier,
                        ))
                {
                    continue;
                }
                let Some(target) = tiers.resolve(path, &r.specifier) else {
                    continue;
                };
                let real = krate_diag::paths::canonicalize(&target)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or(target);
                if (in_node_modules(&real) && !crate::client::is_krate_package_source(tiers, &real))
                    || !crate::tiers::is_script(&real)
                    || real.ends_with(".d.ts")
                    || Path::new(&real)
                        .components()
                        .any(|c| c.as_os_str() == "dist")
                {
                    continue;
                }
                found.push(real);
            }
            found
        };
        // A page's own modules were read by then: what is left of them is
        // not worth waking the pool for.
        let read = |p: &String| compiler.cached_module_info(p).is_some();
        let discovered: Vec<String> = if frontier.len() <= 64 && frontier.iter().all(read) {
            frontier.iter().flat_map(imports_of).collect()
        } else {
            frontier.par_iter().flat_map_iter(imports_of).collect()
        };
        let mut next: Vec<String> = Vec::new();
        for real in discovered {
            if seen.insert(real.clone()) {
                next.push(real);
            }
        }
        frontier = next
            .into_par_iter()
            .filter_map(|real| {
                if compiler.tier(&real) != Tier::Krate {
                    return None;
                }
                let src = compiler.read(&real).ok()?;
                compiler.compile(&real, &src);
                Some(real)
            })
            .collect();
    }
}

/// The warning for a page whose layout wraps it in a component that needs a
/// value the build does not know: none of the page is in the HTML.
fn browser_only_page(
    page: &Page,
    set: &krate_ir::ModuleSet<'_>,
    x: &krate_ir::ir::External<'_>,
) -> Diagnostic {
    let known = |n: &str| x.slotted.iter().any(|(s, _)| *s == n);
    let missing = x
        .captures
        .iter()
        .find(|(n, v)| v.is_none() && !known(n))
        .map_or_else(|| "one of its props".to_owned(), |(n, _)| format!("`{n}`"));
    let source = set.index_of(x.module).map_or("", |i| set.get(i).source);
    let (line, col) = crate::islands::line_col(source, x.span.start);
    crate::ssr::warning(format!(
        "{} is rendered in the browser only: <{}> wraps it in a layout, and {missing} has no build-time value",
        page.route, x.name
    ))
    .with_span(x.module, line, col)
    .with_hint("give the component values the build can compute, or render it beside {children} instead of around it")
}

/// The island's props at build time, as JavaScript, when all are known:
/// the root's attributes from the IR and the captured bindings. Event
/// handlers (`onClick`, ...) and change callbacks (`onOpenChange`, ...)
/// become no-ops, as a server render never calls them; any other function
/// (a render callback, a formatter) may decide the markup, so an island
/// given one is not server-rendered. With `slots`, a capture that holds
/// markup of the page is a value with references to it (see
/// [`crate::island_slots`]).
pub(crate) fn server_props(
    island: &Island,
    x: &krate_ir::ir::External<'_>,
    slots: bool,
) -> Option<String> {
    use krate_ir::ir::PropValue;
    let mut root = Vec::new();
    // The IR has already applied spread precedence. An unresolved spread
    // remains an opaque entry and prevents a partial server render.
    let names = if island.props.iter().any(|n| n == "...") {
        x.props
            .iter()
            .map(|p| p.name)
            .filter(|n| !n.starts_with("client:") && !matches!(*n, "key" | "children"))
            .collect::<Vec<_>>()
    } else {
        island.props.iter().map(String::as_str).collect()
    };
    for name in names {
        let p = x.props.iter().rev().find(|p| p.name == name)?;
        let v = match p.value {
            PropValue::Static(js) => js.to_owned(),
            PropValue::Function if is_server_noop(name) => "() => {}".to_owned(),
            _ => return None,
        };
        root.push(format!("{}: {v}", serde_json::to_string(name).ok()?));
    }
    let mut fields = vec![format!("__props: {{{}}}", root.join(", "))];
    for name in &island.captures {
        let known = x
            .captures
            .iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| *v)
            .or_else(|| {
                // Only the Preact render places slots.
                let slotted = slots && island.tier == Tier::Preact;
                let (_, v) = x.slotted.iter().find(|(n, _)| slotted && n == name)?;
                Some(*v)
            });
        let v = match known {
            Some(v) => v,
            None if island.handler_captures.contains(name) => "() => {}",
            None => return None,
        };
        fields.push(format!("{}: {v}", serde_json::to_string(name).ok()?));
    }
    Some(format!("{{{}}}", fields.join(", ")))
}

/// React's DOM event handler props (and their `Capture` forms): a prop the
/// renderer only attaches, which a server render never calls. A callback
/// such as `onRenderItem` or `onValueChange` is not one: it may decide the
/// markup, so an island given one is not server-rendered.
fn is_event_handler(name: &str) -> bool {
    const EVENTS: &[&str] = &[
        "Abort",
        "AnimationEnd",
        "AnimationIteration",
        "AnimationStart",
        "AuxClick",
        "BeforeInput",
        "BeforeToggle",
        "Blur",
        "CanPlay",
        "CanPlayThrough",
        "Change",
        "Click",
        "Close",
        "CompositionEnd",
        "CompositionStart",
        "CompositionUpdate",
        "ContextMenu",
        "Copy",
        "Cut",
        "DoubleClick",
        "Drag",
        "DragEnd",
        "DragEnter",
        "DragExit",
        "DragLeave",
        "DragOver",
        "DragStart",
        "Drop",
        "DurationChange",
        "Emptied",
        "Encrypted",
        "Ended",
        "Error",
        "Focus",
        "FocusIn",
        "FocusOut",
        "GotPointerCapture",
        "Input",
        "Invalid",
        "KeyDown",
        "KeyPress",
        "KeyUp",
        "Load",
        "LoadedData",
        "LoadedMetadata",
        "LoadStart",
        "LostPointerCapture",
        "MouseDown",
        "MouseEnter",
        "MouseLeave",
        "MouseMove",
        "MouseOut",
        "MouseOver",
        "MouseUp",
        "Paste",
        "Pause",
        "Play",
        "Playing",
        "PointerCancel",
        "PointerDown",
        "PointerEnter",
        "PointerLeave",
        "PointerMove",
        "PointerOut",
        "PointerOver",
        "PointerUp",
        "Progress",
        "RateChange",
        "Reset",
        "Resize",
        "Scroll",
        "ScrollEnd",
        "Seeked",
        "Seeking",
        "Select",
        "Stalled",
        "Submit",
        "Suspend",
        "TimeUpdate",
        "Toggle",
        "TouchCancel",
        "TouchEnd",
        "TouchMove",
        "TouchStart",
        "TransitionCancel",
        "TransitionEnd",
        "TransitionRun",
        "TransitionStart",
        "VolumeChange",
        "Waiting",
        "Wheel",
    ];
    let Some(rest) = name.strip_prefix("on") else {
        return false;
    };
    let rest = rest.strip_suffix("Capture").unwrap_or(rest);
    EVENTS.contains(&rest)
}

/// A prop a server render never calls, so it renders with a no-op.
pub(crate) fn is_server_noop(name: &str) -> bool {
    is_event_handler(name) || is_change_callback(name)
}

/// A change callback (`onOpenChange`, `onValueChange`): it reports a new
/// value, usually into the parent's state, which React forbids during a
/// render, so a server render never calls it (as Go assumes).
fn is_change_callback(name: &str) -> bool {
    name.strip_prefix("on")
        .and_then(|r| r.strip_suffix("Change"))
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_uppercase()))
}

/// Error boundaries in the browser (`js/error-boundary.js`).
const ERROR_BOUNDARY: &str = "krate:error-boundary";
const ERROR_BOUNDARY_JS: &str = include_str!("js/error-boundary.js");

/// The boundary module, its import from the runtime split into one from each
/// module in `dist` that defines a name.
fn error_boundary_module(manifest: &RuntimeManifest, dist: &Path) -> String {
    let (head, code) = ERROR_BOUNDARY_JS
        .split_once("} from 'krate:runtime';")
        .expect("the boundary module imports from the runtime");
    let (before, names) = head.rsplit_once("import {").expect("an import statement");
    let mut out = before.to_owned();
    for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        let from = match manifest.module_of(name) {
            Some(m) => dist.join(m).to_string_lossy().into_owned(),
            None => crate::runtime_compat::SPECIFIER.to_owned(),
        };
        out.push_str(&format!("import {{ {name} }} from {from:?};\n"));
    }
    out + code
}

/// The imports of an entry whose page has error boundaries: `name` from
/// their module, and the error pages (`E0`, outermost first).
pub(crate) fn error_imports(c: &CompiledPage, name: &str) -> String {
    let mut out = format!("import {{ {name} }} from {ERROR_BOUNDARY:?};\n");
    for (i, e) in c.errors.iter().enumerate() {
        out.push_str(&format!(
            "import E{i} from {:?};\n",
            e.source.to_string_lossy()
        ));
    }
    out
}

/// The page's hydration entry: hydrates #root with its layouts and page,
/// after telling the island hosts where their entries are.
fn hydration_entry(
    c: &CompiledPage,
    island_entries: &BTreeMap<Tier, String>,
    spa: bool,
    base_path: &str,
) -> String {
    let mut out = String::new();
    let ids = c.ids.as_ref().filter(|i| !i.is_empty());
    out.push_str("import { hydrateRoot, el");
    if ids.is_some() {
        out.push_str(", krateHydrateIds");
    }
    out.push_str(" } from \"krate:client\";\n");
    if !island_entries.is_empty() {
        out.push_str("import { setIslandEntries } from \"krate:islands\";\nimport { restoreHosts } from \"krate:table-hosts\";\n");
    }
    let mut names = Vec::new();
    for (i, l) in c.page.layouts.iter().enumerate() {
        out.push_str(&format!("import L{i} from {:?};\n", l.to_string_lossy()));
        names.push(layout_ref(c, i));
    }
    out.push_str(&format!(
        "import Page from {:?};\n",
        c.page.source.to_string_lossy()
    ));
    if !c.errors.is_empty() {
        out.push_str(&error_imports(c, "ErrorBoundary"));
    }
    if spa {
        out.push_str("import { disposeNode } from 'krate:runtime';\nexport function mount() {\n");
    }
    if !island_entries.is_empty() {
        let loaders: Vec<String> = island_entries
            .iter()
            .map(|(t, url)| format!("{}: () => import({url:?})", t.as_str()))
            .collect();
        out.push_str(&format!(
            "setIslandEntries({{ {} }});\nrestoreHosts(document);\n",
            loaders.join(", ")
        ));
    }
    // The pages of a dynamic route share an entry: it reads their params
    // from the URL.
    let props = match (&c.page.pattern, &c.page.props) {
        (Some(pattern), _) => {
            out.push_str(&route_script(pattern));
            out.push_str(ROUTE_PARAMS_JS);
            out.push_str(&format!(
                "const props = {{ params: krateRouteParams({}, location.pathname, {}) }};\n",
                serde_json::to_string(pattern).unwrap_or_default(),
                serde_json::to_string(base_path).unwrap_or_default()
            ));
            "props".to_owned()
        }
        // The server puts the digest of the failure in the document.
        (None, Some(p)) if c.page.is_error_page() => {
            out.push_str(&format!(
                "const data = document.getElementById('__krate_error');\nconst props = {p};\nprops.error.digest = data ? JSON.parse(data.textContent).digest : '';\nprops.reset = props.retry = () => location.reload();\n"
            ));
            "props".to_owned()
        }
        (None, Some(p)) => p.clone(),
        (None, None) => "{}".to_owned(),
    };
    // The content below `layouts` layouts, in the error boundaries there.
    let caught = |layouts: usize, mut root: String| {
        for (i, _) in c
            .errors
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, e)| e.layouts == layouts)
        {
            root = format!("el(ErrorBoundary, {{ page: E{i}, content: () => {root} }})");
        }
        root
    };
    let mut root = caught(names.len(), format!("el(Page, {props})"));
    for (i, n) in names.iter().enumerate().rev() {
        let params = match c.layout_params.get(i) {
            Some(true) if c.page.pattern.is_some() => ", params: props.params",
            Some(true) => ", params: {}",
            _ => "",
        };
        root = caught(i, format!("el({n}, {{ children: {root}{params} }})"));
    }
    let (component, props) = if names.is_empty() && c.errors.is_empty() {
        ("Page", props.as_str())
    } else {
        out.push_str(&format!("const Root = () => {root};\n"));
        ("Root", "{}")
    };
    let call = format!("hydrateRoot({component}, {props}, \"root\")");
    match ids {
        Some(ids) => out.push_str(&format!(
            "krateHydrateIds({}, () => {call});\n",
            serde_json::to_string(ids).unwrap_or_default()
        )),
        None => out.push_str(&format!("{call};\n")),
    }
    if spa {
        out.push_str(dispose_script(&c.page));
        out.push_str("}\n");
    }
    out
}

/// Tells the runtime's router hooks the route pattern of the page
/// (`/blog/[slug]`), which useParams() matches the URL against. It is in
/// the entry of a dynamic route, not in its HTML, and the entry's dispose
/// takes it back ([`dispose_script`]).
pub(crate) fn route_script(pattern: &str) -> String {
    format!(
        "globalThis.__KRATE_ROUTE__ = {};\n",
        serde_json::to_string(pattern).unwrap_or_default()
    )
}

/// The end of an entry's mount(): what the router calls to remove the page.
pub(crate) fn dispose_script(page: &Page) -> &'static str {
    if page.pattern.is_some() {
        "return () => { delete globalThis.__KRATE_ROUTE__; disposeNode(document.getElementById('root')); };\n"
    } else {
        "return () => disposeNode(document.getElementById('root'));\n"
    }
}

/// Reads a dynamic route's params from a path (below the base path):
/// `/video/[id]` and `/video/abc/` give `{ id: "abc" }`; a catch-all gets
/// the rest of the path joined with `/`.
const ROUTE_PARAMS_JS: &str = r#"function krateRouteParams(pattern, path, base) {
  if (base && (path === base || path.startsWith(base + '/'))) path = path.slice(base.length);
  const segs = pattern.split('/').filter(Boolean);
  const parts = path.split('/').filter(Boolean).map(part => {
    try { return decodeURIComponent(part); } catch { return part; }
  });
  const out = {};
  for (let i = 0; i < segs.length; i++) {
    const m = /^\[(\[)?(\.\.\.)?([^\]]+)\]?\]$/.exec(segs[i]);
    if (!m) continue;
    if (m[2]) { out[m[3]] = parts.slice(i).join('/'); break; }
    out[m[3]] = parts[i] ?? '';
  }
  return out;
}
"#;

/// How the entry renders layout `i`: itself, or for `Layout(children)` a
/// component handing it its children.
pub(crate) fn layout_ref(c: &CompiledPage, i: usize) -> String {
    if c.layout_children.get(i).copied().unwrap_or(false) {
        format!("((p) => L{i}(p.children))")
    } else {
        format!("L{i}")
    }
}

/// The island bundle request: an entry per page and tier with the page's
/// islands of that tier. Preact islands run in the default import context
/// (React is Preact's compat layer), React islands in the `react` one.
fn island_request(
    cfg: &AppConfig,
    users: &[&CompiledPage],
    compiler: &Arc<ClientCompiler>,
    tiers: &Arc<TierAnalyzer>,
) -> BundleRequest {
    let mut req = BundleRequest::new(Platform::Browser, &cfg.root);
    req.minify = cfg.minify;
    crate::actions::add_proxies(&mut req, cfg);
    req.define = client_defines(cfg);
    req.transform = Some(Arc::new(StyleTransform {
        compiler: compiler.clone(),
    }));
    crate::client::locate_sources(&mut req, tiers);
    req.jsx_import_source = Some("react".into());
    let mut react_islands = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for tier in [Tier::Preact, Tier::React] {
        let runtime = match tier {
            Tier::Preact => ("krate:island-preact", include_str!("js/island-preact.js")),
            _ => ("krate:island-react", include_str!("js/island-react.js")),
        };
        let mut any = false;
        for c in users {
            let mut src = format!("import {{ mountWith }} from {:?};\n", runtime.0);
            let mut table: Vec<(String, String)> = Vec::new();
            for u in c.islands.iter().filter(|u| u.island.tier == tier) {
                if table.iter().any(|(id, _)| *id == u.island.id) {
                    continue;
                }
                let module = format!("krate:island/{}.tsx", u.island.id);
                if seen.insert(u.island.id.clone()) {
                    req.virtual_modules
                        .insert(module.clone(), u.island.source.clone());
                    if tier == Tier::React {
                        react_islands.insert(module.clone());
                    }
                }
                src.push_str(&format!("import I{} from {module:?};\n", table.len()));
                table.push((u.island.id.clone(), format!("I{}", table.len())));
            }
            if table.is_empty() {
                continue;
            }
            any = true;
            let entries: Vec<String> = table.iter().map(|(id, v)| format!("{id:?}: {v}")).collect();
            src.push_str(&format!(
                "const islands = {{ {} }};\nexport function mount(id, host, props) {{ return mountWith(islands[id], host, props); }}\n",
                entries.join(", ")
            ));
            let id = format!("krate:islands-entry/{}/{}", tier.as_str(), c.page.slug);
            req.virtual_modules.insert(id.clone(), src);
            req.entries.push(EntryPoint {
                name: format!("islands-{}-{}", tier.as_str(), c.page.slug),
                module: id,
            });
        }
        if any {
            req.virtual_modules
                .insert(runtime.0.into(), runtime.1.into());
            req.virtual_modules.insert(
                crate::context_keys::SPECIFIER.into(),
                crate::context_keys::SOURCE.into(),
            );
            req.virtual_modules.insert(
                PREACT_ACTION_FORMS.into(),
                include_str!("js/preact-action-forms.js").into(),
            );
            req.virtual_modules
                .extend(preact_compat_modules(&cfg.runtime_dist));
            if tier == Tier::React {
                req.virtual_modules.insert(
                    crate::react_ssr::TREE_SPECIFIER.into(),
                    crate::react_ssr::TREE_JS.into(),
                );
            }
        }
    }
    let island_runtime = island_runtime_modules(cfg);
    let runtime_shim = !island_runtime.is_empty();
    req.virtual_modules.extend(island_runtime);
    req.contexts = Some(Arc::new(IslandContexts {
        tiers: tiers.clone(),
        react_islands,
        preact: preact_alias(),
        runtime_shim,
    }));
    req
}

/// `@krate/runtime` as Preact islands import it, in the browser and in
/// their server render: the router hooks return values (the component
/// re-renders when the URL changes) and the tags are Preact components, as
/// in Go's island builds.
pub(crate) const ISLAND_RUNTIME: &str = "krate:island-runtime";
/// Server action forms of Preact islands (`js/preact-action-forms.js`).
pub(crate) const PREACT_ACTION_FORMS: &str = "krate:preact-action-forms";
/// [`ISLAND_RUNTIME`] of real-React islands: its hooks use real React's
/// store; the tags stay the runtime's.
const ISLAND_RUNTIME_REACT: &str = "krate:island-runtime-react";
const ISLAND_TAGS: &str = "krate:island-tags";

/// The virtual modules behind ISLAND_RUNTIME; empty for a runtime without
/// its React-model navigation hooks.
pub(crate) fn island_runtime_modules(cfg: &AppConfig) -> Vec<(String, String)> {
    let dist =
        krate_diag::paths::canonicalize(&cfg.runtime_dist).unwrap_or(cfg.runtime_dist.clone());
    let nav = dist.join("navigation-react.js");
    if !nav.is_file() {
        return Vec::new();
    }
    let mut src = format!(
        "export * from {:?};\nimport {{ useSyncExternalStore as __uses }} from \"react\";\nimport {{ createValueNavigationHooks as __mk }} from {:?};\nconst __h = __mk(__uses);\n",
        dist.join("index.js").to_string_lossy(),
        nav.to_string_lossy()
    );
    for n in [
        "usePathname",
        "useSearchParams",
        "useParams",
        "useRouter",
        "useSelectedLayoutSegment",
        "useSelectedLayoutSegments",
    ] {
        src.push_str(&format!("export const {n} = __h.{n};\n"));
    }
    let react = src.clone();
    src.push_str(&format!(
        "export {{ Head, Image, Link }} from {ISLAND_TAGS:?};\n"
    ));
    vec![
        (ISLAND_RUNTIME.into(), src),
        (ISLAND_RUNTIME_REACT.into(), react),
        (ISLAND_TAGS.into(), include_str!("js/island-tags.js").into()),
    ]
}

/// The page's URL path below the base path as the browser reports it: the
/// param values of a dynamic route are percent-encoded, and its template
/// has the placeholders the server fills.
fn page_pathname(page: &Page, params: &[(String, krate_ir::RouteParam)]) -> String {
    let Some(pattern) = &page.pattern else {
        return page.route.clone();
    };
    let mut out = String::new();
    for seg in pattern.split('/').filter(|s| !s.is_empty()) {
        let Some((name, _)) = route_param(seg) else {
            out.push('/');
            out.push_str(seg);
            continue;
        };
        let values = match params.iter().find(|(k, _)| k == name) {
            Some((_, krate_ir::RouteParam::One(v))) => std::slice::from_ref(v),
            Some((_, krate_ir::RouteParam::Many(v))) => v.as_slice(),
            None => &[],
        };
        for v in values.iter().filter(|v| !v.is_empty()) {
            out.push('/');
            encode_segment(v, &mut out);
        }
    }
    if out.is_empty() || page.route.ends_with('/') {
        out.push('/');
    }
    out
}

/// The fallback template of a page that depends on what its params say, on
/// a host that cannot render it.
fn template_on_static_host(page: &Page, native: bool) -> Diagnostic {
    if native {
        return Diagnostic::error(format!(
            "{} depends on what its params say, which only the running app knows: the markup of its page is made with placeholders for them",
            page.route
        ))
        .with_severity(Severity::Warning)
        .with_span(page.source.to_string_lossy(), 0, 0)
        .with_hint("read the params in client code (useParams in a component with state or handlers), or list them in generateStaticParams");
    }
    Diagnostic::error(format!(
        "{} depends on what its params say, and a static host cannot render it for a URL the build did not list: the file for those URLs has placeholders for the params, which the browser replaces only on a page with client code",
        page.route
    ))
    .with_severity(Severity::Warning)
    .with_span(page.source.to_string_lossy(), 0, 0)
    .with_hint("list the params in generateStaticParams (each becomes a page of its own), or deploy to a target that runs the site's code: node, docker, vercel, netlify or cloudflare")
}

/// The name of a `[id]`, `[...slug]` or `[[...slug]]` segment and whether
/// it takes the rest of the path.
pub(crate) fn route_param(seg: &str) -> Option<(&str, bool)> {
    let inner = seg.strip_prefix('[')?.strip_suffix(']')?;
    let inner = inner
        .strip_prefix('[')
        .and_then(|i| i.strip_suffix(']'))
        .unwrap_or(inner);
    Some(match inner.strip_prefix("...") {
        Some(name) => (name, true),
        None => (inner, false),
    })
}

/// [`krate_ir::PARAM_PLACEHOLDER`] in a URL's path and inside a JSON string
/// is marked as such, so the value gets the escaping of that place too.
const PLACEHOLDER: &str = krate_ir::PARAM_PLACEHOLDER;
const PLACEHOLDER_URL: &str = "__KRATE_PARAMURL_";
const PLACEHOLDER_JSON: &str = "__KRATE_PARAMJSON_";

/// Marks the placeholders in the props islands carry as JSON.
fn mark_json_placeholders(html: String) -> String {
    const CAP: &str = " data-krate-cap=\"";
    if !html.contains(PLACEHOLDER) || !html.contains(CAP) {
        return html;
    }
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html.as_str();
    while let Some(at) = rest.find(CAP) {
        let (before, value) = rest.split_at(at + CAP.len());
        out.push_str(before);
        let end = value.find('"').unwrap_or(value.len());
        out.push_str(&value[..end].replace(PLACEHOLDER, PLACEHOLDER_JSON));
        rest = &value[end..];
    }
    out.push_str(rest);
    out
}

/// Marks the placeholders in the attributes of head tags that are URLs.
pub(crate) fn mark_url_placeholders(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html;
    while let Some(at) = rest.find("=\"") {
        let (before, value) = rest.split_at(at + 2);
        out.push_str(before);
        let end = value.find('"').unwrap_or(value.len());
        let url = ["/", "http://", "https://"]
            .iter()
            .any(|p| value.starts_with(p));
        if url {
            out.push_str(&value[..end].replace(PLACEHOLDER, PLACEHOLDER_URL));
        } else {
            out.push_str(&value[..end]);
        }
        rest = &value[end..];
    }
    out.push_str(rest);
    out
}

/// Appends a path segment with the characters a URL's path encodes (and a
/// literal `%`) percent-encoded.
fn encode_segment(s: &str, out: &mut String) {
    use std::fmt::Write as _;
    if let Some(name) = s.strip_prefix(PLACEHOLDER) {
        out.push_str(PLACEHOLDER_URL);
        out.push_str(name);
        return;
    }
    for b in s.bytes() {
        if b <= b' ' || b >= 0x7f || b"\"#%/<>?\\^`{}".contains(&b) {
            let _ = write!(out, "%{b:02X}");
        } else {
            out.push(char::from(b));
        }
    }
}

/// The route the router hooks read while the page is built: None for a
/// dynamic page without params and for a status page (it answers any URL).
pub(crate) fn page_route(page: &Page) -> Option<krate_ir::PageRoute> {
    if (page.pattern.is_some() && page.props.is_none()) || page.is_status_page() {
        return None;
    }
    let catch_all = page
        .pattern
        .as_deref()
        .and_then(|p| route_param(p.trim_end_matches('/').rsplit('/').next()?))
        .and_then(|(name, rest)| rest.then_some(name));
    let props = page
        .props
        .as_deref()
        .and_then(|p| serde_json::from_str::<serde_json::Value>(p).ok());
    let mut params = Vec::new();
    if let Some(serde_json::Value::Object(map)) = props.as_ref().and_then(|p| p.get("params")) {
        for (k, v) in map {
            let v = match v {
                // The hooks give a catch-all as a list, none as no param.
                serde_json::Value::String(s) if catch_all == Some(k.as_str()) => {
                    if s.is_empty() {
                        continue;
                    }
                    krate_ir::RouteParam::Many(s.split('/').map(str::to_owned).collect())
                }
                serde_json::Value::String(s) => krate_ir::RouteParam::One(s.clone()),
                serde_json::Value::Array(items) => krate_ir::RouteParam::Many(
                    items
                        .iter()
                        .map(|i| i.as_str().map_or_else(|| i.to_string(), str::to_owned))
                        .collect(),
                ),
                other => krate_ir::RouteParam::One(other.to_string()),
            };
            params.push((k.clone(), v));
        }
    }
    Some(krate_ir::PageRoute {
        pathname: page_pathname(page, &params),
        params,
        prerendered: false,
    })
}

/// The page a build-time island render is for, as the runtime reads it
/// (`globalThis.__KRATE_PRERENDER__`), so usePathname() is the page's path;
/// None for a dynamic page without params.
pub(crate) fn prerender_nav(page: &Page) -> Option<String> {
    if page.pattern.is_some() && page.props.is_none() {
        return None;
    }
    let params = page_route(page).map(|r| r.params).unwrap_or_default();
    let mut nav = serde_json::json!({ "pathname": page_pathname(page, &params) });
    if let Some(p) = &page.pattern {
        nav["route"] = serde_json::json!(p);
    }
    Some(nav.to_string())
}

/// The import contexts of the island bundle.
struct IslandContexts {
    tiers: Arc<TierAnalyzer>,
    /// The island modules of React islands.
    react_islands: BTreeSet<String>,
    preact: Vec<(String, String)>,
    /// `@krate/runtime` resolves to ISLAND_RUNTIME in Preact islands.
    runtime_shim: bool,
}

impl crate::bundler::ImportContexts for IslandContexts {
    fn context_of_virtual(&self, id: &str) -> Option<String> {
        (id.starts_with("krate:islands-entry/react/")
            || id == "krate:island-react"
            || id == ISLAND_RUNTIME_REACT
            || id == crate::react_ssr::TREE_SPECIFIER
            || self.react_islands.contains(id))
        .then(|| "react".to_owned())
    }

    fn alias(&self, ctx: Option<&str>, spec: &str) -> Option<String> {
        // Both kinds of island read the router hooks as values (Go's
        // routerHooksPlugin), each through its own React.
        if self.runtime_shim && spec == "@krate/runtime" {
            return Some(
                if ctx.is_some() {
                    ISLAND_RUNTIME_REACT
                } else {
                    ISLAND_RUNTIME
                }
                .into(),
            );
        }
        if ctx.is_some() {
            return None;
        }
        let mut best: Option<&(String, String)> = None;
        for a in &self.preact {
            let hit = spec == a.0
                || spec
                    .strip_prefix(a.0.as_str())
                    .is_some_and(|r| r.starts_with('/'));
            if hit && best.is_none_or(|b| a.0.len() > b.0.len()) {
                best = Some(a);
            }
        }
        let (from, to) = best?;
        Some(if spec == from {
            to.clone()
        } else {
            format!("{to}{}", &spec[from.len()..])
        })
    }

    fn separate(&self, _ctx: &str, path: &str) -> bool {
        self.tiers.reaches_react(path)
    }
}

/// In Krate code, what is left of React (a module that calls `jsx` from
/// react/jsx-runtime, say) is the runtime's compat layer.
pub fn krate_compat_alias() -> Vec<(String, String)> {
    [
        ("react", "@krate/runtime/react"),
        ("react-dom", "@krate/runtime/react"),
        ("react-dom/client", "@krate/runtime/react"),
        ("react/jsx-runtime", "@krate/runtime/react/jsx-runtime"),
        ("react/jsx-dev-runtime", "@krate/runtime/react/jsx-runtime"),
        ("@radix-ui/react-slot", "@krate/runtime/slot"),
    ]
    .iter()
    .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
    .collect()
}

/// `react` of Preact islands: preact/compat with the React 19 APIs it
/// lacks (or whose compat versions cannot join an async action) from
/// @krate/runtime/react-compat, as Go's reactCompatPlugin gives them. The
/// additions are functions that build the shared extras on first use, so
/// an island that calls none of them ships none of it.
pub const PREACT_REACT: &str = "krate:preact-react";
/// `react-dom` of Preact islands: preact/compat with useFormStatus,
/// useFormState and requestFormReset (Go's reactDOMHintsPlugin extras).
pub const PREACT_REACT_DOM: &str = "krate:preact-react-dom";

/// The virtual modules [`preact_alias`] names, by id, with the additions
/// from the runtime at `runtime_dist` (a self-contained module).
pub fn preact_compat_modules(runtime_dist: &Path) -> [(String, String); 2] {
    let extras_path = runtime_dist.join("react-compat.js");
    let has_discrete =
        std::fs::read_to_string(&extras_path).is_ok_and(|s| s.contains("installDiscreteEffects"));
    let extras = serde_json::to_string(&extras_path.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let module = |names: &[&str], install_discrete: bool| {
        let mut s = format!(
            "export * from \"preact/compat\";\nimport __compat from \"preact/compat\";\nimport * as __cns from \"preact/compat\";\nimport {{ options as __opts }} from \"preact\";\nimport {{ createReactCompatExtras as __mk{} }} from {extras};\n",
            if install_discrete {
                ", installDiscreteEffects as __ide"
            } else {
                ""
            },
        );
        if install_discrete {
            s.push_str("__ide(__opts);\n");
        }
        // Run createReactCompatExtras at module load so React 19 ref-as-prop
        // and form-action hooks on Preact's options.vnode are always installed.
        s.push_str("const __x = __mk(__cns, __opts);\n");
        for n in names {
            // Older runtime extras omit this hook. Preserve the compat export
            // instead of shadowing it with an undefined property.
            if *n == "useSyncExternalStore" {
                s.push_str("export const useSyncExternalStore = __x.useSyncExternalStore ?? __cns.useSyncExternalStore;\n");
            } else {
                s.push_str(&format!("export const {n} = __x.{n};\n"));
            }
        }
        s.push_str(&format!(
            "export default {{ ...__compat, {} }};\n",
            names.join(", ")
        ));
        s
    };
    [
        (
            PREACT_REACT.to_owned(),
            module(
                &[
                    "useOptimistic",
                    "useActionState",
                    "use",
                    "cache",
                    "useEffectEvent",
                    "startTransition",
                    "useTransition",
                    "useSyncExternalStore",
                ],
                has_discrete,
            ),
        ),
        (
            PREACT_REACT_DOM.to_owned(),
            module(
                &["useFormStatus", "useFormState", "requestFormReset"],
                false,
            ),
        ),
    ]
}

#[test]
fn migrate_older_extras_keep_preact_store_hook() {
    let dir = tempfile::tempdir().unwrap();
    let modules = preact_compat_modules(dir.path());
    assert!(
        modules[0]
            .1
            .contains("__x.useSyncExternalStore ?? __cns.useSyncExternalStore")
    );
}

/// React resolves to Preact's compat layer in Preact islands.
pub fn preact_alias() -> Vec<(String, String)> {
    [
        ("react", PREACT_REACT),
        ("react-dom", PREACT_REACT_DOM),
        ("react-dom/client", "preact/compat/client"),
        ("react-dom/server", "preact-render-to-string"),
        ("react/jsx-runtime", "preact/jsx-runtime"),
        ("react/jsx-dev-runtime", "preact/jsx-runtime"),
    ]
    .iter()
    .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
    .collect()
}

fn write_bundle(cfg: &AppConfig, out: &BundleOutput) -> Result<(), Vec<Diagnostic>> {
    for f in &out.files {
        write_output(cfg, &f.path, &f.contents)?;
    }
    Ok(())
}

/// Writes a file of the output, unless the directory the output goes to has
/// the same one (see [`AppConfig::published`]).
pub(crate) fn write_output(
    cfg: &AppConfig,
    path: &str,
    contents: &[u8],
) -> Result<(), Vec<Diagnostic>> {
    let there = |dir: &PathBuf| {
        let file = dir.join(path);
        std::fs::metadata(&file).is_ok_and(|m| m.len() == contents.len() as u64)
            && std::fs::read(&file).is_ok_and(|b| b == contents)
    };
    if cfg.published.as_ref().is_some_and(there) {
        return Ok(());
    }
    write_file(&cfg.out_dir.join(path), contents)
}

pub(crate) fn write_file(path: &Path, contents: &[u8]) -> Result<(), Vec<Diagnostic>> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| {
            vec![Diagnostic::error(format!(
                "cannot create {}: {e}",
                d.display()
            ))]
        })?;
    }
    std::fs::write(path, contents).map_err(|e| {
        vec![Diagnostic::error(format!(
            "cannot write {}: {e}",
            path.display()
        ))]
    })
}

/// Root-relative `url()` references in a stylesheet that name a file of
/// the site (a generated asset or a file of the public directory) moved
/// under the base path. Others may belong to another app on the host and
/// stay as written (Go: prefixCSSURLs).
pub(crate) fn prefix_css_urls(cfg: &AppConfig, css: &str) -> String {
    if cfg.base_path.is_empty() || !css.contains("url(") {
        return css.to_owned();
    }
    let mut out = String::with_capacity(css.len() + 64);
    let mut rest = css;
    while let Some(i) = rest.find("url(") {
        out.push_str(&rest[..i + 4]);
        rest = &rest[i + 4..];
        let lead = rest.len() - rest.trim_start_matches([' ', '"', '\'']).len();
        out.push_str(&rest[..lead]);
        rest = &rest[lead..];
        let end = rest.find([')', '"', '\'', ' ']).unwrap_or(rest.len());
        let url = &rest[..end];
        if url.starts_with('/') && !url.starts_with("//") && is_site_file(cfg, url) {
            out.push_str(&cfg.base_path);
        }
    }
    out.push_str(rest);
    out
}

/// Whether a root-relative URL names a generated file or a public file.
pub fn is_site_file(cfg: &AppConfig, url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    if ["/assets/", "/_krate/", "/chunks/"]
        .iter()
        .any(|p| path.starts_with(p))
    {
        return true;
    }
    let Some(public) = &cfg.public_dir else {
        return false;
    };
    let rel = path.trim_start_matches('/');
    !rel.split('/').any(|s| s == "..") && public.join(rel).is_file()
}

/// The SHA-256 of bytes, in hex.
pub(crate) fn full_hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A short content hash for file names.
pub fn content_hash(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    d.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

/// The module preloads a page's head has at most. A hundred of them share the
/// connection with the stylesheets the first paint waits for, and the browser
/// handles their responses before it paints (`fetchpriority=low` only helps
/// with the first). The boot script adds the others after the paint.
const HEAD_PRELOADS: usize = 6;

/// What every page of a build is written with.
#[derive(Clone, Copy)]
struct PageWriter<'a> {
    cfg: &'a AppConfig,
    client: &'a BundleOutput,
    islands: Option<&'a BundleOutput>,
    ssr: &'a BTreeMap<String, String>,
    names: &'a crate::scope_names::ScopeNames,
    direct: &'a crate::compact::DirectPages,
}

fn write_page(
    w: &PageWriter<'_>,
    c: &CompiledPage,
    entry_name: &str,
    css_plan: &css_plan::PlannedPageCss,
) -> Result<BuiltPage, Vec<Diagnostic>> {
    let PageWriter {
        cfg,
        client,
        islands,
        ssr,
        names,
        direct,
    } = *w;
    let entry = if !ships_entry(c) {
        None
    } else {
        Some(
            client
                .entry(entry_name)
                .ok_or_else(|| vec![Diagnostic::error(format!("no entry for {}", c.page.route))])?,
        )
    };
    let boot = entry.and_then(|_| client.entry("krate-boot"));
    let mut scripts = boot.map_or_else(Vec::new, |e| client.static_closure(&e.path));
    if let Some(e) = entry {
        for file in client.static_closure(&e.path) {
            if !scripts.contains(&file) {
                scripts.push(file);
            }
        }
    }
    let mut island_scripts = Vec::new();
    let mut island_ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut eager = Vec::new();
    let mut counts = BTreeMap::new();
    for tier in [Tier::Preact, Tier::React] {
        let Some(out) = islands else { break };
        if let Some(f) = out.entry(&format!("islands-{}-{}", tier.as_str(), c.page.slug)) {
            let mut ids: Vec<String> = Vec::new();
            for u in c.islands.iter().filter(|u| u.island.tier == tier) {
                if !ids.contains(&u.island.id) {
                    ids.push(u.island.id.clone());
                }
            }
            island_ids.insert(f.path.clone(), ids);
            let preload = c
                .islands
                .iter()
                .any(|u| u.island.tier == tier && !u.island.deferred && !u.on_error);
            for s in out.static_closure(&f.path) {
                if preload && !eager.contains(&s) {
                    eager.push(s.clone());
                }
                if !island_scripts.contains(&s) {
                    island_scripts.push(s);
                }
            }
            counts.insert(
                tier,
                c.islands.iter().filter(|u| u.island.tier == tier).count(),
            );
        }
    }
    let stylesheets = css_plan.files.clone();
    let nojs = css_plan.nojs.clone();
    let has_signals = css_plan.has_signals;
    let variant_sheets = css_plan.variant_sheets.clone();

    // Island hosts.
    // An error page is rendered as Go does, at no matching pathname.
    let route = if c.page.is_status_page() {
        ""
    } else {
        c.page.route.as_str()
    };
    let mut body = crate::links::mark(&names.apply(&c.body), route, &cfg.base_path);
    for u in &c.islands {
        if u.key.is_empty() {
            continue;
        }
        let html = ssr
            .get(&u.key)
            .map(|html| krate_renderer::devmarks::mark_call(html, &u.call));
        let attrs = if html.is_some() { " data-ssr=\"\"" } else { "" };
        let waiting = || {
            u.waiting.clone().unwrap_or_else(|| {
                u.island
                    .fallback
                    .as_deref()
                    .map(krate_diag::escape::html)
                    .unwrap_or_default()
            })
        };
        let mut identity = String::new();
        if let Some(key) = &u.react_key {
            identity.push_str(&format!(" data-key=\"{}\"", krate_diag::escape::html(key)));
        }
        if let Some(cap) = &u.cap {
            identity.push_str(&format!(
                " data-krate-cap=\"{}\"",
                cap.replace('"', "&quot;")
            ));
        }
        if let Some(props) = &u.props {
            identity.push_str(&format!(
                " data-props=\"{:x}\"",
                Sha256::digest(props.as_bytes())
            ));
        }
        if let Some(prefix) = &u.id_prefix {
            if !prefix.is_empty() {
                identity.push_str(&format!(
                    " data-id-prefix=\"{}\"",
                    krate_diag::escape::html(prefix)
                ));
            }
        } else if u.island.tier == Tier::React {
            identity.push_str(&format!(
                " data-id-prefix=\"{}\"",
                crate::react_ssr::id_prefix(c, u)
            ));
        } else if u.island.tier == Tier::Preact
            && let Some(mask) = crate::ssr::preact_id_mask_attr(c, u)
        {
            identity.push_str(&format!(
                " data-id-prefix=\"{}\"",
                krate_diag::escape::html(&mask)
            ));
        }
        crate::island_slots::fill(&mut body, &u.key, html, waiting, |inner| {
            format!(
                "<krate-island data-island=\"{}\" style=\"display:contents\"{identity}{attrs}>{inner}</krate-island>",
                u.island.id
            )
        });
    }
    if c.page.pattern.is_some() {
        body = mark_json_placeholders(body);
    }
    body = krate_renderer::table_hosts::table_hosts(body);
    let shows_code = css_plan.fonts.iter().any(|f| f.mono) && shows_code(&body);
    let fonts: Vec<FontPreload> = css_plan
        .fonts
        .iter()
        .filter(|f| shows_code || !f.mono)
        .take(cfg.fonts.limit)
        .cloned()
        .collect();

    let root_url = |s: &str| cfg.url(&format!("/{}", s.trim_start_matches('/')));
    let urls_of = |sheets: &[String]| -> Vec<String> {
        sheets
            .iter()
            .chain(&c.plugin_styles)
            .map(|s| root_url(s))
            .collect()
    };
    let style_urls = urls_of(&stylesheets);
    let mut preloads: Vec<String> = scripts
        .iter()
        .skip(1)
        .chain(&eager)
        .map(|s| root_url(s))
        .collect();
    // In a template the links load nothing until js/boot.js moves them.
    let later: String = match boot {
        Some(_) if preloads.len() > HEAD_PRELOADS => {
            let links: String = preloads
                .drain(HEAD_PRELOADS..)
                .map(|s| module_preload(&s))
                .collect();
            format!("<template data-krate-preload>{links}</template>\n")
        }
        _ => String::new(),
    };
    let script = entry.map_or_else(String::new, |e| {
        let src = |path: &str| krate_diag::escape::html_attr(&root_url(path));
        if let Some(boot) = boot {
            format!(
                "{later}<script type=\"module\" src=\"{}\" data-krate-page=\"{}\"{}></script>\n",
                src(&boot.path),
                src(&e.path),
                // Read by js/router.js; a page the build settled has none.
                if c.per_request {
                    " data-krate-varies=\"page\""
                } else if cfg.url_rules {
                    " data-krate-varies=\"url\""
                } else {
                    ""
                }
            )
        } else {
            format!(
                "<script type=\"module\" src=\"{}\"></script>\n",
                src(&e.path)
            )
        }
    });
    if c.per_request && c.holes.is_empty() {
        body = format!("<!--krate:hole:page-->{body}<!--/krate:hole:page-->");
    }
    let script = if c.loading_html.is_empty() {
        script
    } else {
        format!(
            "<template data-krate-loading>{}</template>\n{script}",
            names.apply(&c.loading_html)
        )
    };
    // Labels of scopes with a widget role get keyboard and ARIA support,
    // before the page's modules run.
    let script = if c.scope_aria {
        format!(
            "<script data-krate-boot>{}</script>\n{script}",
            scope_boot_js(&body)
        )
    } else {
        script
    };
    // CSS signals without `:has()`: the class shim (Go's compatShimHTML)
    // and, without JavaScript, the reveal-all rules.
    use krate_css::signals::StyleMode;
    let shim = |mode: StyleMode| -> String {
        match mode {
            StyleMode::Legacy => format!("<script data-krate-boot>{LEGACY_HAS_JS}</script>\n"),
            StyleMode::Hybrid => format!(
                "<script data-krate-boot>if(!(window.CSS&&CSS.supports&&CSS.supports('selector(:has(*))'))){{{LEGACY_HAS_JS}}}</script>\n"
            ),
            StyleMode::Modern => String::new(),
        }
    };
    // The fallback goes with the page's own head content (`heads[0]`),
    // which a document hook reads instead of `head`.
    let fallback = if has_signals && !nojs.is_empty() {
        format!("<noscript><style>{nojs}</style></noscript>")
    } else {
        String::new()
    };
    let head = if fallback.is_empty() {
        c.head.clone()
    } else {
        format!("{}\n{fallback}", c.head)
    };
    let heads: Vec<String> = if fallback.is_empty() {
        c.heads.clone()
    } else {
        let mut h = c.heads.clone();
        match h.first_mut() {
            Some(first) => {
                first.push('\n');
                first.push_str(&fallback);
            }
            None => h.push(fallback.clone()),
        }
        h
    };
    let render = |sheets: &[String], shim: String| -> String {
        let scripts = format!("{shim}{script}");
        let doc = Document {
            head: &head,
            heads: &heads,
            body: &body,
            stylesheets: sheets,
            fonts: &fonts,
            preloads: &preloads,
            scripts: &scripts,
        };
        let html = match &cfg.hooks {
            Some(h) => h.document(&c.page, &doc),
            None => default_document(&doc),
        };
        let html = if cfg.dev_inspect {
            krate_renderer::devmarks::finish_document(&html, &cfg.root)
        } else {
            html
        };
        let html = if cfg.minify {
            crate::html_min::minify(&html)
        } else {
            html
        };
        if direct.has(c) {
            crate::compact::count_elements(html)
        } else {
            html
        }
    };
    let html = render(
        &style_urls,
        if has_signals {
            shim(cfg.compat)
        } else {
            String::new()
        },
    );
    if !cfg
        .hooks
        .as_ref()
        .is_some_and(|h| h.defer_html(&c.page, &html))
    {
        write_file(&cfg.out_dir.join(&c.page.html_file), html.as_bytes())?;
    }
    if let Some((modern, legacy)) = &variant_sheets {
        let dir = c.page.html_file.trim_end_matches("index.html");
        let modern_html = render(&urls_of(modern), String::new());
        write_file(
            &cfg.out_dir.join(format!("{dir}index.modern.html")),
            modern_html.as_bytes(),
        )?;
        let legacy_html = render(&urls_of(legacy), shim(StyleMode::Legacy));
        write_file(
            &cfg.out_dir.join(format!("{dir}index.legacy.html")),
            legacy_html.as_bytes(),
        )?;
    }
    Ok(BuiltPage {
        route: c.page.route.clone(),
        html_file: c.page.html_file.clone(),
        scripts,
        island_scripts,
        island_ids,
        stylesheets,
        islands: counts,
        streaming: c.streaming,
        dynamic: c.dynamic,
        inputs: c.inputs.clone(),
    })
}

/// The defines of browser bundles: the public environment, an empty
/// `process.env` for any other read, and the production NODE_ENV.
fn client_defines(cfg: &AppConfig) -> Vec<(String, String)> {
    let mut defs = crate::defines::client_env(&cfg.env_defines);
    defs.insert("process.env.NODE_ENV".into(), "\"production\"".into());
    defs.into_iter().collect()
}

/// Go's LegacyHasJS: mirrors CSS-signal inputs onto class names for
/// browsers without `:has()`.
const LEGACY_HAS_JS: &str = include_str!("js/legacy-has.js");

// A standalone static tab list needs no layer management or controlled bridge.
fn scope_boot_js(body: &str) -> &'static str {
    if body.contains("data-kz=\"tabs\"")
        && !body.contains("data-kfor=")
        && !body.contains("data-kzo=")
        && body
            .split("data-kz=")
            .skip(1)
            .all(|s| s.starts_with("\"tabs\""))
    {
        include_str!("js/csstabs.js")
    } else {
        cssaria_js()
    }
}

/// The keyboard and ARIA enhancer of CSS scopes, lines joined.
fn cssaria_js() -> &'static str {
    static JS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    JS.get_or_init(|| {
        include_str!("js/cssaria.js")
            .lines()
            .map(str::trim)
            .collect::<String>()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_scopes_keep_layer_and_menu_handling() {
        let tabs = r#"<div data-kz="tabs"></div>"#;
        assert_ne!(scope_boot_js(tabs), cssaria_js());
        for extra in [r#"<div data-kz="menu"></div>"#, "data-kfor=", "data-kzo="] {
            assert_eq!(scope_boot_js(&format!("{tabs}{extra}")), cssaria_js());
        }
    }

    fn routed(pattern: Option<&str>, route: &str, params: serde_json::Value) -> Page {
        Page {
            route: route.into(),
            slug: "p".into(),
            source: "p.tsx".into(),
            layouts: Vec::new(),
            errors: Vec::new(),
            html_file: "p/index.html".into(),
            props: Some(serde_json::json!({ "params": params }).to_string()),
            pattern: pattern.map(str::to_owned),
        }
    }

    #[test]
    fn router_hooks_get_the_url_and_params_of_a_dynamic_page() {
        use krate_ir::RouteParam::{Many, One};
        let of = |pattern: &str, route: &str, params: serde_json::Value| {
            let r = page_route(&routed(Some(pattern), route, params)).unwrap();
            (r.pathname, r.params)
        };
        assert_eq!(
            of(
                "/v/[id]",
                "/v/caf\u{e9} 50%/",
                serde_json::json!({ "id": "caf\u{e9} 50%" })
            ),
            (
                "/v/caf%C3%A9%2050%25/".into(),
                vec![("id".into(), One("caf\u{e9} 50%".into()))]
            )
        );
        assert_eq!(
            of("/d/[...s]", "/d/a/b/", serde_json::json!({ "s": "a/b" })),
            (
                "/d/a/b/".into(),
                vec![("s".into(), Many(vec!["a".into(), "b".into()]))]
            )
        );
        // An optional catch-all that matched nothing is absent.
        assert_eq!(
            of("/d/[[...s]]", "/d/", serde_json::json!({ "s": "" })),
            ("/d/".into(), vec![])
        );
        // The template's placeholder is filled as a path.
        assert_eq!(
            of(
                "/v/[id]",
                "/v/[id]/",
                serde_json::json!({ "id": "__KRATE_PARAM_id__" })
            ),
            (
                "/v/__KRATE_PARAMURL_id__/".into(),
                vec![("id".into(), One("__KRATE_PARAM_id__".into()))]
            )
        );
        assert_eq!(of("/[[...s]]", "/", serde_json::json!({ "s": "" })).0, "/");
    }

    #[test]
    fn placeholders_in_island_props_are_filled_as_json() {
        let html = "<b a=\"__KRATE_PARAM_id__\">__KRATE_PARAM_id__</b><krate-island data-krate-cap=\"{&quot;id&quot;:&quot;__KRATE_PARAM_id__&quot;}\">__KRATE_PARAM_id__</krate-island>";
        assert_eq!(
            mark_json_placeholders(html.into()),
            "<b a=\"__KRATE_PARAM_id__\">__KRATE_PARAM_id__</b><krate-island data-krate-cap=\"{&quot;id&quot;:&quot;__KRATE_PARAMJSON_id__&quot;}\">__KRATE_PARAM_id__</krate-island>"
        );
    }

    #[test]
    fn only_dynamic_pages_tell_the_browser_their_route() {
        let dynamic = routed(Some("/v/[id]"), "/v/x/", serde_json::json!({ "id": "x" }));
        assert!(dispose_script(&dynamic).contains("delete globalThis.__KRATE_ROUTE__"));
        assert_eq!(
            route_script("/v/[id]"),
            "globalThis.__KRATE_ROUTE__ = \"/v/[id]\";\n"
        );
        let fixed = routed(None, "/about/", serde_json::json!({}));
        assert_eq!(
            dispose_script(&fixed),
            "return () => disposeNode(document.getElementById('root'));\n"
        );
    }

    #[test]
    fn malformed_route_segment_stays_raw() {
        let params = krate_jseval::eval(&krate_jseval::Options {
            resolve_dir: std::env::current_dir().unwrap(),
            source: format!("{ROUTE_PARAMS_JS} globalThis.__krateEvalResult = krateRouteParams('/video/[id]/[...rest]', '/video/%E0%A4%A/a%20b/c', '');"),
            ..Default::default()
        }).unwrap();
        assert_eq!(params, serde_json::json!({"id":"%E0%A4%A","rest":"a b/c"}));
    }

    #[test]
    fn json_module_preserves_proto_as_own_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.json");
        std::fs::write(&path, r#"{"nested":{"__proto__":{"label":"data"}}}"#).unwrap();
        let tiers = Arc::new(TierAnalyzer::new(Resolver::new(), Vec::new()));
        let compiler = ClientCompiler::new(tiers.clone(), BTreeSet::new(), None);
        let loader = KrateLoader {
            tiers: &tiers,
            compiler: &compiler,
        };
        let module = loader.load(path.to_str().unwrap()).unwrap();
        let result = krate_jseval::eval(&krate_jseval::Options {
            source: "import value from './input.js'; globalThis.__krateEvalResult = [Object.keys(value.nested),value.nested.label ?? null,value.nested.__proto__.label];".into(),
            resolve_dir: dir.path().into(),
            virtual_files: [(dir.path().join("input.js"), module)].into(),
            ..Default::default()
        }).unwrap();
        assert_eq!(result, serde_json::json!([["__proto__"], null, "data"]));
    }

    #[test]
    fn only_dom_event_handlers_are_stubbed() {
        for yes in [
            "onClick",
            "onClickCapture",
            "onPointerDown",
            "onKeyDown",
            "onChange",
        ] {
            assert!(is_event_handler(yes), "{yes}");
        }
        for yes in ["onValueChange", "onOpenChange", "onCheckedChange"] {
            assert!(is_change_callback(yes), "{yes}");
        }
        for no in [
            "onChange",
            "onRenderItem",
            "onRenderChange2",
            "change",
            "on",
        ] {
            assert!(!is_change_callback(no), "{no}");
        }
        for no in [
            "onRenderItem",
            "onValueChange",
            "onOpenChange",
            "once",
            "on",
            "onclick",
            "format",
        ] {
            assert!(!is_event_handler(no), "{no}");
        }
    }

    #[test]
    fn w5b_synthesized_create_effect_is_not_client_work() {
        let pure_src = r#"
export function Sparkline(props) {
  var hi = props.max || 1;
  if (hi === 0) hi = 1;
  var line = "";
  for (var i = 0; i < 3; i++) line += String(i);
  return <svg viewBox={`0 0 ${hi} 10`} data-line={line} />;
}
"#;
        let mut pure_compiled =
            krate_renderer::client::compile_module("sparkline.tsx", pure_src).unwrap();
        pure_compiled.runtime.insert("createEffect".into());
        let pure_mod = crate::client::CompiledModule {
            client: pure_compiled,
            islands: Vec::new(),
            diagnostics: Vec::new(),
        };
        assert!(!module_has_client_work(pure_src, &pure_mod));

        let effect_src = r#"
import { useEffect } from 'react';
export function Tracker() {
  useEffect(() => { console.log(1); }, []);
  return <div />;
}
"#;
        let mut effect_compiled =
            krate_renderer::client::compile_module("tracker.tsx", effect_src).unwrap();
        effect_compiled.runtime.insert("createEffect".into());
        let effect_mod = crate::client::CompiledModule {
            client: effect_compiled,
            islands: Vec::new(),
            diagnostics: Vec::new(),
        };
        assert!(module_has_client_work(effect_src, &effect_mod));
    }
}
