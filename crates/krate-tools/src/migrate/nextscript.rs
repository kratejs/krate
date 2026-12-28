//! next/script `<Script>` elements (Go's nextscript.go) and next/cache
//! imports (nextcache.go).

use super::types::ManualItem;
use super::util::{go_re, quote_meta, re};

re!(
    NEXT_SCRIPT_IMPORT,
    r#"(?m)^[ \t]*import[ \t]+([A-Za-z_$][\w$]*)[ \t]+from[ \t]+["']next/script["'][ \t]*;?[ \t]*\r?\n?"#
);
re!(HTML_INNER_EXPR, r"(?s)^\{\s*__html\s*:\s*(.+?)\s*,?\s*\}$");

#[derive(Default, Clone)]
struct ScriptAttr {
    name: String,
    raw: String,
    value: String,
    is_static: bool,
}

/// Converts next/script `<Script>` elements to Krate's global `<Script>`
/// or, for beforeInteractive, a `<script>` in `<Head>`.
pub(crate) fn rewrite_next_script(src: &str) -> (String, Vec<String>, Vec<String>) {
    let Some(m) = NEXT_SCRIPT_IMPORT.captures(src) else {
        return (src.to_string(), vec![], vec![]);
    };
    let local = m[1].to_string();
    let tag = go_re(&format!(r"<{}[\s/>]", quote_meta(&local)));
    let close_re = go_re(&format!(r"</{}\s*>", quote_meta(&local)));
    let mut b = String::new();
    let mut pos = 0;
    let (mut converted, mut failed) = (false, false);
    let (mut rewrites, mut manual) = (Vec::new(), Vec::new());
    for loc in tag.find_iter(src) {
        let start = loc.start();
        if start < pos {
            continue;
        }
        let Some((attrs, mut end, self_closing)) =
            scan_script_opening(src, start + 1 + local.len())
        else {
            failed = true;
            continue;
        };
        let mut children = "";
        if !self_closing {
            let Some(cl) = close_re.find(&src[end..]) else {
                failed = true;
                continue;
            };
            children = &src[end..end + cl.start()];
            end += cl.end();
        }
        let (el, notes, items) = build_script_element(&attrs, children);
        b.push_str(&src[pos..start]);
        b.push_str(&el);
        pos = end;
        converted = true;
        rewrites.extend(notes);
        manual.extend(items);
    }
    if !converted {
        return (
            src.to_string(),
            vec![],
            vec!["next/script <Script> could not be rewritten automatically; replace it with Krate's <Script> or a <script> in <Head>".into()],
        );
    }
    b.push_str(&src[pos..]);
    if failed {
        manual.push("some next/script <Script> elements could not be rewritten automatically; replace them with Krate's <Script>".into());
        return (b, rewrites, manual);
    }
    let out = NEXT_SCRIPT_IMPORT.replace_all(&b, "").into_owned();
    (out, rewrites, manual)
}

fn build_script_element(
    attrs: &[ScriptAttr],
    children: &str,
) -> (String, Vec<String>, Vec<String>) {
    let mut strategy = "afterInteractive".to_string();
    let mut kept: Vec<String> = Vec::new();
    let (mut has_src, mut has_load_mode) = (false, false);
    let mut inner = children.to_string();
    let (mut rewrites, mut manual) = (Vec::new(), Vec::new());
    for a in attrs {
        match a.name.as_str() {
            "strategy" => {
                strategy = if a.is_static {
                    a.value.clone()
                } else {
                    "?".into()
                };
                continue;
            }
            "onLoad" | "onReady" | "onError" => {
                manual.push(format!("next/script {} handler was dropped: a static <script> cannot run a JavaScript handler; attach it from a client component with a load listener", a.name));
                continue;
            }
            "dangerouslySetInnerHTML" => {
                if let Some(h) = HTML_INNER_EXPR.captures(&a.value) {
                    inner = format!("{{{}}}", h[1].trim());
                } else {
                    manual.push("next/script dangerouslySetInnerHTML is not a literal {{ __html: ... }} and was dropped; pass the code as children".into());
                }
                continue;
            }
            "src" => has_src = true,
            "async" | "defer" => has_load_mode = true,
            _ => {}
        }
        kept.push(a.raw.clone());
    }
    match strategy.as_str() {
        "afterInteractive" => {
            if has_src && !has_load_mode {
                kept.push("defer".into());
            }
            rewrites.push("converted next/script <Script> to Krate's <Script> (afterInteractive becomes defer)".into());
        }
        "lazyOnload" => {
            if has_src && !has_load_mode {
                kept.push("async".into());
            }
            rewrites.push(
                "converted next/script <Script> to Krate's <Script> (lazyOnload becomes async)"
                    .into(),
            );
        }
        "beforeInteractive" => {
            rewrites.push(
                "converted next/script <Script> to a <script> in <Head> (beforeInteractive)".into(),
            );
            let open = format!("<script{}", join_attrs(&kept));
            if inner.trim().is_empty() {
                return (format!("<Head>{open} /></Head>"), rewrites, manual);
            }
            return (
                format!("<Head>{open}>{inner}</script></Head>"),
                rewrites,
                manual,
            );
        }
        _ => {
            if has_src && !has_load_mode {
                kept.push("defer".into());
            }
            let reason = if strategy == "?" {
                "next/script strategy is not a string literal".to_string()
            } else {
                format!("next/script strategy {strategy} is not supported")
            };
            manual.push(format!("{reason}; the script was converted to a deferred Krate <Script> on the main thread, check that this is what you want"));
        }
    }
    let open = format!("<Script{}", join_attrs(&kept));
    if inner.trim().is_empty() {
        return (format!("{open} />"), rewrites, manual);
    }
    (format!("{open}>{inner}</Script>"), rewrites, manual)
}

fn join_attrs(attrs: &[String]) -> String {
    attrs.iter().map(|a| format!(" {a}")).collect()
}

fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

/// Reads the attributes of a JSX opening tag whose name ends at i; returns
/// them, the index after ">" and whether the tag is self-closing.
fn scan_script_opening(src: &str, mut i: usize) -> Option<(Vec<ScriptAttr>, usize, bool)> {
    let b = src.as_bytes();
    let n = b.len();
    let mut attrs = Vec::new();
    while i < n {
        let c = b[i];
        if is_ws(c) {
            i += 1;
        } else if src[i..].starts_with("//") {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
        } else if src[i..].starts_with("/*") {
            let j = src[i + 2..].find("*/")?;
            i += j + 4;
        } else if c == b'/' && i + 1 < n && b[i + 1] == b'>' {
            return Some((attrs, i + 2, true));
        } else if c == b'>' {
            return Some((attrs, i + 1, false));
        } else if c == b'{' {
            let j = skip_braces(src, i)?;
            attrs.push(ScriptAttr {
                name: "...".into(),
                raw: src[i..j].to_string(),
                ..Default::default()
            });
            i = j;
        } else {
            let s = i;
            while i < n && !b" \t\r\n=/>{".contains(&b[i]) {
                i += 1;
            }
            if i == s {
                return None;
            }
            let mut a = ScriptAttr {
                name: src[s..i].to_string(),
                ..Default::default()
            };
            let mut j = i;
            while j < n && is_ws(b[j]) {
                j += 1;
            }
            if j < n && b[j] == b'=' {
                j += 1;
                while j < n && is_ws(b[j]) {
                    j += 1;
                }
                if j >= n {
                    return None;
                }
                let vs = j;
                match b[j] {
                    q @ (b'"' | b'\'') => {
                        let k = src[j + 1..].find(q as char)?;
                        j += k + 2;
                        a.value = src[vs + 1..j - 1].to_string();
                        a.is_static = true;
                    }
                    b'{' => {
                        j = skip_braces(src, j)?;
                        a.value = src[vs + 1..j - 1].to_string();
                        if let Some(lit) = static_string_expr(&a.value) {
                            a.value = lit;
                            a.is_static = true;
                        }
                    }
                    _ => return None,
                }
                a.raw = src[s..j].to_string();
                i = j;
            } else {
                a.raw = a.name.clone();
            }
            attrs.push(a);
        }
    }
    None
}

/// The value of a single string literal (quotes, or a template without
/// interpolation).
pub(crate) fn static_string_expr(expr: &str) -> Option<String> {
    let e = expr.trim();
    let b = e.as_bytes();
    if b.len() < 2 {
        return None;
    }
    let q = b[0];
    if !matches!(q, b'"' | b'\'' | b'`') || b[b.len() - 1] != q {
        return None;
    }
    let body = &e[1..e.len() - 1];
    if body.contains(q as char) || body.contains('\\') || (q == b'`' && body.contains("${")) {
        return None;
    }
    Some(body.to_string())
}

/// The index after the "}" that closes the "{" at i; strings and template
/// literals inside are skipped.
pub(crate) fn skip_braces(src: &str, mut i: usize) -> Option<usize> {
    let b = src.as_bytes();
    let mut depth = 0i32;
    while i < b.len() {
        let c = b[i];
        match c {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            b'"' | b'\'' | b'`' => {
                i += 1;
                while i < b.len() && b[i] != c {
                    if b[i] == b'\\' {
                        i += 1;
                    } else if c == b'`' && b[i] == b'$' && i + 1 < b.len() && b[i + 1] == b'{' {
                        let j = skip_braces(src, i + 1)?;
                        i = j - 1;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn next_cache_native(name: &str) -> bool {
    matches!(
        name,
        "revalidatePath" | "revalidateTag" | "unstable_cache" | "unstable_noStore"
    )
}

fn next_cache_hint(name: &str) -> &'static str {
    match name {
        "updateTag" => {
            "use revalidateTag from a server action; read-your-writes is already applied before the action responds"
        }
        "refresh" => "use the router refresh() from the migrated next/navigation helper",
        "cacheLife" | "unstable_cacheLife" => {
            "set export const revalidate on the page or the revalidate option of fetch/unstable_cache"
        }
        "cacheTag" | "unstable_cacheTag" => {
            "pass tags through fetch(url, { next: { tags } }) or unstable_cache(fn, keys, { tags })"
        }
        _ => "no Krate equivalent; remove the call or replace it manually",
    }
}

re!(
    NEXT_CACHE_IMPORT,
    r#"(?m)^([ \t]*)import[ \t]+(type[ \t]+)?\{([^}]*)\}[ \t]*from[ \t]+(["'])next/cache["'][ \t]*;?"#
);

/// Maps next/cache imports onto @krate/runtime/server; names Krate does not
/// implement stay on next/cache and are reported.
pub(crate) fn rewrite_next_cache(src: &str) -> (String, Vec<String>, Vec<ManualItem>) {
    if !src.contains("next/cache") {
        return (src.to_string(), vec![], vec![]);
    }
    let mut rewrites = Vec::new();
    let mut manual = Vec::new();
    let out = NEXT_CACHE_IMPORT
        .replace_all(src, |m: &regex::Captures| {
            let indent = &m[1];
            let type_only = m.get(2).map_or("", |g| g.as_str().trim());
            let (mut keep, mut mv) = (Vec::new(), Vec::new());
            for spec in m[3].split(',') {
                let spec = spec.trim();
                if spec.is_empty() {
                    continue;
                }
                let mut name = spec.strip_prefix("type ").unwrap_or(spec).trim();
                if let Some(i) = name.find(" as ") {
                    name = name[..i].trim();
                }
                if next_cache_native(name) {
                    mv.push(spec);
                    continue;
                }
                keep.push(spec);
                manual.push(ManualItem::new(
                    "",
                    format!("{name} from next/cache is not migrated"),
                    next_cache_hint(name),
                ));
            }
            let quote = &m[4];
            let mut prefix = format!("{indent}import ");
            if !type_only.is_empty() {
                prefix.push_str("type ");
            }
            let mut lines = Vec::new();
            if !mv.is_empty() {
                lines.push(format!(
                    "{prefix}{{ {} }} from {quote}@krate/runtime/server{quote};",
                    mv.join(", ")
                ));
                rewrites.push("rewrote next/cache imports to @krate/runtime/server".to_string());
            }
            if !keep.is_empty() {
                lines.push(format!(
                    "{prefix}{{ {} }} from {quote}next/cache{quote};",
                    keep.join(", ")
                ));
            }
            lines.join("\n")
        })
        .into_owned();
    if out.contains("next/cache") && manual.is_empty() {
        manual.push(ManualItem::new(
            "",
            "next/cache import could not be rewritten automatically",
            "import revalidatePath/revalidateTag/unstable_cache from @krate/runtime/server",
        ));
    }
    (out, rewrites, manual)
}
