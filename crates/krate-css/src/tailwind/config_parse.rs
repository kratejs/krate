//! Go tailwind_config_parse.go: the static tailwind.config parser. Go scans
//! the source text itself (no JS parser), so this does too.

use std::collections::HashMap;

use regex::Regex;

use super::config::{TailwindConfig, merge_color_shades};
use super::gostr::{StrMap, contains_any, fields, trim_right_set};
use super::theme::{TailwindTheme, default_tailwind_theme};
use super::util::{skip_string, split_top_level_commas};

type Conv = fn(&str) -> Option<String>;

/// ParseTailwindConfigStatic parses a tailwind.config file without running it.
pub fn parse_tailwind_config_static(path: &str) -> Option<TailwindConfig> {
    parse_with_theme(path, default_tailwind_theme())
}

pub(super) fn parse_with_theme(path: &str, theme: TailwindTheme) -> Option<TailwindConfig> {
    let data = std::fs::read(path).ok()?;
    let src = strip_js_comments(&String::from_utf8_lossy(&data));
    let mut cfg = TailwindConfig {
        theme,
        ..Default::default()
    };
    apply_config_scalars(&src, &mut cfg);
    let Some(theme_src) = extract_block(&src, "theme") else {
        return Some(cfg);
    };
    let (ov, ext) = split_theme_blocks(&theme_src);
    let mut warns: Vec<String> = Vec::new();
    {
        let t = &mut cfg.theme;
        let mut w = |m: String| warns.push(m);
        apply_theme_key("spacing", &ov, &ext, &mut t.spacing, None, &mut w);
        apply_theme_key(
            "screens",
            &ov,
            &ext,
            &mut t.screens,
            Some(scalar_value),
            &mut w,
        );
        apply_theme_key("maxWidth", &ov, &ext, &mut t.max_width, None, &mut w);
        apply_theme_key("minWidth", &ov, &ext, &mut t.min_width, None, &mut w);
        apply_theme_key("lineHeight", &ov, &ext, &mut t.line_height, None, &mut w);
        apply_theme_key("opacity", &ov, &ext, &mut t.opacity, None, &mut w);
        apply_theme_key(
            "fontFamily",
            &ov,
            &ext,
            &mut t.font_family,
            Some(font_family_value),
            &mut w,
        );
        apply_theme_key("borderRadius", &ov, &ext, &mut t.radii, None, &mut w);
        apply_theme_key("boxShadow", &ov, &ext, &mut t.shadows, None, &mut w);
        apply_theme_key(
            "fontSize",
            &ov,
            &ext,
            &mut t.text_sizes,
            Some(font_size_value),
            &mut w,
        );
        apply_theme_key("fontWeight", &ov, &ext, &mut t.font_weights, None, &mut w);
        apply_theme_key("letterSpacing", &ov, &ext, &mut t.tracking, None, &mut w);
        apply_theme_key("animation", &ov, &ext, &mut t.animation, None, &mut w);
        apply_keyframes(&ov, &ext, &mut t.keyframes, &mut w);
    }
    cfg.warnings.extend(warns);
    if let Some(colors) = parse_color_map(&ov, "colors") {
        cfg.theme.colors = colors;
    } else if let Some(colors) = parse_color_map(&ext, "colors") {
        merge_color_shades(&mut cfg.theme.colors, &colors);
    }
    Some(cfg)
}

/// Tailwind 3 ships its sRGB palette as a literal in src/public/colors.js.
/// Read only named numeric shades, never evaluating the module or its getters.
/// A missing or unrecognized distribution leaves the built-in palette intact.
pub(super) fn installed_v3_colors(root: &str) -> Option<HashMap<String, StrMap>> {
    let dir = std::path::Path::new(root).join("node_modules/tailwindcss");
    let read = |file: &str| {
        let path = dir.join(file);
        let meta = path.metadata().ok()?;
        if !meta.is_file() || meta.len() > 128 * 1024 {
            return None;
        }
        std::fs::read_to_string(path).ok()
    };
    let package: serde_json::Value = serde_json::from_str(&read("package.json")?).ok()?;
    if package["name"] != "tailwindcss" || !package["version"].as_str()?.starts_with("3.") {
        return None;
    }
    let source = strip_js_comments(&read("src/public/colors.js")?);
    let (_, object) = source.split_once("export default")?;
    let mut colors = parse_color_map(&format!("colors: {}", object.trim_start()), "colors")?;
    colors.retain(|name, shades| {
        shades.retain(|shade, value| {
            shade.parse::<u16>().is_ok()
                && value.len() == 7
                && value.starts_with('#')
                && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
        });
        !shades.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic())
    });
    (!colors.is_empty()).then_some(colors)
}

/// stripJSComments blanks out `//` and `/* */` comments.
pub fn strip_js_comments(src: &str) -> String {
    if !src.contains('/') {
        return src.to_string();
    }
    let b = src.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\'' || c == b'"' || c == b'`' {
            let j = skip_string(src, i);
            out.extend_from_slice(&b[i..j]);
            i = j;
        } else if c == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            match crate::goutil::find(&b[i + 2..], b"*/") {
                None => i = b.len(),
                Some(end) => {
                    for &r in &b[i..i + 2 + end + 2] {
                        if r == b'\n' {
                            out.push(b'\n');
                        }
                    }
                    out.push(b' ');
                    i += 2 + end + 2;
                }
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn split_theme_blocks(theme_src: &str) -> (String, String) {
    if let Some(ext) = extract_block(theme_src, "extend") {
        return (remove_block(theme_src, "extend"), ext);
    }
    (theme_src.to_string(), String::new())
}

fn apply_theme_key(
    key: &str,
    ov: &str,
    ext: &str,
    target: &mut StrMap,
    conv: Option<Conv>,
    warn: &mut dyn FnMut(String),
) {
    if let Some(m) = parse_flat_map(ov, key, conv, warn)
        && !m.is_empty()
    {
        *target = m;
        return;
    }
    if let Some(m) = parse_flat_map(ext, key, conv, warn)
        && !m.is_empty()
    {
        for (k, v) in m {
            target.insert(k, v);
        }
    }
}

fn parse_flat_map(
    src: &str,
    key: &str,
    conv: Option<Conv>,
    warn: &mut dyn FnMut(String),
) -> Option<StrMap> {
    let block = extract_block(src, key)?;
    let conv = conv.unwrap_or(scalar_value);
    let mut out = StrMap::new();
    for (k, v) in top_level_entries_ordered(&block) {
        if let Some(x) = conv(&v) {
            out.insert(k, x);
        } else {
            warn(format!(
                "tailwind.config theme.{key}.{k}: value `{}` cannot be evaluated statically; set tailwind.executeConfig to evaluate the config",
                abbreviate(&v)
            ));
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

fn abbreviate(s: &str) -> String {
    let s = fields(s).join(" ");
    if s.len() > 60 {
        let mut cut = 57;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        return format!("{}...", &s[..cut]);
    }
    s
}

fn font_family_value(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.starts_with('[') {
        let inner = bracket_body(raw)?;
        let mut parts = Vec::new();
        for item in split_top_level_commas(&inner) {
            let v = scalar_value(&item)?;
            parts.push(quote_family(&v));
        }
        if parts.is_empty() {
            return None;
        }
        return Some(parts.join(", "));
    }
    scalar_value(raw)
}

fn quote_family(v: &str) -> String {
    if contains_any(v, " \t") && !v.starts_with('"') && !v.starts_with('\'') {
        return format!("\"{v}\"");
    }
    v.to_string()
}

fn bracket_body(s: &str) -> Option<String> {
    let b = s.as_bytes();
    if b.len() < 2 || b[0] != b'[' {
        return None;
    }
    let mut depth = 0i64;
    let mut j = 0;
    while j < b.len() {
        match b[j] {
            b'\'' | b'"' | b'`' => {
                j = skip_string(s, j);
                continue;
            }
            b'[' | b'{' | b'(' => depth += 1,
            b']' | b'}' | b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(s[1..j].to_string());
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn font_size_value(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if !raw.starts_with('[') {
        return scalar_value(raw);
    }
    let inner = bracket_body(raw)?;
    let items = split_top_level_commas(&inner);
    if items.is_empty() {
        return None;
    }
    let size = scalar_value(&items[0])?;
    let mut out = format!("font-size: {size};");
    if items.len() > 1 {
        let second = items[1].trim();
        if second.starts_with('{') {
            let body = brace_body(second).unwrap_or_default();
            for (k, v) in top_level_entries_ordered(&body) {
                if let Some(v) = scalar_value(&v) {
                    out.push_str(&format!(" {}: {v};", camel_to_kebab(&k)));
                }
            }
        } else if let Some(v) = scalar_value(second) {
            out.push_str(&format!(" line-height: {v};"));
        }
    }
    Some(out)
}

fn camel_to_kebab(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn apply_keyframes(ov: &str, ext: &str, target: &mut StrMap, warn: &mut dyn FnMut(String)) {
    let mut parse = |src: &str| -> StrMap {
        let mut out = StrMap::new();
        let Some(block) = extract_block(src, "keyframes") else {
            return out;
        };
        for (kk, kv) in top_level_entries_ordered(&block) {
            let Some(body) = brace_body(&kv) else {
                warn(format!(
                    "tailwind.config theme.keyframes.{kk}: expected an object of frames"
                ));
                continue;
            };
            let mut sb = String::new();
            for (fk, fv) in top_level_entries_ordered(&body) {
                let Some(props) = brace_body(&fv) else {
                    warn(format!(
                        "tailwind.config theme.keyframes.{kk}.{fk}: expected an object of declarations"
                    ));
                    continue;
                };
                sb.push_str(&format!("{fk}{{"));
                for (pk, pv) in top_level_entries_ordered(&props) {
                    let Some(v) = scalar_value(&pv) else {
                        warn(format!(
                            "tailwind.config theme.keyframes.{kk}.{fk}.{pk}: value cannot be evaluated statically"
                        ));
                        continue;
                    };
                    sb.push_str(&format!("{}:{v};", camel_to_kebab(&unquote(&pk))));
                }
                sb.push('}');
            }
            out.insert(kk, sb);
        }
        out
    };
    let m = parse(ov);
    if !m.is_empty() {
        *target = m;
        return;
    }
    let m = parse(ext);
    for (k, v) in m {
        target.insert(k, v);
    }
}

fn apply_config_scalars(src: &str, cfg: &mut TailwindConfig) {
    if let Some(raw) = raw_value_after_key(src, "darkMode") {
        let (strategy, selector, warn) = parse_dark_mode_value(&raw);
        if !strategy.is_empty() {
            cfg.theme.dark_mode = strategy.clone();
            cfg.dark_mode = strategy;
            cfg.theme.dark_selector = selector;
        }
        if !warn.is_empty() {
            cfg.warnings.push(warn);
        }
    }
    if let Some(raw) = raw_value_after_key(src, "prefix")
        && let Some(v) = scalar_value(&raw)
        && !v.is_empty()
    {
        let p = trim_right_set(&v, "-:").to_string();
        cfg.warnings.push(format!(
            "tailwind.config prefix '{v}': Krate uses the v4 prefix syntax ({p}:flex)"
        ));
        cfg.theme.prefix = p;
    }
    if let Some(raw) = raw_value_after_key(src, "important") {
        let raw = raw.trim();
        if raw == "true" {
            cfg.theme.important = "true".into();
        } else if let Some(v) = scalar_value(raw)
            && raw != "false"
            && !v.is_empty()
        {
            cfg.theme.important = v;
        }
    }
    if let Some(raw) = raw_value_after_key(src, "plugins") {
        match bracket_body(raw.trim()) {
            Some(inner) if inner.trim().is_empty() => {}
            _ => cfg.warnings.push("tailwind.config plugins: JS plugins are not executed by Krate; utilities and variants they add will not be generated".into()),
        }
    }
    for k in [
        "presets",
        "corePlugins",
        "safelist",
        "blocklist",
        "separator",
    ] {
        if let Some(raw) = raw_value_after_key(src, k) {
            let inner = raw.trim();
            if inner != "[]" && inner != "{}" && !inner.is_empty() {
                cfg.warnings.push(format!(
                    "tailwind.config {k} is not supported by Krate and was ignored"
                ));
            }
        }
    }
}

fn parse_dark_mode_value(raw: &str) -> (String, String, String) {
    let raw = raw.trim();
    let mut items: Vec<String> = Vec::new();
    if raw.starts_with('[') {
        let Some(inner) = bracket_body(raw) else {
            return (
                String::new(),
                String::new(),
                "tailwind.config darkMode: could not parse the value".into(),
            );
        };
        for item in split_top_level_commas(&inner) {
            items.push(scalar_value(&item).unwrap_or_default());
        }
    } else if let Some(v) = scalar_value(raw) {
        items.push(v);
    }
    if items.is_empty() {
        return (String::new(), String::new(), String::new());
    }
    match items[0].as_str() {
        "class" | "selector" => {
            let sel = items.get(1).cloned().unwrap_or_default();
            (items[0].clone(), sel, String::new())
        }
        "media" => ("media".into(), String::new(), String::new()),
        "variant" => (
            "class".into(),
            String::new(),
            "tailwind.config darkMode: the 'variant' form is not supported; use ['selector', '.dark'] or @custom-variant dark".into(),
        ),
        other => (
            String::new(),
            String::new(),
            format!("tailwind.config darkMode: unknown strategy '{other}'"),
        ),
    }
}

fn key_re(prefix: &str, key: &str, suffix: &str) -> Regex {
    Regex::new(&format!("{prefix}{}{suffix}", regex::escape(key))).unwrap()
}

fn raw_value_after_key(src: &str, key: &str) -> Option<String> {
    let re = key_re(
        r#"(?m)(?:^|[\t\n\f\r {,])['"]?"#,
        key,
        r#"['"]?[\t\n\f\r ]*:[\t\n\f\r ]*"#,
    );
    let loc = re.find(src)?;
    let b = src.as_bytes();
    let mut i = loc.end();
    let start = i;
    let mut depth = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\'' || c == b'"' || c == b'`' {
            i = skip_string(src, i);
            continue;
        }
        if c == b'{' || c == b'[' || c == b'(' {
            depth += 1;
        } else if c == b'}' || c == b']' || c == b')' {
            if depth == 0 {
                break;
            }
            depth -= 1;
        } else if c == b',' && depth == 0 {
            break;
        }
        i += 1;
    }
    Some(src[start..i].trim().to_string())
}

fn parse_color_map(src: &str, key: &str) -> Option<HashMap<String, StrMap>> {
    let block = extract_block(src, key)?;
    let mut out: HashMap<String, StrMap> = HashMap::new();
    for (name, rest) in top_level_entries(&block) {
        let rest = rest.trim();
        if rest.starts_with('{') {
            let Some(inner) = brace_body(rest) else {
                continue;
            };
            let mut shades = StrMap::new();
            for (sk, sv) in top_level_entries(&inner) {
                if let Some(v) = scalar_value(&sv) {
                    shades.insert(sk, v);
                }
            }
            if !shades.is_empty() {
                out.insert(name, shades);
            }
            continue;
        }
        if let Some(v) = scalar_value(rest) {
            out.insert(name, StrMap::from([("DEFAULT".to_string(), v)]));
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

fn top_level_entries(body: &str) -> StrMap {
    top_level_entries_ordered(body).into_iter().collect()
}

fn top_level_entries_ordered(body: &str) -> Vec<(String, String)> {
    let b = body.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        while i < n && matches!(b[i], b',' | b' ' | b'\n' | b'\t' | b'\r') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let key_start = i;
        while i < n && b[i] != b':' && b[i] != b',' {
            if matches!(b[i], b'\'' | b'"' | b'`') {
                i = skip_string(body, i);
                continue;
            }
            i += 1;
        }
        if i >= n || b[i] == b',' {
            continue;
        }
        let key = unquote(body[key_start..i].trim());
        i += 1;
        let val_start = i;
        let mut depth = 0i64;
        while i < n {
            let c = b[i];
            if matches!(c, b'\'' | b'"' | b'`') {
                i = skip_string(body, i);
                continue;
            }
            match c {
                b'{' | b'[' | b'(' => depth += 1,
                b'}' | b']' | b')' => depth -= 1,
                b',' => {
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        if !key.is_empty() {
            out.push((key, body[val_start..i].trim().to_string()));
        }
        if i < n && b[i] == b',' {
            i += 1;
        }
    }
    out
}

fn brace_body(s: &str) -> Option<String> {
    let i = s.find('{')?;
    let b = s.as_bytes();
    let mut depth = 0;
    for (j, &c) in b.iter().enumerate().skip(i) {
        match c {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(s[i + 1..j].to_string());
                }
            }
            _ => {}
        }
    }
    None
}

fn scalar_value(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let c = s.as_bytes()[0];
    if c == b'{' || c == b'[' {
        return None;
    }
    if c == b'\'' || c == b'"' || c == b'`' {
        return Some(unquote(s));
    }
    if contains_any(s, "()") {
        return None;
    }
    for &c in s.as_bytes() {
        if !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-' | b'+' | b'%' | b' ')) {
            return None;
        }
    }
    Some(s.to_string())
}

fn block_bounds(src: &str, key: &str) -> Option<(usize, usize, usize)> {
    let re = key_re(r#"(['"]?"#, key, r#"['"]?)[\t\n\f\r ]*:[\t\n\f\r ]*\{"#);
    let loc = re.find(src)?;
    let start = loc.end() - 1;
    let b = src.as_bytes();
    let mut depth = 0;
    let mut i = start;
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((loc.start(), start, i));
                }
            }
            b'\'' | b'"' | b'`' => {
                let q = b[i];
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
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

/// extractBlock finds `key: { ... }` and returns the inner source.
pub fn extract_block(src: &str, key: &str) -> Option<String> {
    let (_, start, end) = block_bounds(src, key)?;
    Some(src[start + 1..end].to_string())
}

fn remove_block(src: &str, key: &str) -> String {
    match block_bounds(src, key) {
        Some((m0, _, end)) => format!("{}{}", &src[..m0], &src[end + 1..]),
        None => src.to_string(),
    }
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() >= 2 && (b[0] == b'\'' || b[0] == b'"') && b[b.len() - 1] == b[0] {
        return s[1..s.len() - 1].to_string();
    }
    s.to_string()
}
