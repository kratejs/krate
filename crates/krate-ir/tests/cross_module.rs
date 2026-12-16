//! Pages that import components, helpers and constants from other modules.

mod common;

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
