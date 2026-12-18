//! The root layout's `<html>`/`<body>` document shell (Go's shell.go) and
//! catch-all params (catchall.go).

use super::util::{go_re, quote_meta, re};

re!(HTML_CLOSE, r"(?s)</html\s*>");
re!(BODY_CLOSE, r"(?s)</body\s*>");
re!(
    SUPPRESS_HYDRATION,
    r"\s+suppressHydrationWarning(?:=\{\s*(?:true|false)\s*\})?"
);

/// Whether src parses as a TSX module (Go's parser accepts TS and JSX in
/// every file).
pub(crate) fn parses(src: &str) -> bool {
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    !super::util::parse_failed(&ret)
}

/// Finds the start tag `<name ...>` and returns its bounds and attribute
/// text. Braces, strings and template literals are skipped.
pub(crate) fn open_tag(src: &str, name: &str) -> Option<(usize, usize, String)> {
    let re = go_re(&format!(r"<{name}\b"));
    let loc = re.find(src)?;
    let b = src.as_bytes();
    let mut depth = 0i32;
    let mut quote = 0u8;
    let mut i = loc.end();
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == b'\\' {
                i += 1;
            } else if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' || c == b'`' {
            quote = c;
        } else if c == b'{' {
            depth += 1;
        } else if c == b'}' {
            depth -= 1;
        } else if c == b'>' && depth == 0 {
            let attrs = src[loc.end()..i].trim();
            let attrs = attrs.strip_suffix('/').unwrap_or(attrs).trim().to_string();
            return Some((loc.start(), i + 1, attrs));
        }
        i += 1;
    }
    None
}

/// Removes the Next.js root `<html>`/`<body>` wrappers; their attributes move
/// into the layout's `<Head>` as `<html>` and `<body>` elements.
pub(crate) fn strip_document_shell(src: &str) -> Option<String> {
    if !src.contains("<html") && !src.contains("<body") {
        return None;
    }
    let mut out = src.to_string();
    let mut attr_tags: Vec<String> = Vec::new();
    if let Some((bs, be, attrs)) = open_tag(&out, "body") {
        let attrs = SUPPRESS_HYDRATION
            .replace_all(&format!(" {attrs}"), "")
            .trim()
            .to_string();
        if !attrs.is_empty() {
            attr_tags.push(format!("<body {attrs} />"));
        }
        out = format!("{}{}", &out[..bs], &out[be..]);
        out = BODY_CLOSE.replace_all(&out, "").into_owned();
    }
    let (hs, he, hattrs) = open_tag(&out, "html")?;
    let hattrs = SUPPRESS_HYDRATION
        .replace_all(&format!(" {hattrs}"), "")
        .trim()
        .to_string();
    if !hattrs.is_empty() {
        attr_tags.insert(0, format!("<html {hattrs} />"));
    }
    let open = if attr_tags.is_empty() {
        "<>".to_string()
    } else {
        format!("<><Head>{}</Head>", attr_tags.concat())
    };
    out = format!("{}{}{}", &out[..hs], open, &out[he..]);
    out = HTML_CLOSE.replace_all(&out, "</>").into_owned();
    parses(&out).then_some(out)
}

re!(CATCH_ALL_SEGMENT, r"\[\[?\.\.\.([A-Za-z_$][\w$]*)\]\]?");

/// Adapts reads of a catch-all param in a page or layout: Krate passes the
/// matched segments joined with "/", Next passes string[].
pub(crate) fn rewrite_catch_all_params(
    src: &str,
    target: &str,
) -> (String, Vec<String>, Vec<String>) {
    let mut src = src.to_string();
    let mut rewrites = Vec::new();
    let mut manual = Vec::new();
    for m in CATCH_ALL_SEGMENT.captures_iter(target) {
        let param = &m[1];
        let name = quote_meta(param);
        let join = go_re(&format!(r#"\b{name}\s*\.join\(\s*(?:"/"|'/'|`/`)\s*\)"#));
        if join.is_match(&src) {
            src = join.replace_all(&src, regex::NoExpand(param)).into_owned();
            rewrites.push(format!(
                "catch-all param {param} is already a \"/\"-joined string in Krate: dropped its .join(\"/\")"
            ));
        }
        let array_use = go_re(&format!(
            r"(?:\bparams\??\.|\)\??\.|[^.\w$]|^){name}\s*(?:\?\.)?(?:\.\s*(?:map|join|slice|at|length|includes|filter|forEach|indexOf|every|some|reduce|find|flatMap)\b|\[)"
        ));
        if array_use.is_match(&src) {
            manual.push(format!(
                "catch-all param {param} is used as an array, but Krate passes the matched segments joined with \"/\" (\"a/b\"), not string[]; read it as {param}.split(\"/\") (an empty optional catch-all is \"\")"
            ));
        }
    }
    (src, rewrites, manual)
}
