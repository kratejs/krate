//! Go tailwind_container.go: the container-query container utilities.

use super::util::{arbitrary_value, decode_arbitrary};

/// containerUtilityCSS resolves `@container`, `@container/name`,
/// `@container-normal`, `@container-size` and `@container-inline-size`.
pub fn container_utility_css(base: &str) -> Option<String> {
    let rest = base.strip_prefix("@container")?;
    let (rest, name, has_name) = match rest.split_once('/') {
        Some((r, n)) => (r, n, true),
        None => (rest, "", false),
    };
    let mut nm = String::new();
    if has_name {
        let n = name.strip_prefix('[').unwrap_or(name);
        let n = n.strip_suffix(']').unwrap_or(n);
        nm = decode_arbitrary(n).trim().to_string();
        if nm.is_empty() {
            return None;
        }
    }
    let typ = match rest {
        "" | "-inline-size" => "inline-size".to_string(),
        "-normal" => "normal".to_string(),
        "-size" => "size".to_string(),
        _ => {
            let r = rest.strip_prefix('-').unwrap_or(rest);
            let (v, _) = arbitrary_value(r)?;
            if !rest.starts_with('-') {
                return None;
            }
            v
        }
    };
    let mut css = format!("container-type: {typ};");
    if has_name {
        css.push_str(&format!(" container-name: {nm};"));
    }
    Some(css)
}
