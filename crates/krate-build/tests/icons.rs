//! Icon resolution without the network: project icons, the project and
//! shared caches, one fetch per icon per build, and offline failures.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use krate_build::icons::{Fetch, Icons};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("krate-build-icons")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const HOME: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\"><path fill=\"none\" stroke=\"currentColor\" d=\"M3 9l9-7 9 7\"/></svg>";

#[derive(Debug, Default)]
struct Counting(Arc<AtomicUsize>);

impl Fetch for Counting {
    fn fetch(&self, set: &str, name: &str) -> Result<Vec<u8>, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        if (set, name) == ("lucide", "home") {
            Ok(HOME.as_bytes().to_vec())
        } else {
            Err(format!(
                "icon {set}:{name} not found in the Iconify registry"
            ))
        }
    }
}

#[test]
fn project_icons_and_the_shared_cache_need_no_network() {
    let root = scratch("offline");
    std::fs::create_dir_all(root.join("icons")).unwrap();
    std::fs::write(
        root.join("icons/star.svg"),
        "<svg viewBox=\"0 0 16 16\" fill=\"currentColor\"><path d=\"M8 0l2 6h6\"/><script>x()</script></svg>",
    )
    .unwrap();
    let shared = root.join("shared");
    std::fs::create_dir_all(shared.join("lucide")).unwrap();
    std::fs::write(shared.join("lucide/home.svg"), HOME).unwrap();
    let icons = Icons::with(&root, Some(shared), None);
    let star = icons.resolve("star").unwrap();
    assert_eq!(star.view_box, "0 0 16 16");
    assert!(!star.inner.contains("script"));
    let home = icons.resolve("lucide:home").unwrap();
    assert!(home.inner.contains("M3 9l9-7 9 7"));
    // The shared hit is copied into the project's cache.
    assert!(root.join(".krate/cache/icons/lucide/home.svg").is_file());
    let err = icons.resolve("lucide:missing").unwrap_err();
    assert!(err.contains("fetching is off"), "{err}");
    assert!(icons.resolve("../etc/passwd").is_err());
}

#[test]
fn an_icon_is_fetched_once_and_cached_in_both_caches() {
    let root = scratch("fetch");
    let shared = root.join("shared");
    let calls = Arc::new(AtomicUsize::new(0));
    let icons = Icons::with(
        &root,
        Some(shared.clone()),
        Some(Box::new(Counting(calls.clone()))),
    );
    let resolved: Vec<_> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|_| s.spawn(|| icons.resolve("lucide:home")))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(resolved.iter().all(|r| r.is_ok()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(root.join(".krate/cache/icons/lucide/home.svg").is_file());
    assert!(shared.join("lucide/home.svg").is_file());
    // The next build reads the cache.
    let next = Icons::with(&root, None, Some(Box::new(Counting(calls.clone()))));
    next.resolve("lucide:home").unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let err = next.resolve("lucide:nope").unwrap_err();
    assert!(err.contains("not found"), "{err}");
}
