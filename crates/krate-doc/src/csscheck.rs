//! Counts what the style engine would ignore in a site's stylesheets:
//! declarations it rejects, selectors it cannot parse, and the at-rules used.

use crate::parse_flags;
use krate_doc::{Doc, Options};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Default)]
struct Counts {
    declarations: u64,
    custom_properties: u64,
    with_var: u64,
    rules: u64,
    /// Property name to (count, example value) for unknown properties.
    unknown_properties: BTreeMap<String, (u64, String)>,
    /// `property: value shape` to (count, example) for rejected values.
    rejected_values: BTreeMap<String, (u64, String)>,
    rejected_selectors: BTreeMap<String, (u64, String)>,
    at_rules: BTreeMap<String, u64>,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (_, dirs) = parse_flags(args)?;
    if dirs.is_empty() {
        return Err("usage: krate-doc csscheck <dist dir>...".into());
    }
    // Any document will do: it only lends its parser context.
    let doc = Doc::load(
        "<!doctype html><p>x",
        &Options::new("/nonexistent", "index.html"),
    );
    let mut counts = Counts::default();
    let mut files = 0;
    let mut seen = std::collections::HashSet::new();
    for dir in &dirs {
        let mut stack = vec![Path::new(dir).to_path_buf()];
        while let Some(path) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&path) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|e| e == "css") {
                    let Ok(css) = std::fs::read_to_string(&p) else {
                        continue;
                    };
                    // The same sheet under two names counts once.
                    if seen.insert(css.clone()) {
                        files += 1;
                        block(&strip_comments(&css), false, &doc, &mut counts);
                    }
                }
            }
        }
    }

    println!("stylesheets: {files} distinct .css files");
    println!(
        "style rules: {}, declarations: {} (plus {} custom property definitions)",
        counts.rules, counts.declarations, counts.custom_properties
    );
    println!(
        "declarations whose value uses var() and cannot be checked ahead of time: {}",
        counts.with_var
    );
    let total = |m: &BTreeMap<String, (u64, String)>| m.values().map(|v| v.0).sum::<u64>();
    println!("\nat-rules used:");
    for (name, n) in sorted(
        counts
            .at_rules
            .iter()
            .map(|(k, v)| (k.clone(), (*v, String::new()))),
    ) {
        println!("  {:>6}  @{name}", n.0);
    }
    for (title, map) in [
        (
            "declarations with a property the engine does not know",
            &counts.unknown_properties,
        ),
        (
            "declarations with a value the engine rejects",
            &counts.rejected_values,
        ),
        (
            "selectors the engine cannot parse (the whole rule is dropped)",
            &counts.rejected_selectors,
        ),
    ] {
        println!("\n{title}: {}", total(map));
        for (name, (n, example)) in sorted(map.iter().map(|(k, v)| (k.clone(), v.clone()))) {
            println!("  {n:>6}  {name}    e.g. {}", clip(&example));
        }
    }
    Ok(())
}

fn sorted(it: impl Iterator<Item = (String, (u64, String))>) -> Vec<(String, (u64, String))> {
    let mut v: Vec<_> = it.collect();
    v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(a.0.cmp(&b.0)));
    v
}

fn clip(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 90 {
        format!("{}...", s.chars().take(87).collect::<String>())
    } else {
        s
    }
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Splits the contents of a block into `prelude { inner }` rules and
/// `;`-terminated items, minding strings and brackets.
fn items(src: &str) -> Vec<(&str, Option<&str>)> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut round = 0i32;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                let q = b[i];
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' | b'[' => round += 1,
            b')' | b']' => round -= 1,
            b';' if round <= 0 => {
                out.push((&src[start..i], None));
                start = i + 1;
            }
            b'{' if round <= 0 => {
                let open = i;
                let mut depth = 1;
                i += 1;
                while i < b.len() && depth > 0 {
                    match b[i] {
                        b'"' | b'\'' => {
                            let q = b[i];
                            i += 1;
                            while i < b.len() && b[i] != q {
                                if b[i] == b'\\' {
                                    i += 1;
                                }
                                i += 1;
                            }
                        }
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
                let close = i.min(b.len()).saturating_sub(1).max(open + 1);
                out.push((&src[start..open], Some(&src[open + 1..close])));
                start = i;
                round = 0;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    if start < src.len() {
        out.push((&src[start.min(src.len())..], None));
    }
    out
}

/// `declarations`: whether bare `name: value` items here are declarations
/// (inside a style rule) or not (top level, inside @media).
fn block(src: &str, declarations: bool, doc: &Doc, c: &mut Counts) {
    for (prelude, inner) in items(src) {
        let prelude = prelude.trim();
        if prelude.is_empty() && inner.is_none() {
            continue;
        }
        if let Some(at) = prelude.strip_prefix('@') {
            let name: String = at
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
                .collect::<String>()
                .to_ascii_lowercase();
            *c.at_rules.entry(name.clone()).or_default() += 1;
            let Some(inner) = inner else { continue };
            match name.as_str() {
                // Rule lists. Inside a style rule these hold declarations too.
                "media" | "supports" | "layer" | "container" | "scope" | "starting-style" => {
                    block(inner, declarations, doc, c)
                }
                // Descriptors or keyframes: not style declarations.
                _ => {}
            }
            continue;
        }
        match inner {
            Some(inner) => {
                c.rules += 1;
                // A nested rule's selector may start with a combinator or `&`.
                let nested = declarations;
                if !nested && doc.inner().try_parse_selector_list(prelude).is_err() {
                    let key = selector_feature(prelude);
                    let e = c
                        .rejected_selectors
                        .entry(key)
                        .or_insert((0, prelude.to_string()));
                    e.0 += 1;
                }
                block(inner, true, doc, c);
            }
            None if declarations => declaration(prelude, doc, c),
            None => {}
        }
    }
}

fn declaration(text: &str, doc: &Doc, c: &mut Counts) {
    let Some((name, value)) = text.split_once(':') else {
        return;
    };
    let name = name.trim().to_ascii_lowercase();
    let value = value.trim();
    let value = value.strip_suffix("!important").map_or(value, str::trim);
    if name.starts_with("--") {
        c.custom_properties += 1;
        return;
    }
    c.declarations += 1;
    if !krate_doc::css_property_is_supported(&name) {
        let e = c
            .unknown_properties
            .entry(name)
            .or_insert((0, value.to_string()));
        e.0 += 1;
        return;
    }
    if value.contains("var(") {
        c.with_var += 1;
        return;
    }
    if !doc.inner().css_declaration_is_valid(&name, value) {
        let e = c
            .rejected_values
            .entry(format!("{name}: {}", value_shape(value)))
            .or_insert((0, value.to_string()));
        e.0 += 1;
    }
}

/// The functions and keywords of a value without its numbers, to group by.
fn value_shape(value: &str) -> String {
    let mut out = String::new();
    let mut last_hash = false;
    for ch in value.chars() {
        if ch.is_ascii_digit() || (ch == '.' && last_hash) {
            if !last_hash {
                out.push('#');
            }
            last_hash = true;
        } else {
            out.push(ch);
            last_hash = false;
        }
    }
    clip(&out).chars().take(60).collect()
}

/// The pseudo-classes and pseudo-elements a selector uses, to group by.
fn selector_feature(selector: &str) -> String {
    let mut found: Vec<String> = Vec::new();
    let b = selector.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b':' {
            let start = i;
            while i < b.len() && b[i] == b':' {
                i += 1;
            }
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
                i += 1;
            }
            let name = selector[start..i].to_string();
            if !found.contains(&name) {
                found.push(name);
            }
        } else {
            i += 1;
        }
    }
    if found.is_empty() {
        "(no pseudo-class)".to_string()
    } else {
        found.join(" ")
    }
}
