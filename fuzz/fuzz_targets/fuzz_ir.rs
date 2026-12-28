#![no_main]

use krate_ir::{IrContext, Module, compile_page, html};
use libfuzzer_sys::fuzz_target;
use oxc_allocator::Allocator;

fuzz_target!(|data: &[u8]| {
    if data.len() > 16 * 1024 {
        return;
    }
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let ctx = IrContext::default();
    let alloc = Allocator::default();
    if let Ok(module) = Module::parse(&alloc, "fuzz.tsx", s, &ctx.tiers)
        && let Ok(page) = compile_page(&ctx, &alloc, &module, &[])
    {
        let _ = html::render_page(&page, Default::default());
    }
});
