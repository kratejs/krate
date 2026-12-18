//! Page metadata: `export const metadata` and `generateMetadata` of the
//! page and its layouts, merged as Next.js (and Go) merge them and written
//! as head tags.
//!
//! Each module's object is evaluated at build time (see
//! [`crate::params::Evaluation`]) and merged from the root layout to the
//! page, a later key replacing an earlier one. A string `title` takes the
//! `title.template` of the nearest layout above it; `title.default` is the
//! title of a segment's own page when it sets none; `title.absolute`
//! skips the templates. The tags form a head part ranked below the page's
//! own `<Head>`, so the document's title template, deduplication and
//! social defaults apply to them as to any head tag.

use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Map, Value};

use crate::client::ClientCompiler;
use crate::params::{Evaluation, ScriptEnv};
use crate::tiers::TierAnalyzer;

/// The head tags of a page's metadata (layouts first, then the page), or
/// None when none of them exports any. `params` are the route's params.
pub(crate) fn head_part(
    chain: &[&Path],
    params: &Value,
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
    hosts: Option<&dyn crate::sources::HostProvider>,
) -> Option<String> {
    let script = ScriptEnv {
        resolver: Some(std::sync::Arc::new(tiers.resolver().clone())),
        ..Default::default()
    };
    let args = format!(
        "{{ params: {}, searchParams: {{}} }}",
        serde_json::to_string(params).unwrap_or_else(|_| "{}".into())
    );
    let mut objects = Vec::new();
    for path in chain {
        let Ok(source) = compiler.read(&path.to_string_lossy()) else {
            continue;
        };
        let (name, args) = if source.contains("generateMetadata") {
            ("generateMetadata", Some(args.as_str()))
        } else if source.contains("metadata") {
            ("metadata", None)
        } else {
            continue;
        };
        let key = path.to_string_lossy().into_owned();
        if args.is_none()
            && let Some(cached) = compiler.metadata.lock().expect("metadata").get(&key)
        {
            objects.extend(cached.clone());
            continue;
        }
        let ev = Evaluation {
            page: path,
            tiers,
            compiler,
            hosts,
            script: &script,
        };
        let value = match ev.export(name, args, &|v| v.is_object()) {
            Ok(Value::Object(m)) => Some(m),
            _ => None,
        };
        if args.is_none() {
            compiler
                .metadata
                .lock()
                .expect("metadata")
                .insert(key, value.clone());
        }
        objects.extend(value);
    }
    if objects.is_empty() {
        return None;
    }
    Some(render(&merge(&objects)))
}

/// Merges the metadata objects of a page's segments (root first).
pub(crate) fn merge(objects: &[Map<String, Value>]) -> Map<String, Value> {
    let mut out = Map::new();
    let mut template: Option<String> = None;
    for m in objects {
        let parent = template.clone();
        for (k, v) in m {
            if k == "title" {
                if let Some(t) = resolve_title(v, parent.as_deref()) {
                    out.insert("title".into(), Value::String(t));
                }
                if let Some(t) = v.get("template").and_then(Value::as_str) {
                    template = Some(t.to_owned());
                }
            } else {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

fn resolve_title(v: &Value, template: Option<&str>) -> Option<String> {
    let apply = |t: &str| match template {
        Some(tpl) if tpl.contains("%s") => tpl.replace("%s", t),
        _ => t.to_owned(),
    };
    match v {
        Value::String(s) => Some(apply(s)),
        Value::Object(o) => {
            if let Some(a) = o.get("absolute").and_then(Value::as_str) {
                Some(a.to_owned())
            } else {
                o.get("default").and_then(Value::as_str).map(apply)
            }
        }
        _ => None,
    }
}

/// The head tags of merged metadata.
pub(crate) fn render(m: &Map<String, Value>) -> String {
    let mut out = String::new();
    let text = |v: Option<&Value>| -> Option<String> {
        match v? {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Array(a) => {
                let parts: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                (!parts.is_empty()).then(|| parts.join(", "))
            }
            _ => None,
        }
    };
    if let Some(t) = text(m.get("title")) {
        let _ = writeln!(out, "<title>{}</title>", krate_diag::escape::html(&t));
    }
    let mut meta = |attr: &str, key: &str, value: Option<String>| {
        if let Some(v) = value {
            let _ = writeln!(
                out,
                "<meta {attr}=\"{key}\" content=\"{}\">",
                krate_diag::escape::html_attr(&v)
            );
        }
    };
    meta("name", "description", text(m.get("description")));
    meta("name", "keywords", text(m.get("keywords")));
    meta("name", "robots", robots(m.get("robots")));
    if let Some(Value::Object(og)) = m.get("openGraph") {
        meta("property", "og:title", text(og.get("title")));
        meta("property", "og:description", text(og.get("description")));
        meta("property", "og:url", text(og.get("url")));
        meta("property", "og:site_name", text(og.get("siteName")));
        meta("property", "og:type", text(og.get("type")));
        for url in image_urls(og.get("images")) {
            meta("property", "og:image", Some(url));
        }
    }
    if let Some(Value::Object(tw)) = m.get("twitter") {
        meta("name", "twitter:card", text(tw.get("card")));
        meta("name", "twitter:title", text(tw.get("title")));
        meta("name", "twitter:description", text(tw.get("description")));
        for url in image_urls(tw.get("images")) {
            meta("name", "twitter:image", Some(url));
        }
    }
    if let Some(c) = m
        .get("alternates")
        .and_then(|a| a.get("canonical"))
        .and_then(Value::as_str)
    {
        let _ = writeln!(
            out,
            "<link rel=\"canonical\" href=\"{}\">",
            krate_diag::escape::html_attr(c)
        );
    }
    out
}

fn robots(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Object(o) => {
            let flag = |k: &str, yes: &str, no: &str| match o.get(k).and_then(Value::as_bool) {
                Some(true) => Some(yes.to_owned()),
                Some(false) => Some(no.to_owned()),
                None => None,
            };
            let parts: Vec<String> = [
                flag("index", "index", "noindex"),
                flag("follow", "follow", "nofollow"),
            ]
            .into_iter()
            .flatten()
            .collect();
            (!parts.is_empty()).then(|| parts.join(", "))
        }
        _ => None,
    }
}

fn image_urls(v: Option<&Value>) -> Vec<String> {
    let one = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(o) => o.get("url").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    };
    match v {
        Some(Value::Array(a)) => a.iter().filter_map(one).collect(),
        Some(v) => one(v).into_iter().collect(),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn titles_take_the_nearest_layout_template() {
        let root = obj(
            serde_json::json!({"title": {"default": "Home", "template": "%s - Site"}, "description": "root"}),
        );
        let docs = obj(serde_json::json!({"title": {"template": "%s | Docs"}}));
        let page = obj(serde_json::json!({"title": "Intro", "openGraph": {"title": "OG"}}));
        let m = merge(&[root.clone(), docs, page]);
        assert_eq!(m["title"], "Intro | Docs");
        assert_eq!(m["description"], "root");
        let m = merge(&[root.clone(), obj(serde_json::json!({"title": "About"}))]);
        assert_eq!(m["title"], "About - Site");
        let m = merge(std::slice::from_ref(&root));
        assert_eq!(m["title"], "Home");
        let m = merge(&[
            root,
            obj(serde_json::json!({"title": {"absolute": "Alone"}})),
        ]);
        assert_eq!(m["title"], "Alone");
    }

    #[test]
    fn renders_head_tags() {
        let html = render(&obj(serde_json::json!({
            "title": "A & B",
            "description": "d",
            "keywords": ["x", "y"],
            "robots": {"index": false, "follow": true},
            "openGraph": {"title": "OG", "images": [{"url": "/a.png"}, "/b.png"]},
            "alternates": {"canonical": "https://example.com/a"}
        })));
        assert!(html.contains("<title>A &amp; B</title>"), "{html}");
        assert!(
            html.contains("<meta name=\"keywords\" content=\"x, y\">"),
            "{html}"
        );
        assert!(
            html.contains("<meta name=\"robots\" content=\"noindex, follow\">"),
            "{html}"
        );
        assert!(
            html.contains("<meta property=\"og:image\" content=\"/b.png\">"),
            "{html}"
        );
        assert!(
            html.contains("<link rel=\"canonical\" href=\"https://example.com/a\">"),
            "{html}"
        );
    }
}
