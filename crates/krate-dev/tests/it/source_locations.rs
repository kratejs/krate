//! Dev source locations: rendered elements name the JSX that wrote them, for
//! visual editors (features/source-locations.md).

use std::collections::BTreeMap;

use crate::common::*;

const PAGE: &str = r#"import { Card } from "../components/Card";
import { Outer } from "../components/Outer";
import { Pair } from "../components/Pair";
import Counter from "../components/Counter";
export default function Home() {
  const items = ["a", "b"];
  const show = true;
  return (
    <section class="home">
      <Card title="Hi" />
      <Outer />
      <Pair />
      <ul>{items.map((x) => <li>{x}</li>)}</ul>
      {show ? <p class="yes">yes</p> : <p class="no">no</p>}
      <Counter start={1} />
      <Link href="/about">About</Link>
    </section>
  );
}
"#;
const LAYOUT: &str = "export default function Layout({ children }: any) {\n  return <main class=\"shell\">{children}</main>;\n}\n";
const CARD: &str = "export function Card({ title, ...rest }: any) {\n  return <article class=\"card\" data-rest={Object.keys(rest).join()}><h2>{title}</h2></article>;\n}\n";
const OUTER: &str =
    "import { Inner } from \"./Inner\";\nexport function Outer() {\n  return <Inner />;\n}\n";
const INNER: &str = "export function Inner() {\n  return <p class=\"inner\">inner</p>;\n}\n";
const PAIR: &str = "export function Pair() {\n  return (\n    <>\n      <dt>term</dt>\n      <dd>def</dd>\n    </>\n  );\n}\n";
const ROW: &str =
    "export function Row({ label }: any) {\n  return <span class=\"row\">{label}</span>;\n}\n";
const COUNTER: &str = r#"import { createSignal } from "@krate/runtime";
import { Row } from "./Row";
export default function Counter({ start }: any) {
  const [n, setN] = createSignal(start);
  const [open, setOpen] = createSignal(false);
  const [items, setItems] = createSignal(["x"]);
  return (
    <div class="counter">
      <button id="inc" onClick={() => setN(n() + 1)}>Count {n()}</button>
      {open() ? <em class="open">open</em> : <b class="closed">closed</b>}
      <ol>{items().map((i) => <li class="item">{i}</li>)}</ol>
      <div class="rows">{items().map((i) => <Row label={i} />)}</div>
      <button id="toggle" onClick={() => { setOpen(!open()); setItems([...items(), "y"]); }}>toggle</button>
    </div>
  );
}
"#;
const ABOUT: &str = "---\ntitle: About\n---\n# About\n\nSome *text* here.\n\n- one\n- two\n";

const FILES: &[(&str, &str)] = &[
    ("src/pages/_layout.tsx", LAYOUT),
    ("src/pages/index.tsx", PAGE),
    ("src/pages/about.md", ABOUT),
    ("src/components/Card.tsx", CARD),
    ("src/components/Outer.tsx", OUTER),
    ("src/components/Inner.tsx", INNER),
    ("src/components/Pair.tsx", PAIR),
    ("src/components/Row.tsx", ROW),
    ("src/components/Counter.tsx", COUNTER),
];

/// The dev server with the option on, or without it.
async fn serve(root: &std::path::Path, located: bool) -> Dev {
    Dev::start_with(root, |o| o.config.dev_server.source_locations = located).await
}

/// The location of the first `needle` in a file of the site.
fn at(rel: &str, needle: &str) -> String {
    let src = FILES.iter().find(|(p, _)| *p == rel).expect("file").1;
    let i = src
        .find(needle)
        .unwrap_or_else(|| panic!("{rel}: {needle}"));
    let start = src[..i].rfind('\n').map_or(0, |n| n + 1);
    format!(
        "{rel}:{}:{}",
        src[..i].matches('\n').count() + 1,
        i - start + 1
    )
}

/// The start tags of a document outside its scripts: the name (under "<")
/// and the attributes.
fn tags(html: &str) -> Vec<BTreeMap<String, String>> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let name_end = rest
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        let name = &rest[..name_end];
        let mut tag = BTreeMap::from([("<".to_owned(), name.to_owned())]);
        rest = &rest[name_end..];
        loop {
            rest = rest.trim_start_matches([' ', '\n', '/']);
            if rest.is_empty() || rest.starts_with('>') {
                break;
            }
            let end = rest.find(['=', ' ', '>', '/']).unwrap_or(rest.len());
            let attr = rest[..end].to_owned();
            rest = &rest[end..];
            let mut value = String::new();
            if let Some(v) = rest.strip_prefix("=\"") {
                let end = v.find('"').expect("a closed attribute");
                value = v[..end].to_owned();
                rest = &v[end + 1..];
            } else if let Some(v) = rest.strip_prefix('=') {
                let end = v.find([' ', '>']).unwrap_or(v.len());
                value = v[..end].to_owned();
                rest = &v[end..];
            }
            tag.insert(attr, value);
        }
        if name == "script" {
            rest = rest.find("</script").map_or("", |i| &rest[i..]);
        }
        out.push(tag);
    }
    out
}

fn attr<'t>(tag: &'t BTreeMap<String, String>, name: &str) -> &'t str {
    tag.get(name).map_or("", String::as_str)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rendered_elements_name_their_jsx() {
    if !prerequisites() {
        return;
    }
    let dir = project(FILES);
    let dev = serve(dir.path(), true).await;
    let page = dev.get("/").await;
    assert_eq!(page.status, 200, "{}", page.body);
    let all = tags(&page.body);
    let home = "src/pages/index.tsx";
    let counter = "src/components/Counter.tsx";
    let mut wrong = Vec::new();
    let comp = |name: &str, rel: &str| format!("{name}@{}", at(rel, &format!("<{name}")));
    for (name, class, src, call, dynamic) in [
        (
            "main",
            "shell",
            at("src/pages/_layout.tsx", "<main"),
            String::new(),
            "",
        ),
        ("section", "home", at(home, "<section"), String::new(), ""),
        (
            "article",
            "card",
            at("src/components/Card.tsx", "<article"),
            comp("Card", home),
            "",
        ),
        (
            "h2",
            "",
            at("src/components/Card.tsx", "<h2"),
            String::new(),
            "",
        ),
        (
            "p",
            "inner",
            at("src/components/Inner.tsx", "<p"),
            format!(
                "{};{}",
                comp("Outer", home),
                comp("Inner", "src/components/Outer.tsx")
            ),
            "",
        ),
        (
            "dt",
            "",
            at("src/components/Pair.tsx", "<dt"),
            comp("Pair", home),
            "",
        ),
        (
            "dd",
            "",
            at("src/components/Pair.tsx", "<dd"),
            comp("Pair", home),
            "",
        ),
        ("li", "", at(home, "<li"), String::new(), "map"),
        (
            "p",
            "yes",
            at(home, "<p class=\"yes\""),
            String::new(),
            "cond",
        ),
        (
            "div",
            "counter",
            at(counter, "<div"),
            comp("Counter", home),
            "",
        ),
        ("b", "closed", at(counter, "<b "), String::new(), "cond"),
        ("li", "item", at(counter, "<li"), String::new(), "map"),
        (
            "span",
            "row",
            at("src/components/Row.tsx", "<span"),
            comp("Row", counter),
            "",
        ),
        ("a", "", at(home, "<Link"), String::new(), ""),
    ] {
        let found = all
            .iter()
            .find(|t| attr(t, "<") == name && attr(t, "class") == class)
            .map(|t| {
                ["src", "comp", "dyn"].map(|n| attr(t, &format!("data-krate-{n}")).to_owned())
            });
        let want = [src, call, dynamic.to_owned()];
        if found.as_ref() != Some(&want) {
            wrong.push(format!(
                "<{name} class={class:?}>: {found:?}, want {want:?}"
            ));
        }
    }
    // No component sees the marks.
    let card = all.iter().find(|t| attr(t, "class") == "card").unwrap();
    if !attr(card, "data-rest").is_empty() {
        wrong.push(format!("the component got props of ours: {card:?}"));
    }
    // Nothing of the document itself is marked.
    for t in &all {
        if matches!(attr(t, "<"), "html" | "head" | "body" | "title" | "meta") {
            if t.contains_key("data-krate-src") {
                wrong.push(format!("part of the document is marked: {t:?}"));
            }
        }
    }

    // Markdown blocks name their line, the frontmatter counted.
    let about = dev.get("/about/").await;
    let all = tags(&about.body);
    for (name, line) in [("h1", 4), ("p", 6), ("ul", 8), ("li", 8)] {
        let tag = all.iter().find(|t| attr(t, "<") == name).expect(name);
        let (found, want) = (
            attr(tag, "data-krate-src"),
            format!("src/pages/about.md:{line}:1"),
        );
        if found != want {
            wrong.push(format!("markdown <{name}>: {found:?}, want {want}"));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.join("\n"), page.body);

    // An edit moves the locations with the source.
    write(dir.path(), home, &format!("// one line more\n{PAGE}"));
    let moved = format!("data-krate-src=\"{home}:10:5\"");
    dev.settle().await;
    let body = dev.get("/").await.body;
    assert!(body.contains(&moved), "{body}");

    // Positions of an error are the file's, not those of the marked text.
    write(
        dir.path(),
        "src/pages/bad.tsx",
        "export default function Bad() {\n  return <main><p>a</p><p>{window.nothing.at.all}</p><Missing /></main>;\n}\n",
    );
    write(
        dir.path(),
        "src/pages/worse.tsx",
        "import { gone } from \"../components/Card\";\nexport default function Worse() {\n  return <main><p>a</p><p>{gone()}</p></main>;\n}\n",
    );
    for path in ["/bad/", "/worse/"] {
        let r = dev.get(path).await;
        assert!(!r.body.contains("@krate-src"), "{}", r.body);
    }
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_marked_unless_asked_for() {
    if !prerequisites() {
        return;
    }
    let dir = project(FILES);
    let dev = serve(dir.path(), false).await;
    for path in ["/", "/about/"] {
        let r = dev.get(path).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(!r.body.contains("data-krate-src"), "{}", r.body);
        assert!(!r.body.contains("data-krate-comp"), "{}", r.body);
    }
    dev.stop().await;
}

/// What the runtime creates in the browser (a conditional branch, list rows,
/// components in a list) has its locations too. Chromium only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn created_elements_name_their_jsx_in_chromium() {
    if !std::env::var("KRATE_BROWSER").is_ok_and(|v| v.split(',').any(|e| e.trim() == "chromium")) {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    }
    if !prerequisites() {
        return;
    }
    let dir = project(FILES);
    let dev = serve(dir.path(), true).await;
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/locations.mjs");
    let out = tokio::process::Command::new("node")
        .arg(&script)
        .arg(format!("http://{}", dev.addr))
        .arg("chromium")
        .output()
        .await
        .expect("node");
    dev.stop().await;
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value =
        serde_json::from_str(stdout.trim()).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert!(v.get("failure").is_none(), "{v}");
    assert_eq!(v["errors"], serde_json::json!([]), "{v}");
    let counter = "src/components/Counter.tsx";
    let row = [
        at("src/components/Row.tsx", "<span"),
        format!("Row@{}", at(counter, "<Row")),
        String::new(),
    ];
    let item = [at(counter, "<li"), String::new(), "map".into()];
    assert_eq!(
        v["counter"],
        serde_json::json!([[
            at(counter, "<div"),
            format!("Counter@{}", at("src/pages/index.tsx", "<Counter")),
            ""
        ]]),
        "{v}"
    );
    assert_eq!(
        v["open"],
        serde_json::json!([[at(counter, "<em"), "", "cond"]]),
        "{v}"
    );
    assert_eq!(v["items"], serde_json::json!([item, item]), "{v}");
    assert_eq!(v["rows"], serde_json::json!([row, row]), "{v}");
}
