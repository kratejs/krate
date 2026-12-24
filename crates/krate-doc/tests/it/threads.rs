//! Documents of several threads share the threads that style and shape for them.

use crate::work::load;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};

/// A document that waits for its texts does no work for the styles of another one:
/// what the styles keep per thread would still be taken when its own turn comes.
/// In a process of its own, because the thread that asks for the pool first matters.
#[test]
fn a_document_waits_only_for_itself() {
    if std::env::var_os("KRATE_TEST_OWN_PROCESS").is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "threads::a_document_waits_only_for_itself"])
            .env("KRATE_TEST_OWN_PROCESS", "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let page = |n: usize| {
        let items: String = (0..n).map(|i| format!("<p>some more text {i}</p>")).collect();
        let style = ".on p { color: red } .on.wide p { letter-spacing: 1px }";
        load(&format!(
            "<!doctype html><style>{style}</style><main>{items}</main>"
        ))
    };
    let (start, done) = (Barrier::new(2), AtomicBool::new(false));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            // Enough texts for the pool, and too few elements for it: this one never
            // waits for its turn to style.
            let mut doc = page(40);
            let main = doc.select("main").unwrap();
            start.wait();
            // Told to stop also when this one panics.
            struct Stop<'a>(&'a AtomicBool);
            impl Drop for Stop<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _stop = Stop(&done);
            for i in 0..400 {
                let class = ["on wide", "on"][i % 2];
                doc.set_attribute(main, "class", class);
                doc.resolve();
            }
        });
        scope.spawn(|| {
            start.wait();
            let mut doc = page(1000);
            let main = doc.select("main").unwrap();
            for i in 0.. {
                if done.load(Ordering::Relaxed) {
                    break;
                }
                doc.set_attribute(main, "class", ["on", ""][i % 2]);
                doc.resolve();
            }
        });
    });
}
