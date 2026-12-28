//! Krate's embedded framework docs (Go's kratedocs).

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/kratedocs.rs"));
}

/// One framework doc.
pub struct Doc {
    pub slug: String,
    pub markdown: &'static str,
}

/// Every doc, sorted by slug.
pub fn docs() -> Vec<Doc> {
    let mut out: Vec<Doc> = embedded::DOCS
        .iter()
        .map(|(rel, md)| Doc {
            slug: rel
                .strip_suffix(".md")
                .or_else(|| rel.strip_suffix(".mdx"))
                .unwrap_or(rel)
                .to_string(),
            markdown: md,
        })
        .collect();
    out.sort_by(|a, b| a.slug.cmp(&b.slug));
    out
}

/// Go's Lookup.
pub fn lookup(slug: &str) -> Option<Doc> {
    let clean = slug.trim().trim_matches('/');
    let clean = clean.strip_suffix(".md").unwrap_or(clean);
    let clean = clean.strip_suffix(".mdx").unwrap_or(clean);
    if clean.is_empty() {
        return None;
    }
    docs().into_iter().find(|d| d.slug == clean)
}

/// Go's Slugs.
pub fn slugs() -> Vec<String> {
    docs().into_iter().map(|d| d.slug).collect()
}
