//! The Markdown form of the docs pages: `<page>/index.md`, which the "Copy
//! page" button of a docs theme copies, and the pages of `llms-full.txt`.
//!
//! It is the page's source with only the title and description of its
//! frontmatter, without MDX imports and exports, and with links that work
//! outside the page: relative ones become site paths with the base path.

use std::path::{Component, PathBuf};

use crate::docs::{DocPage, DocsSite};

/// The file of a page's Markdown in the output, with `/`.
pub fn file(page: &DocPage) -> String {
    format!("{}index.md", page.url.trim_start_matches('/'))
}

/// The page's Markdown, with its frontmatter.
pub fn document(page: &DocPage, pages: &[DocPage], base: &str) -> String {
    let text = krate_markdown::frontmatter::json_string;
    let mut out = format!("---\ntitle: {}\n", text(&page.title));
    if !page.description.is_empty() {
        out.push_str(&format!("description: {}\n", text(&page.description)));
    }
    out.push_str("---\n\n");
    out.push_str(&body(page, pages, base));
    out
}

/// The page's Markdown after the frontmatter.
pub fn body(page: &DocPage, pages: &[DocPage], base: &str) -> String {
    let source = &page.entry.body;
    let mut relative = 0;
    krate_markdown::source::portable(source, &mut |dest, image| {
        relative += usize::from(image && is_relative(dest));
        None
    });
    // The built files of the page's own images, in the order they are
    // written. Another number (images in components) leaves them as written.
    let images = built_images(&page.entry.html, base);
    let mut images = (images.len() == relative).then(|| images.into_iter());
    krate_markdown::source::portable(source, &mut |dest, image| {
        if let Some(path) = dest.strip_prefix('/') {
            let based = path.starts_with('/')
                || base.is_empty()
                || dest == base
                || dest.starts_with(&format!("{base}/"));
            return (!based).then(|| format!("{base}{dest}"));
        }
        if !is_relative(dest) {
            return None;
        }
        if image {
            return images.as_mut()?.next();
        }
        let (path, rest) = dest.split_at(dest.find(['?', '#']).unwrap_or(dest.len()));
        let url = page_of_source(page, pages, path)
            .map(|p| p.url.clone())
            .unwrap_or_else(|| join(&page.url, path));
        Some(format!("{base}{url}{rest}"))
    })
}

/// Whether a destination is relative to the page: not a fragment, not a
/// site path and without a scheme.
fn is_relative(dest: &str) -> bool {
    let scheme = dest.split_once(':').is_some_and(|(s, _)| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    !dest.is_empty() && !dest.starts_with(['/', '#', '?', '{']) && !scheme
}

/// The page a link to a Markdown file (`../guide/intro.md`) means.
fn page_of_source<'p>(from: &DocPage, pages: &'p [DocPage], path: &str) -> Option<&'p DocPage> {
    if !(path.ends_with(".md") || path.ends_with(".mdx")) {
        return None;
    }
    let mut target = PathBuf::new();
    for c in from.source.parent()?.join(path).components() {
        match c {
            Component::ParentDir => {
                target.pop();
            }
            Component::CurDir => {}
            c => target.push(c),
        }
    }
    pages.iter().find(|p| p.source == target)
}

/// `path` as a browser resolves it on the page at `url` (which ends with
/// a slash).
fn join(url: &str, path: &str) -> String {
    let mut segs: Vec<&str> = url.split('/').filter(|s| !s.is_empty()).collect();
    let slash = path.is_empty() || path.ends_with(['/', '.']);
    for s in path.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    let end = if slash && !segs.is_empty() { "/" } else { "" };
    format!("/{}{end}", segs.join("/"))
}

/// The URLs of the local images in a page's HTML.
fn built_images(html: &str, base: &str) -> Vec<String> {
    let local = [format!("{base}/_krate/images/"), format!("{base}/assets/")];
    html.split("<img ")
        .skip(1)
        .filter_map(|tag| {
            let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
            let src = &tag[tag.find("src=\"")? + 5..];
            Some(krate_markdown::escape::unescape_html(&src[..src.find('"')?]).to_string())
        })
        .filter(|src| local.iter().any(|l| src.starts_with(l.as_str())))
        .collect()
}

/// Whether one of the `auth.protect` patterns may cover a page. A pattern
/// also covers the paths below it; optional and rest parameters count as
/// a match, so a page is rather left out than published.
pub fn is_protected(patterns: &[String], url: &str) -> bool {
    patterns.iter().any(|p| {
        let mut path = url.split('/').filter(|s| !s.is_empty());
        for seg in p.split('/').filter(|s| !s.is_empty()) {
            if seg == "**" || seg.starts_with(':') && seg.ends_with(['*', '+', '?']) {
                return true;
            }
            match path.next() {
                Some(_) if seg == "*" || seg.starts_with(':') => {}
                Some(s) if s == seg => {}
                _ => return false,
            }
        }
        true
    })
}

/// The Markdown files of a docs site: path in the output and text.
pub fn files<'s>(
    site: &'s DocsSite,
    protected: &'s [String],
    base: &'s str,
) -> impl Iterator<Item = (String, String)> + 's {
    site.pages
        .iter()
        .filter(move |p| {
            site.opts.page_markdown && !p.is_synthetic() && !is_protected(protected, &p.url)
        })
        .map(move |p| (file(p), document(p, &site.pages, base)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_resolve_as_in_a_browser() {
        for (path, want) in [
            ("", "/docs/a/b/"),
            ("c/", "/docs/a/b/c/"),
            ("./c", "/docs/a/b/c"),
            ("../c/", "/docs/a/c/"),
            ("..", "/docs/a/"),
            ("../../../../x", "/x"),
        ] {
            assert_eq!(join("/docs/a/b/", path), want, "{path}");
        }
        for (dest, want) in [
            ("a/b.png", true),
            ("./a", true),
            ("#x", false),
            ("/a", false),
            ("mailto:a@b.c", false),
            ("https://a.b", false),
            ("a:b/c", false),
        ] {
            assert_eq!(is_relative(dest), want, "{dest}");
        }
    }

    #[test]
    fn pages_behind_auth_rules_are_found() {
        let covers = |p: &str, url: &str| is_protected(&[p.to_owned()], url);
        assert!(covers("/", "/docs/a/"));
        assert!(covers("/docs/team", "/docs/team/"));
        assert!(covers("/docs/team", "/docs/team/pay/"));
        assert!(covers("/docs/**", "/docs/a/b/"));
        assert!(covers("/docs/:page", "/docs/a/"));
        assert!(covers("/*/team/:rest*", "/docs/team/"));
        assert!(!covers("/docs/team", "/docs/teams/"));
        assert!(!covers("/docs/a/b", "/docs/a/"));
        assert!(!covers("/admin", "/docs/a/"));
    }

    #[test]
    fn built_images_are_the_local_ones() {
        let html = r#"<p><picture><source srcset="/_krate/images/a_1.webp"/><img src="/x/_krate/images/a.png" alt=""/></picture><img alt="b" src="https://e.com/b.png"><img src="/x/assets/c-1.svg"></p>"#;
        assert_eq!(
            built_images(html, "/x"),
            ["/x/_krate/images/a.png", "/x/assets/c-1.svg"]
        );
    }
}
