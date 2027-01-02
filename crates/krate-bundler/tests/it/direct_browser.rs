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

/// A page that works on the document, one that needs a runtime, and one that
/// needs all of it.
fn three_pages(root: &std::path::Path, store: &str) {
    write(root, "src/store.ts", store);
    write(
        root,
        "src/cart.tsx",
        "import { count, double, setCount } from './store';
export function Cart() { return <nav><a id=\"home\" href=\"/\">Home</a><a id=\"note\" href=\"/note/\">Note</a><a id=\"guard\" href=\"/guard/\">Guard</a><button id=\"cart\" onClick={() => setCount((n) => n + 1)}>{count()} of {double()}</button></nav>; }",
    );
    write(
        root,
        "src/pages/index.tsx",
        "import { Cart } from '../cart';
export default function Page() { return <main><h1>Home</h1><Cart /></main>; }",
    );
    write(
        root,
        "src/pages/note.tsx",
        r#"import { createContext, createSignal } from '@krate/runtime';
import { useContext, useId } from 'react';
import { Cart } from '../cart';
const Size = createContext('small');
function Field({ text, set }: any) { const id = useId(); return <label htmlFor={id} className={useContext(Size)}>Note <input id="q" name={id} value={text()} onInput={(e: any) => set(e.target.value)} /></label>; }
export default function Page() {
  const [text, set] = createSignal('', { persist: 'note' });
  return <main><h1>Note</h1><Cart /><Size.Provider value="large"><Field text={text} set={set} /></Size.Provider><p id="text">{text()}</p></main>;
}"#,
    );
    write(
        root,
        "src/pages/guard.tsx",
        r#"import { Component } from 'react';
import { Cart } from '../cart';
class Guard extends Component<any, any> {
  state = { failed: '' };
  static getDerivedStateFromError(e: Error) { return { failed: e.message }; }
  render() { return this.state.failed ? <p id="failed">{this.state.failed}</p> : this.props.children; }
}
export default function Page() { return <main><h1>Guard</h1><Cart /><Guard><em>fine</em></Guard></main>; }"#,
    );
}

/// What the scripts of a page are: direct, with the compact runtime, or with
/// the whole one.
fn side(out: &std::path::Path, file: &str) -> &'static str {
    let html = read(out, file);
    let all = scripts(out);
    let mut queue: Vec<&(String, String)> = all.iter().filter(|s| html.contains(&s.0)).collect();
    let mut seen: Vec<&str> = Vec::new();
    let mut code = String::new();
    while let Some((name, text)) = queue.pop() {
        // The router comes later, for every page.
        if seen.contains(&name.as_str()) || name.contains("router") || name.contains("boot") {
            continue;
        }
        seen.push(name);
        code.push_str(text);
        queue.extend(all.iter().filter(|s| text.contains(&s.0)));
    }
    // Where its events.js keeps the handlers of a node.
    let whole = code.contains(".__kh");
    match (html.contains("data-krate-nodes"), whole) {
        (true, false) => "direct",
        (false, false) => "compact",
        (false, true) => "whole",
        (true, true) => "direct with a runtime",
    }
}

const STORE: &str = "import { createMemo, createSignal } from '@krate/runtime';
export const [count, setCount] = createSignal(1);
export const double = createMemo(() => count() * 2);";

/// Each page has the least that does all of it, and the state of modules
/// stays when a visitor goes from one to another.
#[test]
fn each_page_has_the_least_that_does_all_of_it() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-tiers");
    three_pages(&root, STORE);
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    for (file, is) in [
        ("index.html", "direct"),
        ("note/index.html", "compact"),
        ("guard/index.html", "whole"),
    ] {
        assert_eq!(side(&cfg.out_dir, file), is, "{file}");
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let mut steps = vec![eval("String(window.same = 1)", "1")];
    let mut n = 1;
    // Every page before and after every other.
    for (to, title) in [
        ("note", "Note"),
        ("guard", "Guard"),
        ("home", "Home"),
        ("guard", "Guard"),
        ("note", "Note"),
        ("home", "Home"),
    ] {
        steps.extend([
            click(&format!("#{to}")),
            text("h1", title),
            text("#cart", &format!("{n} of {}", n * 2)),
            click("#cart"),
            text("#cart", &format!("{} of {}", n + 1, n * 2 + 2)),
        ]);
        n += 1;
        if to == "note" {
            let was = if n > 3 { "kept" } else { "" };
            steps.extend([
                text("#text", was),
                eval("document.querySelector('label').className", "large"),
                eval(
                    "String(document.querySelector('label').htmlFor === document.querySelector('#q').name)",
                    "true",
                ),
                fill("kept"),
                text("#text", "kept"),
            ]);
        }
    }
    steps.push(eval("String(window.same)", "1"));
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}

/// Suspense, `lazy` and `use` are parts of the compact runtime: what waits
/// for a promise becomes live when that is there, over the server's markup,
/// and not at all when the visitor has left.
#[test]
fn a_page_that_waits_has_the_compact_runtime() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-suspense");
    write(
        &root,
        "src/panel.tsx",
        r#"import { useEffect, useState } from 'react';
export default function Panel({ title }: any) {
  const [n, set] = useState(0);
  useEffect(() => { document.title += ' panel'; return () => { document.title += ' gone'; }; }, []);
  return <button id="panel" onClick={() => set(n + 1)}>{title} {n}</button>;
}"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { lazy, Suspense, use, useState } from 'react';
const Panel = lazy(() => import('../panel'));
let open: any;
const gate = new Promise<string>((done) => { open = () => done('there'); });
function Word() { return <b id="word">{use(gate)}</b>; }
export default function Page() {
  const [shown, show] = useState(false);
  return <main><h1>Home</h1><a id="away" href="/away/">Away</a>
    <Suspense fallback={<i>loading</i>}><Panel title="Panel" /></Suspense>
    <button id="show" onClick={() => show(true)}>show</button>
    <button id="open" onClick={() => open()}>open</button>
    {shown && <Suspense fallback={<i id="wait">waiting</i>}><Word /></Suspense>}
  </main>;
}"#,
    );
    write(
        &root,
        "src/pages/away.tsx",
        "export default function Page() { return <main><h1>Away</h1><a id=\"back\" href=\"/\">Back</a></main>; }",
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert_eq!(side(&cfg.out_dir, "index.html"), "compact");
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let steps = vec![
        eval("String(window.same = 1)", "1"),
        click("#panel"),
        text("#panel", "Panel 1"),
        click("#show"),
        text("#wait", "waiting"),
        click("#open"),
        text("#word", "there"),
        text("#panel", "Panel 1"),
        click("#away"),
        text("h1", "Away"),
        click("#back"),
        text("h1", "Home"),
        click("#panel"),
        text("#panel", "Panel 1"),
        eval("String(window.same)", "1"),
    ];
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}

/// A module without components can be loaded later by direct code, with its
/// state.
#[test]
fn direct_code_loads_a_library_later() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-later");
    write(
        &root,
        "src/engine.ts",
        "import { createSignal } from '@krate/runtime';
const [runs, setRuns] = createSignal(0);
export const engine = { runs, run: (q: string) => { setRuns((n) => n + 1); return q.toUpperCase(); } };",
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
const load = () => import('../engine').then((m) => m.engine);
export default function Page() {
  const [found, setFound] = createSignal('none');
  return <main><button id="go" onClick={() => load().then((e) => setFound(e.run('ok') + ' ' + e.runs()))}>go</button><p id="found">{found()}</p></main>;
}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert_eq!(side(&cfg.out_dir, "index.html"), "direct");
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let steps = vec![
        click("#go"),
        text("#found", "OK 1"),
        click("#go"),
        text("#found", "OK 2"),
    ];
    let r = smoke(&cfg, &browser, json!([{ "path": "/", "steps": steps }]));
    check(&r, "/");
}

/// State that only one runtime can have keeps the pages on that together.
#[test]
fn pages_with_the_same_effects_have_the_same_runtime() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("direct-together");
    let store = format!(
        "{}\ncreateEffect(() => {{ document.title = 'Cart ' + count(); }});",
        STORE.replace("createMemo,", "createEffect, createMemo,")
    );
    three_pages(&root, &store);
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    for file in ["index.html", "note/index.html", "guard/index.html"] {
        assert_eq!(side(&cfg.out_dir, file), "whole", "{file}");
    }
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
