#![no_main]

use krate_ir::IrContext;
use krate_renderer::{PageSource, render_page};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 16 * 1024 {
        return;
    }
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let ctx = IrContext::default();
    let _ = render_page(
        &ctx,
        &PageSource {
            path: "fuzz.tsx".to_owned(),
            source: s.to_owned(),
        },
    );
});
