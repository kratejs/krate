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
            // The repair of a changed document is only loaded for one.
            (name.ends_with(".js") && !name.contains("repair"))
                .then(|| (name, std::fs::read_to_string(&path).expect("script")))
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

const MIXED: &str = r#"import { Component, useEffect, useState } from 'react';
const log = (x: string) => { (window as any).log = ((window as any).log || '') + x + ';'; };
/** It reads the time in its markup: it has the runtime. */
function Since({ name, children }: any) {
  const [n, set] = useState(0);
  const late = Date.now() > 0;
  useEffect(() => { log('since ' + name); return () => log('end ' + name); }, [name]);
  return <section id="since"><b>{late ? name : 'never'}</b><button id="own" onClick={() => set(n + 1)}>{n}</button><div id="slot">{children}</div></section>;
}
class Boundary extends Component<any, any> {
  state = { failed: '' };
  static getDerivedStateFromError(e: Error) { return { failed: e.message }; }
  render() { return this.state.failed ? <p id="failed">{this.state.failed}</p> : this.props.children; }
}
function Fails({ when }: any) {
  if (when) throw new Error('too many');
  return <em id="fine">fine</em>;
}
export default function Page() {
  const [n, set] = useState(1);
  return <main>
    <h1>Never sent twice</h1>
    <button id="add" onClick={() => set(n + 1)}>{n}</button>
    <Since name={'n' + n}><i id="child" onClick={() => set(n + 10)}>{n} inside</i></Since>
    {n > 2 && <Since name="more">later</Since>}
    <Boundary><Fails when={n > 20} /></Boundary>
    <footer>{n} at the end</footer>
  </main>;
}
"#;

/// A component that cannot be written directly has the runtime, in a page
/// that has not.
#[test]
fn a_component_has_the_runtime_in_a_page_without() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-unit");
    write(&root, "src/pages/index.tsx", MIXED);
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    let first: String = scripts(&cfg.out_dir)
        .into_iter()
        .filter(|s| html.contains(&s.0))
        .map(|s| s.1)
        .collect();
    assert!(!first.contains("Never sent"), "{first}");
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let steps = [
        text("#since b", "n1"),
        text("#child", "1 inside"),
        // Its own state, and what the page gives it.
        click("#own"),
        text("#own", "1"),
        click("#add"),
        text("#since b", "n2"),
        text("#child", "2 inside"),
        text("#own", "1"),
        eval("window.log", "since n1;end n1;since n2;"),
        click("#child"),
        text("footer", "12 at the end"),
        text("section:nth-of-type(2) b", "more"),
        text("section:nth-of-type(2) #slot", "later"),
        text("#fine", "fine"),
        click("#child"),
        text("#failed", "too many"),
        text("footer", "22 at the end"),
    ];
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    assert_eq!(r["/"]["failures"], json!([]));
}

/// A script that changes the document before the page is live does not break
/// it, and what that added stays.
#[test]
fn a_changed_document_is_repaired() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-repair");
    write(&root, "src/search.tsx", SEARCH);
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Search } from '../search';
const change = `document.addEventListener('readystatechange', () => {
  if (document.readyState !== 'interactive') return;
  const at = (q) => document.querySelector(q);
  const bar = Object.assign(document.createElement('div'), { id: 'bar', innerHTML: '<button id="tool">Tool</button>' });
  bar.firstChild.onclick = () => { bar.dataset.used = 'yes'; };
  at('section').prepend(bar);
  at('ul').append(document.createElement('li'));
  at('#clear').remove();
  at('h1').className = 'big';
});`;
export default function Page() { return <><Head><script dangerouslySetInnerHTML={{ __html: change }} /></Head><main><h1>Search</h1><Search /></main></>; }"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let mut steps = vec![
        eval(
            "document.querySelector('section').firstChild.id + document.querySelector('h1').className",
            "barbig",
        ),
        click("#tool"),
        eval("document.querySelector('#bar').dataset.used", "yes"),
    ];
    steps.extend(search_steps());
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}

/// What a style sheet does has no script, also next to what has one.
#[test]
fn css_signals_give_no_code() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-css");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createCSSChoice, createSignal } from '@krate/runtime';
function Theme() {
  const theme = createCSSChoice('light', ['light', 'dark']);
  return <div><button type="button" {...theme.trigger('light')}>Light</button><button id="dark" type="button" {...theme.trigger('dark')}>Dark</button><p id="l" {...theme.panel('light')}>It is light</p><p id="d" {...theme.panel('dark')}>It is dark</p></div>;
}
function Tabs() {
  const tab = createCSSChoice('one', ['one', 'two']);
  const [n, set] = createSignal(0);
  return <div><button type="button" {...tab.trigger('one')}>One</button><button id="two" type="button" {...tab.trigger('two')}>Two</button><div {...tab.panel('one')}>First</div><div {...tab.panel('two')}><button id="n" onClick={() => set(n() + 1)}>{n()}</button></div></div>;
}
export default function Page() { return <main><Theme /><Tabs /></main>; }"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let js: String = scripts(&cfg.out_dir).into_iter().map(|s| s.1).collect();
    for gone in ["It is light", "light", "krc-t", "$label", "aria-controls"] {
        assert!(!js.contains(gone), "{gone:?} in {js}");
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let shown = |q: &str, is: &str| {
        eval(
            &format!("String(document.querySelector('{q}').checkVisibility())"),
            is,
        )
    };
    let steps = [
        shown("#d", "false"),
        click("#dark"),
        shown("#d", "true"),
        shown("#l", "false"),
        shown("#n", "false"),
        click("#two"),
        shown("#n", "true"),
        click("#n"),
        text("#n", "1"),
    ];
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}

/// What a page loads later is found from where it was written, and the action
/// of a form can be a function.
#[test]
fn a_page_loads_a_module_and_has_a_form() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-later");
    write(
        &root,
        "src/parts/words.ts",
        "export const words = ['later', 'than', 'that'];",
    );
    write(
        &root,
        "src/parts/form.tsx",
        r#"import { useState } from 'react';
export function Form({ to }: any) {
  const [got, set] = useState('');
  return <div>
    <button id="load" onClick={async () => set((await import('./words')).words.join(' '))}>Load</button>
    <form id="plain" action={to}><button>Go</button></form>
    <form id="own" action={(data: FormData) => set('sent ' + data.get('q'))}><input name="q" defaultValue="x" /><button id="send">Send</button></form>
    <p id="got">{got}</p>
  </div>;
}"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { Form } from '../parts/form';
export default function Page() { return <main><Form to=\"/there/\" /></main>; }",
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let steps = [
        click("#load"),
        text("#got", "later than that"),
        eval(
            "document.querySelector('#plain').getAttribute('action')",
            "/there/",
        ),
        eval(
            "String(document.querySelector('#own').hasAttribute('action'))",
            "false",
        ),
        click("#send"),
        text("#got", "sent x"),
    ];
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}
