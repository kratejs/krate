//! Islands of async pages (server components): Krate, Preact and real
//! React islands inside an async page and its layout get their props from
//! the page's awaited data, are server-rendered at build time where their
//! tier allows, and hydrate in the browser (`KRATE_BROWSER=chromium`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::common::*;
use krate_bundler::{AppConfig, Tier};

fn oracle(name: &str) -> PathBuf {
    krate_diag::paths::canonicalize(repo().join("packages/react-oracle/node_modules").join(name))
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
        &krate_diag::paths::canonicalize(repo().join("examples/node_modules/preact")).unwrap(),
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
            // A click before its island is mounted is lost.
            { "until": "['#inc','#stepper','#react','#layout-toggle'].every((s) => document.querySelector(s).closest('krate-island').__krateHandle)" },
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

/// A page and a layout that render client components of an installed Krate
/// package (a copy below node_modules) and of the project without a "use
/// client" wrapper: a barrel of star exports, a renamed export, parts of
/// compound components, a namespace import, an import exported again.
fn direct_site(name: &str) -> (tempfile::TempDir, AppConfig) {
    let (dir, cfg) = site(name);
    let root = &cfg.root;
    link_package(
        root,
        "@krate/components",
        &repo().join("packages/components"),
    );
    link_package(
        root,
        "@krate/primitives",
        &repo().join("packages/primitives"),
    );
    // Node loads it for the compiled package below.
    link_package(root, "@krate/runtime", &repo().join("packages/runtime"));
    let button = |name: &str, extra: &str| {
        format!(
            r#"import {{ createSignal, onMount }} from '@krate/runtime';
import {{ useId }} from 'react';
export function {name}(props: any) {{
  const [n, setN] = createSignal(0);
  const [up, setUp] = createSignal(false);
  const key = useId();
  onMount(() => setUp(true));
  return <span data-key={{key}}><button id={{props.id}} onClick={{() => setN(n() + 1)}}>{{props.label}} {{n()}} {{up() ? 'up' : 'down'}}</button>{{props.children}}</span>;
}}
{extra}"#
        )
    };
    for (file, text) in [
        (
            "package.json",
            r#"{"name":"@krate/kit","version":"1.0.0","type":"module","exports":{".":"./src/index.ts"}}"#.to_owned(),
        ),
        (
            "src/index.ts",
            "export * from './theme/theme';\nexport * from './panel/panel';\nexport { Knob as Dial } from './knob';\nexport * as extra from './knob';\n".to_owned(),
        ),
        ("src/theme/theme.tsx", button("Theme", "")),
        ("src/panel/panel-trigger.tsx", button("PanelTrigger", "")),
        (
            "src/panel/panel.tsx",
            r#"import { PanelTrigger } from './panel-trigger';
export { PanelTrigger } from './panel-trigger';
export function Panel(props: any) { return <section class="panel">{props.children}</section>; }
export function PanelTitle(props: any) { return <h2 class="title">{props.children}</h2>; }
export interface Panel { Title: typeof PanelTitle; Trigger: typeof PanelTrigger; }
Panel.Title = PanelTitle;
Panel.Trigger = PanelTrigger;
"#.to_owned(),
        ),
        ("src/knob.tsx", button("Knob", "")),
    ] {
        write(root, &format!("node_modules/@krate/kit/{file}"), &text);
    }
    // Compiled components for the Krate runtime, as a third party ships them.
    write(
        root,
        "node_modules/acme-dials/package.json",
        r#"{"name":"acme-dials","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"@krate/runtime":"*"}}"#,
    );
    write(
        root,
        "node_modules/acme-dials/index.js",
        r#"import { createSignal, h, onMount } from '@krate/runtime';
export function Acme(props) {
  const [n, setN] = createSignal(0);
  const [up, setUp] = createSignal(false);
  onMount(() => setUp(true));
  return h('button', { id: props.id, onClick: () => setN(n() + 1) }, () => `${props.label} ${n()} ${up() ? 'up' : 'down'}`);
}
"#,
    );
    write(root, "src/ui/later.tsx", &button("Later", ""));
    write(
        root,
        "src/ui/klass.tsx",
        r#"import { Component } from 'react';
export class Klass extends Component<any, any> {
  state = { n: 0, up: false };
  componentDidMount() { this.setState({ up: true }); }
  render() { return <button id={this.props.id} onClick={() => this.setState({ n: this.state.n + 1 })}>{this.props.label} {this.state.n} {this.state.up ? 'up' : 'down'}</button>; }
}
"#,
    );
    write(root, "src/ui/switch.tsx", &button("Switch", ""));
    write(
        root,
        "src/ui/index.ts",
        r#"import { Switch } from './switch';
function Root(props: any) { return props.children; }
export { Switch };
export const Field = Object.assign(Root, { Control: Switch });
export const Bar = { Root, Item: Switch } as const;
"#,
    );
    write(
        root,
        "src/pages/_layout.tsx",
        r#"import { Panel, Theme } from '@krate/kit';
export default async function Layout({ children }: any) {
  const who = await Promise.resolve('ann');
  return <div><header><Theme id="layout-theme" label={who} /><Panel.Trigger id="layout-trigger" label={who} /></header>{children}</div>;
}
"#,
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"import { Dial, extra, Panel, Theme } from '@krate/kit';
import * as kit from '@krate/kit';
import { PasswordToggleField } from '@krate/components';
import { lazy } from 'react';
import { Acme } from 'acme-dials';
import { Bar, Field, Switch } from '../ui';
import { Klass } from '../ui/klass';
const Later = lazy(() => import('../ui/later').then((m) => ({ default: m.Later })));
export const dynamic = 'force-static';
export default async function Page() {
  const label = await Promise.resolve('awaited');
  return (
    <main>
      <Theme id="theme" label={label}><i id="child">child {label}</i></Theme>
      <Panel><Panel.Title>{label}</Panel.Title><Panel.Trigger id="trigger" label={label} /></Panel>
      <Dial id="dial" label={label} />
      <kit.Theme id="ns" label={label} />
      <extra.Knob id="extra" label={label} />
      <Switch id="switch" label={label} />
      <Field.Control id="field" label={label} />
      <Bar.Item id="bar" label={label} />
      <Later id="later" label={label} />
      <Acme id="acme" label={label} />
      <Klass id="klass" label={label} />
      <PasswordToggleField id="password" name={label} />
    </main>
  );
}
"#,
    );
    // Pages that are not async, under the async layout.
    write(
        root,
        "src/pages/plain.tsx",
        r#"import { useState } from 'react';
import { Theme } from '@krate/kit';
export const dynamic = 'force-static';
export const metadata = { title: 'Plain title' };
export default function Plain() {
  const [n, setN] = useState(0);
  return <main><h1>Plain</h1><button id="plain" onClick={() => setN(n + 1)}>plain {n}</button><Theme id="inner" label={`at ${n}`} /></main>;
}
"#,
    );
    write(
        root,
        "src/pages/live.tsx",
        r#"import { useState } from 'react';
export const dynamic = 'force-dynamic';
export const metadata = { title: 'Live title' };
export default function Live({ searchParams }: any) {
  const [n, setN] = useState(0);
  return <main><button id="live" onClick={() => setN(n + 1)}>{searchParams.q} {n}</button></main>;
}
"#,
    );
    (dir, cfg)
}

const DIRECT: [&str; 13] = [
    "layout-theme",
    "layout-trigger",
    "theme",
    "trigger",
    "dial",
    "ns",
    "extra",
    "switch",
    "field",
    "bar",
    "later",
    "acme",
    "klass",
];

#[test]
fn client_components_need_no_wrapper_in_async_pages_and_layouts() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = direct_site("async-islands-direct");
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    let html = read(&cfg.out_dir, "index.html");
    let body = root_html(&html);
    // Each of them and the password field; the static parts of the
    // compound component stay markup.
    let krate = caps(body).iter().filter(|c| c["t"] == "krate").count();
    assert_eq!(krate, DIRECT.len() + 1, "{body}");
    assert!(body.contains("<h2 class=\"title\">awaited</h2>"), "{body}");
    assert!(body.contains("child awaited"), "{body}");
}

/// A page with state under an async layout is one island: prerendered when
/// it is static, rendered by the server otherwise, with its own metadata.
#[test]
fn a_client_page_under_an_async_layout_renders_on_the_server() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = direct_site("async-islands-client-page");
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    let html = read(&cfg.out_dir, "plain/index.html");
    assert!(html.contains("<title>Plain title</title>"), "{html}");
    let body = root_html(&html);
    // The two of the layout and the page.
    assert_eq!(caps(body).len(), 3, "{body}");
    for text in ["ann 0 down", ">plain 0</button>", ">at 0 0 down</button>"] {
        assert!(body.contains(text), "{text}: {body}");
    }
    let live = out
        .server_bundles
        .iter()
        .find(|b| b.route == "/live/")
        .expect("the server bundle of /live/");
    // An island that rendered itself would never end.
    let script = format!(
        "setTimeout(() => {{ console.error('no answer'); process.exit(1); }}, 120000).unref();\nconst m = await import({:?}); process.stdout.write(JSON.stringify([m.dynamic, m.__krateMetadata.at(-1).metadata.title, await m.render({{ searchParams: {{ q: 'asked' }} }})]));",
        krate_diag::paths::file_url(cfg.out_dir.join(&live.file))
    );
    let run = std::process::Command::new("node")
        .args([
            "--max-old-space-size=256",
            "--input-type=module",
            "-e",
            &script,
        ])
        .current_dir(&cfg.root)
        .output()
        .expect("node");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let got: Vec<String> = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(got[..2], ["force-dynamic", "Live title"]);
    assert!(got[2].contains(">asked 0</button>"), "{}", got[2]);
    assert!(got[2].contains("ann 0 down"), "{}", got[2]);
}

#[test]
fn client_components_without_a_wrapper_react_in_the_browser() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (_dir, cfg) = direct_site("async-islands-direct-browser");
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let mut steps = Vec::new();
    for id in DIRECT {
        let label = if id.starts_with("layout") {
            "ann"
        } else {
            "awaited"
        };
        steps.push(serde_json::json!({ "until": format!("document.querySelector('#{id}').textContent === '{label} 0 up'") }));
        steps.push(serde_json::json!({ "click": format!("#{id}") }));
        steps.push(serde_json::json!({ "text": format!("#{id}"), "is": format!("{label} 1 up") }));
    }
    steps.extend([
        serde_json::json!({ "text": "#child", "is": "child awaited" }),
        serde_json::json!({ "eval": "document.querySelector('#password').type", "is": "password" }),
        serde_json::json!({ "click": "[aria-label='Show password']" }),
        serde_json::json!({ "eval": "document.querySelector('#password').type", "is": "text" }),
    ]);
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([
            { "path": "/", "steps": steps },
            { "path": "/plain/", "steps": [
                { "until": "document.querySelector('#inner').textContent === 'at 0 0 up'" },
                { "click": "#plain" },
                { "text": "#plain", "is": "plain 1" },
                { "text": "#inner", "is": "at 1 0 up" },
                { "click": "#layout-theme" },
                { "text": "#layout-theme", "is": "ann 1 up" }
            ]}
        ]),
    );
    assert_clean(&r);
}

/// Pages whose client component `Stage` ends up at a heavy one, each another
/// way, and pages that load the heavy one lazily themselves.
fn heavy_site(name: &str) -> (tempfile::TempDir, AppConfig) {
    let (dir, cfg) = site(name);
    let root = &cfg.root;
    std::fs::remove_dir_all(root.join("src/pages")).unwrap();
    write(
        root,
        "src/ui/canvas.tsx",
        "import { useState } from 'react';\nexport const weight = 'HEAVY_CANVAS';\nexport default function Canvas({ id }: any) { const [n, setN] = useState(0); return <button id={id ?? 'canvas'} title={weight} onClick={() => setN(n + 1)}>canvas {n}</button>; }\n",
    );
    let viewer = |canvas: &str| {
        [
            (
                "lazy",
                format!(
                    "import {{ lazy, Suspense, useState }} from 'react';\nconst Canvas = lazy(() => import('{canvas}'));\nexport function Viewer() {{ const [on, setOn] = useState(false); return <div><button class=\"open\" onClick={{() => setOn(true)}}>open {{on ? 'yes' : 'no'}}</button>{{on ? <Suspense fallback={{<i>wait</i>}}><Canvas /></Suspense> : null}}</div>; }}\n"
                ),
            ),
            (
                "effect",
                format!(
                    "import {{ useEffect, useState }} from 'react';\nexport function Viewer() {{ const [on, setOn] = useState(false); const [w, setW] = useState(''); useEffect(() => {{ if (on) import('{canvas}').then((m) => setW(m.weight)); }}, [on]); return <div><button class=\"open\" onClick={{() => setOn(true)}}>open {{on ? 'yes' : 'no'}}</button><b id=\"canvas\">{{w}}</b></div>; }}\n"
                ),
            ),
        ]
    };
    let page = |name: &str, head: &str, body: &str| {
        write(
            root,
            &format!("src/pages/{name}.tsx"),
            &format!(
                "{head}\nexport const dynamic = 'force-static';\nexport default async function P() {{ const t = await Promise.resolve('x'); return <main><h1>{{t}}</h1>{body}</main>; }}\n"
            ),
        );
    };
    let stage = |from: &str| {
        format!(
            "'use client';\nimport {{ useState }} from 'react';\nimport {{ Viewer }} from '{from}';\nexport function Stage() {{ const [n, setN] = useState(0); return <section><button id=\"stage\" onClick={{() => setN(n + 1)}}>stage {{n}}</button><Viewer /></section>; }}\n"
        )
    };
    for (kind, text) in viewer("./canvas") {
        write(root, &format!("src/ui/viewer-{kind}.tsx"), &text);
        write(
            root,
            &format!("src/ui/stage-{kind}.tsx"),
            &stage(&format!("./viewer-{kind}")),
        );
        page(
            kind,
            &format!("import {{ Stage }} from '../ui/stage-{kind}';"),
            "<Stage />",
        );
    }
    // The viewer in a workspace package, linked from outside the project.
    let package = root.join("packages/viewer");
    for (file, text) in [
        (
            "package.json",
            r#"{"name":"@site/viewer","version":"1.0.0","type":"module","exports":{".":"./src/index.ts"}}"#.to_owned(),
        ),
        ("src/index.ts", "export { Viewer } from './viewer';\n".to_owned()),
        ("src/viewer.tsx", viewer("./canvas")[0].1.clone()),
        (
            "src/canvas.tsx",
            std::fs::read_to_string(root.join("src/ui/canvas.tsx")).unwrap(),
        ),
    ] {
        write(&package, file, &text);
    }
    link_package(root, "@site/viewer", &package);
    write(root, "src/ui/stage-package.tsx", &stage("@site/viewer"));
    page(
        "package",
        "import { Stage } from '../ui/stage-package';",
        "<Stage />",
    );
    page(
        "both",
        "import { Stage } from '../ui/stage-lazy';\nimport { Viewer } from '../ui/viewer-lazy';",
        "<Stage /><p id=\"own\"><Viewer /></p>",
    );
    // Lazy in the page itself, and a schedule.
    page(
        "own-lazy",
        "import { lazy } from 'react';\nconst Canvas = lazy(() => import('../ui/canvas'));",
        "<Canvas />",
    );
    page(
        "idle",
        "import Canvas from '../ui/canvas';",
        "<Canvas client:idle />",
    );
    (dir, cfg)
}

/// A component that only puts the handlers of its props on an element is an
/// island where a prop turns one on, and markup elsewhere.
#[test]
fn handlers_from_props_make_an_island_only_where_they_are_on() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = site("async-islands-prop-events");
    let root = &cfg.root;
    std::fs::remove_dir_all(root.join("src/pages")).unwrap();
    write(
        root,
        "src/ui/btn.tsx",
        "export function Btn(props: any) { const { loading, onClick, children, ...rest } = props; const guard = (e: any) => { if (props.loading) e.preventDefault(); }; return <button {...rest} onClick={loading === undefined ? onClick : guard}>{children}</button>; }\n",
    );
    write(
        root,
        "src/ui/counter.tsx",
        "import { useState } from 'react';\nexport function Counter() { const [n, setN] = useState(0); return <i onClick={() => setN(n + 1)}>{n}</i>; }\n",
    );
    for (page, body) in [
        (
            "plain",
            "<form action=\"/x\"><Btn type=\"submit\" title={t}>Go</Btn></form>",
        ),
        ("busy", "<Btn loading={t === 'x'}>Go</Btn>"),
        ("inside", "<Btn type=\"submit\">Go <Counter /></Btn>"),
    ] {
        write(
            root,
            &format!("src/pages/{page}.tsx"),
            &format!(
                "import {{ Btn }} from '../ui/btn';\nimport {{ Counter }} from '../ui/counter';\nexport const dynamic = 'force-static';\nexport default async function P() {{ const t = await Promise.resolve('x'); return <main>{body}</main>; }}\n"
            ),
        );
    }
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    for (page, islands) in [("plain", 0), ("busy", 1), ("inside", 1)] {
        let html = read(&cfg.out_dir, &format!("{page}/index.html"));
        let body = root_html(&html);
        assert_eq!(caps(body).len(), islands, "{page}: {html}");
        assert!(body.contains("<button") && body.contains("Go"), "{html}");
        let built = out
            .pages
            .iter()
            .find(|p| p.route == format!("/{page}/"))
            .unwrap();
        assert_eq!(built.scripts.is_empty(), islands == 0, "{page}: {built:?}");
    }
    // An error page that takes `reset` needs the browser for it, another not.
    write(
        root,
        "src/pages/_layout.tsx",
        "export default async function L({ children }: any) { return <div>{children}</div>; }\n",
    );
    let (pages, _) = krate_bundler::app::discover_pages(&cfg.pages_dir);
    let mut error = pages.iter().find(|p| p.route == "/plain/").unwrap().clone();
    error.route = "/__500/".into();
    error.slug = "error".into();
    error.source = root.join("src/pages/error.tsx");
    error.html_file = "500.html".into();
    let mut cfg = cfg.clone();
    cfg.pages = Some(vec![error]);
    for (props, on, scripts) in [
        ("{ reset }", "onClick={reset}", true),
        ("{ error }", "title={error?.name}", false),
    ] {
        write(
            root,
            "src/pages/error.tsx",
            &format!(
                "import {{ Btn }} from '../ui/btn';\nexport default function E({props}: any) {{ return <main><button {on}>a</button><Btn {on}>b</Btn></main>; }}\n"
            ),
        );
        let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
        let error = out
            .pages
            .iter()
            .find(|p| p.html_file == "500.html")
            .unwrap();
        assert_eq!(!error.scripts.is_empty(), scripts, "{error:?}");
    }
}

/// What a client component renders is part of its island, and what is loaded
/// lazily stays out of what the page loads up front.
#[test]
fn only_the_server_tree_starts_islands_and_lazy_code_stays_lazy() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = heavy_site("async-islands-heavy");
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(out.diagnostics.is_empty(), "{:#?}", out.diagnostics);
    let heavy: Vec<&str> = out
        .client
        .files
        .iter()
        .filter(|f| String::from_utf8_lossy(&f.contents).contains("HEAVY_CANVAS"))
        .map(|f| f.path.as_str())
        .collect();
    assert!(!heavy.is_empty());
    for (page, islands) in [
        ("lazy", 1),
        ("effect", 1),
        ("package", 1),
        ("both", 2),
        ("own-lazy", 1),
        ("idle", 1),
    ] {
        let html = read(&cfg.out_dir, &format!("{page}/index.html"));
        assert_eq!(caps(root_html(&html)).len(), islands, "{page}: {html}");
        let built = out
            .pages
            .iter()
            .find(|p| p.route == format!("/{page}/"))
            .unwrap();
        for file in &heavy {
            assert!(!html.contains(file), "{page} preloads {file}: {html}");
            assert!(
                !built.scripts.iter().any(|s| s.contains(file)),
                "{page}: {:?}",
                built.scripts
            );
        }
        // The island table: each entry is a module of its own.
        let entry = out.client.entry(page).unwrap();
        let mut up_front = BTreeSet::new();
        for file in out.client.static_closure(&entry.path) {
            let modules = &out.client.file(&file).unwrap().modules;
            up_front.extend(
                modules
                    .iter()
                    .filter(|m| m.contains("krate:server-island/"))
                    .cloned(),
            );
        }
        let lazy = matches!(page, "own-lazy" | "idle");
        assert_eq!(
            up_front.len(),
            if lazy { 0 } else { islands },
            "{page}: {up_front:?}"
        );
    }
}

#[test]
fn lazy_code_of_islands_loads_in_the_browser_when_it_is_used() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (_dir, cfg) = heavy_site("async-islands-heavy-browser");
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let stage = [
        serde_json::json!({ "click": "#stage" }),
        serde_json::json!({ "text": "#stage", "is": "stage 1" }),
        serde_json::json!({ "click": "section .open" }),
        serde_json::json!({ "text": "section .open", "is": "open yes" }),
        serde_json::json!({ "wait": "#canvas" }),
    ];
    let canvas = [
        serde_json::json!({ "until": "document.querySelector('#canvas')?.textContent === 'canvas 0'" }),
        serde_json::json!({ "until": "(document.querySelector('#canvas').click(), document.querySelector('#canvas').textContent !== 'canvas 0')" }),
    ];
    let steps = |parts: &[&[serde_json::Value]]| parts.concat();
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([
            { "path": "/lazy/", "steps": steps(&[&stage, &canvas]) },
            { "path": "/package/", "steps": steps(&[&stage, &canvas]) },
            { "path": "/effect/", "steps": steps(&[&stage, &[serde_json::json!({ "until": "document.querySelector('#canvas').textContent === 'HEAVY_CANVAS'" })]]) },
            { "path": "/both/", "steps": steps(&[&stage, &canvas, &[
                serde_json::json!({ "click": "#own .open" }),
                serde_json::json!({ "text": "#own .open", "is": "open yes" })
            ]]) },
            { "path": "/own-lazy/", "steps": steps(&[&canvas]) },
            { "path": "/idle/", "steps": steps(&[&canvas]) }
        ]),
    );
    assert_clean(&r);
}

/// An island that cannot be bundled for the server is left to the browser,
/// with a warning; the others keep their HTML, on its page and elsewhere.
#[test]
fn an_island_the_server_cannot_bundle_leaves_the_others_their_html() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = site("async-islands-left-out");
    let root = &cfg.root;
    std::fs::remove_dir_all(root.join("src/pages")).unwrap();
    for (name, import) in [
        ("Good", "useState"),
        ("Fine", "useState"),
        ("Bad", "useState, createRef"),
    ] {
        let extra = if name == "Bad" {
            "const r = createRef();"
        } else {
            ""
        };
        write(
            root,
            &format!("src/ui/{name}.tsx"),
            &format!(
                "import {{ {import} }} from 'react';\n{extra}\nexport function {name}() {{ const [n, setN] = useState(0); return <button onClick={{() => setN(n + 1)}}>{name} {{n}}</button>; }}\n"
            ),
        );
    }
    let page = |names: &[&str]| {
        let mut out = String::new();
        for n in names {
            out.push_str(&format!("import {{ {n} }} from '../ui/{n}';\n"));
        }
        let tags: String = names.iter().map(|n| format!("<{n} />")).collect();
        format!(
            "{out}export const dynamic = 'force-dynamic';\nexport default async function P() {{ return <main>{tags}</main>; }}\n"
        )
    };
    write(root, "src/pages/index.tsx", &page(&["Good", "Bad", "Fine"]));
    write(root, "src/pages/other.tsx", &page(&["Fine"]));
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let found: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "KR8008")
        .collect();
    assert_eq!(found.len(), 1, "{:#?}", out.diagnostics);
    let d = found[0];
    assert!(
        d.is_warning() && d.file.ends_with("index.tsx") && d.line == 5,
        "{d:#?}"
    );
    assert!(
        d.message.contains("Bad.tsx") && d.message.contains("createRef"),
        "{d:#?}"
    );
    let render = |route: &str| {
        let bundle = out
            .server_bundles
            .iter()
            .find(|b| b.route == route)
            .unwrap();
        let run = std::process::Command::new("node")
            .args(["--input-type=module", "-e"])
            .arg(format!(
                "const m = await import({:?}); process.stdout.write(await m.render({{}}));",
                krate_diag::paths::file_url(cfg.out_dir.join(&bundle.file))
            ))
            .current_dir(root)
            .output()
            .expect("node");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        String::from_utf8_lossy(&run.stdout).into_owned()
    };
    let html = render("/");
    assert!(
        html.contains(">Good 0</button>") && html.contains(">Fine 0</button>"),
        "{html}"
    );
    assert!(!html.contains("Bad 0"), "{html}");
    assert!(render("/other/").contains(">Fine 0</button>"));
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        if e.path().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// Library components in a page rendered per request: the attributes of a
/// table head and the query of the pagination links are in the HTML, and
/// initials need no script.
#[test]
fn library_components_are_complete_in_the_server_html() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = site("async-islands-library");
    let root = &cfg.root;
    std::fs::remove_dir_all(root.join("src/pages")).unwrap();
    // A copy, as an install makes it: its modules are below node_modules.
    for package in ["components", "primitives"] {
        let source = repo().join("packages").join(package);
        let installed = root.join("node_modules/@krate").join(package);
        copy_dir(&source.join("src"), &installed.join("src"));
        std::fs::copy(source.join("package.json"), installed.join("package.json")).unwrap();
    }
    write(
        root,
        "src/pages/list.tsx",
        "import { Avatar, LinkButton, Pagination, Table } from '@krate/components';\nexport const dynamic = 'force-dynamic';\nexport default async function P() { return <main><Avatar fallback=\"AB\" /><LinkButton variant=\"outline\" href=\"/a\">Go</LinkButton><Table><Table.Header><Table.Row data-id=\"7\"><Table.Head aria-sort=\"ascending\" className=\"wide\">Name</Table.Head></Table.Row></Table.Header></Table><Pagination page={2} total={5} /></main>; }\n",
    );
    write(
        root,
        "src/pages/plain.tsx",
        "import { Avatar, Table } from '@krate/components';\nexport const dynamic = 'force-dynamic';\nexport default async function P() { return <main><Avatar fallback=\"AB\" /><Table><Table.Body><Table.Row><Table.Cell>x</Table.Cell></Table.Row></Table.Body></Table></main>; }\n",
    );
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let render = |route: &str| {
        let bundle = out
            .server_bundles
            .iter()
            .find(|b| b.route == route)
            .unwrap();
        let run = std::process::Command::new("node")
            .args(["--input-type=module", "-e"])
            .arg(format!(
                "const m = await import({:?}); const {{ AsyncLocalStorage }} = await import('node:async_hooks'); const store = globalThis[Symbol.for('krate.request.store')] ??= new AsyncLocalStorage(); const searchParams = {{ q: 'a b', page: '2', sort: 'name' }}; process.stdout.write(await store.run({{ url: '/list/?q=a%20b&page=2&sort=name', headers: new Headers(), cookies: new Map(), params: {{}}, searchParams }}, () => m.render({{ searchParams }})));",
                krate_diag::paths::file_url(cfg.out_dir.join(&bundle.file))
            ))
            .current_dir(root)
            .output()
            .expect("node");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        String::from_utf8_lossy(&run.stdout).into_owned()
    };
    let html = render("/list/");
    for part in [
        "aria-sort=\"ascending\"",
        "krate-table-head wide",
        "data-id=\"7\"",
        "krate-link-button-outline",
        "krate-avatar-fallback\">AB<",
        "q=a+b&amp;sort=name&amp;page=3",
    ] {
        assert!(html.contains(part), "no {part}: {html}");
    }
    let plain = render("/plain/");
    assert!(
        plain.contains(">AB<") && !plain.contains("krate-island"),
        "{plain}"
    );
}

/// What the compiler cannot make an island is reported, with the place.
#[test]
fn client_components_that_are_no_island_are_reported() {
    if !ready() {
        return;
    }
    let (_dir, cfg) = direct_site("async-islands-reported");
    let root = &cfg.root;
    write(
        root,
        "src/ui/odd.tsx",
        r#"import { createSignal } from '@krate/runtime';
export function Odd() { return <p>odd</p>; }
function Part() { const [n, setN] = createSignal(0); return <button onClick={() => setN(n() + 1)}>{n()}</button>; }
Odd.Part = [Part][0];
"#,
    );
    let page = |head: &str, body: &str| {
        format!(
            "import {{ Theme, Panel }} from '@krate/kit';\nimport {{ Odd }} from '../ui/odd';\n{head}\nfunction Row({{ as: Tag }}: any) {{ return <Tag id=\"row\" />; }}\nexport const dynamic = 'force-static';\nexport default async function Page() {{\n  const wide = await Promise.resolve(true);\n  {body}\n}}\n"
        )
    };
    // Once each, as `krate build` prints them.
    let reported = |text: String| -> Vec<(String, i64)> {
        write(root, "src/pages/index.tsx", &text);
        let diagnostics = match build(&cfg) {
            Ok(out) => out.diagnostics,
            Err(e) => e,
        };
        let mut found: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "KR7110")
            .inspect(|d| assert!(d.is_warning() && d.hint.contains("use client"), "{d:#?}"))
            .map(|d| (d.message.split(" needs").next().unwrap().to_owned(), d.line))
            .collect();
        found.sort();
        found.dedup();
        found
    };
    let one = |name: &str, line: i64| vec![(name.to_owned(), line)];
    assert_eq!(
        reported(page(
            "",
            "const Tag = wide ? Theme : Row; return <main><Tag id=\"x\" /></main>;"
        )),
        one("Theme", 8)
    );
    assert_eq!(
        reported(page("", "return <main><Row as={Panel.Trigger} /></main>;")),
        one("Panel.Trigger", 8)
    );
    assert_eq!(
        reported(page(
            "const tags = { theme: Theme };",
            "const Tag = tags.theme; return <main><Tag id=\"x\" /></main>;"
        )),
        one("Theme", 8)
    );
    assert_eq!(
        reported(page("", "return <main><Odd.Part /></main>;")),
        one("<Odd.Part>", 8)
    );
    assert_eq!(
        reported(page(
            "",
            "return <main><button onClick={() => {}}>x</button></main>;"
        )),
        one("onClick on <button>", 8)
    );
    assert_eq!(
        reported(page(
            "",
            "return <main>{[1].map((n) => <Panel><i onInput={() => n}>x</i></Panel>)}</main>;"
        )),
        one("onInput on <i>", 8)
    );
    assert_eq!(
        reported(page(
            "",
            "const { Theme: T } = await import('@krate/kit'); return <main><T id=\"x\" /></main>;"
        )),
        one("\"@krate/kit\"", 8)
    );
    assert_eq!(
        reported(page(
            "import { useState } from 'react';\nfunction Own() { const [n, setN] = useState(0); return <button onClick={() => setN(n + 1)}>{n}</button>; }",
            "return <main><Own /></main>;"
        )),
        one("Own", 4)
    );
    // A layout that is alive on static pages, once for all its async pages.
    write(
        root,
        "src/pages/sub/_layout.tsx",
        r#"import { useState } from 'react';
export default function Menu({ children }: any) { const [open, setOpen] = useState(false); return <div><button onClick={() => setOpen(!open)}>menu</button>{open ? <i>open</i> : null}{children}</div>; }
"#,
    );
    let plain = "export const dynamic = 'force-static';\nexport default async function Page() { return <p>x</p>; }\n";
    write(root, "src/pages/sub/one.tsx", plain);
    write(root, "src/pages/sub/two.tsx", plain);
    assert_eq!(reported(page("", "return <main />;")), one("The layout", 2));
    std::fs::remove_dir_all(root.join("src/pages/sub")).unwrap();
    // Code of an island is the browser's.
    write(
        root,
        "src/ui/own.tsx",
        r#"import { useState } from 'react';
import { Theme } from '@krate/kit';
export function Own() { const [n, setN] = useState(0); const Tag = n > 1 ? Theme : 'p'; return <button onClick={() => setN(n + 1)}><Tag>{n}</Tag></button>; }
"#,
    );
    assert_eq!(
        reported(page(
            "import { Own } from '../ui/own';",
            "return <main><Own /></main>;"
        )),
        vec![]
    );
    assert_eq!(
        reported(page(
            "",
            "return <main><Odd /><Theme id=\"x\" /><Panel /></main>;"
        )),
        vec![]
    );
}
