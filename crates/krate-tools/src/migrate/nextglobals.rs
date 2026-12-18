//! next/link, next/image and next/head imports (Go's nextglobals.go).

use super::util::{go_re, quote_meta, re};

re!(
    NEXT_GLOBAL_IMPORT,
    r#"(?m)^[ \t]*import[ \t]+(type[ \t]+)?(?:([A-Za-z_$][\w$]*)[ \t]*,?[ \t]*)?(?:\{([^}]*)\})?[ \t]*from[ \t]+(["'])next/(link|image|head)["'][ \t]*;?[ \t]*\r?\n?"#
);

fn global_tag(module: &str) -> &'static str {
    match module {
        "link" => "Link",
        "image" => "Image",
        _ => "Head",
    }
}

fn global_type(module: &str, name: &str) -> Option<&'static str> {
    match (module, name) {
        ("link", "LinkProps") => Some("LinkProps"),
        ("image", "ImageProps") => Some("ImageProps"),
        _ => None,
    }
}

fn unsupported(name: &str) -> Option<&'static str> {
    Some(match name {
        "StaticImageData" => {
            "StaticImageData has no Krate type: an imported image is its URL string, so type it as string"
        }
        "getImageProps" => {
            "getImageProps has no Krate equivalent; render <Image> (or <picture> by hand)"
        }
        "ImageLoader" | "ImageLoaderProps" => {
            "custom image loaders are not supported; Krate's <Image> optimises images during the build"
        }
        _ => return None,
    })
}

/// Drops or repoints imports of next/link, next/image and next/head.
pub(crate) fn rewrite_next_global_imports(src: &str) -> (String, Vec<String>, Vec<String>) {
    let mut rewrites = Vec::new();
    let mut manual = Vec::new();
    let mut image_tags: Vec<String> = Vec::new();
    let out = NEXT_GLOBAL_IMPORT
        .replace_all(src, |m: &regex::Captures| {
            let stmt = &m[0];
            let type_only = m.get(1).is_some_and(|g| !g.as_str().is_empty());
            let def = m.get(2).map_or("", |g| g.as_str());
            let named = m.get(3).map_or("", |g| g.as_str());
            let quote = &m[4];
            let module = &m[5];
            if def.is_empty() && named.trim().is_empty() {
                return stmt.to_string();
            }
            let indent = &stmt[..stmt.len() - stmt.trim_start_matches([' ', '\t']).len()];
            let eol = if stmt.ends_with('\n') { "\n" } else { "" };
            let global = global_tag(module);
            let (mut values, mut types, mut rest) = (Vec::new(), Vec::new(), Vec::new());
            if !def.is_empty() && !type_only {
                if module == "image" {
                    image_tags.push(def.to_string());
                }
                if def != global {
                    values.push(format!("{global} as {def}"));
                }
            }
            for spec in named.split(',') {
                let spec = spec.trim();
                if spec.is_empty() {
                    continue;
                }
                let is_type = type_only || spec.starts_with("type ");
                let mut name = spec.strip_prefix("type ").unwrap_or(spec).trim();
                let mut local = name;
                if let Some((a, b)) = name.split_once(" as ") {
                    name = a.trim();
                    local = b.trim();
                }
                if let Some(to) = global_type(module, name) {
                    types.push(if to == local {
                        to.to_string()
                    } else {
                        format!("{to} as {local}")
                    });
                    continue;
                }
                if name == "default" && !is_type {
                    if module == "image" {
                        image_tags.push(local.to_string());
                    }
                    if local != global {
                        values.push(format!("{global} as {local}"));
                    }
                    continue;
                }
                rest.push(spec.to_string());
                manual.push(match unsupported(name) {
                    Some(msg) => format!("{msg} (it was left on next/{module})"),
                    None => format!("{name} from next/{module} has no Krate equivalent and was left on next/{module}"),
                });
            }
            let mut lines = Vec::new();
            if !values.is_empty() {
                lines.push(format!("{indent}import {{ {} }} from {quote}@krate/runtime{quote};", values.join(", ")));
            }
            if !types.is_empty() {
                lines.push(format!("{indent}import type {{ {} }} from {quote}@krate/runtime{quote};", types.join(", ")));
            }
            if !rest.is_empty() {
                let kw = if type_only { "import type " } else { "import " };
                lines.push(format!("{indent}{kw}{{ {} }} from {quote}next/{module}{quote};", rest.join(", ")));
            }
            if lines.is_empty() {
                return String::new();
            }
            lines.join("\n") + eol
        })
        .into_owned();
    if out != src {
        rewrites.push("rewrote next/link, next/image and next/head imports to the Krate built-ins (<Link>, <Image>, <Head>)".to_string());
    }
    for tag in &image_tags {
        if dynamic_image_src(&out, tag) {
            manual.push(format!("<{tag}> gets a src that is not a literal string: Krate optimises <Image> during the build, so in a prerendered page a src only known at run time fails with KR8803, and in a page rendered per request (async page, fetched data) it renders a plain <img> without resizing, srcset or blur placeholder (className and other props are kept); check these images and use a plain <img> where that is what you want"));
        }
    }
    (out, rewrites, manual)
}

/// Whether a `<tag>` element passes src an expression the build cannot
/// resolve.
pub(crate) fn dynamic_image_src(src: &str, tag: &str) -> bool {
    let re = go_re(&format!(
        r"<{}\b[^>]*?\bsrc=\{{\s*([^}}]*?)\s*\}}",
        quote_meta(tag)
    ));
    for m in re.captures_iter(src) {
        let v = &m[1];
        let b = v.as_bytes();
        if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] {
            continue;
        }
        if b.len() >= 2 && b[0] == b'`' && b[b.len() - 1] == b'`' && !v.contains("${") {
            continue;
        }
        if is_ident(v) && module_const_or_import(src, v) {
            continue;
        }
        if prop_passthrough(src, v) {
            continue;
        }
        return true;
    }
    false
}

pub(crate) fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.char_indices().all(|(i, r)| {
            r == '_' || r == '$' || r.is_ascii_alphabetic() || (i > 0 && r.is_ascii_digit())
        })
}

fn prop_passthrough(src: &str, v: &str) -> bool {
    if is_ident(v) {
        return go_re(&format!(r"\(\s*\{{[^()]*\b{}\b[^()]*\}}", quote_meta(v))).is_match(src);
    }
    let Some((obj, prop)) = v.split_once('.') else {
        return false;
    };
    if !is_ident(obj) || !is_ident(prop) {
        return false;
    }
    go_re(&format!(
        r"(?:function\s*\w*\s*\(|\(|\b)\s*{}\s*(?::[^)]*)?\)\s*(?:=>|\{{)",
        quote_meta(obj)
    ))
    .is_match(src)
}

fn module_const_or_import(src: &str, name: &str) -> bool {
    let q = quote_meta(name);
    go_re(&format!(r#"(?m)^(?:export\s+)?const\s+{q}\s*=\s*["'`]"#)).is_match(src)
        || go_re(&format!(r"(?m)^\s*import\s+{q}\s+from\s")).is_match(src)
}
