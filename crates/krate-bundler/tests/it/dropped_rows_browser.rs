//! What a list, a condition or a boundary drops does not run once more
//! with the new state (KRATE_BROWSER, or Chromium under
//! KRATE_REQUIRE_E2E=1). An `error.tsx` above the page would take such an
//! error for the page's own and replace it.

use crate::common::*;
use crate::react::{browser, smoke};

const PAGE: &str = r#"import { createEffect, createMemo, createSignal } from '@krate/runtime';
import { Fragment, Suspense, lazy } from 'react';
const Late = lazy(() => import('../late'));
const ALL = [{ id: 'a', g: 'x' }, { id: 'b', g: 'x' }, { id: 'c', g: 'y' }, { id: 'd', g: 'z' }];
const count = (name: string) => { performance.mark(name); return ''; };
function Name(props: { id: string; before: string }) {
  const both = createMemo(() => props.before + '>' + props.id);
  createEffect(() => { count('effect ' + both()); });
  return <i title={props.before}>{both()}</i>;
}
export default function Page() {
  const [q, setQ] = createSignal('');
  const [user, setUser] = createSignal<{ name: { first: string } } | null>({ name: { first: 'ann' } });
  const rows = createMemo(() => ALL.filter((r) => !q() || q().includes(r.id)).sort((a, b) => q().indexOf(a.id) - q().indexOf(b.id)));
  const groups = createMemo(() => rows().map((r) => ({ id: r.id, items: rows() })));
  const signedIn = createMemo(() => user() !== null);
  createEffect(() => { if (q() === 'gone') setUser(null); });
  return <main>
    <ul id="list">{rows().map((r, i) => <li key={r.id} {...{ 'data-before': i > 0 ? rows()[i - 1].id : '-' }}>
      {i === 0 || rows()[i - 1].g !== r.g ? <b>{r.g}</b> : null}
      <span title={i > 0 ? rows()[i - 1].id : 'first'} style={{ order: i > 0 ? rows()[i - 1].id.length : 0 }}>{r.id}{i > 0 ? rows()[i - 1].id : '-'}</span>
      <Name id={r.id} before={i > 0 ? rows()[i - 1].id : '-'} />
    </li>)}</ul>
    <div id="nested">{groups().map((g, gi) => <p key={g.id}>{groups()[gi].items.map((r, i) => <Fragment key={r.id}>{i > 0 ? groups()[gi].items[i - 1].id : '-'}{r.id} </Fragment>)}</p>)}</div>
    <div id="user">{signedIn() ? <Name id={user()!.name.first} before={q()} /> : null}</div>
    <div id="keyed"><Fragment key={q()}>{user() ? <em>{user()!.name.first}</em> : 'nobody'}</Fragment></div>
    <div id="lazy">{user() ? <Suspense fallback={<u>{user()!.name.first} soon</u>}><Late name={user()!.name.first} /></Suspense> : null}</div>
    <button id="one" onClick={() => setQ('c')}>one</button>
    <button id="back" onClick={() => setQ('dba')}>back</button>
    <button id="none" onClick={() => setQ('gone')}>none</button>
    <button id="all" onClick={() => { setUser({ name: { first: 'bob' } }); setQ(''); }}>all</button>
  </main>;
}
"#;

#[test]
fn what_an_update_drops_does_not_run_again() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let root = project("dropped-rows");
    write(
        &root,
        "package.json",
        r#"{"name":"rows-fixture","private":true,"type":"module"}"#,
    );
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    write(
        &root,
        "src/late.tsx",
        "export default function Late(props: { name: string }) { return <s title={props.name.toUpperCase()}>{props.name}</s>; }\n",
    );
    write(
        &root,
        "src/pages/error.tsx",
        "export default function Failed({ error }: { error: Error }) { return <h1>failed: {error.message}</h1>; }\n",
    );
    write(&root, "src/pages/index.tsx", PAGE);
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let look = "['#list', '#nested', '#user', '#keyed', '#lazy'].map((s) => document.querySelector(s).textContent).join('|')";
    let attrs = "[...document.querySelectorAll('#list li')].map((e) => e.dataset.before + e.querySelector('span').title + e.querySelector('i').title).join()";
    let ran = "(() => { const n = performance.getEntriesByType('mark').map((m) => m.name).filter((n) => n.startsWith('effect ')); performance.clearMarks(); return n.sort().join(); })()";
    let step = |id: &str, dom: String, titles: &str| {
        vec![
            serde_json::json!({ "click": id }),
            serde_json::json!({ "eval": look, "is": dom }),
            serde_json::json!({ "eval": attrs, "is": titles }),
        ]
    };
    let ran_once = |effects: String| serde_json::json!({ "eval": ran, "is": effects });
    let all = |name: &str| {
        format!(
            "xa-->abaa>bycbb>czdcc>d|{}|>{name}|{name}|{name}",
            "-a ab bc cd ".repeat(4)
        )
    };
    let all_ran = |name: &str| {
        ran_once(format!(
            "effect ->a,effect >{name},effect a>b,effect b>c,effect c>d"
        ))
    };
    let mut steps = vec![
        serde_json::json!({ "text": "#lazy", "is": "ann" }),
        serde_json::json!({ "eval": look, "is": all("ann") }),
        all_ran("ann"),
    ];
    // Twice: the first update changes the order in which effects subscribed.
    for name in ["ann", "bob"] {
        steps.extend(step(
            "#one",
            format!("yc-->c|-c |c>{name}|{name}|{name}"),
            "-first-",
        ));
        steps.push(ran_once(format!("effect ->c,effect c>{name}")));
        steps.extend(step(
            "#back",
            format!(
                "zd-->dxbdd>babb>a|{}|dba>{name}|{name}|{name}",
                "-d db ba ".repeat(3)
            ),
            "-first-,ddd,bbb",
        ));
        steps.push(ran_once(format!(
            "effect ->d,effect b>a,effect d>b,effect dba>{name}"
        )));
        steps.extend(step("#none", "|||nobody|".to_owned(), ""));
        steps.push(serde_json::json!({ "eval": "performance.clearMarks(), 0", "is": 0 }));
        steps.extend(step("#all", all("bob"), "-first-,aaa,bbb,ccc"));
        steps.push(all_ran("bob"));
    }
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": steps }]),
    );
    // The lazy component renders again once its code is there, so the page is
    // not checked for nodes that hydration made.
    for key in ["errors", "failures"] {
        assert_eq!(r["/"][key], serde_json::json!([]), "{key}");
    }
}
