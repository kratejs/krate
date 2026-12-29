//! The static fallback parser for a plain `export default { ... }` literal
//! (Go internal/config/tsconfig.go), used when the embedded evaluator cannot
//! run a config that has no imports. Implemented on oxc_parser with the same
//! accepted subset: string, number, boolean and null literals, objects and
//! arrays.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrayExpressionElement, Expression, ObjectPropertyKind, PropertyKey, Statement,
};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};

use crate::gotype::{Any, DecodeError, GoMap, GoType, unmarshal};
use crate::json::{Json, format_float, go_quote};
use crate::model::{
    AttrMap, AuthConfig, Config, DeployConfig, GoApiDep, GoApiReplace, GoDep, GoExclude, GoReplace,
    HeadConfig, HeaderRule, ImagesConfig, PathAliases, PluginConfig, ReactConfig, Redirect,
    Rewrite, RouteCondition, SecurityConfig, SidecarConfig, StringList, attr_map_from,
    is_redirect_status,
};
use crate::native::NativeConfig;

/// A statically parsed value: Go's interface{} with int64 for integer
/// literals and float64 for the rest.
#[derive(Debug, Clone, PartialEq)]
pub enum SVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<SVal>),
    Obj(Vec<(String, SVal)>),
}

impl SVal {
    /// From a JSON-decoded `any` (numbers are float64).
    pub fn from_any(v: &Any) -> SVal {
        match v {
            Any::Null => SVal::Null,
            Any::Bool(b) => SVal::Bool(*b),
            Any::Number(f) => SVal::Float(*f),
            Any::String(s) => SVal::Str(s.clone()),
            Any::Array(a) => SVal::Arr(a.iter().map(SVal::from_any).collect()),
            Any::Object(m) => SVal::Obj(
                m.iter()
                    .map(|(k, v)| (k.clone(), SVal::from_any(v)))
                    .collect(),
            ),
        }
    }

    /// Go's %T.
    fn type_name(&self) -> &'static str {
        match self {
            SVal::Null => "<nil>",
            SVal::Bool(_) => "bool",
            SVal::Int(_) => "int64",
            SVal::Float(_) => "float64",
            SVal::Str(_) => "string",
            SVal::Arr(_) => "[]interface {}",
            SVal::Obj(_) => "map[string]interface {}",
        }
    }

    /// The value json.Marshal writes (maps sorted, last duplicate wins).
    pub fn to_json(&self) -> Json {
        match self {
            SVal::Null => Json::Null,
            SVal::Bool(b) => Json::Bool(*b),
            SVal::Int(i) => Json::int(*i),
            SVal::Float(f) => Json::Number(format_float(*f)),
            SVal::Str(s) => Json::String(s.clone()),
            SVal::Arr(a) => Json::Array(a.iter().map(SVal::to_json).collect()),
            SVal::Obj(pairs) => {
                Json::sorted_object(pairs.iter().map(|(k, v)| (k.clone(), v.to_json())))
            }
        }
    }

    fn get(&self, key: &str) -> Option<&SVal> {
        match self {
            SVal::Obj(p) => p.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            SVal::Str(s) => Some(s),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            SVal::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The object's entries with Go map semantics (last duplicate wins).
    fn entries(&self) -> Option<Vec<(String, SVal)>> {
        let SVal::Obj(pairs) = self else { return None };
        let mut out: Vec<(String, SVal)> = Vec::new();
        for (k, v) in pairs {
            if let Some(slot) = out.iter_mut().find(|(ek, _)| ek == k) {
                slot.1 = v.clone();
            } else {
                out.push((k.clone(), v.clone()));
            }
        }
        Some(out)
    }

    fn to_any(&self) -> Any {
        Any::from_json_lossy(&self.to_json())
    }
}

/// configInt: int64 or float64 truncated.
fn config_int(v: &SVal) -> Option<i64> {
    match v {
        SVal::Int(i) => Some(*i),
        SVal::Float(f) => Some(*f as i64),
        _ => None,
    }
}

fn config_strings(dst: &mut Vec<String>, v: &SVal) {
    if let SVal::Arr(items) = v {
        for item in items {
            if let SVal::Str(s) = item {
                dst.push(s.clone());
            }
        }
    }
}

fn interface_strings(arr: &[SVal]) -> Vec<String> {
    arr.iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect()
}

fn interface_string_map(m: &[(String, SVal)]) -> GoMap<String> {
    let mut out = GoMap(Some(Default::default()));
    for (k, v) in m {
        if let Some(s) = v.as_str() {
            out.insert(k.clone(), s.to_string());
        }
    }
    out
}

fn expected(what: &str, v: &SVal) -> String {
    format!("expected {what}, got {}", v.type_name())
}

/// Decodes v through JSON into a fresh value of T.
fn via_json<T: GoType + Default>(v: &SVal) -> Result<T, DecodeError> {
    let mut out = T::default();
    unmarshal(&v.to_json(), &mut out)?;
    Ok(out)
}

fn parse_sidecar(v: &SVal) -> Result<SidecarConfig, String> {
    let Some(m) = v.entries() else {
        return Err(format!("expected object, got {}", v.type_name()));
    };
    let mut sc = SidecarConfig::default();
    for (k, raw) in &m {
        match k.as_str() {
            "command" => {
                if let Some(s) = raw.as_str() {
                    sc.command = s.into();
                }
            }
            "args" => config_strings(&mut sc.args, raw),
            "cwd" => {
                if let Some(s) = raw.as_str() {
                    sc.cwd = s.into();
                }
            }
            "env" => {
                if let Some(em) = raw.entries() {
                    sc.env = interface_string_map(&em);
                }
            }
            "port" => {
                if let Some(n) = config_int(raw) {
                    sc.port = n;
                }
            }
            "target" => {
                if let Some(s) = raw.as_str() {
                    sc.target = s.into();
                }
            }
            "prefix" => {
                if let Some(s) = raw.as_str() {
                    sc.prefix = s.into();
                }
            }
            _ => {}
        }
    }
    Ok(sc)
}

fn route_conditions(v: Option<&SVal>) -> Result<Vec<RouteCondition>, String> {
    match v {
        None | Some(SVal::Null) => Ok(Vec::new()),
        Some(v) => via_json::<Vec<RouteCondition>>(v)
            .map_err(|_| "expected an array of { type, key, value } objects".to_string()),
    }
}

fn set_str(dst: &mut String, v: &SVal) -> Result<(), String> {
    match v.as_str() {
        Some(s) => {
            *dst = s.into();
            Ok(())
        }
        None => Err(expected("string", v)),
    }
}

fn set_bool(dst: &mut bool, v: &SVal) -> Result<(), String> {
    match v.as_bool() {
        Some(b) => {
            *dst = b;
            Ok(())
        }
        None => Err(expected("boolean", v)),
    }
}

fn int_of(v: &SVal) -> Option<i64> {
    config_int(v)
}

/// Go's applyConfigProp: applies one top-level key of a statically parsed
/// or normalized config.
pub(crate) fn apply_config_prop(cfg: &mut Config, key: &str, val: &SVal) -> Result<(), String> {
    let obj = || {
        val.entries()
            .ok_or_else(|| format!("expected object, got {}", val.type_name()))
    };
    match key {
        "entry" => set_str(&mut cfg.entry, val)?,
        "outDir" => set_str(&mut cfg.out_dir, val)?,
        "pagesDir" => set_str(&mut cfg.pages_dir, val)?,
        "publicDir" => set_str(&mut cfg.public_dir, val)?,
        "minify" => set_bool(&mut cfg.minify, val)?,
        "search" => set_bool(&mut cfg.search, val)?,
        "minifyHTML" => set_bool(&mut cfg.minify_html, val)?,
        "minifyCSS" => set_bool(&mut cfg.minify_css, val)?,
        "minifyJS" => set_bool(&mut cfg.minify_js, val)?,
        "sourcemap" => set_bool(&mut cfg.sourcemap, val)?,
        "sharedChunks" => {
            let mut b = false;
            set_bool(&mut b, val)?;
            cfg.shared_chunks = Some(b);
        }
        "basePath" => set_str(&mut cfg.base_path, val)?,
        "compat" => {
            for (k, v) in obj()? {
                match k.as_str() {
                    "mode" => {
                        if let Some(s) = v.as_str() {
                            cfg.compat.mode = s.into();
                        }
                    }
                    "userAgent" => {
                        if let Some(b) = v.as_bool() {
                            cfg.compat.user_agent = b;
                        }
                    }
                    _ => {}
                }
            }
        }
        "compress" => {
            for (k, v) in obj()? {
                match k.as_str() {
                    "brotli" => {
                        if let Some(b) = v.as_bool() {
                            cfg.compress.brotli = Some(b);
                        }
                    }
                    "gzip" => {
                        if let Some(b) = v.as_bool() {
                            cfg.compress.gzip = Some(b);
                        }
                    }
                    _ => {}
                }
            }
        }
        "head" => cfg.head = via_json::<HeadConfig>(val).map_err(|e| e.to_string())?,
        "auth" => cfg.auth = via_json::<AuthConfig>(val).map_err(|e| format!("auth: {e}"))?,
        "security" => cfg.security = via_json::<SecurityConfig>(val).map_err(|e| e.to_string())?,
        "headers" => cfg.headers = via_json::<Vec<HeaderRule>>(val).map_err(|e| e.to_string())?,
        "images" => cfg.images = via_json::<ImagesConfig>(val).map_err(|e| e.to_string())?,
        "react" => cfg.react = via_json::<ReactConfig>(val).map_err(|e| e.to_string())?,
        "deploy" => cfg.deploy = via_json::<DeployConfig>(val).map_err(|e| e.to_string())?,
        "spa" => match val.as_bool() {
            Some(b) => cfg.spa = Some(b),
            None => return Err(format!("spa: expected boolean, got {}", val.type_name())),
        },
        "viewTransitions" => match val {
            SVal::Bool(b) => cfg.view_transitions = if *b { "auto".into() } else { "off".into() },
            SVal::Str(s) => match s.trim().to_lowercase().as_str() {
                "" | "auto" | "on" | "true" => cfg.view_transitions = "auto".into(),
                "off" | "false" | "none" => cfg.view_transitions = "off".into(),
                _ => {
                    return Err(format!(
                        "viewTransitions: expected \"auto\" or \"off\", got {}",
                        go_quote(s)
                    ));
                }
            },
            _ => {
                return Err(format!(
                    "viewTransitions: expected boolean or string, got {}",
                    val.type_name()
                ));
            }
        },
        "ppr" => match val {
            SVal::Bool(b) => cfg.ppr = *b,
            SVal::Obj(_) => {
                cfg.ppr = true;
                if let Some(n) = val.get("revalidate") {
                    match n {
                        SVal::Int(i) => cfg.ppr_revalidate = *i,
                        SVal::Float(f) => cfg.ppr_revalidate = *f as i64,
                        _ => {
                            return Err(format!(
                                "ppr.revalidate: expected number, got {}",
                                n.type_name()
                            ));
                        }
                    }
                }
            }
            _ => {
                return Err(format!(
                    "ppr: expected boolean or object, got {}",
                    val.type_name()
                ));
            }
        },
        "server" => {
            for (k, v) in obj()? {
                match k.as_str() {
                    "host" => {
                        if let Some(s) = v.as_str() {
                            cfg.server.host = s.into();
                        }
                    }
                    "port" => {
                        if let Some(n) = int_of(&v) {
                            cfg.server.port = n;
                        }
                    }
                    "maxBodySize" => {
                        if let Some(n) = int_of(&v) {
                            cfg.server.max_body_size = n;
                        }
                    }
                    "trustProxy" => {
                        if let Some(b) = v.as_bool() {
                            cfg.server.trust_proxy = b;
                            cfg.server.trust_proxy_set = true;
                        }
                    }
                    "trustedProxies" => {
                        if let Some(n) = int_of(&v) {
                            cfg.server.trusted_proxies = n;
                        }
                    }
                    "shutdownTimeout" => {
                        if let Some(n) = int_of(&v) {
                            cfg.server.shutdown_timeout = n;
                        }
                    }
                    _ => {}
                }
            }
        }
        "cors" => {
            for (k, v) in obj()? {
                match k.as_str() {
                    "enabled" => {
                        if let Some(b) = v.as_bool() {
                            cfg.cors.enabled = b;
                        }
                    }
                    "origins" => config_strings(&mut cfg.cors.origins, &v),
                    "methods" => config_strings(&mut cfg.cors.methods, &v),
                    "headers" => config_strings(&mut cfg.cors.headers, &v),
                    "credentials" => {
                        if let Some(b) = v.as_bool() {
                            cfg.cors.credentials = b;
                        }
                    }
                    "maxAge" => {
                        if let Some(n) = int_of(&v) {
                            cfg.cors.max_age = n;
                        }
                    }
                    _ => {}
                }
            }
        }
        "api" => {
            let m = obj()?;
            if let Some((_, sc)) = m.iter().find(|(k, _)| k == "sidecar")
                && *sc != SVal::Null
            {
                cfg.api.sidecar = Some(parse_sidecar(sc).map_err(|e| format!("api.sidecar: {e}"))?);
            }
        }
        "seo" => {
            for (k, v) in obj()? {
                let s = v.as_str().unwrap_or("").to_string();
                let seo = &mut cfg.seo;
                match k.as_str() {
                    "baseUrl" => seo.base_url = s,
                    "siteName" => seo.site_name = s,
                    "description" => seo.description = s,
                    "image" => seo.image = s,
                    "titleTemplate" => seo.title_template = s,
                    "twitter" => seo.twitter = s,
                    "themeColor" => seo.theme_color = s,
                    "locale" => seo.locale = s,
                    "icon" => seo.icon = s,
                    _ => {}
                }
            }
        }
        "site" => {
            for (k, v) in obj()? {
                let s = v.as_str().unwrap_or("").to_string();
                let site = &mut cfg.site;
                match k.as_str() {
                    "htmlAttributes" | "bodyAttributes" => {
                        let Some(SVal::Obj(_)) = Some(&v) else {
                            return Err(format!(
                                "site.{k}: expected an object of attributes, got {}",
                                v.type_name()
                            ));
                        };
                        let any = v.to_any();
                        let map = any.as_object().cloned().unwrap_or_default();
                        let attrs: AttrMap =
                            attr_map_from(&map).map_err(|e| format!("site.{k}: {e}"))?;
                        if k == "htmlAttributes" {
                            site.html_attributes = attrs;
                        } else {
                            site.body_attributes = attrs;
                        }
                    }
                    "url" => site.url = s,
                    "name" => site.name = s,
                    "description" => site.description = s,
                    "image" => site.image = s,
                    "titleTemplate" => site.title_template = s,
                    "twitter" => site.twitter = s,
                    "themeColor" => site.theme_color = s,
                    "locale" => site.locale = s,
                    "icon" => site.icon = s,
                    _ => {}
                }
            }
        }
        "robots" => {
            for (k, v) in obj()? {
                let s = v.as_str().unwrap_or("").to_string();
                match k.as_str() {
                    "allow" => cfg.robots.allow = s,
                    "disallow" => cfg.robots.disallow = s,
                    "sitemap" => cfg.robots.sitemap = s,
                    _ => {}
                }
            }
        }
        "runtime" => {
            if let Some(s) = val.as_str() {
                cfg.runtime = s.into();
            }
        }
        "clientRuntime" => {
            let m = obj()?;
            if let Some((_, v)) = m.iter().find(|(k, _)| k == "exports") {
                match v.as_str() {
                    Some(s) => cfg.client_runtime.exports = s.into(),
                    None => {
                        return Err(format!(
                            "clientRuntime.exports: expected string, got {}",
                            v.type_name()
                        ));
                    }
                }
            }
        }
        "tsBaseDir" => {
            if let Some(s) = val.as_str() {
                cfg.ts_base_dir = s.into();
            }
        }
        "pathAliases" => {
            let mut p = PathAliases::default();
            if unmarshal(&val.to_json(), &mut p).is_ok() {
                cfg.path_aliases = p;
            }
        }
        "serverComponents" => config_strings(&mut cfg.server_components, val),
        "runtimeComponents" => config_strings(&mut cfg.runtime_components, val),
        "serverDirs" => config_strings(&mut cfg.server_dirs, val),
        "cssImportRoots" => config_strings(&mut cfg.css_import_roots, val),
        "runtimeDirs" => config_strings(&mut cfg.runtime_dirs, val),
        "hostFunctions" => config_strings(&mut cfg.host_functions, val),
        "hostDirs" => config_strings(&mut cfg.host_dirs, val),
        "native" => {
            cfg.native = Some(via_json::<NativeConfig>(val).map_err(|e| format!("native: {e}"))?);
        }
        "devServer" => {
            for (k, v) in obj()? {
                let ds = &mut cfg.dev_server;
                match k.as_str() {
                    "port" => match v {
                        SVal::Int(i) => ds.port = i,
                        SVal::Float(f) => ds.port = f as i64,
                        _ => {
                            return Err(format!(
                                "devServer.port: expected number, got {}",
                                v.type_name()
                            ));
                        }
                    },
                    "open" => set_bool(&mut ds.open, &v).map_err(|_| {
                        format!("devServer.open: expected boolean, got {}", v.type_name())
                    })?,
                    "overlay" => match v.as_bool() {
                        Some(b) => ds.overlay = Some(b),
                        None => {
                            return Err(format!(
                                "devServer.overlay: expected boolean, got {}",
                                v.type_name()
                            ));
                        }
                    },
                    "toolbar" => match v.as_bool() {
                        Some(b) => ds.toolbar = Some(b),
                        None => {
                            return Err(format!(
                                "devServer.toolbar: expected boolean, got {}",
                                v.type_name()
                            ));
                        }
                    },
                    "sourceLocations" => set_bool(&mut ds.source_locations, &v).map_err(|_| {
                        format!(
                            "devServer.sourceLocations: expected boolean, got {}",
                            v.type_name()
                        )
                    })?,
                    "host" => set_str(&mut ds.host, &v).map_err(|_| {
                        format!("devServer.host: expected string, got {}", v.type_name())
                    })?,
                    "editor" => set_str(&mut ds.editor, &v).map_err(|_| {
                        format!("devServer.editor: expected string, got {}", v.type_name())
                    })?,
                    "proxy" => {
                        let Some(m2) = v.entries() else {
                            return Err(format!(
                                "devServer.proxy: expected object, got {}",
                                v.type_name()
                            ));
                        };
                        ds.proxy = GoMap::default();
                        for (pfx, tv) in m2 {
                            match tv.as_str() {
                                Some(s) => ds.proxy.insert(pfx, s.into()),
                                None => {
                                    return Err(format!(
                                        "devServer.proxy[{}]: expected string, got {}",
                                        go_quote(&pfx),
                                        tv.type_name()
                                    ));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        "emitReact" => {}
        "markdown" => {
            for (k, v) in obj()? {
                let md = &mut cfg.markdown;
                match k.as_str() {
                    "gfm" => {
                        if let Some(b) = v.as_bool() {
                            md.gfm = b;
                        }
                    }
                    "headingAnchors" => {
                        if let Some(b) = v.as_bool() {
                            md.heading_anchors = b;
                        }
                    }
                    "admonitions" => {
                        if let Some(b) = v.as_bool() {
                            md.admonitions = b;
                        }
                    }
                    "codeHighlight" => {
                        if let Some(b) = v.as_bool() {
                            md.code_highlight = b;
                        }
                    }
                    "codeTheme" => {
                        md.set_code_theme(&v.to_any());
                    }
                    "math" => {
                        if let Some(b) = v.as_bool() {
                            md.math = b;
                        }
                    }
                    "mermaid" => {
                        if let Some(b) = v.as_bool() {
                            md.mermaid = b;
                        }
                    }
                    "plugins" => {
                        if let SVal::Arr(arr) = &v {
                            md.plugins = interface_strings(arr);
                        }
                    }
                    _ => {}
                }
            }
        }
        "goApi" => {
            for (k, v) in obj()? {
                let g = &mut cfg.go_api;
                match k.as_str() {
                    "enabled" => {
                        if let Some(b) = v.as_bool() {
                            g.enabled = Some(b);
                        }
                    }
                    "module" => {
                        if let Some(s) = v.as_str() {
                            g.module = s.into();
                        }
                    }
                    "tidy" => {
                        if let Some(b) = v.as_bool() {
                            g.tidy = Some(b);
                        }
                    }
                    "deps" => {
                        let SVal::Arr(arr) = &v else {
                            return Err(format!(
                                "goApi.deps: expected array, got {}",
                                v.type_name()
                            ));
                        };
                        for item in arr {
                            if item.entries().is_none() {
                                continue;
                            }
                            g.deps.push(GoApiDep {
                                path: item.get("path").and_then(SVal::as_str).unwrap_or("").into(),
                                version: item
                                    .get("version")
                                    .and_then(SVal::as_str)
                                    .unwrap_or("")
                                    .into(),
                            });
                        }
                    }
                    "replaces" => {
                        let SVal::Arr(arr) = &v else {
                            return Err(format!(
                                "goApi.replaces: expected array, got {}",
                                v.type_name()
                            ));
                        };
                        for item in arr {
                            if item.entries().is_none() {
                                continue;
                            }
                            g.replaces.push(GoApiReplace {
                                from: item.get("from").and_then(SVal::as_str).unwrap_or("").into(),
                                to: item.get("to").and_then(SVal::as_str).unwrap_or("").into(),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        "go" => {
            for (k, v) in obj()? {
                let g = &mut cfg.go;
                match k.as_str() {
                    "enabled" => {
                        if let Some(b) = v.as_bool() {
                            g.enabled = Some(b);
                        }
                    }
                    "module" => {
                        if let Some(s) = v.as_str() {
                            g.module = s.into();
                        }
                    }
                    "tidy" => {
                        if let Some(b) = v.as_bool() {
                            g.tidy = Some(b);
                        }
                    }
                    "apiEnabled" => {
                        if let Some(b) = v.as_bool() {
                            g.api_enabled = Some(b);
                        }
                    }
                    "componentDirs" | "apiDirs" => {
                        let SVal::Arr(arr) = &v else {
                            return Err(format!("go.{k}: expected array, got {}", v.type_name()));
                        };
                        let dirs = interface_strings(arr);
                        if k == "componentDirs" {
                            g.component_dirs = dirs;
                        } else {
                            g.api_dirs = dirs;
                        }
                    }
                    "deps" | "replaces" | "exclude" => {
                        let SVal::Arr(arr) = &v else {
                            return Err(format!("go.{k}: expected array, got {}", v.type_name()));
                        };
                        for item in arr {
                            if item.entries().is_none() {
                                continue;
                            }
                            let s = |key: &str| {
                                item.get(key)
                                    .and_then(SVal::as_str)
                                    .unwrap_or("")
                                    .to_string()
                            };
                            match k.as_str() {
                                "deps" => g.deps.push(GoDep {
                                    path: s("path"),
                                    version: s("version"),
                                }),
                                "replaces" => g.replaces.push(GoReplace {
                                    from: s("from"),
                                    to: s("to"),
                                }),
                                _ => g.exclude.push(GoExclude {
                                    path: s("path"),
                                    version: s("version"),
                                }),
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        "dce" => {
            for (k, v) in obj()? {
                let Some(b) = v.as_bool() else { continue };
                match k.as_str() {
                    "css" => cfg.dce.css = Some(b),
                    "js" => cfg.dce.js = Some(b),
                    "aggressive" => cfg.dce.aggressive = Some(b),
                    _ => {}
                }
            }
        }
        "fonts" => {
            for (k, v) in obj()? {
                match k.as_str() {
                    "preload" => {
                        if let Some(b) = v.as_bool() {
                            cfg.fonts.preload = Some(b);
                        }
                    }
                    "display" => {
                        if let Some(s) = v.as_str() {
                            cfg.fonts.display = s.into();
                        }
                    }
                    "preloadLimit" => {
                        if let SVal::Float(n) = v
                            && n >= 0.0
                        {
                            cfg.fonts.preload_limit = n as i64;
                        }
                    }
                    _ => {}
                }
            }
        }
        "tailwind" => {
            for (k, v) in obj()? {
                let t = &mut cfg.tailwind;
                match k.as_str() {
                    "enabled" => {
                        if let Some(b) = v.as_bool() {
                            t.enabled = b;
                            t.enabled_set = true;
                        }
                    }
                    "scanDirs" => {
                        let SVal::Arr(arr) = &v else {
                            return Err(format!(
                                "tailwind.scanDirs: expected array, got {}",
                                v.type_name()
                            ));
                        };
                        t.scan_dirs.extend(interface_strings(arr));
                    }
                    "content" => match &v {
                        SVal::Arr(arr) => t.content.extend(interface_strings(arr)),
                        SVal::Obj(_) => {
                            if let Some(SVal::Arr(files)) = v.get("files") {
                                t.content.extend(interface_strings(files));
                            }
                        }
                        _ => {}
                    },
                    "preflight" => {
                        if let Some(b) = v.as_bool() {
                            t.preflight = b;
                            t.preflight_set = true;
                        }
                    }
                    "strict" => {
                        if let Some(b) = v.as_bool() {
                            t.strict = b;
                        }
                    }
                    "darkMode" => {
                        if let Some(s) = v.as_str() {
                            t.dark_mode = s.into();
                        }
                    }
                    "executeConfig" => {
                        if let Some(b) = v.as_bool() {
                            t.execute_config = b;
                        }
                    }
                    _ => {}
                }
            }
        }
        "highlight" => {
            for (k, v) in obj()? {
                if k == "languages" {
                    match &v {
                        SVal::Str(l) => cfg.highlight.languages = StringList(vec![l.clone()]),
                        SVal::Arr(arr) => {
                            cfg.highlight.languages = StringList(interface_strings(arr))
                        }
                        _ => {}
                    }
                }
            }
        }
        "csp" => {
            for (k, v) in obj()? {
                match k.as_str() {
                    "enabled" => {
                        if let Some(b) = v.as_bool() {
                            cfg.csp.enabled = b;
                        }
                    }
                    "directive" => {
                        if let Some(s) = v.as_str() {
                            cfg.csp.directive = s.into();
                        }
                    }
                    _ => {}
                }
            }
        }
        "cache" => {
            for (k, v) in obj()? {
                let c = &mut cfg.cache;
                match k.as_str() {
                    "adapter" => {
                        if let Some(s) = v.as_str() {
                            c.adapter = s.into();
                        }
                    }
                    "url" => {
                        if let Some(s) = v.as_str() {
                            c.url = s.into();
                        }
                    }
                    "urlEnv" => {
                        if let Some(s) = v.as_str() {
                            c.url_env = s.into();
                        }
                    }
                    "prefix" => {
                        if let Some(s) = v.as_str() {
                            c.prefix = s.into();
                        }
                    }
                    "timeoutMs" => {
                        if let Some(n) = int_of(&v) {
                            c.timeout_ms = n;
                        }
                    }
                    "ttlSeconds" => {
                        if let Some(n) = int_of(&v) {
                            c.ttl_seconds = n;
                        }
                    }
                    "options" => {
                        if let (SVal::Obj(_), Any::Object(o)) = (&v, v.to_any()) {
                            c.options = GoMap::from_map(o);
                        }
                    }
                    _ => {}
                }
            }
        }
        "ssr" => {
            for (k, v) in obj()? {
                let s = &mut cfg.ssr;
                match k.as_str() {
                    "rendererPort" => s.renderer_port = int_of(&v).unwrap_or(s.renderer_port),
                    "timeout" => s.timeout = int_of(&v).unwrap_or(s.timeout),
                    "maxCacheSize" => s.max_cache_size = int_of(&v).unwrap_or(s.max_cache_size),
                    "nodeHeapLimit" => s.node_heap_limit = int_of(&v).unwrap_or(s.node_heap_limit),
                    "cacheMemory" => s.cache_memory = int_of(&v).unwrap_or(s.cache_memory),
                    "middlewareRuntime" => {
                        if let Some(x) = v.as_str() {
                            s.middleware_runtime = x.into();
                        }
                    }
                    "apiRuntime" => {
                        if let Some(x) = v.as_str() {
                            s.api_runtime = x.into();
                        }
                    }
                    "scriptcStrict" => {
                        if let Some(b) = v.as_bool() {
                            s.scriptc_strict = b;
                        }
                    }
                    "apiWorkers" => s.api_workers = int_of(&v).unwrap_or(s.api_workers),
                    "apiRouteWorkers" => {
                        let Some(routes) = v.entries() else {
                            return Err("ssr.apiRouteWorkers must be an object".into());
                        };
                        s.api_route_workers = GoMap(Some(Default::default()));
                        for (file, count) in routes {
                            let n = match count {
                                SVal::Int(i) => i,
                                SVal::Float(f) if (f as i64) as f64 == f => f as i64,
                                _ => 0,
                            };
                            if n < 1 {
                                return Err(format!(
                                    "ssr.apiRouteWorkers[{}] must be a positive integer",
                                    go_quote(&file)
                                ));
                            }
                            s.api_route_workers.insert(file, n);
                        }
                    }
                    "apiIsolation" => {
                        if let Some(b) = v.as_bool() {
                            s.api_isolation = b;
                        }
                    }
                    "nodeWorkers" => s.node_workers = int_of(&v).unwrap_or(s.node_workers),
                    "ssrRuntime" => {
                        if let Some(x) = v.as_str() {
                            s.ssr_runtime = x.into();
                        }
                    }
                    "rendererWorkers" => {
                        s.renderer_workers = int_of(&v).unwrap_or(s.renderer_workers)
                    }
                    "streaming" => {
                        if let Some(b) = v.as_bool() {
                            s.streaming = b;
                        }
                    }
                    _ => {}
                }
            }
        }
        "plugins" => {
            let SVal::Arr(arr) = val else {
                return Err(expected("array", val));
            };
            for (i, item) in arr.iter().enumerate() {
                if item.entries().is_none() {
                    return Err(format!(
                        "plugins[{i}]: expected object, got {}",
                        item.type_name()
                    ));
                }
                let mut pc = PluginConfig::default();
                if let Some(name) = item.get("name") {
                    match name.as_str() {
                        Some(s) => pc.name = s.into(),
                        None => {
                            return Err(format!(
                                "plugins[{i}].name: expected string, got {}",
                                name.type_name()
                            ));
                        }
                    }
                }
                if let Some(m) = item.get("module") {
                    match m.as_str() {
                        Some(s) => pc.module = s.into(),
                        None => {
                            return Err(format!(
                                "plugins[{i}].module: expected string, got {}",
                                m.type_name()
                            ));
                        }
                    }
                }
                if let Some(ord) = item.get("order") {
                    match ord {
                        SVal::Float(f) => pc.order = *f as i64,
                        _ => {
                            return Err(format!(
                                "plugins[{i}].order: expected number, got {}",
                                ord.type_name()
                            ));
                        }
                    }
                }
                if let Some(opts) = item.get("options") {
                    match opts.to_any() {
                        Any::Object(m) if matches!(opts, SVal::Obj(_)) => {
                            pc.options = GoMap::from_map(m)
                        }
                        _ => {
                            return Err(format!(
                                "plugins[{i}].options: expected object, got {}",
                                opts.type_name()
                            ));
                        }
                    }
                }
                cfg.plugins.push(pc);
            }
        }
        "redirects" => {
            let SVal::Arr(arr) = val else {
                return Err(expected("array", val));
            };
            for (i, item) in arr.iter().enumerate() {
                if item.entries().is_none() {
                    return Err(format!(
                        "redirects[{i}]: expected object, got {}",
                        item.type_name()
                    ));
                }
                let mut rd = Redirect::default();
                if let Some(s) = item.get("source").and_then(SVal::as_str) {
                    rd.source = s.into();
                }
                if let Some(s) = item.get("destination").and_then(SVal::as_str) {
                    rd.destination = s.into();
                }
                if let Some(b) = item.get("permanent").and_then(SVal::as_bool) {
                    rd.permanent = b;
                }
                if let Some(v) = item.get("statusCode")
                    && *v != SVal::Null
                {
                    let ok = matches!(v, SVal::Float(n) if is_redirect_status(*n as i64) && (*n as i64) as f64 == *n);
                    if !ok {
                        return Err(format!(
                            "redirects[{i}].statusCode: expected 301, 302, 303, 307 or 308, got {}",
                            go_sprint_v(v)
                        ));
                    }
                    if let SVal::Float(n) = v {
                        rd.status_code = *n as i64;
                    }
                }
                if let Some(b) = item.get("basePath").and_then(SVal::as_bool) {
                    rd.base_path = Some(b);
                }
                rd.has = route_conditions(item.get("has"))
                    .map_err(|e| format!("redirects[{i}].has: {e}"))?;
                rd.missing = route_conditions(item.get("missing"))
                    .map_err(|e| format!("redirects[{i}].missing: {e}"))?;
                cfg.redirects.push(rd);
            }
        }
        "rewrites" => {
            let SVal::Arr(arr) = val else {
                return Err(expected("array", val));
            };
            for (i, item) in arr.iter().enumerate() {
                if item.entries().is_none() {
                    return Err(format!(
                        "rewrites[{i}]: expected object, got {}",
                        item.type_name()
                    ));
                }
                let mut rw = Rewrite::default();
                if let Some(s) = item.get("source").and_then(SVal::as_str) {
                    rw.source = s.into();
                }
                if let Some(s) = item.get("destination").and_then(SVal::as_str) {
                    rw.destination = s.into();
                }
                rw.has = route_conditions(item.get("has"))
                    .map_err(|e| format!("rewrites[{i}].has: {e}"))?;
                rw.missing = route_conditions(item.get("missing"))
                    .map_err(|e| format!("rewrites[{i}].missing: {e}"))?;
                cfg.rewrites.push(rw);
            }
        }
        "content" | "checks" => {
            if !matches!(val, SVal::Obj(_)) {
                return Err(format!("expected object, got {}", val.type_name()));
            }
            let m = val.to_any().as_object().cloned().unwrap_or_default();
            if key == "content" {
                cfg.content = GoMap::from_map(m);
            } else {
                cfg.checks = GoMap::from_map(m);
            }
        }
        "i18n" => {
            obj()?;
            if let Some(s) = val.get("defaultLocale").and_then(SVal::as_str) {
                cfg.i18n.default_locale = s.into();
            }
            if let Some(SVal::Arr(arr)) = val.get("locales") {
                cfg.i18n.locales = interface_strings(arr);
            }
            if let Some(mm) = val.get("localeLabels").and_then(SVal::entries) {
                cfg.i18n.locale_labels = interface_string_map(&mm);
            }
            if let Some(s) = val.get("routing").and_then(SVal::as_str) {
                cfg.i18n.routing = s.into();
            }
        }
        "versions" => {
            obj()?;
            if let Some(s) = val.get("current").and_then(SVal::as_str) {
                cfg.versions.current = s.into();
            }
            if let Some(SVal::Arr(arr)) = val.get("versions") {
                cfg.versions.versions = interface_strings(arr);
            }
            if let Some(mm) = val.get("labels").and_then(SVal::entries) {
                cfg.versions.labels = interface_string_map(&mm);
            }
            if let Some(b) = val.get("banner").and_then(SVal::as_bool) {
                cfg.versions.banner = Some(b);
            }
        }
        "output" => set_str(&mut cfg.output, val)?,
        _ => {
            // Other keys go through a JSON round trip.
            let data = Json::Object(vec![(key.to_string(), val.to_json())]);
            let mut d = crate::gotype::Dec::new();
            let r = cfg.decode(&data, &mut d).and_then(|()| d.finish());
            if let Err(e) = r {
                return Err(format!("{key}: {e}"));
            }
        }
    }
    Ok(())
}

/// Go's %v of a parsed value (used for the statusCode message).
fn go_sprint_v(v: &SVal) -> String {
    match v {
        SVal::Null => "<nil>".into(),
        SVal::Bool(b) => b.to_string(),
        SVal::Int(i) => i.to_string(),
        SVal::Float(f) => crate::json::format_float_g(*f),
        SVal::Str(s) => s.clone(),
        SVal::Arr(a) => format!(
            "[{}]",
            a.iter().map(go_sprint_v).collect::<Vec<_>>().join(" ")
        ),
        SVal::Obj(p) => format!(
            "map[{}]",
            p.iter()
                .map(|(k, v)| format!("{k}:{}", go_sprint_v(v)))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    }
}

/// Why the static parse failed.
#[derive(Debug)]
pub(crate) enum StaticError {
    /// A value whose type does not match the schema (staticTypeError).
    Type(DecodeError),
    Msg(String),
}

/// Parses src as `export default { ... }` into cfg, returning the unknown-key
/// warnings.
pub(crate) fn parse_ts_config(src: &str, cfg: &mut Config) -> Result<Vec<String>, StaticError> {
    let props = parse_root(src).map_err(StaticError::Msg)?;
    // checkStaticTypes: decode the literal into an empty Config.
    let json = SVal::Obj(props.clone()).to_json();
    let mut probe = Config::default();
    if let Err(e) = unmarshal(&json, &mut probe) {
        return Err(StaticError::Type(e));
    }
    let warnings = crate::validate::unknown_key_warnings(&json);
    for (key, val) in &props {
        apply_config_prop(cfg, key, val)
            .map_err(|e| StaticError::Msg(format!("property {}: {e}", go_quote(key))))?;
    }
    Ok(warnings)
}

/// Line number (1-based) of a byte offset.
fn line_of(src: &str, off: u32) -> usize {
    src[..(off as usize).min(src.len())].matches('\n').count() + 1
}

/// The first token of the source text at a span, for error messages.
fn token_at(src: &str, start: u32) -> String {
    let rest = &src[(start as usize).min(src.len())..];
    let mut chars = rest.chars();
    let Some(c) = chars.next() else {
        return String::new();
    };
    if c.is_alphanumeric() || c == '_' || c == '$' {
        rest.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
            .collect()
    } else {
        c.to_string()
    }
}

fn parse_root(src: &str) -> Result<Vec<(String, SVal)>, String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, SourceType::ts()).parse();
    let first = ret.program.body.first();
    let expr = match first {
        Some(Statement::ExportDefaultDeclaration(decl)) => decl.declaration.as_expression(),
        _ => None,
    };
    let Some(expr) = expr else {
        let (tok, line) = match first {
            Some(s) => (token_at(src, s.span().start), line_of(src, s.span().start)),
            None => (String::new(), line_of(src, src.len() as u32)),
        };
        let want = if tok == "export" { "default" } else { "export" };
        return Err(format!(
            "expected {want}, got {} at line {line}",
            go_quote(&tok)
        ));
    };
    match expr.get_inner_expression() {
        Expression::ObjectExpression(o) => object_props(src, o),
        other => {
            let s = other.span().start;
            Err(format!(
                "expected {{, got {} at line {}",
                go_quote(&token_at(src, s)),
                line_of(src, s)
            ))
        }
    }
}

fn object_props(
    src: &str,
    o: &oxc_ast::ast::ObjectExpression<'_>,
) -> Result<Vec<(String, SVal)>, String> {
    let mut props = Vec::new();
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = p else {
            let s = p.span().start;
            return Err(format!(
                "expected property key (identifier or string), got {} at line {}",
                go_quote(&token_at(src, s)),
                line_of(src, s)
            ));
        };
        let computed = src.as_bytes().get(prop.span.start as usize) == Some(&b'[');
        let key = match &prop.key {
            PropertyKey::StaticIdentifier(id) if !computed => id.name.to_string(),
            PropertyKey::StringLiteral(s) if !computed => raw_string(src, s.span.start, s.span.end),
            k => {
                let s = k.span().start;
                return Err(format!(
                    "expected property key (identifier or string), got {} at line {}",
                    go_quote(&token_at(src, s)),
                    line_of(src, s)
                ));
            }
        };
        let after_key = src[prop.key.span().end as usize..].trim_start();
        if prop.shorthand || !after_key.starts_with(':') {
            let at = (src.len() - after_key.len()) as u32;
            return Err(format!(
                "expected :, got {} at line {}",
                go_quote(token_at(src, at).trim()),
                line_of(src, at)
            ));
        }
        let val = value(src, &prop.value).map_err(|e| format!("key {}: {e}", go_quote(&key)))?;
        props.push((key, val));
    }
    Ok(props)
}

/// The literal text between the quotes; the Go parser does not process
/// escapes.
fn raw_string(src: &str, start: u32, end: u32) -> String {
    let s = &src[start as usize..end as usize];
    if s.len() >= 2 {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

fn value(src: &str, e: &Expression<'_>) -> Result<SVal, String> {
    match e {
        Expression::StringLiteral(s) => Ok(SVal::Str(raw_string(src, s.span.start, s.span.end))),
        Expression::NumericLiteral(n) => {
            let raw = &src[n.span.start as usize..n.span.end as usize];
            if let Ok(i) = raw.parse::<i64>() {
                return Ok(SVal::Int(i));
            }
            match raw.parse::<f64>() {
                Ok(f) => Ok(SVal::Float(f)),
                Err(_) => Err(format!("invalid number {}", go_quote(raw))),
            }
        }
        Expression::BooleanLiteral(b) => Ok(SVal::Bool(b.value)),
        Expression::NullLiteral(_) => Ok(SVal::Null),
        Expression::ObjectExpression(o) => Ok(SVal::Obj(object_props(src, o)?)),
        Expression::ArrayExpression(a) => {
            let mut items = Vec::new();
            for el in &a.elements {
                match el {
                    ArrayExpressionElement::Elision(_) => continue,
                    ArrayExpressionElement::SpreadElement(s) => {
                        let at = s.span.start;
                        return Err(format!(
                            "unexpected token {} at line {}",
                            go_quote(&token_at(src, at)),
                            line_of(src, at)
                        ));
                    }
                    other => items.push(value(src, other.to_expression())?),
                }
            }
            Ok(SVal::Arr(items))
        }
        other => {
            let at = other.span().start;
            Err(format!(
                "unexpected token {} at line {}",
                go_quote(&token_at(src, at)),
                line_of(src, at)
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_literal_config() {
        let mut cfg = Config::go_default();
        let w = parse_ts_config(
            "export default { outDir: 'out', devServer: { port: 4000 }, typo: 1, plugins: [{ name: 'x', order: 5.0 }] }",
            &mut cfg,
        )
        .unwrap();
        assert_eq!(cfg.out_dir, "out");
        assert_eq!(cfg.dev_server.port, 4000);
        assert_eq!(w, vec!["unknown config key \"typo\" (ignored)"]);
    }

    #[test]
    fn rejects_non_literals() {
        let mut cfg = Config::go_default();
        let e = parse_ts_config("export default { a: foo }", &mut cfg).unwrap_err();
        match e {
            StaticError::Msg(m) => assert_eq!(m, "key \"a\": unexpected token \"foo\" at line 1"),
            StaticError::Type(_) => panic!("type error"),
        }
    }
}
