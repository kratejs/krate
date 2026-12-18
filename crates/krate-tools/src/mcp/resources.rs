//! The MCP resources and completions (Go's read*Resource, read*Template
//! and complete* in mcp/service.go).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::service::Service;
use super::{INTERNAL_ERROR, INVALID_PARAMS, RpcError};

/// A Go-encoded config value as JSON.
pub(super) fn go_json<T: krate_config::gotype::GoType>(v: &T) -> Value {
    serde_json::from_str(&krate_config::json::marshal(&v.encode())).unwrap_or(Value::Null)
}

/// Go's marshalJSON: two-space indent, no HTML escaping.
pub(super) fn pretty<T: serde::Serialize + ?Sized>(v: &T) -> String {
    super::tools::go_pretty(v)
}

fn json_resource(uri: &str, v: &Value) -> Value {
    json!({ "uri": uri, "mimeType": "application/json", "text": pretty(v) })
}

/// Go's walkContentFiles: markdown files under dir, slash-relative, sorted.
pub(super) fn walk_content_files(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(base, &p, out);
                continue;
            }
            let ext = p
                .extension()
                .map(|x| x.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if ext != "md" && ext != "mdx" {
                continue;
            }
            if let Ok(r) = p.strip_prefix(base) {
                out.push(r.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn schema_fields(schema: &BTreeMap<String, krate_build::content::Field>) -> Value {
    Value::Object(
        schema
            .iter()
            .map(|(k, f)| {
                (
                    k.clone(),
                    json!({ "type": f.ty.name(), "required": f.required }),
                )
            })
            .collect(),
    )
}

impl Service {
    /// Go's contentConfig: configured and plugin-contributed collections.
    pub(super) fn content_collections(
        &self,
    ) -> BTreeMap<String, krate_build::content::CollectionConfig> {
        self.config()
            .map(|c| krate_build::content::collections(&c))
            .unwrap_or_default()
    }

    /// Reads a fixed resource (`uri`) or a template (`tmpl` with the
    /// requested uri and its params).
    pub fn read_resource(
        &self,
        uri_or_tmpl: &str,
        templ: Option<(&str, &BTreeMap<String, String>)>,
    ) -> Result<Value, RpcError> {
        self.refresh_config();
        let cfg = self
            .config()
            .map_err(|e| RpcError::new(INTERNAL_ERROR, e))?;
        if let Some((uri, params)) = templ {
            return match uri_or_tmpl {
                "krate://page/{route}" => {
                    let route = format!(
                        "/{}",
                        params
                            .get("route")
                            .map_or("", |r| r.trim_start_matches('/'))
                    );
                    if route == "/" {
                        return Err(RpcError::new(
                            INVALID_PARAMS,
                            "krate://page requires a route, e.g. krate://page/about",
                        ));
                    }
                    let d = super::pages::page_detail(&self.root, &cfg, &route, "all")
                        .map_err(|e| RpcError::new(INVALID_PARAMS, e))?;
                    Ok(json_resource(
                        uri,
                        &serde_json::to_value(&d).unwrap_or_default(),
                    ))
                }
                "krate://docs/{slug}" => {
                    let slug = params.get("slug").map_or("", |s| s.trim_matches('/'));
                    match super::docs::lookup(slug) {
                        Some(d) => Ok(
                            json!({ "uri": uri, "mimeType": "text/markdown", "text": d.markdown }),
                        ),
                        None => Err(RpcError::new(
                            INVALID_PARAMS,
                            format!(
                                "no framework doc {}; use search_docs to find a slug",
                                super::policy::quote(slug)
                            ),
                        )),
                    }
                }
                other => Err(RpcError::new(
                    INTERNAL_ERROR,
                    format!("template {other} has no reader"),
                )),
            };
        }
        let uri = uri_or_tmpl;
        match uri {
            "krate://routes" => {
                let routes = super::pages::route_list(&self.root, &cfg)
                    .map_err(|e| RpcError::new(INTERNAL_ERROR, format!("listing routes: {e}")))?;
                Ok(json_resource(
                    uri,
                    &serde_json::to_value(&routes).unwrap_or_default(),
                ))
            }
            "krate://content" => {
                let mut cols = Map::new();
                for (name, c) in self.content_collections() {
                    let mut e = Map::new();
                    e.insert("name".into(), name.clone().into());
                    if !c.dir.is_empty() {
                        e.insert("dir".into(), c.dir.replace('\\', "/").into());
                    }
                    if !c.schema.is_empty() {
                        e.insert("fields".into(), schema_fields(&c.schema));
                    }
                    let abs = self.root.join(&c.dir);
                    let rel = abs.strip_prefix(&self.root).ok();
                    if rel.is_none() || c.dir.starts_with("..") || Path::new(&c.dir).is_absolute() {
                        continue;
                    }
                    let files = if abs.is_dir() {
                        walk_content_files(&abs)
                    } else {
                        Vec::new()
                    };
                    e.insert("count".into(), files.len().into());
                    if !files.is_empty() {
                        e.insert("files".into(), files.into());
                    }
                    cols.insert(name, Value::Object(e));
                }
                Ok(json_resource(uri, &Value::Object(cols)))
            }
            "krate://manifest" => {
                let path = Path::new(&cfg.out_dir).join(".krate/manifest.json");
                let Ok(data) = std::fs::read(&path) else {
                    return Ok(json_resource(uri, &json!({ "built": false })));
                };
                let v: Value = serde_json::from_slice(&data)
                    .map_err(|e| RpcError::new(INTERNAL_ERROR, format!("parsing manifest: {e}")))?;
                Ok(json_resource(uri, &v))
            }
            "krate://config" => Ok(json_resource(uri, &self.config_view(&cfg))),
            "krate://graph" => {
                let g = self
                    .site_graph()
                    .map_err(|e| RpcError::new(INTERNAL_ERROR, e))?;
                Ok(json_resource(uri, &g))
            }
            other => Err(RpcError::new(
                INTERNAL_ERROR,
                format!("resource {other} has no reader"),
            )),
        }
    }

    /// Go's configView: the curated config, paths relative to the root.
    fn config_view(&self, c: &krate_config::Config) -> Value {
        let rel = |p: &str| -> String {
            Path::new(p)
                .strip_prefix(&self.root)
                .map(|r| {
                    let s = r.to_string_lossy().replace('\\', "/");
                    if s.is_empty() { ".".into() } else { s }
                })
                .unwrap_or_else(|_| p.replace('\\', "/"))
        };
        let mut v = Map::new();
        v.insert("entry".into(), rel(&c.entry).into());
        v.insert("outDir".into(), rel(&c.out_dir).into());
        v.insert("pagesDir".into(), rel(&c.pages_dir).into());
        v.insert("publicDir".into(), rel(&c.public_dir).into());
        v.insert("minify".into(), c.minify.into());
        v.insert("sourcemap".into(), c.sourcemap.into());
        if !c.output.is_empty() {
            v.insert("output".into(), c.output.clone().into());
        }
        if c.dev_server.port != 0 || c.dev_server.open {
            v.insert(
                "devServer".into(),
                json!({ "port": c.dev_server.port, "open": c.dev_server.open }),
            );
        }
        for (k, list) in [
            ("serverComponents", &c.server_components),
            ("runtimeComponents", &c.runtime_components),
            ("serverDirs", &c.server_dirs),
            ("runtimeDirs", &c.runtime_dirs),
        ] {
            if !list.is_empty() {
                v.insert(k.into(), list.clone().into());
            }
        }
        if !c.redirects.is_empty() {
            v.insert("redirects".into(), go_json(&c.redirects));
        }
        if !c.rewrites.is_empty() {
            v.insert("rewrites".into(), go_json(&c.rewrites));
        }
        let seo = &c.seo;
        if !seo.base_url.is_empty()
            || !seo.site_name.is_empty()
            || !seo.description.is_empty()
            || !seo.image.is_empty()
        {
            v.insert(
                "seo".into(),
                json!({ "baseUrl": seo.base_url, "siteName": seo.site_name, "description": seo.description, "image": seo.image }),
            );
        }
        let r = &c.robots;
        if !r.allow.is_empty() || !r.disallow.is_empty() || !r.sitemap.is_empty() {
            v.insert(
                "robots".into(),
                json!({ "allow": r.allow, "disallow": r.disallow, "sitemap": r.sitemap }),
            );
        }
        if !c.plugins.is_empty() {
            let plugins: Vec<Value> = c
                .plugins
                .iter()
                .map(|p| {
                    json!({ "name": p.name, "module": p.module, "order": p.order, "options": go_json(&p.options) })
                })
                .collect();
            v.insert("plugins".into(), plugins.into());
        }
        let cols = self.content_collections();
        if !cols.is_empty() {
            let mut content = Map::new();
            for (name, cc) in cols {
                let mut info = Map::new();
                info.insert("dir".into(), cc.dir.replace('\\', "/").into());
                if !cc.schema.is_empty() {
                    info.insert("schema".into(), schema_fields(&cc.schema));
                }
                content.insert(name, Value::Object(info));
            }
            v.insert("content".into(), Value::Object(content));
        }
        let checks = go_json(&c.checks);
        if checks.as_object().is_some_and(|m| !m.is_empty()) {
            v.insert("checks".into(), checks);
        }
        let aliases: Vec<Value> = c
            .path_aliases
            .0
            .iter()
            .filter(|a| a.targets.0.as_ref().is_some_and(|t| !t.is_empty()))
            .map(|a| json!({ "prefix": a.prefix, "targets": a.targets.0.clone().unwrap_or_default() }))
            .collect();
        if !aliases.is_empty() {
            v.insert("pathAliases".into(), aliases.into());
        }
        Value::Object(v)
    }

    /// The completion values for a ref (None: no completion registered).
    pub fn complete(&self, ty: &str, name: &str, arg: &str) -> Option<Result<Vec<String>, String>> {
        let routes = || -> Result<Vec<String>, String> {
            let cfg = self.config()?;
            Ok(super::pages::route_list(&self.root, &cfg)?
                .into_iter()
                .map(|r| r.route)
                .collect())
        };
        let collections = || -> Result<Vec<String>, String> {
            Ok(self.content_collections().into_keys().collect())
        };
        let slugs = || -> Result<Vec<String>, String> {
            let cols = self.content_collections();
            if cols.len() != 1 {
                return Ok(Vec::new());
            }
            let c = cols.values().next().expect("one collection");
            if c.dir.is_empty() {
                return Ok(Vec::new());
            }
            let mut out: Vec<String> = walk_content_files(&self.root.join(&c.dir))
                .into_iter()
                .map(|f| match f.rfind('.') {
                    Some(i) if !f[i..].contains('/') => f[..i].to_string(),
                    _ => f,
                })
                .collect();
            out.sort();
            Ok(out)
        };
        Some(match (ty, name, arg) {
            ("ref/resource", "krate://page/{route}", "route") => routes(),
            ("ref/resource", "krate://docs/{slug}", "slug") => Ok(super::docs::slugs()),
            ("ref/prompt", "add-page", "template") => {
                Ok(["static", "content-list", "detail", "blank"]
                    .map(String::from)
                    .to_vec())
            }
            ("ref/prompt", "add-page" | "publish-content", "collection") => collections(),
            ("ref/prompt", "add-page", "route") => routes(),
            ("ref/tool", "edit_file", "route" | "path") => routes(),
            ("ref/tool", "read_page" | "explain", "route") => routes(),
            ("ref/tool", "read_content" | "create_content" | "edit_content", "collection") => {
                collections()
            }
            ("ref/tool", "read_content" | "create_content" | "edit_content", "slug") => slugs(),
            _ => return None,
        })
    }

    /// Go's assembleSiteGraph (the compiled site graph).
    pub(super) fn site_graph(&self) -> Result<Value, String> {
        Err("the site graph is not served by krate-rs yet".into())
    }
}
