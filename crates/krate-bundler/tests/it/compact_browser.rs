//! What a site's scripts leave out: most of the runtime, the markup that
//! never changes, and the router of a site with one page. The pages work the
//! same (KRATE_BROWSER, or Chromium under KRATE_REQUIRE_E2E=1).

use crate::common::*;
use crate::react::{browser, smoke};
use serde_json::json;

const SEARCH: &str = r#"import { useEffect, useState } from 'react';
const ALL = ['Apple', 'Banana', 'Cherry', 'Date'];
export function Search({ start = '' }: { start?: string }) {
  const [q, setQ] = useState(start);
  const [seen, setSeen] = useState(0);
  const hits = ALL.filter((x) => x.toLowerCase().includes(q.toLowerCase()));
  useEffect(() => {
    performance.mark('open ' + q);
    setSeen((n) => n + 1);
    return () => { performance.mark('close ' + q); };
  }, [q]);
  return <section>
    <h2>Fixed heading</h2>
    <input id="q" value={q} onChange={(e) => setQ(e.target.value)} />
    <p id="count" className={hits.length ? 'some' : 'none'} style={{ opacity: hits.length ? 1 : 0.5 }}>{hits.length} of {ALL.length}, {seen}</p>
    {hits.length === 0 && <em>Nothing for {q}</em>}
    <ul>{hits.map((x, i) => <li key={x}>{i + 1} {x}</li>)}</ul>
    <button id="clear" onClick={() => setQ('')}>Clear</button>
  </section>;
}
"#;

fn page(body: &str) -> String {
    format!(
        "import {{ Search }} from '../search';
export default function Page() {{ return <main><h1>Never sent twice</h1><p>One <b>bold</b> paragraph</p>{body}<footer>The end</footer></main>; }}
"
    )
}

/// The scripts of the build, by name.
fn scripts(dir: &std::path::Path) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = std::fs::read_dir(dir.join("assets"))
        .expect("assets")
        .filter_map(|e| {
            let path = e.expect("entry").path();
            let name = path.file_name()?.to_string_lossy().into_owned();
            (name.ends_with(".js")).then(|| (name, std::fs::read_to_string(&path).expect("script")))
        })
        .collect();
    out.sort();
    out
}

fn steps() -> Vec<serde_json::Value> {
    let text = |s: &str, is: &str| json!({ "text": s, "is": is });
    let marks = |is: &str| json!({ "eval": "(() => { const n = performance.getEntriesByType('mark').map((m) => m.name).filter((n) => /^(open|close) /.test(n)); performance.clearMarks(); return n.join(); })()", "is": is });
    let fill = |v: &str| json!({ "eval": format!("(() => {{ const f = document.querySelector('#q'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(f, {v:?}); f.dispatchEvent(new Event('input', {{ bubbles: true }})); return f.value; }})()"), "is": v });
    vec![
        text("h1", "Never sent twice"),
        text("footer", "The end"),
        text("#count", "4 of 4, 1"),
        marks("open "),
        fill("an"),
        text("ul", "1 Banana"),
        text("#count", "1 of 4, 2"),
        marks("close ,open an"),
        fill("zz"),
        text("em", "Nothing for zz"),
        json!({ "eval": "document.querySelector('#count').className + document.querySelector('#count').style.opacity", "is": "none0.5" }),
        json!({ "click": "#clear" }),
        text("ul", "1 Apple2 Banana3 Cherry4 Date"),
        json!({ "eval": "document.querySelector('#q').value + document.querySelectorAll('em').length", "is": "0" }),
        marks("close an,open zz,close zz,open "),
        text("h1", "Never sent twice"),
    ]
}

#[test]
fn a_page_gets_only_what_it_uses() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("compact-page");
    write(&root, "src/search.tsx", SEARCH);
    write(&root, "src/pages/index.tsx", &page("<Search />"));
    let mut cfg = config(&root);
    cfg.direct = false;
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    assert!(!html.contains("data-krate-page"), "{html}");
    assert!(html.contains("Never sent twice"), "{html}");
    let js = scripts(&cfg.out_dir);
    let [(name, code)] = &js[..] else {
        panic!("{:?}", js.iter().map(|s| &s.0).collect::<Vec<_>>());
    };
    assert!(
        !code.contains("Never sent") && !code.contains("The end"),
        "{name}"
    );
    // The component could be shown again without the server: it keeps its own.
    assert!(code.contains("Fixed heading"), "{name}");
    if cfg.minify {
        assert!(code.len() < 24_000, "{name} has {} bytes", code.len());
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps() }]));
    for key in ["errors", "failures"] {
        assert_eq!(r["/"][key], json!([]), "{key}");
    }
}

#[test]
fn pages_that_navigate_keep_the_router() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("compact-router");
    write(&root, "src/search.tsx", SEARCH);
    write(
        &root,
        "src/pages/_layout.tsx",
        "import { useState } from 'react';
export default function Layout({ children }: any) { const [n, set] = useState(0); return <div><nav><a id=\"home\" href=\"/\">Home</a><a id=\"more\" href=\"/more/\">More</a></nav><button id=\"n\" onClick={() => set(n + 1)}>{n}</button>{children}</div>; }",
    );
    write(&root, "src/pages/index.tsx", &page("<Search />"));
    write(
        &root,
        "src/pages/more.tsx",
        "import { Search } from '../search';
export default function More() { return <main><h1>More</h1><Search start=\"an\" /></main>; }",
    );
    let mut cfg = config(&root);
    cfg.direct = false;
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    assert!(html.contains("data-krate-page"), "{html}");
    let js = scripts(&cfg.out_dir);
    for (name, code) in &js {
        assert!(
            !code.contains("Never sent") && !code.contains(">Home"),
            "{name}"
        );
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let mut all = steps();
    all.extend([
        json!({ "click": "#n" }),
        json!({ "text": "#n", "is": "1" }),
        json!({ "eval": "window.__same = 1", "is": 1 }),
        json!({ "click": "#more" }),
        json!({ "text": "h1", "is": "More" }),
        json!({ "text": "ul", "is": "1 Banana" }),
        json!({ "text": "nav", "is": "HomeMore" }),
        // Not another document.
        json!({ "eval": "window.__same", "is": 1 }),
        json!({ "click": "#clear" }),
        json!({ "text": "ul", "is": "1 Apple2 Banana3 Cherry4 Date" }),
        json!({ "click": "#home" }),
        json!({ "text": "h1", "is": "Never sent twice" }),
        json!({ "text": "footer", "is": "The end" }),
        json!({ "text": "#count", "is": "4 of 4, 1" }),
    ]);
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": all }]));
    for key in ["errors", "failures"] {
        assert_eq!(r["/"][key], json!([]), "{key}");
    }
}

/// A page that can go and come back has all its markup in its code.
#[test]
fn a_page_its_layout_can_hide_comes_back_whole() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("compact-hidden");
    write(&root, "src/search.tsx", SEARCH);
    write(
        &root,
        "src/pages/_layout.tsx",
        "import { useState } from 'react';
export default function Layout({ children }: any) { const [on, set] = useState(true); return <div><header>Always here</header><button id=\"toggle\" onClick={() => set(!on)}>toggle</button>{on && children}</div>; }",
    );
    write(&root, "src/pages/index.tsx", &page("<Search />"));
    let mut cfg = config(&root);
    cfg.direct = false;
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let all: String = scripts(&cfg.out_dir).into_iter().map(|s| s.1).collect();
    assert!(all.contains("Never sent twice") && !all.contains("Always here"));
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let mut all = steps();
    all.extend([
        json!({ "click": "#toggle" }),
        json!({ "eval": "document.querySelectorAll('main').length", "is": 0 }),
        json!({ "click": "#toggle" }),
        json!({ "text": "h1", "is": "Never sent twice" }),
        json!({ "text": "footer", "is": "The end" }),
        json!({ "text": "header", "is": "Always here" }),
    ]);
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": all }]));
    for key in ["errors", "failures"] {
        assert_eq!(r["/"][key], json!([]), "{key}");
    }
}

/// What the compact runtime does not have brings the whole one.
#[test]
fn context_brings_the_whole_runtime() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("compact-not");
    write(&root, "src/search.tsx", SEARCH);
    write(
        &root,
        "src/theme.tsx",
        "import { createContext, useContext, useState } from 'react';
const Theme = createContext('light');
function Name() { return <i id=\"theme\">{useContext(Theme)}</i>; }
export function Themed() { const [t, set] = useState('dark'); return <Theme.Provider value={t}><Name /><button id=\"swap\" onClick={() => set('blue')}>swap</button></Theme.Provider>; }",
    );
    write(
        &root,
        "src/pages/index.tsx",
        &page("<Search /><Themed />").replacen(
            "import",
            "import { Themed } from '../theme';\nimport",
            1,
        ),
    );
    let mut cfg = config(&root);
    cfg.direct = false;
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    for (name, code) in scripts(&cfg.out_dir) {
        assert!(!code.contains("Never sent"), "{name}");
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let mut all = steps();
    all.extend([
        json!({ "text": "#theme", "is": "dark" }),
        json!({ "click": "#swap" }),
        json!({ "text": "#theme", "is": "blue" }),
    ]);
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": all }]));
    for key in ["errors", "failures"] {
        assert_eq!(r["/"][key], json!([]), "{key}");
    }
}
