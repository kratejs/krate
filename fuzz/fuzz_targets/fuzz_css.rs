#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 16 * 1024 {
        return;
    }
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let _ = krate_css::minify(s);
    let _ = krate_css::check_syntax(s);
    let _ = krate_css::process_module("fuzz.module.css", s);
    let _ = krate_css::scan_tailwind_directives(s, &krate_css::TailwindOptions::default());
    let mut tw = krate_css::TailwindGenerator::new();
    let _ = tw.generate(s.split_whitespace());
    let _ = tw.expand_apply(s);
});
