//! Pages render identically on 1 and N threads: the HTML, the compiled
//! modules, the entries and the runtime usage of every browser fixture.

use std::path::Path;

use krate_ir::IrContext;
use krate_renderer::{PageSource, render_pages};

fn pages() -> Vec<PageSource> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/compiler/internal/build/testdata/reactbrowser");
    let mut out = Vec::new();
    for area in ["r18", "r19", "lib"] {
        let mut files: Vec<_> = std::fs::read_dir(root.join(area))
            .expect("fixtures")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "tsx" || x == "ts"))
            .collect();
        files.sort();
        for f in files {
            out.push(PageSource {
                path: format!("{area}/{}", f.file_name().expect("name").to_string_lossy()),
                source: std::fs::read_to_string(&f).expect("source"),
            });
        }
    }
    out
}

fn render_on(threads: usize, pages: &[PageSource]) -> Vec<krate_renderer::RenderedPage> {
    let ctx = IrContext::default();
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("pool")
        .install(|| render_pages(&ctx, pages))
}

#[test]
fn same_output_on_one_and_many_threads() {
    let pages = pages();
    assert!(pages.len() > 150, "found {} fixtures", pages.len());
    let one = render_on(1, &pages);
    assert_eq!(one.len(), pages.len());
    for (page, result) in pages.iter().zip(&one) {
        let spec = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/compiler/internal/build/testdata/reactbrowser")
            .join(&page.path)
            .with_extension("steps.json");
        if !std::fs::read_to_string(spec)
            .unwrap_or_default()
            .contains("expectBuildDiagnostic")
        {
            assert!(
                !result.module.code.is_empty()
                    && !result.module.has_errors()
                    && (page.path.starts_with("lib/")
                        || !result.diagnostics.iter().any(|d| !d.is_warning())),
                "{}: {:?}",
                page.path,
                result.diagnostics
            );
        }
    }
    for n in [2, 4, 8] {
        let many = render_on(n, &pages);
        assert_eq!(many.len(), pages.len());
        for (i, (a, b)) in one.iter().zip(&many).enumerate() {
            assert_eq!(a, b, "{} differs on {n} threads", pages[i].path);
        }
    }
}
