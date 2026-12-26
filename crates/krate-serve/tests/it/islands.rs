//! Islands of an async page rendered per request: the server bundle
//! carries the Krate and Preact islands and their renderers, so each request's
//! hosts come with server markup (`data-ssr`), and in a browser
//! (`KRATE_BROWSER`) the islands hydrate that markup.

use std::path::Path;

use crate::common::*;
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
    for (name, target) in [
        ("@krate/runtime", repo().join("packages/runtime")),
        ("preact", repo().join("examples/node_modules/preact")),
    ] {
        let link = root.join("node_modules").join(name);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        krate_diag::paths::link_dir(krate_diag::paths::canonicalize(&target).unwrap(), link)
            .unwrap();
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

/// Go's TestBrowserKeyedIslandsKeepStateAcrossRefresh: a server page
/// renders one keyed client card per row; a card hides itself, then calls
/// an action that deletes its row (a cookie) and router.refresh(). The
/// refresh pairs the cards by key, so a card never takes the state of the
/// row before it. The page reads cookies(), so it renders per request.
#[tokio::test(flavor = "multi_thread")]
async fn keyed_islands_keep_their_state_across_a_refresh() {
    if !prerequisites() {
        return;
    }
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        return;
    };
    let root = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-keyed");
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "package.json",
        r#"{"name":"keyed","private":true,"type":"module"}"#,
    );
    write(
        &root,
        "src/actions/rows.ts",
        r#""use server";
import { cookies } from "@krate/runtime/server";
export async function deleteRow(id: string) {
  const jar = await cookies();
  const gone = (jar.get("gone")?.value ?? "").split(".").filter(Boolean);
  jar.set("gone", [...gone, id].join("."));
  return true;
}
"#,
    );
    write(
        &root,
        "src/components/row-card.tsx",
        r#""use client";
import { useState } from "react";
import { useRouter } from "@krate/runtime";
import { deleteRow } from "../actions/rows";
export function RowCard({ id }: { id: string }) {
  const router = useRouter();
  const [hidden, setHidden] = useState(false);
  if (hidden) return null;
  return (
    <article class="card" data-id={id}>
      {id}
      <button class="del" onClick={async () => { setHidden(true); if (await deleteRow(id)) router.refresh(); else setHidden(false); }}>delete</button>
      <button class="hide" onClick={() => setHidden(true)}>hide me</button>
    </article>
  );
}
"#,
    );
    write(
        &root,
        "src/pages/rows.tsx",
        r#"import { cookies } from "@krate/runtime/server";
import { RowCard } from "../components/row-card";
export default async function Rows() {
  const gone = ((await cookies()).get("gone")?.value ?? "").split(".");
  const rows = ["a", "b", "c"].filter((r) => !gone.includes(r));
  return <main><p id="count">{rows.length}</p><section id="list">{rows.map((r) => <RowCard key={r} id={r} />)}</section></main>;
}"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { useState } from "react";
export default function Home() {
  const [n, setN] = useState(0);
  return <button id="count" onClick={() => setN(n + 1)}>{n}</button>;
}"#,
    );
    {
        let link = root.join("node_modules/@krate/runtime");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        krate_diag::paths::link_dir(
            krate_diag::paths::canonicalize(repo().join("packages/runtime")).unwrap(),
            link,
        )
        .unwrap();
    }
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);

    let s = Running::start(&root).await;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/keyed.mjs");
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
        let want = serde_json::json!({
            "load": { "count": "3", "shown": ["a", "b", "c"] },
            // c hides itself: only its own state changes.
            "hide-c": { "count": "3", "shown": ["a", "b"] },
            // Deleting the first row: b keeps its state, c stays hidden.
            "delete-a": { "count": "2", "shown": ["b"] },
            "delete-b": { "count": "1", "shown": [] },
            // A reload shows c again (the server still has it).
            "reload": { "count": "1", "shown": ["c"] },
            "delete-c": { "count": "0", "shown": [] },
        });
        assert_eq!(v["steps"], want, "{engine}: {v}");
    }
    s.stop().await;
}

/// Copies a fixture directory of tests/fixtures into `to`.
fn copy_fixture(name: &str, to: &Path) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let mut stack = vec![from.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p
                    .strip_prefix(&from)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                write(to, &rel, &std::fs::read_to_string(&p).unwrap());
            }
        }
    }
}

/// Go's TestBrowserKeptProviderSlotChangesShape: a layout's Krate client
/// components (a frame with state, a context provider with request props)
/// stay mounted while the server children in their slots change shape
/// across navigations, back and forward, router.refresh() and the refresh
/// after an action; the islands in the slots mount and unmount with their
/// pages, see the provider's context, and leave no portal behind.
#[tokio::test(flavor = "multi_thread")]
async fn kept_providers_take_new_server_children() {
    if !prerequisites() {
        return;
    }
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        return;
    };
    let root = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-slotswap");
    let _ = std::fs::remove_dir_all(&root);
    copy_fixture("slotswap", &root);
    {
        let oracle = repo().join("packages/react-oracle/node_modules");
        link_packages(
            &root,
            &[
                ("@krate/runtime", repo().join("packages/runtime")),
                ("react", oracle.join("react")),
                ("react-dom", oracle.join("react-dom")),
            ],
        );
    }
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);

    let s = Running::start(&root).await;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/slotswap.mjs");
    // Per step: text in <main>, text not in it, islands mounted, islands
    // unmounted, portals, and whether the provider is mounted.
    type Want = (
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
        u64,
        bool,
    );
    let wants: &[(&str, Want)] = &[
        (
            "a",
            (
                &["Modules page", "ws-test@0"],
                &["Brand page"],
                &["x", "bwp"],
                &[],
                1,
                true,
            ),
        ),
        (
            "b",
            (
                &["Brand page", "ws-test@0"],
                &["Modules page"],
                &["y", "bwp"],
                &["x"],
                0,
                true,
            ),
        ),
        (
            "back",
            (
                &["Modules page"],
                &["Brand page"],
                &["x", "bwp"],
                &["y"],
                1,
                true,
            ),
        ),
        (
            "forward",
            (
                &["Brand page"],
                &["Modules page"],
                &["y", "bwp"],
                &["x"],
                0,
                true,
            ),
        ),
        // router.refresh(): the provider's props change and its slot changes shape.
        (
            "refresh",
            (
                &["Brand page", "ws-test@1", "save"],
                &["Modules page"],
                &["y", "z", "bwp"],
                &["x"],
                0,
                true,
            ),
        ),
        // The refresh after a server action.
        (
            "action",
            (
                &["Brand page saved", "ws-test@2"],
                &["Modules page", "modules"],
                &["z", "bwp"],
                &["x", "y"],
                0,
                true,
            ),
        ),
        (
            "list",
            (
                &["Module list", "ws-test@2"],
                &["Brand page", "Module detail"],
                &["w", "bwp"],
                &["x", "y", "z"],
                0,
                true,
            ),
        ),
        (
            "detail",
            (
                &["Module detail", "base ws-test@2"],
                &["Module list"],
                &["v", "bwp"],
                &["w"],
                0,
                true,
            ),
        ),
        (
            "list2",
            (
                &["Module list"],
                &["Module detail"],
                &["w", "bwp"],
                &["v"],
                0,
                true,
            ),
        ),
        (
            "detail2",
            (
                &["Module detail"],
                &["Module list"],
                &["v", "bwp"],
                &["w"],
                0,
                true,
            ),
        ),
        // Leaving the bot section: the provider goes, ShellFrame stays.
        (
            "c",
            (
                &["Settings page"],
                &["Module detail"],
                &[],
                &["v", "w", "bwp"],
                0,
                false,
            ),
        ),
    ];
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let expected: serde_json::Map<_, _> = wants
            .iter()
            .map(|(name, (has, not, mounted, unmounted, portals, _))| {
                let want = serde_json::json!({ "has": has, "not": not, "mounted": mounted, "unmounted": unmounted, "portals": portals });
                (name.to_string(), want)
            })
            .collect();
        let o = tokio::process::Command::new("node")
            .arg(&script)
            .arg(format!("http://{}", s.addr))
            .arg(engine)
            .arg(serde_json::Value::Object(expected).to_string())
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
        assert_eq!(
            v["order"].as_array().map(Vec::len),
            Some(wants.len()),
            "{v}"
        );
        for (name, (has, not, mounted, unmounted, portals, bwp)) in wants {
            let st = &v["steps"][name];
            let main = st["main"].as_str().unwrap_or_default();
            for t in *has {
                assert!(
                    main.contains(t),
                    "{engine} {name}: {t:?} missing from {main:?}"
                );
            }
            for t in *not {
                assert!(
                    !main.contains(t),
                    "{engine} {name}: {t:?} must be gone from {main:?}"
                );
            }
            for k in *mounted {
                assert_eq!(st["status"][k], "mounted", "{engine} {name}: {k}: {st}");
            }
            for k in *unmounted {
                assert!(st["status"][k] != "mounted", "{engine} {name}: {k}: {st}");
            }
            assert_eq!(
                st["status"]["bwp"] == "mounted",
                *bwp,
                "{engine} {name}: {st}"
            );
            assert_eq!(st["portals"], *portals, "{engine} {name}: {st}");
            assert_eq!(
                st["bump"], "bump 2",
                "{engine} {name}: ShellFrame keeps its state: {st}"
            );
            assert_eq!(
                st["sameBump"], true,
                "{engine} {name}: ShellFrame keeps its node: {st}"
            );
        }
    }
    s.stop().await;
}

/// fake-canvas, a renderer built on react-reconciler (the same package as
/// krate-bundler's tests): a component that uses it runs on real React.
pub const FAKE_CANVAS: &str = r#"
import React from 'react';
import Reconciler from 'react-reconciler';
import { DefaultEventPriority } from 'react-reconciler/constants.js';
let priority = DefaultEventPriority;
const host = {
  supportsMutation: true, supportsPersistence: false, supportsHydration: false,
  isPrimaryRenderer: true, noTimeout: -1, scheduleTimeout: setTimeout, cancelTimeout: clearTimeout,
  supportsMicrotasks: true, scheduleMicrotask: queueMicrotask,
  createInstance(type, props) { return { type, props, children: [] }; },
  createTextInstance(text) { return { type: 'text', props: { text }, children: [] }; },
  appendInitialChild(p, c) { p.children.push(c); }, appendChild(p, c) { p.children.push(c); },
  appendChildToContainer(p, c) { p.children.push(c); },
  insertBefore(p, c, b) { p.children.splice(p.children.indexOf(b), 0, c); },
  insertInContainerBefore(p, c, b) { p.children.splice(p.children.indexOf(b), 0, c); },
  removeChild(p, c) { p.children.splice(p.children.indexOf(c), 1); },
  removeChildFromContainer(p, c) { p.children.splice(p.children.indexOf(c), 1); },
  clearContainer(p) { p.children = []; }, finalizeInitialChildren() { return false; },
  commitUpdate(i, t, o, n) { i.props = n; }, commitTextUpdate(i, o, n) { i.props = { text: n }; },
  shouldSetTextContent() { return false; }, getRootHostContext() { return {}; }, getChildHostContext(c) { return c; },
  getPublicInstance(i) { return i; }, prepareForCommit() { return null; }, resetAfterCommit(c) { c.draw(); },
  preparePortalMount() {}, detachDeletedInstance() {}, getInstanceFromNode() { return null; },
  beforeActiveInstanceBlur() {}, afterActiveInstanceBlur() {}, prepareScopeUpdate() {}, getInstanceFromScope() { return null; },
  setCurrentUpdatePriority(p) { priority = p; }, getCurrentUpdatePriority() { return priority; },
  resolveUpdatePriority() { return priority || DefaultEventPriority; },
  trackSchedulerEvent() {}, resolveEventType() { return null; }, resolveEventTimeStamp() { return -1.1; },
  shouldAttemptEagerTransition() { return false; }, requestPostPaintCallback() {},
  maySuspendCommit() { return false; }, maySuspendCommitOnUpdate() { return false; }, maySuspendCommitInSyncRender() { return false; },
  preloadInstance() { return true; }, startSuspendingCommit() {}, suspendInstance() {}, waitForCommitToBeReady() { return null; },
  NotPendingTransition: null, HostTransitionContext: React.createContext(null), resetFormInstance() {},
  bindToConsole(method, args) { return Function.prototype.bind.apply(console[method], [console].concat(args)); },
};
const reconciler = Reconciler(host);
export const Rect = 'rect';
export function Canvas({ id, width, height, children }) {
  const ref = React.useRef(null);
  const root = React.useRef(null);
  React.useEffect(() => {
    const ctx = ref.current.getContext('2d');
    const container = { children: [], draw() {
      ctx.clearRect(0, 0, width, height);
      for (const c of this.children) if (c.type === 'rect') { ctx.fillStyle = c.props.fill; ctx.fillRect(c.props.x, c.props.y, c.props.w, c.props.h); }
    } };
    root.current = reconciler.createContainer(container, 0, null, false, null, '', console.error, console.error, console.error, null);
    return () => reconciler.updateContainer(null, root.current, null, null);
  }, []);
  React.useEffect(() => { reconciler.updateContainer(children, root.current, null, null); });
  return React.createElement('canvas', { id, ref, width, height });
}
"#;

/// Go's TestBrowserIslandSwapKeepsIslands: router swaps over mounted
/// Preact and real-React islands. The refresh after an action that
/// revalidates keeps the island and its open dialog (one copy); one that
/// closes it through the island's own state; leaving the page unmounts it
/// and its portal. router.replace to the same page with new search params
/// keeps a focused input (no blur, one mount) and shows the new params, in
/// both island kinds and inside the server children of a layout island.
#[tokio::test(flavor = "multi_thread")]
async fn router_swaps_keep_mounted_islands() {
    if !prerequisites() {
        return;
    }
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        return;
    };
    let root = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-swap");
    let _ = std::fs::remove_dir_all(&root);
    copy_fixture("swap", &root);
    write(
        &root,
        "node_modules/fake-canvas/package.json",
        r#"{"name":"fake-canvas","version":"1.0.0","main":"index.js","dependencies":{"react-reconciler":"^0.33.0"},"peerDependencies":{"react":"^19.0.0"}}"#,
    );
    write(&root, "node_modules/fake-canvas/index.js", FAKE_CANVAS);
    {
        let oracle = repo().join("packages/react-oracle/node_modules");
        for (name, target) in [
            ("@krate/runtime", repo().join("packages/runtime")),
            ("preact", repo().join("examples/node_modules/preact")),
            ("radix-ui", repo().join("examples/node_modules/radix-ui")),
            ("react", oracle.join("react")),
            ("react-dom", oracle.join("react-dom")),
            ("react-reconciler", oracle.join("react-reconciler")),
        ] {
            let link = root.join("node_modules").join(name);
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            krate_diag::paths::link_dir(krate_diag::paths::canonicalize(&target).unwrap(), link)
                .unwrap();
        }
    }
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);

    let s = Running::start(&root).await;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/swap.mjs");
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
        for kind in ["preact", "real"] {
            let r = &v[kind];
            let c = &r["create"];
            assert!(
                c["refreshed"] == true
                    && c["same"] == true
                    && c["dialogs"] == 1
                    && c["buttons"] == 1
                    && c["url"] == "/s/1",
                "{engine} {kind}: the action's refresh keeps the island and its open dialog: {c}"
            );
            let rv = &r["revoke"];
            assert!(
                rv["refreshed"] == true
                    && rv["same"] == true
                    && rv["dialogs"] == 0
                    && rv["buttons"] == 1
                    && rv["note"] == "Link revoked",
                "{engine} {kind}: revoke closes the dialog through the island's state: {rv}"
            );
            let t = &r["touch"];
            assert!(
                t["refreshed"] == true
                    && t["same"] == true
                    && t["dialogs"] == 0
                    && t["note"] == "Touched",
                "{engine} {kind}: an action that revalidates the page keeps the island: {t}"
            );
            assert_eq!(
                r["leave"],
                serde_json::json!({ "dialogs": 0, "guards": 0 }),
                "{engine} {kind}"
            );
        }
        assert_eq!(
            v["providers"], 1,
            "{engine}: the layout island mounts once: {v}"
        );
        for kind in ["preactSearch", "realSearch", "nestedSearch"] {
            let r = &v[kind];
            assert!(
                r["same"] == true
                    && r["focused"] == true
                    && r["seen"] == "cvx"
                    && r["server"] == "cvx"
                    && r["value"] == "cvx"
                    && r["mounts"] == 1
                    && r["blurs"] == 0,
                "{engine} {kind}: router.replace keeps the focused input and shows the new params: {r}"
            );
            assert!(
                r["cleared"] == true && r["clearSeen"] == "",
                "{engine} {kind}: {r}"
            );
        }
    }
    s.stop().await;
}

/// Links the packages a fixture's islands use from the workspace.
fn link_packages(root: &Path, links: &[(&str, std::path::PathBuf)]) {
    for (name, target) in links {
        let link = root.join("node_modules").join(name);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        krate_diag::paths::link_dir(krate_diag::paths::canonicalize(&target).unwrap(), link)
            .unwrap();
    }
}

/// Runs a browser script (tests/browser/<script>) against the running
/// server in each engine of KRATE_BROWSER.
async fn run_script(s: &Running, script: &str, engines: &str, env: &[(&str, &str)]) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/browser")
        .join(script);
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let o = tokio::process::Command::new("node")
            .arg(&script)
            .arg(engine)
            .arg(format!("http://{}", s.addr))
            .envs(env.iter().copied())
            .output()
            .await
            .expect("node");
        assert!(
            o.status.success(),
            "{engine}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
    }
}

/// Go's TestBrowserIslandMountInPlace: the server children of a client
/// component (a package's provider in the layout, an element of the
/// component with its own nodes around them, a component that renders
/// them or not) stay in the document while the islands mount: the server
/// nodes are adopted in place, Chromium reports one largest contentful
/// paint, and the nested islands work and see the provider's context. The
/// route where a component suspends while it hydrates (/late/) is not
/// ported yet: a Krate component that throws a promise does not suspend.
#[tokio::test(flavor = "multi_thread")]
async fn islands_mount_their_server_children_in_place() {
    if !prerequisites() {
        return;
    }
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        return;
    };
    let root = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-inplace");
    let _ = std::fs::remove_dir_all(&root);
    copy_fixture("inplace", &root);
    // The provider's package (a real directory: a link would make it a
    // project module).
    for f in ["index.js", "package.json"] {
        let text = std::fs::read_to_string(root.join("kit").join(f)).unwrap();
        write(&root, &format!("node_modules/mode-kit/{f}"), &text);
    }
    // The paragraph's web font, let through after the first paint.
    let font = repo().join("packages/base-docs-theme/src/fonts/jetbrains-mono.woff2");
    std::fs::create_dir_all(root.join("public/fonts")).unwrap();
    std::fs::copy(font, root.join("public/fonts/fx.woff2")).unwrap();
    link_packages(
        &root,
        &[
            ("@krate/runtime", repo().join("packages/runtime")),
            ("preact", repo().join("examples/node_modules/preact")),
        ],
    );
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    let s = Running::start(&root).await;
    // The nested island is rendered on the server inside the provider.
    let r = get(&format!("http://{}/", s.addr), &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    let html = String::from_utf8_lossy(&r.body);
    assert!(
        html.contains(r#"<button id="badge">day:0</button>"#),
        "the nested island renders in the provider's context:\n{html}"
    );
    run_script(&s, "inplace.mjs", &engines, &[("SKIP_LATE", "1")]).await;
}

/// Go's TestBrowserIslandContextFromLayoutProvider: an async layout wraps
/// the page in a client provider (Radix's TooltipProvider and a counter
/// context it owns). A client component in the page's server children and
/// a real React island both open a Radix Tooltip under it and follow the
/// counter.
#[tokio::test(flavor = "multi_thread")]
async fn islands_see_the_context_of_a_layout_provider() {
    if !prerequisites() {
        return;
    }
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        return;
    };
    let root =
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-island-context");
    let _ = std::fs::remove_dir_all(&root);
    copy_fixture("island-context", &root);
    write(
        &root,
        "node_modules/fake-canvas/package.json",
        r#"{"name":"fake-canvas","version":"1.0.0","main":"index.js","dependencies":{"react-reconciler":"^0.33.0"},"peerDependencies":{"react":"^19.0.0"}}"#,
    );
    write(&root, "node_modules/fake-canvas/index.js", FAKE_CANVAS);
    {
        let oracle = repo().join("packages/react-oracle/node_modules");
        link_packages(
            &root,
            &[
                ("@krate/runtime", repo().join("packages/runtime")),
                ("preact", repo().join("examples/node_modules/preact")),
                ("radix-ui", repo().join("examples/node_modules/radix-ui")),
                ("react", oracle.join("react")),
                ("react-dom", oracle.join("react-dom")),
                ("react-reconciler", oracle.join("react-reconciler")),
            ],
        );
    }
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    let s = Running::start(&root).await;
    let r = get(&format!("http://{}/", s.addr), &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    let html = String::from_utf8_lossy(&r.body);
    // The provider renders on the server with the page in its slot. (Go
    // also renders the nested component there, with the provider's value:
    // here it is a Krate island, whose build-time render cannot read a
    // Preact provider's context yet, so it renders in the browser.)
    assert!(
        html.contains(r#"<button id="bump">bump 0</button><!--krate-slot:"#),
        "the provider renders on the server, its server children in place:\n{html}"
    );
    run_script(&s, "island_context.mjs", &engines, &[]).await;
}

/// Two route groups with layouts and error pages of their own, below a
/// client provider and a root error page.
#[tokio::test(flavor = "multi_thread")]
async fn layouts_of_route_groups_navigate() {
    if !prerequisites() {
        return;
    }
    let root = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-layouts");
    let _ = std::fs::remove_dir_all(&root);
    copy_fixture("layouts", &root);
    link_packages(
        &root,
        &[
            ("@krate/runtime", repo().join("packages/runtime")),
            ("preact", repo().join("examples/node_modules/preact")),
            ("radix-ui", repo().join("examples/node_modules/radix-ui")),
        ],
    );
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    let s = Running::start(&root).await;
    let page = async |path: &str| {
        let r = get(&format!("http://{}{path}", s.addr), &[]).await;
        (r.status, String::from_utf8_lossy(&r.body).into_owned())
    };
    // Each page fails with the error page of its group.
    for (path, group) in [("/broken/", "app"), ("/lost/", "site"), ("/plain/", "root")] {
        let (status, html) = page(path).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(html.contains(&format!("{group} error")), "{path}: {html}");
    }
    // A component that only draws is markup, an island in a table a comment.
    let (_, users) = page("/users/").await;
    assert!(
        users.contains(r#"<table id="plain"><tbody><tr><td>ada</td></tr>"#),
        "{users}"
    );
    assert!(
        users.contains(r#"<table id="live"><!--krate-host krate-island "#),
        "{users}"
    );
    // The island renders on the server, with the server snapshot.
    let (_, home) = page("/").await;
    assert!(
        home.contains(r#"<button id="support">server 0</button>"#),
        "{home}"
    );
    if let Ok(engines) = std::env::var("KRATE_BROWSER") {
        run_script(&s, "layouts.mjs", &engines, &[]).await;
    }
    s.stop().await;
}
