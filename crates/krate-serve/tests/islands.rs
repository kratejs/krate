//! Islands of an async page rendered per request: the server bundle
//! carries the Krate and Preact islands and their renderers, so each request's
//! hosts come with server markup (`data-ssr`), and in a browser
//! (`KRATE_BROWSER`) the islands hydrate that markup.

mod common;

use std::path::Path;

use common::*;
use hyper::StatusCode;

fn project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name":"live-islands","private":true,"type":"module"}"#,
    );
    write(
        root,
        "node_modules/ui-lib/package.json",
        r#"{"name":"ui-lib","version":"1.0.0","main":"index.js"}"#,
    );
    write(
        root,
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
        root,
        "src/components/Counter.tsx",
        r#"import { createSignal } from '@krate/runtime';
export function Counter({ start, children }: { start: number; children?: unknown }) {
  const [n, setN] = createSignal(start);
  const [open, setOpen] = createSignal(true);
  return <section>
    <button id="count" onClick={() => setN(n() + 1)}>{'count ' + n()}</button>
    <button id="fold" onClick={() => setOpen(!open())}>fold</button>
    {open() ? <div id="kids">{children}</div> : null}
  </section>;
}
"#,
    );
    write(
        root,
        "src/pages/live.tsx",
        r#"import { Badge, Stepper } from 'ui-lib';
import { Counter } from '../components/Counter';
import { headers } from '@krate/runtime/server';
export const dynamic = 'force-dynamic';
async function Note({ n }: { n: number }) { await Promise.resolve(); return <p id="note">note {n}</p>; }
export default async function Live() {
  const h = await headers();
  const n = Number(h.get('x-start') || '7');
  return <main><h1>Live</h1><Badge id="badge" label={'start ' + n} /><Stepper id="stepper" start={n} />
    <Counter start={n}><Note n={n} /><Stepper id="inner" start={n} /></Counter></main>;
}
"#,
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn request_time_islands_render_on_the_server_and_hydrate() {
    if !prerequisites() {
        return;
    }
    let root =
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-live-islands");
    let _ = std::fs::remove_dir_all(&root);
    project(&root);
    #[cfg(unix)]
    for (name, target) in [
        ("@krate/runtime", repo().join("packages/runtime")),
        ("preact", repo().join("examples/node_modules/preact")),
    ] {
        let link = root.join("node_modules").join(name);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target.canonicalize().unwrap(), link).unwrap();
    }
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);

    let s = Running::start(&root).await;
    let r = get(&s.url("/live/"), &[("x-start", "41")]).await;
    assert_eq!(r.status, StatusCode::OK);
    let t = r.text();
    assert!(
        t.contains("data-ssr=\"\"><span id=\"badge\" class=\"badge\">start 41</span>"),
        "{t}"
    );
    assert!(t.contains("<button id=\"stepper\">step 41</button>"), "{t}");
    // The Krate island is rendered per request too, its server children in
    // its slot with the Preact island in them.
    assert!(t.contains("<button id=\"count\">count 41</button>"), "{t}");
    assert!(
        t.contains(
            "<div id=\"kids\"><krate-children style=\"display:contents\"><p id=\"note\">note 41</p>"
        ),
        "{t}"
    );
    assert!(t.contains("<button id=\"inner\">step 41</button>"), "{t}");

    if let Ok(engines) = std::env::var("KRATE_BROWSER") {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/islands.mjs");
        for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            let o = tokio::process::Command::new("node")
                .arg(&script)
                .arg(format!("http://{}", s.addr))
                .arg(engine)
                .output()
                .await
                .expect("node");
            assert!(
                o.status.success(),
                "{engine}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
            let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
            assert_eq!(v["errors"], serde_json::json!([]), "{v}");
            assert_eq!(v["ssr"], 4, "{v}");
            assert_eq!(v["count"], "count 8", "{v}");
            assert_eq!(v["inner"], "step 9", "{v}");
            assert_eq!(v["badge"], "start 7", "{v}");
            assert_eq!(v["stepper"], "step 8", "{v}");
            assert_eq!(v["kept"], true, "{v}");
        }
    }
    s.stop().await;
}
