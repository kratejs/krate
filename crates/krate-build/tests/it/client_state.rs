//! In a browser: what a component keeps while its props change.

use std::path::Path;

use krate_build::{BuildOptions, Builder};
use serde_json::{Value, json};

/// Builds `files` as a project and runs `steps` on its pages
/// (tests/browser/steps.mjs). None when KRATE_BROWSER is not set.
pub fn run(files: &[(&str, &str)], steps: Value) -> Option<Value> {
    run_under("", files, steps)
}

/// [`run`] with the site under a base path (`/site`).
pub fn run_under(base: &str, files: &[(&str, &str)], steps: Value) -> Option<Value> {
    match std::env::var("KRATE_BROWSER").as_deref() {
        Ok("chromium" | "firefox" | "webkit") => {}
        Ok("") | Err(std::env::VarError::NotPresent) => {
            eprintln!("skipped: set KRATE_BROWSER to chromium, firefox or webkit");
            return None;
        }
        other => panic!("invalid KRATE_BROWSER {other:?}"),
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path();
    let packages = root.join("node_modules/@krate");
    std::fs::create_dir_all(&packages).unwrap();
    let repo = krate_diag::paths::canonicalize(here.join("../..")).unwrap();
    for name in ["runtime", "components"] {
        krate_diag::paths::link_dir(repo.join("packages").join(name), packages.join(name)).unwrap();
    }
    let preact = krate_diag::paths::canonicalize(repo.join("examples/node_modules/preact"));
    krate_diag::paths::link_dir(preact.unwrap(), root.join("node_modules/preact")).unwrap();
    for (rel, text) in files {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let mut cfg = krate_config::Config::default_for(root);
    cfg.minify = true;
    cfg.base_path = base.into();
    Builder::for_project(root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let out = std::process::Command::new("node")
        .arg(here.join("tests/browser/steps.mjs"))
        .arg(root.join("dist"))
        .arg(steps.to_string())
        .arg(base)
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(serde_json::from_slice(&out.stdout).expect("result"))
}

/// The initial value of state is read once per mount: a component keeps its
/// state when a prop changes, whichever way the state is made, and starts
/// again only under another key.
#[test]
fn state_lives_as_long_as_its_component() {
    let kinds = r#"import { createSignal, createReducer, createMemo } from '@krate/runtime';
import { useState, useReducer, useRef, useMemo } from 'react';
import { createField } from '../field';
function Signal(props) {
  const [v, setV] = createSignal(props.start);
  return <button id="signal" data-t="signal" onClick={() => setV(v() + '!')}>{v()} {props.other}</button>;
}
function Computed(props) {
  const start = props.start.toUpperCase();
  const [v, setV] = createSignal(start + props.other);
  return <button id="computed" data-t="computed" onClick={() => setV(v() + '!')}>{v()} {start}{props.other}</button>;
}
function Reducer(props) {
  const [v, add] = createReducer((s, a) => s + a, props.start);
  return <button id="reducer" data-t="reducer" onClick={() => add('!')}>{v()} {props.other}</button>;
}
function State({ start, other }) {
  const [v, setV] = useState(start);
  const [w, add] = useReducer((s, a) => s + a, start + other);
  const [x, setX] = useState(() => start + other);
  return <button id="state" data-t="state" onClick={() => { setV(v + '!'); add('?'); setX(x + '.'); }}>{v} {w} {x} {other}</button>;
}
function Ref(props) {
  const ref = useRef(props.start);
  const [n, setN] = useState(0);
  const seen = useMemo(() => props.other * 10, [props.other]);
  return <button id="ref" data-t="ref" onClick={() => { ref.current += '!'; setN(n + 1); }}>{ref.current + n} {seen}</button>;
}
function useField(start) {
  const [v, setV] = createSignal(start);
  return { v: v(), add: () => setV(v() + '!') };
}
function Hook(props) {
  const f = useField(props.start + props.other);
  return <button id="hook" data-t="hook" onClick={f.add}>{f.v} {props.other}</button>;
}
function Helper(props) {
  const f = createField(props.start + props.other);
  const twice = createMemo(() => f.v() + props.other);
  return <button id="helper" data-t="helper" onClick={f.add}>{f.v()} {twice()}</button>;
}
function Late(props) {
  if (props.other > 5) return <button id="late" data-t="late">off</button>;
  const [v, setV] = createSignal(props.start);
  return <button id="late" data-t="late" onClick={() => setV(v() + '!')}>{v()} {props.other}</button>;
}
export default function Page() {
  const [o, setO] = createSignal(1);
  const [s, setS] = createSignal('a');
  const [k, setK] = createSignal('k');
  return <main>
    <Signal start={s()} other={o()} /><Computed start={s()} other={o()} /><Reducer start={s()} other={o()} />
    <State start={s()} other={o()} /><Ref start={s()} other={o()} /><Hook start={s()} other={o()} />
    <Helper start={s()} other={o()} /><Late start={s()} other={o()} />
    <section key={k()}><Keyed start={s()} /></section>
    <button id="other" onClick={() => setO(o() + 1)}>other</button>
    <button id="start" onClick={() => setS('b')}>start</button>
    <button id="key" onClick={() => setK('l')}>key</button>
  </main>;
}
function Keyed(props) {
  const [v, setV] = createSignal(props.start);
  return <button id="keyed" data-t="keyed" onClick={() => setV(v() + '!')}>{v()}</button>;
}
"#;
    let rows = r#"import { createSignal } from '@krate/runtime';
function Row(props) {
  const [v, setV] = createSignal(props.item.name);
  return <li><button id={'r' + props.item.id} data-t={'r' + props.item.id} onClick={() => setV(v() + '!')}>{v()} {props.item.name}</button></li>;
}
export default function Page() {
  const [items, setItems] = createSignal([{ id: 1, name: 'a' }, { id: 2, name: 'b' }]);
  return <main>
    <ul>{items().map((item) => <Row key={item.id} item={item} />)}</ul>
    <button id="rename" onClick={() => setItems(items().map((i) => ({ ...i, name: i.name + i.name })))}>rename</button>
    <button id="reverse" onClick={() => setItems([...items()].reverse())}>reverse</button>
    <button id="replace" onClick={() => setItems([{ id: 3, name: 'c' }, items().find((i) => i.id === 2)])}>replace</button>
  </main>;
}
"#;
    let field = "import { createSignal } from '@krate/runtime';\nexport function createField(start) {\n  const [v, setV] = createSignal(start);\n  return { v, add: () => setV(v() + '!') };\n}\n";
    let all = [
        "signal", "computed", "reducer", "state", "ref", "hook", "helper", "late", "keyed",
    ];
    let mut steps: Vec<Value> = all
        .iter()
        .map(|id| json!(["click", format!("#{id}")]))
        .collect();
    steps.push(json!(["read"]));
    for id in ["other", "start", "key"] {
        steps.push(json!(["click", format!("#{id}")]));
        steps.push(json!(["read"]));
    }
    let Some(v) = run(
        &[
            ("src/pages/index.tsx", kinds),
            ("src/field.ts", field),
            ("src/pages/rows.tsx", rows),
        ],
        json!([
            ["/", steps],
            [
                "/rows/",
                [
                    ["click", "#r1"],
                    ["click", "#r2"],
                    ["read"],
                    ["click", "#rename"],
                    ["read"],
                    ["click", "#reverse"],
                    ["read"],
                    ["click", "#replace"],
                    ["read"]
                ]
            ],
        ]),
    ) else {
        return;
    };
    let page = &v["/"];
    let want = |signal: &str,
                computed: &str,
                reducer: &str,
                state: &str,
                r: &str,
                hook: &str,
                helper: &str,
                late: &str,
                keyed: &str| {
        json!({
            "signal": signal, "computed": computed, "reducer": reducer, "state": state, "ref": r,
            "hook": hook, "helper": helper, "late": late, "keyed": keyed,
        })
    };
    let expected = json!([
        want(
            "a 1",
            "A1 A1",
            "a 1",
            "a a1 a1 1",
            "a0 10",
            "a1 1",
            "a1 a11",
            "a 1",
            "a"
        ),
        want(
            "a! 1",
            "A1! A1",
            "a! 1",
            "a! a1? a1. 1",
            "a!1 10",
            "a1! 1",
            "a1! a1!1",
            "a! 1",
            "a!"
        ),
        want(
            "a! 2",
            "A1! A2",
            "a! 2",
            "a! a1? a1. 2",
            "a!1 20",
            "a1! 2",
            "a1! a1!2",
            "a! 2",
            "a!"
        ),
        want(
            "a! 2",
            "A1! B2",
            "a! 2",
            "a! a1? a1. 2",
            "a!1 20",
            "a1! 2",
            "a1! a1!2",
            "a! 2",
            "a!"
        ),
        want(
            "a! 2",
            "A1! B2",
            "a! 2",
            "a! a1? a1. 2",
            "a!1 20",
            "a1! 2",
            "a1! a1!2",
            "a! 2",
            "b"
        ),
    ]);
    assert_eq!(page["reads"], expected, "{page:#}");
    assert_eq!(page["errors"], json!([]), "{page:#}");
    let rows = &v["/rows/"];
    assert_eq!(
        rows["reads"],
        json!([
            { "r1": "a a", "r2": "b b" },
            { "r1": "a! a", "r2": "b! b" },
            { "r1": "a! aa", "r2": "b! bb" },
            { "r1": "a! aa", "r2": "b! bb" },
            { "r3": "c c", "r2": "b! bb" },
        ]),
        "{rows:#}"
    );
    assert_eq!(rows["errors"], json!([]), "{rows:#}");
}

/// `{props.children || <X/>}` in every spelling: the fallback shows, in the
/// server's HTML and after hydration, exactly while there are no children.
#[test]
fn a_children_fallback_survives_hydration() {
    let page = r#"import { createSignal } from '@krate/runtime';
const count = (o) => Object.keys(o).length;
function Or(p) { const [n, setN] = createSignal(0); return <button id={p.t} data-t={p.t} onClick={() => setN(n() + 1)}>{p.children || <b>none</b>}{n()}</button>; }
function Cond({ children, t }) { const [n] = createSignal(0); return <p data-t={t}>{children ? children : <b>none</b>}{n()}</p>; }
function Nullish({ children, t }) { const [n] = createSignal(0); return <p data-t={t}>{children ?? <b>none</b>}{n()}</p>; }
function Not({ children, ...rest }) { const [n] = createSignal(0); const empty = !children; return <p data-t={rest.t}>{empty && <b>none</b>}{children}{n()}{count(rest)}</p>; }
export default function Page() {
  const [open, setOpen] = createSignal(false);
  const [name, setName] = createSignal('');
  return <main>
    <Or t="or" /><Cond t="cond" /><Nullish t="nullish" /><Not t="not" />
    <Or t="or1">a</Or><Cond t="cond1"><i>b</i></Cond><Nullish t="nullish1">{0}</Nullish><Not t="not1">d</Not>
    <Cond t="and">{open() && <i>on</i>}</Cond><Cond t="ternary">{open() ? <i>on</i> : null}</Cond>
    <Cond t="text">{name()}</Cond><Not t="live">{open() && <i>on</i>}</Not>
    <button id="toggle" onClick={() => { setOpen(!open()); setName(open() ? 'on' : ''); }}>toggle</button>
  </main>;
}
"#;
    let Some(v) = run(
        &[("src/pages/index.tsx", page)],
        json!([[
            "/",
            [
                ["read"],
                ["click", "#or"],
                ["click", "#toggle"],
                ["read"],
                ["click", "#toggle"],
                ["read"]
            ]
        ]]),
    ) else {
        return;
    };
    let page = &v["/"];
    let want = |or: &str, open: &str| {
        let live = |s: &str| {
            if open.is_empty() {
                format!("none{s}")
            } else {
                format!("{open}{s}")
            }
        };
        json!({
            "or": or, "cond": "none0", "nullish": "none0", "not": "none01",
            "or1": "a0", "cond1": "b0", "nullish1": "00", "not1": "d01",
            "and": live("0"), "ternary": live("0"), "text": live("0"), "live": live("01"),
        })
    };
    assert_eq!(
        page["reads"],
        json!([
            want("none0", ""),
            want("none0", ""),
            want("none1", "on"),
            want("none1", "")
        ]),
        "{page:#}"
    );
    assert_eq!(page["errors"], json!([]), "{page:#}");
}

/// Destructuring props, hook results and list rows: quoted names, renames,
/// defaults at every level, computed keys and rests.
#[test]
fn destructuring_reads_what_javascript_reads() {
    let page = r#"import { createSignal } from '@krate/runtime';
import { useState } from 'react';
const KEY = 'data-kind';
const keys = (o) => Object.keys(o).join() || '-';
function Quoted(props) {
  const { "aria-describedby": by, "data-x": x = 'dx', n: count = 7, ...rest } = props;
  const [v, setV] = createSignal('v');
  return <button id="quoted" data-t="quoted" aria-describedby={by} onClick={() => setV(v() + '!')}>{v()} {by} {x} {count} {keys(rest)}</button>;
}
function Nested({ style: { color = 'red', "line-height": lh = 1, ...others } = {}, list: [first = 'f', ...more] = [], [KEY]: kind = 'k', ...rest }) {
  const [v] = useState(0);
  return <p data-t={rest.t}>{color} {lh} {keys(others)} {first} {more.length} {kind} {keys(rest)} {v}</p>;
}
function useBox(start) {
  const [n, setN] = useState(start);
  return { "box-size": n, pos: { x: n }, add: () => setN(n + 1) };
}
function Hook() {
  const { "box-size": size, pos: { x, y = 'y' }, gone: { z = 'z' } = {}, add, ...rest } = useBox(1);
  return <button id="hook" data-t="hook" onClick={add}>{size} {x} {y} {z} {keys(rest)}</button>;
}
export default function Page() {
  const [by, setBy] = createSignal('one');
  const [rows, setRows] = createSignal([{ id: 1, "a-b": 'q' }, { id: 2 }]);
  return <main>
    <Quoted aria-describedby={by()} title="t" /><Nested t="n1" />
    <Nested t="n2" style={{ color: by(), "line-height": 2, top: 1 }} list={['a', by(), 'c']} data-kind={by()} />
    <Hook />
    <ul data-t="rows">{rows().map(({ id, "a-b": ab = 'none', ...rest }) => <li key={id}>{id}{ab}{keys(rest)};</li>)}</ul>
    <button id="change" onClick={() => { setBy('two'); setRows([{ id: 2, "a-b": 'w', more: 1 }]); }}>change</button>
  </main>;
}
"#;
    let Some(v) = run(
        &[("src/pages/index.tsx", page)],
        json!([[
            "/",
            [
                ["read"],
                ["click", "#quoted"],
                ["click", "#hook"],
                ["click", "#change"],
                ["read"]
            ]
        ]]),
    ) else {
        return;
    };
    let page = &v["/"];
    let first = json!({
        "quoted": "v one dx 7 title", "n1": "red 1 - f 0 k t 0", "n2": "one 2 top a 2 one t 0",
        "hook": "1 1 y z -", "rows": "1q-;2none-;",
    });
    let last = json!({
        "quoted": "v! two dx 7 title", "n1": "red 1 - f 0 k t 0", "n2": "two 2 top a 2 two t 0",
        "hook": "2 2 y z -", "rows": "2wmore;",
    });
    assert_eq!(page["reads"], json!([first, first, last]), "{page:#}");
    assert_eq!(page["errors"], json!([]), "{page:#}");
}

/// `<X.Provider>` is a context's provider only when X is a context, declared
/// here, imported or passed around; else it is the component of that name.
#[test]
fn a_provider_is_what_its_object_makes_it() {
    let page = r#"import { createSignal, createContext } from '@krate/runtime';
import { useContext, createContext as reactContext } from 'react';
import { Theme, Tabs, store } from '../parts';
import * as parts from '../parts';
const Here = reactContext('none');
function Menu(p) { return <div class="menu">{p.children}</div>; }
Menu.Provider = Menu;
Menu.Consumer = (p) => <i class="reader">{p.children}</i>;
const all = { Theme, Menu };
function Read() { const here = useContext(Here); const theme = Theme.use(); const s = store.use(); return <b>{here} {theme} {s}</b>; }
function Any({ of: X, value, children }) { return <X.Provider value={value}>{children}</X.Provider>; }
export default function Page() {
  const [n, setN] = createSignal(0);
  return <main>
    <section data-t="known"><Here.Provider value={'h' + n()}><Theme.Provider value={'t' + n()}><Read /></Theme.Provider></Here.Provider></section>
    <section data-t="menu" id="menu"><Menu.Provider><button id="add" onClick={() => setN(n() + 1)}>{n()}</button></Menu.Provider></section>
    <section data-t="tabs"><Tabs.Provider label="l"><u>{n()}</u></Tabs.Provider></section>
    <section data-t="deep"><all.Theme.Provider value={'d' + n()}><Read /></all.Theme.Provider><all.Menu.Consumer>c</all.Menu.Consumer></section>
    <section data-t="space"><parts.Theme.Provider value={'s' + n()}><parts.Theme.Consumer>{(v) => <em>{v}</em>}</parts.Theme.Consumer></parts.Theme.Provider></section>
    <section data-t="prop"><Any of={Theme} value={'p' + n()}><Read /></Any><Any of={Menu}><s>{n()}</s></Any></section>
    <p data-t="wrappers">{'x'}<span ref={(e) => { if (e) e.textContent = String(document.querySelectorAll('.menu, .tabs, .reader').length); }}>4</span></p>
  </main>;
}
"#;
    let parts = r#"import { createContext } from '@krate/runtime';
export const Theme = createContext('light');
export function Tabs(p) { return <nav class="tabs" title={p.label}>{p.children}</nav>; }
Tabs.Provider = Tabs;
export const store = { use: () => 'store' };
"#;
    let Some(v) = run(
        &[("src/pages/index.tsx", page), ("src/parts.tsx", parts)],
        json!([["/", [["read"], ["click", "#add"], ["read"]]]]),
    ) else {
        return;
    };
    let page = &v["/"];
    let want = |n: u32| {
        json!({
            "known": format!("h{n} t{n} store"), "menu": n.to_string(), "tabs": n.to_string(),
            "deep": format!("none d{n} storec"), "space": format!("s{n}"),
            "prop": format!("none p{n} store{n}"), "wrappers": "x4",
        })
    };
    assert_eq!(
        page["reads"],
        json!([want(0), want(0), want(1)]),
        "{page:#}"
    );
    assert_eq!(page["errors"], json!([]), "{page:#}");
}

/// `name` and `disabled` of a CSS choice: the choice is part of the form
/// under that name, and a disabled option cannot be picked. The same in one
/// component and in parts that share a scope.
#[test]
fn a_css_choice_submits_its_name_and_keeps_options_disabled() {
    let plan = r#"import { createCSSChoice, createScope } from '@krate/runtime';
export function Plan() {
  const [plan, setPlan] = createCSSChoice('free', { options: ['free', 'pro', 'team'], name: 'plan', disabled: ['team'] });
  return <div>
    <button type="button" id="p-free" onClick={() => setPlan('free')}>free</button>
    <button type="button" id="p-pro" onClick={() => setPlan('pro')}>pro</button>
    <button type="button" id="p-team" onClick={() => setPlan('team')}>team</button>
    <p showIf={plan() === 'pro'}>pro plan</p>
  </div>;
}
const Ctx = createScope<string>();
export function Size(props) {
  const size = createCSSChoice<string>('s', { name: 'size', disabled: ['l'] });
  return <Ctx.Provider value={size}><div>{props.children}</div></Ctx.Provider>;
}
export function SizeOption(props) {
  const size = Ctx.use();
  return <button type="button" id={'s-' + props.value} {...size.trigger(props.value)}>{props.value}</button>;
}
"#;
    let page = r#"import { useState } from 'react';
import { Plan, Size, SizeOption } from '../plan';
export default function Page() {
  const [sent, setSent] = useState('nothing');
  return <main><form id="form"><Plan /><Size><SizeOption value="s" /><SizeOption value="m" /><SizeOption value="l" /></Size></form>
    <button id="send" onClick={() => setSent(new URLSearchParams(new FormData(document.getElementById('form'))).toString())}>send</button>
    <p data-t="sent">{sent}</p></main>;
}
"#;
    let click = |id: &str| json!(["click-force", id]);
    let Some(v) = run(
        &[("src/pages/index.tsx", page), ("src/plan.tsx", plan)],
        json!([[
            "/",
            [
                ["click", "#send"],
                ["read"],
                click("#p-pro"),
                click("#s-m"),
                ["click", "#send"],
                ["read"],
                click("#p-team"),
                click("#s-l"),
                ["click", "#send"],
                ["read"],
            ]
        ]]),
    ) else {
        return;
    };
    let page = &v["/"];
    let sent = |s: &str| json!({ "sent": s });
    assert_eq!(
        page["reads"],
        json!([
            sent("nothing"),
            sent("plan=free&size=s"),
            sent("plan=pro&size=m"),
            sent("plan=pro&size=m"),
        ]),
        "{page:#}"
    );
    assert_eq!(page["errors"], json!([]), "{page:#}");
}

/// Hooks read in the middle of an expression follow what they read: the URL,
/// a theme context and a media query, without a variable for any of them.
#[test]
fn url_theme_and_media_hooks_inside_expressions() {
    let hooks = r#"import { createContext, useContext, useState, useEffect, useSyncExternalStore } from 'react';
const Theme = createContext({ theme: 'light', flip: () => {} });
export function ThemeProvider({ children }: any) {
  const [theme, set] = useState('light');
  return <Theme.Provider value={{ theme, flip: () => set((t) => (t === 'light' ? 'dark' : 'light')) }}>{children}</Theme.Provider>;
}
export const useTheme = () => useContext(Theme);
export const useMedia = (query: string) => useSyncExternalStore(
  (f) => { const m = matchMedia(query); m.addEventListener('change', f); return () => m.removeEventListener('change', f); },
  () => matchMedia(query).matches,
  () => false,
);
export function useNarrow() {
  const [narrow, set] = useState(false);
  useEffect(() => {
    const m = matchMedia('(max-width: 599px)');
    const read = () => set(m.matches);
    read();
    m.addEventListener('change', read);
    return () => m.removeEventListener('change', read);
  }, []);
  return narrow;
}
"#;
    let page = r#"import { usePathname, useRouter, useSearchParams } from '@krate/runtime';
import { ThemeProvider, useMedia, useNarrow, useTheme } from '../lib/hooks';
function View() {
  const theme = useTheme();
  const router = useRouter();
  return (
    <main className={useTheme().theme === 'dark' ? 'on-dark' : 'on-light'}>
      <p data-t="tab">{(useSearchParams().get('tab') ?? 'none').toUpperCase()}</p>
      <p data-t="has">{useSearchParams().has('tab') ? 'has' : 'no'} {useSearchParams().get('x') ?? '-'}</p>
      <p data-t="path">{usePathname() === '/' && 'home'}</p>
      <p data-t="theme">{`${useTheme().theme}!`} {useTheme().theme === 'dark' ? 'moon' : 'sun'}</p>
      <p data-t="media">{useMedia('(min-width: 600px)') ? 'wide' : 'slim'} {!useNarrow() && 'big'}</p>
      <button id="flip" onClick={() => theme.flip()}>flip</button>
      <button id="go" onClick={() => router.push('/?tab=b&x=1')}>go</button>
    </main>
  );
}
export default function Page() { return <ThemeProvider><View /></ThemeProvider>; }
"#;
    let class = json!(["eval", "document.querySelector('main').className"]);
    // Resolves when the navigation is on the page.
    let moved = json!([
        "eval",
        "new Promise((r) => { const end = Date.now() + 5000; const t = setInterval(() => { const now = document.querySelector('[data-t=tab]')?.textContent === 'B'; if (now || Date.now() > end) { clearInterval(t); r(now); } }, 20); })"
    ]);
    let Some(r) = run(
        &[("src/lib/hooks.tsx", hooks), ("src/pages/index.tsx", page)],
        json!([[
            "/?tab=a",
            [
                ["read"],
                class,
                ["click", "#go"],
                moved,
                ["click", "#flip"],
                ["read"],
                class,
                ["size", 500, 600],
                ["until", "document.querySelector('[data-t=media]').textContent === 'slim '"],
                ["read"],
            ]
        ]]),
    ) else {
        return;
    };
    let read = |tab: &str, has: &str, theme: &str, media: &str| json!({"tab": tab, "has": has, "path": "home", "theme": theme, "media": media});
    let reads = json!([
        read("NONE", "no -", "light! sun", "slim big"),
        read("A", "has -", "light! sun", "wide big"),
        "on-light",
        true,
        read("B", "has 1", "dark! moon", "wide big"),
        "on-dark",
        read("B", "has 1", "dark! moon", "slim ")
    ]);
    assert_eq!(r["/?tab=a"], json!({"reads": reads, "errors": []}));
}
