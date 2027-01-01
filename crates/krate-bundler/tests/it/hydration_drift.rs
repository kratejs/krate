//! The server HTML (krate-ir) and the client JS (krate-renderer's client
//! compiler) come from two independent analyses. This builds fixtures for
//! the hydration edge cases and hydrates each page in happy-dom: the client
//! must adopt every server node as it is (no element removed or rebuilt,
//! the same visible text, no errors), and updates afterwards must reuse the
//! nodes React would keep. A disagreement between the halves shows up here
//! instead of as a silent re-render on load.

use crate::common::*;

/// (page path, source). Each page renders its state into `#out` and has
/// `[data-step]` buttons the check clicks in order; `[data-id]` elements are
/// tracked to tell kept nodes from rebuilt ones.
const PAGES: &[(&str, &str)] = &[
    (
        "src/pages/cond.tsx",
        r#"import { useState } from "react";
export default function Page() {
  const [a, setA] = useState(true);
  const [n, setN] = useState(0);
  return <div id="out">
    <p data-id="first">first</p>
    {a && <span data-id="and">and</span>}
    {a ? <b data-id="yes">yes</b> : <i data-id="no">no</i>}
    {!a && <em>gone</em>}
    {n > 0 ? "count " + n : null}
    <p data-id="last">last {n}</p>
    <button data-step="1" onClick={() => setA(false)}>toggle</button>
    <button data-step="2" onClick={() => { setA(true); setN(n + 1); }}>back</button>
  </div>;
}
"#,
    ),
    (
        "src/pages/keyed.tsx",
        r#"import { useState } from "react";
export default function Page() {
  const [items, setItems] = useState([{ id: "a", t: "A" }, { id: "b", t: "B" }, { id: "c", t: "C" }]);
  return <div id="out">
    <ul>{items.map((it) => <li key={it.id} data-id={it.id}>{it.t}</li>)}</ul>
    <button data-step="1" onClick={() => setItems([items[2], items[0], items[1]])}>rotate</button>
    <button data-step="2" onClick={() => setItems([...items, { id: "d", t: "D" }].filter((x) => x.id !== "b"))}>insert remove</button>
  </div>;
}
"#,
    ),
    (
        "src/pages/nested.tsx",
        r#"import { useState } from "react";
export default function Page() {
  const [groups, setGroups] = useState([{ id: "g1", items: ["x", "y"] }, { id: "g2", items: [] as string[] }]);
  return <div id="out">
    {groups.map((g) => <section key={g.id} data-id={g.id}>
      <h2>{g.id}</h2>
      {g.items.length === 0 && <p>empty</p>}
      <ul>{g.items.map((i) => <li key={i} data-id={g.id + i}>{i}</li>)}</ul>
    </section>)}
    <button data-step="1" onClick={() => setGroups([{ id: "g1", items: ["y", "z"] }, { id: "g2", items: ["w"] }])}>change</button>
  </div>;
}
"#,
    ),
    (
        "src/pages/text.tsx",
        r#"import { useState } from "react";
export default function Page() {
  const [n, setN] = useState(1);
  const name = "Ada";
  return <div id="out">
    <p data-id="p">Hello {name}, you have {n} new {n === 1 ? "message" : "messages"}.</p>
    <p>{n}{n}{"-"}{n * 2}</p>
    <p>{null}{undefined}{false}{true}{0}{""}{n > 1 && "more"}</p>
    <>
      <span>frag {n}</span>
      <>{[<i key="1">one</i>, "two", n]}</>
    </>
    <button data-step="1" onClick={() => setN(2)}>inc</button>
  </div>;
}
"#,
    ),
    (
        "src/pages/showfor.tsx",
        r#"import { createSignal } from "@krate/runtime";
export default function Page() {
  const [open, setOpen] = createSignal(false);
  const [list, setList] = createSignal(["p", "q"]);
  return <div id="out">
    <Show when={open()} fallback={<p data-id="closed">closed</p>}>
      <p data-id="open">open</p>
    </Show>
    <ul><For each={list()}>{(x) => <li data-id={x}>{x}</li>}</For></ul>
    <button data-step="1" onClick={() => { setOpen(true); setList(["q", "r"]); }}>go</button>
  </div>;
}
"#,
    ),
    (
        "src/pages/components.tsx",
        r#"import { useState } from "react";
function Row({ label, n }: { label: string; n: number }) {
  return <li data-id={"row" + label}>{label}:{n}</li>;
}
function Maybe({ show, children }: { show: boolean; children: any }) {
  return show ? <div data-id="maybe">{children}</div> : null;
}
export default function Page() {
  const [n, setN] = useState(0);
  const rows = ["a", "b"];
  return <div id="out">
    <ul>{rows.map((r) => <Row key={r} label={r} n={n} />)}</ul>
    <Maybe show={n === 0}><span>child</span></Maybe>
    <Maybe show={n > 0}><span>later</span></Maybe>
    <button data-step="1" onClick={() => setN(1)}>inc</button>
  </div>;
}
"#,
    ),
    (
        "src/pages/rows.tsx",
        r#"import { useState, Fragment } from "react";
export default function Page() {
  const [rows, setRows] = useState([1, 2]);
  const [head, setHead] = useState(true);
  return <div id="out">
    {head && <h3 data-id="head">head</h3>}
    count: {rows.length}
    <dl>{rows.map((r) => <Fragment key={r}><dt data-id={"t" + r}>{r}</dt><dd data-id={"d" + r}>{r * 10}</dd></Fragment>)}</dl>
    tail {rows.join(",")}
    <button data-step="1" onClick={() => { setHead(false); setRows([2, 3, 1]); }}>go</button>
  </div>;
}
"#,
    ),
    (
        "src/pages/portal.tsx",
        r#"import { useState } from "react";
import { createPortal } from "react-dom";
export default function Page() {
  const [n, setN] = useState(0);
  return <div id="out">
    <p data-id="before">before</p>
    {createPortal(<div data-id="modal" class="modal">modal {n}</div>, document.body)}
    <p data-id="after">after {n}</p>
    <button data-step="1" onClick={() => setN(n + 1)}>inc</button>
  </div>;
}
"#,
    ),
];

#[test]
fn client_adopts_the_server_html_as_it_is() {
    adopts("hydration-drift", false);
}

/// The same for the pages that do without a runtime.
#[test]
fn direct_code_adopts_the_server_html_as_it_is() {
    adopts("hydration-drift-direct", true);
}

fn adopts(name: &str, direct: bool) {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project(name);
    for (path, src) in PAGES {
        write(&root, path, src);
    }
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    let mut cfg = config(&root);
    cfg.minify = false;
    cfg.direct = direct;
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let errors: Vec<String> = out
        .diagnostics
        .iter()
        .filter(|d| !d.is_warning())
        .map(|d| d.message.clone())
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let pages: Vec<String> = PAGES
        .iter()
        .map(|(p, _)| {
            let name = std::path::Path::new(p)
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            format!("{name}/index.html")
        })
        .collect();
    let run = std::process::Command::new("node")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/hydrate_check.mjs"))
        .arg(&cfg.out_dir)
        .args(&pages)
        .output()
        .expect("node");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&run.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&run.stdout)));
    let mut failures = Vec::new();
    for page in &pages {
        let r = &v[page];
        let mut fail = |what: &str| failures.push(format!("{page}: {what}\n{r:#}"));
        if r["errors"] != serde_json::json!([]) {
            fail("runtime errors");
        }
        if r["removed"] != serde_json::json!([]) || r["added"] != serde_json::json!([]) {
            fail("hydration replaced server elements");
        }
        if r["textBefore"] != r["textAfter"] {
            fail("hydration changed the visible text");
        }
    }
    // After the updates, the DOM matches React's and same-key nodes are
    // kept.
    let expect = |page: &str, step: usize, out: &str, kept: &[&str]| {
        let s = &v[page]["steps"][step];
        (s["out"] == out && s["kept"] == serde_json::json!(kept))
            .then_some(())
            .ok_or_else(|| format!("{page} step {step}: want out={out:?} kept={kept:?}\n{s:#}"))
    };
    for check in [
        expect(
            "cond/index.html",
            0,
            "first no gone last 0 toggle back",
            &["first", "last"],
        ),
        expect(
            "cond/index.html",
            1,
            "first and yes count 1 last 1 toggle back",
            &["first", "last"],
        ),
        expect(
            "keyed/index.html",
            0,
            "C A B rotate insert remove",
            &["a", "b", "c"],
        ),
        expect(
            "keyed/index.html",
            1,
            "C A D rotate insert remove",
            &["a", "c"],
        ),
        expect(
            "nested/index.html",
            0,
            "g1 y z g2 w change",
            &["g1", "g1y", "g2"],
        ),
        expect(
            "text/index.html",
            0,
            "Hello Ada, you have 2 new messages. 22-4 0more frag 2 one two2 inc",
            &["p"],
        ),
        // Show's branches are both a <p>: the server node is reused for the
        // new branch, as React keeps a same-type element; For's rows are
        // index-keyed, so the server <li>s are updated in place.
        expect(
            "showfor/index.html",
            0,
            "open q r go",
            // Direct code does not make one element of a <Show> into the other.
            if direct {
                &["p", "q"]
            } else {
                &["closed", "p", "q"]
            },
        ),
        expect(
            "components/index.html",
            0,
            "a:1 b:1 later inc",
            &["rowa", "rowb"],
        ),
        expect(
            "rows/index.html",
            0,
            "count: 3 2 20 3 30 1 10 tail 2,3,1 go",
            &["d1", "d2", "t1", "t2"],
        ),
        expect(
            "portal/index.html",
            0,
            "before after 1 inc",
            &["after", "before", "modal"],
        ),
    ] {
        if let Err(e) = check {
            failures.push(e);
        }
    }
    // The portal content moved into its container is the server's node and
    // stays live.
    if v["portal/index.html"]["steps"][0]["ids"]["modal"] != "modal 1" {
        failures.push(format!(
            "portal content not updated: {:#}",
            v["portal/index.html"]
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The component inspector's markers are dev only: a build without
/// `dev_inspect` writes no data-kd and no component table; with it, every
/// page still hydrates without replacing server elements.
#[test]
fn inspector_markers_are_dev_only_and_keep_hydration() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("hydration-drift-dev");
    for (path, src) in PAGES {
        write(&root, path, src);
    }
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    let mut cfg = config(&root);
    cfg.minify = false;
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let prod = all_html(&cfg.out_dir);
    assert!(!prod.contains("data-kd") && !prod.contains("__krate_dev_components"));
    cfg.dev_inspect = true;
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "components/index.html");
    assert!(html.contains("<div id=\"out\" data-kd=\"0\">"), "{html}");
    assert!(html.contains("id=\"__krate_dev_components\""), "{html}");
    let pages: Vec<String> = PAGES
        .iter()
        .map(|(p, _)| {
            let name = std::path::Path::new(p)
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            format!("{name}/index.html")
        })
        .collect();
    let run = std::process::Command::new("node")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/hydrate_check.mjs"))
        .arg(&cfg.out_dir)
        .args(&pages)
        .output()
        .expect("node");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    for page in &pages {
        let r = &v[page];
        assert!(
            r["errors"] == serde_json::json!([])
                && r["added"] == serde_json::json!([])
                && r["removed"] == serde_json::json!([]),
            "{page}: {r:#}"
        );
    }
}

fn all_html(dir: &std::path::Path) -> String {
    let mut s = String::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            s.push_str(&all_html(&p));
        } else if p.extension().is_some_and(|x| x == "html") {
            s.push_str(&std::fs::read_to_string(&p).unwrap());
        }
    }
    s
}
