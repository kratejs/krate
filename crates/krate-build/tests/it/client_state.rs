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
