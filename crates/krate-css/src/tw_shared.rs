//! Helpers that live in Go's Tailwind files but are called by the build and
//! bundler directly: `WithPropertiesFallback` (tailwind_keyframes.go) and
//! `AbsolutizeSourcePaths` (tailwind_directives.go).

use std::collections::HashSet;
use std::sync::LazyLock;

use krate_frontend::resolve::fpath;
use regex::bytes::{Captures, Regex};

use crate::goutil::{contains, find, into_string, lossy, replace, trim_prefix, trim_space};
use crate::scan::match_css_block;

/// The @supports condition of browsers without working @property.
pub const PROPERTIES_FALLBACK_SUPPORTS: &str = "@supports ((-webkit-hyphens: none) and (not (margin-trim: block))) or ((-moz-orient: inline) and (not (color:rgb(from red r g b))))";

const PROPERTIES_LAYER_OPEN: &str = "@layer properties{";

static REGISTERED_TW_PROPERTY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u)@property[\t\n\f\r ]+(--tw-[a-z0-9-]+)[\t\n\f\r ]*\{([^}]*)\}").unwrap()
});
static REGISTERED_INITIAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u)initial-value[\t\n\f\r ]*:[\t\n\f\r ]*([^;]*)").unwrap());

fn properties_layer_head() -> String {
    format!("{PROPERTIES_LAYER_OPEN}{PROPERTIES_FALLBACK_SUPPORTS}{{")
}

/// WithPropertiesFallback on bytes.
pub fn with_properties_fallback_bytes(sheet: &[u8]) -> Vec<u8> {
    let head = properties_layer_head();
    let mut sheet = sheet.to_vec();
    if let Some(i) = find(&sheet, head.as_bytes())
        && let Some(end) = match_css_block(&sheet, i + "@layer properties".len())
        && end > 0
    {
        let rest = trim_prefix(&sheet[end + 1..], b"\n").to_vec();
        sheet.truncate(i);
        sheet.extend_from_slice(&rest);
    }
    const ORDER: &[u8] = b"@layer theme, base, components, utilities;";
    const WITH_PROPS: &[u8] = b"@layer properties, theme, base, components, utilities;";
    let mut decls: Vec<u8> = Vec::new();
    let mut seen: HashSet<Vec<u8>> = HashSet::new();
    for m in REGISTERED_TW_PROPERTY.captures_iter(&sheet) {
        let name = &m[1];
        if !seen.insert(name.to_vec()) {
            continue;
        }
        let mut val: &[u8] = b"initial";
        if let Some(iv) = REGISTERED_INITIAL.captures(&m[2]) {
            let t = trim_space(iv.get(1).unwrap().as_bytes());
            if !t.is_empty() {
                val = t;
            }
        }
        decls.extend_from_slice(name);
        decls.push(b':');
        decls.extend_from_slice(val);
        decls.push(b';');
    }
    if decls.is_empty() {
        return replace(&sheet, WITH_PROPS, ORDER, Some(1));
    }
    if contains(&sheet, WITH_PROPS) {
    } else if contains(&sheet, ORDER) {
        sheet = replace(&sheet, ORDER, WITH_PROPS, Some(1));
    } else {
        let mut s = b"@layer properties;\n".to_vec();
        s.extend_from_slice(&sheet);
        sheet = s;
    }
    if !sheet.ends_with(b"\n") {
        sheet.push(b'\n');
    }
    sheet.extend_from_slice(head.as_bytes());
    sheet.extend_from_slice(b"*,::before,::after,::backdrop{");
    sheet.extend_from_slice(&decls);
    sheet.extend_from_slice(b"}}}\n");
    sheet
}

/// WithPropertiesFallback adds Tailwind v4's `properties` layer to a
/// generated sheet: in browsers without working @property, every registered
/// --tw-* variable is reset on each element. Calling it again on its own
/// output rebuilds the block.
pub fn with_properties_fallback(sheet: &str) -> String {
    into_string(with_properties_fallback_bytes(sheet.as_bytes()))
}

static SOURCE_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?-u)(@source[\t\n\f\r ]+(?:not[\t\n\f\r ]+)?)(["'])([^"'\n]+)(["'])"#).unwrap()
});
static IMPORT_SRC_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?-u)(@import[\t\n\f\r ]+["']tailwindcss(?:/[^"']*)?["'][^;{]*?\bsource\()(["'])([^"'\n]+)(["'])"#,
    )
    .unwrap()
});

/// AbsolutizeSourcePaths on bytes.
pub fn absolutize_source_paths_bytes(css: &[u8], dir: &str) -> Vec<u8> {
    if !contains(css, b"source") {
        return css.to_vec();
    }
    let mut css = css.to_vec();
    for re in [&*SOURCE_PATH_RE, &*IMPORT_SRC_RE] {
        css = re
            .replace_all(&css, |sm: &Captures<'_>| {
                let p = lossy(&sm[3]).into_owned();
                if fpath::is_abs(&p) || p.starts_with('/') {
                    return sm[0].to_vec();
                }
                let mut v = sm[1].to_vec();
                v.extend_from_slice(&sm[2]);
                v.extend_from_slice(fpath::to_slash(&fpath::join2(dir, &p)).as_bytes());
                v.extend_from_slice(&sm[4]);
                v
            })
            .into_owned();
    }
    css
}

/// AbsolutizeSourcePaths rewrites relative paths in `@source "..."` and
/// `@import "tailwindcss" source("...")` to absolute paths under dir.
pub fn absolutize_source_paths(css: &str, dir: &str) -> String {
    into_string(absolutize_source_paths_bytes(css.as_bytes(), dir))
}
