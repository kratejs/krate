//! Deploy adapters (Go: internal/deploy): host files written next to a
//! built site so it can be dropped onto a host without manual setup.
//!
//! - netlify, cloudflare: `_redirects` and `_headers` in the output;
//! - vercel: `vercel.json` at the project root;
//! - gh-pages: `.nojekyll` and a root `404.html`;
//! - docker: a multi-stage `Dockerfile` (and `.dockerignore`) whose image
//!   runs `krate start`;
//! - node: the portable Node server `.krate/server/server.mjs` (the
//!   build also still runs with `krate start`);
//! - vercel, netlify, cloudflare with server features: the portable
//!   server as the platform's function (see [`server`]).
//!
//! Content-hashed assets get an immutable Cache-Control rule ahead of the
//! user's header rules, which win for the files they cover.

mod immutable;
pub mod server;
pub mod trace;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::static_routes::StaticRoute;
use krate_config::{Config, HeaderRule};

pub use immutable::{IMMUTABLE_CACHE_CONTROL, hashed_assets, is_hashed_asset};

/// The supported targets.
pub const TARGETS: &[&str] = &[
    "netlify",
    "vercel",
    "cloudflare",
    "gh-pages",
    "docker",
    "node",
];

/// Cloudflare Pages reads at most this many `_headers` rules.
const CLOUDFLARE_MAX_HEADER_RULES: usize = 100;

const VERCEL_SCHEMA: &str = "https://openapi.vercel.sh/vercel.json";

/// Rejects a target no adapter handles.
pub fn check_target(target: &str) -> Result<(), String> {
    if TARGETS.contains(&target) {
        return Ok(());
    }
    Err(format!(
        "unknown deploy target {target:?} (want one of: {}; set it with --target or deploy.target in the config)",
        TARGETS.join(", ")
    ))
}

/// The server-side features a built site uses (a static host runs none
/// of them).
pub fn server_features(out_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(text) = std::fs::read_to_string(out_dir.join(".krate/manifest.json")) else {
        return out;
    };
    let Ok(m) = serde_json::from_str::<serde_json::Value>(&text) else {
        return out;
    };
    let non_empty = |k: &str| {
        m.get(k)
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty())
    };
    let request_time = m
        .get("pages")
        .and_then(|p| p.as_array())
        .into_iter()
        .flatten()
        .chain(
            m.get("templates")
                .and_then(|p| p.as_array())
                .into_iter()
                .flatten(),
        )
        .any(|p| {
            p.get("mode")
                .and_then(|v| v.as_str())
                .is_some_and(|mode| mode != "ssg")
        });
    if request_time || non_empty("serverBundles") {
        out.push("SSR/ISR/streaming pages".into());
    }
    if non_empty("apiRoutes") {
        out.push("API routes".into());
    }
    if non_empty("actions") {
        out.push("server actions".into());
    }
    if m.get("middleware").is_some_and(|v| !v.is_null()) {
        out.push("middleware".into());
    }
    out
}

/// Whether the build made a Rust API host.
fn has_rust_api(root: &Path) -> bool {
    crate::rustapi::manifest_path(root, crate::rustapi::Profile::Release).is_file()
}

/// The server features of a built project: those of its output and the
/// compiled API hosts, which are not in the output.
pub fn project_features(root: &Path, out_dir: &Path) -> Vec<String> {
    let mut out = server_features(out_dir);
    if crate::goapi::manifest_path(root).is_file() {
        out.push("Go API routes".into());
    }
    if has_rust_api(root) {
        out.push("Rust API routes".into());
    }
    out
}

/// Whether a deploy to `target` needs the server: node always, the
/// platforms when the site has server features (unless --static-only).
pub fn wants_server(target: &str, features: &[String], static_only: bool) -> bool {
    target == "node"
        || (!static_only
            && !features.is_empty()
            && matches!(target, "vercel" | "netlify" | "cloudflare"))
}

/// Whether a build for `target` ends up on a host that runs none of the
/// site's code: GitHub Pages, a static-only deploy, and a platform whose
/// function cannot take this project.
pub fn is_static_host(target: &str, cfg: &Config, static_only: bool) -> bool {
    match target {
        "gh-pages" => true,
        "vercel" | "netlify" | "cloudflare" => {
            static_only || !server::problems(cfg, target).is_empty()
        }
        _ => false,
    }
}

/// Writes the adapter files of `target` for a built site and returns
/// their paths.
pub fn emit(
    target: &str,
    cfg: &Config,
    root: &Path,
    out_dir: &Path,
    static_only: bool,
) -> Result<Vec<PathBuf>, String> {
    if !out_dir.is_dir() {
        return Err(format!(
            "output directory {:?} not found; run `krate build` first",
            out_dir.display().to_string()
        ));
    }
    match target {
        "docker" => return emit_docker(cfg, root, out_dir),
        "node" => {
            let mut files = emit_node(cfg, root, out_dir)?;
            let mut cfg = cfg.clone();
            let headers = static_route_header_rules(out_dir, &load_static_routes(out_dir));
            cfg.headers.splice(..0, headers);
            let plan = server::build_server_bundle(root, &cfg, out_dir, "node")?;
            for w in &plan.warnings {
                krate_diag::errln!("! warning: {w}");
            }
            files.insert(0, plan.bundle);
            return Ok(files);
        }
        _ => {}
    }
    let static_routes = load_static_routes(out_dir);
    let mut auto = immutable::rules(cfg, out_dir);
    let sr_headers = static_route_header_rules(out_dir, &static_routes);
    if !sr_headers.is_empty() {
        let mut rules = sr_headers;
        rules.append(&mut auto.rules);
        auto.rules = rules;
    }
    if target == "cloudflare" {
        auto = auto.capped(out_dir, cfg.headers.len(), CLOUDFLARE_MAX_HEADER_RULES);
    }
    let mut cfg = cfg.clone();
    let sr_rewrites = static_route_rewrites(&static_routes);
    if !sr_rewrites.is_empty() {
        let mut rw = sr_rewrites;
        rw.extend(cfg.rewrites.iter().cloned());
        cfg.rewrites = rw;
    }
    let features = project_features(root, out_dir);
    if wants_server(target, &features, static_only) {
        let mut plan = server::build_server_bundle(root, &cfg, out_dir, target)?;
        let files = server::emit_server(&cfg, root, out_dir, &mut plan, &auto)?;
        for w in &plan.warnings {
            krate_diag::errln!("! warning: {w}");
        }
        return Ok(files);
    }
    if !features.is_empty() && !static_only {
        return Err(format!(
            "this project uses server features ({}) that the {target} target cannot run: the deployed site would be an empty shell for them. Deploy with `krate deploy --target docker`, `--target node`, vercel, netlify or cloudflare (they run the server), or pass --static-only to publish only the static pages",
            features.join(", ")
        ));
    }
    // Server-only output never goes to a static host. The file list of
    // the build (`publish.json`, no server data) stays: the next build
    // recognises its own output by it and replaces it.
    let internal = out_dir.join(".krate");
    if let Ok(rd) = std::fs::read_dir(&internal) {
        for e in rd.flatten() {
            if e.file_name() == "publish.json" {
                continue;
            }
            let p = e.path();
            let res = if e.file_type().is_ok_and(|t| t.is_dir()) {
                std::fs::remove_dir_all(&p)
            } else {
                std::fs::remove_file(&p)
            };
            res.map_err(|err| format!("removing server-only artifacts {}: {err}", p.display()))?;
        }
    }
    match target {
        "netlify" | "cloudflare" => {
            let mut files = emit_redirects(&cfg, out_dir)?;
            files.extend(emit_headers(&cfg, out_dir, &auto)?);
            Ok(files)
        }
        "vercel" => emit_vercel(&cfg, root, out_dir, &auto),
        "gh-pages" => emit_github_pages(out_dir),
        _ => Err(format!(
            "unknown deploy target {target:?} (want one of: {})",
            TARGETS.join(", ")
        )),
    }
}

/// A redirect rule's base path: none for `basePath: false`.
fn rule_base<'b>(base: &'b str, r: &krate_config::Redirect) -> &'b str {
    if r.in_base_path() { base } else { "" }
}

/// Go's sitepath.Join: the base path before a root-relative URL.
fn site_join(base: &str, u: &str) -> String {
    if base.is_empty() || !u.starts_with('/') || u.starts_with("//") {
        u.to_owned()
    } else {
        format!("{base}{u}")
    }
}

fn write_atomic(p: &Path, data: &[u8]) -> Result<(), String> {
    crate::precompress::write_atomic(p, data).map_err(|e| {
        format!(
            "writing {}: {e}",
            p.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        )
    })
}

fn emit_redirects(cfg: &Config, out_dir: &Path) -> Result<Vec<PathBuf>, String> {
    if cfg.redirects.is_empty() && cfg.rewrites.is_empty() {
        return Ok(Vec::new());
    }
    let base = cfg.base_url_path();
    let mut b = String::new();
    for r in &cfg.redirects {
        if !r.has.is_empty() || !r.missing.is_empty() {
            let _ = writeln!(
                b,
                "# skipped {}: has/missing conditions need a server (use --target node/docker or Vercel)",
                r.source
            );
            continue;
        }
        if r.source.contains('(') {
            let _ = writeln!(
                b,
                "# skipped {}: _redirects cannot express a regex parameter (krate start, --target node/docker and Vercel support it)",
                r.source
            );
            continue;
        }
        let (mut src, mut dst) = translate_rule(&r.source, &r.destination, false);
        let rb = rule_base(&base, r);
        if !rb.is_empty() {
            src = site_join(rb, &src);
            dst = site_join(rb, &dst);
        }
        let _ = writeln!(b, "{src}\t{dst}\t{}", r.status());
    }
    for r in &cfg.rewrites {
        if !r.has.is_empty() || !r.missing.is_empty() {
            let _ = writeln!(
                b,
                "# skipped {}: has/missing conditions need a server (use --target node/docker or Vercel)",
                r.source
            );
            continue;
        }
        if r.source.contains('(') {
            let _ = writeln!(
                b,
                "# skipped {}: _redirects cannot express a regex parameter (krate start, --target node/docker and Vercel support it)",
                r.source
            );
            continue;
        }
        let (src, dst) = translate_rule(&r.source, &r.destination, false);
        let _ = writeln!(
            b,
            "{}\t{}\t200",
            site_join(&base, &src),
            site_join(&base, &dst)
        );
    }
    let p = out_dir.join("_redirects");
    write_atomic(&p, b.as_bytes())?;
    Ok(vec![p])
}

/// The header rules: krate's ahead of the user's.
fn with_immutable(cfg: &Config, auto: &immutable::AutoHeaders) -> Vec<HeaderRule> {
    let mut out = auto.rules.clone();
    out.extend(cfg.headers.iter().cloned());
    out
}

fn sorted_headers(r: &HeaderRule) -> Vec<(String, String)> {
    let mut hs: Vec<(String, String)> = r
        .headers
        .0
        .as_ref()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    hs.sort();
    hs
}

fn emit_headers(
    cfg: &Config,
    out_dir: &Path,
    auto: &immutable::AutoHeaders,
) -> Result<Vec<PathBuf>, String> {
    let rules = with_immutable(cfg, auto);
    if rules.is_empty() {
        return Ok(Vec::new());
    }
    let base = cfg.base_url_path();
    let mut b = String::new();
    if auto.omitted > 0 {
        let _ = writeln!(
            b,
            "# {} hashed assets are not listed here: Cloudflare Pages reads at most {CLOUDFLARE_MAX_HEADER_RULES} rules.\n",
            auto.omitted
        );
    }
    for rule in &rules {
        let headers = sorted_headers(rule);
        if rule.source.is_empty() || headers.is_empty() {
            continue;
        }
        if !rule.has.is_empty() || !rule.missing.is_empty() {
            let _ = writeln!(
                b,
                "# skipped {}: has/missing conditions need a server (use --target node/docker or Vercel)\n",
                rule.source
            );
            continue;
        }
        b.push_str(&site_join(&base, &rule.source));
        b.push('\n');
        for (k, v) in headers {
            let _ = writeln!(b, "  {k}: {v}");
        }
        b.push('\n');
    }
    if b.is_empty() {
        return Ok(Vec::new());
    }
    let p = out_dir.join("_headers");
    write_atomic(&p, b.as_bytes())?;
    Ok(vec![p])
}

/// A Krate rule pattern in a host's syntax: a trailing `/*` or `:name*`
/// is the rest of the path, `/*` with `:splat` on Netlify and Cloudflare,
/// `:path*` on Vercel.
pub fn translate_rule(source: &str, dest: &str, vercel: bool) -> (String, String) {
    let token = if vercel { ":path*" } else { ":splat" };
    let mut source = source.to_owned();
    let mut dest = dest.to_owned();
    if let Some(base) = source.strip_suffix("/*").map(str::to_owned) {
        dest = dest.replace(":splat", token);
        if vercel {
            source = format!("{base}/:path*");
        }
    } else {
        let mut segs: Vec<String> = source.split('/').map(str::to_owned).collect();
        let last = segs.last().cloned().unwrap_or_default();
        if last.starts_with(':') && last.ends_with('*') && !vercel {
            let name = last[1..last.len() - 1].to_owned();
            dest = dest.replace(&format!(":{name}"), ":splat");
            if let Some(l) = segs.last_mut() {
                *l = "*".into();
            }
            source = segs.join("/");
        }
    }
    (source, dest)
}

fn escape_vercel_path(p: &str) -> String {
    let mut b = String::with_capacity(p.len());
    for c in p.chars() {
        if "(){}+?:*".contains(c) {
            b.push('\\');
        }
        b.push(c);
    }
    b
}

fn conditions(c: &[krate_config::RouteCondition]) -> serde_json::Value {
    serde_json::Value::Array(
        c.iter()
            .map(|c| {
                let mut m = serde_json::Map::new();
                m.insert("type".into(), c.type_.clone().into());
                if !c.key.is_empty() {
                    m.insert("key".into(), c.key.clone().into());
                }
                if !c.value.is_empty() {
                    m.insert("value".into(), c.value.clone().into());
                }
                serde_json::Value::Object(m)
            })
            .collect(),
    )
}

fn emit_vercel(
    cfg: &Config,
    root: &Path,
    out_dir: &Path,
    auto: &immutable::AutoHeaders,
) -> Result<Vec<PathBuf>, String> {
    use serde_json::{Map, Value, json};
    let base = cfg.base_url_path();
    // Keys in Go's json.Marshal order of a map: sorted.
    let mut doc: BTreeMap<String, Value> = BTreeMap::new();
    doc.insert("$schema".into(), VERCEL_SCHEMA.into());
    if let Ok(rel) = out_dir.strip_prefix(root) {
        let rel = crate::check::site_rel(rel);
        doc.insert(
            "outputDirectory".into(),
            if rel.is_empty() {
                ".".into()
            } else {
                rel.into()
            },
        );
    }
    if !cfg.redirects.is_empty() {
        let rs: Vec<Value> = cfg
            .redirects
            .iter()
            .map(|r| {
                let (src, dst) = translate_rule(&r.source, &r.destination, true);
                let rb = rule_base(&base, r);
                let mut m = Map::new();
                m.insert("source".into(), site_join(rb, &src).into());
                m.insert("destination".into(), site_join(rb, &dst).into());
                if r.status_code != 0 {
                    m.insert("statusCode".into(), r.status_code.into());
                } else {
                    m.insert("permanent".into(), r.permanent.into());
                }
                if !r.has.is_empty() {
                    m.insert("has".into(), conditions(&r.has));
                }
                if !r.missing.is_empty() {
                    m.insert("missing".into(), conditions(&r.missing));
                }
                Value::Object(m)
            })
            .collect();
        doc.insert("redirects".into(), Value::Array(rs));
    }
    if !cfg.rewrites.is_empty() {
        let rw: Vec<Value> = cfg
            .rewrites
            .iter()
            .map(|r| {
                let (src, dst) = translate_rule(&r.source, &r.destination, true);
                let mut m = Map::new();
                m.insert("source".into(), site_join(&base, &src).into());
                m.insert("destination".into(), site_join(&base, &dst).into());
                if !r.has.is_empty() {
                    m.insert("has".into(), conditions(&r.has));
                }
                if !r.missing.is_empty() {
                    m.insert("missing".into(), conditions(&r.missing));
                }
                Value::Object(m)
            })
            .collect();
        doc.insert("rewrites".into(), Value::Array(rw));
    }
    if cfg.redirects.is_empty() && cfg.rewrites.is_empty() {
        doc.insert("cleanUrls".into(), true.into());
    }
    let opts = cfg.deploy.options.0.clone().unwrap_or_default();
    if let Some(v) = opts.get("cleanUrls") {
        doc.insert("cleanUrls".into(), v.eq_ignore_ascii_case("true").into());
    }
    if cfg.trailing_slash_mode() == "never" {
        doc.insert("trailingSlash".into(), false.into());
    } else if cfg.trailing_slash == "always" {
        doc.insert("trailingSlash".into(), true.into());
    }
    if let Some(v) = opts.get("trailingSlash") {
        doc.insert(
            "trailingSlash".into(),
            v.eq_ignore_ascii_case("true").into(),
        );
    }
    let rules: Vec<Value> = with_immutable(cfg, auto)
        .iter()
        .filter_map(|r| {
            let hs = sorted_headers(r);
            if r.source.is_empty() || hs.is_empty() {
                return None;
            }
            let (mut src, _) = translate_rule(&r.source, "", true);
            if !r.source.ends_with('*') {
                src = escape_vercel_path(&src);
            }
            Some(json!({
                "source": site_join(&base, &src),
                "headers": hs.into_iter().map(|(k, v)| json!({"key": k, "value": v})).collect::<Vec<_>>(),
            }))
        })
        .collect();
    if !rules.is_empty() {
        doc.insert("headers".into(), Value::Array(rules));
    }
    let p = root.join("vercel.json");
    if let Ok(existing) = std::fs::read_to_string(&p) {
        let ours = serde_json::from_str::<Value>(&existing)
            .ok()
            .and_then(|v| {
                v.get("$schema")
                    .and_then(|s| s.as_str())
                    .map(|s| s == VERCEL_SCHEMA)
            })
            .unwrap_or(false);
        if !ours {
            return Err(format!(
                "{} already exists and was not generated by krate; merge the redirects/headers by hand or remove it, then re-run `krate deploy --target vercel`",
                p.display()
            ));
        }
    }
    let mut text = go_indent_json(&doc);
    text.push('\n');
    write_atomic(&p, text.as_bytes())?;
    if root != out_dir {
        let _ = std::fs::remove_file(out_dir.join("vercel.json"));
    }
    Ok(vec![p])
}

/// JSON with two-space indentation and object keys in order, as Go's
/// json.MarshalIndent writes it (HTML characters escaped).
fn go_indent_json(doc: &BTreeMap<String, serde_json::Value>) -> String {
    let v = serde_json::to_value(doc).unwrap_or_default();
    let mut text = serde_json::to_string_pretty(&v).unwrap_or_default();
    // Go escapes <, > and & in strings.
    text = text
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026");
    text
}

/// Warns when a base path meets a CNAME: GitHub Pages serves a custom
/// domain at its root.
pub fn github_pages_warnings(cfg: &Config, out_dir: &Path) -> Vec<String> {
    let base = cfg.base_url_path();
    if base.is_empty() || !out_dir.join("CNAME").exists() {
        return Vec::new();
    }
    vec![format!(
        "this site has a CNAME file and the base path {base:?}, but GitHub Pages serves a custom domain at its root, so its URLs will 404: remove basePath and any path in site.url"
    )]
}

fn emit_github_pages(out_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    let nojekyll = out_dir.join(".nojekyll");
    write_atomic(&nojekyll, b"")?;
    written.push(nojekyll);
    let dest = out_dir.join("404.html");
    if !dest.exists()
        && let Ok(data) = std::fs::read(out_dir.join("404/index.html"))
    {
        write_atomic(&dest, &data)?;
        written.push(dest);
    }
    Ok(written)
}

/// The node target: the build output served by `krate start` (the Rust
/// server, no Node or Go toolchain at runtime). Returns the manifest the
/// server starts from.
fn emit_node(_cfg: &Config, _root: &Path, out_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let manifest = out_dir.join(".krate/manifest.json");
    if !manifest.exists() {
        return Err(format!(
            "{} is missing; run `krate build` first",
            manifest.display()
        ));
    }
    Ok(vec![manifest])
}

/// The multi-stage Dockerfile and `.dockerignore`: the build stage
/// installs and builds; the runtime stage holds only what `krate start`
/// reads, runs as the image's unprivileged node user and has a
/// HEALTHCHECK.
fn emit_docker(cfg: &Config, root: &Path, out_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let rel = out_dir
        .strip_prefix(root)
        .ok()
        .map(crate::check::site_rel)
        .filter(|r| !r.is_empty() && !r.starts_with(".."))
        .ok_or_else(|| {
            format!(
                "the Docker image copies the build output from inside the project, but outDir is {} (project root {}): set outDir to a folder under the project",
                out_dir.display(),
                root.display()
            )
        })?;
    let exists = |n: &str| root.join(n).exists();
    let (mut install, copy_manifests, prune) = if exists("pnpm-lock.yaml") {
        (
            "RUN corepack enable && pnpm install --frozen-lockfile".to_owned(),
            "COPY package.json pnpm-lock.yaml ./",
            "pnpm prune --prod",
        )
    } else if exists("yarn.lock") {
        (
            "RUN corepack enable && yarn install --frozen-lockfile".to_owned(),
            "COPY package.json yarn.lock ./",
            "yarn install --production --frozen-lockfile --ignore-scripts",
        )
    } else if exists("package-lock.json") {
        (
            "RUN npm ci".to_owned(),
            "COPY package.json package-lock.json* ./",
            "npm prune --omit=dev",
        )
    } else {
        (
            "RUN npm install".to_owned(),
            "COPY package.json package-lock.json* ./",
            "npm prune --omit=dev",
        )
    };
    let port = cfg.server_port();
    let mut b = String::new();
    b.push_str("# Generated by `krate deploy --target docker`.\n");
    b.push_str(
        "# Stage 1 builds the site; stage 2 holds only what `krate start` reads at runtime.\n",
    );
    b.push_str("FROM node:22-bookworm-slim AS build\n");
    if crate::goapi::manifest_path(root).is_file() {
        b.push_str("# Go API routes compile with the Go toolchain (build stage only).\n");
        b.push_str("COPY --from=golang:1.26 /usr/local/go /usr/local/go\n");
        b.push_str("ENV PATH=/usr/local/go/bin:$PATH\n");
    }
    if has_rust_api(root) {
        b.push_str("# Rust API routes compile with cargo and a C linker (build stage only). A crate that needs a\n");
        b.push_str(
            "# system library needs its -dev package here, and the library in the second stage.\n",
        );
        b.push_str("RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates gcc libc6-dev pkg-config && rm -rf /var/lib/apt/lists/*\n");
        b.push_str("COPY --from=rust:1-slim-bookworm /usr/local/rustup /usr/local/rustup\n");
        b.push_str("COPY --from=rust:1-slim-bookworm /usr/local/cargo/bin /usr/local/cargo/bin\n");
        b.push_str("ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/home/node/.cargo PATH=/usr/local/cargo/bin:$PATH\n");
    }
    b.push_str("WORKDIR /app\n");
    if install.contains("corepack") {
        b.push_str("RUN corepack enable\n");
        install = install.replacen("corepack enable && ", "", 1);
    }
    b.push_str("RUN chown node:node /app\n");
    b.push_str("USER node\n");
    b.push_str(&copy_manifests.replacen("COPY ", "COPY --chown=node:node ", 1));
    b.push('\n');
    b.push_str(&install);
    b.push('\n');
    b.push_str("COPY --chown=node:node . .\n");
    b.push_str("ENV NODE_ENV=production\n");
    b.push_str("RUN npx krate build\n");
    b.push_str("# Drop the dev dependencies. The @krate packages are needed at runtime (server bundles import\n");
    b.push_str("# @krate/runtime, krate.config.* imports @krate/core and the binary lives next to it), so a\n");
    b.push_str("# devDependency on them is promoted first. Packages that krate.config.* or your pages import\n");
    b.push_str("# must be in dependencies, or build with --build-arg KEEP_DEV_DEPS=true.\n");
    b.push_str("ARG KEEP_DEV_DEPS=false\n");
    b.push_str("RUN node -e \"const fs=require('fs');const p=JSON.parse(fs.readFileSync('package.json','utf8'));p.dependencies=p.dependencies||{};for(const n of Object.keys(p.devDependencies||{})){if(n.startsWith('@krate/')&&n!=='@krate/ts-plugin'){p.dependencies[n]=p.devDependencies[n];delete p.devDependencies[n];}}fs.writeFileSync('package.json',JSON.stringify(p,null,2))\"\n");
    let _ = writeln!(
        b,
        "RUN if [ \"$KEEP_DEV_DEPS\" != \"true\" ]; then {prune}; fi"
    );
    b.push_str("# What the server reads: the build output, .krate without its build-only parts, the config.\n");
    b.push_str("RUN mkdir -p /tmp/runtime && cp package.json /tmp/runtime/ \\\n");
    b.push_str(
        " && for f in krate.config.*; do [ -e \"$f\" ] && cp \"$f\" /tmp/runtime/; done; \\\n",
    );
    let _ = writeln!(
        b,
        "    mkdir -p \"/tmp/runtime/{rel}\" && cp -a \"{rel}/.\" \"/tmp/runtime/{rel}/\" \\"
    );
    b.push_str(" && if [ -d .krate ]; then mkdir -p /tmp/runtime/.krate && cp -a .krate/. /tmp/runtime/.krate/ \\\n");
    b.push_str("      && rm -rf /tmp/runtime/.krate/cache /tmp/runtime/.krate/types /tmp/runtime/.krate/config.schema.json /tmp/runtime/.krate/segments /tmp/runtime/.krate/goext /tmp/runtime/.krate/goapi /tmp/runtime/.krate/rust-api/krate /tmp/runtime/.krate/rust-api/host /tmp/runtime/.krate/rust-api/dev /tmp/runtime/.krate/run /tmp/runtime/.krate/gen /tmp/runtime/.krate/build.lock; fi\n");
    let (dirs, skipped) = trace_include_dirs(cfg);
    if !dirs.is_empty() || !skipped.is_empty() {
        b.push_str("# outputFileTracingIncludes: runtime-read project files (the leading directory of each glob).\n");
        for g in &skipped {
            let _ = writeln!(
                b,
                "# glob {g:?} has no leading directory inside the project (or leaves it): copy what it matches into the runtime stage yourself; the image is built from the project directory, so a monorepo build context needs a hand-written Dockerfile."
            );
        }
        if !dirs.is_empty() {
            let _ = writeln!(
                b,
                "RUN for p in {}; do if [ -e \"$p\" ]; then cp -a --parents \"$p\" /tmp/runtime/; fi; done",
                dirs.join(" ")
            );
        }
    }
    b.push('\n');
    b.push_str("FROM node:22-bookworm-slim\n");
    b.push_str("ENV NODE_ENV=production\n");
    b.push_str("WORKDIR /app\n");
    b.push_str("RUN chown node:node /app\n");
    b.push_str("USER node\n");
    b.push_str("COPY --from=build --chown=node:node /app/node_modules ./node_modules\n");
    b.push_str("COPY --from=build --chown=node:node /tmp/runtime/ ./\n");
    let _ = writeln!(b, "ENV PORT={port}");
    let _ = writeln!(b, "EXPOSE {port}");
    b.push_str("HEALTHCHECK --interval=30s --timeout=3s --start-period=30s --retries=3 \\\n");
    let _ = writeln!(
        b,
        "  CMD node -e \"fetch('http://127.0.0.1:'+(process.env.PORT||{port})+'/healthz').then(r=>process.exit(r.ok?0:1),()=>process.exit(1))\""
    );
    b.push_str("CMD [\"node\", \"node_modules/@krate/core/bin/krate.js\", \"start\"]\n");

    let dockerfile = root.join("Dockerfile");
    if let Ok(existing) = std::fs::read_to_string(&dockerfile)
        && !existing.contains("krate deploy --target docker")
    {
        return Err(format!(
            "{} already exists and was not generated by krate; remove it or merge by hand, then re-run `krate deploy --target docker`",
            dockerfile.display()
        ));
    }
    write_atomic(&dockerfile, b.as_bytes())?;
    let mut written = vec![dockerfile];
    let ignore = root.join(".dockerignore");
    if !ignore.exists() {
        write_atomic(
            &ignore,
            b"node_modules\n.git\n.krate\ndist\n.env*\n*.log\nDockerfile\n.dockerignore\n",
        )?;
        written.push(ignore);
    }
    Ok(written)
}

/// The leading directories of `outputFileTracingIncludes` globs, and the
/// globs that have none inside the project.
fn trace_include_dirs(cfg: &Config) -> (Vec<String>, Vec<String>) {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&cfg.to_json()) else {
        return (Vec::new(), Vec::new());
    };
    let mut globs: Vec<String> = Vec::new();
    if let Some(m) = json
        .get("outputFileTracingIncludes")
        .and_then(|v| v.as_object())
    {
        for v in m.values() {
            for g in v.as_array().into_iter().flatten() {
                if let Some(s) = g.as_str() {
                    globs.push(s.to_owned());
                }
            }
        }
    }
    let mut dirs: Vec<String> = Vec::new();
    let mut skipped = Vec::new();
    for g in globs {
        let clean = g.trim_start_matches("./");
        let lead: Vec<&str> = clean
            .split('/')
            .take_while(|s| !s.contains(['*', '?', '[', '{']))
            .collect();
        let dir = lead.join("/");
        if dir.is_empty() || dir.starts_with("..") || dir.starts_with('/') {
            skipped.push(g);
        } else if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs.sort();
    (dirs, skipped)
}

fn load_static_routes(out_dir: &Path) -> Vec<StaticRoute> {
    std::fs::read_to_string(out_dir.join(".krate/static-routes.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn static_route_rewrites(entries: &[StaticRoute]) -> Vec<krate_config::Rewrite> {
    entries
        .iter()
        .filter(|e| !e.url.is_empty() && !e.file.is_empty() && e.file != e.url)
        .map(|e| krate_config::Rewrite {
            source: e.url.clone(),
            destination: e.file.clone(),
            ..Default::default()
        })
        .collect()
}

fn static_route_header_rules(out_dir: &Path, entries: &[StaticRoute]) -> Vec<HeaderRule> {
    // Preserve response headers such as CORS on their exact path. Only
    // plain content-type rules can be collapsed into a directory wildcard.
    let mut rules = Vec::new();
    for e in entries
        .iter()
        .filter(|e| !e.headers.is_empty() && e.url.starts_with('/'))
    {
        let mut headers = e.headers.clone();
        if !e.content_type.is_empty() {
            headers.insert("Content-Type".into(), e.content_type.clone());
        }
        rules.push(HeaderRule {
            source: e.url.clone(),
            headers: krate_config::gotype::GoMap(Some(headers)),
            ..Default::default()
        });
    }
    let by_url: BTreeMap<&str, &str> = entries
        .iter()
        .filter(|e| e.headers.is_empty() && !e.content_type.is_empty() && e.url.starts_with('/'))
        .map(|e| (e.url.as_str(), e.content_type.as_str()))
        .collect();
    if by_url.is_empty() {
        return rules;
    }
    // Per directory: its one Content-Type, whether all files share it, count.
    let mut dirs: BTreeMap<String, (String, bool, usize)> = BTreeMap::new();
    for url in immutable::output_urls(out_dir) {
        let ct = by_url.get(url.as_str()).copied().unwrap_or("");
        for dir in immutable::ancestors(&url) {
            let st = dirs
                .entry(dir)
                .or_insert_with(|| (ct.to_owned(), !ct.is_empty(), 0));
            st.2 += 1;
            if ct.is_empty() || ct != st.0 {
                st.1 = false;
            }
        }
    }
    let splats: Vec<&String> = dirs
        .iter()
        .filter(|(_, (_, uniform, n))| *uniform && *n > 1)
        .map(|(d, _)| d)
        .collect();
    let mut roots: Vec<&String> = Vec::new();
    for d in splats {
        if roots
            .last()
            .is_some_and(|r| d.starts_with(&format!("{r}/")))
        {
            continue;
        }
        roots.push(d);
    }
    let under = |u: &str| roots.iter().any(|r| u.starts_with(&format!("{r}/")));
    let rule = |source: String, ct: &str| HeaderRule {
        source,
        headers: krate_config::gotype::GoMap(Some(
            [("Content-Type".to_owned(), ct.to_owned())]
                .into_iter()
                .collect(),
        )),
        ..Default::default()
    };
    rules.extend(roots.iter().map(|r| rule(format!("{r}/*"), &dirs[*r].0)));
    for (u, ct) in &by_url {
        if !under(u) {
            rules.push(rule((*u).to_owned(), ct));
        }
    }
    rules
}

#[cfg(test)]
mod tests;
