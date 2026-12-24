//! Which pages are compiled, and what the build writes for them.

use krate_native_logic::plan::{Budget, Keep, Runs, budget, plan, plan_lacking, script_name};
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
    // It waits for the picture, and the inline script does not.
    assert_eq!(p.pages["index.html"].blocking, 1);

    let out = root.join("logic");
    let w = write(&p, &out, &Runtime::Version("0.6.0")).unwrap();
    assert!(w.unsupported.is_empty(), "{:?}", w.unsupported);
    let lib = std::fs::read_to_string(out.join("krate_app_logic/lib.rs")).unwrap();
    assert!(
        lib.contains(r#"page: "index.html", parts: &[], scripts: &[&js_index_html_0"#),
        "{lib}"
    );
    assert!(
        lib.contains(r#"page: "count.html", parts: &[], scripts: &[&js_a::MOD], blocking: 1 }"#),
        "{lib}"
    );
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

/// Twelve pages that share a small script; one of them also loads a large one.
fn large_site(name: &str, large_on: usize) -> krate_native_logic::plan::Plan {
    let large = format!("export const t = '{}';", "x".repeat(4000));
    let lazy = "import('./globe-entry-BvEfOuZQ.js')";
    let pages: Vec<(String, String)> = (0..12)
        .map(|i| {
            let other = if i < large_on {
                r#"<script type="module" src="/why.js"></script>"#
            } else {
                ""
            };
            (
                format!("p{i}.html"),
                format!(r#"<script type="module" src="/a.js"></script>{other}"#),
            )
        })
        .collect();
    let mut files: Vec<(&str, &str)> = pages.iter().map(|(a, b)| (&**a, &**b)).collect();
    files.extend([
        ("a.js", "document.title = 'a'"),
        ("why.js", lazy),
        ("globe-entry-BvEfOuZQ.js", &*large),
    ]);
    let root = site(name, &files);
    plan(&root.join("dist"), &PLATFORM.iter().copied().collect()).unwrap()
}

fn rules(max_script: usize, overrides: &[(&str, Keep)]) -> Budget {
    Budget {
        max_script,
        overrides: overrides.iter().map(|(n, k)| (n.to_string(), *k)).collect(),
    }
}

#[test]
fn large_and_rare_scripts_stay_on_the_engine() {
    let mut p = large_site("rare", 1);
    let judged = budget(&mut p, &rules(1000, &[]));
    assert_eq!(judged.len(), 1);
    assert_eq!(
        (judged[0].pages, judged[0].of, judged[0].engine),
        (1, 12, true)
    );
    assert_eq!(
        p.pages["p0.html"].runs,
        Runs::Engine(vec!["globe-entry-BvEfOuZQ.js stays on the engine".into()])
    );
    assert_eq!(p.pages["p1.html"].runs, Runs::Compiled);
    // No crate for what no compiled page reaches.
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rare/logic");
    std::fs::create_dir_all(out.join("js_gone")).unwrap();
    let w = write(&p, &out, &Runtime::Version("0.6.0")).unwrap();
    assert_eq!(w.crates, ["js_a"]);
    assert!(!out.join("js_gone").exists());
}

#[test]
fn a_large_script_that_pages_share_is_compiled_and_said() {
    let mut p = large_site("shared", 3);
    let judged = budget(&mut p, &rules(1000, &[]));
    assert!(!judged[0].engine && judged[0].pages == 3);
    assert_eq!(p.pages["p0.html"].runs, Runs::Compiled);
}

#[test]
fn the_config_overrides_the_budget_for_each_script() {
    let mut p = large_site("asked", 1);
    let judged = budget(&mut p, &rules(1000, &[("globe-entry", Keep::Compiled)]));
    assert!(!judged[0].engine && judged[0].asked);
    assert_eq!(p.pages["p0.html"].runs, Runs::Compiled);
    let mut p = large_site("asked-small", 1);
    let judged = budget(&mut p, &rules(1_000_000, &[("a", Keep::Engine)]));
    assert_eq!(judged[0].pages, 12);
    assert!(p.pages.values().all(|p| matches!(p.runs, Runs::Engine(_))));
}

#[test]
fn names_without_the_hash() {
    assert_eq!(script_name("assets/globe-entry-BvEfOuZQ.js"), "globe-entry");
    assert_eq!(script_name("assets/data-BOR_ww-s.js"), "data");
    assert_eq!(script_name("assets/search.js"), "search");
    assert_eq!(script_name("index.html#0"), "index.html#0");
}

#[test]
fn a_member_the_compiled_dom_lacks_keeps_the_page_on_the_engine() {
    use krate_native_logic::lacks::check;
    let table = [
        ("HTMLAnchorElement", "relList"),
        ("Document", "fonts"),
        ("window", "XMLSerializer"),
        ("Element", "text"),
    ]
    .into();
    let source = "\nconst a = b.relList;\ndocument.fonts.ready;\nnew XMLSerializer();\nc.text;";
    let found = check(&[("assets/a.js", source, true)], &table);
    assert_eq!(found.stays.len(), 3, "{found:?}");
    assert!(
        found.stays[0].starts_with("assets/a.js:2:13 reads `relList`"),
        "{found:?}"
    );
    // A short word may be a property of the page's own.
    assert!(found.may[0].contains("`text`"), "{found:?}");
    // The same name as a property of the script's own object is one, and a
    // receiver that is not the document does not have its members.
    let own = "const o = { relList: 1 }; o.relList; const fonts = x => x.fonts; let XMLSerializer; XMLSerializer;";
    let found = check(&[("a.js", own, true)], &table);
    assert!(found.stays.is_empty(), "{found:?}");
}

#[test]
fn a_page_that_reads_what_compiled_pages_lack_is_not_compiled() {
    let root = site(
        "lacks",
        &[
            ("index.html", r#"<script src="/a.js"></script>"#),
            ("a.js", "for (const a of document.links) a.webkitThing.add('x');"),
        ],
    );
    let platform = PLATFORM.iter().copied().collect::<BTreeSet<_>>();
    let lacking = [("HTMLAnchorElement", "webkitThing")].into();
    let p = plan_lacking(&root.join("dist"), &platform, &lacking).unwrap();
    let Runs::Engine(why) = &p.pages["index.html"].runs else {
        panic!("{:?}", p.pages["index.html"].runs)
    };
    assert!(why[0].starts_with("a.js:1:35 reads `webkitThing`"), "{why:?}");
}

/// The runtime of Krate is in every page: a line in `lacks.txt` that says no to
/// it would take all pages of all apps to the engine. The page is one the
/// bundler wrote (`tests/fixtures/built`).
#[test]
fn a_page_with_the_runtime_of_krate_is_compiled() {
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/built");
    let p = plan(&built, &krate_native_logic::plan::platform()).unwrap();
    let page = &p.pages["index.html"];
    assert_eq!(page.runs, Runs::Compiled);
    assert_eq!(page.reaches.len(), 4, "{:?}", page.reaches);
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    // Nor does the runtime bring the part with the registry it asks for.
    let parts = |more: &'static str| {
        let sources = p.scripts.values().map(String::as_str).chain([more]);
        let parts = krate_native_logic::web::needed(sources);
        parts.iter().any(|p| p.name == "web_shadow")
    };
    assert!(!parts(""));
    assert!(parts("customElements.get('a-b')"));
    assert!(parts("n instanceof ShadowRoot"));
}

/// The same of the runtime as it is now, before any bundler.
#[test]
fn the_runtime_of_krate_reads_nothing_compiled_pages_lack() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/runtime/src");
    let mut scripts = Vec::new();
    for file in std::fs::read_dir(src).unwrap() {
        let path = file.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // The overlay with the errors of a build is never in a built page.
        let left_out = name.contains(".test.") || name == "dev-overlay.ts";
        if name.ends_with(".ts") && !left_out {
            scripts.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
    assert!(scripts.iter().any(|s| s.0 == "dom.ts"));
    let scripts: Vec<_> = scripts.iter().map(|s| (&*s.0, &*s.1, true)).collect();
    let found = krate_native_logic::lacks::check(&scripts, &krate_native_logic::lacks::table());
    assert!(found.stays.is_empty(), "{:#?}", found.stays);
}

/// A script that asks for a global first runs without it.
#[test]
fn asking_for_a_global_keeps_no_page_on_the_engine() {
    let engine = |source: &str| {
        let root = site("asks", &[("index.html", r#"<script src="/a.js"></script>"#), ("a.js", source)]);
        let platform = PLATFORM.iter().copied().collect::<BTreeSet<_>>();
        let lacking = [("window", "gadgets")].into_iter().collect();
        let p = plan_lacking(&root.join("dist"), &platform, &lacking).unwrap();
        matches!(p.pages["index.html"].runs, Runs::Engine(_))
    };
    for fine in [
        "const reg = typeof gadgets !== 'undefined' ? gadgets : null;",
        "let i = typeof gadgets<`u`?gadgets:null; i && i.get('a-b');",
        "typeof gadgets > 'u' || gadgets.get('a-b');",
        "'u' > typeof gadgets && gadgets.get('a-b');",
        "if (typeof gadgets === 'undefined') { console.log(1); } else { gadgets.get('a-b'); }",
        "if (1 && !(typeof gadgets === 'undefined')) gadgets.get('a-b');",
        "console.log(typeof gadgets);",
        "'gadgets' in window && gadgets.get('a-b');",
        "if (!('gadgets' in globalThis)) { console.log(1); } else gadgets.get('a-b');",
        "window.gadgets?.get('a-b');",
        "window.gadgets?.get('a-b').observedAttributes.map((x) => x);",
        "window['gadgets']?.get('a-b');",
        "globalThis.gadgets && globalThis.gadgets.get('a-b');",
        "self.gadgets ? gadgets.get('a-b') : 0;",
        "const c = window.gadgets || null; const d = window.gadgets ?? 1;",
        "if (window.gadgets !== undefined && 1) gadgets.get('a-b');",
        "window.gadgets == null || gadgets.get('a-b');",
        "if (typeof window.gadgets == 'object') gadgets.get('a-b');",
        "if (!window.gadgets) console.log(1);",
    ] {
        assert!(!engine(fine), "{fine}");
    }
    for not in [
        "gadgets.get('a-b');",
        "typeof gadgets === 'undefined' ? gadgets : null;",
        "typeof gadgets !== 'undefined' ? 1 : gadgets;",
        "typeof Map !== 'undefined' && gadgets.get('a-b');",
        "typeof gadgets !== 'undefined' && 1; gadgets.get('a-b');",
        "(typeof gadgets !== 'undefined' || 1) && gadgets.get('a-b');",
        "window.gadgets.get('a-b');",
        "const c = window.gadgets;",
        "'gadgets' in window || gadgets.get('a-b');",
        "document.body.gadgets?.get('a-b'); gadgets.get('a-b');",
        "globalThis.Map && gadgets.get('a-b');",
    ] {
        assert!(engine(not), "{not}");
    }
}

/// Whether a page is inside a shadow tree is what many libraries ask, and what
/// makes one is what compiled pages do not have.
#[test]
fn only_what_makes_shadow_trees_and_custom_elements_stays() {
    let plan_of = |source: &str| {
        let root = site("makes", &[("index.html", r#"<script src="/a.js"></script>"#), ("a.js", source)]);
        let platform = krate_native_logic::plan::platform();
        plan(&root.join("dist"), &platform).unwrap()
    };
    for fine in [
        "const r = document.body.getRootNode(); r instanceof ShadowRoot && r.host;",
        "for (let n = document.body; n; n = n.assignedSlot || n.parentNode) console.log(n.shadowRoot);",
        "document.querySelector('slot').assignedNodes({ flatten: true }).concat(document.querySelector('slot').assignedElements());",
        "customElements.get('a-b') || customElements.whenDefined('a-b').then(() => 1);",
        "const reg = typeof customElements<`u`?customElements:null; reg && reg.get('a-b');",
        "class Facet { static define() {} } Facet.define({}); const c = { upgrade() {} }; c.upgrade(1);",
    ] {
        let p = plan_of(fine);
        assert_eq!(p.pages["index.html"].runs, Runs::Compiled, "{fine}");
        assert!(p.warnings.is_empty(), "{fine}: {:?}", p.warnings);
    }
    for not in [
        "customElements.define('a-b', class extends HTMLElement {});",
        "window.customElements.define('a-b', class extends HTMLElement {});",
        "typeof customElements !== 'undefined' && customElements.define('a-b', class extends HTMLElement {});",
        "const r=typeof customElements<`u`?customElements:null; r&&r.define('a-b', class extends HTMLElement {});",
        "let r; r = globalThis.customElements; const s = r; s.upgrade(document.body);",
        "(window.customElements || {}).define('a-b', class extends HTMLElement {});",
        "document.querySelector('div').attachShadow({ mode: 'open' });",
    ] {
        assert!(matches!(plan_of(not).pages["index.html"].runs, Runs::Engine(_)), "{not}");
    }
}

#[test]
fn shadow_roots_and_custom_elements_stay_on_the_engine() {
    let root = site(
        "shadow",
        &[
            ("index.html", r#"<script src="/a.js"></script>"#),
            ("a.js", "\ncustomElements.define('a-b', class extends HTMLElement {});"),
            ("b.html", r#"<script src="/b.js"></script>"#),
            ("b.js", "const m = new Map(); m.get(1); location.host;\ndocument.body.attachShadow({ mode: 'open' });"),
            ("c.html", r#"<div><template shadowrootmode="open"></template></div><script src="/c.js"></script>"#),
            ("c.js", "console.log(1);"),
        ],
    );
    let platform = PLATFORM.iter().copied().collect::<BTreeSet<_>>();
    let p = plan(&root.join("dist"), &platform).unwrap();
    let why = |page: &str| match &p.pages[page].runs {
        Runs::Engine(why) => why.join("; "),
        runs => panic!("{page}: {runs:?}"),
    };
    assert!(why("index.html").contains("a.js:2:16 reads `define`"), "{}", why("index.html"));
    assert!(why("b.html").contains("b.js:2:"), "{}", why("b.html"));
    assert!(why("b.html").contains("`attachShadow`"), "{}", why("b.html"));
    assert!(why("c.html").contains("declares a shadow root"), "{}", why("c.html"));
    assert!(p.warnings.iter().all(|w| !w.contains("`get`") && !w.contains("`host`")), "{:?}", p.warnings);
}

#[test]
fn asking_for_the_global_object_or_whether_text_runs_keeps_no_page_on_the_engine() {
    let page = r#"<script src="/a.js"></script>"#;
    let other = r#"<script src="/b.js"></script>"#;
    let root = site(
        "probe",
        &[
            ("index.html", page),
            ("other.html", other),
            (
                "a.js",
                "var g = self || Function(`return this`)(); try { new Function(''); g.fast = 1 } catch {}",
            ),
            ("b.js", "try { new Function('return 1')() } catch {}"),
        ],
    );
    let platform: BTreeSet<_> = ["self"].into_iter().collect();
    let p = plan(&root.join("dist"), &platform).unwrap();
    assert_eq!(p.pages["index.html"].runs, Runs::Compiled);
    assert_eq!(
        p.pages["other.html"].runs,
        Runs::Engine(vec!["b.js uses new Function".into()])
    );
}

#[test]
fn looking_for_constructed_sheets_keeps_no_page_on_the_engine() {
    let root = site(
        "sheets",
        &[
            ("index.html", r#"<script src="/a.js"></script>"#),
            ("a.js", "const s = window.CSSStyleSheet ? 1 : 2;"),
            ("b.html", r#"<script src="/b.js"></script>"#),
            ("b.js", "const s = new CSSStyleSheet(); document.adoptedStyleSheets = [s];"),
        ],
    );
    let platform = PLATFORM.iter().copied().collect::<BTreeSet<_>>();
    let p = plan(&root.join("dist"), &platform).unwrap();
    assert_eq!(p.pages["index.html"].runs, Runs::Compiled);
    assert!(matches!(p.pages["b.html"].runs, Runs::Engine(_)));
}
