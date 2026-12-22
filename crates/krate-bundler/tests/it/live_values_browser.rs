//! Resources in a browser (KRATE_BROWSER, or Chromium under
//! KRATE_REQUIRE_E2E=1): `loading`, `error` and `state` follow the requests
//! wherever a component gets the resource from.

use crate::common::*;
use crate::react::{assert_clean, browser, smoke};

#[test]
fn resource_properties_follow_the_requests() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let root = project("live-values");
    write(
        &root,
        "package.json",
        r#"{"name":"live-fixture","private":true,"type":"module"}"#,
    );
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    write(
        &root,
        "src/load.ts",
        r#"// A request ends when the test marks "finish", not after a time: the
// loading state has to be there when a busy machine gets to look at it.
export const load = (name: string) => (id: unknown) =>
  new Promise<string>((ok, fail) => {
    const start = performance.mark(name).startTime;
    const timer = setInterval(() => {
      if (!performance.getEntriesByName('finish').some((m) => m.startTime > start)) return;
      clearInterval(timer);
      if (name === 'bad') fail(new Error('down'));
      else ok(name + id);
    }, 10);
  });
"#,
    );
    write(
        &root,
        "src/data.ts",
        r#"import { createResource } from '@krate/runtime';
import { load } from './load';
export const [shared, sharedActions] = createResource(1, load('shared'));
export function createItem(name: string) {
  const [item, actions] = createResource(1, load(name));
  return { item, actions };
}
export function useItem(name: string) {
  return createResource(1, load(name));
}
"#,
    );
    write(
        &root,
        "src/more.ts",
        "export { shared as again } from './data';\nexport * from './data';\n",
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createEffect, createMemo, createResource, createSignal } from '@krate/runtime';
import { load } from '../load';
import { again, createItem, useItem } from '../more';
function Show(props: { id: string; r: any; busy: boolean }) {
  return <p id={props.id}>{props.r.loading ? 'loading' : props.r()} {String(props.busy)}</p>;
}
function Hook() {
  const [r] = useItem('hook');
  return <p id="hook">{r.loading ? 'loading' : r()}</p>;
}
export default function Page() {
  const [id, setId] = createSignal(1);
  const [r, { refetch }] = createResource(1, load('page'));
  const [bad] = createResource(1, load('bad'));
  const [keyed] = createResource(() => id(), load('keyed'));
  const res = createResource(1, load('whole'));
  const alias = res[0];
  const { state } = alias;
  const { item } = createItem('made');
  const label = createMemo(() => (r.loading ? 'busy' : 'idle'));
  createEffect(() => { performance.mark('is ' + r.state); });
  return (
    <main>
      <p id="text" class={r.loading ? 'on' : 'off'} title={`busy ${r.loading}`}>{r.loading ? 'loading' : r()}</p>
      <p id="and">{r.loading && 'wait'}</p>
      <p id="error">{bad.error ? (bad.error as Error).message : 'fine'}</p>
      <p id="keyed">{keyed.loading ? 'loading' : keyed()}</p>
      <p id="alias">{res[0].loading ? 'loading' : alias()} {alias.state} {state}</p>
      <p id="made">{item.loading ? 'loading' : item()}</p>
      <p id="shared">{again.loading ? 'loading' : again()}</p>
      <p id="label">{label()}</p>
      <Show id="prop" r={r} busy={r.loading} />
      <Hook />
      <button id="refetch" onClick={() => { if (!r.loading) refetch(); }}>refetch</button>
      <button id="next" onClick={() => setId(id() + 1)}>next</button>
    </main>
  );
}
"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = std::fs::read_to_string(cfg.out_dir.join("index.html")).unwrap();
    for want in [
        r#"<p id="text" class="on" title="busy true">loading</p>"#,
        r#"<p id="and">wait</p>"#,
        r#"<p id="error">fine</p>"#,
        r#"<p id="shared">loading</p>"#,
        r#"<p id="hook">loading</p>"#,
    ] {
        assert!(html.contains(want), "missing {want} in {html}");
    }
    let all = "Array.from(document.querySelectorAll('main p'), (e) => e.id + '=' + e.textContent.trim()).join('; ')";
    let page =
        "[document.querySelector('#text').className, document.querySelector('#text').title].join()";
    let marks = |kind: &str| {
        format!(
            "performance.getEntriesByType('mark').map((m) => m.name).filter((n) => n !== 'finish' && {kind}n.startsWith('is ')).join()"
        )
    };
    let finish = serde_json::json!({ "eval": "performance.mark('finish'), 0", "is": 0 });
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "eval": page, "is": "on,busy true" },
            finish,
            { "text": "#text", "is": "page1" },
            { "text": "#hook", "is": "hook1" },
            { "eval": all, "is": "text=page1; and=; error=down; keyed=keyed1; alias=whole1 ready ready; made=made1; shared=shared1; label=idle; prop=page1 false; hook=hook1" },
            { "eval": page, "is": "off,busy false" },
            { "click": "#refetch" },
            { "text": "#text", "is": "loading" },
            { "eval": page, "is": "on,busy true" },
            { "eval": all, "is": "text=loading; and=wait; error=down; keyed=keyed1; alias=whole1 ready ready; made=made1; shared=shared1; label=busy; prop=loading true; hook=hook1" },
            finish,
            { "text": "#prop", "is": "page1 false" },
            { "click": "#next" },
            { "text": "#keyed", "is": "loading" },
            finish,
            { "text": "#keyed", "is": "keyed2" },
            { "eval": marks(""), "is": "is loading,is ready,is refreshing,is ready" },
            // The components made no resource twice.
            { "eval": format!("{}.split(',').sort().join()", marks("!")), "is": "bad,hook,keyed,keyed,made,page,page,shared,whole" },
        ]}]),
    );
    assert_clean(&r);
}
