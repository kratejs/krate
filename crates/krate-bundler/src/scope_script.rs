//! The script of a page's CSS scopes: keyboard, focus and ARIA states that
//! CSS cannot give. A page gets what its scopes can use.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

use crate::app::CompiledPage;
use crate::bundler::BundleOutput;

const SOURCE: &str = include_str!("js/cssaria.js");
const TABS: &str = include_str!("js/csstabs.js");

/// The parts of cssaria.js, as its `#if` lines name them.
const MODAL: &str = "modal";
const MENU: &str = "menu";
const TAB: &str = "tabs";
const ACCORDION: &str = "accordion";
/// Layers that close on a press outside of them.
const LAYER: &str = "layer";
/// Triggers that are not labels, and scopes that code opens and closes.
const BRIDGE: &str = "bridge";
const ALL: [&str; 6] = [MODAL, MENU, TAB, ACCORDION, LAYER, BRIDGE];

type Features = BTreeSet<&'static str>;

/// Adds what a role or the kind of a scope needs.
fn add(name: &str, out: &mut Features) {
    out.extend(match name {
        "dialog" | "alertdialog" | "modal" => &[MODAL][..],
        "popover" => &[MODAL, LAYER],
        "menu" | "menubar" => &[MENU, LAYER],
        "nav" => &[LAYER],
        "tab" | "tabs" | "tablist" | "option" | "listbox" => &[TAB],
        "accordion" | "disclosure" => &[ACCORDION],
        n if n.starts_with("menuitem") => &[MENU],
        _ => &[],
    });
}

/// The values of an attribute in markup, quoted or not. In a script the
/// quotes may be escaped.
fn attributes<'t>(html: &'t str, name: &str) -> impl Iterator<Item = &'t str> {
    let start = format!(" {name}=");
    let len = start.len();
    html.match_indices(&start)
        .map(|(i, _)| i)
        .collect::<Vec<_>>()
        .into_iter()
        .map(move |i| {
            let v = &html[i + len..];
            let v = v.strip_prefix('\\').unwrap_or(v);
            let v = v.strip_prefix(['"', '\'']).unwrap_or(v);
            &v[..v.find(['"', '\'', '\\', ' ', '>']).unwrap_or(v.len())]
        })
}

/// The values of a field in scripts, where it is a string.
fn fields<'t>(code: &'t str, name: &str) -> Vec<&'t str> {
    code.match_indices(name)
        .filter(|(i, _)| {
            !code[..*i]
                .ends_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.'))
        })
        .filter_map(|(i, _)| {
            let v = code[i + name.len()..].trim_start_matches(['"', '\'']);
            let v = v.strip_prefix(':')?.trim_start();
            let q = v.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
            let v = &v[1..];
            Some(&v[..v.find(q)?])
        })
        .collect()
}

/// What markup needs: the document, or the templates in a script.
fn markup(html: &str, out: &mut Features) {
    for name in ["data-kz", "role", "aria-haspopup"] {
        for v in attributes(html, name) {
            add(v, out);
        }
    }
    if html.contains("aria-modal=") {
        out.insert(MODAL);
    }
    if ["data-kfor=", "data-kzo=", "data-kopen=", "data-kvalue="]
        .iter()
        .any(|a| html.contains(a))
    {
        out.insert(BRIDGE);
    }
}

/// What the scopes in the document and the ones its scripts can add need.
fn features<'t>(body: &str, scripts: impl IntoIterator<Item = &'t str>) -> Features {
    let mut out = Features::new();
    markup(body, &mut out);
    for code in scripts {
        markup(code, &mut out);
        // The description of a scope: its kind and the roles of its parts.
        for v in fields(code, "kz").into_iter().filter(|v| !v.is_empty()) {
            add(v, &mut out);
            out.insert(BRIDGE);
        }
        for name in ["tr", "it", "pr", "hp", "role"] {
            for v in fields(code, name) {
                add(v, &mut out);
            }
        }
        if code.contains("data-kzo") || code.contains(" data-kz=") {
            out.insert(BRIDGE);
        }
    }
    out
}

/// cssaria.js without the parts for other features than `on`.
fn cut(on: &Features) -> String {
    let mut open = Vec::new();
    let mut out = String::new();
    for line in SOURCE.lines() {
        if let Some(of) = line.strip_prefix("//#if ") {
            open.push(of.split(' ').any(|f| on.contains(f)));
        } else if line == "//#end" {
            open.pop();
        } else if open.iter().all(|o| *o) {
            out.push_str(line);
            out.push('\n');
        }
    }
    debug_assert!(open.is_empty());
    let all = format!("\"{}\"", ALL.join(" "));
    debug_assert!(out.contains(&all));
    let have: Vec<&str> = on.iter().copied().collect();
    out.replacen(&all, &format!("\"{}\"", have.join(" ")), 1)
}

fn minify(code: &str) -> String {
    use oxc_codegen::{Codegen, CodegenOptions};
    use oxc_minifier::{Minifier, MinifierOptions};
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, code, oxc_span::SourceType::cjs()).parse();
    if ret.diagnostics.has_errors() {
        debug_assert!(false, "the scope script does not parse");
        return code.to_owned();
    }
    let mut program = ret.program;
    let min = Minifier::new(MinifierOptions::default()).minify(&alloc, &mut program);
    Codegen::new()
        .with_options(CodegenOptions::minify())
        .with_scoping(min.scoping)
        .build(&program)
        .code
        // It is written into the document.
        .replace("</", "<\\/")
}

/// The script for a page's scopes; `body` is its document and `entry` its
/// script in `client`.
pub(crate) fn script(
    c: &CompiledPage,
    body: &str,
    client: &BundleOutput,
    entry: Option<&str>,
    minified: bool,
) -> String {
    // What a request renders is not known here.
    let whole = c.request_time
        || c.per_request
        || c.streaming
        || c.server_only
        || !c.holes.is_empty()
        || !c.islands.is_empty()
        || c.server_islands.is_some();
    let on = if whole {
        ALL.into_iter().collect()
    } else {
        features(body, scripts(client, entry))
    };
    built(&on, minified)
}

/// The scripts an entry can load.
fn scripts<'c>(client: &'c BundleOutput, entry: Option<&str>) -> Vec<&'c str> {
    let mut seen = BTreeSet::new();
    let mut queue: Vec<String> = entry.map(str::to_owned).into_iter().collect();
    let mut out = Vec::new();
    while let Some(p) = queue.pop() {
        if let Some(f) = client.file(&p)
            && seen.insert(p)
        {
            queue.extend(f.imports.iter().chain(&f.dynamic_imports).cloned());
            out.extend(std::str::from_utf8(&f.contents));
        }
    }
    out
}

fn built(on: &Features, minified: bool) -> String {
    static BUILT: OnceLock<Mutex<BTreeMap<(String, bool), String>>> = OnceLock::new();
    let key = on.iter().copied().collect::<Vec<_>>().join(" ");
    let mut built = BUILT
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    built
        .entry((key, minified))
        .or_insert_with(|| {
            // A tab list needs no layers and no controlled bridge.
            let code = if on.iter().eq([&TAB]) {
                TABS.to_owned()
            } else {
                cut(on)
            };
            if minified { minify(&code) } else { code }
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_gets_what_its_scopes_use() {
        let of = |body: &str, code: &str| {
            let on = features(body, [code]);
            on.into_iter().collect::<Vec<_>>().join(" ")
        };
        assert_eq!(of("<div data-kz=\"accordion\"></div>", ""), "accordion");
        assert_eq!(of("<div data-kz=tabs><b role=tab>", ""), "tabs");
        assert_eq!(of("<div data-kz=\"menu\" class=\"a\">", ""), "layer menu");
        assert_eq!(
            of("<div data-kz=\"popover\"><p role=\"dialog\">", ""),
            "layer modal"
        );
        assert_eq!(
            of("<div data-kz=\"accordion\"><b data-kfor=\"x\">", ""),
            "accordion bridge"
        );
        // A scope a script adds later.
        for code in [
            "{o:[],k:`group`,kz:`dialog`,tr:`button`}",
            "{ \"kz\": \"dialog\", \"tr\": \"button\" }",
            "t(`<div data-kz=dialog><b>`)",
            "t(\"<div data-kz=\\\"dialog\\\"><b>\")",
        ] {
            assert_eq!(
                of("<div data-kz=\"accordion\">", code),
                "accordion bridge modal"
            );
        }
        // A template of direct code.
        assert_eq!(of("", "t(`<div role=\"dialog\" class=a>`)"), "modal");
        assert_eq!(of("", "t('<ul role=\\'menu\\'>')"), "layer menu");
        assert_eq!(
            of("<div data-kz=\"accordion\">", "{kz:``,tr:``,x:a.kz}"),
            "accordion"
        );
    }

    #[test]
    fn every_part_stands_alone() {
        let full = built(&ALL.into_iter().collect(), true).len();
        for n in 0..1u32 << ALL.len() {
            let on: Features = ALL
                .into_iter()
                .enumerate()
                .filter(|(i, _)| n >> i & 1 == 1)
                .map(|(_, f)| f)
                .collect();
            let code = cut(&on);
            assert!(!code.contains("//#"), "{on:?}");
            // Nothing calls a function that was left out.
            for (name, _) in SOURCE.match_indices("\nfunction ").map(|(i, _)| {
                let rest = &SOURCE[i + 10..];
                rest.split_at(rest.find('(').unwrap_or_default())
            }) {
                let called = code.match_indices(&format!("{name}(")).any(|(i, _)| {
                    !code[..i].ends_with(|c: char| {
                        c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ' ')
                    })
                });
                assert!(
                    !called || code.contains(&format!("function {name}(")),
                    "{name} with {on:?}"
                );
            }
            assert!(built(&on, true).len() <= full);
        }
        // What the docs say.
        for (on, most) in [(ACCORDION, 5_500), (MODAL, 7_500), (TAB, 2_300)] {
            let len = built(&[on].into_iter().collect(), true).len();
            assert!(len < most, "{on} has {len} bytes");
        }
    }
}
