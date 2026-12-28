//! Imported assets: a symlink that leads outside the project is refused,
//! assets of the project are published with the bytes that were hashed.

use crate::common::*;

#[test]
fn an_asset_symlinked_outside_the_project_is_refused() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let outside = project("assets-outside-target");
    write(&outside, "secret.txt", "not for publication");
    let root = project("assets-outside");
    write(
        &root,
        "src/pages/index.tsx",
        "import url from '../leak.txt';\nexport default function Page() { return <a href={url}>x</a>; }\n",
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("src/leak.txt")).unwrap();
    #[cfg(not(unix))]
    return;
    let err = build(&config(&root)).expect_err("the build must fail");
    assert!(
        err.iter()
            .any(|d| d.message.contains("outside the project")),
        "{err:?}"
    );
    let published = std::fs::read_dir(root.join("dist/assets"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| std::fs::read(e.path()).is_ok_and(|b| b == b"not for publication"));
    assert!(!published, "the file outside the project was published");
}

#[test]
fn a_project_asset_is_published_with_its_hashed_bytes() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("assets-inside");
    write(
        &root,
        "src/logo.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import logo from '../logo.svg';\nexport default function Page() { return <img src={logo} alt=\"\"/>; }\n",
    );
    build(&config(&root)).expect("build");
    let html = read(&root, "dist/index.html");
    let start = html.find("/assets/logo-").expect("asset URL in the page");
    let url = &html[start..start + html[start..].find('"').unwrap()];
    let bytes = std::fs::read(root.join("dist").join(url.trim_start_matches('/'))).unwrap();
    assert_eq!(bytes, b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
    assert_eq!(url, krate_bundler::client::asset_url("logo.svg", &bytes));
}

const IMPORTS: &str = "import note from '../data/note.txt?raw';
import doc from '../data/doc.md?raw';
import svg from '../data/logo.svg?raw';
import css from '../data/s.css?raw';
import json from '../data/d.json?raw';
import noteUrl from '../data/note.txt?url';
import docUrl from '../data/doc.md?url';
import svgUrl from '../data/logo.svg?url';
import cssUrl from '../data/s.css?url';
import jsonUrl from '../data/d.json?url';
import binUrl from '../data/m.bin?url';
export const all = [note, doc, svg, css, json, noteUrl, docUrl, svgUrl, cssUrl, jsonUrl, binUrl];
";

const FILES: &[(&str, &str)] = &[
    ("note.txt", "NOTE \"q\" `t` ${x}"),
    ("doc.md", "# DOC"),
    ("logo.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
    ("s.css", ".raw { color: red }"),
    ("d.json", "{\"alpha\": 1}"),
    ("m.bin", "\0\u{1}BIN"),
];

/// `?raw` is the file's text and `?url` its published URL, whatever the file
/// is: in the HTML of pages and islands, in browser code and in server code.
#[test]
fn raw_and_url_imports_are_constants_everywhere() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("raw-url");
    link_package(
        &root,
        "preact",
        &krate_diag::paths::canonicalize(repo().join("examples/node_modules/preact")).unwrap(),
    );
    for (name, text) in FILES {
        write(&root, &format!("src/data/{name}"), text);
    }
    write(&root, "src/lib/all.ts", IMPORTS);
    let list = "{all.map((t) => <pre>{t}</pre>)}";
    for (page, source) in [
        ("fixed", format!("import {{ all }} from '../lib/all';\nexport default function P() {{ return <main>{list}</main>; }}\n")),
        ("click", format!("import {{ all }} from '../lib/all';\nexport default function P() {{ return <main onClick={{() => console.log(all)}}>{list}</main>; }}\n")),
        ("island", "import { Card } from '../lib/Card';\nexport default function P() { return <Card/>; }\n".into()),
        ("server", format!("import {{ all }} from '../lib/all';\nexport const dynamic = 'force-dynamic';\nexport default async function P() {{ return <main>{list}</main>; }}\n")),
    ] {
        write(&root, &format!("src/pages/{page}.tsx"), &source);
    }
    write(
        &root,
        "src/lib/Card.tsx",
        &format!(
            "'use client';\nimport {{ useState }} from 'react';\nimport {{ all }} from './all';\nexport function Card() {{ const [n, set] = useState(0); return <div onClick={{() => set(n + 1)}}>{{n}}{list}</div>; }}\n"
        ),
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let dist = &cfg.out_dir;
    let urls: Vec<String> = FILES
        .iter()
        .map(|(name, text)| krate_bundler::client::asset_url(name, text.as_bytes()))
        .collect();
    for (url, (name, text)) in urls.iter().zip(FILES) {
        let file = std::fs::read(dist.join(url.trim_start_matches('/')))
            .unwrap_or_else(|e| panic!("{name} at {url}: {e}"));
        assert_eq!(file, text.as_bytes(), "{name}");
    }
    let texts = &FILES[..FILES.len() - 1];
    for page in ["fixed", "click", "island"] {
        let html = read(dist, &format!("{page}/index.html"))
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#34;", "\"");
        for (_, text) in texts {
            assert!(html.contains(text), "{page}: {text}\n{html}");
        }
        for url in &urls {
            assert!(html.contains(url.as_str()), "{page}: {url}\n{html}");
        }
        // The text of a stylesheet does not style the page.
        assert!(!html.contains("rel=\"stylesheet\""), "{page}: {html}");
    }
    let mut server = String::new();
    let mut dirs = vec![dist.join(".krate")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            } else if e.path().extension().is_some_and(|x| x == "mjs") {
                server.push_str(&std::fs::read_to_string(e.path()).unwrap());
            }
        }
    }
    for code in [&all_js(dist), &server] {
        assert!(code.contains("# DOC") && code.contains(".raw { color: red }"));
        for url in &urls {
            assert!(code.contains(url.as_str()), "{url}");
        }
    }
}

/// A component and its `?raw` source are two modules, and a missing file is
/// an error at the import.
#[test]
fn a_component_and_its_source_are_two_modules() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("raw-source");
    let demo = "import './demo.css';\nexport default function Demo() { return <i class=\"d\">demo</i>; }\n";
    write(&root, "src/lib/demo.tsx", demo);
    write(&root, "src/lib/demo.css", ".d { color: red }");
    write(
        &root,
        "src/pages/index.tsx",
        "import Demo from '../lib/demo';\nimport src from '../lib/demo.tsx?raw';\nexport default function P() { return <main><Demo/><pre>{src}</pre></main>; }\n",
    );
    let cfg = config(&root);
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    assert!(html.contains(">demo</i>"), "{html}");
    assert!(html.contains("export default function Demo()"), "{html}");
    assert_eq!(out.pages[0].stylesheets.len(), 1);
    write(
        &root,
        "src/pages/index.tsx",
        "import src from '../lib/gone.txt?raw';\nexport default function P() { return <pre>{src}</pre>; }\n",
    );
    let err = build(&cfg).expect_err("a missing file");
    assert!(
        err.iter()
            .any(|d| d.message.contains("gone.txt?raw") && d.line == 1),
        "{err:?}"
    );
}

/// JSON by default, by name and as a namespace has its value in the HTML.
#[test]
fn json_imports_are_constants() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("json-names");
    write(
        &root,
        "src/data/d.json",
        "{\"alpha\": \"A1\", \"list\": [1, 22], \"class\": \"C3\", \"not-a-name\": 4}",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import d, { alpha, list as l, class as c } from '../data/d.json';\nimport * as ns from '../data/d.json';\nexport default function P() { return <p>{d.alpha}|{alpha}|{l[1]}|{c}|{ns.alpha}|{ns.default.list[0]}</p>; }\n",
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    assert_eq!(root_html(&html), "<p>A1|A1|22|C3|A1|1</p>");
}

/// A Node built-in of server code is not in the browser's output, whatever
/// barrel or page reaches it; browser code that uses one is an error where
/// it is imported.
#[test]
fn node_builtins_stay_out_of_browser_code() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("node-builtins");
    link_package(
        &root,
        "preact",
        &krate_diag::paths::canonicalize(repo().join("examples/node_modules/preact")).unwrap(),
    );
    write(
        &root,
        "node_modules/uses-fs/package.json",
        "{\"name\":\"uses-fs\",\"version\":\"1.0.0\",\"main\":\"index.js\",\"type\":\"module\"}",
    );
    write(
        &root,
        "node_modules/uses-fs/index.js",
        "import fs from 'node:fs';\nexport function open(name) { return { rows: () => [name, typeof fs.readFileSync] }; }\n",
    );
    write(
        &root,
        "src/server/store.ts",
        "import { open } from 'uses-fs';\nimport * as crypto from 'crypto';\nexport const store = open('STORE-FILE');\nexport const digest = (s: string) => crypto.createHash('sha256').update(s).digest('hex');\n",
    );
    write(
        &root,
        "src/lib/index.ts",
        "export * from '../server/store';\nexport const shout = (s: string) => s.toUpperCase();\n",
    );
    write(
        &root,
        "src/lib/Count.tsx",
        "import { createSignal } from '@krate/runtime';\nimport { shout } from '.';\nexport function Count() { const [n, set] = createSignal(0); return <button onClick={() => set(n() + 1)}>{shout('n')}{n()}</button>; }\n",
    );
    for (page, source) in [
        (
            "index",
            "import { Count } from '../lib/Count';\nexport default function P() { return <Count/>; }\n",
        ),
        (
            "live",
            "import { store } from '../lib';\nimport { Count } from '../lib/Count';\nexport const dynamic = 'force-dynamic';\nexport default function P() { return <main>{store.rows()}<Count/></main>; }\n",
        ),
        (
            "async",
            "import { digest } from '../lib';\nimport { Count } from '../lib/Count';\nexport const dynamic = 'force-dynamic';\nexport default async function P() { return <main>{digest('a')}<Count/></main>; }\n",
        ),
    ] {
        write(&root, &format!("src/pages/{page}.tsx"), source);
    }
    let cfg = config(&root);
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let unresolved: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("resolve"))
        .collect();
    assert!(unresolved.is_empty(), "{unresolved:#?}");
    let js = all_js(&cfg.out_dir.join("assets"));
    assert!(js.contains("toUpperCase"));
    for page in ["index.html", "live/index.html", "async/index.html"] {
        let html = read(&cfg.out_dir, page);
        assert!(
            !html.contains("node:") && !html.contains("/crypto"),
            "{page}: {html}"
        );
    }
    for server in ["node:fs", "\"crypto\"", "STORE-FILE", "createHash"] {
        assert!(!js.contains(server), "{server}");
    }
    write(
        &root,
        "src/pages/click.tsx",
        "import { digest } from '../server/store';\nexport default function P() { return <main onClick={() => alert(digest('x'))}>x</main>; }\n",
    );
    let err = build(&cfg).expect_err("a built-in in a click handler");
    let d = err
        .iter()
        .find(|d| {
            d.message
                .contains("Node built-ins do not exist in the browser")
        })
        .unwrap_or_else(|| panic!("{err:#?}"));
    assert!(d.file.ends_with("store.ts"), "{d:#?}");
    assert_eq!((d.line, d.col), (2, 25));
    assert!(d.hint.contains("server action"), "{d:#?}");
}
