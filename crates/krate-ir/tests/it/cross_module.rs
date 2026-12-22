//! Pages that import components, helpers and constants from other modules.

use crate::common;

use std::collections::BTreeMap;

use krate_ir::html::{RenderOptions, render_page};
use krate_ir::ir::{Node, walk};
use krate_ir::{ModuleSet, SourceLoader, compile_page_in};
use oxc_allocator::Allocator;

/// An in-memory project: `./x` and `../x` resolve against the importer's
/// directory, with the usual extensions.
struct Files(BTreeMap<String, String>);

impl SourceLoader for Files {
    fn resolve(&self, importer: &str, spec: &str) -> Option<String> {
        if !spec.starts_with('.') {
            return None;
        }
        let mut parts: Vec<&str> = importer.split('/').collect();
        parts.pop();
        for seg in spec.split('/') {
            match seg {
                "." => {}
                ".." => {
                    parts.pop();
                }
                s => parts.push(s),
            }
        }
        let base = parts.join("/");
        ["", ".tsx", ".ts", "/index.tsx", "/index.ts"]
            .iter()
            .map(|e| format!("{base}{e}"))
            .find(|p| self.0.contains_key(p))
    }

    fn load(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
}

fn build(files: &[(&str, &str)], page: &str) -> (String, usize) {
    let files = Files(
        files
            .iter()
            .map(|(p, s)| ((*p).to_owned(), (*s).to_owned()))
            .collect(),
    );
    let ctx = common::context();
    let alloc = Allocator::default();
    let mut set = ModuleSet::new();
    let i = set
        .add_entry(&alloc, page, &files.0[page], &ctx.tiers)
        .expect("page parses");
    set.load_imports(&alloc, &ctx.tiers, &files);
    assert!(set.errors.is_empty(), "{:?}", set.errors);
    let ir = compile_page_in(&ctx, &alloc, &set, i, &[]).expect("compiles");
    let mut externals = 0;
    walk(ir.root, &mut |n| {
        if matches!(n, Node::External(_)) {
            externals += 1;
        }
    });
    (render_page(&ir, RenderOptions::default()), externals)
}

#[test]
fn imported_components_helpers_and_constants() {
    let (html, externals) = build(
        &[
            (
                "/app/pages/index.tsx",
                r#"import { useState } from "react";
import Card, { Title } from "../components/Card";
import { TITLE, label } from "../lib/text";
export default function Page() {
  const [n] = useState(2);
  return <main><Title>{TITLE}</Title><Card count={n} /><p>{label(n)}</p></main>;
}"#,
            ),
            (
                "/app/components/Card.tsx",
                r#"import { label } from "../lib/text";
export function Title({ children }: { children: any }) { return <h1>{children}</h1>; }
export default function Card({ count }: { count: number }) {
  return <section className="card">{label(count)}</section>;
}"#,
            ),
            (
                "/app/lib/text.ts",
                r#"export const TITLE = "Hello".toUpperCase();
export function label(n: number) { return `${n} item${n === 1 ? "" : "s"}`; }"#,
            ),
        ],
        "/app/pages/index.tsx",
    );
    assert_eq!(externals, 0);
    assert_eq!(
        html,
        r#"<main><h1>HELLO</h1><section class="card">2 items</section><p>2 items</p></main>"#
    );
}

#[test]
fn context_shared_across_modules() {
    let (html, _) = build(
        &[
            (
                "/app/pages/index.tsx",
                r#"import { Theme } from "../theme";
import Badge from "../Badge";
export default function Page() {
  return <Theme.Provider value="dark"><Badge /></Theme.Provider>;
}"#,
            ),
            (
                "/app/theme.ts",
                r#"import { createContext } from "react";
export const Theme = createContext("light");"#,
            ),
            (
                "/app/Badge.tsx",
                r#"import { useContext } from "react";
import { Theme } from "./theme";
export default function Badge() { return <span>{useContext(Theme)}</span>; }"#,
            ),
        ],
        "/app/pages/index.tsx",
    );
    assert_eq!(html, "<span>dark</span>");
}

#[test]
fn reexports_and_namespaces() {
    let (html, externals) = build(
        &[
            (
                "/app/pages/index.tsx",
                r#"import * as UI from "../ui";
import { Button } from "../ui";
export default function Page() { return <div><UI.Button>a</UI.Button><Button>b</Button></div>; }"#,
            ),
            ("/app/ui/index.ts", r#"export { Button } from "./Button";"#),
            (
                "/app/ui/Button.tsx",
                r#"export function Button(props: { children: string }) { return <button>{props.children}</button>; }"#,
            ),
        ],
        "/app/pages/index.tsx",
    );
    assert_eq!(externals, 0);
    assert_eq!(html, "<div><button>a</button><button>b</button></div>");
}

#[test]
fn packages_stay_external() {
    let (html, externals) = build(
        &[(
            "/app/pages/index.tsx",
            r#"import { Badge } from "some-lib";
export default function Page() { return <main><Badge label="x" /></main>; }"#,
        )],
        "/app/pages/index.tsx",
    );
    assert_eq!(externals, 1);
    assert_eq!(html, "<main></main>");
}

fn linked(a: &str, b: &str, c: &str, imports: &str, expr: &str) -> String {
    let page = format!("{imports}; export default function Page(){{return <p>{{{expr}}}</p>}}");
    build(
        &[("a.ts", a), ("b.ts", b), ("c.ts", c), ("page.tsx", &page)],
        "page.tsx",
    )
    .0
}

#[test]
fn linked_writes_never_fold_the_initial_object() {
    assert_eq!(
        linked(
            "export const x={n:1};export const y=x; export function get(){return x.n}",
            "import {y} from './a'; y.n=2",
            "",
            "import './b';import {get} from './a'",
            "get()"
        ),
        "<p></p>"
    );
    for (b, page) in [
        (
            "import {x} from './a'; x.n=2",
            "import './b'; import {x} from './a'",
        ),
        ("", "import {x} from './a'; x.n=2"),
        (
            "import * as ns from './c'; const alias=ns.x; alias.n++",
            "import './b'; import {x} from './a'",
        ),
        (
            "import {x} from './a'; unknown(x)",
            "import './b'; import {x} from './a'",
        ),
    ] {
        assert_eq!(
            linked(
                "export const x={n:1}",
                b,
                "export * from './a'",
                page,
                "x.n"
            ),
            "<p></p>"
        );
    }
}

#[test]
fn linked_cycle_declines_tdz_read() {
    assert_eq!(
        linked(
            "import './b';export const n=1",
            "import {n} from './a'; export const x=n",
            "",
            "import './a'; import {x} from './b'",
            "x"
        ),
        "<p></p>"
    );
}

#[test]
fn linked_identity() {
    assert_eq!(
        linked(
            "export const x={};export default x; export function get(){return x}",
            "import {x} from './a';export {x}",
            "export * from './a'; export * from './b'",
            "import d,{get} from './a';import {x} from './c'",
            "x===get() && d===x ? 1:0"
        ),
        "<p>1</p>"
    );
    for a in [
        "export default {}",
        "export default function(){}",
        "export default class {}",
    ] {
        assert_eq!(
            linked(
                a,
                "",
                "",
                "import x from './a'; import y from './a'; import * as m from './a'; import * as n from './a'",
                "x===y && m===n && m.default===x ? 1:0"
            ),
            "<p>1</p>"
        );
    }
}

#[test]
fn linked_star_resolution() {
    let a = "export const n=1";
    let p = "import * as ns from './c'";
    assert_eq!(
        linked(
            a,
            "export * from './a';export * from './c'",
            "export * from './b'",
            p,
            "ns.n"
        ),
        "<p>1</p>"
    );
    let c = "export * from './a'; export * from './b'";
    assert_eq!(
        linked(a, "export const n=1", c, p, "'n' in ns ? 1:0"),
        "<p>0</p>"
    );
    assert_eq!(
        linked(a, "import {n} from './a'; export {n}", c, p, "ns.n"),
        "<p>1</p>"
    );
}

#[test]
#[should_panic(expected = "ambiguous export")]
fn linked_ambiguous_named_import_fails_even_when_unused() {
    linked(
        "export const n=1",
        "export const n=2",
        "export * from './a';export * from './b'",
        "import {n} from './c'",
        "0",
    );
}

#[test]
fn compound_scope_from_a_barrel() {
    let (html, _) = build(
        &[
            (
                "page.tsx",
                r#"import { Tabs } from "./index";
        export default function Page(){return <Tabs><Tabs.Trigger value="one">One</Tabs.Trigger></Tabs>}"#,
            ),
            ("index.ts", "export * from './tabs';"),
            (
                "tabs.tsx",
                include_str!("../../../../packages/components/src/tabs/tabs.tsx"),
            ),
        ],
        "page.tsx",
    );
    assert!(
        html.contains("class=\"krate-tabs-trigger\"") && html.contains("value=\"one\""),
        "{html}"
    );
}

/// A value read from an imported object can be passed to a module function
/// that mutates nothing and calls only builtins without making the import
/// unknown (a home page's benchmark figures rendered empty).
#[test]
fn imported_value_passed_to_a_pure_module_function() {
    let (html, _) = build(
        &[
            (
                "/p/data.ts",
                r#"export default { build: [{ id: "krate", bytes: 12940 }] };"#,
            ),
            (
                "/p/page.tsx",
                r#"import data from "./data";
const kb = (n) => `${Math.round(n / 1024)} KB`;
export default function P() {
  const v = data.build[0].bytes;
  return <p>{v}|{kb(v)}</p>;
}"#,
            ),
        ],
        "/p/page.tsx",
    );
    assert_eq!(html, "<p>12940|13 KB</p>");
}

#[test]
fn small_forwarders_can_cross_the_ordinary_module_budget() {
    let mut files = vec![(
        "page.tsx".to_string(),
        "import {x} from './m0';export default function Page(){return <p>{x}</p>}".to_string(),
    )];
    for i in 0..4200 {
        files.push((
            format!("m{i}.ts"),
            format!("export {{x}} from './m{}';", i + 1),
        ));
    }
    files.push(("m4200.ts".into(), "export const x='resolved';".into()));
    let sources: Vec<_> = files
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    let (html, _) = build(&sources, "page.tsx");
    assert!(html.contains("<p>resolved</p>"), "{html}");
}

#[test]
fn oversized_graph_reports_the_missing_edge() {
    struct Endless;
    impl SourceLoader for Endless {
        fn resolve(&self, _: &str, spec: &str) -> Option<String> {
            Some(spec.to_owned())
        }
        fn load(&self, path: &str) -> Option<String> {
            let n = path.trim_end_matches(".ts").parse::<usize>().unwrap();
            Some(format!("import '{}.ts'; export const x = 1;", n + 1))
        }
    }
    let alloc = Allocator::default();
    let mut set = ModuleSet::new();
    let tiers = Default::default();
    set.add_entry(&alloc, "page.ts", "import '1.ts';", &tiers)
        .unwrap();
    set.load_imports(&alloc, &tiers, &Endless);
    assert_eq!(set.modules().len(), 4096);
    assert!(set.errors[0].1[0].message.contains("module budget"));
}

#[test]
fn component_line_index_counts_only_preceding_lf_bytes() {
    let alloc = Allocator::default();
    let source = "// π\r\n\nexport const x = 1;\n";
    let module = krate_ir::Module::parse(&alloc, "x.ts", source, &Default::default()).unwrap();
    for offset in 0..=source.len() + 1 {
        let expected = 1 + source.bytes().take(offset).filter(|&b| b == b'\n').count();
        assert_eq!(module.line_of(offset as u32), expected);
    }
}
