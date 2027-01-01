//! Pages whose scripts work on the document without a runtime: they work the
//! same, and a page that needs the runtime does not give it to the others
//! (KRATE_BROWSER, or Chromium under KRATE_REQUIRE_E2E=1).

use crate::common::*;
use crate::react::{browser, smoke};
use serde_json::{Value, json};

const SEARCH: &str = r#"import { useState } from 'react';
const ALL = ['Apple', 'Banana', 'Cherry', 'Date'];
export function Search({ start = '' }: { start?: string }) {
  const [q, setQ] = useState(start);
  const hits = ALL.filter((x) => x.toLowerCase().includes(q.toLowerCase()));
  return <section>
    <h2>Fixed heading</h2>
    <input id="q" value={q} onChange={(e) => setQ(e.target.value)} />
    <p id="count" className={hits.length ? 'some' : 'none'} style={{ opacity: hits.length ? 1 : 0.5 }}>{hits.length} of {ALL.length}</p>
    {hits.length === 0 && <em>Nothing for {q}</em>}
    <ul>{ALL.filter((x) => x.toLowerCase().includes(q.toLowerCase())).map((x) => <li key={x}>{x}</li>)}</ul>
    <button id="clear" onClick={() => setQ('')}>Clear</button>
  </section>;
}
"#;

const TODO: &str = r#"import { useState } from 'react';
function Item({ item, onDone }: any) {
  const [open, setOpen] = useState(false);
  return <li className={item.done ? 'done' : 'todo'}><button className="name" aria-expanded={open} onClick={() => setOpen(!open)}>{item.name}</button>{open && <i>More on {item.name}</i>}<input type="checkbox" checked={item.done} onChange={() => onDone(item.id)} /></li>;
}
export function Todo() {
  const [items, setItems] = useState([{ id: 1, name: 'One', done: false }, { id: 2, name: 'Two', done: true }]);
  const done = (id: number) => setItems((all) => all.map((x) => (x.id === id ? { ...x, done: !x.done } : x)));
  return <div>
    <ol>{items.map((item) => <Item key={item.id} item={item} onDone={done} />)}</ol>
    <button id="add" onClick={() => setItems([{ id: items.length + 1, name: 'New ' + (items.length + 1), done: false }, ...items])}>Add</button>
    <button id="turn" onClick={() => setItems([...items].reverse())}>Turn</button>
    <button id="drop" onClick={() => setItems(items.filter((x) => !x.done))}>Drop</button>
    <p id="left">{items.filter((x) => !x.done).length} left</p>
  </div>;
}
"#;

const CLOCK: &str = r#"import { useEffect, useState } from 'react';
export default function Clock() {
  const [n, set] = useState(0);
  useEffect(() => { set(7); return () => { document.body.dataset.gone = 'yes'; }; }, []);
  return <main><h1>Clock</h1><p id="n">{n}</p></main>;
}
"#;

fn scripts(dir: &std::path::Path) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = std::fs::read_dir(dir.join("assets"))
        .expect("assets")
        .filter_map(|e| {
            let path = e.expect("entry").path();
            let name = path.file_name()?.to_string_lossy().into_owned();
            (name.ends_with(".js")).then(|| (name, std::fs::read_to_string(&path).expect("script")))
        })
        .collect();
    out.sort();
    out
}

fn text(s: &str, is: &str) -> Value {
    json!({ "text": s, "is": is })
}

fn click(s: &str) -> Value {
    json!({ "click": s })
}

fn eval(js: &str, is: &str) -> Value {
    json!({ "eval": js, "is": is })
}

fn fill(v: &str) -> Value {
    eval(
        &format!(
            "(() => {{ const f = document.querySelector('#q'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(f, {v:?}); f.dispatchEvent(new Event('input', {{ bubbles: true }})); return f.value; }})()"
        ),
        v,
    )
}

fn search_steps() -> Vec<Value> {
    vec![
        text("h2", "Fixed heading"),
        text("#count", "4 of 4"),
        fill("an"),
        text("ul", "Banana"),
        text("#count", "1 of 4"),
        fill("zz"),
        text("em", "Nothing for zz"),
        eval(
            "document.querySelector('#count').className + document.querySelector('#count').style.opacity",
            "none0.5",
        ),
        click("#clear"),
        text("ul", "AppleBananaCherryDate"),
        eval(
            "document.querySelector('#q').value + document.querySelectorAll('em').length",
            "0",
        ),
    ]
}

fn check(r: &Value, page: &str) {
    for key in ["errors", "failures"] {
        assert_eq!(r[page][key], json!([]), "{page} {key}");
    }
}

#[test]
fn a_page_works_without_a_runtime() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-page");
    write(&root, "src/search.tsx", SEARCH);
    write(&root, "src/todo.tsx", TODO);
    write(
        &root,
        "src/pages/index.tsx",
        "import { Search } from '../search';
import { Todo } from '../todo';
export default function Page() { return <main><h1>Never sent twice</h1><Search /><Todo /><footer>The end</footer></main>; }",
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let js = scripts(&cfg.out_dir);
    let [(name, code)] = &js[..] else {
        panic!("{:?}", js.iter().map(|s| &s.0).collect::<Vec<_>>());
    };
    for gone in ["Never sent", "The end", "Fixed heading", "Clear"] {
        assert!(!code.contains(gone), "{name} has {gone:?}");
    }
    if cfg.minify {
        assert!(code.len() < 10_000, "{name} has {} bytes", code.len());
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let rows = |is: &str| {
        eval(
            "[...document.querySelectorAll('ol li')].map((l) => l.className[0] + l.querySelector('.name').textContent + (l.querySelector('input').checked ? '+' : '-') + (l.querySelector('i')?.textContent ?? '')).join()",
            is,
        )
    };
    let mut steps = search_steps();
    steps.extend([
        rows("tOne-,dTwo+"),
        text("#left", "1 left"),
        click("ol li:nth-child(1) .name"),
        rows("tOne-More on One,dTwo+"),
        eval(
            "document.querySelector('ol .name').getAttribute('aria-expanded')",
            "true",
        ),
        // A row keeps its state and its nodes where it goes.
        eval(
            "(window.row = document.querySelector('ol li')).className",
            "todo",
        ),
        click("#turn"),
        rows("dTwo+,tOne-More on One"),
        eval(
            "String(window.row === document.querySelector('ol li:nth-child(2)'))",
            "true",
        ),
        click("#add"),
        rows("tNew 3-,dTwo+,tOne-More on One"),
        click("ol li:nth-child(1) .name"),
        click("ol li:nth-child(1) input"),
        rows("dNew 3+More on New 3,dTwo+,tOne-More on One"),
        text("#left", "1 left"),
        click("#drop"),
        rows("tOne-More on One"),
        text("h1", "Never sent twice"),
    ]);
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}

#[test]
fn a_page_on_the_runtime_leaves_the_others_without_it() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-mixed");
    write(&root, "src/search.tsx", SEARCH);
    write(
        &root,
        "src/pages/_layout.tsx",
        "import { useState } from 'react';
export default function Layout({ children }: any) { const [n, set] = useState(0); return <div><nav><a id=\"home\" href=\"/\">Home</a><a id=\"clock\" href=\"/clock/\">Clock</a></nav><button id=\"up\" onClick={() => set(n + 1)}>{n}</button>{children}</div>; }",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { Search } from '../search';
export default function Page() { return <main><h1>Search</h1><Search /></main>; }",
    );
    write(&root, "src/pages/clock.tsx", CLOCK);
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let page = |file: &str| {
        let html = read(&cfg.out_dir, file);
        let of = |js: &(String, String)| html.contains(&js.0).then_some(js.1.len());
        scripts(&cfg.out_dir).iter().filter_map(of).sum::<usize>()
    };
    if cfg.minify {
        let (search, clock) = (page("index.html"), page("clock/index.html"));
        assert!(search * 2 < clock, "{search} bytes, {clock} with a runtime");
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let mut steps = vec![click("#up"), text("#up", "1")];
    steps.extend(search_steps());
    steps.extend([
        click("#clock"),
        text("h1", "Clock"),
        text("#n", "7"),
        click("#up"),
        click("#home"),
        text("h1", "Search"),
        eval("String(document.body.dataset.gone)", "yes"),
    ]);
    steps.extend(search_steps());
    steps.extend([click("#up"), text("#up", "1")]);
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}

#[test]
fn state_of_a_module_is_shared_by_the_pages() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-shared");
    write(
        &root,
        "src/cart.tsx",
        "import { createSignal } from '@krate/runtime';
export const [count, setCount] = createSignal(0);
export function Cart() { return <button id=\"cart\" onClick={() => setCount(count() + 1)}>{count()}</button>; }",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { Cart } from '../cart';
export default function Page() { return <main><h1>Shop</h1><Cart /><a id=\"to\" href=\"/clock/\">Clock</a></main>; }",
    );
    write(
        &root,
        "src/pages/clock.tsx",
        &CLOCK
            .replace(
                "export default",
                "import { Cart } from '../cart';\nexport default",
            )
            .replace("<h1>Clock</h1>", "<h1>Clock</h1><Cart />"),
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let steps = [
        click("#cart"),
        click("#cart"),
        text("#cart", "2"),
        click("#to"),
        text("h1", "Clock"),
        text("#cart", "2"),
        click("#cart"),
        text("#cart", "3"),
    ];
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}

/// A page its layout can hide comes back: it has the runtime.
#[test]
fn a_page_that_can_be_hidden_comes_back() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-hidden");
    write(&root, "src/search.tsx", SEARCH);
    write(
        &root,
        "src/pages/_layout.tsx",
        "import { useState } from 'react';
export default function Layout({ children }: any) { const [on, set] = useState(true); return <div><button id=\"toggle\" onClick={() => set(!on)}>toggle</button>{on && children}</div>; }",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "export { default } from '../barrel';",
    );
    write(
        &root,
        "src/barrel.ts",
        "export { default } from './home';\nexport * from './search';",
    );
    write(
        &root,
        "src/home.tsx",
        "import { Search } from './barrel';
export default function Page() { return <main><h1>Search</h1><Search /></main>; }",
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let mut steps = search_steps();
    steps.extend([
        click("#toggle"),
        eval("String(document.querySelector('h1'))", "null"),
        click("#toggle"),
        text("h1", "Search"),
    ]);
    steps.extend(search_steps());
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}

const PARTS: &str = r#"import { useState } from 'react';
const parts = [{ name: 'Bolt', price: 3 }, { name: 'Nut', price: 20 }, { name: 'Bracket', price: 100 }];
export function Parts({ start = '' }: { start?: string }) {
  const [q, setQ] = useState(start);
  const [most, setMost] = useState(1000);
  return <section>
    <input id="q" value={q} onChange={(e) => setQ(e.target.value)} />
    <button id="cheap" onClick={() => setMost(50)}>Up to 50</button>
    <ul>{parts.filter((p) => p.name.toLowerCase().includes(q) && p.price < most).map((p) => <li key={p.name}><b>{p.name}</b> <i>costs</i> <span>{p.price}</span></li>)}</ul>
    {q && <p id="for">For {q}</p>}
  </section>;
}
"#;

fn part_steps() -> Vec<Value> {
    vec![
        fill("b"),
        text("ul", "Bolt costs 3Bracket costs 100"),
        text("#for", "For b"),
        click("#cheap"),
        text("ul", "Bolt costs 3"),
        fill(""),
        text("ul", "Bolt costs 3Nut costs 20"),
        eval("String(document.querySelector('#for'))", "null"),
    ]
}

/// What the document shows is not in the script again.
#[test]
fn items_are_read_from_the_document() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let page = |start: &str| {
        format!(
            "import {{ Parts }} from '../parts';
export default function Page() {{ return <main><h1>Parts</h1><Parts {start}/></main>; }}"
        )
    };
    let all = |dir: &std::path::Path| scripts(dir).into_iter().map(|s| s.1).collect::<String>();
    let root = project("direct-read");
    write(&root, "src/parts.tsx", PARTS);
    write(&root, "src/pages/index.tsx", &page(""));
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let js = all(&cfg.out_dir);
    assert!(!js.contains("Bolt") && !js.contains("Bracket"), "{js}");
    // A page that shows some of them needs the rest, and the module is one
    // for both.
    let two = project("direct-read-some");
    write(&two, "src/parts.tsx", PARTS);
    write(&two, "src/pages/index.tsx", &page(""));
    write(&two, "src/pages/some.tsx", &page("start=\"nut\" "));
    let some = config(&two);
    build(&some).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(all(&some.out_dir).contains("Bolt"));
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let whole = [
        vec![text("ul", "Bolt costs 3Nut costs 20Bracket costs 100")],
        part_steps(),
    ]
    .concat();
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": whole }]));
    check(&r, "/");
    let part = [vec![text("ul", "Nut costs 20")], part_steps()].concat();
    let r = smoke(
        &some,
        &browser,
        json!([{ "path": "/", "steps": whole }, { "path": "/some/", "steps": part }]),
    );
    check(&r, "/");
    check(&r, "/some/");
}
