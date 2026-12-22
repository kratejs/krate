//! Community plugins (Go: internal/plugin's JS plugin runtime): modules
//! listed under `plugins` (and `markdown.plugins`) run their lifecycle
//! hooks in embedded QuickJS.
//!
//! A hook is called as `fn(ctx, options, krate)` and returns
//! `{ files, routes, generatedPages, html, headHTML, rawCSS, scripts,
//! metaTags }` (any of them, or a Promise of it). Plugins run in config
//! order; each sees the context as the previous one left it. Files and
//! route pages a plugin writes are kept here and published with the build
//! output, inside the output directory only.

pub mod api;
mod page;
mod pool;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use serde::{Deserialize, Serialize};

pub use page::PageRun;
pub use pool::{LogKind, Logger};

/// The hooks a community plugin can implement, in build order.
pub const HOOKS: &[&str] = &[
    "BeforeBuild",
    "GenerateRoutes",
    "AfterParse",
    "AfterMarkdownParse",
    "AfterRender",
    "AfterPage",
    "AfterBuild",
];

/// The hooks that run once per page.
pub const PAGE_HOOKS: &[&str] = &[
    "AfterParse",
    "AfterMarkdownParse",
    "AfterRender",
    "AfterPage",
];

/// A page a plugin generated (a TSX module to build as a route).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeneratedPage {
    pub path: String,
    pub route: String,
    #[serde(
        default,
        rename = "rootLayout",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub root_layout: bool,
}

/// A virtual page: static HTML written at `<path>/index.html`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Route {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct FileEntry {
    #[serde(default)]
    path: String,
    #[serde(default)]
    content: String,
}

/// The result object of a hook.
#[derive(Debug, Default, Deserialize)]
struct HookOutput {
    #[serde(default)]
    files: Vec<FileEntry>,
    #[serde(default)]
    routes: Vec<Route>,
    #[serde(default, rename = "generatedPages")]
    generated_pages: Vec<GeneratedPage>,
    #[serde(default)]
    html: Option<String>,
    #[serde(default, rename = "headHTML")]
    head_html: Option<String>,
    #[serde(default, rename = "rawCSS")]
    raw_css: Option<String>,
    #[serde(default)]
    ast: Option<serde_json::Value>,
    #[serde(default)]
    scripts: Vec<String>,
    #[serde(default, rename = "metaTags")]
    meta_tags: Vec<String>,
}

/// Context of BeforeBuild and GenerateRoutes.
#[derive(Debug, Clone, Serialize)]
pub struct BuildCtx {
    pub root: String,
    #[serde(rename = "outDir")]
    pub out_dir: String,
    pub pages: Vec<String>,
    #[serde(rename = "generatedPages")]
    pub generated_pages: Vec<GeneratedPage>,
    #[serde(rename = "devMode")]
    pub dev_mode: bool,
}

/// Context of AfterParse.
#[derive(Debug, Clone, Serialize)]
pub struct ParseCtx {
    pub page: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<serde_json::Value>,
}

/// Context of AfterMarkdownParse.
#[derive(Debug, Clone, Serialize)]
pub struct MarkdownCtx {
    pub page: String,
    pub html: String,
    pub title: String,
    pub route: String,
}

/// Context of AfterRender: the page's HTML before its layouts.
#[derive(Debug, Clone, Serialize)]
pub struct RenderCtx {
    pub page: String,
    pub html: String,
    #[serde(rename = "headHTML")]
    pub head_html: String,
    #[serde(rename = "hasJS")]
    pub has_js: bool,
    #[serde(rename = "rawCSS")]
    pub raw_css: String,
}

/// Context of AfterPage: the page with its layouts.
#[derive(Debug, Clone, Serialize)]
pub struct PageCtx {
    pub page: String,
    #[serde(rename = "outName")]
    pub out_name: String,
    pub html: String,
    #[serde(rename = "headHTML")]
    pub head_html: String,
    #[serde(rename = "hasJS")]
    pub has_js: bool,
    #[serde(rename = "isErrorPage", skip_serializing_if = "std::ops::Not::not")]
    pub is_error_page: bool,
}

/// One page in the AfterBuild context.
#[derive(Debug, Clone, Serialize)]
pub struct PageResult {
    pub page: String,
    #[serde(rename = "outName")]
    pub out_name: String,
    pub html: String,
    #[serde(rename = "headHTML")]
    pub head_html: String,
    #[serde(rename = "hasJS")]
    pub has_js: bool,
    #[serde(rename = "isErrorPage", skip_serializing_if = "std::ops::Not::not")]
    pub is_error_page: bool,
}

/// Context of AfterBuild.
#[derive(Debug, Clone, Serialize)]
pub struct BuildResultCtx {
    pub root: String,
    #[serde(rename = "outDir")]
    pub out_dir: String,
    pub pages: Vec<PageResult>,
    pub css: String,
    #[serde(rename = "devMode")]
    pub dev_mode: bool,
}

/// A hook context: how it is encoded and how a hook's result changes it.
trait HookCtx: Serialize {
    /// The pages the `krate` object lists.
    fn pages(&self) -> Vec<String>;
    /// The context JSON, with the config where Go's carried it.
    fn json(&self, _config: &str) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
    fn apply(&mut self, _out: &HookOutput) -> Result<(), String> {
        Ok(())
    }
}

/// Inserts `"config":<config>` after the first field pair of an object.
fn with_config(json: String, config: &str) -> String {
    match json.strip_suffix('}') {
        Some(body) if body.len() > 1 => format!("{body},\"config\":{config}}}"),
        _ => json,
    }
}

impl HookCtx for BuildCtx {
    fn pages(&self) -> Vec<String> {
        self.pages.clone()
    }
    fn json(&self, config: &str) -> String {
        with_config(serde_json::to_string(self).unwrap_or_default(), config)
    }
    fn apply(&mut self, out: &HookOutput) -> Result<(), String> {
        self.generated_pages
            .extend(out.generated_pages.iter().cloned());
        Ok(())
    }
}

impl HookCtx for ParseCtx {
    fn pages(&self) -> Vec<String> {
        vec![self.page.clone()]
    }
    /// An `ast` result replaces the program the next plugin sees.
    fn apply(&mut self, out: &HookOutput) -> Result<(), String> {
        if let Some(ast) = &out.ast {
            if ast.get("kind").and_then(|k| k.as_str()) != Some("Program") {
                return Err("decoding edited AST: astjson: document is not a Program".into());
            }
            self.program = Some(ast.clone());
        }
        Ok(())
    }
}

impl HookCtx for MarkdownCtx {
    fn pages(&self) -> Vec<String> {
        vec![self.page.clone()]
    }
    fn apply(&mut self, out: &HookOutput) -> Result<(), String> {
        if let Some(h) = &out.html {
            self.html.clone_from(h);
        }
        Ok(())
    }
}

impl HookCtx for RenderCtx {
    fn pages(&self) -> Vec<String> {
        vec![self.page.clone()]
    }
    fn apply(&mut self, out: &HookOutput) -> Result<(), String> {
        if let Some(h) = &out.html {
            self.html.clone_from(h);
        }
        if let Some(h) = &out.head_html {
            self.head_html.push_str(h);
        }
        if let Some(c) = &out.raw_css {
            self.raw_css.push('\n');
            self.raw_css.push_str(c);
        }
        head_injections(&mut self.head_html, &out.scripts, &out.meta_tags);
        Ok(())
    }
}

impl HookCtx for PageCtx {
    fn pages(&self) -> Vec<String> {
        vec![self.page.clone()]
    }
    fn apply(&mut self, out: &HookOutput) -> Result<(), String> {
        if let Some(h) = &out.html {
            self.html.clone_from(h);
        }
        if let Some(h) = &out.head_html {
            self.head_html.push_str(h);
        }
        head_injections(&mut self.head_html, &out.scripts, &out.meta_tags);
        Ok(())
    }
}

impl HookCtx for BuildResultCtx {
    fn pages(&self) -> Vec<String> {
        self.pages.iter().map(|p| p.page.clone()).collect()
    }
    fn json(&self, config: &str) -> String {
        with_config(serde_json::to_string(self).unwrap_or_default(), config)
    }
}

/// Plugin script URLs and meta tag attribute strings as head markup.
fn head_injections(head: &mut String, scripts: &[String], meta: &[String]) {
    for m in meta {
        head.push_str("\n<meta ");
        head.push_str(m);
        head.push('>');
    }
    for s in scripts {
        head.push_str("\n<script src=\"");
        head.push_str(s);
        head.push_str("\"></script>");
    }
}

/// Runs the community plugins of a build.
pub struct PluginHost {
    pool: pool::Pool,
    /// The hooks each module implements.
    hooks: Vec<Vec<String>>,
    config_json: String,
    /// The `krate` object's fields but `pages`, as JSON object members.
    krate_fields: String,
    out_dir: PathBuf,
    verbose: bool,
    /// Files and route pages written so far, by output path.
    files: Mutex<Vec<(String, Vec<u8>)>>,
}

impl std::fmt::Debug for PluginHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginHost")
            .field("pool", &self.pool)
            .field("hooks", &self.hooks)
            .finish_non_exhaustive()
    }
}

/// Where a plugin module's entry is: the file, or a directory's index.
pub fn resolve_module(module: &str, root: &Path) -> Result<PathBuf, String> {
    let p = if Path::new(module).is_absolute() {
        PathBuf::from(module)
    } else {
        root.join(module)
    };
    if p.is_dir() {
        for name in [
            "index.js",
            "index.mjs",
            "index.cjs",
            "index.ts",
            "index.tsx",
            "plugin.js",
            "plugin.mjs",
            "plugin.cjs",
            "plugin.ts",
            "plugin.tsx",
        ] {
            let c = p.join(name);
            if c.is_file() {
                return Ok(c);
            }
        }
        return Err(format!(
            "no plugin entry point found in directory {module} (expected index.js, index.mjs, index.cjs, index.ts, or index.tsx)"
        ));
    }
    if p.is_file() {
        return Ok(p);
    }
    Err(format!("plugin file not found at {module}"))
}

/// What a [`PluginHost`] needs to know about the build.
#[derive(Debug, Clone)]
pub struct HostOptions {
    pub root: PathBuf,
    pub out_dir: PathBuf,
    pub pages_dir: PathBuf,
    pub dev: bool,
    pub verbose: bool,
    /// The resolved config as Go's JSON.
    pub config_json: String,
    /// process.env of the plugins.
    pub env: Vec<(String, String)>,
}

/// Whether a plugin module describes a plugin compiled from Go: its factory
/// gives `runtime: "go"`, or it uses `defineGoPlugin`.
pub fn describes_go_plugin(source: &str) -> bool {
    let code: String = source
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if matches!(c, '\'' | '`') { '"' } else { c })
        .collect();
    ["runtime:\"go\"", "\"runtime\":\"go\"", "defineGoPlugin("]
        .iter()
        .any(|m| code.contains(m))
}

impl PluginHost {
    /// The host of the config's module plugins, or None when there are
    /// none. Each module is loaded once to learn its hooks; a module that
    /// fails to load is an error naming it.
    pub fn new(
        plugins: &[krate_config::PluginConfig],
        opts: HostOptions,
        logger: Logger,
    ) -> Result<Option<PluginHost>, String> {
        let mut modules = Vec::new();
        for pc in plugins.iter().filter(|p| !p.module.is_empty()) {
            let entry = resolve_module(&pc.module, &opts.root)
                .map_err(|e| format!("community plugin {:?}: {e}", pc.name))?;
            let options_json =
                krate_config::json::marshal(&krate_config::gotype::GoType::encode(&pc.options));
            modules.push(pool::Module {
                name: pc.name.clone(),
                entry,
                options_json,
            });
        }
        if modules.is_empty() {
            return Ok(None);
        }
        let str_json = |s: &Path| serde_json::to_string(&s.to_string_lossy()).unwrap_or_default();
        let krate_fields = format!(
            "\"root\":{r},\"projectRoot\":{r},\"outDir\":{o},\"pagesDir\":{p},\"devMode\":{d},\"dev\":{d},\"version\":{v},\"config\":{c}",
            r = str_json(&opts.root),
            o = str_json(&opts.out_dir),
            p = str_json(&opts.pages_dir),
            d = opts.dev,
            v = serde_json::to_string(env!("CARGO_PKG_VERSION")).unwrap_or_default(),
            c = opts.config_json,
        );
        let pool = pool::Pool::new(modules, &opts.root, opts.env.clone(), logger);
        let mut hooks = Vec::new();
        for (i, m) in pool.modules().iter().enumerate() {
            let names = pool
                .hook_names(i)
                .map_err(|e| format!("community plugin {:?}: {e}", m.name))?;
            // Its hooks are in a program this host does not run: the site
            // would be built without them and nobody would know.
            if names.is_empty()
                && std::fs::read_to_string(&m.entry).is_ok_and(|s| describes_go_plugin(&s))
            {
                return Err(format!(
                    "plugin {:?} is a Go binary plugin (runtime: \"go\"), which this version of Krate does not run; use a JavaScript or TypeScript plugin instead",
                    m.name
                ));
            }
            hooks.push(names);
        }
        Ok(Some(PluginHost {
            pool,
            hooks,
            config_json: opts.config_json,
            krate_fields,
            out_dir: opts.out_dir,
            verbose: opts.verbose,
            files: Mutex::new(Vec::new()),
        }))
    }

    /// Maps the output directory to the staged output while a build is
    /// staged (None after), so file reads see what the build is writing.
    pub fn set_staging(&self, staging: Option<PathBuf>) {
        self.pool
            .set_staging(staging.map(|s| (self.out_dir.clone(), s)));
    }

    /// Whether any plugin implements `hook`.
    pub fn has(&self, hook: &str) -> bool {
        self.hooks.iter().any(|h| h.iter().any(|n| n == hook))
    }

    /// Whether any plugin runs per page (the page cache cannot replay it).
    pub fn has_page_hooks(&self) -> bool {
        PAGE_HOOKS.iter().any(|h| self.has(h))
    }

    /// Whether a `markdown.plugins` module transforms Markdown HTML.
    pub fn has_markdown_transforms(&self) -> bool {
        self.pool.modules().iter().zip(&self.hooks).any(|(m, h)| {
            m.name.starts_with("markdown-transform-") && h.iter().any(|n| n == "AfterMarkdownParse")
        })
    }

    /// The names of the plugins, in config order.
    pub fn names(&self) -> Vec<&str> {
        self.pool
            .modules()
            .iter()
            .map(|m| m.name.as_str())
            .collect()
    }

    fn run<C: HookCtx>(
        &self,
        hook: &'static str,
        ctx: &mut C,
        only: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<(), String> {
        for (i, m) in self.pool.modules().iter().enumerate() {
            if !self.hooks[i].iter().any(|h| h == hook) {
                continue;
            }
            if only.is_some_and(|f| !f(&m.name)) {
                continue;
            }
            let start = Instant::now();
            let pages = serde_json::to_string(&ctx.pages()).unwrap_or_default();
            let input = format!(
                "{{\"ctx\":{},\"krate\":{{{},\"pages\":{pages}}}}}",
                ctx.json(&self.config_json),
                self.krate_fields
            );
            let res = self.pool.call(i, hook, input).and_then(|called| {
                let mut out: HookOutput = match called.result.as_deref() {
                    None => return Ok(()),
                    Some("null") => HookOutput::default(),
                    Some(json) => serde_json::from_str(json)
                        .map_err(|e| format!("invalid plugin result JSON: {e}"))?,
                };
                merge_effects(&mut out, called.effects);
                self.write_outputs(&out)?;
                ctx.apply(&out)
            });
            if self.verbose {
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                let tail = if res.is_err() { ", error" } else { "" };
                krate_diag::errln!(
                    "  \x1b[90m[plugin:{}]\x1b[0m {hook} \x1b[90m({ms:.1}ms{tail})\x1b[0m",
                    m.name
                );
            }
            res.map_err(|e| format!("community plugin {:?}: {e}", m.name))?;
        }
        Ok(())
    }

    pub fn before_build(&self, ctx: &mut BuildCtx) -> Result<(), String> {
        self.run("BeforeBuild", ctx, None)
    }

    pub fn generate_routes(&self, ctx: &mut BuildCtx) -> Result<(), String> {
        self.run("GenerateRoutes", ctx, None)
    }

    pub fn after_parse(&self, ctx: &mut ParseCtx) -> Result<(), String> {
        self.run("AfterParse", ctx, None)
    }

    pub fn after_markdown(&self, ctx: &mut MarkdownCtx) -> Result<(), String> {
        self.run("AfterMarkdownParse", ctx, None)
    }

    /// The `markdown.plugins` transforms alone, for docs pages.
    pub fn markdown_transforms(&self, ctx: &mut MarkdownCtx) -> Result<(), String> {
        self.run(
            "AfterMarkdownParse",
            ctx,
            Some(&|n: &str| n.starts_with("markdown-transform-")),
        )
    }

    pub fn after_render(&self, ctx: &mut RenderCtx) -> Result<(), String> {
        self.run("AfterRender", ctx, None)
    }

    pub fn after_page(&self, ctx: &mut PageCtx) -> Result<(), String> {
        self.run("AfterPage", ctx, None)
    }

    pub fn after_build(&self, ctx: &mut BuildResultCtx) -> Result<(), String> {
        self.run("AfterBuild", ctx, None)
    }

    /// Calls one serve hook of plugin `i` with Go's wire context; None
    /// when the plugin returns nothing.
    fn serve_call(
        &self,
        i: usize,
        hook: &'static str,
        ctx: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, String> {
        let input = format!(
            "{{\"ctx\":{ctx},\"krate\":{{{},\"pages\":[]}}}}",
            self.krate_fields
        );
        let called = self.pool.call(i, hook, input).map_err(|e| {
            format!(
                "community plugin {:?}: {hook}: {e}",
                self.pool.modules()[i].name
            )
        })?;
        Ok(match called.result.as_deref() {
            None | Some("null") => None,
            Some(json) => Some(
                serde_json::from_str(json).map_err(|e| format!("decoding {hook} result: {e}"))?,
            ),
        })
    }

    /// Whether a plugin implements ServeRequest or ServeResponse.
    pub fn has_serve_hooks(&self) -> bool {
        self.has("ServeRequest") || self.has("ServeResponse")
    }

    /// Go's RunServeRequest: the plugins in config order; the first one
    /// that answers other than `continue` (`respond`, `rewrite`) wins.
    pub fn serve_request(
        &self,
        ctx: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, String> {
        for i in 0..self.hooks.len() {
            if !self.hooks[i].iter().any(|h| h == "ServeRequest") {
                continue;
            }
            if let Some(res) = self.serve_call(i, "ServeRequest", ctx)? {
                let action = res.get("action").and_then(|a| a.as_str()).unwrap_or("");
                if !action.is_empty() && action != "continue" {
                    return Ok(Some(res));
                }
            }
        }
        Ok(None)
    }

    /// Go's RunServeResponse: each plugin sees the previous one's result;
    /// a result overrides only the status, headers and body it returns.
    pub fn serve_response(&self, ctx: serde_json::Value) -> Result<serde_json::Value, String> {
        let mut out = ctx;
        for i in 0..self.hooks.len() {
            if !self.hooks[i].iter().any(|h| h == "ServeResponse") {
                continue;
            }
            let Some(res) = self.serve_call(i, "ServeResponse", &out)? else {
                continue;
            };
            if let Some(st) = res.get("status").and_then(|v| v.as_i64())
                && st > 0
            {
                out["status"] = st.into();
            }
            if let Some(h) = res.get("headers").filter(|h| h.is_object()) {
                out["headers"] = h.clone();
            }
            if let Some(b) = res.get("body").and_then(|v| v.as_str())
                && !b.is_empty()
            {
                out["body"] = b.into();
            }
        }
        Ok(out)
    }

    /// The files and route pages plugins wrote since the last call, by
    /// path relative to the output directory.
    pub fn take_files(&self) -> Vec<(String, Vec<u8>)> {
        std::mem::take(&mut *self.files.lock().expect("plugin files"))
    }

    /// Checks and keeps a hook's files and route pages.
    fn write_outputs(&self, out: &HookOutput) -> Result<(), String> {
        let (max_files, max_bytes) = limits();
        if out.files.len() > max_files {
            return Err(format!(
                "plugin produced too many files ({} > {max_files}; raise KRATE_PLUGIN_MAX_FILES if intended)",
                out.files.len()
            ));
        }
        let mut kept = Vec::new();
        for f in &out.files {
            if f.content.len() > max_bytes {
                return Err(format!(
                    "plugin file {} exceeds the size limit ({} bytes; raise KRATE_PLUGIN_MAX_FILE_BYTES if intended)",
                    f.path,
                    f.content.len()
                ));
            }
            let rel = self.inside_out(&f.path).ok_or_else(|| {
                format!(
                    "plugin attempted path traversal: {} resolves outside output directory",
                    f.path
                )
            })?;
            kept.push((rel, f.content.clone().into_bytes()));
        }
        for r in &out.routes {
            let dir = r.path.trim_matches('/');
            let rel = self.inside_out(if dir.is_empty() { "." } else { dir }).ok_or_else(|| {
                format!(
                    "plugin attempted path traversal: route {} resolves outside output directory",
                    r.path
                )
            })?;
            let title = if r.title.is_empty() {
                "Krate"
            } else {
                &r.title
            };
            let html = format!(
                "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"UTF-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n<title>{}</title>\n</head>\n<body>\n<div id=\"root\">{}</div>\n</body>\n</html>\n",
                krate_diag::escape::text(title),
                r.content
            );
            let file = if rel.is_empty() {
                "index.html".to_owned()
            } else {
                format!("{rel}/index.html")
            };
            kept.push((file, html.into_bytes()));
        }
        if !kept.is_empty() {
            self.files.lock().expect("plugin files").extend(kept);
        }
        Ok(())
    }

    /// `path` joined to the output directory as Go's filepath.Join does,
    /// relative to it with `/`, or None when it leaves it.
    fn inside_out(&self, path: &str) -> Option<String> {
        let joined = api::clean(&self.out_dir.join(path.trim_start_matches(['/', '\\'])));
        let rel = joined.strip_prefix(api::clean(&self.out_dir)).ok()?;
        Some(
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
        )
    }
}

/// Folds `krate.emitFile`, `injectHead` and `injectCSS` into the result.
fn merge_effects(out: &mut HookOutput, fx: pool::Effects) {
    out.files.extend(
        fx.files
            .into_iter()
            .map(|(path, content)| FileEntry { path, content }),
    );
    if !fx.head.is_empty() {
        out.head_html
            .get_or_insert_with(String::new)
            .push_str(&fx.head.concat());
    }
    if !fx.css.is_empty() {
        let css = out.raw_css.get_or_insert_with(String::new);
        if !css.is_empty() {
            css.push('\n');
        }
        css.push_str(&fx.css.join("\n"));
    }
}

/// The per-hook output caps: KRATE_PLUGIN_MAX_FILES (10000) and
/// KRATE_PLUGIN_MAX_FILE_BYTES (64 MiB).
fn limits() -> (usize, usize) {
    let var = |k: &str, d: usize| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(d)
    };
    (
        var("KRATE_PLUGIN_MAX_FILES", 10000),
        var("KRATE_PLUGIN_MAX_FILE_BYTES", 64 << 20),
    )
}

/// A logger printing to stderr: plugin console output and warnings
/// always, `krate.log` when verbose.
pub fn stderr_logger(verbose: bool) -> Logger {
    std::sync::Arc::new(move |name, kind, line| match kind {
        LogKind::Verbose if !verbose => {}
        LogKind::Warn => krate_diag::errln!("  \x1b[33m[plugin:{name}]\x1b[0m {line}"),
        _ => krate_diag::errln!("  [plugin:{name}] {line}"),
    })
}

#[cfg(test)]
mod tests;
