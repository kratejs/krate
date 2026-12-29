//! Metadata route files (Go's metadataroutes.go): sitemap.ts, robots.ts
//! and manifest.ts return data that becomes sitemap.xml, robots.txt and
//! manifest.webmanifest; opengraph-image, twitter-image, icon and
//! apple-icon files (an ImageResponse component, or a ready-made image)
//! become images. They run once at build time, before the pages, whose
//! heads take the image URLs: an image feeds og:image, twitter:image or
//! the icon links to the pages of its URL directory and below. (Go
//! builds no icon files and leaves an icon.tsx to be a page; this follows
//! Next.js.)
//!
//! The modules run on the embedded engine with the runtime's renderers;
//! one the engine cannot run (it fetches, or needs a Node built-in) runs
//! on Node. ImageResponse is drawn by [`crate::ogimage`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use krate_diag::{Diagnostic, Severity};
use serde_json::{Map, Value, json};

use crate::ogimage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Sitemap,
    Robots,
    Manifest,
    OpenGraph,
    Twitter,
    Icon,
    AppleIcon,
}

impl Kind {
    fn stem(self) -> &'static str {
        match self {
            Kind::Sitemap => "sitemap",
            Kind::Robots => "robots",
            Kind::Manifest => "manifest",
            Kind::OpenGraph => "opengraph-image",
            Kind::Twitter => "twitter-image",
            Kind::Icon => "icon",
            Kind::AppleIcon => "apple-icon",
        }
    }

    fn of(stem: &str) -> Option<Kind> {
        Some(match stem {
            "sitemap" => Kind::Sitemap,
            "robots" => Kind::Robots,
            "manifest" => Kind::Manifest,
            "opengraph-image" => Kind::OpenGraph,
            "twitter-image" => Kind::Twitter,
            "icon" => Kind::Icon,
            "apple-icon" => Kind::AppleIcon,
            _ => return None,
        })
    }

    fn is_image(self) -> bool {
        !matches!(self, Kind::Sitemap | Kind::Robots | Kind::Manifest)
    }

    fn is_icon(self) -> bool {
        matches!(self, Kind::Icon | Kind::AppleIcon)
    }
}

/// One metadata route file.
#[derive(Debug, Clone)]
pub struct RouteFile {
    pub kind: Kind,
    pub path: PathBuf,
    /// The URL directory ("" for the root, "blog/[slug]").
    pub url_dir: String,
    /// A ready-made image, not a module.
    pub fixed: bool,
}

const STATIC_IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];
/// Icons may also be .ico and .svg files.
const STATIC_ICON_EXTS: &[&str] = &["ico", "svg"];

fn mime_of(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        _ => "image/png",
    }
}

/// Whether a file name is a metadata route (sitemap.tsx stays a page).
pub fn classify(name: &str) -> Option<(Kind, bool)> {
    let (stem, ext) = name.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    let kind = Kind::of(stem)?;
    if kind.is_image() {
        if STATIC_IMAGE_EXTS.contains(&ext.as_str())
            || (kind.is_icon() && STATIC_ICON_EXTS.contains(&ext.as_str()))
        {
            return Some((kind, true));
        }
        return matches!(ext.as_str(), "tsx" | "jsx" | "ts" | "js").then_some((kind, false));
    }
    matches!(ext.as_str(), "ts" | "js" | "mjs").then_some((kind, false))
}

/// The metadata route files under the pages directory, sorted by path.
/// Files under a parallel route slot (`@name`) are not routes.
pub fn find(pages_dir: &Path) -> Vec<RouteFile> {
    let mut out = Vec::new();
    walk(pages_dir, pages_dir, &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn walk(pages_dir: &Path, dir: &Path, out: &mut Vec<RouteFile>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if crate::routes::entry_is_dir(&e) {
            if !name.starts_with('@') && name != "node_modules" && !name.starts_with('.') {
                walk(pages_dir, &p, out);
            }
            continue;
        }
        if let Some((kind, fixed)) = classify(&name) {
            out.push(RouteFile {
                kind,
                url_dir: krate_bundler::metadata::url_dir(pages_dir, dir),
                path: p,
                fixed,
            });
        }
    }
}

/// What the metadata routes of a build produced.
#[derive(Debug, Default)]
pub struct Built {
    /// Output files by path relative to the output directory.
    pub files: Vec<(String, Vec<u8>)>,
    /// What images contribute to page metadata.
    pub meta: krate_bundler::metadata::MetaFiles,
    pub diagnostics: Vec<Diagnostic>,
    /// The kinds a metadata file wrote at the site root (a plugin or the
    /// config does not write those).
    pub root_kinds: Vec<Kind>,
}

/// What building the routes needs from the build.
pub struct Context<'a> {
    pub root: &'a Path,
    pub pages_dir: &'a Path,
    pub runtime_dist: &'a Path,
    pub base_path: &'a str,
    pub env: &'a BTreeMap<String, String>,
    pub app: &'a krate_bundler::AppConfig,
    /// The param sets of each dynamic page by its URL pattern
    /// ("blog/[slug]"), from the planned pages.
    pub page_params: &'a BTreeMap<String, Vec<Map<String, Value>>>,
}

/// Builds every metadata route file.
pub fn build(cx: &Context<'_>) -> Built {
    let mut built = Built {
        meta: krate_bundler::metadata::MetaFiles {
            pages_dir: cx.pages_dir.to_path_buf(),
            by_dir: BTreeMap::new(),
        },
        ..Built::default()
    };
    for f in find(cx.pages_dir) {
        let result = if f.fixed {
            fixed_image(cx, &f, &mut built)
        } else if f.kind.is_image() {
            image_route(cx, &f, &mut built)
        } else {
            data_route(cx, &f, &mut built)
        };
        match result {
            Ok(()) if f.url_dir.is_empty() && !f.kind.is_image() => built.root_kinds.push(f.kind),
            Ok(()) => {}
            Err(d) => built.diagnostics.push(*d),
        }
    }
    built
}

fn display(cx: &Context<'_>, p: &Path) -> String {
    p.strip_prefix(cx.root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

fn route_err(cx: &Context<'_>, f: &RouteFile, msg: String, hint: &str) -> Box<Diagnostic> {
    let mut d = Diagnostic::error(msg)
        .with_code("KR7130")
        .with_span(display(cx, &f.path), 0, 0);
    if !hint.is_empty() {
        d = d.with_hint(hint);
    }
    Box::new(d)
}

fn join_dir(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn title_case(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// Runs `body` (the statements of an async function that returns the
/// result, with the route module imported as `mod`) on the embedded
/// engine, else on Node.
fn evaluate(cx: &Context<'_>, f: &RouteFile, body: &str) -> Result<Value, String> {
    let dir = f.path.parent().unwrap_or(cx.root).to_path_buf();
    let spec = serde_json::to_string(&format!(
        "./{}",
        f.path.file_name().unwrap_or_default().to_string_lossy()
    ))
    .unwrap_or_default();
    let quick = format!(
        "import * as mod from {spec};\nimport {{ renderSitemapXML, renderRobotsTXT, renderManifestJSON }} from \"@krate/runtime/server\";\nconst run = async () => {{\n{body}\n}};\nrun().then((r) => {{ globalThis.{result} = r === undefined ? null : r; }}, (e) => {{ globalThis.{error} = String((e && e.message) || e); }});\n",
        result = krate_jseval::RESULT_GLOBAL,
        error = krate_jseval::ERROR_GLOBAL,
    );
    let resolver = cx.app.resolver.clone();
    let hook: krate_jseval::ResolveHook =
        std::sync::Arc::new(move |importer: &Path, spec: &str| {
            if spec.starts_with('.') || spec.starts_with('/') {
                return None;
            }
            let r = resolver.try_resolve(&importer.to_string_lossy(), spec)?;
            (!krate_frontend::resolve::in_node_modules(&r)).then(|| r.into())
        });
    let mut virtual_files = std::collections::HashMap::new();
    let runtime_server = cx.runtime_dist.join("metadata-routes.js");
    virtual_files.insert(
        dir.join("__krate_meta_runtime.js"),
        format!(
            "export {{ renderSitemapXML, renderRobotsTXT, renderManifestJSON }} from {:?};\nexport {{ ImageResponse, Fragment, jsx, jsxs }} from \"krate-meta-image\";\n",
            runtime_server.to_string_lossy()
        ),
    );
    virtual_files.insert(dir.join("__krate_meta_image.js"), IMAGE_MODULE.into());
    // These routes run at build time, like generateStaticParams. Resolve the
    // marker without loading the package's throwing browser entry.
    let server_only = dir.join("__krate_server_only__.js");
    virtual_files.insert(server_only.clone(), "export {};\n".into());
    let image_module = dir.join("__krate_meta_image.js");
    let runtime_module = dir.join("__krate_meta_runtime.js");
    let engine_hook: krate_jseval::ResolveHook = {
        let hook = hook.clone();
        std::sync::Arc::new(move |importer: &Path, spec: &str| match spec {
            "server-only" => Some(server_only.clone()),
            "@krate/runtime/server" | "@krate/runtime/og" => Some(runtime_module.clone()),
            "krate-meta-image"
            | "@krate/runtime/server/jsx-runtime"
            | "@krate/runtime/server/jsx-dev-runtime" => Some(image_module.clone()),
            _ => hook(importer, spec),
        })
    };
    let quick_result = krate_jseval::eval(&krate_jseval::Options {
        source: quick,
        resolve_dir: cx.root.to_path_buf(),
        sourcefile: Some(
            std::path::absolute(dir.join("__krate_meta_route.tsx"))
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .into_owned(),
        ),
        env: cx.env.clone().into_iter().collect(),
        await_jobs: true,
        node_shims: true,
        jsx_import_source: Some("@krate/runtime/server".into()),
        virtual_files,
        resolve_import: Some(engine_hook),
        ..Default::default()
    });
    let err = match quick_result {
        Ok(v) => return Ok(v),
        Err(e) => e.to_string(),
    };
    if !krate_bundler::node_eval::needs_node(&err) {
        return Err(err);
    }
    let node = krate_bundler::node_eval::NodeEval {
        root: cx.root,
        runtime_dist: cx.runtime_dist,
        tiers: None,
        env: cx.env,
        bundler: &krate_bundler::RolldownBundler,
    };
    let src = format!(
        "import * as mod from {path:?};\nimport {{ renderSitemapXML, renderRobotsTXT, renderManifestJSON }} from \"@krate/runtime/server\";\nexport default async function run() {{\n{body}\n}}\n",
        path = f.path.to_string_lossy()
    );
    // Older installed runtimes discard SVG geometry during serialization.
    // Keep both evaluators on the same build-time image format.
    let modules = [("@krate/runtime/og", IMAGE_MODULE)];
    node.run_with_modules(&dir, &src, if f.kind.is_image() { &modules } else { &[] })
        .map_err(|e| format!("{e} (after the embedded engine failed: {err})"))
}

/// The ImageResponse the build reads (the tree, not a rendered body), the
/// server JSX runtime, and the element serializer of `@krate/runtime/og`.
const IMAGE_MODULE: &str = r#"export const Fragment = Symbol.for("krate.fragment");
export function jsx(type, props, key) {
  const { children, ...rest } = props || {};
  const list = Array.isArray(children) ? children.flat(Infinity) : children != null ? [children] : [];
  return { type, props: rest, children: list };
}
export const jsxs = jsx;
export const jsxDEV = jsx;
function textOf(v) { return typeof v === "number" ? String(v) : v; }
function serialize(node, path) {
  if (node === null || node === undefined || node === false || node === true) return [];
  if (typeof node === "string" || typeof node === "number") return [{ type: "text", text: textOf(node) }];
  if (Array.isArray(node)) return node.flatMap((c, i) => serialize(c, `${path}[${i}]`));
  if (typeof node !== "object") throw new TypeError(`ImageResponse: ${path} is not an element`);
  if (typeof node.__raw === "string") throw new TypeError(`ImageResponse: ${path} is raw HTML, which is not supported`);
  const props = { ...node.props };
  const children = node.children || [];
  if (typeof node.type === "function") {
    const out = node.type({ ...props, children: children.length === 1 ? children[0] : children });
    if (out && typeof out.then === "function") throw new TypeError(`ImageResponse: ${path} is an async component; resolve its data before building the image`);
    return serialize(out, path);
  }
  if (node.type === Fragment) return serialize(children, path);
  if (typeof node.type !== "string") throw new TypeError(`ImageResponse: ${path} has an unsupported element type`);
  if (props.tw !== undefined) throw new TypeError(`ImageResponse: the tw prop is not supported (${path} <${node.type}>); use the style prop`);
  const style = { ...(typeof props.style === "object" && props.style ? props.style : {}) };
  const out = { type: "element", tag: node.type, style };
  if (/^(svg|path|circle|ellipse|rect|line|polygon|polyline|g|defs|linearGradient|radialGradient|stop|clipPath)$/.test(node.type)) {
    out.attrs = Object.fromEntries(Object.entries(props).filter(([, value]) =>
      typeof value === 'string' || typeof value === 'number'));
  }
  if (node.type === "img") {
    out.src = typeof props.src === "string" ? props.src : "";
    if (props.width !== undefined && style.width === undefined) style.width = props.width;
    if (props.height !== undefined && style.height === undefined) style.height = props.height;
    return [out];
  }
  out.children = children.flatMap((c, i) => serialize(c, `${path}>${node.type}[${i}]`));
  return [out];
}
function toBase64(data) {
  const bytes = data instanceof ArrayBuffer ? new Uint8Array(data) : new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  let s = "";
  for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
  return btoa(s);
}
export class ImageResponse {
  constructor(element, options = {}) {
    const nodes = serialize(element, "root");
    if (nodes.length !== 1) throw new TypeError("ImageResponse expects one root element");
    const spec = { width: options.width ?? 1200, height: options.height ?? 630, tree: nodes[0] };
    if (options.fonts && options.fonts.length) spec.fonts = options.fonts.map((f) => ({ name: f.name, data: toBase64(f.data), weight: f.weight, style: f.style }));
    this.__krateImage = spec;
  }
}
"#;

pub(crate) fn per_request(f: &RouteFile) -> bool {
    !f.kind.is_image()
        && !f.url_dir.contains('[')
        && std::fs::read_to_string(&f.path)
            .is_ok_and(|src| krate_frontend::graph::route::meta_route_schedule(&src) == (true, 0))
}

fn data_route(cx: &Context<'_>, f: &RouteFile, built: &mut Built) -> Result<(), Box<Diagnostic>> {
    if per_request(f) {
        return Ok(());
    }
    let (render, file) = match f.kind {
        Kind::Sitemap => ("renderSitemapXML", "sitemap.xml"),
        Kind::Robots => ("renderRobotsTXT", "robots.txt"),
        _ => ("renderManifestJSON", "manifest.webmanifest"),
    };
    let body = format!(
        "const produce = typeof mod.default === \"function\" ? mod.default : () => mod.default;\nconst out = [];\nconst add = (path, value) => out.push({{ path, body: {render}(value) }});\nif ({sitemap} && typeof mod.generateSitemaps === \"function\") {{\n  for (const item of await mod.generateSitemaps()) add(\"sitemap/\" + item.id + \".xml\", await produce({{ id: String(item.id) }}));\n}} else {{\n  add({file:?}, await produce());\n}}\nreturn out;",
        sitemap = f.kind == Kind::Sitemap
    );
    let value = evaluate(cx, f, &body).map_err(|e| {
        route_err(
            cx,
            f,
            format!(
                "running {} failed: {e}",
                f.path.file_name().unwrap_or_default().to_string_lossy()
            ),
            &format!(
                "the file runs once at build time with the project's environment; it must default-export a function (or a value) shaped like Next.js's MetadataRoute.{}",
                title_case(f.kind.stem())
            ),
        )
    })?;
    for item in value.as_array().into_iter().flatten() {
        let (Some(path), Some(body)) = (
            item.get("path").and_then(Value::as_str),
            item.get("body").and_then(Value::as_str),
        ) else {
            return Err(route_err(cx, f, "unreadable output".into(), ""));
        };
        built
            .files
            .push((join_dir(&f.url_dir, path), body.as_bytes().to_vec()));
    }
    Ok(())
}

/// The param sets an image route is built for: one empty set for a
/// static directory, else the params of the page serving the directory,
/// or the route's own generateStaticParams.
fn param_sets(cx: &Context<'_>, f: &RouteFile) -> Option<Vec<Map<String, Value>>> {
    if !f.url_dir.contains('[') {
        return Some(vec![Map::new()]);
    }
    if let Some(sets) = cx.page_params.get(&f.url_dir).filter(|s| !s.is_empty()) {
        return Some(sets.clone());
    }
    let src = std::fs::read_to_string(&f.path).ok()?;
    if !src.contains("generateStaticParams") {
        return None;
    }
    crate::static_params::evaluate(cx.app, &f.path)
        .ok()
        .filter(|s| !s.is_empty())
}

/// Fills a URL directory's params (an empty optional catch-all drops its
/// segment).
fn fill_dir(pattern: &str, params: &Map<String, Value>) -> String {
    let mut parts = Vec::new();
    for seg in pattern.split('/').filter(|s| !s.is_empty()) {
        let name = seg
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_start_matches("...");
        if seg.starts_with('[')
            && let Some(v) = params.get(name)
        {
            match v {
                Value::String(s) if !s.is_empty() => parts.push(s.clone()),
                Value::Array(a) if !a.is_empty() => {
                    parts.extend(a.iter().filter_map(Value::as_str).map(str::to_owned))
                }
                _ => {}
            }
            continue;
        }
        parts.push(seg.to_owned());
    }
    parts.join("/")
}

fn image_url(cx: &Context<'_>, rel: &str) -> String {
    format!("{}/{rel}", cx.base_path.trim_end_matches('/'))
}

fn image_route(cx: &Context<'_>, f: &RouteFile, built: &mut Built) -> Result<(), Box<Diagnostic>> {
    let name = f
        .path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let Some(sets) = param_sets(cx, f) else {
        built.diagnostics.push(
            Diagnostic::error(format!(
                "{name} is in a dynamic segment ({}) but the segment's page has no generateStaticParams, so no image was built",
                f.url_dir
            ))
            .with_code("KR7132")
            .with_severity(Severity::Warning)
            .with_span(display(cx, &f.path), 0, 0)
            .with_hint(format!(
                "export generateStaticParams from the page of {}; one image is built per entry",
                f.url_dir
            )),
        );
        return Ok(());
    };
    let body = format!(
        "const sets = {};\nconst thenable = (p) => Object.assign(Promise.resolve(p), p);\nconst out = [];\nfor (const params of sets) {{\n  const metas = typeof mod.generateImageMetadata === \"function\" ? await mod.generateImageMetadata({{ params: thenable(params) }}) : [{{}}];\n  for (const meta of metas) {{\n    const res = await mod.default({{ params: thenable(params), id: meta.id !== undefined ? thenable(String(meta.id)) : undefined }});\n    const spec = res && res.__krateImage;\n    if (!spec) throw new Error(\"the default export must return an ImageResponse\");\n    const size = meta.size || mod.size || {{}};\n    out.push({{ params, id: meta.id === undefined ? \"\" : String(meta.id), alt: meta.alt !== undefined ? meta.alt : mod.alt || \"\", width: size.width || spec.width, height: size.height || spec.height, spec }});\n  }}\n}}\nreturn out;",
        serde_json::to_string(&sets).unwrap_or_else(|_| "[]".into())
    );
    let value = evaluate(cx, f, &body).map_err(|e| {
        route_err(
            cx,
            f,
            format!("running {name} failed: {e}"),
            "the file runs once per generateStaticParams entry at build time; its default export (a function) must return new ImageResponse(<jsx />, { width, height })",
        )
    })?;
    let mut seen = Vec::new();
    for e in value.as_array().into_iter().flatten() {
        let spec_value = e.get("spec").cloned().unwrap_or(Value::Null);
        let mut spec: ogimage::Spec = serde_json::from_value(spec_value)
            .map_err(|err| route_err(cx, f, format!("unreadable image spec: {err}"), ""))?;
        if let Some(tree) = spec.tree.as_mut() {
            inline_images(cx, tree).map_err(|m| route_err(cx, f, m, ""))?;
        }
        let png = ogimage::render(&spec).map_err(|err| match err {
            ogimage::ImageError::Unsupported(_) => Box::new(
                Diagnostic::error(err.to_string())
                    .with_code("KR7131")
                    .with_span(display(cx, &f.path), 0, 0)
                    .with_hint("draw with the supported subset (see the Metadata routes guide), or pass a font with options.fonts for other characters"),
            ),
            ogimage::ImageError::Other(m) => {
                route_err(cx, f, format!("drawing the image failed: {m}"), "")
            }
        })?;
        let mut file = f.kind.stem().to_owned();
        if let Some(id) = e
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            file = format!("{file}-{id}");
        }
        let params = e
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        built.files.push((
            join_dir(&fill_dir(&f.url_dir, &params), &format!("{file}.png")),
            png,
        ));
        let url = image_url(cx, &join_dir(&f.url_dir, &format!("{file}.png")));
        if !seen.contains(&url) {
            seen.push(url.clone());
            let mut r = json!({"url": url, "type": "image/png"});
            for k in ["width", "height"] {
                if let Some(n) = e.get(k).and_then(Value::as_i64).filter(|n| *n != 0) {
                    r[k] = n.into();
                }
            }
            if let Some(alt) = e
                .get("alt")
                .and_then(Value::as_str)
                .filter(|a| !a.is_empty())
            {
                r["alt"] = alt.into();
            }
            add_image(built, &f.url_dir, f.kind, r);
        }
    }
    Ok(())
}

/// Replaces each `<img>` src (a file under public/ or the project, or an
/// http(s) URL) with a data: URI, as the runtime's inlineImages does.
fn inline_images(cx: &Context<'_>, n: &mut ogimage::SpecNode) -> Result<(), String> {
    if n.kind != "element" {
        return Ok(());
    }
    if n.tag == "img" && !n.src.is_empty() && !n.src.starts_with("data:") {
        let src = n.src.clone();
        let ext = src
            .split(['?', '#'])
            .next()
            .and_then(|p| p.rsplit_once('.'))
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_else(|| "png".into());
        let mime = mime_of(&ext);
        let (mime, bytes) = if src.starts_with("http://") || src.starts_with("https://") {
            let (status, body) =
                crate::net::get(&src, "krate", std::time::Duration::from_secs(30), 32 << 20)
                    .map_err(|e| format!("ImageResponse: {src}: {e}"))?;
            if !(200..300).contains(&status) {
                return Err(format!("ImageResponse: {src} answered {status}"));
            }
            (mime.to_owned(), body)
        } else {
            let rel = src.trim_start_matches('/');
            let found = [
                cx.root.join("public").join(rel),
                cx.root.join(rel),
                PathBuf::from(&src),
            ]
            .into_iter()
            .find_map(|p| std::fs::read(p).ok());
            let Some(bytes) = found else {
                return Err(format!(
                    "ImageResponse: cannot find the image {src} (looked in public/ and the project root)"
                ));
            };
            (mime.to_owned(), bytes)
        };
        n.src = format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
    }
    for c in &mut n.children {
        inline_images(cx, c)?;
    }
    Ok(())
}

/// Records an image for the pages of `dir`: an Open Graph or Twitter
/// image, or an icon (Next.js's `<link rel="icon">` and
/// `apple-touch-icon` with type and sizes).
fn add_image(built: &mut Built, dir: &str, kind: Kind, image: Value) {
    let (key, list) = match kind {
        Kind::OpenGraph => ("openGraph", "images"),
        Kind::Twitter => ("twitter", "images"),
        Kind::Icon => ("icons", "icon"),
        _ => ("icons", "apple"),
    };
    let image = if kind.is_icon() {
        let mut icon = json!({"url": image["url"], "type": image["type"]});
        match (image.get("width"), image.get("height")) {
            (Some(w), Some(h)) => icon["sizes"] = format!("{w}x{h}").into(),
            _ if image["type"] == "image/svg+xml" => icon["sizes"] = "any".into(),
            _ => {}
        }
        icon
    } else {
        image
    };
    let entry = built.meta.by_dir.entry(dir.to_owned()).or_default();
    let section = entry.entry(key).or_insert_with(|| json!({}));
    let items = section
        .as_object_mut()
        .expect("a metadata section")
        .entry(list)
        .or_insert_with(|| json!([]));
    if let Value::Array(items) = items {
        items.push(image);
    }
}

fn fixed_image(cx: &Context<'_>, f: &RouteFile, built: &mut Built) -> Result<(), Box<Diagnostic>> {
    let ext = f
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if f.url_dir.contains('[') {
        return Err(route_err(
            cx,
            f,
            "a static image cannot be in a dynamic segment".into(),
            &format!("use an {}.tsx that returns an ImageResponse", f.kind.stem()),
        ));
    }
    let data = std::fs::read(&f.path)
        .map_err(|e| route_err(cx, f, format!("cannot read the image: {e}"), ""))?;
    let rel = join_dir(&f.url_dir, &format!("{}.{ext}", f.kind.stem()));
    let mut r = json!({"url": image_url(cx, &rel), "type": mime_of(&ext)});
    if let Ok(dims) = image::ImageReader::new(std::io::Cursor::new(&data))
        .with_guessed_format()
        .map_err(|_| ())
        .and_then(|r| r.into_dimensions().map_err(|_| ()))
    {
        r["width"] = dims.0.into();
        r["height"] = dims.1.into();
    }
    if let Ok(alt) = std::fs::read_to_string(f.path.with_extension("alt.txt")) {
        let alt = alt.trim();
        if !alt.is_empty() {
            r["alt"] = alt.into();
        }
    }
    built.files.push((rel, data));
    add_image(built, &f.url_dir, f.kind, r);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_metadata_files() {
        assert_eq!(classify("sitemap.ts"), Some((Kind::Sitemap, false)));
        assert_eq!(classify("sitemap.tsx"), None);
        assert_eq!(classify("robots.mjs"), Some((Kind::Robots, false)));
        assert_eq!(
            classify("opengraph-image.PNG"),
            Some((Kind::OpenGraph, true))
        );
        assert_eq!(classify("twitter-image.tsx"), Some((Kind::Twitter, false)));
        assert_eq!(classify("icon.tsx"), Some((Kind::Icon, false)));
        assert_eq!(classify("apple-icon.png"), Some((Kind::AppleIcon, true)));
        assert_eq!(classify("icon.svg"), Some((Kind::Icon, true)));
        assert_eq!(classify("opengraph-image.svg"), None);
    }

    #[test]
    fn fills_directory_params() {
        let mut p = Map::new();
        p.insert("slug".into(), "alpha".into());
        assert_eq!(fill_dir("blog/[slug]", &p), "blog/alpha");
        assert_eq!(
            fill_dir("docs/[[...rest]]", &Map::new()),
            "docs/[[...rest]]"
        );
        let mut p = Map::new();
        p.insert("rest".into(), json!([]));
        assert_eq!(fill_dir("docs/[[...rest]]", &p), "docs");
    }
}
