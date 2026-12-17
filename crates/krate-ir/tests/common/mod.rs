//! Shared helpers for the krate-ir integration tests.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use krate_eval::{BuildClock, EvalContext, EvalLimits};
use krate_ir::html::{RenderOptions, render_page};
use krate_ir::{IrContext, Module, compile_page};
use oxc_allocator::Allocator;
use scraper::{Html, Node};

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn reactdiff_dir() -> PathBuf {
    repo_root().join("packages/compiler/internal/build/testdata/reactdiff")
}

/// The fixtures added for the Rust compiler (class components,
/// `React.lazy`, `useId`), next to the Go test's.
pub fn crate_reactdiff_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reactdiff")
}

fn reactdiff_dirs() -> [PathBuf; 2] {
    [reactdiff_dir(), crate_reactdiff_dir()]
}

/// The fixture names of both directories, sorted.
pub fn fixture_names() -> Vec<String> {
    let mut names: Vec<String> = reactdiff_dirs()
        .iter()
        .flat_map(|d| std::fs::read_dir(d).expect("reactdiff fixtures"))
        .filter_map(|e| {
            let p = e.ok()?.path();
            if p.extension()? != "tsx" {
                return None;
            }
            Some(p.file_stem()?.to_string_lossy().into_owned())
        })
        .collect();
    names.sort();
    let len = names.len();
    names.dedup();
    assert_eq!(
        len,
        names.len(),
        "a fixture name is used in both directories"
    );
    names
}

pub fn fixture_source(name: &str) -> String {
    reactdiff_dirs()
        .iter()
        .map(|d| d.join(format!("{name}.tsx")))
        .find(|p| p.exists())
        .map(|p| std::fs::read_to_string(p).expect("fixture"))
        .expect("fixture")
}

pub fn context() -> IrContext {
    IrContext {
        root: Default::default(),
        eval: EvalContext::new(
            BuildClock::fixed(1_765_553_445_123.0),
            EvalLimits::default(),
        ),
        tiers: Default::default(),
    }
}

/// The IR snapshot cases: name, then module paths under tests/ir (layouts
/// first, the page last).
pub const IR_CASES: &[(&str, &[&str])] = &[
    ("state", &["state.tsx"]),
    ("signals", &["signals.tsx"]),
    ("shadowing", &["shadowing.tsx"]),
    ("props_flow", &["props_flow.tsx"]),
    ("tiers", &["tiers.tsx"]),
    ("use_client", &["use_client.tsx"]),
    ("builtins", &["builtins.tsx"]),
    ("layout", &["layout/_layout.tsx", "layout/page.tsx"]),
];

/// Compiles one IR case and returns its snapshot and its HTML with
/// hydration markers.
pub fn compile_case(ctx: &IrContext, files: &[&str]) -> (String, String) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ir");
    let alloc = Allocator::default();
    let sources: Vec<String> = files
        .iter()
        .map(|f| std::fs::read_to_string(dir.join(f)).expect("case source"))
        .collect();
    let modules: Vec<Module<'_>> = files
        .iter()
        .zip(&sources)
        .map(|(f, s)| Module::parse(&alloc, f, s, &ctx.tiers).expect("parse"))
        .collect();
    let (page, layouts) = modules.split_last().expect("a page");
    let layouts: Vec<&Module<'_>> = layouts.iter().collect();
    let ir = compile_page(ctx, &alloc, page, &layouts).expect("compile");
    let source = (files.len() == 1).then(|| sources[0].as_str());
    let snap = krate_ir::snapshot::snapshot(&ir, source);
    (snap, render_page(&ir, RenderOptions { markers: true }))
}

/// Compiles a page module and renders its initial HTML.
pub fn render_source(
    ctx: &IrContext,
    path: &str,
    src: &str,
    markers: bool,
) -> Result<String, String> {
    let alloc = Allocator::default();
    let module = Module::parse(&alloc, path, src, &ctx.tiers).map_err(|e| format!("{e:?}"))?;
    let page = compile_page(ctx, &alloc, &module, &[]).map_err(|e| e.to_string())?;
    Ok(render_page(&page, RenderOptions { markers }))
}

fn is_krate_attr(k: &str) -> bool {
    k == "data-k" || k.starts_with("data-kattr-") || k.starts_with("data-krate-")
}

/// Parses an HTML fragment in body context and returns one line per DOM
/// node, normalized as the Go differential test does: comments dropped,
/// Krate attributes dropped, attributes sorted, adjacent text merged.
pub fn canonical(fragment: &str) -> Vec<String> {
    let doc = Html::parse_fragment(fragment);
    let mut out = Vec::new();
    walk(doc.root_element(), 0, &mut out);
    out
}

fn walk(parent: scraper::ElementRef<'_>, depth: usize, out: &mut Vec<String>) {
    let ind = "  ".repeat(depth);
    let mut text = String::new();
    let flush = |text: &mut String, out: &mut Vec<String>| {
        if !text.is_empty() {
            out.push(format!("{ind}#text {text:?}"));
            text.clear();
        }
    };
    for child in parent.children() {
        match child.value() {
            Node::Comment(_) => {}
            Node::Text(t) => text.push_str(t),
            Node::Element(el) => {
                flush(&mut text, out);
                let mut attrs: Vec<String> = el
                    .attrs
                    .iter()
                    .filter(|(k, _)| !is_krate_attr(&k.local))
                    .map(|(k, v)| {
                        let name = match &k.prefix {
                            Some(p) => format!("{p}:{}", k.local),
                            None => k.local.to_string(),
                        };
                        format!("{name}={:?}", &**v)
                    })
                    .collect();
                attrs.sort();
                let mut line = format!("{ind}<{}", el.name());
                if !attrs.is_empty() {
                    line.push(' ');
                    line.push_str(&attrs.join(" "));
                }
                line.push('>');
                out.push(line);
                let el_ref = scraper::ElementRef::wrap(child).expect("element");
                walk(el_ref, depth + 1, out);
            }
            _ => {}
        }
    }
    flush(&mut text, out);
}

/// A side-by-side diff of two canonical renderings.
pub fn line_diff(react: &[String], krate: &[String]) -> String {
    let mut s = String::new();
    for i in 0..react.len().max(krate.len()) {
        let r = react.get(i).map(String::as_str).unwrap_or("");
        let k = krate.get(i).map(String::as_str).unwrap_or("");
        if r == k {
            s.push_str(&format!("    {r}\n"));
        } else {
            s.push_str(&format!("  - {r}   (react)\n  + {k}   (krate)\n"));
        }
    }
    s
}
