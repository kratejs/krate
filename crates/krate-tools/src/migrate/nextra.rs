//! Preserve document titles and simple navigation without loading a Next theme.
use super::{FileKind, PlannedFile, Report, join, target_path};
use std::collections::BTreeMap;

pub(super) fn adapt(rep: &mut Report, prefix: &str) {
    let Ok(data) = std::fs::read(join(&rep.root, "package.json")) else {
        return;
    };
    let Ok(pkg) = serde_json::from_slice::<serde_json::Value>(&data) else {
        return;
    };
    if !["dependencies", "devDependencies"]
        .iter()
        .any(|k| pkg[*k]["nextra"].is_string())
    {
        return;
    }
    let mut titles = BTreeMap::new();
    for file in &mut rep.files {
        if file.kind != FileKind::Page {
            continue;
        }
        let Some(rel) = file.target.strip_prefix("src/pages/") else {
            continue;
        };
        let Some(slug) = rel.strip_suffix(".mdx").or_else(|| rel.strip_suffix(".md")) else {
            continue;
        };
        if !slug.split('/').all(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        }) {
            continue;
        }
        let slug = slug.to_string();
        let body = file.text();
        let Some(title) = body
            .lines()
            .find_map(|s| s.strip_prefix("# "))
            .map(str::trim)
        else {
            continue;
        };
        if title.is_empty() || title.contains(['<', '>', '{', '}']) {
            continue;
        }
        if body.trim_start().starts_with("# ") {
            file.set_text(format!(
                "---\ntitle: {}\n---\n{body}",
                serde_json::to_string(title).unwrap()
            ));
            file.rewrites
                .push("preserved Nextra heading as page title".into());
        }
        titles.insert(slug, title.to_owned());
    }
    for f in &mut rep.files {
        if f.kind != FileKind::Page {
            continue;
        }
        let body = f.text();
        if !body.starts_with("---\ntype: posts\n") || !body.trim_end().ends_with("\n# Posts") {
            continue;
        }
        let Some((dir, "index.md" | "index.mdx")) = f
            .target
            .strip_prefix("src/pages/")
            .and_then(|s| s.rsplit_once('/'))
        else {
            continue;
        };
        let mut links = String::new();
        for (slug, title) in &titles {
            if let Some((folder, name)) = slug.rsplit_once('/')
                && folder == dir
                && name != "index"
                && !title.contains(['[', ']', '\\'])
            {
                links.push_str(&format!("\n- [{title}](/{slug})"));
            }
        }
        if !links.is_empty() {
            f.set_text(format!("{body}\n{links}\n"));
            f.rewrites.push("listed Nextra posts".into());
        }
    }
    rep.warn("Review Nextra theme styles, navigation and custom components. Krate does not run the Next theme.".to_string());
    let layout = "src/pages/_layout.tsx";
    if rep.files.iter().any(|f| f.kind == FileKind::Layout)
        || super::relocated::helper_path_taken(rep, "src/pages/_layout")
    {
        return;
    }
    let Ok(path) = target_path(&rep.root, &format!("{prefix}/_meta.json")) else {
        return;
    };
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return;
    };
    let Some(items) = meta.as_object() else {
        return;
    };
    let mut links = String::new();
    for (key, value) in items {
        if !titles.contains_key(key)
            || value.get("href").is_some()
            || value.get("display").is_some()
        {
            continue;
        }
        let Some(label) = value.as_str().or_else(|| value["title"].as_str()) else {
            continue;
        };
        let route = if key == "index" { "" } else { key };
        links.push_str(&format!(
            "    <li><a href=\"/{route}\">{{{}}}</a></li>\n",
            serde_json::to_string(label).unwrap()
        ));
    }
    if links.is_empty() {
        return;
    }
    let body = format!(
        "export default function Layout({{ children }}: {{ children: any }}) {{\n  return <><nav aria-label=\"Documentation\"><ul>\n{links}  </ul></nav>{{children}}</>\n}}\n"
    );
    let mut f = PlannedFile::new(FileKind::Layout, "", layout).with_content(body);
    f.rewrites
        .push("created navigation from local entries in _meta.json".into());
    rep.files.push(f);
}
