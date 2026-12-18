//! Metadata and structure of a built page (Go's htmlinfo.go), read with the
//! HTML5 parser the checks use.

use std::collections::BTreeMap;

use scraper::{Html, Node};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct LinkInfo {
    pub rel: String,
    pub href: String,
    #[serde(rename = "as", skip_serializing_if = "String::is_empty")]
    pub as_: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct ScriptInfo {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub src: String,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub typ: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inline: bool,
    #[serde(rename = "inlineBytes", skip_serializing_if = "is_zero")]
    pub bytes: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct HeadingInfo {
    pub level: u8,
    pub text: String,
}

#[derive(Clone, Debug)]
pub(super) struct AnchorInfo {
    pub href: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct FormInfo {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
}

#[derive(Clone, Debug)]
pub(super) struct ImageInfo {
    pub src: String,
    pub alt: String,
    pub has_alt: bool,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct HtmlInfo {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lang: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub canonical: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<LinkInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<ScriptInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stylesheets: Vec<String>,
    #[serde(rename = "jsonLdTypes", skip_serializing_if = "Vec::is_empty")]
    pub json_ld: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub headings: Vec<HeadingInfo>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub landmarks: BTreeMap<String, i64>,
    #[serde(skip)]
    pub anchors: Vec<AnchorInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub forms: Vec<FormInfo>,
    #[serde(skip)]
    pub images: Vec<ImageInfo>,
    #[serde(skip_serializing_if = "is_zero")]
    pub buttons: usize,
    #[serde(rename = "textWords")]
    pub text_words: usize,
    #[serde(skip)]
    pub text: String,
    #[serde(rename = "inlineScripts", skip_serializing_if = "is_zero")]
    pub inline_js: usize,
}

type NodeRef<'a> = ego_tree::NodeRef<'a, Node>;

fn attr<'a>(n: NodeRef<'a>, key: &str) -> &'a str {
    match n.value() {
        Node::Element(e) => e.attr(key).unwrap_or(""),
        _ => "",
    }
}

fn has_attr(n: NodeRef<'_>, key: &str) -> bool {
    matches!(n.value(), Node::Element(e) if e.attr(key).is_some())
}

/// The text under a node without script and style, whitespace collapsed.
fn node_text(n: NodeRef<'_>) -> String {
    fn walk(c: NodeRef<'_>, out: &mut String) {
        match c.value() {
            Node::Text(t) => out.push_str(t),
            Node::Element(e) if matches!(e.name(), "script" | "style") => return,
            _ => {}
        }
        for ch in c.children() {
            walk(ch, out);
        }
    }
    let mut s = String::new();
    walk(n, &mut s);
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The raw text children of an element (script and style bodies).
fn node_raw(n: NodeRef<'_>) -> String {
    n.children()
        .filter_map(|c| match c.value() {
            Node::Text(t) => Some(t.to_string()),
            _ => None,
        })
        .collect()
}

fn ld_types(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            match m.get("@type") {
                Some(Value::String(s)) => out.push(s.clone()),
                Some(Value::Array(a)) => {
                    out.extend(a.iter().filter_map(|x| x.as_str().map(str::to_string)))
                }
                _ => {}
            }
            if let Some(Value::Array(g)) = m.get("@graph") {
                g.iter().for_each(|x| ld_types(x, out));
            }
        }
        Value::Array(a) => a.iter().for_each(|x| ld_types(x, out)),
        _ => {}
    }
}

const LANDMARKS: &[&str] = &[
    "header", "nav", "main", "aside", "footer", "section", "article",
];

/// Extracts metadata and structure from a built page.
pub(super) fn parse_html_info(doc: &str) -> HtmlInfo {
    let html = Html::parse_document(doc);
    let mut info = HtmlInfo::default();
    let mut text = String::new();
    walk(html.tree.root(), false, &mut info, &mut text);
    info.text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    info.text_words = info.text.split_whitespace().count();
    info
}

fn walk(n: NodeRef<'_>, mut in_body: bool, info: &mut HtmlInfo, text: &mut String) {
    match n.value() {
        Node::Element(e) => {
            let name = e.name();
            match name {
                "html" => info.lang = attr(n, "lang").to_string(),
                "title" => {
                    if info.title.is_empty() {
                        info.title = node_text(n);
                    }
                }
                "meta" => {
                    let mut key = attr(n, "name");
                    if key.is_empty() {
                        key = attr(n, "property");
                    }
                    if key.is_empty() && has_attr(n, "charset") {
                        info.meta
                            .insert("charset".into(), attr(n, "charset").to_string());
                    } else if !key.is_empty() {
                        info.meta
                            .insert(key.to_string(), attr(n, "content").to_string());
                    }
                    let h = attr(n, "http-equiv");
                    if !h.is_empty() {
                        info.meta
                            .insert(format!("http-equiv:{h}"), attr(n, "content").to_string());
                    }
                }
                "link" => {
                    let (rel, href) = (attr(n, "rel"), attr(n, "href"));
                    match rel {
                        "canonical" => info.canonical = href.to_string(),
                        "stylesheet" => info.stylesheets.push(href.to_string()),
                        _ => info.links.push(LinkInfo {
                            rel: rel.to_string(),
                            href: href.to_string(),
                            as_: attr(n, "as").to_string(),
                        }),
                    }
                }
                "script" => {
                    let typ = attr(n, "type");
                    if typ == "application/ld+json" {
                        if let Ok(v) = serde_json::from_str::<Value>(&node_raw(n)) {
                            ld_types(&v, &mut info.json_ld);
                        }
                        return;
                    }
                    let src = attr(n, "src");
                    if !src.is_empty() {
                        info.scripts.push(ScriptInfo {
                            src: src.to_string(),
                            typ: typ.to_string(),
                            ..Default::default()
                        });
                    } else {
                        info.inline_js += 1;
                        info.scripts.push(ScriptInfo {
                            typ: typ.to_string(),
                            inline: true,
                            bytes: node_raw(n).len(),
                            ..Default::default()
                        });
                    }
                    return;
                }
                "style" => return,
                "body" => in_body = true,
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => info.headings.push(HeadingInfo {
                    level: name.as_bytes()[1] - b'0',
                    text: node_text(n),
                }),
                "a" => {
                    let h = attr(n, "href");
                    if !h.is_empty() {
                        info.anchors.push(AnchorInfo {
                            href: h.to_string(),
                            text: node_text(n),
                        });
                    }
                }
                "img" => info.images.push(ImageInfo {
                    src: attr(n, "src").to_string(),
                    alt: attr(n, "alt").to_string(),
                    has_alt: has_attr(n, "alt"),
                }),
                "button" => info.buttons += 1,
                "form" => {
                    let mut f = FormInfo {
                        action: attr(n, "action").to_string(),
                        method: attr(n, "method").to_uppercase(),
                        fields: Vec::new(),
                    };
                    for c in n.descendants() {
                        if let Node::Element(ce) = c.value()
                            && matches!(ce.name(), "input" | "select" | "textarea")
                            && attr(c, "type") != "hidden"
                        {
                            let mut name = attr(c, "name");
                            if name.is_empty() {
                                name = attr(c, "id");
                            }
                            f.fields.push(format!("{}:{name}", ce.name()));
                        }
                    }
                    info.forms.push(f);
                }
                _ => {}
            }
            if in_body && LANDMARKS.contains(&name) {
                *info.landmarks.entry(name.to_string()).or_default() += 1;
            }
            let role = attr(n, "role");
            if in_body
                && matches!(
                    role,
                    "banner" | "navigation" | "main" | "complementary" | "contentinfo" | "search"
                )
            {
                *info.landmarks.entry(format!("role={role}")).or_default() += 1;
            }
        }
        Node::Text(t) if in_body => {
            text.push_str(t);
            text.push(' ');
        }
        _ => {}
    }
    for c in n.children() {
        walk(c, in_body, info, text);
    }
}

/// Head and body source of a document (get_rendered_html).
pub(super) fn split_html(doc: &str) -> (String, String) {
    let low = doc.to_ascii_lowercase();
    let mut head = String::new();
    if let (Some(hs), Some(he)) = (low.find("<head"), low.find("</head>"))
        && he > hs
    {
        head = doc[hs..he + "</head>".len()].to_string();
    }
    let body = low
        .find("<body")
        .map_or(String::new(), |bs| doc[bs..].to_string());
    (head, body)
}
