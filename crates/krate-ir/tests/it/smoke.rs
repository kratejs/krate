//! Runs analysis and lowering over every .tsx file of the example app, the
//! docs site and the component library. Nothing may panic; the test prints
//! how many components lowered fully, partially (some value only known at
//! run time) or with constructs lowering does not support.

use crate::common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use krate_ir::ir::{Node, walk};
use krate_ir::{Module, compile_component};
use oxc_allocator::Allocator;

fn tsx_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "node_modules") {
                continue;
            }
            tsx_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "tsx") {
            out.push(p);
        }
    }
}

/// The spans of regions whose initial value the build did not know.
fn unknown_spans(nodes: krate_ir::ir::Nodes<'_>) -> Vec<oxc_span::Span> {
    use krate_ir::ir::{AttrValue, Initial};
    let mut out = Vec::new();
    walk(nodes, &mut |n| match n {
        Node::Element(e) => {
            for a in e.attrs {
                if let AttrValue::Dynamic(d) = a.value
                    && d.initial == Initial::Unknown
                {
                    out.push(d.region.span);
                }
            }
            for s in e.spreads {
                out.push(s.region.span);
            }
        }
        Node::DynText(t) if t.initial == Initial::Unknown => out.push(t.region.span),
        Node::DynChild(d) if matches!(d.initial, Initial::Unknown) => out.push(d.region.span),
        Node::Cond(c) if c.taken == Initial::Unknown => out.push(c.region.span),
        Node::List(l) if matches!(l.items, Initial::Unknown) => out.push(l.region.span),
        _ => {}
    });
    out
}

#[derive(Default)]
struct Counts {
    files: usize,
    parse_errors: usize,
    components: usize,
    full: usize,
    partial: usize,
    unsupported: usize,
    externals: usize,
    islands: usize,
}

#[test]
fn smoke_real_sources() {
    let ctx = common::context();
    let root = common::repo_root();
    let mut files = Vec::new();
    for dir in [
        "examples/src",
        "packages/web/src",
        "packages/components/src",
        "packages/primitives/src",
    ] {
        tsx_files(&root.join(dir), &mut files);
    }
    assert!(!files.is_empty(), "no sources found");
    let mut c = Counts::default();
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut declines: BTreeMap<&'static str, usize> = BTreeMap::new();
    for path in &files {
        c.files += 1;
        let src = std::fs::read_to_string(path).expect("source");
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned();
        let alloc = Allocator::default();
        let module = match Module::parse(&alloc, &rel, &src, &ctx.tiers) {
            Ok(m) => m,
            Err(_) => {
                c.parse_errors += 1;
                continue;
            }
        };
        for comp in module.components.iter() {
            c.components += 1;
            let page = compile_component(&ctx, &alloc, &module, comp.id);
            walk(page.root, &mut |n| match n {
                Node::External(_) => c.externals += 1,
                Node::Component(i) if i.boundary.is_some() => c.islands += 1,
                _ => {}
            });
            for d in &page.declined {
                *declines.entry(d.reason).or_default() += 1;
                if std::env::var_os("SMOKE_VERBOSE").is_some() {
                    println!(
                        "{rel}:{}: <{}> declined: {}",
                        module.line_of(d.span.start),
                        d.component,
                        d.reason
                    );
                }
            }
            if !page.unsupported.is_empty() {
                c.unsupported += 1;
                for u in &page.unsupported {
                    if std::env::var_os("SMOKE_VERBOSE").is_some() {
                        let line = module.line_of(u.span.start);
                        println!("{rel}:{line}: {}", u.reason);
                    }
                    // Group by the reason's shape, not the tag it names.
                    let key = u
                        .reason
                        .split('>')
                        .next_back()
                        .unwrap_or(&u.reason)
                        .trim()
                        .to_string();
                    *reasons.entry(key).or_default() += 1;
                }
            } else if page.unresolved > 0 || page.instances.iter().any(|i| i.partial) {
                c.partial += 1;
                if std::env::var_os("SMOKE_VERBOSE").is_some() {
                    // What the build left to the browser, by source text.
                    for span in unknown_spans(page.root) {
                        let text: String = src
                            .get(span.start as usize..span.end as usize)
                            .unwrap_or("")
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        println!(
                            "{rel}:{}: <{}> unknown: {}",
                            module.line_of(span.start),
                            module.components.get(comp.id).name,
                            text.chars().take(100).collect::<String>()
                        );
                    }
                }
            } else {
                c.full += 1;
            }
        }
    }
    println!(
        "smoke: {} files ({} parse errors), {} components: {} full, {} partial, {} unsupported; {} external component uses, {} boundaries",
        c.files,
        c.parse_errors,
        c.components,
        c.full,
        c.partial,
        c.unsupported,
        c.externals,
        c.islands
    );
    for (reason, n) in &reasons {
        println!("  unsupported x{n}: {reason}");
    }
    for (reason, n) in &declines {
        println!("  declined x{n}: {reason}");
    }
    assert_eq!(c.full + c.partial + c.unsupported, c.components);
}
