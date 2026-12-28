//! In a browser: `<Link>` addresses, with and without a base path.

use serde_json::{Value, json};

use crate::client_state::run_under;

/// The client router is there: until then a link loads its document.
const ROUTER: &str = "history.state?.krateEntry != null";

/// Links of the built page that hydrate, links that first appear in the
/// browser, and what is no link of the site: hydration keeps the address
/// the build wrote, a new link gets the same one, and the router and its
/// prefetch know both.
#[test]
fn links_keep_the_base_path() {
    let page = r##"import { createSignal } from '@krate/runtime';
import { LinkButton, LinkCard, Breadcrumb, Pagination } from '@krate/components';
export default function Page() {
  const [n, setN] = createSignal(1);
  const [open, setOpen] = createSignal(false);
  const [items, setItems] = createSignal(['a']);
  return (
    <main>
      <button id="next" onClick={() => { setN(n() + 1); setOpen(true); setItems(['a', 'b']); }}>{n()}</button>
      <Link id="plain" href="/two/">two</Link>
      <Link id="based" href="BASE/two/">two</Link>
      <Link id="live" href={`/item/${n()}/`} className={n() > 1 ? 'later' : 'first'}>item</Link>
      <Link id="options" href="/two/" prefetch={false} replace scroll={false}>two</Link>
      <Link id="outside" href="/other-app/" basePath={false}>other</Link>
      <Link id="http" href="https://example.com/x">site</Link>
      <Link id="hash" href="#part">part</Link>
      <Link id="mail" href="mailto:a@example.com">mail</Link>
      <Link id="file" href="/file.txt" download>file</Link>
      <Link id="tab" href="/two/" target="_blank">tab</Link>
      <LinkButton id="button" href="/two/">{n()}</LinkButton>
      <LinkCard id="card" href="/two/" title={`card ${n()}`} />
      <Breadcrumb.Link href="/two/">crumb</Breadcrumb.Link>
      <Pagination total={3} page={n()} hrefPrefix="/two/" />
      <ul>{items().map((i) => <li key={i}><Link id={`row-${i}`} href={`/item/${i}/`}>{i}</Link></li>)}</ul>
      {open() && <Link id="new" href="/two/">new</Link>}
      {open() && <LinkButton id="new-button" href="/two/">new</LinkButton>}
    </main>
  );
}
"##;
    // Each anchor's address, then its marks (link, external, prefetch, ...).
    let read = "Object.fromEntries([...document.querySelectorAll('main a')].map((a, i) => [a.id || (a.className.split(' ')[0] + i), [a.getAttribute('href'), ...[['data-krate-link', 'link'], ['data-krate-external', 'external'], ['data-krate-no-base', 'no-base'], ['data-prefetch', 'prefetch'], ['data-krate-replace', 'replace'], ['data-krate-scroll', 'scroll']].filter(([n]) => a.hasAttribute(n)).map(([, n]) => n)].join(' ')]))";
    let fetched = "performance.getEntriesByType('resource').map((e) => new URL(e.name).pathname).filter((p) => p.includes('/item/b/'))";
    for base in ["", "/site"] {
        let index = page.replace("BASE", base);
        let two = "import { createSignal } from '@krate/runtime';\nexport default function Two() { const [n] = createSignal(2); return <main><h1>Two {n()}</h1><Link id=\"home\" href=\"/\">home</Link></main>; }\n";
        let item = "export default function Item() { return <main><h1>Item</h1></main>; }\nexport const generateStaticParams = () => ['1', '2', 'a', 'b'].map((id) => ({ id }));\n";
        let result = run_under(
            base,
            &[
                ("src/pages/index.tsx", &index),
                ("src/pages/two.tsx", two),
                ("src/pages/item/[id].tsx", item),
            ],
            json!([[
                "/",
                [
                    [
                        "eval",
                        format!(
                            "fetch(location.href).then((r) => r.text()).then((t) => {{ const document = new DOMParser().parseFromString(t, 'text/html'); return {read}; }})"
                        )
                    ],
                    ["eval", read],
                    ["until", ROUTER],
                    ["click", "#next"],
                    ["eval", read],
                    ["eval", "document.querySelector('#live').className"],
                    ["hover", "#row-b"],
                    ["until", format!("{fetched}.length")],
                    ["eval", fetched],
                    ["eval", "window.kept = 1"],
                    ["click", "#new"],
                    ["until", "document.querySelector('#home')"],
                    [
                        "eval",
                        "[location.pathname, document.querySelector('h1')?.textContent, window.kept].join()"
                    ],
                    ["click", "#home"],
                    ["until", "document.querySelector('#next')"],
                    ["eval", "[location.pathname, window.kept].join()"],
                ]
            ]]),
        );
        let Some(result) = result else { return };
        let page = &result["/"];
        assert_eq!(page["errors"], json!([]), "base {base:?}: {page:#}");
        let reads = page["reads"].as_array().unwrap();
        let link = |id: &str, href: &str, marks: &str| {
            (id.to_owned(), Value::from(format!("{href} {marks}").trim()))
        };
        let on_site = |id: &str, path: &str, marks: &str| link(id, &format!("{base}{path}"), marks);
        let expected = |item: &str| {
            serde_json::Map::from_iter([
                on_site("plain", "/two/", "link prefetch"),
                on_site("based", "/two/", "link prefetch"),
                on_site("live", &format!("/item/{item}/"), "link prefetch"),
                on_site("options", "/two/", "link replace scroll"),
                link("outside", "/other-app/", "external no-base"),
                link("http", "https://example.com/x", "external"),
                link("hash", "#part", "external"),
                link("mail", "mailto:a@example.com", "external"),
                on_site("file", "/file.txt", "external"),
                on_site("tab", "/two/", "external"),
                on_site("button", "/two/", "link"),
                on_site("card", "/two/", "link"),
                on_site("krate-breadcrumb-link12", "/two/", "link"),
                on_site("row-a", "/item/a/", "link prefetch"),
            ])
        };
        let without_pages = |v: &Value| {
            let mut m = v.as_object().unwrap().clone();
            let pages: Vec<Value> = m
                .iter()
                .filter(|(k, _)| k.starts_with("krate-pagination"))
                .map(|(_, v)| v.clone())
                .collect();
            assert_eq!(pages.len(), 5, "{m:#?}");
            for p in pages {
                let p = p.as_str().unwrap().to_owned();
                assert!(
                    p.starts_with(&format!("{base}/two/")) && p.ends_with(" link"),
                    "{p}"
                );
            }
            m.retain(|k, _| !k.starts_with("krate-pagination"));
            Value::Object(m)
        };
        let first = Value::Object(expected("1"));
        assert_eq!(without_pages(&reads[1]), first, "built, base {base:?}");
        assert_eq!(without_pages(&reads[2]), first, "hydrated, base {base:?}");
        let mut later = expected("2");
        later.extend([
            on_site("row-b", "/item/b/", "link prefetch"),
            on_site("new", "/two/", "link prefetch"),
            on_site("new-button", "/two/", "link"),
        ]);
        assert_eq!(
            without_pages(&reads[3]),
            Value::Object(later),
            "changed, base {base:?}"
        );
        assert_eq!(reads[4], "later");
        assert_eq!(reads[5][0], format!("{base}/item/b/"), "prefetch");
        assert_eq!(reads[7], format!("{base}/two/,Two 2,1"));
        assert_eq!(reads[8], format!("{base}/,1"));
    }
}

/// The active link's marks on links the server did not write: one behind a
/// button, one whose address changes, one in a Preact island, and those of an
/// island that stays mounted across a navigation.
#[test]
fn links_made_in_the_browser_are_marked() {
    let layout = r#"import { createSignal } from '@krate/runtime';
import Menu from '../components/Menu';
export default function Layout({ children }: any) {
  const [open, setOpen] = createSignal(false);
  const [to, setTo] = createSignal('/');
  return <div><button id="open" onClick={() => { setOpen(true); setTo('/docs/a/'); }}>open</button>
    <Link id="moving" href={to()}>moving</Link>
    {open() && <nav><Link id="docs" href="/docs/">docs</Link><Link id="a" href="/docs/a/">a</Link><Link id="b" href="/docs/b/">b</Link><Link id="own" href="/docs/a/" aria-current="step">own</Link><Link id="root-link" href="/">root</Link></nav>}
    <Menu />{children}</div>;
}
"#;
    let menu = "'use client';\nimport { useState } from 'react';\nimport { Tag } from 'ui-tag';\nexport default function Menu() { const [on, set] = useState(false); return <p><button id=\"menu\" onClick={() => set(true)}>menu</button>{on ? <Link id=\"late\" href=\"/docs/a/\"><Tag /></Link> : null}</p>; }\n";
    let page = |name: &str| {
        format!(
            "export default function P() {{ return <main><h1>{name}</h1><Link id=\"go\" href=\"/docs/b/\">go</Link></main>; }}\n"
        )
    };
    let read = "Object.fromEntries([...document.querySelectorAll('a[id]')].map((a) => [a.id, [a.getAttribute('aria-current'), a.getAttribute('data-krate-active')].join(' ').trim()]))";
    let result = run_under(
        "/site",
        &[
            (
                "node_modules/ui-tag/package.json",
                r#"{"name":"ui-tag","version":"1.0.0","main":"index.js","peerDependencies":{"react":"*"}}"#,
            ),
            (
                "node_modules/ui-tag/index.js",
                "import * as React from 'react';\nexport function Tag() { return React.createElement('i', null, 'late'); }\n",
            ),
            ("src/components/Menu.tsx", menu),
            ("src/pages/_layout.tsx", layout),
            ("src/pages/index.tsx", &page("Home")),
            ("src/pages/docs/a.tsx", &page("A")),
            ("src/pages/docs/b.tsx", &page("B")),
        ],
        json!([[
            "/docs/a/",
            [
                ["until", ROUTER],
                ["click", "#open"],
                ["click", "#menu"],
                [
                    "until",
                    "document.querySelector('#late') && document.querySelector('#docs')"
                ],
                ["eval", read],
                ["eval", "window.kept = document.querySelector('#late'), 1"],
                ["click", "#go"],
                ["until", "document.querySelector('h1').textContent === 'B'"],
                ["eval", read],
            ]
        ]]),
    );
    let Some(result) = result else { return };
    let page = &result["/docs/a/"];
    assert_eq!(page["errors"], json!([]), "{page:#}");
    assert_eq!(
        page["reads"][1],
        json!({
            "moving": "page exact", "docs": "segment", "a": "page exact", "b": "",
            "own": "step exact", "root-link": "", "late": "page exact", "go": "",
        }),
    );
    let after = &page["reads"][3];
    assert_eq!(after["go"], "page exact", "{after:#}");
    for (id, want) in [
        ("late", ""),
        ("a", ""),
        ("moving", ""),
        ("b", "page exact"),
        ("own", "step"),
    ] {
        // Whether the layout's own state survives is the router's business.
        if let Some(got) = after.get(id) {
            assert_eq!(got, want, "{id}: {after:#}");
        }
    }
}
