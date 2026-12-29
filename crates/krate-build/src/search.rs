//! Public search has one publication boundary for both engines and build modes.
use crate::docs::{DocsOptions, DocsSite};
use krate_config::Config;
use scraper::{ElementRef, Html, Selector};
use std::path::Path;

pub fn engine(cfg: &Config) -> Option<&'static str> {
    if cfg.search {
        return Some("pagefind");
    }
    DocsOptions::from_config(cfg)
        .filter(|o| o.search.enabled)
        .map(|o| {
            if o.search.engine == "pagefind" {
                "pagefind"
            } else {
                "json"
            }
        })
}

#[derive(Default, serde::Serialize)]
struct Section {
    title: String,
    path: String,
    section: String,
    content: String,
    filters: std::collections::BTreeMap<String, Vec<String>>,
    keywords: Vec<String>,
}

fn parts(
    doc: &Html,
    url: &str,
    page: Option<&crate::docs::DocPage>,
    standalone: bool,
) -> Vec<Section> {
    let select = |q| Selector::parse(q).unwrap();
    if doc.select(&select("meta[http-equiv=refresh i], [data-krate-private], [data-krate-draft], meta[name=robots i][content*=noindex i], meta[name=robots i][content=none i]")).next().is_some() { return vec![]; }
    let body_selector = select("[data-pagefind-body]");
    let bodies: Vec<_> = doc.select(&body_selector).collect();
    if bodies.is_empty()
        || page.is_none()
            && (!standalone
                || bodies
                    .iter()
                    .any(|b| b.attr("data-krate-search") != Some("public")))
    {
        return vec![];
    }
    let mut item = Section {
        path: url.into(),
        ..Default::default()
    };
    if let Some(p) = page {
        item.title = p.title.clone();
        item.keywords = p.keywords.clone();
        for (name, values) in [("tags", &p.tags), ("categories", &p.categories)] {
            if !values.is_empty() {
                item.filters.insert(name.into(), values.clone());
            }
        }
    } else {
        item.title = doc
            .select(&select("h1"))
            .next()
            .or_else(|| doc.select(&select("title")).next())
            .map(|e| e.text().collect())
            .unwrap_or_else(|| url.into());
    }
    if let Some(lang) = doc.root_element().attr("lang") {
        item.filters.insert("language".into(), vec![lang.into()]);
    }
    for el in doc.select(&select("[data-pagefind-filter]")) {
        if let Some((key, value)) = el
            .attr("data-pagefind-filter")
            .and_then(|v| v.split_once(':'))
        {
            item.filters
                .entry(key.trim().to_owned())
                .or_default()
                .push(value.trim().to_owned());
        }
    }
    let mut items = vec![item];
    for body in bodies {
        for node in body.descendants() {
            if node.ancestors().filter_map(ElementRef::wrap).any(|e| {
                e.attr("data-pagefind-ignore").is_some()
                    || matches!(e.value().name(), "script" | "style" | "template")
            }) {
                continue;
            }
            if let Some(e) = ElementRef::wrap(node) {
                if matches!(e.value().name(), "h2" | "h3" | "h4" | "h5" | "h6")
                    && let Some(id) = e.attr("id")
                    && e.attr("data-pagefind-ignore").is_none()
                {
                    let first = &items[0];
                    items.push(Section {
                        title: first.title.clone(),
                        path: format!("{url}#{id}"),
                        section: e.attr("aria-label").map(str::to_owned).unwrap_or_else(|| {
                            e.text()
                                .collect::<String>()
                                .trim_end_matches('#')
                                .trim()
                                .to_owned()
                        }),
                        filters: first.filters.clone(),
                        ..Default::default()
                    });
                }
            } else if let Some(text) = node.value().as_text() {
                let content = &mut items.last_mut().unwrap().content;
                for word in text.split_whitespace() {
                    if !content.is_empty() {
                        content.push(' ');
                    }
                    content.push_str(word);
                }
            }
        }
    }
    items
}

pub fn publish<'a>(
    cfg: &Config,
    docs: Option<&DocsSite>,
    out: &Path,
    routes: impl Iterator<Item = (&'a str, &'a str)>,
) -> Result<Vec<(String, String)>, String> {
    let base = crate::site::base_url_path(cfg);
    let mut files = vec![];
    let mut records = vec![];
    let protected: Vec<_> = cfg
        .auth
        .protect
        .iter()
        .map(|p| krate_config::routesource::auth_pattern(&p.source).flatten())
        .collect();
    let redirects: Vec<_> = cfg
        .redirects
        .iter()
        .map(|r| {
            krate_config::routesource::compile_js(&r.source)
                .ok()
                .and_then(|s| regex::Regex::new(&s.pattern).ok())
        })
        .collect();
    let pages: std::collections::HashMap<_, _> = docs
        .into_iter()
        .filter(|s| s.opts.search.enabled)
        .flat_map(|s| s.pages.iter())
        .filter(|p| !p.draft)
        .map(|p| (p.url.trim_end_matches('/'), p))
        .collect();
    let pagefind = engine(cfg) == Some("pagefind");
    for (url, file) in routes {
        let page = pages.get(url.trim_end_matches('/')).copied();
        if page.is_none() && !cfg.search {
            continue;
        }
        if redirects.iter().any(|r| {
            r.as_ref()
                .is_none_or(|r| r.is_match(url) || r.is_match(url.trim_end_matches('/')))
        }) {
            continue;
        }
        let html = std::fs::read_to_string(out.join(file)).map_err(|e| format!("{file}: {e}"))?;
        let sections = parts(
            &Html::parse_document(&html),
            &format!("{base}{url}"),
            page,
            cfg.search,
        );
        if !sections.is_empty() {
            if protected.iter().any(|r| {
                r.as_ref()
                    .is_none_or(|r| r.is_match(url) || r.is_match(&format!("{base}{url}")))
            }) {
                if page.is_some() {
                    continue;
                }
                return Err(format!(
                    "{url} is protected by auth.protect. Remove its public search marker or exclude the page with data-krate-private."
                ));
            }
            if pagefind {
                let mut tags = String::new();
                for (key, values) in &sections[0].filters {
                    if matches!(key.as_str(), "language" | "tags" | "categories") {
                        for value in values {
                            tags.push_str(&format!(
                                r#"<meta data-pagefind-filter="{key}" content="{}">"#,
                                krate_diag::escape::html_attr(value)
                            ));
                        }
                    }
                }
                files.push((
                    file.to_owned(),
                    html.replacen("</head>", &format!("{tags}</head>"), 1),
                ));
            }
            records.extend(sections);
        }
    }
    records.sort_by(|a, b| a.path.cmp(&b.path));
    files.sort();
    let bytes = serde_json::to_vec(&records).map_err(|e| e.to_string())?;
    if bytes.len() > 2_000_000 && engine(cfg) == Some("json") {
        krate_diag::errln!("search: JSON index exceeds 2 MB. Consider the Pagefind engine.");
    }
    crate::precompress::write_atomic(&out.join("docs/data/search-index.json"), &bytes)
        .map_err(|e| e.to_string())?;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_and_redirected_pages_stay_out() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config {
            search: true,
            ..Default::default()
        };
        cfg.auth.protect.push(krate_config::AuthProtect {
            source: "/teams/:id".into(),
            ..Default::default()
        });
        cfg.redirects.push(krate_config::Redirect {
            source: "/old".into(),
            destination: "/new".into(),
            ..Default::default()
        });
        std::fs::write(
            dir.path().join("page.html"),
            r#"<main data-pagefind-body data-krate-search="public">secret</main>"#,
        )
        .unwrap();
        let run = |url| publish(&cfg, None, dir.path(), [(url, "page.html")].into_iter());
        assert!(
            run("/teams/demo/settings/")
                .unwrap_err()
                .contains("auth.protect")
        );
        assert!(run("/old/").unwrap().is_empty());
    }
    #[test]
    fn public_sections_and_revocation() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = Config {
            search: true,
            ..Default::default()
        };
        let run = |marker: &str| {
            let html = format!(
                r#"<html lang="fr"><body {marker}><main data-pagefind-body data-krate-search="public"><h1>Guide</h1>{}<h2 id="late">Late</h2>needle<span data-pagefind-ignore>SECRET</span></main></body></html>"#,
                "x".repeat(900)
            );
            std::fs::write(tmp.path().join("a.html"), html).unwrap();
            let files = publish(&cfg, None, tmp.path(), [("/a/", "a.html")].into_iter()).unwrap();
            let index =
                std::fs::read_to_string(tmp.path().join("docs/data/search-index.json")).unwrap();
            assert!(!index.contains("SECRET"));
            (files, index)
        };
        let (files, index) = run("");
        assert_eq!(files[0].0, "a.html");
        assert!(index.contains("/a/#late") && index.contains("needle"));
        for marker in ["data-krate-private", "data-krate-draft"] {
            assert_eq!(run(marker), (vec![], "[]".into()));
        }
        for html in [
            "<main data-pagefind-body>private</main>",
            "<meta name=robots content=noindex><main data-pagefind-body data-krate-search=public>hidden</main>",
        ] {
            assert!(parts(&Html::parse_document(html), "/", None, true).is_empty());
        }
    }
}
