//! Explicitly static GET handlers under pages/**/route.ts. The responses are
//! files, separate from the HTML page inventory and the runtime API sidecar.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use krate_bundler::{AppConfig, RolldownBundler, TierAnalyzer, node_eval::NodeEval};
use krate_config::Config;
use krate_diag::Diagnostic;
use krate_frontend::graph::{ImportKind, RenderMode, parse_module};
use serde::{Deserialize, Serialize};

use crate::{
    precompress::{Encoding, sibling_path, write_atomic},
    routes,
    site::UrlStyle,
};

#[derive(Deserialize)]
struct Response {
    body: String,
    headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct StaticRoute {
    pub url: String,
    pub file: String,
    pub content_type: String,
    pub headers: BTreeMap<String, String>,
}

pub(crate) fn build(
    app: &AppConfig,
    cfg: &Config,
    handlers: &[(PathBuf, String)],
) -> Result<Vec<String>, Vec<Diagnostic>> {
    let mut entries = vec![];
    for (source, pattern) in handlers {
        let emit = |entry: StaticRoute, bytes: Vec<u8>| {
            write_atomic(&app.out_dir.join(&entry.file[1..]), &bytes).map_err(|e| e.to_string())?;
            entries.push(entry);
            Ok(())
        };
        if let Err(e) = render(app, cfg, source, pattern, None, emit) {
            return Err(vec![
                Diagnostic::error(format!("building static GET {pattern}: {e}")).with_span(
                    source.to_string_lossy(),
                    0,
                    0,
                ),
            ]);
        }
    }
    // Check the completed tree so two handlers conflict in either order.
    // The server treats .gz and .br beside a file as encodings of that
    // file even if compression is disabled. A standalone archive is fine.
    for entry in &entries {
        let path = app.out_dir.join(&entry.file[1..]);
        for enc in [Encoding::Gzip, Encoding::Brotli] {
            let suffix = enc.extension();
            let base = if sibling_path(&path, enc).is_file() {
                entry.file.as_str()
            } else if let Some((base, ext)) = entry.file.rsplit_once('.')
                && ext.eq_ignore_ascii_case(suffix)
                && path.with_extension("").is_file()
                && sibling_path(&path.with_extension(""), enc).is_file()
            {
                base
            } else {
                continue;
            };
            return Err(vec![Diagnostic::error(format!(
                "static GET {} conflicts with another build output: {base}.{suffix} is the compressed sibling of {base}",
                entry.url
            ))]);
        }
    }
    if !entries.is_empty() {
        let bytes = serde_json::to_vec(&entries).expect("serializable static route manifest");
        write_atomic(&app.out_dir.join(".krate/static-routes.json"), &bytes)
            .map_err(|e| vec![Diagnostic::error(format!("writing static routes: {e}"))])?;
    }
    Ok(entries.into_iter().map(|e| e.url).collect())
}

pub(crate) fn render(
    app: &AppConfig,
    cfg: &Config,
    source: &Path,
    pattern: &str,
    requested: Option<&str>,
    mut emit: impl FnMut(StaticRoute, Vec<u8>) -> Result<(), String>,
) -> Result<(), String> {
    // Inspect the module before importing it. Never run a request-time
    // handler or any of its module-level side effects to discover its mode.
    let text = std::fs::read_to_string(source).map_err(|e| e.to_string())?;
    let info = parse_module(&source.to_string_lossy(), &text).map_err(|e| e.join("\n"))?;
    let dynamic = info.route.page_config.dynamic.as_str();
    let static_export = cfg.output == "static"
        && (dynamic == "error" || !info.exports.names.iter().any(|n| n == "dynamic"));
    if (dynamic != "force-static" && !static_export)
        || info.route.render_mode.0 != RenderMode::Ssg
        || !info.exports.names.iter().any(|n| n == "GET")
    {
        return Ok(());
    }
    if info.exports.has_default
        || info
            .imports
            .iter()
            .any(|r| !r.type_only && r.kind == ImportKind::ReexportAll)
        || info.exports.names.iter().any(|n| {
            matches!(
                n.as_str(),
                "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS"
            )
        })
    {
        return Err("a static route must export GET without any other HTTP methods, default exports or wildcard re-exports".into());
    }
    let sets = if pattern
        .split('/')
        .any(|s| crate::site::segment_param(s).is_some())
    {
        if !info.route.has_generate_static_params {
            return Err("dynamic paths require generateStaticParams".into());
        }
        crate::static_params::evaluate(app, source).map_err(|d| d.to_string())?
    } else {
        vec![routes::Params::new()]
    };
    let node = NodeEval {
        root: &app.root,
        runtime_dist: &app.runtime_dist,
        tiers: Some(Arc::new(TierAnalyzer::new(
            app.resolver.clone(),
            app.react_islands.clone(),
        ))),
        env: &app.script_env,
        bundler: &RolldownBundler,
    };
    let style = UrlStyle::from_config(cfg);
    let origin = if style.origin.is_empty() {
        "http://localhost"
    } else {
        &style.origin
    };
    for params in sets {
        let url = routes::fill_pattern(pattern, &params)?;
        // In dev only generate a requested path listed by the project.
        // Request-supplied parameters never flow into a static handler.
        if requested.is_some_and(|path| path != url) {
            continue;
        }
        let rel = &url[1..];
        if rel.split('/').any(|s| {
            !routes::portable_segment(s)
                || (s.starts_with('.') && s != ".well-known")
                || s.contains(['#', '%', '[', ']'])
        }) {
            return Err(format!("invalid static file path {url:?}"));
        }
        let path = app.out_dir.join(rel);
        if path.exists() {
            return Err(format!("{url} conflicts with another build output"));
        }
        let request_url = style.canonical(origin, &url);
        let request_url = request_url.trim_end_matches('/');
        let driver = format!(
            r#"import {{ GET }} from {module};
export default async function run() {{
  const response = await GET(new Request({request}), {{params: {params}}});
  if (!(response instanceof Response) || response.status !== 200)
    throw new Error("GET must return a 200 Response");
  return {{headers: Object.fromEntries(response.headers), body: Buffer.from(await response.arrayBuffer()).toString("base64")}};
}}"#,
            module = serde_json::json!(source),
            request = serde_json::json!(request_url),
            params = serde_json::json!(params),
        );
        let response: Response =
            serde_json::from_value(node.run(source.parent().unwrap_or(&app.root), &driver)?)
                .map_err(|e| e.to_string())?;
        let mut headers = response.headers;
        for name in headers.keys() {
            if matches!(
                name.as_str(),
                "set-cookie"
                    | "content-encoding"
                    | "transfer-encoding"
                    | "connection"
                    | "upgrade"
                    | "trailer"
            ) {
                return Err(format!("cannot serve {name} from a static file"));
            }
        }
        headers.remove("content-length");
        let content_type = headers.remove("content-type").unwrap_or_default();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(response.body)
            .map_err(|e| e.to_string())?;
        emit(
            StaticRoute {
                file: url.clone(),
                url,
                content_type,
                headers,
            },
            bytes,
        )?;
    }
    Ok(())
}
