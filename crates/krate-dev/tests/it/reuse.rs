//! What builds of one session share is not kept past what it was made of:
//! every kind of edit shows in the document, in its scripts and in its
//! rendered islands.

use crate::common::*;

/// The scripts a document names, and those they name, as one text.
async fn scripts(dev: &Dev, html: &str) -> String {
    let mut all = String::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![html.to_owned()];
    while let Some(text) = pending.pop() {
        for (i, _) in text.match_indices(".js") {
            let start = text[..i].rfind(['"', '\'', '=', '`']).map_or(0, |s| s + 1);
            let name = text[start..i + 3].trim_start_matches("./");
            let url = match name.starts_with('/') {
                true => name.to_owned(),
                false => format!("/assets/{name}"),
            };
            if url.starts_with("/assets/") && seen.insert(url.clone()) {
                let r = get(dev.addr, &url, &[]).await;
                if r.status == 200 {
                    all.push_str(&r.body);
                    pending.push(r.body);
                }
            }
        }
    }
    all
}

struct Site {
    _dir: tempfile::TempDir,
    dev: Dev,
}

impl Site {
    async fn start(files: &[(&str, &str)]) -> Site {
        let dir = project(files);
        let preact = repo().join("examples/node_modules/preact");
        let preact = krate_diag::paths::canonicalize(preact).unwrap();
        krate_diag::paths::link_dir(&preact, dir.path().join("node_modules/preact")).unwrap();
        // The test tells of the changes.
        let never = std::time::Duration::from_secs(24 * 3600);
        let dev = Dev::start_with(dir.path(), |o| o.debounce = never).await;
        Site { _dir: dir, dev }
    }

    async fn changed(&self, files: &[&str]) {
        let paths = files.iter().map(|f| self.dev.root.join(f)).collect();
        self.dev.site.inner().changed(paths, false).await;
    }

    async fn write(&self, file: &str, text: &str) {
        write(&self.dev.root, file, text);
        self.changed(&[file]).await;
    }

    /// The document and scripts of a page.
    async fn page(&self, path: &str) -> (String, String) {
        let r = self.dev.get(path).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        let scripts = scripts(&self.dev, &r.body).await;
        (r.body, scripts)
    }

    /// The bundles and renders reused so far.
    fn reuse(&self) -> (u64, u64) {
        let s = self.dev.site.inner().session.reuse();
        (s.bundle_hits, s.render_hits)
    }
}

const PAGE: &str = "import { Counter } from '../components/Counter';
import { Badge } from '../components/Badge';
import { label } from '../lib/label';
export default function Home() { return <main><h1>page-v1</h1><p>{label}</p><Counter /><Badge /></main>; }
";
const COUNTER: &str = "import { createSignal } from '@krate/runtime';
import { word } from '../lib/word';
export function Counter() { const [n, set] = createSignal(0); return <button onClick={() => set(n() + 1)}>{n() > 0 ? 'clicked-v1' : word}</button>; }
";
const BADGE: &str = "import { useState } from 'react';
import { Tag } from 'fake-lib';
import { word } from '../lib/word';
export function Badge() { const [n] = useState('badge-v1'); return <Tag>{n + ' ' + word}</Tag>; }
";
const PLAIN_BADGE: &str = "export function Badge() { return <i>plain badge</i>; }\n";

fn files() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "node_modules/fake-lib/package.json",
            r#"{"name":"fake-lib","version":"1.0.0","main":"index.js","peerDependencies":{"react":"*"}}"#,
        ),
        (
            "node_modules/fake-lib/index.js",
            "import { jsx } from 'react/jsx-runtime';\nexport function Tag(p) { return jsx('b', { title: 'lib-v1', children: p.children }); }\n",
        ),
        ("src/pages/index.tsx", PAGE),
        (
            "src/pages/about.tsx",
            "import { Counter } from '../components/Counter';\nexport default function About() { return <main><h1>about</h1><Counter /></main>; }\n",
        ),
        ("src/components/Counter.tsx", COUNTER),
        ("src/components/Badge.tsx", BADGE),
        ("src/lib/word.ts", "export const word = 'word-v1';\n"),
        (
            "src/lib/label/index.ts",
            "export const label = 'label-dir';\n",
        ),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edits_show_while_what_they_leave_alone_is_reused() {
    if !prerequisites() {
        return;
    }
    let site = Site::start(&files()).await;
    let (html, js) = site.page("/").await;
    assert!(
        html.contains("page-v1") && html.contains("label-dir"),
        "{html}"
    );
    assert!(html.contains("badge-v1 word-v1"), "rendered island: {html}");
    assert!(js.contains("clicked-v1") && js.contains("badge-v1"), "{js}");
    site.page("/about/").await;
    assert_eq!(site.reuse(), (0, 0));

    // Text of the page: its islands are neither bundled nor rendered.
    site.write("src/pages/index.tsx", &PAGE.replace("page-v1", "page-v2"))
        .await;
    let (html, _) = site.page("/").await;
    assert!(
        html.contains("page-v2") && html.contains("badge-v1 word-v1"),
        "{html}"
    );
    let (bundles, renders) = site.reuse();
    assert!(bundles >= 2 && renders == 1, "{bundles} {renders}");

    // A client component, on both pages that have it.
    let counter = COUNTER.replace("clicked-v1", "clicked-v2");
    site.write("src/components/Counter.tsx", &counter).await;
    for path in ["/", "/about/"] {
        let (_, js) = site.page(path).await;
        assert!(
            js.contains("clicked-v2") && !js.contains("clicked-v1"),
            "{path}: {js}"
        );
    }

    // An island.
    let badge = BADGE.replace("badge-v1", "badge-v2");
    site.write("src/components/Badge.tsx", &badge).await;
    let (html, js) = site.page("/").await;
    assert!(html.contains("badge-v2 word-v1"), "{html}");
    assert!(js.contains("badge-v2") && !js.contains("badge-v1"), "{js}");

    // A module that the island and the client component import.
    site.write("src/lib/word.ts", "export const word = 'word-v2';\n")
        .await;
    for path in ["/", "/about/"] {
        let (html, js) = site.page(path).await;
        assert!(
            html.contains("word-v2") && !html.contains("word-v1"),
            "{path}: {html}"
        );
        assert!(
            js.contains("word-v2") && !js.contains("word-v1"),
            "{path}: {js}"
        );
    }

    // The island turns into a component of the page, and back.
    site.write("src/components/Badge.tsx", PLAIN_BADGE).await;
    let (html, js) = site.page("/").await;
    assert!(
        html.contains("plain badge") && !html.contains("krate-island"),
        "{html}"
    );
    assert!(!js.contains("badge-v2"), "{js}");
    site.write("src/components/Badge.tsx", &badge).await;
    let (html, js) = site.page("/").await;
    assert!(
        html.contains("badge-v2 word-v2") && html.contains("krate-island"),
        "{html}"
    );
    assert!(js.contains("badge-v2"), "{js}");
    site.dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn added_and_removed_files_are_imported_again() {
    if !prerequisites() {
        return;
    }
    let site = Site::start(&files()).await;
    let shows = async |what: &str| {
        let (html, js) = site.page("/").await;
        assert!(html.contains(what), "{what}: {html}");
        assert!(html.contains("badge-v1"), "{html}");
        js
    };
    shows("label-dir").await;
    // A file that wins over the directory, seen by the next edit of the page.
    site.write("src/lib/label.ts", "export const label = 'label-file';\n")
        .await;
    site.write("src/pages/index.tsx", &PAGE.replace("page-v1", "page-v2"))
        .await;
    shows("label-file").await;
    std::fs::remove_file(site.dev.root.join("src/lib/label.ts")).unwrap();
    site.changed(&["src/lib/label.ts"]).await;
    shows("label-dir").await;

    // The same for a module only an island and the scripts load.
    let word = |w: &str| format!("export const word = '{w}';\n");
    let root = &site.dev.root;
    std::fs::remove_file(root.join("src/lib/word.ts")).unwrap();
    site.changed(&["src/lib/word.ts"]).await;
    assert_eq!(site.dev.get("/").await.status, 500);
    site.write("src/lib/word/index.ts", &word("word-dir")).await;
    assert!(shows("badge-v1 word-dir").await.contains("word-dir"));
    site.write("src/lib/word.ts", &word("word-file")).await;
    site.write("src/components/Badge.tsx", &format!("{BADGE}\n"))
        .await;
    assert!(shows("badge-v1 word-file").await.contains("word-file"));

    // Gone while a page builds, and there again before the server is told:
    // the failure is not remembered.
    std::fs::remove_file(root.join("src/lib/word.ts")).unwrap();
    std::fs::remove_dir_all(root.join("src/lib/word")).unwrap();
    site.write("src/components/Counter.tsx", &format!("{COUNTER}\n"))
        .await;
    assert_eq!(site.dev.get("/").await.status, 500);
    site.write("src/lib/word.ts", &word("word-back")).await;
    assert!(shows("badge-v1 word-back").await.contains("word-back"));
    site.dev.stop().await;
}

/// The files of an installed package are not watched: the next build of the
/// page finds what changed in them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edited_package_is_bundled_again() {
    if !prerequisites() {
        return;
    }
    let site = Site::start(&files()).await;
    let lib = "node_modules/fake-lib/index.js";
    let (html, js) = site.page("/").await;
    assert!(html.contains("lib-v1") && js.contains("lib-v1"), "{html}");
    let text = std::fs::read_to_string(site.dev.root.join(lib)).unwrap();
    write(&site.dev.root, lib, &text.replace("lib-v1", "lib-v2"));
    site.write("src/pages/index.tsx", &PAGE.replace("page-v1", "page-v2"))
        .await;
    let (html, js) = site.page("/").await;
    assert!(html.contains("lib-v2") && js.contains("lib-v2"), "{html}");
    site.dev.stop().await;
}
