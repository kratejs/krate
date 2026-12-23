//! Values on a page whose signals the compiler cannot see, in a browser
//! (KRATE_BROWSER, or Chromium under KRATE_REQUIRE_E2E=1): what is not shown
//! to be fixed follows its signal wherever it is written.

use crate::common::*;
use crate::react::{assert_clean, browser, smoke};

/// Ways to make and read a signal that do not say so where they are used.
const STATE: &str = r#"import { createSignal, createMemo, createEffect } from '@krate/runtime';
function shared<T>(key: string, make: () => T): T {
  const all = ((globalThis as any).__shared ||= {});
  if (!(key in all)) all[key] = make();
  return all[key];
}
export const [a, setA] = shared('a', () => createSignal('a0'));
export const store = shared('b', () => { const [v, set] = createSignal('b0'); return { v, set }; });
export const [c, setC] = createSignal('c0');
export const readC = () => c() + '!';
export function readA() { return a() + '!'; }
const pair = createSignal('d0');
export const d = pair[0], setD = pair[1];
export const e = createMemo(() => c() + 'e');
export function make() { return createSignal('f0'); }
export const [f, setF] = make();
export const [list, setList] = shared('list', () => createSignal(['x', 'y']));
export const view = { get text() { return a() + '.'; }, style: () => ({ color: a() === 'a0' ? 'red' : 'blue' }) };
export class Model { get value() { return a() + ':'; } }
export const model = new Model();
export const handlers = { get click() { const now = a(); return () => { document.title = 'clicked ' + now; }; } };
export const attrs = () => ({ title: a(), 'data-c': c() });
export const seen = { effect: '' };
createEffect(() => { seen.effect = a(); if (typeof document !== 'undefined') document.documentElement.dataset.effect = seen.effect; });
export const PREFIX = 'fixed';
export const plain = (n: number) => PREFIX + n;
export function setAll() { setA('a1'); store.set('b1'); setC('c1'); setD('d1'); setF('f1'); setList(['y', 'z', 'w']); }
"#;

const CASES: &str = r#"import { Component, createContext, useContext, useMemo } from 'react';
import { createEffect } from '@krate/runtime';
import * as state from '../state/more';
import { a, store, c, readC, readA, d, e, f, list, view, model, handlers, attrs, plain, setAll } from '../state/more';
const Ctx = createContext('none');
const local = () => c() + '?';
const label = local;
function Shown(props: { text: string; children?: any }) { return <i>{props.text}{props.children}</i>; }
function Spread({ title, ...rest }: any) { return <i {...rest}>{title}</i>; }
function Reader() { const v = useContext(Ctx); return <i>{v}</i>; }
class Old extends Component<{ text: string }> { render() { return <i>{this.props.text}{a()}</i>; } }
function useText() { return a() + '~'; }
function useParts() { return { text: store.v(), n: 1 }; }
function Tracked() {
  const say = a();
  const { v } = store;
  const [first] = list();
  createEffect(() => { document.documentElement.dataset.tracked = say; });
  return <i>{say}{v()}{first}</i>;
}
export default function Cases() {
  const text = useText();
  const { text: part } = useParts();
  const twice = a() + a();
  const memo = useMemo(() => twice + '/', [twice]);
  const early = () => (a() === 'a0' ? 'before' : 'after');
  return (
    <main>
      <p id="a">{a()}</p><p id="aif">{a() === 'a0' ? <b>loading</b> : null}</p><p id="and">{a() === 'a1' && <b>done</b>}</p>
      <p id="aattr" title={a()} class={`k ${a()}`} style={{ color: a() === 'a0' ? 'red' : 'blue' }}>x</p>
      <p id="style" style={view.style()}>x</p><p id="spread" {...attrs()}>x</p>
      <p id="b">{store.v()}</p><p id="c">{c()}</p><p id="readC">{readC()}</p><p id="readA">{readA()}</p>
      <p id="d">{d()}</p><p id="e">{e()}</p><p id="f">{f()}</p><p id="local">{local()}</p><p id="alias">{label()}</p>
      <p id="ns">{state.a()}{state.store.v()}</p><p id="getter">{view.text}</p><p id="instance">{model.value}</p>
      <p id="derived">{twice}{memo}</p><p id="hook">{text}{part}</p><p id="early">{early()}</p>
      <ul id="rows">{list().map((x) => <li key={x}>{x}{a()}</li>)}</ul>
      <ul id="fixed">{['p', 'q'].map((x) => <li key={x}>{x}{a()}</li>)}</ul>
      <ul id="for"><For each={list()}>{(x: string) => <li>{x}</li>}</For></ul>
      <p id="show"><Show when={a() === 'a1'} fallback="off">on</Show></p>
      <p id="prop"><Shown text={a()}>{store.v()}</Shown></p><p id="props"><Spread {...attrs()} id="inner" /></p>
      <p id="context"><Ctx.Provider value={a()}><Reader /></Ctx.Provider></p>
      <p id="class"><Old text={store.v()} /></p><p id="tracked"><Tracked /></p>
      <input id="field" value={a()} readOnly />
      <button id="handler" onClick={handlers.click}>say</button>
      <p id="plain">{plain(1)}</p>
      <button id="go" onClick={setAll}>go</button>
    </main>
  );
}
"#;

#[test]
fn values_follow_signals_the_compiler_cannot_see() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let root = project("live-default");
    write(
        &root,
        "package.json",
        r#"{"name":"live-default","private":true,"type":"module"}"#,
    );
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    write(&root, "src/state/app.ts", STATE);
    write(&root, "src/state/more.ts", "export * from './app';\n");
    write(&root, "src/parts/Cases.tsx", CASES);
    write(
        &root,
        "src/pages/index.tsx",
        "import Cases from '../parts/Cases';\nexport default function Page() { return <Cases />; }\n",
    );
    write(
        &root,
        "src/pages/island.tsx",
        "import Cases from '../parts/Cases';\nexport default async function Page() { await Promise.resolve(); return <div><Cases /></div>; }\n",
    );
    let cfg = config(&root);
    let built = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let missing: Vec<_> = built
        .diagnostics
        .iter()
        // The build does not run classes of a module that writes to objects.
        .filter(|d| d.code.as_str() == "KR8011" && !d.message.contains("model.value"))
        .collect();
    assert!(missing.is_empty(), "{missing:#?}");
    let html = std::fs::read_to_string(cfg.out_dir.join("index.html")).unwrap();
    assert!(html.contains("a0b0"), "{html}");
    let mut steps = Vec::new();
    for after in [false, true] {
        let n = if after { "1" } else { "0" };
        let (color, rows) = if after {
            ("rgb(0, 0, 255)", "yzw")
        } else {
            ("rgb(255, 0, 0)", "xy")
        };
        let each = |xs: &str, n: &str| xs.chars().map(|x| format!("{x}a{n}")).collect::<String>();
        let pick = |a: &'static str, b: &'static str| if after { b } else { a };
        let texts = [
            ("a", format!("a{n}")),
            ("aif", pick("loading", "").to_owned()),
            ("and", pick("", "done").to_owned()),
            ("b", format!("b{n}")),
            ("c", format!("c{n}")),
            ("readC", format!("c{n}!")),
            ("readA", format!("a{n}!")),
            ("d", format!("d{n}")),
            ("e", format!("c{n}e")),
            ("f", format!("f{n}")),
            ("local", format!("c{n}?")),
            ("alias", format!("c{n}?")),
            ("ns", format!("a{n}b{n}")),
            ("getter", format!("a{n}.")),
            ("instance", format!("a{n}:")),
            ("derived", format!("a{n}a{n}a{n}a{n}/")),
            ("hook", format!("a{n}~b{n}")),
            ("early", pick("before", "after").to_owned()),
            ("rows", each(rows, n)),
            ("fixed", each("pq", n)),
            ("for", rows.to_owned()),
            ("show", pick("off", "on").to_owned()),
            ("prop", format!("a{n}b{n}")),
            ("props", format!("a{n}")),
            ("context", format!("a{n}")),
            ("class", format!("b{n}a{n}")),
            ("tracked", format!("a{n}b{n}{}", &rows[..1])),
            ("plain", "fixed1".to_owned()),
        ];
        for (id, text) in texts {
            steps.push(serde_json::json!({ "text": format!("#{id}"), "is": text }));
        }
        let read = format!(
            "(() => {{ const q = (s) => document.querySelector(s), d = document.documentElement.dataset; q('#handler').click(); return [q('#aattr').title, q('#aattr').className, getComputedStyle(q('#aattr')).color, getComputedStyle(q('#style')).color, q('#spread').title, q('#spread').dataset.c, q('#inner').dataset.c, q('#field').value, document.title, d.effect, d.tracked].join('|'); }})()"
        );
        steps.push(serde_json::json!({
            "eval": read,
            "is": format!("a{n}|k a{n}|{color}|{color}|a{n}|c{n}|c{n}|a{n}|clicked a{n}|a{n}|a{n}"),
        }));
        steps.push(serde_json::json!({ "click": "#go" }));
    }
    let pages = serde_json::json!([
        { "path": "/", "steps": steps },
        { "path": "/island/", "steps": steps },
    ]);
    assert_clean(&smoke(&cfg, &browser, pages));
}

/// A module that puts a reader into the fixed data of another one is told,
/// with the line: the components that show the data cannot know.
#[test]
fn a_reader_put_into_fixed_data_of_another_module_is_reported() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("hidden-readers");
    write(
        &root,
        "package.json",
        r#"{"name":"hidden-readers","private":true,"type":"module"}"#,
    );
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    write(
        &root,
        "src/items.ts",
        "export const items: any[] = [{ text: 'one' }];\nexport const log: string[] = ['start'];\nexport const count = { n: 1 } as any;\n",
    );
    write(
        &root,
        "src/extra.ts",
        r#"import { createSignal } from '@krate/runtime';
import { items, log, count } from './items';
export const [name, setName] = createSignal('two');
const shout = () => name().toUpperCase();
items.push({ get text() { return shout(); } });
log.push(name());
log.push('a text');
count.name = name;
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { items, log, count } from '../items';\nimport { setName } from '../extra';\nexport default function Page() { return <main onClick={() => setName('x')}>{items.map((i) => <p>{i.text}</p>)}{log.length}{count.n}</main>; }\n",
    );
    let built = build(&config(&root)).unwrap_or_else(|e| panic!("{e:#?}"));
    let found: Vec<_> = built
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "KR8301")
        .map(|d| (d.line, d.message.split(' ').next().unwrap_or("").to_owned()))
        .collect();
    assert_eq!(
        found,
        [(5, "items".to_owned()), (8, "count".to_owned())],
        "{:#?}",
        built.diagnostics
    );
}
