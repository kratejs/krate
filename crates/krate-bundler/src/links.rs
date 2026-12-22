//! `<Link>` anchors of a written page: their root-relative `href` gets the
//! base path, and the links to the page itself (or a page above it) are
//! marked `aria-current="page"` / `data-krate-active` as Go's build does.

/// The page's anchors with `data-krate-link`, updated for its route (an
/// empty route, an error page's, matches no link).
pub fn mark(html: &str, route: &str, base_path: &str) -> String {
    if !html.contains("data-krate-link")
        && (base_path.is_empty() || !html.contains("data-krate-external"))
    {
        return html.to_owned();
    }
    let current = (!route.is_empty()).then(|| norm(route));
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html;
    while let Some(i) = rest.find("<a ") {
        out.push_str(&rest[..i]);
        let tag_end = match rest[i..].find('>') {
            Some(e) => i + e + 1,
            None => break,
        };
        let tag = &rest[i..tag_end];
        out.push_str(&mark_tag(tag, current.as_deref(), route, base_path));
        rest = &rest[tag_end..];
    }
    out.push_str(rest);
    out
}

fn attr<'t>(tag: &'t str, name: &str) -> Option<&'t str> {
    let key = format!(" {name}=\"");
    let at = tag.find(&key)? + key.len();
    let end = tag[at..].find('"')? + at;
    Some(&tag[at..end])
}

fn has(tag: &str, name: &str) -> bool {
    tag.contains(&format!(" {name}="))
        || tag.contains(&format!(" {name}>"))
        || tag.contains(&format!(" {name} "))
}

fn mark_tag(tag: &str, current: Option<&str>, route: &str, base: &str) -> String {
    let link = has(tag, "data-krate-link");
    // A download or a link to a new tab: an address of the site too, unless
    // it is marked as outside.
    if !link && (!has(tag, "data-krate-external") || has(tag, "data-krate-no-base")) {
        return tag.to_owned();
    }
    let Some(href) = attr(tag, "href") else {
        return tag.to_owned();
    };
    let mut tag = tag.to_owned();
    // The URL as the browser resolves it (entities in href are rare in
    // routes: `&amp;` is enough).
    let raw = href.replace("&amp;", "&");
    let mut resolved = resolve(&raw, route);
    if !base.is_empty() && raw.starts_with('/') && !raw.starts_with("//") {
        if has_base(&raw, base) {
            resolved = resolved[base.len()..].to_owned();
        } else {
            tag = tag.replacen(
                &format!(" href=\"{href}\""),
                &format!(" href=\"{base}{href}\""),
                1,
            );
        }
    }
    let Some(current) = current.filter(|_| link) else {
        return tag;
    };
    let target = norm(&resolved);
    let kind = if target == current {
        Some("exact")
    } else if target != "/" && current.starts_with(&format!("{target}/")) {
        Some("segment")
    } else {
        None
    };
    let Some(kind) = kind else { return tag };
    let mut extra = String::new();
    if kind == "exact" && !has(&tag, "aria-current") {
        extra.push_str(" aria-current=\"page\"");
    }
    if !has(&tag, "data-krate-active") {
        extra.push_str(&format!(" data-krate-active=\"{kind}\""));
    }
    let at = if tag.ends_with("/>") {
        tag.len() - 2
    } else {
        tag.len() - 1
    };
    tag.insert_str(at, &extra);
    tag
}

fn has_base(href: &str, base: &str) -> bool {
    href == base || href.starts_with(&format!("{base}/"))
}

/// A link target resolved against the page's route, without query or
/// fragment.
fn resolve(href: &str, route: &str) -> String {
    let path = href.split(['?', '#']).next().unwrap_or("");
    if path.starts_with('/') {
        return path.to_owned();
    }
    if path.is_empty() {
        return route.to_owned();
    }
    let mut dir: Vec<&str> = route.split('/').filter(|s| !s.is_empty()).collect();
    if !route.ends_with('/') {
        dir.pop();
    }
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                dir.pop();
            }
            s => dir.push(s),
        }
    }
    format!("/{}", dir.join("/"))
}

/// A path without its trailing slash ("/" stays).
fn norm(path: &str) -> String {
    let p = path.split(['?', '#']).next().unwrap_or("");
    let p = p.trim_end_matches('/');
    if p.is_empty() {
        "/".into()
    } else {
        p.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_current_and_parent_links_and_adds_the_base() {
        let html = r#"<nav><a href="/" data-krate-link="">H</a><a href="/docs/" data-krate-link="">D</a><a href="/docs/a/" data-krate-link="" id="x">A</a><a href="https://e.com" data-krate-external="">E</a></nav>"#;
        let out = mark(html, "/docs/a/", "");
        assert!(out.contains(r#"<a href="/" data-krate-link="">H"#), "{out}");
        assert!(
            out.contains(r#"<a href="/docs/" data-krate-link="" data-krate-active="segment">D"#),
            "{out}"
        );
        assert!(
            out.contains(r#"id="x" aria-current="page" data-krate-active="exact">A"#),
            "{out}"
        );
        let based = mark(html, "/docs/a/", "/site");
        assert!(based.contains(r#"href="/site/docs/a/""#), "{based}");
        assert!(based.contains(r#"href="https://e.com""#), "{based}");
        assert!(based.contains(r#"id="x" aria-current="page""#), "{based}");
        // A second pass changes nothing.
        assert_eq!(mark(&based, "/docs/a/", "/site"), based);
    }

    /// An error page is at no route: no link is current on it, and the
    /// base path still applies.
    #[test]
    fn an_empty_route_marks_no_link() {
        let html = r#"<a href="/" data-krate-link="">Home</a><a href="/docs/" data-krate-link="">Docs</a>"#;
        let out = mark(html, "", "/site");
        assert!(!out.contains("aria-current"), "{out}");
        assert!(!out.contains("data-krate-active"), "{out}");
        assert!(out.contains(r#"href="/site/""#), "{out}");
    }

    /// Downloads and links to a new tab are addresses of the site.
    #[test]
    fn external_links_get_the_base_path_unless_they_opt_out() {
        let html = r##"<a href="/f.pdf" data-krate-external="" download="">F</a><a href="/other/" data-krate-external="" data-krate-no-base="">O</a><a href="#x" data-krate-external="">X</a><a href="/plain/">P</a>"##;
        assert_eq!(
            mark(html, "/f.pdf", "/site"),
            html.replace("/f.pdf", "/site/f.pdf")
        );
        assert_eq!(mark(html, "/f.pdf", ""), html);
    }
}
