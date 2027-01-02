//! Output size and form against the Go compiler: a page ships no more
//! than it needs (static inner HTML stays out of the page module, the
//! built-in tags do not pull in the whole runtime) and CSS scope parts
//! keep their labels tied to their inputs.
//!
//! The browser checks run with `KRATE_BROWSER=chromium` (under the shared
//! browser lock), like the other browser tests.

use std::path::Path;

use crate::common::*;
use krate_bundler::AppConfig;

fn which(cmd: &str) -> bool {
    std::process::Command::new(cmd)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn browser() -> Option<String> {
    std::env::var("KRATE_BROWSER")
        .ok()
        .map(|b| b.trim().to_lowercase())
        .filter(|b| !b.is_empty())
        .or_else(|| {
            (std::env::var("KRATE_REQUIRE_E2E").as_deref() == Ok("1"))
                .then(|| "chromium".to_owned())
        })
}

/// Runs scripts/smoke.mjs on the built app.
fn smoke(cfg: &AppConfig, browser: &str, pages: serde_json::Value) -> serde_json::Value {
    let dir = cfg.root.join(".smoke");
    std::fs::create_dir_all(&dir).unwrap();
    let plan = dir.join("plan.json");
    let out = dir.join("out.json");
    std::fs::write(
        &plan,
        serde_json::json!({ "root": cfg.out_dir, "browser": browser, "pages": pages }).to_string(),
    )
    .unwrap();
    let status = std::process::Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/smoke.mjs"))
        .arg(&plan)
        .arg(&out)
        .status()
        .expect("node");
    assert!(status.success(), "smoke.mjs failed");
    serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap()
}

fn assert_clean(r: &serde_json::Value) {
    for (path, v) in r.as_object().unwrap() {
        for key in ["errors", "failures", "created", "removed", "attrs"] {
            let empty = v
                .get(key)
                .and_then(|x| x.as_array())
                .is_none_or(|a| a.is_empty());
            assert!(empty, "{path}: {key}: {}", v[key]);
        }
    }
}

fn ready() -> bool {
    if browser().is_some() {
        assert!(runtime_built(), "packages/runtime is not built");
        assert!(which("node"), "Node is required for browser tests");
    }
    runtime_built()
}

/// The modules bundled into the scripts a page loads.
fn page_modules(out: &krate_bundler::AppOutput, route: &str) -> Vec<String> {
    let p = out
        .pages
        .iter()
        .find(|p| p.route == route)
        .unwrap_or_else(|| panic!("no page {route}"));
    p.scripts
        .iter()
        .filter_map(|f| out.client.file(f))
        .flat_map(|f| f.modules.iter().cloned())
        .collect()
}

/// A page's large static `dangerouslySetInnerHTML` (rendered Markdown)
/// is in its HTML only: hydration adopts it, and an element the client
/// creates later loads it from a chunk of its own.
#[test]
fn static_inner_html_stays_out_of_the_page_module() {
    if !ready() {
        return;
    }
    let root = project("parity-lazy-html");
    let body = (0..200)
        .map(|i| format!("<p class=\\\"para\\\">Paragraph {i} of the rendered document.</p>"))
        .collect::<String>();
    write(
        &root,
        "src/pages/index.tsx",
        &format!(
            r#"import {{ createSignal }} from '@krate/runtime';
export default function Page() {{
  const [show, setShow] = createSignal(true);
  return (
    <main>
      <div id="doc" dangerouslySetInnerHTML={{{{ __html: "{body}<p id=\"end\">end</p>" }}}} />
      <button id="toggle" onClick={{() => setShow(!show())}}>toggle</button>
      {{show() && <article id="again" dangerouslySetInnerHTML={{{{ __html: "{body}<p id=\"tail\">tail</p>" }}}} />}}
      <div id="small" dangerouslySetInnerHTML={{{{ __html: "<b>kept inline</b>" }}}} />
    </main>
  );
}}"#
        ),
    );
    let mut cfg = config(&root);
    cfg.minify = true;
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    assert!(html.contains("Paragraph 199 of the rendered document."));
    // The page's scripts hold neither document; a lazy chunk holds each.
    let p = out.pages.iter().find(|p| p.route == "/").unwrap();
    let loaded: String = p.scripts.iter().map(|f| read(&cfg.out_dir, f)).collect();
    assert!(
        !loaded.contains("Paragraph 199"),
        "the page module ships the HTML"
    );
    // Nor what is short and never changes.
    assert!(!loaded.contains("kept inline"), "the document has it");
    let js = all_js(&cfg.out_dir);
    assert!(js.contains("tail</p>"), "no lazy chunk");
    if let Some(b) = browser() {
        let r = smoke(
            &cfg,
            &b,
            serde_json::json!([{ "path": "/", "steps": [
                { "count": "#doc p.para", "is": 200 },
                { "count": "#again p.para", "is": 200 },
                { "click": "#toggle" },
                { "count": "#again", "is": 0 },
                { "click": "#toggle" },
                { "wait": "#again #tail" },
                { "count": "#again p.para", "is": 200 },
                { "text": "#small b", "is": "kept inline" }
            ]}]),
        );
        let v = r.as_object().unwrap().values().next().unwrap();
        for key in ["errors", "failures"] {
            assert!(
                v[key].as_array().is_none_or(|a| a.is_empty()),
                "{key}: {}",
                v[key]
            );
        }
    }
}

/// `<Link>` and `<Head>` (built-in tags used without an import) come from
/// the runtime module that defines them, not the package index, whose
/// other modules have side effects (form actions, class helpers): a page
/// with a link and a counter loads none of those.
#[test]
fn builtin_tags_do_not_bundle_the_runtime_index() {
    if !ready() {
        return;
    }
    let root = project("parity-builtins");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function Page() {
  const [n, setN] = createSignal(0);
  return (
    <main>
      <Head><title>Home</title></Head>
      <Link id="about" href={n() > 5 ? '/' : '/about'}>About</Link>
      <button id="inc" onClick={() => setN(n() + 1)}>{n()}</button>
    </main>
  );
}"#,
    );
    write(
        &root,
        "src/pages/about.tsx",
        "export default function About() { return <h1>About</h1>; }",
    );
    let mut cfg = config(&root);
    // A page without a runtime has none of these.
    cfg.direct = false;
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let modules = page_modules(&out, "/");
    for unwanted in [
        "/runtime/dist/index.js",
        "/runtime/dist/actions.js",
        "/runtime/dist/class-helpers.js",
    ] {
        assert!(
            !modules.iter().any(|m| m.ends_with(unwanted)),
            "{unwanted} is bundled: {modules:?}"
        );
    }
    assert!(
        modules
            .iter()
            .any(|m| { m.replace('\\', "/").ends_with("/runtime/dist/link.js") })
    );
    if let Some(b) = browser() {
        let r = smoke(
            &config(&root),
            &b,
            serde_json::json!([{ "path": "/", "steps": [
                { "click": "#inc" },
                { "text": "#inc", "is": "1" },
                { "eval": "document.querySelector('#about').getAttribute('href')", "is": "/about" }
            ]}]),
        );
        assert_clean(&r);
    }
}

/// CSS scope parts (web's /demos/css-signals): each label's `for` names
/// its radio, the radios of a choice share one name, and clicking a label
/// selects its option with no JavaScript.
#[test]
fn css_scope_labels_select_their_inputs() {
    if !ready() {
        return;
    }
    let root = project("parity-css-scope");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createCSSChoice, createCSSGroup } from '@krate/runtime';
export default function Page() {
  const billing = createCSSChoice('monthly', { options: ['monthly', 'yearly'], label: 'Billing period' });
  const topic = createCSSChoice('all', ['all', 'signals']);
  const faq = createCSSGroup(null);
  return (
    <div class="cz">
      <section>
        <button type="button" {...billing.trigger('monthly')}>Monthly</button>
        <button type="button" {...billing.trigger('yearly')}>Yearly</button>
      </section>
      <section>
        <button type="button" {...topic.trigger('all')}>All</button>
        <button type="button" {...topic.trigger('signals')}>Signals</button>
        <div {...topic.panel('all')}>all</div>
        <div {...topic.panel('signals')}>signals</div>
      </section>
      <section>
        <button type="button" {...faq.trigger('one')}>One?</button>
        <div {...faq.panel('one')}>one</div>
      </section>
    </div>
  );
}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    let attr = |tag: &str, name: &str| -> Vec<String> {
        html.split(&format!("<{tag} "))
            .skip(1)
            .filter_map(|t| {
                let t = &t[..t.find('>')?];
                let v = t.split(&format!("{name}=\"")).nth(1)?;
                Some(v[..v.find('"')?].to_owned())
            })
            .collect()
    };
    let ids = attr("input", "id");
    let fors = attr("label", "for");
    assert!(!fors.is_empty(), "{html}");
    for f in &fors {
        assert!(ids.contains(f), "label for={f} names no input: {ids:?}");
    }
    let names = attr("input", "name");
    let monthly = ids.iter().position(|i| i.ends_with("-r-monthly")).unwrap();
    let yearly = ids.iter().position(|i| i.ends_with("-r-yearly")).unwrap();
    assert_eq!(names[monthly], names[yearly], "{html}");
    if let Some(b) = browser() {
        let checked =
            |opt: &str| format!("document.querySelector('input[id$=\"-r-{opt}\"]').checked");
        let label = |opt: &str| format!("label[for$=\"-r-{opt}\"]");
        let r = smoke(
            &cfg,
            &b,
            serde_json::json!([{ "path": "/", "steps": [
                { "eval": checked("monthly"), "is": true },
                { "click": label("yearly") },
                { "eval": checked("yearly"), "is": true },
                { "eval": checked("monthly"), "is": false },
                { "click": label("signals") },
                { "eval": checked("signals"), "is": true },
                { "eval": "document.evaluate(\"//div[text()='signals']\", document, null, 9).singleNodeValue.checkVisibility()", "is": true },
                { "eval": "document.evaluate(\"//div[text()='all']\", document, null, 9).singleNodeValue.checkVisibility()", "is": false },
                { "click": label("one") },
                { "eval": checked("one"), "is": true }
            ]}]),
        );
        assert_clean(&r);
    }
}

/// An import whose bindings only types refer to (without `import type`)
/// is erased, as TypeScript erases it, and never resolved: here it names
/// a declaration file through tsconfig `baseUrl` (a migrated Next.js app's
/// `types` folder).
#[test]
fn imports_only_types_use_are_not_resolved() {
    if !ready() {
        return;
    }
    let root = project("parity-type-imports");
    write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["./src/*"] } } }"#,
    );
    write(
        &root,
        "types/index.d.ts",
        "export interface User { name: string }\nexport type Role = \"admin\" | \"user\";\n",
    );
    write(
        &root,
        "src/lib/greet.ts",
        "import { User } from \"types\";\nexport function greet(u: User): string { return \"Hello \" + u.name; }\n",
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { User, Role } from "types";
import { greet } from "../lib/greet";
const user: User = { name: "Ada" };
const role: Role = "admin";
export default function Page() { return <main><h1>{greet(user)}</h1><p>{role}</p></main>; }"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    assert!(html.contains("<h1>Hello Ada</h1>"), "{html}");
}

/// A layout that awaits (an async server component) renders on the
/// server: its page is server-only, and the client compiler does not get
/// the layout's `await`.
#[test]
fn async_layouts_render_on_the_server() {
    if !ready() {
        return;
    }
    let root = project("parity-async-layout");
    write(
        &root,
        "src/lib/user.ts",
        "export async function currentUser(): Promise<{ name: string } | null> { return { name: \"Ada\" }; }\n",
    );
    write(
        &root,
        "src/pages/_layout.tsx",
        r#"import { currentUser } from "../lib/user";
export default async function Layout({ children }: { children?: any }) {
  const user = await currentUser();
  return <div><header>{user ? user.name : "guest"}</header>{children}</div>;
}"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        "export default function Page() { return <main><h1>Home</h1></main>; }",
    );
    let cfg = config(&root);
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let p = out.pages.iter().find(|p| p.route == "/").unwrap();
    assert!(p.scripts.is_empty(), "nothing to hydrate: {:?}", p.scripts);
}
