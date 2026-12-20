use krate_bundler::{BundleRequest, Bundler, EntryPoint, Platform, RolldownBundler};

#[test]
fn w5c_rolldown_reuses_pooled_runtime_across_sequential_bundles() {
    let bundler = RolldownBundler::with_threads(2);
    for i in 0..3 {
        let mut req = BundleRequest::new(Platform::Browser, std::env::temp_dir());
        req.virtual_modules.insert(
            format!("krate:w5c/{i}"),
            format!("export const n = {i} + 1;\nconsole.log(n);\n"),
        );
        req.entries.push(EntryPoint {
            name: format!("w5c-{i}"),
            module: format!("krate:w5c/{i}"),
        });
        let out = bundler.bundle(&req).expect("bundle");
        assert_eq!(out.files.len(), 1);
        let code = String::from_utf8_lossy(&out.files[0].contents);
        assert!(code.contains("console.log"), "unexpected output: {code}");
    }
}

#[test]
fn w5c_rolldown_adaptive_threads_scales_with_bundle_workload() {
    assert_eq!(RolldownBundler::adaptive_threads(6, 1, 2), 1);
    assert_eq!(RolldownBundler::adaptive_threads(6, 2, 10), 2);
    assert_eq!(RolldownBundler::adaptive_threads(6, 10, 40), 3);
    assert_eq!(RolldownBundler::adaptive_threads(6, 50, 100), 4);
    assert_eq!(RolldownBundler::adaptive_threads(2, 50, 100), 2);
    assert_eq!(RolldownBundler::adaptive_threads(0, 50, 100), 1);

    // Adaptive bundler runs end-to-end on a tiny single-entry request.
    let bundler = RolldownBundler::with_adaptive_threads(4);
    let mut req = BundleRequest::new(Platform::Browser, std::env::temp_dir());
    req.virtual_modules
        .insert("krate:w5c/tiny".into(), "console.log('ok');\n".into());
    req.entries.push(EntryPoint {
        name: "tiny".into(),
        module: "krate:w5c/tiny".into(),
    });
    let out = bundler.bundle(&req).expect("adaptive bundle");
    assert_eq!(out.files.len(), 1);
}
