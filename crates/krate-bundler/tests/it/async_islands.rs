//! Islands of async pages (server components): Krate, Preact and real
//! React islands inside an async page and its layout get their props from
//! the page's awaited data, are server-rendered at build time where their
//! tier allows, and hydrate in the browser (`KRATE_BROWSER=chromium`).

use std::path::{Path, PathBuf};

use crate::common::*;
use krate_bundler::{AppConfig, Tier};

fn oracle(name: &str) -> PathBuf {
    krate_diag::paths::canonicalize(repo()
        .join("packages/react-oracle/node_modules")
        .join(name))
        .unwrap_or_else(|e| panic!("{name} is not installed (pnpm install): {e}"))
}

fn node() -> bool {
    std::process::Command::new("node")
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

/// Whether the build can run: the runtime is built and Node is installed
/// (required under a browser or mandatory E2E run).
fn ready() -> bool {
    let required = browser().is_some();
    let (runtime, node) = (runtime_built(), node());
    if required {
        assert!(runtime && node, "the runtime and Node are required");
    }
    runtime && node
}

/// The project: a package of Preact-tier components (built against
/// React), a package that runs on real React (`react.islands`), Krate
/// components and an async page with a layout.
fn site(name: &str) -> (tempfile::TempDir, AppConfig) {
    let dir = browser_project(name);
    let root = dir.path().to_path_buf();
    link_package(
        &root,
        "preact",
        &krate_diag::paths::canonicalize(repo()
            .join("examples/node_modules/preact"))
            .unwrap(),
    );
    for n in ["react", "react-dom"] {
        link_package(&root, n, &oracle(n));
    }
    write(
        &root,
        "node_modules/ui-lib/package.json",
        r#"{"name":"ui-lib","version":"1.0.0","main":"index.js"}"#,
    );
    write(
        &root,
        "node_modules/ui-lib/index.js",
        r#"import { jsx } from 'react/jsx-runtime';
import { useState } from 'react';
export function Badge({ id, label }) { return jsx('span', { id, className: 'badge', children: label }); }
export function Stepper({ id, start }) {
  const [n, set] = useState(start);
  return jsx('button', { id, onClick: () => set(n + 1), children: 'step ' + n });
}
"#,
    );
    write(
        &root,
        "node_modules/react-widget/package.json",
        r#"{"name":"react-widget","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}"#,
    );
    write(
        &root,
        "node_modules/react-widget/index.js",
        r#"import { createElement, useState } from 'react';
export function Clicker({ label, start, tags }) {
  const [n, set] = useState(start);
  return createElement('button', { id: 'react', onClick: () => set(n + 1) }, label + ' ' + n + ' ' + tags.join('+'));
}
"#,
    );
    write(
        &root,
        "src/components/Counter.tsx",
        r#"import { createSignal } from '@krate/runtime';
import { Count } from './Count';
export function Counter({ start, label, meta, children }: { start: number; label: string; meta: Record<string, unknown>; children?: unknown }) {
  const [n, setN] = createSignal(start);
  return (
    <div class="counter">
      <button id="inc" onClick={() => setN(n() + 1)}>{label} {n()}</button>
      <p id="keys">{Object.keys(meta).join(',')}</p>
      <Count value={n()} />
      {children}
    </div>
  );
}
"#,
    );
    write(
        &root,
        "src/components/Count.tsx",
        "export function Count({ value }: { value: number }) { return <output id=\"count\">n={value}</output>; }\n",
    );
    write(
        &root,
        "src/components/Toggle.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function Toggle({ name }: { name: string }) {
  const [on, setOn] = createSignal(false);
  return <button id={name} onClick={() => setOn(!on())}>{name} {on() ? 'on' : 'off'}</button>;
}
"#,
    );
    write(
        &root,
        "src/components/Note.tsx",
        "export function Note({ text }: { text: string }) { return <aside id=\"note\">{text}</aside>; }\n",
    );
    write(
        &root,
        "src/pages/_layout.tsx",
        r#"import { Badge } from 'ui-lib';
import Toggle from '../components/Toggle';
export default function Layout({ children }) {
  return <div class="shell"><Badge id="layout-badge" label="layout" /><Toggle name="layout-toggle" />{children}</div>;
}
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Badge, Stepper } from 'ui-lib';
import { Clicker } from 'react-widget';
import { Counter } from '../components/Counter';
import Toggle from '../components/Toggle';
import { Note } from '../components/Note';

async function load() {
  await new Promise((r) => setTimeout(r, 5));
  if (Math.random() < 0) throw new Error('server-only-marker');
  return {
    title: 'Hi </script><!-- & \u2028 end',
    n: 3,
    tags: ['a', 'b'],
    meta: JSON.parse('{"__proto__": {"polluted": true}, "ok": 1}'),
  };
}

export default async function Page() {
  const d = await load();
  return (
    <main>
      <h1 id="title">{d.title}</h1>
      <Note text={d.title} />
      <Counter start={d.n} label={d.title} meta={d.meta}>
        <Badge id="nested" label={'child ' + d.tags[1]} />
      </Counter>
      <Badge id="badge" label={d.title} />
      <Stepper id="stepper" start={d.n} />
      <Clicker client:fallback="loading" label={d.title} start={d.n} tags={d.tags} />
      <div id="idle"><Badge client:idle id="idle-badge" label={'idle ' + d.n} /></div>
      <div style={{ height: '3000px' }} />
      <div id="far"><Toggle client:visible name={'far-' + d.tags[0]} /></div>
    </main>
  );
}
"#,
    );
    let mut cfg = config(&root);
    cfg.react_islands = vec!["react-widget".into()];
    (dir, cfg)
}

const TITLE: &str = "Hi </script><!-- & \u{2028} end";

/// The props of a page's island hosts (`data-krate-cap`), parsed.
fn caps(html: &str) -> Vec<serde_json::Value> {
    let open = "data-krate-cap=\"";
    html.match_indices(open)
        .map(|(i, _)| {
            let s = &html[i + open.len()..];
            let text = &s[..s.find('"').expect("closed")];
            let json = text.replace("&quot;", "\"");
            assert!(
                !json.contains(['<', '>', '&', '\'', '\u{2028}', '\u{2029}']),
                "unescaped props: {text}"
            );
            serde_json::from_str(&json).expect("JSON")
        })
        .collect()
}

#[test]
fn async_page_islands_get_awaited_props_and_server_markup() {
    if !ready() {
        eprintln!("skipped: the runtime is not built or Node is missing");
        return;
    }
    let (_root, cfg) = site("async-islands");
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(
        !out.diagnostics.iter().any(|d| !d.is_warning()),
        "{:#?}",
        out.diagnostics
    );
    let page = out.pages.iter().find(|p| p.route == "/").unwrap();
    assert!(!page.scripts.is_empty(), "the page loads its island entry");
    assert!(page.islands.contains_key(&Tier::Preact) && page.islands.contains_key(&Tier::React));
    let html = read(&cfg.out_dir, "index.html");
    let body = root_html(&html);

    // No script or element can end early: the props escape "<".
    assert!(!body.contains("<script"), "{body}");
    let caps = caps(body);
    let tiers: Vec<&str> = caps.iter().map(|c| c["t"].as_str().unwrap()).collect();
    // The layout's two islands, then the page's, in document order. The
    // Preact island in the counter's children is server code's: a host of
    // its own in the counter's slot.
    assert_eq!(
        tiers,
        [
            "preact", "krate", "krate", "preact", "preact", "preact", "react", "preact", "krate"
        ],
        "{body}"
    );
    // Props are the awaited data, prototype keys included as data.
    let counter = &caps[2]["c"]["__props"];
    assert_eq!(counter["label"], TITLE);
    assert_eq!(counter["start"], 3);
    assert_eq!(
        serde_json::to_string(&counter["meta"]).unwrap(),
        r#"{"__proto__":{"polluted":true},"ok":1}"#
    );
    assert_eq!(
        caps[6]["c"]["__props"]["tags"],
        serde_json::json!(["a", "b"])
    );
    assert_eq!(caps[3]["c"]["__props"]["label"], "child b");
    assert!(
        body.contains("<krate-children style=\"display:contents\"><krate-island data-island=\""),
        "{body}"
    );
    assert_eq!(caps[7]["s"], "idle");
    assert_eq!(caps[8]["s"], "visible");
    assert_eq!(caps[8]["c"]["__props"]["name"], "far-a");

    // Server markup: the server component's own HTML, the Krate island
    // rendered with its props (and the Preact island inside it), the
    // Preact islands, the React island's fallback.
    assert!(
        body.contains("<h1 id=\"title\">Hi &lt;/script&gt;&lt;!-- &amp; \u{2028} end</h1>"),
        "{body}"
    );
    assert!(
        body.contains("<aside id=\"note\">Hi &lt;/script&gt;"),
        "{body}"
    );
    assert!(
        body.contains("<button id=\"inc\">Hi &lt;/script&gt;&lt;!-- &amp; \u{2028} end 3</button>"),
        "{body}"
    );
    assert!(body.contains("<p id=\"keys\">__proto__,ok</p>"), "{body}");
    assert!(body.contains("<output id=\"count\">n=3</output>"), "{body}");
    assert!(
        body.contains("<span id=\"nested\" class=\"badge\">child b</span>"),
        "{body}"
    );
    assert!(
        body.contains("<span id=\"badge\" class=\"badge\">Hi &lt;/script"),
        "{body}"
    );
    assert!(
        body.contains("<button id=\"stepper\">step 3</button>"),
        "{body}"
    );
    assert!(
        body.contains("<span id=\"layout-badge\" class=\"badge\">layout</span>"),
        "{body}"
    );
    assert!(
        body.contains("<button id=\"layout-toggle\">layout-toggle off</button>"),
        "{body}"
    );
    // The React island is server-rendered too (react-dom/server).
    assert!(
        body.contains("<button id=\"react\">Hi &lt;/script&gt;"),
        "{body}"
    );
    assert!(
        body.contains(" end 3 a+b</button></krate-island>"),
        "{body}"
    );
    assert!(!body.contains(">loading</krate-island>"), "{body}");
    assert!(
        body.contains("<button id=\"far-a\">far-a off</button>"),
        "{body}"
    );
    // The server component ships no code: Note is not in the client bundle.
    let js = all_js(&cfg.out_dir.join("assets"));
    assert!(
        !js.contains("server-only-marker") && !js.contains("aside"),
        "server code shipped"
    );

    // The request-time server bundle writes the same hosts.
    let bundle = out
        .server_bundles
        .iter()
        .find(|b| b.route == "/")
        .expect("server bundle");
    let script = format!(
        "const m = await import({:?}); process.stdout.write(await m.render({{}}));",
        krate_diag::paths::file_url(cfg.out_dir.join(&bundle.file))
    );
    let run = std::process::Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(&script)
        .current_dir(&cfg.root)
        .output()
        .expect("node");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let live = String::from_utf8_lossy(&run.stdout);
    assert_eq!(self::caps(&live).len(), 9, "{live}");
    assert!(!live.contains("Hi </script>"), "{live}");
    // Rendered per request, the islands come with their
    // server markup (the bundle carries them and their renderers), so the
    // browser hydrates them as on a prerendered page.
    for want in [
        "<span id=\"badge\" class=\"badge\">Hi &lt;/script",
        "<button id=\"stepper\">step 3</button>",
        "<span id=\"layout-badge\" class=\"badge\">layout</span>",
        " end 3 a+b</button></krate-island>",
    ] {
        assert!(live.contains(want), "{want}: {live}");
    }
    // Krate islands are rendered per request too (the server runtime,
    // their server children in their slot), so every host has markup.
    assert_eq!(live.matches(" data-ssr=\"\"").count(), 9, "{live}");
    assert!(live.contains("<output id=\"count\">n=3</output><krate-children style=\"display:contents\"><krate-island"), "{live}");
    // The React island names the identifierPrefix it rendered with.
    assert!(live.contains("data-id-prefix=\""), "{live}");
    // Krate code reached by the server render stays the server renderer's:
    // the page's own React shim, not Preact or React.
    let code = std::fs::read_to_string(cfg.out_dir.join(&bundle.file)).unwrap();
    assert!(code.contains("preact"), "the Preact islands are bundled");
}

#[test]
fn a_function_prop_from_a_server_component_fails_the_page() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = site("async-islands-function");
    let root = &cfg.root;
    write(
        root,
        "src/pages/index.tsx",
        r#"import { Badge } from 'ui-lib';
export default async function Page() {
  const label = await Promise.resolve('x');
  return <main><Badge label={label} onClick={() => {}} /></main>;
}
"#,
    );
    let errs = match build(&cfg) {
        Ok(out) => out.diagnostics,
        Err(e) => e,
    };
    assert!(
        errs.iter()
            .any(|d| d.code.as_str() == "KR8018" && d.message.contains("onClick")),
        "{errs:#?}"
    );
}

/// An installed package is a copy below node_modules, not a link to a folder
/// outside it as in this workspace: its files import each other all the same.
#[test]
fn components_of_an_installed_package_import_each_other() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = site("async-islands-installed");
    let root = &cfg.root;
    write(
        root,
        "node_modules/@krate/kit/package.json",
        r#"{"name":"@krate/kit","version":"1.0.0","type":"module","exports":{".":"./src/index.ts"}}"#,
    );
    write(
        root,
        "node_modules/@krate/kit/src/index.ts",
        "export * from './button/button';\nexport * from './form/form';\n",
    );
    write(
        root,
        "node_modules/@krate/kit/src/button/button.tsx",
        "export function Button(props: any) { const { onClick, children, ...rest } = props; return <button {...rest} onClick={(e: any) => onClick && onClick(e)}>{children}</button>; }\n",
    );
    write(
        root,
        "node_modules/@krate/kit/src/form/form.tsx",
        "import { Button } from '../button/button';\nexport function Submit(props: any) { return <Button {...props} type=\"submit\" />; }\n",
    );
    write(
        root,
        "src/pages/index.tsx",
        "import { Submit } from '@krate/kit';\nexport default async function Page() {\n  const label = await Promise.resolve('Save it');\n  return <main><Submit title={label}>go</Submit></main>;\n}\n",
    );
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
}

#[test]
fn async_island_builds_are_deterministic() {
    if !ready() {
        return;
    }
    let (_root, cfg) = site("async-islands-det");
    let mut seen: Option<Vec<(String, Vec<u8>)>> = None;
    for _ in 0..2 {
        build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
        let mut files = Vec::new();
        collect(&cfg.out_dir, &cfg.out_dir, &mut files);
        files.sort();
        if let Some(prev) = &seen {
            assert_eq!(prev.len(), files.len());
            for (a, b) in prev.iter().zip(&files) {
                assert_eq!(a.0, b.0);
                assert!(a.1 == b.1, "{} differs", a.0);
            }
        }
        seen = Some(files);
    }
}

fn collect(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(base, &p, out);
        } else {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
            // The publication record is per build.
            if rel != ".krate/publish.json" {
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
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

#[test]
fn async_page_islands_hydrate_in_the_browser() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (_root, cfg) = site("async-islands-browser");
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    // Every element the server wrote is kept (`__kServer`) through
    // hydration and the interactions.
    let kept = "['#title','#note','#inc','#keys','#count','#nested','#badge','#stepper','#layout-badge','#layout-toggle','#idle-badge','#far-a'].filter(s => !(document.querySelector(s) && document.querySelector(s).__kServer === 1))";
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "holdIdle": true, "steps": [
            { "wait": "#react" },
            { "eval": kept, "is": [] },
            { "text": "#title", "is": TITLE },
            // The Krate island: its awaited props, its signal reaching its
            // children, the Preact island in its children.
            { "text": "#inc", "is": format!("{TITLE} 3") },
            { "text": "#keys", "is": "__proto__,ok" },
            { "eval": "({}).polluted === undefined", "is": true },
            { "click": "#inc" },
            { "text": "#inc", "is": format!("{TITLE} 4") },
            { "text": "#count", "is": "n=4" },
            { "text": "#nested", "is": "child b" },
            // Preact islands hydrated with their props.
            { "text": "#badge", "is": TITLE },
            { "click": "#stepper" },
            { "text": "#stepper", "is": "step 4" },
            // The real React island, rendered by createRoot.
            { "text": "#react", "is": format!("{TITLE} 3 a+b") },
            { "click": "#react" },
            { "text": "#react", "is": format!("{TITLE} 4 a+b") },
            // The layout's islands.
            { "click": "#layout-toggle" },
            { "text": "#layout-toggle", "is": "layout-toggle on" },
            { "text": "#layout-badge", "is": "layout" },
            // client:idle waits for idle time, client:visible for the host
            // to be seen.
            { "eval": "!!document.querySelector('#idle krate-island').__krateHandle", "is": false },
            { "eval": "window.releaseIdle()", "is": true },
            { "until": "!!document.querySelector('#idle krate-island').__krateHandle" },
            { "eval": "!!document.querySelector('#far krate-island').__krateHandle", "is": false },
            { "eval": "document.querySelector('#far').scrollIntoView(), true", "is": true },
            { "until": "!!document.querySelector('#far krate-island').__krateHandle" },
            { "click": "#far-a" },
            { "text": "#far-a", "is": "far-a on" },
            { "eval": kept, "is": [] },
            { "count": "[data-krate-island-error]", "is": 0 }
        ]}]),
    );
    assert_clean(&r);
}

/// Go accepts an async server component, and one declared in the page
/// module, in a Krate island's children: they render on the server, in
/// the island's slot, with the islands in them as hosts of their own.
#[test]
fn server_children_of_a_krate_island_render_on_the_server() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = site("async-islands-slot");
    let root = &cfg.root;
    std::fs::remove_file(root.join("src/pages/_layout.tsx")).unwrap();
    write(
        root,
        "src/components/Frame.tsx",
        r#"import { createSignal } from '@krate/runtime';
export function Frame({ children }: { children?: unknown }) {
  const [open, setOpen] = createSignal(true);
  return <section><button id="frame" onClick={() => setOpen(!open())}>frame</button>{open() ? <div id="body">{children}</div> : null}</section>;
}
"#,
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"import { Frame } from '../components/Frame';
import { Badge } from 'ui-lib';
async function Late({ n }: { n: number }) {
  const v = await Promise.resolve(n * 2);
  return <p id="late">late {v}</p>;
}
function Local() { return <em id="local">local</em>; }
export default async function Page() {
  const n = await Promise.resolve(21);
  return <main><Frame><Late n={n} /><Local /><Badge id="in-slot" label={'n' + n} /></Frame></main>;
}
"#,
    );
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(
        !out.diagnostics.iter().any(|d| !d.is_warning()),
        "{:#?}",
        out.diagnostics
    );
    let html = read(&cfg.out_dir, "index.html");
    let body = root_html(&html);
    assert!(
        body.contains("<div id=\"body\"><krate-children style=\"display:contents\"><p id=\"late\">late 42</p><em id=\"local\">local</em><krate-island data-island=\""),
        "{body}"
    );
    assert!(
        body.contains("<span id=\"in-slot\" class=\"badge\">n21</span>"),
        "{body}"
    );
    let tiers: Vec<String> = caps(body)
        .iter()
        .map(|c| c["t"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(tiers, ["krate", "preact"], "{body}");
}

/// A client component that only a server component with package imports
/// renders (icons keep it off the page's Krate module graph) is an island of
/// every page that renders it, also of one that never imports it itself:
/// the page's client entry has it, or its host would mount nothing.
#[test]
fn a_client_component_behind_a_server_component_with_icons_is_an_island() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = icons_site("async-islands-behind-icons");
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(
        !out.diagnostics.iter().any(|d| !d.is_warning()),
        "{:#?}",
        out.diagnostics
    );
    for (file, n) in [
        ("index.html", 1),
        ("direct/index.html", 2),
        ("again/index.html", 2),
    ] {
        let html = read(&cfg.out_dir, file);
        let body = root_html(&html);
        let found = caps(body).iter().filter(|c| c["t"] == "krate").count();
        assert_eq!(found, n, "{file}: {body}");
    }
}

/// The islands of the pages above mount in the browser.
#[test]
fn islands_behind_a_server_component_with_icons_hydrate_in_the_browser() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (_dir, cfg) = icons_site("async-islands-behind-icons-browser");
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([
            { "path": "/", "steps": [{ "until": "document.querySelector('#when').textContent === 'local 1'" }] },
            { "path": "/again/", "steps": [{ "until": "[...document.querySelectorAll('#when')].map(e => e.textContent).join() === 'local 1,local 3'" }] },
            { "path": "/direct/", "steps": [{ "until": "document.querySelector('#when').textContent === 'local 1'" }] }
        ]),
    );
    for (path, v) in r.as_object().unwrap() {
        for key in ["errors", "failures"] {
            assert!(
                v.get(key)
                    .and_then(|x| x.as_array())
                    .is_none_or(|a| a.is_empty()),
                "{path}: {key}: {}",
                v[key]
            );
        }
    }
}

/// Pages that render a client component through a server component whose
/// module imports icons.
fn icons_site(name: &str) -> (tempfile::TempDir, AppConfig) {
    let (dir, cfg) = site(name);
    let root = &cfg.root;
    std::fs::remove_file(root.join("src/pages/_layout.tsx")).unwrap();
    write(
        root,
        "node_modules/lucide-react/package.json",
        r#"{"name":"lucide-react","version":"1.0.0","main":"index.js"}"#,
    );
    write(
        root,
        "node_modules/lucide-react/index.js",
        r#"import { jsx } from 'react/jsx-runtime';
export function Dot(p) { return jsx('svg', { ...p }); }
"#,
    );
    write(
        root,
        "src/components/when.tsx",
        r#"'use client';
import { useEffect, useState } from 'react';
export function When({ at }: { at: string }) {
  const [on, setOn] = useState(false);
  useEffect(() => setOn(true), []);
  return <time id="when">{on ? 'local ' : 'utc '}{at}</time>;
}
"#,
    );
    write(
        root,
        "src/components/list.tsx",
        r#"import { Dot } from 'lucide-react';
import { When } from './when';
export { When } from './when';
export function List({ at }: { at: string }) { return <ul><li><Dot /><When at={at} /></li></ul>; }
"#,
    );
    // The last page gets it through the server component's module, which
    // its island must not import.
    for (page, extra, used) in [
        ("index", "", ""),
        (
            "direct",
            "import { When } from '../components/when';\n",
            "<When at=\"2\" />",
        ),
        (
            "again",
            "import { When as Clock } from '../components/list';\n",
            "<Clock at=\"3\" />",
        ),
    ] {
        write(
            root,
            &format!("src/pages/{page}.tsx"),
            &format!(
                "import {{ List }} from '../components/list';\n{extra}export default async function Page() {{\n  const at = await Promise.resolve('1');\n  return <main><List at={{at}} />{used}</main>;\n}}\n"
            ),
        );
    }
    (dir, cfg)
}

/// Go's prerender: an async page that reads a request-time API (cookies,
/// headers, searchParams) while it renders at build time renders per
/// request instead of failing the build. A Krate client component that
/// provides a React context in its server children builds (its context
/// has no server form: it renders in the browser), and an async component
/// of a module the browser also loads compiles.
#[test]
fn an_async_page_that_reads_cookies_renders_per_request() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = site("async-islands-dynamic");
    let root = &cfg.root;
    std::fs::remove_file(root.join("src/pages/_layout.tsx")).unwrap();
    write(
        root,
        "src/components/ws.tsx",
        r#""use client";
import { createContext, useContext } from "react";
export const Ws = createContext("none");
export function WsProvider({ value, children }: { value: string; children: any }) { return <Ws.Provider value={value}>{children}</Ws.Provider>; }
export function WsName() { const ws = useContext(Ws); return <b id="ws">{ws}</b>; }
"#,
    );
    write(
        root,
        "src/components/frame.tsx",
        r#"import { WsProvider } from "./ws";
export async function Frame({ v, children }: { v: string; children: any }) {
  await Promise.resolve();
  return <WsProvider value={"ws@" + v}>{children}</WsProvider>;
}
"#,
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"import { cookies } from "@krate/runtime/server";
import { Frame } from "../components/frame";
import { WsName } from "../components/ws";
export default async function Page() {
  const v = (await cookies()).get("v")?.value ?? "0";
  return <main><Frame v={v}><p id="v">v {v}</p><WsName /></Frame></main>;
}
"#,
    );
    write(
        root,
        "src/pages/search.tsx",
        r#"export default async function Search({ searchParams }: any) {
  const { q } = await searchParams;
  return <main><p id="q">{q ?? ""}</p></main>;
}
"#,
    );
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(
        !out.diagnostics.iter().any(|d| !d.is_warning()),
        "{:#?}",
        out.diagnostics
    );
    for route in ["/", "/search/"] {
        assert!(
            out.server_bundles.iter().any(|b| b.route == route),
            "{route} renders per request: {:?}",
            out.server_bundles
                .iter()
                .map(|b| &b.route)
                .collect::<Vec<_>>()
        );
    }
}
