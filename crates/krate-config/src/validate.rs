//! Semantic validation, unknown-key warnings and type-error messages (Go
//! internal/config/validate.go and tracing.go), plus the Config helpers.

use std::collections::BTreeMap;

use crate::gotype::{Any, DecodeError, GoType, Kind, StructInfo, Ty};
use crate::json::{Json, go_quote};
use crate::model::{
    Config, GoCfg, GoDep, GoReplace, MarkdownConfig, PluginConfig, RouteCondition, SeoConfig,
    TailwindCfg, is_redirect_status,
};
use crate::paths;
use crate::routesource::{self, Kind as RouteKind};

/// Keys accepted at the top level that have no JSON field.
const EXTRA_TOP_LEVEL: &[&str] = &["viewTransitions", "ppr", "emitReact"];

const SIDECAR_KEYS: &[&str] = &["command", "args", "cwd", "env", "port", "target", "prefix"];

fn config_info() -> &'static StructInfo {
    match Config::ty() {
        Ty::Struct(info) => info,
        _ => unreachable!(),
    }
}

/// The recognized top-level config keys.
pub fn known_top_level_keys() -> Vec<&'static str> {
    let mut keys: Vec<&'static str> = EXTRA_TOP_LEVEL.to_vec();
    keys.extend(config_info().json_keys());
    keys
}

fn is_known_top(k: &str) -> bool {
    EXTRA_TOP_LEVEL.contains(&k) || config_info().field(k).is_some()
}

/// The JSON keys of a struct type behind pointers, or None.
fn struct_keys(t: Ty) -> Option<&'static StructInfo> {
    match t.deref() {
        Ty::Struct(info) if !info.json_keys().is_empty() => Some(info),
        _ => None,
    }
}

fn object_pairs(raw: &Json) -> Option<&Vec<(String, Json)>> {
    match raw {
        Json::Object(p) => Some(p),
        _ => None,
    }
}

fn unknown_nested(parent: &str, known: &[&str], raw: &Json) -> Vec<String> {
    let Some(pairs) = object_pairs(raw) else {
        return Vec::new();
    };
    pairs
        .iter()
        .filter(|(k, _)| !known.contains(&k.as_str()))
        .map(|(k, _)| format!("{parent}.{k}"))
        .collect()
}

fn unknown_array_items(parent: &str, raw: &Json, field: &str, known: &[&str]) -> Vec<String> {
    let Some(arr) = object_pairs(raw).and_then(|_| raw.get(field)) else {
        return Vec::new();
    };
    let Json::Array(items) = arr else {
        return Vec::new();
    };
    // Go decodes into []map[string]json.RawMessage, which fails on any item
    // that is not an object (null decodes to a nil map).
    if !items
        .iter()
        .all(|i| matches!(i, Json::Object(_) | Json::Null))
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    for item in items {
        if let Json::Object(pairs) = item {
            for (k, _) in pairs {
                if !known.contains(&k.as_str()) {
                    out.push(format!("{parent}.{k}"));
                }
            }
        }
    }
    out
}

fn unknown_deep(path: &str, t: Ty, raw: &Json) -> Vec<String> {
    match t.deref() {
        Ty::Struct(info) => {
            if info.json_keys().is_empty() {
                return Vec::new();
            }
            let Some(pairs) = object_pairs(raw) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for (k, v) in pairs {
                match info.field(k) {
                    None => out.push(format!("{path}.{k}")),
                    Some(f) => out.extend(unknown_deep(&format!("{path}.{k}"), (f.ty)(), v)),
                }
            }
            out
        }
        Ty::Slice(elem) => match raw {
            Json::Array(items) => items
                .iter()
                .flat_map(|item| unknown_deep(path, elem(), item))
                .collect(),
            _ => Vec::new(),
        },
        Ty::Map(elem) => match raw {
            Json::Object(pairs) => pairs
                .iter()
                .flat_map(|(_, v)| unknown_deep(path, elem(), v))
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Go's UnknownKeyWarnings: a warning per unrecognized key at any depth.
pub fn unknown_key_warnings(raw: &Json) -> Vec<String> {
    let Json::Object(pairs) = raw else {
        return Vec::new();
    };
    // Go decodes into a map: the last duplicate wins.
    let mut m: BTreeMap<&str, &Json> = BTreeMap::new();
    for (k, v) in pairs {
        m.insert(k, v);
    }
    let info = config_info();
    let mut unknown: Vec<String> = Vec::new();
    for (k, v) in &m {
        if *k == "validate" || *k == "$schema" {
            continue;
        }
        if !is_known_top(k) {
            unknown.push(k.to_string());
            continue;
        }
        if let Some(f) = info.field(k)
            && let Some(nested) = struct_keys((f.ty)())
        {
            unknown.extend(unknown_nested(k, &nested.json_keys(), v));
        }
    }
    if let Some(api) = m.get("api")
        && let Some(sc) = api.get("sidecar")
    {
        unknown.extend(unknown_nested("api.sidecar", SIDECAR_KEYS, sc));
    }
    if let Some(go) = m.get("go") {
        unknown.extend(unknown_array_items(
            "go.deps",
            go,
            "deps",
            &["path", "version"],
        ));
        unknown.extend(unknown_array_items(
            "go.replaces",
            go,
            "replaces",
            &["from", "to"],
        ));
        unknown.extend(unknown_array_items(
            "go.exclude",
            go,
            "exclude",
            &["path", "version"],
        ));
    }
    for (k, v) in &m {
        if *k == "validate" || *k == "$schema" || *k == "plugins" || !is_known_top(k) {
            continue;
        }
        if let Some(f) = info.field(k) {
            unknown.extend(unknown_deep(k, (f.ty)(), v));
        }
    }
    unknown.sort();
    unknown.dedup();
    let mut out: Vec<String> = unknown
        .iter()
        .map(|k| format!("unknown config key {} (ignored)", go_quote(k)))
        .collect();
    if let Some(checks) = m.get("checks")
        && let Json::Object(_) = checks
    {
        let any = Any::from_json_lossy(checks);
        if let Some(map) = any.as_object() {
            for u in crate::checks::unknown_keys(map) {
                if u.suggestion.is_empty() {
                    out.push(format!(
                        "unknown config key {} (ignored)",
                        go_quote(&u.path)
                    ));
                } else {
                    out.push(format!(
                        "unknown config key {} (ignored; did you mean {}?)",
                        go_quote(&u.path),
                        go_quote(&u.suggestion)
                    ));
                }
            }
        }
    }
    out
}

/// Go's describeUnmarshalError: a config-author message for a decode error.
pub fn describe_unmarshal_error(file: &str, err: &DecodeError) -> String {
    let Some(te) = err.as_type() else {
        return format!("{file}: {err}");
    };
    let want = match te.kind {
        Kind::Int | Kind::Float => "a number",
        Kind::Bool => "a boolean",
        Kind::String => "a string",
        Kind::Slice => "an array",
        Kind::Struct | Kind::Map => "an object",
        Kind::Interface => "a value of the right type",
    };
    let mut key = te
        .field
        .strip_prefix("Config.")
        .unwrap_or(&te.field)
        .to_string();
    if key.is_empty() {
        key = "value".into();
    }
    format!("{file}: {key} must be {want} (got {})", te.value)
}

/// Go's redactURL.
fn redact_url(raw: &str) -> String {
    if let Some((scheme, rest)) = raw.split_once("://")
        && let Some(at) = rest.find('@')
        && !rest[..at].contains('/')
        && !rest[..at].contains(' ')
        && scheme
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'-' || c == b'.')
    {
        return format!("{scheme}://%2A%2A%2A@{}", &rest[at + 1..]);
    }
    raw.to_string()
}

/// A minimal url.Parse for scheme://host/path URLs: (scheme, host, path).
pub(crate) fn parse_url(raw: &str) -> Option<(String, String, String)> {
    let (scheme, rest) = raw.split_once("://")?;
    if scheme.is_empty()
        || !scheme.as_bytes()[0].is_ascii_alphabetic()
        || !scheme
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'-' || c == b'.')
    {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.contains(' ') {
        return None;
    }
    let host = match authority.rfind('@') {
        Some(i) => &authority[i + 1..],
        None => authority,
    };
    let after = &rest[end..];
    let path_end = after.find(['?', '#']).unwrap_or(after.len());
    let path = after[..path_end].replace(' ', "%20");
    Some((scheme.to_lowercase(), host.to_string(), path))
}

/// Go's fs.ValidPath.
fn fs_valid_path(name: &str) -> bool {
    if name == "." {
        return true;
    }
    if name.is_empty() {
        return false;
    }
    name.split('/')
        .all(|e| !e.is_empty() && e != "." && e != "..")
}

/// Go's checkTraceGlob.
fn check_trace_glob(g: &str, parent_ok: bool) -> Result<(), String> {
    if g.is_empty() {
        return Err("empty glob".into());
    }
    let slash = paths::to_slash(g);
    if slash.starts_with('/')
        || paths::is_abs(g)
        || (slash.len() > 1 && slash.as_bytes()[1] == b':')
    {
        return Err(format!(
            "glob {} must be relative to the project root",
            go_quote(g)
        ));
    }
    for seg in slash.split('/') {
        if seg == ".." && !parent_ok {
            return Err(format!(
                "glob {} must stay inside the project root (no .. segments)",
                go_quote(g)
            ));
        }
    }
    Ok(())
}

fn check_route_rule(
    kind: &str,
    i: usize,
    source: &str,
    k: RouteKind,
    has: &[RouteCondition],
    missing: &[RouteCondition],
) -> Result<(), String> {
    let r = routesource::compile(source, k)
        .and_then(|()| routesource::compile_conditions(has, missing));
    match r {
        Ok(()) => Ok(()),
        Err(e) if e.unsupported => Err(format!(
            "[KR8355] {kind}[{i}]: {}. Rewrite the pattern without that feature, or handle the rule in middleware",
            e.msg
        )),
        Err(e) => Err(format!("{kind}[{i}]: {}", e.msg)),
    }
}

impl Config {
    /// Go's config.Default().
    pub fn go_default() -> Config {
        Config {
            entry: "src/index.tsx".into(),
            out_dir: "dist".into(),
            pages_dir: "src/pages".into(),
            public_dir: "public".into(),
            minify: true,
            markdown: MarkdownConfig::go_default(),
            tailwind: TailwindCfg {
                preflight: true,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    pub fn should_minify_html(&self) -> bool {
        self.minify_html || self.minify
    }
    pub fn should_minify_css(&self) -> bool {
        self.minify_css || self.minify
    }
    pub fn should_minify_js(&self) -> bool {
        self.minify_js || self.minify
    }
    pub fn shared_chunks_on(&self) -> bool {
        self.shared_chunks.unwrap_or(true)
    }
    pub fn spa_enabled(&self) -> bool {
        self.spa.unwrap_or(true)
    }
    pub fn all_runtime_exports(&self) -> bool {
        self.client_runtime.exports == "all"
    }
    pub fn update_notifier_enabled(&self) -> bool {
        self.update_check.unwrap_or(true)
    }

    /// `krate serve` port: server.port, else devServer.port, else 3000.
    pub fn server_port(&self) -> i64 {
        if self.server.port != 0 {
            self.server.port
        } else if self.dev_server.port != 0 {
            self.dev_server.port
        } else {
            3000
        }
    }

    /// `krate dev` port: devServer.port, else server.port, else 3000.
    pub fn dev_port(&self) -> i64 {
        if self.dev_server.port != 0 {
            self.dev_server.port
        } else if self.server.port != 0 {
            self.server.port
        } else {
            3000
        }
    }

    /// "always", "never" or "ignore".
    pub fn trailing_slash_mode(&self) -> &str {
        match self.trailing_slash.as_str() {
            "never" | "ignore" => &self.trailing_slash,
            _ => "always",
        }
    }

    /// The public env prefixes (default ["KRATE_PUBLIC_"]).
    pub fn public_env_prefixes(&self) -> Vec<String> {
        if self.env_prefix.0.is_empty() {
            vec!["KRATE_PUBLIC_".into()]
        } else {
            self.env_prefix.0.clone()
        }
    }

    /// The path the site is served under: "" or "/prefix".
    pub fn base_url_path(&self) -> String {
        let mut p = self.base_path.trim().to_string();
        if p.is_empty() {
            p = self.site_url_path();
        }
        if p.is_empty() || p == "/" {
            return String::new();
        }
        if !p.starts_with('/') {
            p = format!("/{p}");
        }
        p.trim_end_matches('/').to_string()
    }

    fn site_url_path(&self) -> String {
        let mut raw = self.site.url.trim();
        if raw.is_empty() {
            raw = self.seo.base_url.trim();
        }
        if raw.is_empty() {
            return String::new();
        }
        match parse_url(raw) {
            Some((_, host, path)) if !host.is_empty() => path,
            _ => String::new(),
        }
    }

    /// Folds `site` over `seo` (site wins per field).
    pub fn effective_seo(&self) -> SeoConfig {
        let mut s = self.seo.clone();
        let site = &self.site;
        let pick = |dst: &mut String, v: &String| {
            if !v.is_empty() {
                *dst = v.clone();
            }
        };
        pick(&mut s.base_url, &site.url);
        pick(&mut s.site_name, &site.name);
        pick(&mut s.description, &site.description);
        pick(&mut s.image, &site.image);
        pick(&mut s.title_template, &site.title_template);
        pick(&mut s.twitter, &site.twitter);
        pick(&mut s.theme_color, &site.theme_color);
        pick(&mut s.locale, &site.locale);
        pick(&mut s.icon, &site.icon);
        s
    }

    /// The unified Go config with legacy goApi values folded in.
    pub fn effective_go(&self) -> GoCfg {
        let mut g = self.go.clone();
        let legacy = &self.go_api;
        if g.enabled.is_none() {
            g.enabled = legacy.enabled;
        }
        if g.module.is_empty() {
            g.module = legacy.module.clone();
        }
        if g.deps.is_empty() && !legacy.deps.is_empty() {
            g.deps = legacy
                .deps
                .iter()
                .map(|d| GoDep {
                    path: d.path.clone(),
                    version: d.version.clone(),
                })
                .collect();
        }
        if g.replaces.is_empty() && !legacy.replaces.is_empty() {
            g.replaces = legacy
                .replaces
                .iter()
                .map(|r| GoReplace {
                    from: r.from.clone(),
                    to: r.to.clone(),
                })
                .collect();
        }
        if g.tidy.is_none() {
            g.tidy = legacy.tidy;
        }
        g
    }

    /// Go's Config.Resolve: absolute paths and the folded legacy blocks.
    pub fn resolve(&mut self, root: &str) {
        for p in [
            &mut self.entry,
            &mut self.out_dir,
            &mut self.pages_dir,
            &mut self.public_dir,
        ] {
            if !paths::is_abs(p) {
                *p = paths::join2(root, p);
            }
        }
        if !self.env_dir.is_empty() && !paths::is_abs(&self.env_dir) {
            self.env_dir = paths::join2(root, &self.env_dir);
        }
        if !self.output_file_tracing_root.is_empty()
            && !paths::is_abs(&self.output_file_tracing_root)
        {
            self.output_file_tracing_root = paths::join2(root, &self.output_file_tracing_root);
        }
        self.go = self.effective_go();
        self.seo = self.effective_seo();
        if !self.markdown.plugins.is_empty() {
            let mut existing: std::collections::HashSet<String> = self
                .plugins
                .iter()
                .filter(|p| !p.module.is_empty())
                .map(|p| p.module.clone())
                .collect();
            for (i, m) in self.markdown.plugins.clone().iter().enumerate() {
                if m.is_empty() {
                    continue;
                }
                let abs = if paths::is_abs(m) {
                    m.clone()
                } else {
                    paths::join2(root, m)
                };
                if existing.contains(&abs) {
                    continue;
                }
                self.plugins.push(PluginConfig {
                    name: format!("markdown-transform-{}", i + 1),
                    module: abs.clone(),
                    order: 60,
                    ..Default::default()
                });
                existing.insert(abs);
            }
        }
    }

    /// Go's Validate: a fatal error, or the warnings.
    pub fn validate(&self) -> Result<Vec<String>, String> {
        let mut warnings: Vec<String> = Vec::new();
        let e = &self.client_runtime.exports;
        if !e.is_empty() && e != "auto" && e != "all" {
            return Err(format!(
                "clientRuntime.exports must be \"auto\" or \"all\", got {}",
                go_quote(e)
            ));
        }
        if !self.output.is_empty() && self.output != "static" {
            return Err(format!(
                "output must be \"\" or \"static\", got {}",
                go_quote(&self.output)
            ));
        }
        if self.dev_server.port < 0 || self.dev_server.port > 65535 {
            return Err(format!(
                "devServer.port must be between 0 and 65535, got {}",
                self.dev_server.port
            ));
        }
        if self.server.port < 0 || self.server.port > 65535 {
            return Err(format!(
                "server.port must be between 0 and 65535, got {}",
                self.server.port
            ));
        }
        if self.server.max_body_size < 0 {
            return Err(format!(
                "server.maxBodySize must be >= 0, got {}",
                self.server.max_body_size
            ));
        }
        if self.server.shutdown_timeout < 0 {
            return Err(format!(
                "server.shutdownTimeout must be >= 0 seconds, got {}",
                self.server.shutdown_timeout
            ));
        }
        if self.server.trusted_proxies < 0 {
            return Err(format!(
                "server.trustedProxies must be >= 0, got {}",
                self.server.trusted_proxies
            ));
        }
        for (i, rd) in self.redirects.iter().enumerate() {
            if rd.status_code != 0 && !is_redirect_status(rd.status_code) {
                return Err(format!(
                    "redirects[{i}].statusCode must be 301, 302, 303, 307 or 308, got {}",
                    rd.status_code
                ));
            }
        }
        if !self.site.is_zero() && self.seo != SeoConfig::default() {
            warnings.push(
                "both `site` and `seo` are set; `site` wins - migrate to `site` and remove `seo`"
                    .into(),
            );
        }
        let ga = &self.go_api;
        if ga.enabled.is_some()
            || !ga.module.is_empty()
            || !ga.deps.is_empty()
            || !ga.replaces.is_empty()
            || ga.tidy.is_some()
        {
            warnings.push("`goApi` is deprecated; use the unified `go` block".into());
        }
        let bp = &self.base_path;
        if !bp.is_empty() {
            if bp.contains("://") || !bp.starts_with('/') {
                return Err(format!(
                    "basePath must be a path starting with / (e.g. \"/docs\"), got {}",
                    go_quote(bp)
                ));
            }
            if bp != "/" && bp.ends_with('/') {
                warnings.push(format!("basePath {} should not end with /", go_quote(bp)));
            }
            let sp = self.site_url_path();
            let sp = sp.trim_end_matches('/');
            if !sp.is_empty() && bp != "/" && sp != bp.trim_end_matches('/') {
                warnings.push(format!(
                    "basePath {} differs from the path of the site URL ({}); basePath wins for routing and assets, so canonical URLs may not match where the site is served",
                    go_quote(bp),
                    go_quote(sp)
                ));
            }
        }
        if !matches!(
            self.trailing_slash.as_str(),
            "" | "always" | "never" | "ignore"
        ) {
            return Err(format!(
                "trailingSlash must be \"always\", \"never\" or \"ignore\", got {}",
                go_quote(&self.trailing_slash)
            ));
        }
        if !matches!(self.prefetch.as_str(), "" | "intent" | "viewport") {
            return Err(format!(
                "prefetch must be \"intent\" or \"viewport\", got {}",
                go_quote(&self.prefetch)
            ));
        }
        let mode = self.compat.mode_or_default();
        if !matches!(mode.as_str(), "modern" | "legacy" | "hybrid") {
            return Err(format!(
                "compat.mode must be \"modern\", \"legacy\", or \"hybrid\", got {}",
                go_quote(&self.compat.mode)
            ));
        }
        if self.compat.user_agent && mode != "hybrid" {
            warnings
                .push("compat.userAgent only applies to compat.mode \"hybrid\"; ignored".into());
        }
        if self.cors.enabled && self.cors.credentials {
            for o in &self.cors.origins {
                if o == "*" {
                    warnings.push(
                        "cors.credentials with origins [\"*\"] is rejected by browsers; list explicit origins".into(),
                    );
                }
            }
        }
        if let Some(sc) = &self.api.sidecar {
            if sc.port < 0 || sc.port > 65535 {
                return Err(format!(
                    "api.sidecar.port must be between 0 and 65535, got {}",
                    sc.port
                ));
            }
            if !sc.command.is_empty() && sc.port == 0 && sc.target.is_empty() {
                return Err(
                    "api.sidecar.command requires a port (the supervised process must listen somewhere)".into(),
                );
            }
            if !sc.target.is_empty() {
                let ok = matches!(parse_url(&sc.target), Some((s, h, _)) if (s == "http" || s == "https") && !h.is_empty());
                if !ok {
                    return Err(format!(
                        "api.sidecar.target must be an http(s) URL, got {}",
                        go_quote(&sc.target)
                    ));
                }
            }
            if !sc.prefix.is_empty() && !sc.prefix.starts_with('/') {
                return Err(format!(
                    "api.sidecar.prefix must start with /, got {}",
                    go_quote(&sc.prefix)
                ));
            }
        }
        let ssr = &self.ssr;
        if ssr.renderer_port < 0 || ssr.renderer_port > 65535 {
            return Err(format!(
                "ssr.rendererPort must be between 0 and 65535, got {}",
                ssr.renderer_port
            ));
        }
        if ssr.timeout < 0 {
            return Err(format!("ssr.timeout must be >= 0, got {}", ssr.timeout));
        }
        if self.cache.timeout_ms < 0 || self.cache.ttl_seconds < 0 {
            return Err("cache.timeoutMs and cache.ttlSeconds must be >= 0".into());
        }
        if self.cache.adapter == "redis"
            && self.cache.url.is_empty()
            && self.cache.url_env.is_empty()
            && std::env::var("KRATE_CACHE_URL")
                .unwrap_or_default()
                .is_empty()
        {
            return Err("cache.adapter \"redis\" needs cache.url (redis://host:6379) or cache.urlEnv; none is set".into());
        }
        let u = &self.cache.url;
        if !u.is_empty()
            && self.cache.adapter == "redis"
            && !u.starts_with("redis://")
            && !u.starts_with("rediss://")
        {
            return Err(format!(
                "cache.url must start with redis:// or rediss://, got {}",
                go_quote(&redact_url(u))
            ));
        }
        if ssr.max_cache_size < 0 {
            return Err(format!(
                "ssr.maxCacheSize must be >= 0, got {}",
                ssr.max_cache_size
            ));
        }
        if ssr.node_heap_limit < -1 || ssr.node_heap_limit > 1 << 20 {
            return Err(format!(
                "ssr.nodeHeapLimit must be -1 (off), 0 (from the container limit) or a size in MB, got {}",
                ssr.node_heap_limit
            ));
        }
        if ssr.cache_memory < 0 || ssr.cache_memory > 1 << 20 {
            return Err(format!(
                "ssr.cacheMemory must be between 0 and 1048576 (MB), got {}",
                ssr.cache_memory
            ));
        }
        if !matches!(
            ssr.api_runtime.to_lowercase().as_str(),
            "" | "opon" | "quickjs" | "node" | "bun" | "deno" | "scriptc"
        ) {
            return Err(format!(
                "ssr.apiRuntime must be \"opon\", \"node\", \"bun\", \"deno\" or \"scriptc\", got {}\n  hint: use one of those values, or remove ssr.apiRuntime for Node (\"opon\" runs routes inside the server, without a Node process)",
                go_quote(&ssr.api_runtime)
            ));
        }
        if ssr.middleware_runtime.eq_ignore_ascii_case("scriptc") {
            return Err(
                "ssr.middlewareRuntime \"scriptc\" is not supported; only ssr.apiRuntime can be \"scriptc\"".into(),
            );
        }
        for (key, value) in [
            ("middlewareRuntime", &ssr.middleware_runtime),
            ("ssrRuntime", &ssr.ssr_runtime),
        ] {
            if !matches!(
                value.trim().to_lowercase().as_str(),
                "" | "opon" | "quickjs" | "node" | "bun" | "deno"
            ) {
                return Err(format!(
                    "ssr.{key} must be \"opon\", \"node\", \"bun\" or \"deno\", got {}",
                    go_quote(value)
                ));
            }
        }
        let embedded = [&ssr.api_runtime, &ssr.middleware_runtime, &ssr.ssr_runtime]
            .into_iter()
            .any(|r| crate::model::is_embedded_runtime(r));
        if embedded && !matches!(self.cache.adapter.as_str(), "" | "memory") {
            return Err(format!(
                "cache.adapter {} needs Node, and the \"opon\" runtime of ssr has none\n  hint: remove cache.adapter, or set ssr.apiRuntime, ssr.middlewareRuntime and ssr.ssrRuntime to \"node\"",
                go_quote(&self.cache.adapter)
            ));
        }
        if ssr.scriptc_strict && !ssr.api_runtime.eq_ignore_ascii_case("scriptc") {
            warnings.push(
                "ssr.scriptcStrict has no effect unless ssr.apiRuntime is \"scriptc\"".into(),
            );
        }
        if ssr.api_workers < 0 {
            return Err(format!(
                "ssr.apiWorkers must be >= 0, got {}",
                ssr.api_workers
            ));
        }
        for (file, n) in ssr.api_route_workers.iter() {
            if !fs_valid_path(file)
                || file.contains(['\\', ':'])
                || !file.ends_with(".js")
                || *n < 1
                || *n > 4096
            {
                return Err(format!(
                    "ssr.apiRouteWorkers[{}] requires a relative .js route file and 1 to 4096 workers",
                    go_quote(file)
                ));
            }
        }
        if ssr.node_workers < 0 {
            return Err(format!(
                "ssr.nodeWorkers must be >= 0, got {}",
                ssr.node_workers
            ));
        }
        if ssr.renderer_workers < 0 {
            return Err(format!(
                "ssr.rendererWorkers must be >= 0, got {}",
                ssr.renderer_workers
            ));
        }
        if ssr.api_workers > 4096 || ssr.node_workers > 4096 || ssr.renderer_workers > 4096 {
            warnings.push("ssr worker counts above 4096 are likely a mistake".into());
        }
        if ssr.timeout > 600000 {
            warnings.push("ssr.timeout above 600000ms (10m) is unusually large".into());
        }
        if ssr.streaming && self.output == "static" {
            warnings.push("ssr.streaming is ignored when output is \"static\"".into());
        }

        for (i, rd) in self.redirects.iter().enumerate() {
            if !rd.source.starts_with('/') {
                warnings.push(format!(
                    "redirect source {} should start with /",
                    go_quote(&rd.source)
                ));
            }
            if !matches!(rd.status_code, 0 | 301 | 302 | 303 | 307 | 308) {
                return Err(format!(
                    "redirects[{i}] ({}): statusCode must be 301, 302, 303, 307 or 308, got {}",
                    go_quote(&rd.source),
                    rd.status_code
                ));
            }
            check_route_rule(
                "redirects",
                i,
                &rd.source,
                RouteKind::Redirect,
                &rd.has,
                &rd.missing,
            )?;
        }
        for (i, rw) in self.rewrites.iter().enumerate() {
            if !rw.source.starts_with('/') {
                warnings.push(format!(
                    "rewrite source {} should start with /",
                    go_quote(&rw.source)
                ));
            }
            check_route_rule(
                "rewrites",
                i,
                &rw.source,
                RouteKind::Rewrite,
                &rw.has,
                &rw.missing,
            )?;
        }
        for (i, hr) in self.headers.iter().enumerate() {
            check_route_rule(
                "headers",
                i,
                &hr.source,
                RouteKind::Header,
                &hr.has,
                &hr.missing,
            )?;
        }

        warnings.extend(self.auth.validate()?);

        if ssr.renderer_port != 0 && ssr.renderer_port == self.dev_server.port {
            warnings.push("ssr.rendererPort equals devServer.port; choose a distinct port".into());
        }
        for name in &self.server_external_packages {
            if name.is_empty()
                || name.starts_with('.')
                || name.starts_with('/')
                || name.contains('\\')
            {
                return Err(format!(
                    "serverExternalPackages entries must be package names such as \"sharp\" or \"@napi-rs/canvas\", got {}",
                    go_quote(name)
                ));
            }
        }
        for prefix in &self.env_prefix.0 {
            if prefix.is_empty() || !prefix.ends_with('_') || prefix.contains([' ', '\t', '=']) {
                return Err(format!(
                    "envPrefix entries must be non-empty names ending in \"_\" such as \"KRATE_PUBLIC_\", got {} (an empty prefix would expose every environment variable)",
                    go_quote(prefix)
                ));
            }
        }
        let r = &self.output_file_tracing_root;
        if !r.is_empty() && r.contains(['\0', '\n']) {
            return Err(format!(
                "outputFileTracingRoot must be a directory path, got {}",
                go_quote(r)
            ));
        }
        for (key, globs) in self.output_file_tracing_includes.iter() {
            for g in globs {
                if let Err(e) = check_trace_glob(g, !self.output_file_tracing_root.is_empty()) {
                    return Err(format!("outputFileTracingIncludes[{}]: {e}", go_quote(key)));
                }
            }
        }
        warnings.extend(self.validate_native()?);
        Ok(warnings)
    }
}

/// Decode and validation helpers shared by the loaders.
pub(crate) fn apply_normalized_keys(raw: &Json, cfg: &mut Config) -> Result<(), String> {
    let mut d = crate::gotype::Dec::new();
    let m = match Any::from_json(raw, &mut d) {
        Any::Object(m) => m,
        _ => {
            return Err(format!(
                "json: cannot unmarshal {} into Go value of type map[string]interface {{}}",
                raw.kind_word()
            ));
        }
    };
    if let Err(e) = d.finish() {
        return Err(e.to_string());
    }
    for key in ["viewTransitions", "ppr"] {
        if let Some(v) = m.get(key) {
            crate::static_parse::apply_config_prop(
                cfg,
                key,
                &crate::static_parse::SVal::from_any(v),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_nested_and_arrays() {
        let raw = crate::json::parse(
            br#"{"typo":1,"devServer":{"prot":1},"redirects":[{"source":"/a","permanant":true}],"go":{"deps":[{"path":"x","verison":"1"}]},"plugins":[{"name":"x","extra":1}]}"#,
        )
        .unwrap();
        let w = unknown_key_warnings(&raw);
        assert_eq!(
            w,
            vec![
                "unknown config key \"devServer.prot\" (ignored)",
                "unknown config key \"go.deps.verison\" (ignored)",
                "unknown config key \"redirects.permanant\" (ignored)",
                "unknown config key \"typo\" (ignored)",
            ]
        );
    }

    #[test]
    fn trace_globs() {
        assert!(check_trace_glob("../x", false).is_err());
        assert!(check_trace_glob("../x", true).is_ok());
        assert!(check_trace_glob("/x", true).is_err());
    }

    #[test]
    fn runtimes_of_server_code() {
        let check = |set: &dyn Fn(&mut crate::model::Config)| {
            let mut c = crate::model::Config::default_for(std::path::Path::new("/p"));
            set(&mut c);
            c.validate().map(drop)
        };
        for r in ["", "opon", "quickjs", "node", "Bun", "deno"] {
            let all = |c: &mut crate::model::Config| {
                c.ssr.api_runtime = r.into();
                c.ssr.middleware_runtime = r.into();
                c.ssr.ssr_runtime = r.into();
            };
            assert_eq!(check(&all), Ok(()), "{r}");
        }
        let e = check(&|c| c.ssr.middleware_runtime = "opom".into()).unwrap_err();
        assert!(e.contains("ssr.middlewareRuntime must be \"opon\""), "{e}");
        let e = check(&|c| {
            c.ssr.api_runtime = "opon".into();
            c.cache.adapter = "redis".into();
            c.cache.url = "redis://127.0.0.1:1".into();
        })
        .unwrap_err();
        assert!(e.contains("cache.adapter \"redis\" needs Node"), "{e}");
        let sidecar = |ssr: &str, api: &str| {
            let mut c = crate::model::SsrConfig::default();
            (c.ssr_runtime, c.api_runtime) = (ssr.into(), api.into());
            c.sidecar_runtime().to_owned()
        };
        assert_eq!(sidecar("opon", "bun"), "bun");
        assert_eq!(sidecar("opon", "opon"), "node");
        assert_eq!(sidecar("deno", "opon"), "deno");
    }
}
