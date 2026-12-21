#![no_main]

use krate_markdown::{Config, NoHost, compile, page_module, render};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 16 * 1024 {
        return;
    }
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let cfg = Config::default();
    let _ = render(s, &cfg, &NoHost);
    let doc = compile(s, &cfg, &NoHost, true);
    let _ = doc.html(&cfg, &NoHost);
    let _ = page_module(&doc, &cfg, &NoHost);
});
