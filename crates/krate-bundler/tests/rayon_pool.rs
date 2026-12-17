//! Bundling never runs on the caller's rayon pool. With a one-worker
//! global pool whose only worker is waiting on a bundle, the bundle must
//! still finish: its parallel stages run on a pool of their own.
//!
//! This file is its own test binary, so configuring the global pool does
//! not affect other tests.

use std::sync::mpsc;
use std::time::Duration;

use krate_bundler::{BundleRequest, Bundler, EntryPoint, Platform, RolldownBundler};
use rayon::prelude::*;

fn request(i: usize) -> BundleRequest {
    let mut req = BundleRequest::new(Platform::Browser, std::env::temp_dir());
    req.virtual_modules.insert(
        format!("krate:entry/{i}"),
        format!("export const value = [1, 2, 3].map((x) => x * {i});\nconsole.log(value);\n"),
    );
    req.entries.push(EntryPoint {
        name: format!("e{i}"),
        module: format!("krate:entry/{i}"),
    });
    req
}

#[test]
fn bundles_finish_when_the_global_pool_is_saturated() {
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build_global()
        .expect("the global pool is configured once, here");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // The global pool's only worker runs these and blocks on each
        // bundle in turn.
        let outs: Vec<usize> = (0..3)
            .into_par_iter()
            .map(|i| {
                let out = RolldownBundler.bundle(&request(i)).expect("bundle");
                out.files.len()
            })
            .collect();
        let _ = tx.send(outs);
    });
    let outs = rx
        .recv_timeout(Duration::from_secs(120))
        .expect("bundling inside a saturated global pool did not finish");
    assert!(outs.iter().all(|&n| n > 0), "{outs:?}");
}
