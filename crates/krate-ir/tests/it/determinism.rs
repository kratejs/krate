//! Compiling pages in parallel gives the same IR and HTML as compiling
//! them on one thread: each page has its own allocator and evaluator, the
//! shared context is read-only, and slot ids follow document order.

use crate::common;

use krate_ir::html::{RenderOptions, render_page};
use krate_ir::{IrContext, Module, compile_page};
use oxc_allocator::Allocator;
use rayon::prelude::*;

/// Every reactdiff fixture and IR case, compiled to (snapshot, html).
fn compile_all(ctx: &IrContext, pool: &rayon::ThreadPool) -> Vec<(String, String)> {
    let fixtures = common::fixture_names();
    pool.install(|| {
        let mut out: Vec<(String, String)> = fixtures
            .par_iter()
            .map(|name| {
                let src = common::fixture_source(name);
                let alloc = Allocator::default();
                let module =
                    Module::parse(&alloc, &format!("{name}.tsx"), &src, &ctx.tiers).expect("parse");
                let page = compile_page(ctx, &alloc, &module, &[]).expect("compile");
                (
                    krate_ir::snapshot::snapshot(&page, Some(&src)),
                    render_page(&page, RenderOptions { markers: true }),
                )
            })
            .collect();
        out.par_extend(
            common::IR_CASES
                .par_iter()
                .map(|(_, files)| common::compile_case(ctx, files)),
        );
        out
    })
}

#[test]
fn parallel_compilation_is_deterministic() {
    let ctx = common::context();
    let pool = |n| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .expect("thread pool")
    };
    let single = compile_all(&ctx, &pool(1));
    assert_eq!(
        single.len(),
        common::fixture_names().len() + common::IR_CASES.len()
    );
    for threads in [2, 4, 8] {
        let many = compile_all(&ctx, &pool(threads));
        for (i, (a, b)) in single.iter().zip(&many).enumerate() {
            assert_eq!(a, b, "output {i} differs with {threads} threads");
        }
        assert_eq!(single.len(), many.len());
    }
}
