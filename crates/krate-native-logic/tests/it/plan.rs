//! Which pages are compiled, and what the build writes for them.

use krate_native_logic::plan::{Runs, plan};
use krate_native_logic::project::{Runtime, write};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn site(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    for (path, text) in files {
        let path = root.join("dist").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    root
}

fn w_loads(p: &krate_native_logic::plan::Plan) -> Vec<String> {
    p.pages["index.html"].loads.clone()
}

const PLATFORM: &[&str] = &["document", "window"];

#[test]
fn pages_say_why_they_stay_on_the_engine() {
    let root = site(
        "why",
        &[
            (
                "index.html",
                r#"<script>document.title = "a"</script><script type="module" src="/a.js" data-krate-page="/p.js"></script>"#,
            ),
            ("eval.html", r#"<script src="/e.js"></script>"#),
            (
                "pay.html",
                r#"<script src="https://pay.example/v1.js"></script><script src="/p.js"></script>"#,
            ),
            (
                "count.html",
                r#"<script src="https://count.example/c.js" defer></script><script src="/a.js"></script>"#,
            ),
            ("a.js", "import { x } from './b.js'; document.title = x;"),
            ("b.js", "export const x = 'b';"),
            ("e.js", "window.x = new Function('return 1')()"),
            ("p.js", "Pay.open(document.body)"),
        ],
    );
    let p = plan(
        &root.join("dist"),
        &PLATFORM.iter().copied().collect::<BTreeSet<_>>(),
    )
    .unwrap();
    let runs = |n: &str| p.pages[n].runs.clone();
    assert_eq!(runs("index.html"), Runs::Compiled);
    assert_eq!(
        runs("eval.html"),
        Runs::Engine(vec!["e.js uses new Function".into()])
    );
    assert_eq!(
        runs("count.html"),
        Runs::Beside(vec!["https://count.example/c.js".into()])
    );
    let Runs::Engine(why) = runs("pay.html") else {
        panic!("{:?}", runs("pay.html"))
    };
    assert!(why[0].contains("`Pay`"), "{why:?}");
    // The inline script runs before the module; the module of the page is
    // imported by the start script, not run by the page.
    assert!(w_loads(&p).contains(&"p.js".to_string()));
    assert_eq!(p.pages["index.html"].order, ["index.html#0", "a.js"]);

    let out = root.join("logic");
    let w = write(&p, &out, &Runtime::Version("0.6.0")).unwrap();
    assert!(w.unsupported.is_empty(), "{:?}", w.unsupported);
    let lib = std::fs::read_to_string(out.join("krate_app_logic/lib.rs")).unwrap();
    assert!(
        lib.contains(r#"("index.html", &[&js_index_html_0"#),
        "{lib}"
    );
    assert!(lib.contains(r#"("count.html", &[&js_a::MOD])"#), "{lib}");
    assert!(
        !lib.contains("eval.html") && !lib.contains("js_e::"),
        "{lib}"
    );
    let a = std::fs::read_to_string(out.join("js_a/Cargo.toml")).unwrap();
    assert!(a.contains("js_b = { path = \"../js_b\" }"), "{a}");

    // What did not change is not written again.
    let time = |f: &str| std::fs::metadata(out.join(f)).unwrap().modified().unwrap();
    let before = time("js_b/lib.rs");
    write(&p, &out, &Runtime::Version("0.6.0")).unwrap();
    assert_eq!(time("js_b/lib.rs"), before);
}
