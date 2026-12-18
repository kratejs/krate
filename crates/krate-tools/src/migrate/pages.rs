//! Pages Router specifics (Go's pagesapp.go and pagesclient.go) and the
//! route segment config passes (segmentconfig.go).

use std::collections::BTreeMap;

use super::nextroutes::has_use_client_directive;
use super::types::{FileKind, ManualItem, Report, Severity};
use super::util::{fp, go_re, quote_meta, re};

re!(
    NEXT_APP_IMPORT,
    r#"(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?(?:\{[^}]*\}|[A-Za-z_$][\w$]*(?:[ \t]*,[ \t]*\{[^}]*\})?)[ \t]+from[ \t]+["']next/app["'][ \t]*;?[ \t]*\r?\n?"#
);
re!(
    APP_COMPONENT_TAG,
    r#"<Component\b(?:[^>"'{}]|"[^"]*"|'[^']*'|\{[^{}]*\})*/>"#
);
re!(
    APP_PROPS_PARAM,
    r"\(\s*\{([^{}]*)\}\s*(?::\s*AppProps(?:<[^<>]*>)?)?\s*\)"
);
re!(
    APP_PROPS_WHOLE_NAME,
    r"\(\s*([A-Za-z_$][\w$]*)\s*(?::\s*AppProps(?:<[^<>]*>)?)?\s*\)"
);
re!(
    GET_INITIAL_PROPS,
    r"\bApp\.getInitialProps\b|\bgetInitialProps\b"
);
re!(COMPONENT_WORD, r"\bComponent\b");
re!(PAGE_PROPS_WORD, r"\bpageProps\b");
re!(APP_PROPS_WORD, r"\bAppProps\b");

/// Turns a Pages Router _app into a Krate root layout. Err carries the
/// reason the shape could not be translated.
pub(crate) fn pages_app_to_layout(src: &str) -> Result<(String, Vec<String>), String> {
    if src.contains("extends App") || GET_INITIAL_PROPS.is_match(src) {
        return Err("a class _app or getInitialProps cannot become a layout".into());
    }
    let tags: Vec<_> = APP_COMPONENT_TAG.find_iter(src).collect();
    if tags.len() != 1 {
        return Err("the page element <Component {...pageProps} /> must appear exactly once (Component.getLayout and similar patterns are not translated)".into());
    }
    let (ts, te) = (tags[0].start(), tags[0].end());
    let tag = &src[ts..te];
    let mut notes = Vec::new();
    let mut repl = "{children}";
    let before = src[..ts].trim_end_matches([' ', '\t', '\r', '\n', '(']);
    for end in ["return", "=>", "?", ":", "&&", "||", "="] {
        if before.ends_with(end) {
            repl = "<>{children}</>";
            break;
        }
    }
    let mut out = format!("{}{}{}", &src[..ts], repl, &src[te..]);
    const PARAM: &str = "({ children }: { children?: any })";
    let param = APP_PROPS_PARAM.captures(&out).map(|c| {
        let g = c.get(1).map(|m| (m.start(), m.end())).unwrap_or((0, 0));
        let whole = c.get(0).map(|m| (m.start(), m.end())).unwrap_or((0, 0));
        (whole, g)
    });
    let mut done = false;
    if let Some((whole, g)) = param {
        let fields = out[g.0..g.1].to_string();
        if fields.contains("Component") {
            let rest: Vec<&str> = fields
                .split(',')
                .map(str::trim)
                .filter(|f| !f.is_empty() && *f != "Component" && *f != "pageProps")
                .collect();
            if !rest.is_empty() {
                notes.push(format!(
                    "_app props {} are not passed to a Krate layout",
                    rest.join(", ")
                ));
            }
            out = format!("{}{}{}", &out[..whole.0], PARAM, &out[whole.1..]);
            done = true;
        }
    }
    if !done {
        let whole = APP_PROPS_WHOLE_NAME.captures(&out).and_then(|c| {
            let w = c.get(0)?;
            let n = c.get(1)?;
            Some((w.start(), w.end(), n.as_str().to_string()))
        });
        let Some((ws, we, name)) = whole else {
            return Err("the _app parameters ({ Component, pageProps }) could not be found".into());
        };
        let destructure = go_re(&format!(
            r"\{{\s*Component\s*,\s*pageProps\s*\}}\s*=\s*{}\b\s*;?",
            quote_meta(&name)
        ));
        if !destructure.is_match(&out) {
            return Err("the _app parameters ({ Component, pageProps }) could not be found".into());
        }
        let line = go_re(&format!(
            r"(?m)^[ \t]*const\s*\{{\s*Component\s*,\s*pageProps\s*\}}\s*=\s*{}\b\s*;?[ \t]*\r?\n?",
            quote_meta(&name)
        ));
        // Go replaces the destructuring first, then splices the parameter at
        // the offsets found before; the parameter precedes the body, so the
        // offsets still hold.
        out = line.replace_all(&out, "").into_owned();
        out = format!("{}{}{}", &out[..ws], PARAM, &out[we..]);
    }
    if COMPONENT_WORD.is_match(&out) {
        return Err(
            "_app reads Component outside the page element (for example Component.getLayout)"
                .into(),
        );
    }
    if PAGE_PROPS_WORD.is_match(&out) {
        return Err(
            "_app reads pageProps outside the page element; a Krate layout has no page props"
                .into(),
        );
    }
    if tag.contains("{...pageProps}") && tag.contains('=') {
        notes.push(format!(
            "the page element {tag} passed extra props, which a Krate layout cannot pass to its pages"
        ));
    }
    out = NEXT_APP_IMPORT.replace_all(&out, "").into_owned();
    if out.contains("next/app") {
        return Err("next/app is imported for something other than the AppProps type".into());
    }
    out = APP_PROPS_WORD
        .replace_all(&out, "{ children?: any }")
        .into_owned();
    Ok((out, notes))
}

re!(
    REACT_HOOK_CALL,
    r"\b(?:React\.)?use[A-Z][A-Za-z0-9_]*\s*(?:<[^>()]*>)?\s*\(|\bthis\.setState\s*\("
);
re!(JSX_MARKUP, r"<[A-Za-z][A-Za-z0-9.]*[\s/>]|</[A-Za-z]");

/// Adds "use client" to the component modules a Pages Router app's pages
/// import that use React hooks or class state.
pub(crate) fn mark_pages_router_client_modules(rep: &mut Report) {
    let mut n = 0;
    for f in rep.files.iter_mut() {
        if f.kind != FileKind::Module {
            continue;
        }
        let ext = fp::ext(&f.source).to_ascii_lowercase();
        if ext != ".tsx" && ext != ".jsx" && ext != ".js" {
            continue;
        }
        let src = f.text();
        if has_use_client_directive(&src)
            || has_use_server_directive(&src)
            || !JSX_MARKUP.is_match(&src)
            || !REACT_HOOK_CALL.is_match(&src)
        {
            continue;
        }
        f.set_text(insert_use_client(&src));
        f.rewrites.push("added \"use client\": a component of a Pages Router page that uses React hooks renders on the client, as in Next.js".into());
        n += 1;
    }
    if n > 0 {
        rep.note(format!("Pages Router: added \"use client\" to {n} component module(s) that use React hooks or state, since Next.js renders every Pages Router page on the client; without it a component under an async page fails with KR7110"));
    }
}

/// Whether src starts with a "use server" directive (comments and blank
/// lines may precede it).
pub(crate) fn has_use_server_directive(src: &str) -> bool {
    for line in src.split('\n') {
        let t = line.trim();
        if t.is_empty() || t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
            continue;
        }
        return t.starts_with("\"use server\"") || t.starts_with("'use server'");
    }
    false
}

/// Puts the directive first, below a #! line.
pub(crate) fn insert_use_client(src: &str) -> String {
    if src.starts_with("#!") {
        if let Some(i) = src.find('\n') {
            return format!("{}\"use client\";\n{}", &src[..=i], &src[i + 1..]);
        }
    }
    format!("\"use client\";\n{src}")
}

re!(
    DROP_ROUTE_CONFIG,
    r#"(?m)^export\s+const\s+(runtime|maxDuration|preferredRegion)\s*=\s*("[^"\n]*"|'[^'\n]*'|\d+|\[[^\]\n]*\])\s*(?:as\s+const\s*)?;?[ \t]*\r?\n?"#
);

pub(crate) const DROPPED_CONFIG_PREFIX: &str = "dropped route segment config ";

/// Removes runtime, maxDuration and preferredRegion exports that only steer
/// Vercel, reporting each removal; live references and API-route values
/// Krate reads are kept.
pub(crate) fn drop_segment_config(src: &str, kind: FileKind) -> (String, Vec<String>) {
    let mut notes = Vec::new();
    let out = DROP_ROUTE_CONFIG.replace_all(src, |c: &regex::Captures| {
        let line = c[0].to_string();
        let (name, value) = (&c[1], &c[2]);
        if name == "maxDuration" && kind == FileKind::Api {
            if value.parse::<i64>().is_ok() {
                notes.push(format!("kept export const maxDuration = {value}: Krate reads it as this route's request timeout in seconds (default 30)"));
            }
            return line;
        }
        if name == "runtime" && kind == FileKind::Api {
            match value.trim_matches(['"', '\'']) {
                "nodejs" => {
                    notes.push(format!("kept export const runtime = {value}: Krate serves this route from the Node sidecar"));
                    return line;
                }
                "edge" | "experimental-edge" => {
                    notes.push(format!("kept export const runtime = {value}: Krate keeps this route on its embedded runtime and fails the build if it uses a global that runtime lacks (Buffer, __dirname, ...)"));
                    return line;
                }
                _ => {}
            }
        }
        if identifier_used_elsewhere(src, name, &line) {
            return line;
        }
        notes.push(format!(
            "{DROPPED_CONFIG_PREFIX}{name} = {value}: {}",
            segment_config_reason(name)
        ));
        String::new()
    });
    (out.into_owned(), notes)
}

fn segment_config_reason(name: &str) -> &'static str {
    match name {
        "runtime" => "Krate pages have no per-page runtime; only API routes read it",
        "maxDuration" => {
            "only API routes have a request timeout in Krate, so a page's maxDuration has no effect"
        }
        _ => "Krate deploys to the target you choose, not to a Vercel region",
    }
}

/// Whether name appears in code outside the declaration line.
pub(crate) fn identifier_used_elsewhere(src: &str, name: &str, decl: &str) -> bool {
    let re = go_re(&format!(r"\b{name}\b"));
    let rest = src.replacen(decl, "", 1);
    rest.split('\n').any(|ln| {
        let t = ln.trim();
        !(t.starts_with("//") || t.starts_with('*') || t.starts_with("/*")) && re.is_match(ln)
    })
}

pub(crate) const FETCH_CACHE_MANUAL: &str =
    "route segment config fetchCache has no Krate equivalent and was left in place";

/// One warning per dropped segment config kind and one manual item for
/// fetchCache.
pub(crate) fn aggregate_segment_config(rep: &mut Report) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for f in &rep.files {
        for r in &f.rewrites {
            if let Some(rest) = r.strip_prefix(DROPPED_CONFIG_PREFIX) {
                let name = rest.split_once(" = ").map(|(a, _)| a).unwrap_or(rest);
                *counts.entry(name.to_string()).or_default() += 1;
            }
        }
    }
    for (n, c) in &counts {
        match n.as_str() {
            "runtime" => rep.warn(format!("dropped export const runtime from {c} files: Krate pages have no per-page runtime")),
            "maxDuration" => rep.warn(format!("dropped export const maxDuration from {c} non-API files: only API routes have a request timeout in Krate")),
            "preferredRegion" => rep.warn(format!("dropped export const preferredRegion from {c} files: region placement is a property of where you deploy Krate")),
            _ => {}
        }
    }
    let mut files = Vec::new();
    rep.manual.retain(|m| {
        if m.reason == FETCH_CACHE_MANUAL {
            files.push(m.source.clone());
            false
        } else {
            true
        }
    });
    if !files.is_empty() {
        files.sort();
        let list = if files.len() > 8 {
            format!("{} and {} more", files[..8].join(", "), files.len() - 8)
        } else {
            files.join(", ")
        };
        rep.manual.push(ManualItem {
            source: files[0].clone(),
            reason: format!(
                "route segment config fetchCache is not read by Krate ({} files: {list})",
                files.len()
            ),
            hint: "set the cache option on each fetch call (cache: 'no-store' or next: { revalidate }) where the segment default mattered".into(),
            severity: Severity::Advisory,
        });
    }
}
